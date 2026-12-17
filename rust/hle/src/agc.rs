//! Implementacion HLE con estado real y telemetria para `libSceAgc` (71 NIDs importados en `eboot.bin`).
//!
//! En PS5, `libSceAgc` es la interfaz de alto nivel sobre la GPU RDNA2 (tablas de propiedades
//! internas de registros, shaders, estado grafico y command buffers).
//!
//! ### Resolucion de la frontera `offset=0x16c2884` (`R9=0xffffffff`) — Fase 8
//! En Fase 6/7 `hle_agc_get_config_table` (`libSceAgc::2JtWUUiYBXs`) devolvia una tabla con
//! `count = 0` en `[rax + 0x38]`. Cuando el inicializador de registros AGC de `eboot.bin`
//! (`0x16cbf10..0x16cd2d0`) buscaba los 51 hashes de propiedades hardware en esa tabla vacia,
//! rellenaba los globales de registros AGC (`0x20945a8..0x20948e0`) con el centinela
//! `-1` (`0xffffffffffffffff`). Mas adelante, `0xa731e0` componia un registro
//! `sce::Agc::Register { u32 m_offset, u32 m_data }` haciendo `OR` con `[0x2094640]` y pasaba
//! `m_offset = 0xffffffff` a `StateBuffer::setState` (`0x16c2800`), que indexaba el array sombra
//! mediante `mov r10d, [rdi + r9*4]` en `0x16c2884` (`rdi - 4` -> fallo de lectura).
//!
//! En Fase 8 poblamos realmente los 51 hashes con sus bloques exactos de `8`, `16`, `32` y `136`
//! bytes en `GuestAllocator`, asignando offsets de registro sombra seguros y acotados (`1..=60`)
//! en lugar de `0xffffffff`, de modo que `0x16cbf10` inicialice todos los globales AGC sin
//! centinelas invalidos y `0x16c2884` acceda siempre dentro del array sombra del contexto.

use std::collections::BTreeSet;

use crate::dispatcher::{HleDispatcher, HleRuntimeState, HleStubEntry, stub_return_zero};
use crate::guest_heap::{ensure_guest_range_readable, ensure_guest_range_writable};
use crate::pm4::Pm4Tracker;

const MODULE: &str = "libSceAgc";

/// Metadatos de un shader real `sce::Agc::Shader` capturado por `libSceAgc::f3dg2CSgRKY`.
///
/// Se usa tanto para cruzar direcciones de programa RDNA2 reconstruidas por el decodificador
/// PM4 (`SPI_SHADER_PGM_*` / `COMPUTE_PGM_*`) como para la auditoria en seco contra
/// `yotei-shader-lifter` en Fase 9.
#[derive(Debug, Clone, Copy, Default)]
pub struct AgcShaderRecord {
    pub shader_obj: u64,
    pub header_ptr: u64,
    pub code_ptr: u64,
    pub code_size: u32,
    pub stage: u8,
    pub valid_agc_header: bool,
}

/// Entrada de registro de evento GPU (`sceAgcDriverAddEqEvent`) asociada a una `GuestEqueue`.
#[derive(Debug, Clone, Copy)]
pub struct AgcEqEventBinding {
    pub equeue_handle: u64,
    pub event_id: u64,
    pub udata: u64,
}

/// Registro resumido de un command buffer enviado al driver GPU (`SubmitDcb` / `SubmitAcb`).
#[derive(Debug, Clone, Copy)]
pub struct AgcCommandSubmitRecord {
    pub is_async_compute: bool,
    pub cmd_addr: u64,
    pub size_bytes: u32,
    pub pm4_type3_packets: u32,
    pub first_pm4_opcode: u8,
}

/// Estado persistente y telemetria de `libSceAgc` + `libSceAgcDriver` dentro de `HleRuntimeState`.
#[derive(Debug, Default)]
pub struct AgcState {
    /// Numero de entradas reales pobladas en la tabla de propiedades `2JtWUUiYBXs`.
    pub config_table_entries: u32,
    /// Numero de shaders creados mediante `libSceAgc::f3dg2CSgRKY`.
    pub shaders_created: u64,
    /// Numero de owners registrados via `sceAgcDriverRegisterOwner`.
    pub owners_registered: u64,
    /// Numero de recursos registrados via `sceAgcDriverRegisterResource`.
    pub resources_registered: u64,
    /// Numero de envios de Draw Command Buffer (`sceAgcDriverSubmitDcb`).
    pub dcb_submits: u64,
    /// Numero de envios de Async Compute Buffer (`sceAgcDriverSubmitAcb`).
    pub acb_submits: u64,
    /// Bytes totales recibidos en command buffers DCB/ACB.
    pub total_cmd_bytes: u64,
    /// Paquetes PM4 Type-3 validos contabilizados al inspeccionar los command buffers.
    pub pm4_packets_parsed: u64,
    /// Numero de invocaciones a `sceAgcSuspendPoint` (`h9z6+0hEydk`).
    pub suspend_points: u64,
    /// Colas `GuestEqueue` suscritas a eventos EOP/GPU via `sceAgcDriverAddEqEvent`.
    pub eq_event_bindings: Vec<AgcEqEventBinding>,
    /// Historial acotado (ultimos 32) de command buffers enviados para diagnostico forense.
    pub recent_submits: Vec<AgcCommandSubmitRecord>,
    /// Catalogo de shaders `sce::Agc::Shader` creados por el motor (capado a 4096 entradas).
    pub shader_catalog: Vec<AgcShaderRecord>,
    /// Conjunto de direcciones de codigo de shader (exactas y alineadas a 256 B) para cruce O(log n) con PM4.
    pub shader_code_addrs: BTreeSet<u64>,
    /// Decodificador y maquina de estados PM4 Type-3 RDNA2 (Fase 9).
    pub pm4: Pm4Tracker,
}

/// Los 51 pares `(hash_u32, tamano_en_bytes)` leidos por el inicializador de propiedades
/// AGC de `eboot.bin` en `0x16cbf10..0x16cd2d0`.
///
/// Cada entrada de 12 bytes en `[table + 0x30]` sigue el formato `{ u32 hash, u32 slot_ref, u32 pad }`.
/// El codigo del juego extrae `sub_idx = slot_ref & 3` y `ptr = subtable[sub_idx][(slot_ref & 0x3fc) >> 2]`,
/// y lee `8` (`mov`), `16` (`vmovdqu xmm`), `32` (`vmovdqu ymm`) o `136` bytes (`4x ymm + u64`).
pub const AGC_CONFIG_HASHES: &[(u32, usize)] = &[
    (0xe24f_806d, 8),
    (0xa6d1_2629, 8),
    (0x0bc6_5da4, 8),
    (0x9e5a_d592, 8),
    (0x9e82_6b50, 8),
    (0xdc48_4f18, 8),
    (0xab64_b23b, 8),
    (0x53c3_9964, 8),
    (0x0139_6b11, 8),
    (0x7d42_019a, 8),
    (0x6de4_c312, 8),
    (0x5100_100c, 8),
    (0x5995_8bba, 8),
    (0x0c06_f17c, 8),
    (0x7d13_7765, 8),
    (0x12f8_54ac, 8),
    (0x25c7_0d9c, 8),
    (0x3881_201e, 8),
    (0x09af_ddaf, 8),
    (0x4370_7db8, 8),
    (0xf6ae_26ba, 8),
    (0xce83_1b94, 8),
    (0x5cc7_2a74, 8),
    (0x2e41_8b83, 8),
    (0xa00d_0c8d, 8),
    (0x1448_32fb, 8),
    (0x9016_faf1, 8),
    (0x7620_f1e9, 8),
    (0xd077_1662, 16),
    (0x5c66_37cd, 16),
    (0x43fb_d769, 32),
    (0xef55_0356, 8),
    (0x8f52_e279, 16),
    (0x1f2d_8149, 16),
    (0xb260_9506, 8),
    (0x4413_c6f9, 16),
    (0x6709_6014, 136),
    (0x88f5_e915, 16),
    (0x9181_06bb, 16),
    (0x9e5c_fb8a, 16),
    (0x95f0_e7ac, 32),
    (0xb48c_bab2, 16),
    (0x05bb_3bc6, 16),
    (0x94fa_ba07, 16),
    (0x38e9_2c91, 136),
    (0x0b17_7b43, 16),
    (0xb262_19ca, 8),
    (0xb2f8_6101, 8),
    (0xaaa9_64b9, 32),
    (0x7690_af6f, 136),
    (0x078d_7060, 16),
];

