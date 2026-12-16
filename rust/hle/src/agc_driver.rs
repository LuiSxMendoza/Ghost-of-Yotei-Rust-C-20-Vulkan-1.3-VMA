//! Implementacion HLE con estado y telemetria para `libSceAgcDriver` (8 NIDs en `eboot.bin`
//! + 28 adicionales de `libSceAgc.sprx`).
//!
//! `libSceAgcDriver` gestiona la capa de driver GPU RDNA2 de bajo nivel en PS5:
//! registro de owners/recursos, suscripcion de eventos GPU en `GuestEqueue`
//! (`sceAgcDriverAddEqEvent`), envio de Draw Command Buffers (`sceAgcDriverSubmitDcb`),
//! Async Compute Buffers (`sceAgcDriverSubmitAcb`) y flips del driver (`sceAgcDriverSetFlip`).
//!
//! Al recibir un DCB/ACB, se inspeccionan los paquetes PM4 Type-3 presentes en el comando
//! (cabecera `(word >> 30) == 3`, `opcode = (word >> 8) & 0xff`, `count = ((word >> 16) & 0x3fff) + 1`),
//! se registran las metricas forenses en `HleRuntimeState.agc` y se disparan los eventos
//! `EVFILT_GRAPHICS_CORE` en las `GuestEqueue` suscritas para evitar bloqueos por espera EOP.

use crate::agc::{AgcCommandSubmitRecord, AgcEqEventBinding};
use crate::dispatcher::{HleDispatcher, HleRuntimeState, HleStubEntry, stub_return_zero};
use crate::guest_heap::ensure_guest_range_writable;
use crate::sync::GuestEqueue;

const MODULE: &str = "libSceAgcDriver";
const SCE_OK: u64 = 0;

/// Inspecciona un command buffer PM4 en memoria invitada y cuenta paquetes Type-3 validos.
///
/// En RDNA2/PS5 los paquetes PM4 Type-3 llevan `bits[31:30] == 0b11`, `bits[15:8] = IT_OPCODE`
/// y `bits[29:16] = count` (numero de dwords de payload menos 1; tamano total = `count + 2` dwords).
/// Tambien detecta paquetes `RELEASE_MEM` (`0x49`) y `WRITE_DATA` (`0x37`) cuando escriben un
/// GPU label de 64 bits en memoria invitada valida, completandolo de inmediato para desbloquear
/// spin-waits del motor sobre etiquetas de finalizacion GPU.
fn inspect_pm4_command_buffer(cmd_addr: u64, size_bytes: u32) -> (u32, u8) {
    let mut visited = std::collections::HashSet::new();
    inspect_pm4_command_buffer_depth(cmd_addr, size_bytes, 0, &mut visited)
}