/// Construye y devuelve la tabla de propiedades AGC de `libSceAgc::2JtWUUiYBXs`
/// poblada con los 51 hashes reales en `GuestAllocator`.
///
/// Layout de la tabla (`table_ptr`):
/// - `[table + 0x00 .. +0x18]`: 4 punteros a subtablas de 256 punteros `u64` (2048 B c/u).
/// - `[table + 0x30]`: puntero al array de `51` entradas de 12 B `{ u32 hash, u32 slot_ref, u32 pad }`.
/// - `[table + 0x38]`: `u32 count = 51`.
///
/// Para la entrada `i`, usamos `slot_ref = (i as u32) << 2` (subtabla 0, indice `i`).
/// En el bloque apuntado por `subtable[0][i]` escribimos pares `sce::Agc::Register`
/// `{ u32 m_offset, u32 m_data }` con `m_offset` en `[1..=60]` y `m_data = 0`, evitando que
/// `0x16cbf10` rellene los globales con `-1` (`0xffffffff`) y evitando cualquier acceso fuera
/// de rango en `StateBuffer::setState` (`mov r10d, [rdi + r9*4]` en `0x16c2884`).
pub fn hle_agc_get_config_table(state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    if state.agc_config_table_ptr != 0 {
        return state.agc_config_table_ptr;
    }

    let count = AGC_CONFIG_HASHES.len();
    let table_ptr = state.guest_heap.alloc(128, 64);
    let entries_ptr = state.guest_heap.alloc(count * 12 + 64, 16);
    if table_ptr == 0 || entries_ptr == 0 {
        return 0;
    }

    // 4 subtablas de 256 entradas de 8 bytes (2048 B c/u), suficientes para `slot_ref & 0x3fc`.
    let mut subtables = [0u64; 4];
    for slot in &mut subtables {
        let sub = state.guest_heap.alloc(256 * 8, 64);
        if sub == 0 {
            return 0;
        }
        *slot = sub;
    }

    unsafe {
        let ptrs = table_ptr as usize as *mut u64;
        for (i, &sub) in subtables.iter().enumerate() {
            std::ptr::write_unaligned(ptrs.add(i), sub);
        }
        // +0x30 (indice 6 de u64): puntero al array de entradas de 12 bytes.
        std::ptr::write_unaligned(ptrs.add(6), entries_ptr);
        // +0x38 (indice 7 de u64): `u32 count = 51`.
        std::ptr::write_unaligned(ptrs.add(7), count as u64);

        let sub0 = subtables[0] as usize as *mut u64;
        let entries_base = entries_ptr as usize as *mut u8;

        for (idx, &(hash, size_bytes)) in AGC_CONFIG_HASHES.iter().enumerate() {
            // Alineamos a 32 bytes para lecturas AVX (`vmovdqu ymm`).
            let alloc_sz = size_bytes.max(32);
            let payload_ptr = state.guest_heap.alloc(alloc_sz, 32);
            if payload_ptr == 0 {
                continue;
            }
            // Cada registro AGC de 64 bits tiene `{ u32 m_offset, u32 m_data }`.
            // Elegimos offsets de registro sombra pequenos (`1..=60`) distintos de `0xffffffff`
            // y dentro del array sombra de `StateBuffer` (`[rdi + r9*4]`).
            let u64_words = size_bytes / 8;
            let p64 = payload_ptr as usize as *mut u64;
            for w in 0..u64_words {
                let reg_offset = 1u32 + (((idx + w) % 60) as u32);
                let reg_pair = u64::from(reg_offset); // m_offset = reg_offset, m_data = 0
                std::ptr::write_unaligned(p64.add(w), reg_pair);
            }

            // Enlazamos `subtable[0][idx] = payload_ptr` y `slot_ref = (idx << 2) | 0`.
            std::ptr::write_unaligned(sub0.add(idx), payload_ptr);
            let entry_off = idx * 12;
            let slot_ref = (idx as u32) << 2;
            std::ptr::write_unaligned(entries_base.add(entry_off) as *mut u32, hash);
            std::ptr::write_unaligned(entries_base.add(entry_off + 4) as *mut u32, slot_ref);
            std::ptr::write_unaligned(entries_base.add(entry_off + 8) as *mut u32, 0u32);
        }
    }

    state.agc_config_table_ptr = table_ptr;
    state.agc.config_table_entries = count as u32;
    table_ptr
}

/// `libSceAgc::23LRUSvYu1M(out_state, version_or_mode)`:
/// Invocada justo antes de `2JtWUUiYBXs` en `0x16cd329` (`rdi = &g_agc_state, rsi = 0xd`).
fn hle_agc_init_runtime(_state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    0
}

/// `libSceAgc::f3dg2CSgRKY(Shader** outShader, const void* header, const void* code)`:
/// Aloja un descriptor `sce::Agc::Shader` (512 B alineados a 16) en `GuestAllocator` con
/// sub-estructuras validas verificadas en `eboot.bin` (`0x16b4e19` y `0x16c9c30..0x16c9d45`):
/// - `[shader + 0x00]`: puntero `header` (`rsi`)
/// - `[shader + 0x08]`: puntero `m_specials` (`+0x100` del bloque), donde `*[m_specials+0x00]`
///   apunta a `m_specials_meta` (`+0x180`, con `0xffff` en `+0x10` y `+0x14`) y `+0x28` es `u16`.
/// - `[shader + 0x10]`: puntero `code` (`rdx`)
/// - `[shader + 0x18]` / `[shader + 0x20]`: arrays vacios de registros SH/CX (`+0x5b/+0x5c = 0`)
/// - `[shader + 0x28]`: puntero `m_stage_info` (`+0x140`, `u16` en `+0x14` y `+0x16`)
/// - `[shader + 0x30]`: puntero auxiliar (`+0x1c0`)
/// - `[shader + 0x44]`: `u32` tamano del binario de shader (`256`)
fn hle_agc_create_shader(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let out_shader_ptr = args.first().copied().unwrap_or(0);
    let header_ptr = args.get(1).copied().unwrap_or(0);
    let code_ptr = args.get(2).copied().unwrap_or(0);
    let shader_obj = state.guest_heap.alloc(512, 16);
    if shader_obj == 0 {
        return 0x8A6C_0001;
    }
    let specials_ptr = shader_obj + 0x100;
    let stage_info_ptr = shader_obj + 0x140;
    let specials_meta_ptr = shader_obj + 0x180;
    let aux_ptr = shader_obj + 0x1c0;
    // Extraemos `m_stage` (+0x5a) y `m_codeSize` (+0x44) de la cabecera real AGC (`"1234"`)
    // cuando `header_ptr` es legible. Sin `m_stage` real (p. ej. `2` para PS), el motor salta
    // `libSceAgc::D9sr1xGUriE` en `0xa74f9a` y pasa basura de pila a `StateBuffer::setState`.
    let mut shader_stage: u8 = 0;
    let mut code_size: u32 = 256;
    let mut valid_agc_header = false;
    if ensure_guest_range_readable(header_ptr, 0x60) {
        unsafe {
            let hdr = header_ptr as usize as *const u8;
            let magic = std::ptr::read_unaligned(hdr as *const u32);
            if magic == 0x3433_3231 {
                valid_agc_header = true;
                shader_stage = std::ptr::read_unaligned(hdr.add(0x5a));
                let hdr_code_sz = std::ptr::read_unaligned(hdr.add(0x44) as *const u32);
                if hdr_code_sz > 0 && hdr_code_sz <= 16 * 1024 * 1024 {
                    code_size = hdr_code_sz;
                }
            }
        }
    }
    unsafe {
        let base = shader_obj as usize as *mut u8;
        std::ptr::write_unaligned(base.add(0x00) as *mut u64, header_ptr);
        std::ptr::write_unaligned(base.add(0x08) as *mut u64, specials_ptr);
        std::ptr::write_unaligned(base.add(0x10) as *mut u64, code_ptr);
        std::ptr::write_unaligned(base.add(0x18) as *mut u64, aux_ptr);
        std::ptr::write_unaligned(base.add(0x20) as *mut u64, aux_ptr);
        std::ptr::write_unaligned(base.add(0x28) as *mut u64, stage_info_ptr);
        std::ptr::write_unaligned(base.add(0x30) as *mut u64, aux_ptr);
        std::ptr::write_unaligned(base.add(0x44) as *mut u32, code_size);
        std::ptr::write_unaligned(base.add(0x5a), shader_stage);
        // `m_specials`: +0x00 apunta a `specials_meta_ptr`, +0x28 = 0.
        std::ptr::write_unaligned(base.add(0x100) as *mut u64, specials_meta_ptr);
        // `specials_meta` (+0x180..+0x1c0): todos los offsets u16 de user-data/SRT/CB/SRV/UAV
        // inicializados a `0xffff` (centinela AGC de slot ausente; evita AV en 0x16bd0a6 y 0x16c9c80).
        std::ptr::write_bytes(base.add(0x180), 0xff, 64);
        if ensure_guest_range_writable(out_shader_ptr, 8) {
            std::ptr::write_unaligned(out_shader_ptr as usize as *mut u64, shader_obj);
        }
    }
    state.agc.shaders_created = state.agc.shaders_created.saturating_add(1);
    if state.agc.shader_catalog.len() < 4096 {
        state.agc.shader_catalog.push(AgcShaderRecord {
            shader_obj,
            header_ptr,
            code_ptr,
            code_size,
            stage: shader_stage,
            valid_agc_header,
        });
    }
    if code_ptr >= 0x10000 {
        state.agc.shader_code_addrs.insert(code_ptr);
        state.agc.shader_code_addrs.insert(code_ptr & !0xFFu64);
    }
    0
}

/// `sceAgcSuspendPoint()` (`h9z6+0hEydk`): punto cooperativo de suspension de GPU en PS5.
/// Contabiliza el hito y retorna `SCE_OK` sin bloquear.
fn hle_agc_suspend_point(state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    state.agc.suspend_points = state.agc.suspend_points.saturating_add(1);
    0
}

/// Auxiliar para reservar y escribir dwords PM4 en un `sce::Agc::CommandBuffer` invitado.
/// Devuelve la direccion de inicio del paquete emitido (o `0` si el buffer no es valido).
///
/// Layout verificado en `eboot.bin` (`0xb32bb8..0xb32c75`) y `libSceAgc.sprx`:
/// - `[cmdbuf + 0x00]`: `begin_ptr`
/// - `[cmdbuf + 0x08]`: `end_ptr` / cabecera auxiliar
/// - `[cmdbuf + 0x10]`: `curr_ptr` (cursor de escritura alineado a 4 B)
/// - `[cmdbuf + 0x18]`: `limit_ptr` (fin del chunk actual)
/// - `[cmdbuf + 0x30]`: `reserved_dwords` (`u32`)
fn emit_pm4_dwords(cmdbuf_ptr: u64, dwords: &[u32]) -> u64 {
    if dwords.is_empty() || !ensure_guest_range_writable(cmdbuf_ptr, 32) {
        return 0;
    }
    let bytes = dwords.len().saturating_mul(4) as u64;
    unsafe {
        let p = cmdbuf_ptr as usize as *mut u64;
        let begin_ptr = std::ptr::read_unaligned(p.add(0));
        let end_ptr = std::ptr::read_unaligned(p.add(1));
        let raw_curr = std::ptr::read_unaligned(p.add(2));
        let limit_ptr = std::ptr::read_unaligned(p.add(3));
        let curr_ptr = (raw_curr.wrapping_add(3)) & !3u64;
        let bound = if limit_ptr >= curr_ptr {
            limit_ptr
        } else {
            end_ptr
        };
        if curr_ptr < 0x10000
            || (begin_ptr != 0 && curr_ptr < begin_ptr)
            || bound < curr_ptr
            || bound - curr_ptr < bytes
            || !ensure_guest_range_writable(curr_ptr, bytes as usize)
        {
            return 0;
        }
        let dst = curr_ptr as usize as *mut u32;
        for (i, &dw) in dwords.iter().enumerate() {
            std::ptr::write_unaligned(dst.add(i), dw);
        }
        std::ptr::write_unaligned(p.add(2), curr_ptr + bytes);
        curr_ptr
    }
}

/// Codigo de error AGC estandar cuando un parcheador recibe un paquete con opcode inesperado.
const SCE_AGC_ERROR_INVALID_PACKET: u64 = 0x8A6C_000C;

/// `libSceAgc::eZ4+17OQz4Q` e `i1jyy49AjXU(cmdbuf, engine/dst_sel, write_policy, dst_addr, src_ptr, num_dwords)`:
/// Emite un paquete PM4 Type-3 `WRITE_DATA` (`IT_OPCODE = 0x37`) en el `CommandBuffer`.
/// Verificado en `libSceAgc.sprx` (`0x00f10` y `0x049b0`) y `eboot.bin` (`0x16c478b`, `0x16c4a48`):
/// - `dw0`: `0xC000_3700 | ((num_dwords + 2) << 16)`
/// - `dw1`: control con `dst_sel = 5` (memory_sync) en bits `[11:8]` y `wr_confirm = 1` en bit `20`
/// - `dw2..dw3` (`pkt+0x08`): direccion destino de 64 bits (parcheable por `fPSCdQxgpSw`)
/// - `dw4..`: `num_dwords` palabras copiadas desde `src_ptr`.
fn hle_agc_emit_write_data(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let cmdbuf_ptr = args.first().copied().unwrap_or(0);
    let dst_addr = args.get(3).copied().unwrap_or(0);
    let src_ptr = args.get(4).copied().unwrap_or(0);
    let raw_count = args.get(5).copied().unwrap_or(2) as usize;
    let num_dwords = if raw_count == 0 { 2 } else { raw_count.min(256) };

    let mut payload_words = vec![0u32; num_dwords];
    let src_bytes = num_dwords.saturating_mul(4);
    if src_ptr >= 0x10000 && crate::guest_heap::ensure_guest_range_readable(src_ptr, src_bytes) {
        unsafe {
            std::ptr::copy_nonoverlapping(
                src_ptr as usize as *const u32,
                payload_words.as_mut_ptr(),
                num_dwords,
            );
        }
    } else if num_dwords >= 1 {
        payload_words[0] = src_ptr as u32;
        if num_dwords >= 2 {
            payload_words[1] = (src_ptr >> 32) as u32;
        }
    }

    // `count = (3 + num_dwords) - 1 = num_dwords + 2`.
    let count_field = ((num_dwords as u32).saturating_add(2) & 0x3FFF) << 16;
    let mut pkt = Vec::with_capacity(4 + num_dwords);
    pkt.push(0xC000_3700 | count_field);
    // `dst_sel = 5` (memory sync, bits[11:8]) + `wr_confirm = 1` (bit 20).
    pkt.push(0x0010_0500);
    pkt.push((dst_addr & 0xFFFF_FFFC) as u32);
    pkt.push((dst_addr >> 32) as u32);
    pkt.extend_from_slice(&payload_words);

    let emitted = emit_pm4_dwords(cmdbuf_ptr, &pkt);
    // Fallback defensivo si el CommandBuffer no tiene chunk valido pero la direccion destino
    // ya es conocida: evitamos dejar spin-waits bloqueados en CPU.
    if emitted == 0 && dst_addr >= 0x10000 && ensure_guest_range_writable(dst_addr, src_bytes) {
        unsafe {
            std::ptr::copy_nonoverlapping(
                payload_words.as_ptr(),
                dst_addr as usize as *mut u32,
                num_dwords,
            );
        }
    }
    emitted
}