fn inspect_pm4_command_buffer_depth(
    cmd_addr: u64,
    size_bytes: u32,
    depth: u32,
    visited: &mut std::collections::HashSet<u64>,
) -> (u32, u8) {
    // Acotamos profundidad y total de chunks encadenados (128) evitando ciclos con `visited`.
    if cmd_addr == 0 || size_bytes < 4 || depth > 128 || !visited.insert(cmd_addr) {
        return (0, 0);
    }
    // Acotamos a 1 MiB por envio para no recorrer memoria corrupta en caso de argumento atipico.
    let clamped_bytes = (size_bytes as usize).min(1024 * 1024) & !3;
    if clamped_bytes < 4 || !ensure_guest_range_writable(cmd_addr, clamped_bytes) {
        return (0, 0);
    }
    let dword_count = clamped_bytes / 4;
    let base = cmd_addr as usize as *const u32;
    let mut idx = 0usize;
    let mut type3_packets = 0u32;
    let mut first_opcode = 0u8;

    while idx < dword_count {
        let hdr = unsafe { std::ptr::read_unaligned(base.add(idx)) };
        let pkt_type = hdr >> 30;
        if pkt_type == 3 {
            let opcode = ((hdr >> 8) & 0xff) as u8;
            let payload_dwords = (((hdr >> 16) & 0x3fff) as usize) + 1;
            let total_dwords = 1 + payload_dwords;
            if first_opcode == 0 {
                first_opcode = opcode;
            }
            type3_packets = type3_packets.saturating_add(1);
            if idx + total_dwords > dword_count {
                break;
            }
            // `INDIRECT_BUFFER` (0x3F): sigue cadenas de chunks DCB/ACB (hasta profundidad 128)
            // para contabilizar paquetes PM4 y completar todos los `RELEASE_MEM` del frame.
            if opcode == 0x3F && payload_dwords >= 3 {
                let ib_lo = unsafe { std::ptr::read_unaligned(base.add(idx + 1)) } as u64;
                let ib_hi = unsafe { std::ptr::read_unaligned(base.add(idx + 2)) } as u64;
                let ib_dwords = unsafe { std::ptr::read_unaligned(base.add(idx + 3)) } & 0x000F_FFFF;
                let ib_addr = (ib_hi << 32) | (ib_lo & !3u64);
                let (sub_pkts, _) = inspect_pm4_command_buffer_depth(
                    ib_addr,
                    ib_dwords.saturating_mul(4),
                    depth + 1,
                    visited,
                );
                type3_packets = type3_packets.saturating_add(sub_pkts);
            }
            // Si es un `RELEASE_MEM` (0x49) con payload >= 6 dwords que escribe un label en memoria,
            // completamos la escritura del label de 32/64 bits cuando la direccion destino es valida.
            if opcode == 0x49 && payload_dwords >= 6 {
                let data_sel = (unsafe { std::ptr::read_unaligned(base.add(idx + 2)) } >> 29) & 0x7;
                let addr_lo = unsafe { std::ptr::read_unaligned(base.add(idx + 3)) } as u64;
                let addr_hi = unsafe { std::ptr::read_unaligned(base.add(idx + 4)) } as u64;
                let dst_addr = (addr_hi << 32) | (addr_lo & !3u64);
                let data_lo = unsafe { std::ptr::read_unaligned(base.add(idx + 5)) } as u64;
                let data_hi = if payload_dwords >= 7 {
                    u64::from(unsafe { std::ptr::read_unaligned(base.add(idx + 6)) })
                } else {
                    0
                };
                if data_sel == 1 && ensure_guest_range_writable(dst_addr, 4) {
                    unsafe {
                        std::ptr::write_unaligned(dst_addr as usize as *mut u32, data_lo as u32);
                    }
                } else if data_sel == 2 && ensure_guest_range_writable(dst_addr, 8) {
                    unsafe {
                        std::ptr::write_unaligned(
                            dst_addr as usize as *mut u64,
                            (data_hi << 32) | data_lo,
                        );
                    }
                }
            }
            idx += total_dwords;
        } else if hdr == 0 {
            // NOP de relleno (padding).
            idx += 1;
        } else {
            // Tipo 0/2 o datos embebidos: avanzamos 1 dword de forma segura.
            idx += 1;
        }
    }
    (type3_packets, first_opcode)
}

/// Dispara todos los eventos `EVFILT_GRAPHICS_CORE` registrados en `GuestEqueue` tras un submit GPU.
fn signal_agc_eop_events(state: &mut HleRuntimeState) {
    for binding in &state.agc.eq_event_bindings {
        if let Some(eq) = state.sync.get_equeue(binding.equeue_handle) {
            let _ = eq.trigger_event(
                GuestEqueue::EVFILT_GRAPHICS_CORE,
                binding.event_id,
                binding.udata,
            );
        }
    }
}

/// `sceAgcDriverRegisterOwner(uint32_t *outHandle, const char *name)`.
fn hle_agc_driver_register_owner(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let out_handle = args.first().copied().unwrap_or(0);
    let handle = state.alloc_handle() as u32;
    state.agc.owners_registered = state.agc.owners_registered.saturating_add(1);
    if ensure_guest_range_writable(out_handle, 4) {
        unsafe {
            std::ptr::write_unaligned(out_handle as usize as *mut u32, handle);
        }
    }
    SCE_OK
}

/// `sceAgcDriverRegisterResource(uint32_t *outHandle, ...)`.
fn hle_agc_driver_register_resource(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let out_handle = args.first().copied().unwrap_or(0);
    let handle = state.alloc_handle() as u32;
    state.agc.resources_registered = state.agc.resources_registered.saturating_add(1);
    if ensure_guest_range_writable(out_handle, 4) {
        unsafe {
            std::ptr::write_unaligned(out_handle as usize as *mut u32, handle);
        }
    }
    SCE_OK
}

/// `sceAgcDriverAddEqEvent(SceKernelEqueue eq, int id, void *udata)` (`w2rJhmD+dsE`).
/// Suscribe una `GuestEqueue` real a los eventos de finalizacion GPU (`EVFILT_GRAPHICS_CORE`).
fn hle_agc_driver_add_eq_event(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let eq_handle = args.first().copied().unwrap_or(0);
    let event_id = args.get(1).copied().unwrap_or(0);
    let udata = args.get(2).copied().unwrap_or(0);
    if let Some(eq) = state.sync.get_equeue(eq_handle) {
        let _ = eq.add_event(GuestEqueue::EVFILT_GRAPHICS_CORE, event_id, udata);
        if !state
            .agc
            .eq_event_bindings
            .iter()
            .any(|b| b.equeue_handle == eq_handle && b.event_id == event_id)
        {
            state.agc.eq_event_bindings.push(AgcEqEventBinding {
                equeue_handle: eq_handle,
                event_id,
                udata,
            });
        }
    }
    SCE_OK
}