/// `libSceAgc::wr23dPKyWc0(cmdbuf, event_type, cache_op, ..., dst_addr, data_sel, value64, ..., int_sel, int_ctxid)`:
/// Emite un paquete PM4 Type-3 `RELEASE_MEM` (`IT_OPCODE = 0x49`, 8 dwords) verificado en
/// `libSceAgc.sprx` (`0x02700..0x028b0`) y `eboot.bin` (`0x8fea9d`, `0x11c07bc`, `0x16c47bb`).
/// - `dw2` (`pkt+0x08`): `data_sel` en bits `[31:29]` e `int_sel` en bits `[26:24]`.
/// - `dw3..dw4` (`pkt+0x0C..+0x10`): direccion del GPU label (parcheable por `0fWWK5uG9rQ`).
/// - `args[6]` (`stack[0]`): `data_sel` (`1` = 32-bit, `2` = 64-bit, `3` = timestamp).
/// - `args[7]` (`stack[1]`): valor inmediato de 32/64 bits.
/// - `args[10]` (`stack[4]`): `int_sel` (`0` = sin interrupcion, `2` = EOP tras confirmar escritura).
/// - `args[11]` (`stack[5]`): `int_ctxid` guardado en `dw7` (`pkt+0x1C`).
fn hle_agc_emit_release_mem_direct(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let cmdbuf_ptr = args.first().copied().unwrap_or(0);
    let event_type = args.get(1).copied().unwrap_or(0x28) as u32;
    let label_ptr = args.get(5).copied().unwrap_or(0);
    let raw_data_sel = (args.get(6).copied().unwrap_or(2) as u32) & 0x7;
    let data_sel = if raw_data_sel == 0 { 2 } else { raw_data_sel };
    let value64 = args.get(7).copied().unwrap_or(0);
    let int_sel = (args.get(10).copied().unwrap_or(0) as u32) & 0x7;
    let int_ctxid = args.get(11).copied().unwrap_or(0) as u32;
    let pkt: [u32; 8] = [
        0xC006_4900,
        event_type,
        (data_sel << 29) | (int_sel << 24),
        (label_ptr & 0xFFFF_FFFC) as u32,
        (label_ptr >> 32) as u32,
        (value64 & 0xFFFF_FFFF) as u32,
        (value64 >> 32) as u32,
        int_ctxid,
    ];
    let emitted = emit_pm4_dwords(cmdbuf_ptr, &pkt);
    if emitted == 0 && label_ptr >= 0x10000 {
        match data_sel {
            1 if ensure_guest_range_writable(label_ptr, 4) => unsafe {
                std::ptr::write_unaligned(label_ptr as usize as *mut u32, value64 as u32);
            },
            2 if ensure_guest_range_writable(label_ptr, 8) => unsafe {
                std::ptr::write_unaligned(label_ptr as usize as *mut u64, value64);
            },
            3 | 4 if ensure_guest_range_writable(label_ptr, 8) => unsafe {
                std::ptr::write_unaligned(
                    label_ptr as usize as *mut u64,
                    state.elapsed_micros(),
                );
            },
            _ => {}
        }
    }
    emitted
}

/// `libSceAgc::-HOOCn0JY48(cmdbuf, regs_addr, num_regs)`:
/// Emite `LOAD_CONTEXT_REG_INDEX` (`0x63`, 5 dwords, modo directo de pares `{offset, data}`)
/// y devuelve el puntero al paquete emitido en `CommandBuffer` (verificado en `libSceAgc.sprx` `0x04d10`).
fn hle_agc_emit_load_cx_reg_index(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let cmdbuf_ptr = args.first().copied().unwrap_or(0);
    let regs_addr = args.get(1).copied().unwrap_or(0);
    let num_regs = (args.get(2).copied().unwrap_or(0) as u32) & 0x3FFF;
    let pkt: [u32; 5] = [
        0xC003_6300,
        (regs_addr & 0xFFFF_FFFC) as u32,
        (regs_addr >> 32) as u32,
        0x8000_0000,
        num_regs,
    ];
    emit_pm4_dwords(cmdbuf_ptr, &pkt)
}

/// `libSceAgc::ZvwO9euwYzc(cmdbuf, regs_addr, num_regs)`:
/// Emite `LOAD_SH_REG_INDEX` (`0x9F`, 5 dwords, modo directo de pares `{offset, data}`)
/// y devuelve el puntero al paquete emitido en `CommandBuffer` (verificado en `libSceAgc.sprx` `0x041a0`).
fn hle_agc_emit_load_sh_reg_index(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let cmdbuf_ptr = args.first().copied().unwrap_or(0);
    let regs_addr = args.get(1).copied().unwrap_or(0);
    let num_regs = (args.get(2).copied().unwrap_or(0) as u32) & 0x3FFF;
    let pkt: [u32; 5] = [
        0xC003_9F00,
        (regs_addr & 0xFFFF_FFFC) as u32,
        (regs_addr >> 32) as u32,
        0x8000_0000,
        num_regs,
    ];
    emit_pm4_dwords(cmdbuf_ptr, &pkt)
}

/// Auxiliar comun para `Qrj4c+61z4A` (`0x63`) y `vcmNN+AAXnY` (`0x9F`): actualiza la direccion
/// de 64 bits de la tabla de registros en `pkt+0x04..+0x08`.
fn patch_load_reg_index_addr(pkt_ptr: u64, new_addr: u64, expected_opcode: u8) -> u64 {
    if !ensure_guest_range_writable(pkt_ptr, 12) {
        return SCE_AGC_ERROR_INVALID_PACKET;
    }
    unsafe {
        let p = pkt_ptr as usize as *mut u32;
        let hdr = std::ptr::read_unaligned(p);
        if ((hdr >> 8) & 0xFF) as u8 != expected_opcode {
            return SCE_AGC_ERROR_INVALID_PACKET;
        }
        let old_lo = std::ptr::read_unaligned(p.add(1));
        let patched_lo = (old_lo & 0x3) | ((new_addr as u32) & !0x3u32);
        std::ptr::write_unaligned(p.add(1), patched_lo);
        std::ptr::write_unaligned(p.add(2), (new_addr >> 32) as u32);
    }
    0
}

/// Auxiliar comun para `z2duB-hHQSM` (`0x63`) y `d-6uF9sZDIU` (`0x9F`): suma `delta` al
/// numero de registros del paquete `LOAD_*_REG_INDEX` en `pkt+0x10`.
fn patch_load_reg_index_count(pkt_ptr: u64, delta: u32, expected_opcode: u8) -> u64 {
    if !ensure_guest_range_writable(pkt_ptr, 20) {
        return SCE_AGC_ERROR_INVALID_PACKET;
    }
    unsafe {
        let p = pkt_ptr as usize as *mut u32;
        let hdr = std::ptr::read_unaligned(p);
        if ((hdr >> 8) & 0xFF) as u8 != expected_opcode {
            return SCE_AGC_ERROR_INVALID_PACKET;
        }
        let old_cnt = std::ptr::read_unaligned(p.add(4));
        let new_cnt = (old_cnt & !0x3FFFu32) | (old_cnt.wrapping_add(delta) & 0x3FFF);
        std::ptr::write_unaligned(p.add(4), new_cnt);
    }
    0
}

fn hle_agc_patch_cx_reg_addr(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    patch_load_reg_index_addr(
        args.first().copied().unwrap_or(0),
        args.get(1).copied().unwrap_or(0),
        crate::pm4::IT_LOAD_CONTEXT_REG_INDEX,
    )
}

fn hle_agc_patch_cx_reg_count(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    patch_load_reg_index_count(
        args.first().copied().unwrap_or(0),
        args.get(1).copied().unwrap_or(0) as u32,
        crate::pm4::IT_LOAD_CONTEXT_REG_INDEX,
    )
}

fn hle_agc_patch_sh_reg_addr(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    patch_load_reg_index_addr(
        args.first().copied().unwrap_or(0),
        args.get(1).copied().unwrap_or(0),
        crate::pm4::IT_LOAD_SH_REG_INDEX,
    )
}

fn hle_agc_patch_sh_reg_count(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    patch_load_reg_index_count(
        args.first().copied().unwrap_or(0),
        args.get(1).copied().unwrap_or(0) as u32,
        crate::pm4::IT_LOAD_SH_REG_INDEX,
    )
}

/// `libSceAgc::UZbQjYAwwXM(cmdbuf, regs_ptr, num_regs)`:
/// Emite paquetes `SET_SH_REG` (`0x76`) directos en el `CommandBuffer` a partir de un array
/// de pares `sce::Agc::Register { u32 offset, u32 data }` (verificado en `libSceAgc.sprx` `0x02ab0`).
fn hle_agc_emit_set_sh_registers_direct(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let cmdbuf_ptr = args.first().copied().unwrap_or(0);
    let regs_ptr = args.get(1).copied().unwrap_or(0);
    let num_regs = (args.get(2).copied().unwrap_or(0) as usize).min(256);
    if num_regs == 0 || regs_ptr < 0x10000 {
        return 0;
    }
    let bytes = num_regs.saturating_mul(8);
    if !crate::guest_heap::ensure_guest_range_readable(regs_ptr, bytes) {
        return 0;
    }
    let mut pairs = vec![(0u32, 0u32); num_regs];
    unsafe {
        let src = regs_ptr as usize as *const u32;
        for (i, slot) in pairs.iter_mut().enumerate() {
            let off = std::ptr::read_unaligned(src.add(i * 2));
            let val = std::ptr::read_unaligned(src.add(i * 2 + 1));
            *slot = (off, val);
        }
    }
    // Agrupar registros contiguos en paquetes SET_SH_REG (`0x76`).
    let mut first_pkt = 0u64;
    let mut idx = 0usize;
    while idx < pairs.len() {
        let base_off = pairs[idx].0;
        let mut run_end = idx + 1;
        while run_end < pairs.len()
            && pairs[run_end].0 == base_off.wrapping_add((run_end - idx) as u32)
        {
            run_end += 1;
        }
        let run_len = run_end - idx;
        // count = (1 + run_len) - 1 = run_len; dw0 = 0xC000_7600 | (run_len << 16).
        let mut pkt = Vec::with_capacity(2 + run_len);
        pkt.push(0xC000_7600 | (((run_len as u32) & 0x3FFF) << 16));
        pkt.push(base_off & 0xFFFF);
        for &(_, v) in &pairs[idx..run_end] {
            pkt.push(v);
        }
        let emitted = emit_pm4_dwords(cmdbuf_ptr, &pkt);
        if first_pkt == 0 {
            first_pkt = emitted;
        }
        idx = run_end;
    }
    first_pkt
}

/// `libSceAgc::LtTouSCZjHM(cmdbuf, num_dwords)` (`allocateNop`):
/// Reserva un paquete PM4 `NOP` (`0x10`) de `num_dwords` palabras dentro del `CommandBuffer`
/// (usado por `eboot+0x16c4758` para alojar GPU labels inline). Verificado en `libSceAgc.sprx` `0x02640`.
fn hle_agc_emit_nop_reserve(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let cmdbuf_ptr = args.first().copied().unwrap_or(0);
    let num_dwords = (args.get(1).copied().unwrap_or(0) as usize).min(4096);
    if num_dwords == 0 {
        return 0;
    }
    let mut pkt = vec![0u32; num_dwords];
    let count_field = ((num_dwords as u32).wrapping_sub(2) & 0x3FFF) << 16;
    pkt[0] = 0xC000_1000 | count_field;
    emit_pm4_dwords(cmdbuf_ptr, &pkt)
}

/// `libSceAgc::V++UgBtQhn0(out_data_ptr, nop_pkt_ptr, align_8)`:
/// Devuelve en `*out_data_ptr` la direccion del payload dentro de un paquete `NOP` reservado
/// (`+8` si `align_8 != 0`, o `+4` si tiene payload; verificado en `libSceAgc.sprx` `0x0d040`).
fn hle_agc_get_nop_payload_ptr(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let out_ptr = args.first().copied().unwrap_or(0);
    let nop_ptr = args.get(1).copied().unwrap_or(0);
    let align_flag = args.get(2).copied().unwrap_or(0) as u32;
    if !ensure_guest_range_writable(out_ptr, 8) {
        return SCE_AGC_ERROR_INVALID_PACKET;
    }
    let resolved = if align_flag != 0 {
        nop_ptr.wrapping_add(8)
    } else if nop_ptr >= 0x10000 && crate::guest_heap::ensure_guest_range_readable(nop_ptr, 4) {
        let hdr = unsafe { std::ptr::read_unaligned(nop_ptr as usize as *const u32) };
        if (hdr & 0x3FFF_0000) == 0x3FFF_0000 {
            0
        } else {
            nop_ptr.wrapping_add(4)
        }
    } else {
        0
    };
    unsafe {
        std::ptr::write_unaligned(out_ptr as usize as *mut u64, resolved);
    }
    0
}

/// `libSceAgc::fPSCdQxgpSw(pkt_ptr, new_addr)`:
/// Parchea la direccion destino de 64 bits en un paquete `WRITE_DATA` (`0x37`, offset `+0x08`).
fn hle_agc_patch_write_data_addr(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let pkt_ptr = args.first().copied().unwrap_or(0);
    let new_addr = args.get(1).copied().unwrap_or(0);
    if !ensure_guest_range_writable(pkt_ptr, 16) {
        return SCE_AGC_ERROR_INVALID_PACKET;
    }
    unsafe {
        let p = pkt_ptr as usize as *mut u32;
        let hdr = std::ptr::read_unaligned(p);
        if ((hdr >> 8) & 0xFF) as u8 != crate::pm4::IT_WRITE_DATA {
            return SCE_AGC_ERROR_INVALID_PACKET;
        }
        std::ptr::write_unaligned(p.add(2), (new_addr & 0xFFFF_FFFC) as u32);
        std::ptr::write_unaligned(p.add(3), (new_addr >> 32) as u32);
    }
    0
}

/// `libSceAgc::0fWWK5uG9rQ(pkt_ptr, new_addr)`:
/// Parchea la direccion destino de 64 bits en un paquete `RELEASE_MEM` (`0x49`, offset `+0x0C`).
fn hle_agc_patch_release_mem_addr(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let pkt_ptr = args.first().copied().unwrap_or(0);
    let new_addr = args.get(1).copied().unwrap_or(0);
    if !ensure_guest_range_writable(pkt_ptr, 20) {
        return SCE_AGC_ERROR_INVALID_PACKET;
    }
    unsafe {
        let p = pkt_ptr as usize as *mut u32;
        let hdr = std::ptr::read_unaligned(p);
        if ((hdr >> 8) & 0xFF) as u8 != crate::pm4::IT_RELEASE_MEM {
            return SCE_AGC_ERROR_INVALID_PACKET;
        }
        let old_lo = std::ptr::read_unaligned(p.add(3));
        let patched_lo = (old_lo & 0x3) | ((new_addr as u32) & !0x3u32);
        std::ptr::write_unaligned(p.add(3), patched_lo);
        std::ptr::write_unaligned(p.add(4), (new_addr >> 32) as u32);
    }
    0
}

/// `libSceAgc::3KDcnM3lrcU(pkt_ptr, new_addr)`:
/// Parchea la direccion de sondeo en `WAIT_REG_MEM` (`0x3C`) / `WAIT_REG_MEM64` (`0x93`),
/// tolerando un prefijo `SET_UCONFIG_REG` (`0x79`) como en `libSceAgc.sprx` (`0x0d100`).
fn hle_agc_patch_wait_reg_mem_addr(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let mut pkt_ptr = args.first().copied().unwrap_or(0);
    let new_addr = args.get(1).copied().unwrap_or(0);
    if !ensure_guest_range_writable(pkt_ptr, 16) {
        return SCE_AGC_ERROR_INVALID_PACKET;
    }
    unsafe {
        let p0 = pkt_ptr as usize as *mut u32;
        let hdr0 = std::ptr::read_unaligned(p0);
        let op0 = ((hdr0 >> 8) & 0xFF) as u8;
        if op0 == crate::pm4::IT_SET_UCONFIG_REG {
            let cnt = ((hdr0 >> 16) & 0x3FFF) as u64;
            pkt_ptr = pkt_ptr.wrapping_add((cnt + 2) * 4);
            if !ensure_guest_range_writable(pkt_ptr, 16) {
                return SCE_AGC_ERROR_INVALID_PACKET;
            }
        }
        let p = pkt_ptr as usize as *mut u32;
        let hdr = std::ptr::read_unaligned(p);
        let op = ((hdr >> 8) & 0xFF) as u8;
        if op != crate::pm4::IT_WAIT_REG_MEM && op != crate::pm4::IT_WAIT_REG_MEM64 {
            return SCE_AGC_ERROR_INVALID_PACKET;
        }
        let mask = if op == crate::pm4::IT_WAIT_REG_MEM64 { !7u32 } else { !3u32 };
        let old_lo = std::ptr::read_unaligned(p.add(2));
        let patched_lo = (old_lo & !mask) | ((new_addr as u32) & mask);
        std::ptr::write_unaligned(p.add(2), patched_lo);
        std::ptr::write_unaligned(p.add(3), (new_addr >> 32) as u32);
    }
    0
}