/// Descriptores `SceAgcDriverSubmit` verificados en `eboot.bin` (`0x16cd3c0..0x16cd490` y `0xd62514..0xd6258d`):
/// - `UglJIZjGssM` / `AhGvpITrf4M` (`SubmitDcb`): `RDI = &desc`, donde `desc = { u64 cmd_ptr; u32 size_dwords; u8 flag; }`.
/// - `gSRnr79F8tQ` (`SubmitAcb`): `RDI = queue_flags`, `RSI = &desc` con el mismo layout.
fn read_agc_submit_desc(desc_ptr: u64, fallback_size: u64) -> (u64, u32) {
    if ensure_guest_range_writable(desc_ptr, 16) {
        let cmd_ptr = unsafe { std::ptr::read_unaligned(desc_ptr as usize as *const u64) };
        let size_dwords = unsafe { std::ptr::read_unaligned((desc_ptr + 8) as usize as *const u32) };
        // Si `cmd_ptr` parece direccion valida de usuario (> 64 KiB) y `size_dwords` es razonable,
        // interpretamos el struct real `{ cmd_ptr, size_dwords }` -> `size_dwords * 4` bytes.
        if cmd_ptr >= 0x10000 && size_dwords > 0 && size_dwords <= 0x0040_0000 {
            return (cmd_ptr, size_dwords.saturating_mul(4));
        }
    }
    (desc_ptr, fallback_size as u32)
}

/// `sceAgcDriverSubmitDcb(const SceAgcDriverSubmit *desc)` (`UglJIZjGssM` y variante `AhGvpITrf4M`).
/// Registra el envio de un Draw Command Buffer, inspecciona paquetes PM4 Type-3 y senaliza EOP.
fn hle_agc_driver_submit_dcb(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let arg0 = args.first().copied().unwrap_or(0);
    let arg1 = args.get(1).copied().unwrap_or(0);
    let (cmd_addr, size_bytes) = read_agc_submit_desc(arg0, arg1);
    let (pm4_packets, first_opcode) = inspect_pm4_command_buffer(cmd_addr, size_bytes);
    state.agc.dcb_submits = state.agc.dcb_submits.saturating_add(1);
    state.agc.total_cmd_bytes = state.agc.total_cmd_bytes.saturating_add(u64::from(size_bytes));
    state.agc.pm4_packets_parsed = state.agc.pm4_packets_parsed.saturating_add(u64::from(pm4_packets));
    if state.agc.recent_submits.len() >= 32 {
        state.agc.recent_submits.remove(0);
    }
    state.agc.recent_submits.push(AgcCommandSubmitRecord {
        is_async_compute: false,
        cmd_addr,
        size_bytes,
        pm4_type3_packets: pm4_packets,
        first_pm4_opcode: first_opcode,
    });
    signal_agc_eop_events(state);
    SCE_OK
}

/// `sceAgcDriverSubmitAcb(uint32_t pipe_flags, const SceAgcDriverSubmit *desc)` (`gSRnr79F8tQ`).
/// Registra el envio de un Async Compute Buffer, inspecciona paquetes PM4 y senaliza EOP.
fn hle_agc_driver_submit_acb(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let arg0 = args.first().copied().unwrap_or(0);
    let arg1 = args.get(1).copied().unwrap_or(0);
    let arg2 = args.get(2).copied().unwrap_or(0);
    let (cmd_addr, size_bytes) = if arg0 < 0x10000 {
        read_agc_submit_desc(arg1, arg2)
    } else {
        read_agc_submit_desc(arg0, arg1)
    };
    let (pm4_packets, first_opcode) = inspect_pm4_command_buffer(cmd_addr, size_bytes);
    state.agc.acb_submits = state.agc.acb_submits.saturating_add(1);
    state.agc.total_cmd_bytes = state.agc.total_cmd_bytes.saturating_add(u64::from(size_bytes));
    state.agc.pm4_packets_parsed = state.agc.pm4_packets_parsed.saturating_add(u64::from(pm4_packets));
    if state.agc.recent_submits.len() >= 32 {
        state.agc.recent_submits.remove(0);
    }
    state.agc.recent_submits.push(AgcCommandSubmitRecord {
        is_async_compute: true,
        cmd_addr,
        size_bytes,
        pm4_type3_packets: pm4_packets,
        first_pm4_opcode: first_opcode,
    });
    signal_agc_eop_events(state);
    SCE_OK
}