/// `libSceAgc::htn36gPnBk4` y `VmW0Tdpy420`:
/// Emiten un paquete PM4 `WAIT_REG_MEM64` (`0x93`, 9 dwords) sobre un GPU label en memoria
/// y devuelven el puntero al paquete (parcheable por `3KDcnM3lrcU`).
fn hle_agc_emit_wait_reg_mem64(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let cmdbuf_ptr = args.first().copied().unwrap_or(0);
    let func = (args.get(2).copied().unwrap_or(3) as u32) & 0x7;
    let addr = args.get(4).copied().unwrap_or(0);
    let ref_val = args.get(5).copied().unwrap_or(0);
    let mask_val = args.get(6).copied().unwrap_or(u64::MAX);
    let pkt: [u32; 9] = [
        0xC007_9300,
        0x0000_0010 | func,
        (addr & 0xFFFF_FFF8) as u32,
        (addr >> 32) as u32,
        ref_val as u32,
        (ref_val >> 32) as u32,
        mask_val as u32,
        (mask_val >> 32) as u32,
        0x0000_0010,
    ];
    emit_pm4_dwords(cmdbuf_ptr, &pkt)
}

/// `libSceAgc::u2T2DiA5hRI(cmdbuf)`:
/// Emite `PFP_SYNC_ME` (`0x42`, 2 dwords) verificado en `libSceAgc.sprx` (`0x06d70`).
fn hle_agc_emit_pfp_sync_me(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let cmdbuf_ptr = args.first().copied().unwrap_or(0);
    let pkt: [u32; 2] = [0xC000_4200, 0];
    emit_pm4_dwords(cmdbuf_ptr, &pkt)
}

/// `libSceAgc::RmaJwLtc8rY(cmdbuf, base_index, addr)`:
/// Emite `SET_BASE` (`0x11`, 4 dwords) verificado en `libSceAgc.sprx` (`0x069b0`).
fn hle_agc_emit_set_base(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let cmdbuf_ptr = args.first().copied().unwrap_or(0);
    let base_index = (args.get(1).copied().unwrap_or(0) as u32) & 0xF;
    let addr = args.get(2).copied().unwrap_or(0);
    let pkt: [u32; 4] = [
        0xC002_1100,
        base_index,
        (addr & 0xFFFF_FFF8) as u32,
        (addr >> 32) as u32,
    ];
    emit_pm4_dwords(cmdbuf_ptr, &pkt)
}

/// `libSceAgc::-KRzWekV120(cmdbuf, ...)`:
/// Emite `SET_SH_REG_INDEX` (`0x7A`, 3 dwords) verificado en `libSceAgc.sprx` (`0x06b50`).
fn hle_agc_emit_set_sh_reg_index(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let cmdbuf_ptr = args.first().copied().unwrap_or(0);
    let reg_off = (args.get(1).copied().unwrap_or(0) as u32) & 0xFFFF;
    let val = args.get(2).copied().unwrap_or(0) as u32;
    let pkt: [u32; 3] = [0xC001_7A00, 0x2000_0243 | (reg_off & 0xFFFF), val];
    emit_pm4_dwords(cmdbuf_ptr, &pkt)
}

/// `libSceAgc::-RnpfpxIhec` (`DMA_DATA` fill, 7 dwords) y `WmAc2MEj6Io` (`DMA_DATA` copy, 7 dwords).
/// Emiten un paquete PM4 `DMA_DATA` (`0x50`) valido en el `CommandBuffer` y devuelven su puntero.
fn hle_agc_emit_dma_fill(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let cmdbuf_ptr = args.first().copied().unwrap_or(0);
    let dst_addr = args.get(2).copied().unwrap_or(0);
    let fill_val = args.get(3).copied().unwrap_or(0) as u32;
    let byte_count = (args.get(5).copied().unwrap_or(0) as u32) & 0x03FF_FFFF;
    // `src_sel = 2` (data fill en bits[30:29]), `dst_sel = 0` (memoria).
    let pkt: [u32; 7] = [
        0xC005_5000,
        2u32 << 29,
        fill_val,
        0,
        dst_addr as u32,
        (dst_addr >> 32) as u32,
        byte_count,
    ];
    emit_pm4_dwords(cmdbuf_ptr, &pkt)
}

fn hle_agc_emit_dma_copy(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let cmdbuf_ptr = args.first().copied().unwrap_or(0);
    let dst_addr = args.get(2).copied().unwrap_or(0);
    let src_addr = args.get(3).copied().unwrap_or(0);
    let byte_count = (args.get(5).copied().unwrap_or(0) as u32) & 0x03FF_FFFF;
    // `src_sel = 0` (memoria), `dst_sel = 0` (memoria).
    let pkt: [u32; 7] = [
        0xC005_5000,
        0,
        src_addr as u32,
        (src_addr >> 32) as u32,
        dst_addr as u32,
        (dst_addr >> 32) as u32,
        byte_count,
    ];
    emit_pm4_dwords(cmdbuf_ptr, &pkt)
}

/// `libSceAgc::k3GhuSNmBLU(cmdbuf, dim_x, dim_y, dim_z, flags)`:
/// Emite un paquete PM4 `DISPATCH_DIRECT` (`0x15`, 5 dwords) verificado en `libSceAgc.sprx` (`0x02370`).
fn hle_agc_emit_dispatch_direct(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let cmdbuf_ptr = args.first().copied().unwrap_or(0);
    let dim_x = args.get(1).copied().unwrap_or(0) as u32;
    let dim_y = args.get(2).copied().unwrap_or(0) as u32;
    let dim_z = args.get(3).copied().unwrap_or(0) as u32;
    let initiator = ((args.get(4).copied().unwrap_or(0) as u32) & 0x0000_A038) | 0x41;
    let pkt: [u32; 5] = [0xC003_1500, dim_x, dim_y, dim_z, initiator];
    emit_pm4_dwords(cmdbuf_ptr, &pkt)
}

/// `libSceAgc::CtB+A9-VxO0(cmdbuf, data_offset, flags)`:
/// Emite `DISPATCH_INDIRECT` con offset de 32 bits (`0x16`, 3 dwords) verificado en `libSceAgc.sprx` (`0x05180`).
fn hle_agc_emit_dispatch_indirect_offset(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let cmdbuf_ptr = args.first().copied().unwrap_or(0);
    let data_offset = args.get(1).copied().unwrap_or(0) as u32;
    let initiator = ((args.get(2).copied().unwrap_or(0) as u32) & 0x0000_A038) | 0x41;
    let pkt: [u32; 3] = [0xC001_1600, data_offset, initiator];
    emit_pm4_dwords(cmdbuf_ptr, &pkt)
}

/// `libSceAgc::j3EtxFkSIhQ(cmdbuf, addr, flags)`:
/// Emite `DISPATCH_INDIRECT` con direccion de 64 bits (`0x16`, 4 dwords) verificado en `libSceAgc.sprx` (`0x00670`).
fn hle_agc_emit_dispatch_indirect_addr(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let cmdbuf_ptr = args.first().copied().unwrap_or(0);
    let addr = args.get(1).copied().unwrap_or(0);
    let initiator = ((args.get(2).copied().unwrap_or(0) as u32) & 0x0000_A038) | 0x41;
    let pkt: [u32; 4] = [0xC002_1600, addr as u32, (addr >> 32) as u32, initiator];
    emit_pm4_dwords(cmdbuf_ptr, &pkt)
}

/// `libSceAgc::Yw0jKSqop+E(cmdbuf, index_count, mode)`:
/// Emite `DRAW_INDEX_AUTO` (`0x2D`, 3 dwords) verificado en `libSceAgc.sprx` (`0x05240`).
fn hle_agc_emit_draw_index_auto(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let cmdbuf_ptr = args.first().copied().unwrap_or(0);
    let index_count = args.get(1).copied().unwrap_or(0) as u32;
    let mode = args.get(2).copied().unwrap_or(0) as u32;
    let initiator = 0x2 | ((mode >> 3) & 0x20);
    let pkt: [u32; 3] = [0xC001_2D00, index_count, initiator];
    emit_pm4_dwords(cmdbuf_ptr, &pkt)
}

/// `libSceAgc::q88lQ+GP5Yk(cmdbuf, index_count, index_base, mode)`:
/// Emite `DRAW_INDEX_2` (`0x27`, 6 dwords) verificado en `libSceAgc.sprx` (`0x05310`).
fn hle_agc_emit_draw_index_2(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let cmdbuf_ptr = args.first().copied().unwrap_or(0);
    let index_count = args.get(1).copied().unwrap_or(0) as u32;
    let index_base = args.get(2).copied().unwrap_or(0);
    let mode = args.get(3).copied().unwrap_or(0) as u32;
    let max_size = index_count.max(1);
    let initiator = (mode >> 3) & 0x20;
    let pkt: [u32; 6] = [
        0xC004_2700,
        max_size,
        index_base as u32,
        (index_base >> 32) as u32,
        index_count,
        initiator,
    ];
    emit_pm4_dwords(cmdbuf_ptr, &pkt)
}

/// `libSceAgc::BIPexNBSGog(cmdbuf, cond_addr, exec_count)`:
/// Emite `COND_EXEC` (`0x22`, 5 dwords) verificado en `libSceAgc.sprx` (`0x044d0`).
fn hle_agc_emit_cond_exec(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let cmdbuf_ptr = args.first().copied().unwrap_or(0);
    let cond_addr = args.get(1).copied().unwrap_or(0);
    let exec_count = (args.get(2).copied().unwrap_or(0) as u32) & 0x3FFF;
    let pkt: [u32; 5] = [
        0xC003_2200,
        (cond_addr as u32) & !3u32,
        (cond_addr >> 32) as u32,
        0,
        exec_count,
    ];
    emit_pm4_dwords(cmdbuf_ptr, &pkt)
}

/// `libSceAgc::H7uZqCoNuWk`, `6mFxkVqdmbQ` y `MWiElSNE8j8`:
/// Emiten marcadores de diagnostico/perfilado GPU (`NOP` PM4 de 3 dwords) en el `CommandBuffer`
/// y devuelven un puntero no nulo al paquete emitido (verificado en `libSceAgc.sprx`).
fn hle_agc_emit_marker_nop(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let cmdbuf_ptr = args.first().copied().unwrap_or(0);
    let pkt: [u32; 3] = [0xC001_1000, 0x0000_0342, 0];
    emit_pm4_dwords(cmdbuf_ptr, &pkt)
}

/// `libSceAgc::e1DFTg+Sd8U(cmdbuf, flags, target_addr, target_dwords)`:
/// Encadena un sub-buffer mediante paquete PM4 Type-3 `INDIRECT_BUFFER` (`IT_OPCODE = 0x3F`).
fn hle_agc_emit_indirect_buffer(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let cmdbuf_ptr = args.first().copied().unwrap_or(0);
    let target_addr = args.get(2).copied().unwrap_or(0);
    let target_dwords = args.get(3).copied().unwrap_or(0) as u32;
    // Header PM4 Type-3: count=2 (3 dwords payload => 4 total), opcode=0x3F.
    let pkt: [u32; 4] = [
        0xC002_3F00,
        (target_addr & 0xFFFF_FFFC) as u32,
        (target_addr >> 32) as u32,
        target_dwords & 0x000F_FFFF,
    ];
    emit_pm4_dwords(cmdbuf_ptr, &pkt)
}

/// `libSceAgc::VEGu4dixjUg()` (`sce::Agc::Core::getChainPacketSize`):
/// Verificado en `eboot.bin` (`0xa721f5`, `0xd61e90`): devuelve el tamano en bytes del paquete
/// de encadenado PM4 (`16` bytes = `4` dwords de `INDIRECT_BUFFER` `0x3F`).
fn hle_agc_get_chain_packet_size(_state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    16
}

/// `libSceAgc::YUeqkyT7mEQ(cmdbuf, video_out_handle, buffer_index, flip_mode, flip_arg)`:
/// `sce::Agc::Core::setFlip` — verificado en `eboot.bin` (`0xd61b39..0xd61b59`).
/// Emite un paquete marcador PM4 `NOP` en el DCB y registra el flip en `VideoOutState`,
/// disparando los eventos `EVFILT_DISPLAY` en cualquier `GuestEqueue` suscrita.
fn hle_agc_set_flip(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let cmdbuf_ptr = args.first().copied().unwrap_or(0);
    let handle = args.get(1).copied().unwrap_or(0) as i32;
    let buffer_index = args.get(2).copied().unwrap_or(0) as i32;
    let flip_arg = args.get(4).copied().unwrap_or(0) as i64;
    let elapsed_us = state.elapsed_nanos() / 1_000;
    state.flip_count = state.flip_count.saturating_add(1);
    state
        .video_out
        .record_flip(handle, buffer_index, flip_arg, elapsed_us, &state.sync);
    let pkt: [u32; 2] = [0xC000_1000, 0x464C_4950]; // "FLIP" marker dentro de NOP PM4
    let _ = emit_pm4_dwords(cmdbuf_ptr, &pkt);
    0
}

/// `libSceAgc::xSAR0LTcRKM(cmdbuf, mode, reserved, next_chunk_ptr, next_chunk_dwords)`:
/// Verificado en `eboot.bin` (`0xd61e80..0xd61ef5`): encadena chunks consecutivos de un DCB
/// emitiendo un paquete PM4 Type-3 `INDIRECT_BUFFER` (`0x3F`, 4 dwords) al final del chunk.
fn hle_agc_emit_chain_indirect_buffer(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let cmdbuf_ptr = args.first().copied().unwrap_or(0);
    let target_addr = args.get(3).copied().unwrap_or(0);
    let target_dwords = args.get(4).copied().unwrap_or(0) as u32;
    let pkt: [u32; 4] = [
        0xC002_3F00,
        (target_addr & 0xFFFF_FFFC) as u32,
        (target_addr >> 32) as u32,
        target_dwords & 0x000F_FFFF,
    ];
    emit_pm4_dwords(cmdbuf_ptr, &pkt)
}

/// Constructores de paquetes de sincronizacion PM4 (`cFazmnXpJOE`, `KT-hTp-Ch14`):
/// emiten un `PM4 Type-3 NOP` (`0x10`, 2 dwords) para mantener el tamano del `CommandBuffer` > 0.
fn hle_agc_emit_sync_nop(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let cmdbuf_ptr = args.first().copied().unwrap_or(0);
    let pkt: [u32; 2] = [0xC000_1000, 0];
    emit_pm4_dwords(cmdbuf_ptr, &pkt)
}

/// Rellena un array de `count` structs `sce::Agc::Register` (`{ u32 m_offset, u32 m_data }`,
/// 8 bytes cada uno) con indices `m_offset` validos (`1..=60`) y `m_data = 0` para evitar que
/// `StateBuffer::setState` (`eboot+0x16c2884`) lea basura de pila en `[rdi + r9*4]`.
fn write_safe_agc_registers(dst_ptr: u64, count: usize, base_offset: u32) {
    let bytes = count.saturating_mul(8);
    if dst_ptr == 0 || bytes == 0 || !ensure_guest_range_writable(dst_ptr, bytes) {
        return;
    }
    unsafe {
        let dst = dst_ptr as usize as *mut u32;
        for i in 0..count {
            let reg_off = 1u32 + ((base_offset + i as u32) % 60);
            std::ptr::write_unaligned(dst.add(i * 2), reg_off);
            std::ptr::write_unaligned(dst.add(i * 2 + 1), 0u32);
        }
    }
}

/// `libSceAgc::dbOlWdppb4o(out_regs_32, ...)`: inicializa hasta 32 `sce::Agc::Register`
/// (256 B) en la pila antes de `StateBuffer::setState(ctx, out_regs, 0x20)` (`eboot+0x16c9e45`).
fn hle_agc_build_cx_registers_32(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let out_regs = args.first().copied().unwrap_or(0);
    write_safe_agc_registers(out_regs, 32, 0);
    0
}

/// `libSceAgc::D9sr1xGUriE(out_cx_regs_2, out_sh_regs_3, ...)`: inicializa los 2 registros de
/// contexto en `args[0]` (`StateBuffer::setState(..., 2)`) y los 3 registros de shader en
/// `args[1]` (`eboot+0xa728dd`, `0x16c9e96`).
fn hle_agc_build_linkage_registers(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let out_cx = args.first().copied().unwrap_or(0);
    let out_sh = args.get(1).copied().unwrap_or(0);
    write_safe_agc_registers(out_cx, 2, 0);
    write_safe_agc_registers(out_sh, 3, 2);
    0
}