/// `sceAgcDriverSetFlip(int videoOutHandle, int bufferIndex, uint32_t flipMode, int64_t flipArg)`.
fn hle_agc_driver_set_flip(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let port_handle = args.first().copied().unwrap_or(0) as i32;
    let buffer_index = args.get(1).copied().unwrap_or(0) as i32;
    let flip_arg = args.get(3).copied().unwrap_or(0) as i64;
    state.flip_count = state.flip_count.saturating_add(1);
    let elapsed = state.elapsed_micros();
    state.video_out.record_flip(port_handle, buffer_index, flip_arg, elapsed, &state.sync);
    signal_agc_eop_events(state);
    SCE_OK
}

/// Handlers seguros de diagnostico/registro para los 3 NIDs auxiliares de `libSceAgcDriver`
/// importados por `eboot.bin` (`AhGvpITrf4M`, `XlNp7jzGiPo`, `MM4IZSEYytQ`).
fn hle_agc_driver_aux_safe(_state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    SCE_OK
}

const fn implemented_entry(
    nid: &'static str,
    symbol_name: &'static str,
    handler: fn(&mut HleRuntimeState, &[u64]) -> u64,
) -> HleStubEntry {
    HleStubEntry {
        module: MODULE,
        nid,
        symbol_name,
        implemented: true,
        handler,
    }
}

const fn stub_entry(nid: &'static str) -> HleStubEntry {
    HleStubEntry {
        module: MODULE,
        nid,
        symbol_name: "",
        implemented: false,
        handler: stub_return_zero,
    }
}

/// NIDs de `libSceAgcDriver` (8 de `eboot.bin` + 28 adicionales de `libSceAgc.sprx`;
/// `gSRnr79F8tQ` aparece en ambos y se registra una sola vez = 36 NIDs unicos).
pub const AGC_DRIVER_ENTRIES: &[HleStubEntry] = &[
    // 8 NIDs importados por `eboot.bin` (todos con handler especifico en Fase 8)
    implemented_entry("UglJIZjGssM", "sceAgcDriverSubmitDcb", hle_agc_driver_submit_dcb),
    implemented_entry("AhGvpITrf4M", "sceAgcDriverSubmitDcbHigh_hle", hle_agc_driver_submit_dcb),
    implemented_entry("gSRnr79F8tQ", "sceAgcDriverSubmitAcb", hle_agc_driver_submit_acb),
    implemented_entry("w2rJhmD+dsE", "sceAgcDriverAddEqEvent", hle_agc_driver_add_eq_event),
    implemented_entry(
        "X-Nm5KLREeg",
        "sceAgcDriverRegisterOwner",
        hle_agc_driver_register_owner,
    ),
    implemented_entry(
        "W5z4eZrjEas",
        "sceAgcDriverRegisterResource",
        hle_agc_driver_register_resource,
    ),
    implemented_entry("XlNp7jzGiPo", "sceAgcDriverResourceAux1_hle", hle_agc_driver_aux_safe),
    implemented_entry("MM4IZSEYytQ", "sceAgcDriverResourceAux2_hle", hle_agc_driver_aux_safe),
    // 28 NIDs adicionales observados en la tabla propia de `libSceAgc.sprx`
    stub_entry("VhLnEiTuuWo"),
    stub_entry("-vc-xL+G8u0"),
    stub_entry("zmw2uVSEj94"),
    stub_entry("+b34-CLWc0s"),
    stub_entry("LEnn-4ARRJM"),
    stub_entry("2PrsbRYyZi4"),
    implemented_entry("cwbxjPSJ7WQ", "sceAgcDriverSetFlip", hle_agc_driver_set_flip),
    stub_entry("0MtUJ3BpGhE"),
    stub_entry("u8BkdHb1+Po"),
    stub_entry("gyVTZWyySpM"),
    stub_entry("UM9b9NunSrE"),
    stub_entry("WNyjOWq8-Vk"),
    stub_entry("i6bfTi13ApA"),
    stub_entry("k8rLr8nq-hE"),
    stub_entry("AU87qNukGi4"),
    stub_entry("aCfbPzyjU90"),
    stub_entry("kAPt2J4U3v8"),
    stub_entry("oFb2hMcoJa4"),
    stub_entry("xDPdCurOujQ"),
    stub_entry("KtIXf8La96k"),
    stub_entry("UM8rn9hRWrY"),
    stub_entry("lYz7vbL4W4A"),
    stub_entry("nR6xhiFsOoc"),
    stub_entry("SFB48L57OKQ"),
    stub_entry("yuO+lNrj+Do"),
    stub_entry("Um-jkyDy9rI"),
    stub_entry("HMnVBVUyajk"),
    stub_entry("+ADiO6FQvEA"),
];

/// Registra los 36 NIDs unicos de `libSceAgcDriver` en el despachador HLE.
pub fn register(dispatcher: &mut HleDispatcher) {
    dispatcher.register_entries(AGC_DRIVER_ENTRIES);
}