/// Handler seguro de configuracion/estado AGC para los NIDs auxiliares de `libSceAgc`
/// invocados durante la inicializacion de contextos y descriptores de render/compute.
fn hle_agc_state_noop(_state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    0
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

/// Los 71 NIDs reales de `libSceAgc` importados por `eboot.bin` (sufijo `B#C`).
pub const AGC_ENTRIES: &[HleStubEntry] = &[
    implemented_entry(
        "2JtWUUiYBXs",
        "sceAgcGetPropertyTable_hle",
        hle_agc_get_config_table,
    ),
    implemented_entry(
        "23LRUSvYu1M",
        "sceAgcCoreInitialize_hle",
        hle_agc_init_runtime,
    ),
    implemented_entry("wRbq6ZjNop4", "sceAgcStateInitAux1_hle", hle_agc_state_noop),
    implemented_entry("BfBDZGbti7A", "sceAgcStateInitAux2_hle", hle_agc_state_noop),
    implemented_entry("h9z6+0hEydk", "sceAgcSuspendPoint", hle_agc_suspend_point),
    stub_entry("AAeX-U5-P3M"),
    implemented_entry("Qrj4c+61z4A", "sceAgcPatchCxRegAddr_hle", hle_agc_patch_cx_reg_addr),
    implemented_entry("z2duB-hHQSM", "sceAgcPatchCxRegCount_hle", hle_agc_patch_cx_reg_count),
    implemented_entry("vcmNN+AAXnY", "sceAgcPatchShRegAddr_hle", hle_agc_patch_sh_reg_addr),
    implemented_entry("d-6uF9sZDIU", "sceAgcPatchShRegCount_hle", hle_agc_patch_sh_reg_count),
    implemented_entry("6lNcCp+fxi4", "sceAgcDescriptorAux1_hle", hle_agc_state_noop),
    implemented_entry("vRoArM9zaIk", "sceAgcDescriptorAux2_hle", hle_agc_state_noop),
    implemented_entry("V++UgBtQhn0", "sceAgcGetNopPayloadPtr_hle", hle_agc_get_nop_payload_ptr),
    implemented_entry("3KDcnM3lrcU", "sceAgcPatchWaitRegMemAddr_hle", hle_agc_patch_wait_reg_mem_addr),
    implemented_entry("0fWWK5uG9rQ", "sceAgcPatchReleaseMemAddr_hle", hle_agc_patch_release_mem_addr),
    implemented_entry("fPSCdQxgpSw", "sceAgcPatchWriteDataAddr_hle", hle_agc_patch_write_data_addr),
    stub_entry("T6xuVw0KUJo"),
    implemented_entry(
        "f3dg2CSgRKY",
        "sceAgcCreateShader_hle",
        hle_agc_create_shader,
    ),
    stub_entry("dolOmWH+huQ"),
    stub_entry("fd5Bp5tGTgo"),
    implemented_entry(
        "dbOlWdppb4o",
        "sceAgcBuildCxRegisters_hle",
        hle_agc_build_cx_registers_32,
    ),
    implemented_entry(
        "D9sr1xGUriE",
        "sceAgcBuildLinkageRegisters_hle",
        hle_agc_build_linkage_registers,
    ),
    stub_entry("NKIzURsgV7I"),
    implemented_entry("k3GhuSNmBLU", "sceAgcEmitDispatchDirect_hle", hle_agc_emit_dispatch_direct),
    implemented_entry(
        "wr23dPKyWc0",
        "sceAgcEmitReleaseMemDirect_hle",
        hle_agc_emit_release_mem_direct,
    ),
    implemented_entry("LtTouSCZjHM", "sceAgcEmitNopReserve_hle", hle_agc_emit_nop_reserve),
    stub_entry("n2fD4A+pb+g"),
    implemented_entry("UZbQjYAwwXM", "sceAgcEmitSetShRegistersDirect_hle", hle_agc_emit_set_sh_registers_direct),
    stub_entry("Abendgtz+3o"),
    stub_entry("t7PlZ9nt5Lc"),
    stub_entry("bxGoVxpdSPQ"),
    implemented_entry("KT-hTp-Ch14", "sceAgcEmitSyncEvent_hle", hle_agc_emit_sync_nop),
    implemented_entry("j3EtxFkSIhQ", "sceAgcEmitDispatchIndirectAddr_hle", hle_agc_emit_dispatch_indirect_addr),
    implemented_entry("-RnpfpxIhec", "sceAgcEmitDmaFill_hle", hle_agc_emit_dma_fill),
    implemented_entry("cFazmnXpJOE", "sceAgcEmitCacheFlush_hle", hle_agc_emit_sync_nop),
    implemented_entry("e1DFTg+Sd8U", "sceAgcEmitIndirectBuffer_hle", hle_agc_emit_indirect_buffer),
    implemented_entry("eZ4+17OQz4Q", "sceAgcEmitWriteData_hle", hle_agc_emit_write_data),
    implemented_entry("htn36gPnBk4", "sceAgcEmitWaitRegMem64_hle", hle_agc_emit_wait_reg_mem64),
    stub_entry("GPbUp9jXQa8"),
    implemented_entry("cpCILPya5Zk", "sceAgcShaderAux3_hle", hle_agc_state_noop),
    implemented_entry("6mFxkVqdmbQ", "sceAgcEmitMarkerPop_hle", hle_agc_emit_marker_nop),
    stub_entry("ebixW91gpPw"),
    implemented_entry("57labkp+rSQ", "sceAgcEmitBarrier_hle", hle_agc_emit_sync_nop),
    stub_entry("qj7QZpgr9Uw"),
    implemented_entry("BIPexNBSGog", "sceAgcEmitCondExec_hle", hle_agc_emit_cond_exec),
    implemented_entry(
        "xSAR0LTcRKM",
        "sceAgcEmitChainIndirectBuffer_hle",
        hle_agc_emit_chain_indirect_buffer,
    ),
    implemented_entry("WmAc2MEj6Io", "sceAgcEmitDmaCopy_hle", hle_agc_emit_dma_copy),
    implemented_entry("i1jyy49AjXU", "sceAgcEmitWriteDataGfx_hle", hle_agc_emit_write_data),
    implemented_entry("-HOOCn0JY48", "sceAgcEmitLoadCxRegIndex_hle", hle_agc_emit_load_cx_reg_index),
    implemented_entry("ZvwO9euwYzc", "sceAgcEmitLoadShRegIndex_hle", hle_agc_emit_load_sh_reg_index),
    implemented_entry("hvUfkUIQcOE", "sceAgcContextAux2_hle", hle_agc_state_noop),
    implemented_entry("CtB+A9-VxO0", "sceAgcEmitDispatchIndirectOffset_hle", hle_agc_emit_dispatch_indirect_offset),
    implemented_entry("Yw0jKSqop+E", "sceAgcEmitDrawIndexAuto_hle", hle_agc_emit_draw_index_auto),
    implemented_entry("q88lQ+GP5Yk", "sceAgcEmitDrawIndex2_hle", hle_agc_emit_draw_index_2),
    stub_entry("1q1titRBL6o"),
    stub_entry("ypVBz4uPKcQ"),
    stub_entry("t1vNu082-jM"),
    implemented_entry("aJf+j5yntiU", "sceAgcEmitPreSync_hle", hle_agc_emit_sync_nop),
    implemented_entry("RmaJwLtc8rY", "sceAgcEmitSetBase_hle", hle_agc_emit_set_base),
    implemented_entry("-KRzWekV120", "sceAgcEmitSetShRegIndex_hle", hle_agc_emit_set_sh_reg_index),
    stub_entry("l4fM9K-Lyks"),
    stub_entry("8N2tmT3jmC8"),
    stub_entry("tSBxhAPyytQ"),
    implemented_entry("u2T2DiA5hRI", "sceAgcEmitPfpSyncMe_hle", hle_agc_emit_pfp_sync_me),
    implemented_entry("VmW0Tdpy420", "sceAgcEmitWaitRegMemAcb_hle", hle_agc_emit_wait_reg_mem64),
    implemented_entry("TRO721eVt4g", "sceAgcContextAux3_hle", hle_agc_state_noop),
    implemented_entry("MWiElSNE8j8", "sceAgcEmitMarkerPush_hle", hle_agc_emit_marker_nop),
    implemented_entry("+kSrjIVxKFE", "sceAgcContextAux4_hle", hle_agc_state_noop),
    implemented_entry("H7uZqCoNuWk", "sceAgcEmitMarkerFlush_hle", hle_agc_emit_marker_nop),
    implemented_entry("YUeqkyT7mEQ", "sceAgcCoreSetFlip_hle", hle_agc_set_flip),
    implemented_entry(
        "VEGu4dixjUg",
        "sceAgcGetChainPacketSize_hle",
        hle_agc_get_chain_packet_size,
    ),
];

/// Registra los 71 NIDs de `libSceAgc` en el despachador HLE.
pub fn register(dispatcher: &mut HleDispatcher) {
    dispatcher.register_entries(AGC_ENTRIES);
}
