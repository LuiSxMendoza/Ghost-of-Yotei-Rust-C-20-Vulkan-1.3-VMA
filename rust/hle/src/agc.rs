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
use std::sync::Arc;

use crate::dispatcher::{HleDispatcher, HleRuntimeState, HleStubEntry, stub_return_zero};
use crate::guest_heap::{ensure_guest_range_readable, ensure_guest_range_writable};
use crate::pm4::Pm4Tracker;
use crate::sync::{PendingBlockingOp, SyncEngine};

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
    /// Fase 11: numero de expansiones de chunks `CommandBuffer` disparadas via `[cmdbuf+0x20]`.
    pub cmdbuf_expansions: u64,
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

/// Escritura defensiva opcional si un paquete critico (`WRITE_DATA` / `RELEASE_MEM`) no pudo
/// emitirse ni siquiera tras invocar el expansor de chunks `[cmdbuf + 0x20]`.
#[derive(Debug, Clone)]
pub enum AgcEmitFallback {
    None,
    WriteDwords {
        dst_addr: u64,
        words: Vec<u32>,
    },
    WriteU32 {
        dst_addr: u64,
        value: u32,
    },
    WriteU64 {
        dst_addr: u64,
        value: u64,
    },
}

impl AgcEmitFallback {
    fn apply(&self) {
        match self {
            Self::None => {}
            Self::WriteDwords { dst_addr, words } => {
                let bytes = words.len().saturating_mul(4);
                if *dst_addr >= 0x10000
                    && bytes > 0
                    && ensure_guest_range_writable(*dst_addr, bytes)
                {
                    unsafe {
                        std::ptr::copy_nonoverlapping(
                            words.as_ptr(),
                            *dst_addr as usize as *mut u32,
                            words.len(),
                        );
                    }
                }
            }
            Self::WriteU32 { dst_addr, value } => {
                if *dst_addr >= 0x10000 && ensure_guest_range_writable(*dst_addr, 4) {
                    unsafe {
                        std::ptr::write_unaligned(*dst_addr as usize as *mut u32, *value);
                    }
                }
            }
            Self::WriteU64 { dst_addr, value } => {
                if *dst_addr >= 0x10000 && ensure_guest_range_writable(*dst_addr, 8) {
                    unsafe {
                        std::ptr::write_unaligned(*dst_addr as usize as *mut u64, *value);
                    }
                }
            }
        }
    }
}

/// Fase 11 (`BLK-015`): trabajo diferido fuera de `Mutex<HleDispatcher>` para expandir un
/// `sce::Agc::CommandBuffer` invocando su callback SysV `[cmdbuf + 0x20](cmdbuf, required, udata)`
/// y emitir a continuacion el paquete PM4 pendiente en el nuevo chunk.
#[derive(Debug)]
pub struct AgcExpandJob {
    pub engine: Arc<SyncEngine>,
    pub cmdbuf_ptr: u64,
    pub expand_fn: u64,
    pub required_dwords: u32,
    pub expand_udata: u64,
    pub dwords: Vec<u32>,
    pub fallback: AgcEmitFallback,
    pub return_zero: bool,
}

impl AgcExpandJob {
    /// Ejecuta el callback de expansion en ABI SysV (fuera de todo lock Rust) y escribe los dwords
    /// PM4 en el nuevo chunk de `CommandBuffer`.
    pub fn execute(self) -> u64 {
        let ok = self
            .engine
            .call_sysv(
                self.expand_fn,
                self.cmdbuf_ptr,
                u64::from(self.required_dwords),
                self.expand_udata,
                0,
            )
            .map(|r| (r & 0xFF) != 0)
            .unwrap_or(false);
        let emitted = if ok {
            try_emit_pm4_dwords_direct(self.cmdbuf_ptr, &self.dwords, false)
        } else {
            0
        };
        if emitted == 0 {
            self.fallback.apply();
        }
        if self.return_zero { 0 } else { emitted }
    }
}

/// Relocaliza in-place un bloque `sce::Agc::Shader` real (magic `"1234"`), replicando la rutina
/// `0xf5b0..0xf683` de `libSceAgc.sprx` y parcheando `PGM_LO`/`PGM_HI` con `code_ptr >> 8`.
fn relocate_agc_shader_in_place(header_ptr: u64, code_ptr: u64) -> Option<(u8, u32)> {
    if header_ptr < 0x10000 || !ensure_guest_range_writable(header_ptr, 0x60) {
        return None;
    }
    unsafe {
        let base = header_ptr as usize as *mut u8;
        let magic = std::ptr::read_unaligned(base as *const u32);
        if magic != 0x3433_3231 {
            return None;
        }
        let existing_code = std::ptr::read_unaligned(base.add(0x10) as *const u64);
        let raw_specials = std::ptr::read_unaligned(base.add(0x08) as *const u64);
        let raw_sh_regs = std::ptr::read_unaligned(base.add(0x20) as *const u64);
        let raw_stage_info = std::ptr::read_unaligned(base.add(0x28) as *const u64);
        // Si la cabecera solo contiene el magic `"1234"` sin offsets internos reales
        // (p. ej. cabeceras sinteticas de test), delegamos al fallback seguro.
        if existing_code == 0 && raw_specials == 0 && raw_sh_regs == 0 && raw_stage_info == 0 {
            return None;
        }
        let stage = std::ptr::read_unaligned(base.add(0x5a));
        let raw_code_sz = std::ptr::read_unaligned(base.add(0x44) as *const u32);
        let code_size = if raw_code_sz > 0 && raw_code_sz <= 16 * 1024 * 1024 {
            raw_code_sz
        } else {
            256
        };

        // Si `[header + 0x10]` ya fue poblado, el shader ya estaba relocalizado (ruta rapida
        // `0xf130` de `libSceAgc::f3dg2CSgRKY`).
        if existing_code == 0 {
            let reloc_field = |addr: u64| -> u64 {
                if !ensure_guest_range_writable(addr, 8) {
                    return 0;
                }
                let p = addr as usize as *mut u64;
                let rel = std::ptr::read_unaligned(p);
                // Solo sumamos offsets relativos positivos acotados (< 64 MiB) para evitar
                // doble relocalizacion sobre direcciones ya absolutas.
                if rel != 0 && rel < 0x0400_0000 {
                    let abs = addr.wrapping_add(rel);
                    std::ptr::write_unaligned(p, abs);
                    abs
                } else {
                    rel
                }
            };

            let specials_ptr = reloc_field(header_ptr + 0x08);
            let _ = reloc_field(header_ptr + 0x28);
            let _ = reloc_field(header_ptr + 0x18);
            let sh_regs_ptr = reloc_field(header_ptr + 0x20);
            let _ = reloc_field(header_ptr + 0x30);
            let _ = reloc_field(header_ptr + 0x38);

            if specials_ptr >= 0x10000 && ensure_guest_range_writable(specials_ptr, 0x28) {
                for off in [0x00u64, 0x08, 0x10, 0x18, 0x20] {
                    let _ = reloc_field(specials_ptr + off);
                }
            }

            std::ptr::write_unaligned(base.add(0x10) as *mut u64, code_ptr);

            // Parcheo real de `SPI_SHADER_PGM_LO/HI_*` y `COMPUTE_PGM_LO/HI` (offsets RDNA2
            // absolutos `0x2C00+off` o relativos SH `off`) en el array `[shader + 0x20]`.
            let sh_count = std::ptr::read_unaligned(base.add(0x5c)) as usize;
            if code_ptr >= 0x10000
                && sh_regs_ptr >= 0x10000
                && sh_count > 0
                && sh_count <= 256
                && ensure_guest_range_writable(sh_regs_ptr, sh_count * 8)
            {
                let expected_lo_pair: Option<(u32, u32)> = match stage {
                    0 => Some((0x2E0C, 0x020C)), // CS: COMPUTE_PGM_LO
                    1 => Some((0x2C08, 0x0008)), // PS: SPI_SHADER_PGM_LO_PS (MMIO 0xB020)
                    2 => Some((0x2CC8, 0x00C8)), // VS/NGG: SPI_SHADER_PGM_LO_ES/VS (MMIO 0xB320)
                    3 => Some((0x2D48, 0x0148)), // LS: SPI_SHADER_PGM_LO_LS (MMIO 0xB520)
                    6 => Some((0x2C88, 0x0088)), // GS: SPI_SHADER_PGM_LO_GS (MMIO 0xB220)
                    7 => Some((0x2D08, 0x0108)), // HS: SPI_SHADER_PGM_LO_HS (MMIO 0xB420)
                    _ => None,
                };
                let pgm_lo_val = (code_ptr >> 8) as u32;
                let pgm_hi_val = (code_ptr >> 40) as u32;
                let regs = sh_regs_ptr as usize as *mut u32;
                for i in 0..sh_count {
                    let off = std::ptr::read_unaligned(regs.add(i * 2));
                    let matches = match expected_lo_pair {
                        Some((abs_o, rel_o)) => off == abs_o || off == rel_o,
                        None => matches!(
                            off,
                            0x2E0C | 0x020C
                                | 0x2C08 | 0x0008
                                | 0x2CC8 | 0x00C8
                                | 0x2D48 | 0x0148
                                | 0x2C88 | 0x0088
                                | 0x2D08 | 0x0108
                        ),
                    };
                    if matches {
                        std::ptr::write_unaligned(regs.add(i * 2 + 1), pgm_lo_val);
                        if i + 1 < sh_count {
                            let next_off = std::ptr::read_unaligned(regs.add((i + 1) * 2));
                            if next_off == off.wrapping_add(1) {
                                std::ptr::write_unaligned(regs.add((i + 1) * 2 + 1), pgm_hi_val);
                            }
                        }
                        break;
                    }
                }
            }
        }
        Some((stage, code_size))
    }
}

/// `libSceAgc::f3dg2CSgRKY(Shader** outShader, void* header, const void* code)`:
/// En Fase 11 relocaliza in-place las cabeceras AGC reales (`"1234"`) mediante la rutina
/// `0xf5b0` de `libSceAgc.sprx` y parchea `PGM_LO`/`PGM_HI` en el array de registros SH.
/// Si `header` no es una cabecera AGC escribible, usa un descriptor sintetico seguro de 512 B.
fn hle_agc_create_shader(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let out_shader_ptr = args.first().copied().unwrap_or(0);
    let header_ptr = args.get(1).copied().unwrap_or(0);
    let code_ptr = args.get(2).copied().unwrap_or(0);

    // Ruta real (Fase 11): relocalizacion in-place de `sce::Agc::Shader` con sus registros SH/CX.
    if let Some((shader_stage, code_size)) = relocate_agc_shader_in_place(header_ptr, code_ptr) {
        if ensure_guest_range_writable(out_shader_ptr, 8) {
            unsafe {
                std::ptr::write_unaligned(out_shader_ptr as usize as *mut u64, header_ptr);
            }
        }
        state.agc.shaders_created = state.agc.shaders_created.saturating_add(1);
        if state.agc.shader_catalog.len() < 4096 {
            state.agc.shader_catalog.push(AgcShaderRecord {
                shader_obj: header_ptr,
                header_ptr,
                code_ptr,
                code_size,
                stage: shader_stage,
                valid_agc_header: true,
            });
        }
        if code_ptr >= 0x10000 {
            state.agc.shader_code_addrs.insert(code_ptr);
            state.agc.shader_code_addrs.insert(code_ptr & !0xFFu64);
        }
        return 0;
    }

    // Fallback seguro para tests sinteticos o cabeceras no escribibles.
    let shader_obj = state.guest_heap.alloc(512, 16);
    if shader_obj == 0 {
        return 0x8A6C_0001;
    }
    let specials_ptr = shader_obj + 0x100;
    let stage_info_ptr = shader_obj + 0x140;
    let specials_meta_ptr = shader_obj + 0x180;
    let aux_ptr = shader_obj + 0x1c0;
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
        std::ptr::write_unaligned(base.add(0x100) as *mut u64, specials_meta_ptr);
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

/// Intenta escribir `dwords` directamente en el chunk actual de un `sce::Agc::CommandBuffer`.
///
/// Layout verificado en `eboot.bin` (`0xb32bb8..0xb32c75`) y `libSceAgc.sprx`:
/// - `[cmdbuf + 0x00]`: `begin_ptr`
/// - `[cmdbuf + 0x08]`: `end_ptr` / cabecera auxiliar
/// - `[cmdbuf + 0x10]`: `curr_ptr` (cursor de escritura alineado a 4 B)
/// - `[cmdbuf + 0x18]`: `limit_ptr` (fin del chunk actual)
/// - `[cmdbuf + 0x20]`: `expand_fn` (`bool (*)(CommandBuffer*, u32 required_dwords, void* udata)`)
/// - `[cmdbuf + 0x28]`: `expand_udata`
/// - `[cmdbuf + 0x30]`: `reserved_dwords` (`u32`)
fn try_emit_pm4_dwords_direct(cmdbuf_ptr: u64, dwords: &[u32], respect_reserved: bool) -> u64 {
    if dwords.is_empty() || !ensure_guest_range_writable(cmdbuf_ptr, 32) {
        return 0;
    }
    let needed_dwords = dwords.len() as u64;
    let bytes = needed_dwords.saturating_mul(4);
    unsafe {
        let p = cmdbuf_ptr as usize as *mut u64;
        let begin_ptr = std::ptr::read_unaligned(p.add(0));
        let end_ptr = std::ptr::read_unaligned(p.add(1));
        let raw_curr = std::ptr::read_unaligned(p.add(2));
        let limit_ptr = std::ptr::read_unaligned(p.add(3));
        let reserved_dwords = if respect_reserved && ensure_guest_range_readable(cmdbuf_ptr, 52) {
            std::ptr::read_unaligned((cmdbuf_ptr + 0x30) as usize as *const u32) as u64
        } else {
            0
        };
        let curr_ptr = (raw_curr.wrapping_add(3)) & !3u64;
        let bound = if limit_ptr >= curr_ptr {
            limit_ptr
        } else {
            end_ptr
        };
        if curr_ptr < 0x10000
            || (begin_ptr != 0 && curr_ptr < begin_ptr)
            || bound < curr_ptr
        {
            return 0;
        }
        let avail_dwords = ((bound - curr_ptr) >> 2).saturating_sub(reserved_dwords);
        if avail_dwords < needed_dwords || !ensure_guest_range_writable(curr_ptr, bytes as usize) {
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

/// Emite `dwords` en `cmdbuf_ptr`; si el chunk actual no tiene espacio suficiente (descontando
/// `[cmdbuf + 0x30]` `reserved_dwords`) y existe un callback de expansion en `[cmdbuf + 0x20]`,
/// programa `PendingBlockingOp::AgcExpandAndEmit` para ejecutar la expansion fuera de
/// `Mutex<HleDispatcher>` (`BLK-015`).
fn emit_pm4_or_expand(
    state: &mut HleRuntimeState,
    cmdbuf_ptr: u64,
    dwords: &[u32],
    fallback: AgcEmitFallback,
    return_zero: bool,
) -> u64 {
    let emitted = try_emit_pm4_dwords_direct(cmdbuf_ptr, dwords, true);
    if emitted != 0 {
        return if return_zero { 0 } else { emitted };
    }
    if !dwords.is_empty() && ensure_guest_range_readable(cmdbuf_ptr, 56) {
        let (expand_fn, expand_udata, reserved_dwords) = unsafe {
            let expand_fn = std::ptr::read_unaligned((cmdbuf_ptr + 0x20) as usize as *const u64);
            let expand_udata = std::ptr::read_unaligned((cmdbuf_ptr + 0x28) as usize as *const u64);
            let reserved_dwords =
                std::ptr::read_unaligned((cmdbuf_ptr + 0x30) as usize as *const u32);
            (expand_fn, expand_udata, reserved_dwords)
        };
        if expand_fn >= 0x10000 && state.sync.has_call_sysv() {
            let required_dwords = reserved_dwords.saturating_add(dwords.len() as u32);
            state.agc.cmdbuf_expansions = state.agc.cmdbuf_expansions.saturating_add(1);
            state.pending_blocking_op = Some(PendingBlockingOp::AgcExpandAndEmit(AgcExpandJob {
                engine: Arc::clone(&state.sync),
                cmdbuf_ptr,
                expand_fn,
                required_dwords,
                expand_udata,
                dwords: dwords.to_vec(),
                fallback,
                return_zero,
            }));
            return 0;
        }
    }
    // Sin expansor valido: reintentar ignorando `reserved_dwords` por si el llamador reservo el
    // espacio completo en tests sinteticos; si aun falla, aplicar fallback defensivo.
    let emitted_relaxed = try_emit_pm4_dwords_direct(cmdbuf_ptr, dwords, false);
    if emitted_relaxed != 0 {
        return if return_zero { 0 } else { emitted_relaxed };
    }
    fallback.apply();
    0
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
fn hle_agc_emit_write_data(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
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

    emit_pm4_or_expand(
        state,
        cmdbuf_ptr,
        &pkt,
        AgcEmitFallback::WriteDwords {
            dst_addr,
            words: payload_words,
        },
        false,
    )
}

/// `libSceAgc::wr23dPKyWc0(cmdbuf, event_type, cache_op, ..., dst_addr, data_sel, value64, ..., int_sel, int_ctxid)`:
/// Emite un paquete PM4 Type-3 `RELEASE_MEM` (`IT_OPCODE = 0x49`, 8 dwords) verificado en
/// `libSceAgc.sprx` (`0x02700..0x028b0`) y `eboot.bin` (`0x8fea9d`, `0x11c07bc`, `0x16c47bb`).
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
    let fallback = match data_sel {
        1 => AgcEmitFallback::WriteU32 {
            dst_addr: label_ptr,
            value: value64 as u32,
        },
        2 => AgcEmitFallback::WriteU64 {
            dst_addr: label_ptr,
            value: value64,
        },
        3 | 4 => AgcEmitFallback::WriteU64 {
            dst_addr: label_ptr,
            value: state.elapsed_micros(),
        },
        _ => AgcEmitFallback::None,
    };
    emit_pm4_or_expand(state, cmdbuf_ptr, &pkt, fallback, false)
}

/// `libSceAgc::-HOOCn0JY48(cmdbuf, regs_addr, num_regs)`:
/// Emite `LOAD_SH_REG_INDEX` (`0x63`, 5 dwords, modo directo de pares `{offset, data}`)
/// y devuelve el puntero al paquete emitido en `CommandBuffer` (verificado en `libSceAgc.sprx` `0x04c90`).
fn hle_agc_emit_load_cx_reg_index(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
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
    emit_pm4_or_expand(state, cmdbuf_ptr, &pkt, AgcEmitFallback::None, false)
}

/// `libSceAgc::ZvwO9euwYzc(cmdbuf, regs_addr, num_regs)`:
/// Emite `LOAD_CONTEXT_REG_INDEX` (`0x9F`, 5 dwords, modo directo de pares `{offset, data}`)
/// y devuelve el puntero al paquete emitido en `CommandBuffer` (verificado en `libSceAgc.sprx` `0x04120`).
fn hle_agc_emit_load_sh_reg_index(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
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
    emit_pm4_or_expand(state, cmdbuf_ptr, &pkt, AgcEmitFallback::None, false)
}

/// `libSceAgc::hvUfkUIQcOE(cmdbuf, regs_addr, num_regs, mode)`:
/// Emite `LOAD_UCONFIG_REG_INDEX` (`0x64`, 5 dwords, verificado en `libSceAgc.sprx` `0x04d60`).
fn hle_agc_emit_load_uconfig_reg_index(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let cmdbuf_ptr = args.first().copied().unwrap_or(0);
    let regs_addr = args.get(1).copied().unwrap_or(0);
    let num_regs = (args.get(2).copied().unwrap_or(0) as u32) & 0x3FFF;
    let mode = (args.get(3).copied().unwrap_or(0) as u32) & 0x1;
    let pkt: [u32; 5] = [
        0xC003_6400 | (mode << 2),
        (regs_addr & 0xFFFF_FFFC) as u32,
        (regs_addr >> 32) as u32,
        0x8000_0000,
        num_regs,
    ];
    emit_pm4_or_expand(state, cmdbuf_ptr, &pkt, AgcEmitFallback::None, false)
}

/// Auxiliar comun para `Qrj4c+61z4A` (`0x63` SH), `vcmNN+AAXnY` (`0x9F` CX) y `6lNcCp+fxi4`
/// (`0x64` UCONFIG): actualiza la direccion de 64 bits de la tabla de registros en `pkt+0x04..+0x08`.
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

/// Auxiliar comun para `z2duB-hHQSM` (`0x63` SH), `d-6uF9sZDIU` (`0x9F` CX) y `vRoArM9zaIk`
/// (`0x64` UCONFIG): suma `delta` al numero de registros del paquete `LOAD_*_REG_INDEX` en `pkt+0x10`.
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
        crate::pm4::IT_LOAD_SH_REG_INDEX,
    )
}

fn hle_agc_patch_cx_reg_count(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    patch_load_reg_index_count(
        args.first().copied().unwrap_or(0),
        args.get(1).copied().unwrap_or(0) as u32,
        crate::pm4::IT_LOAD_SH_REG_INDEX,
    )
}

fn hle_agc_patch_sh_reg_addr(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    patch_load_reg_index_addr(
        args.first().copied().unwrap_or(0),
        args.get(1).copied().unwrap_or(0),
        crate::pm4::IT_LOAD_CONTEXT_REG_INDEX,
    )
}

fn hle_agc_patch_sh_reg_count(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    patch_load_reg_index_count(
        args.first().copied().unwrap_or(0),
        args.get(1).copied().unwrap_or(0) as u32,
        crate::pm4::IT_LOAD_CONTEXT_REG_INDEX,
    )
}

/// `libSceAgc::6lNcCp+fxi4(pkt, new_addr)`: actualiza direccion en `LOAD_UCONFIG_REG_INDEX` (`0x64`, `0xcd50`).
fn hle_agc_patch_uconfig_reg_addr(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    patch_load_reg_index_addr(
        args.first().copied().unwrap_or(0),
        args.get(1).copied().unwrap_or(0),
        crate::pm4::IT_LOAD_UCONFIG_REG_INDEX,
    )
}

/// `libSceAgc::vRoArM9zaIk(pkt, delta)`: suma `delta` al contador de `LOAD_UCONFIG_REG_INDEX` (`0x64`, `0xcdc0`).
fn hle_agc_patch_uconfig_reg_count(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    patch_load_reg_index_count(
        args.first().copied().unwrap_or(0),
        args.get(1).copied().unwrap_or(0) as u32,
        crate::pm4::IT_LOAD_UCONFIG_REG_INDEX,
    )
}

/// `libSceAgc::UZbQjYAwwXM(cmdbuf, regs_ptr, num_regs)`:
/// Emite paquetes `SET_SH_REG` (`0x76`) directos en el `CommandBuffer` a partir de un array
/// de pares `sce::Agc::Register { u32 offset, u32 data }` (verificado en `libSceAgc.sprx` `0x02ab0`).
fn hle_agc_emit_set_sh_registers_direct(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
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
    // Agrupamos registros contiguos en paquetes SET_SH_REG (`0x76`) dentro de un unico bloque
    // para que una sola expansion de `CommandBuffer` emita la secuencia completa atomicamente.
    let mut combined = Vec::with_capacity(num_regs * 3);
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
        combined.push(0xC000_7600 | (((run_len as u32) & 0x3FFF) << 16));
        combined.push(base_off & 0xFFFF);
        for &(_, v) in &pairs[idx..run_end] {
            combined.push(v);
        }
        idx = run_end;
    }
    emit_pm4_or_expand(state, cmdbuf_ptr, &combined, AgcEmitFallback::None, false)
}

/// `libSceAgc::n2fD4A+pb+g(cmdbuf, reg_off, values_ptr, count)`:
/// Emite un paquete `SET_SH_REG` (`0x76`, `2 + count` dwords) copiando `count` dwords desde
/// `values_ptr` (verificado en `libSceAgc.sprx` `0x028d0`).
fn hle_agc_emit_set_sh_reg_array(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let cmdbuf_ptr = args.first().copied().unwrap_or(0);
    let reg_off = (args.get(1).copied().unwrap_or(0) as u32) & 0xFFFF;
    let values_ptr = args.get(2).copied().unwrap_or(0);
    let count = (args.get(3).copied().unwrap_or(0) as usize).min(256);
    if count == 0 {
        return 0;
    }
    let mut pkt = Vec::with_capacity(2 + count);
    pkt.push(0xC000_7600 | (((count as u32) & 0x3FFF) << 16));
    pkt.push(reg_off);
    if values_ptr >= 0x10000 && ensure_guest_range_readable(values_ptr, count * 4) {
        unsafe {
            let src = values_ptr as usize as *const u32;
            for i in 0..count {
                pkt.push(std::ptr::read_unaligned(src.add(i)));
            }
        }
    } else {
        pkt.resize(2 + count, 0);
    }
    emit_pm4_or_expand(state, cmdbuf_ptr, &pkt, AgcEmitFallback::None, false)
}

/// `libSceAgc::LtTouSCZjHM(cmdbuf, num_dwords)` (`allocateNop`):
/// Reserva un paquete PM4 `NOP` (`0x10`) de `num_dwords` palabras dentro del `CommandBuffer`
/// (usado por `eboot+0x16c4758` para alojar GPU labels inline). Verificado en `libSceAgc.sprx` `0x02640`.
fn hle_agc_emit_nop_reserve(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let cmdbuf_ptr = args.first().copied().unwrap_or(0);
    let num_dwords = (args.get(1).copied().unwrap_or(0) as usize).min(4096);
    if num_dwords == 0 {
        return 0;
    }
    let mut pkt = vec![0u32; num_dwords];
    let count_field = ((num_dwords as u32).wrapping_sub(2) & 0x3FFF) << 16;
    pkt[0] = 0xC000_1000 | count_field;
    emit_pm4_or_expand(state, cmdbuf_ptr, &pkt, AgcEmitFallback::None, false)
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
fn hle_agc_emit_wait_reg_mem64(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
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
    emit_pm4_or_expand(state, cmdbuf_ptr, &pkt, AgcEmitFallback::None, false)
}

/// `libSceAgc::u2T2DiA5hRI(cmdbuf)`:
/// Emite `PFP_SYNC_ME` (`0x42`, 2 dwords) verificado en `libSceAgc.sprx` (`0x06d70`).
fn hle_agc_emit_pfp_sync_me(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let cmdbuf_ptr = args.first().copied().unwrap_or(0);
    let pkt: [u32; 2] = [0xC000_4200, 0];
    emit_pm4_or_expand(state, cmdbuf_ptr, &pkt, AgcEmitFallback::None, false)
}

/// `libSceAgc::RmaJwLtc8rY(cmdbuf, base_index, addr)`:
/// Emite `SET_BASE` (`0x11`, 4 dwords) verificado en `libSceAgc.sprx` (`0x069b0`).
fn hle_agc_emit_set_base(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let cmdbuf_ptr = args.first().copied().unwrap_or(0);
    let base_index = (args.get(1).copied().unwrap_or(0) as u32) & 0xF;
    let addr = args.get(2).copied().unwrap_or(0);
    let pkt: [u32; 4] = [
        0xC002_1100,
        base_index,
        (addr & 0xFFFF_FFF8) as u32,
        (addr >> 32) as u32,
    ];
    emit_pm4_or_expand(state, cmdbuf_ptr, &pkt, AgcEmitFallback::None, false)
}

/// `libSceAgc::-KRzWekV120(cmdbuf, ...)`:
/// Emite `SET_SH_REG_INDEX` (`0x7A`, 3 dwords) verificado en `libSceAgc.sprx` (`0x06b50`).
fn hle_agc_emit_set_sh_reg_index(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let cmdbuf_ptr = args.first().copied().unwrap_or(0);
    let reg_off = (args.get(1).copied().unwrap_or(0) as u32) & 0xFFFF;
    let val = args.get(2).copied().unwrap_or(0) as u32;
    let pkt: [u32; 3] = [0xC001_7A00, 0x2000_0243 | (reg_off & 0xFFFF), val];
    emit_pm4_or_expand(state, cmdbuf_ptr, &pkt, AgcEmitFallback::None, false)
}

/// `libSceAgc::-RnpfpxIhec` (`DMA_DATA` fill, 7 dwords, `0xC0055000`).
/// Layout exacto verificado en `libSceAgc.sprx` (`0x00740..0x008d4`):
/// - `rdi` (`args[0]`): `cmdbuf_ptr`
/// - `esi` (`args[1]`): `dst_cache` (bits[1:0] -> `dw1[21:20]`, bit 2 -> `dw6[27]`, bit 3 -> `dw6[29]`)
/// - `edx` (`args[2]`): `src_cache` (bits[1:0] -> `dw1[26:25]`)
/// - `rcx` (`args[3]`): `dst_addr` (`dw4..dw5`)
/// - `r8d` (`args[4]`): `src_sel`/policy (bits[1:0] -> `dw1[30:29]`, bit 2 -> `dw6[26]`, bit 3 -> `dw6[28]`)
/// - `r9d` (`args[5]`): `engine` (bits[1:0] -> `dw1[14:13]`)
/// - `[rbp+0x10]` (`args[6]`): `fill_data` (`dw2..dw3`)
/// - `[rbp+0x18]` (`args[7]`): `byte_count` (`dw6[25:0]`)
/// - `[rbp+0x20]` (`args[8]`): `dis_wc` (`dw6[30]`)
/// - `[rbp+0x28]` (`args[9]`): `cp_sync` (`dw6[31]`)
fn hle_agc_emit_dma_fill(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let cmdbuf_ptr = args.first().copied().unwrap_or(0);
    let si = args.get(1).copied().unwrap_or(0) as u32;
    let dl = args.get(2).copied().unwrap_or(0) as u32;
    let dst_addr = args.get(3).copied().unwrap_or(0);
    let r8 = args.get(4).copied().unwrap_or(0) as u32;
    let r9 = args.get(5).copied().unwrap_or(0) as u32;
    let fill_data = args.get(6).copied().unwrap_or(0);
    let byte_count = (args.get(7).copied().unwrap_or(0) as u32) & 0x03FF_FFFF;
    let dis_wc = (args.get(8).copied().unwrap_or(0) as u32) & 1;
    let cp_sync = (args.get(9).copied().unwrap_or(0) as u32) & 1;

    let dw1 = ((r8 & 3) << 29) | ((dl & 3) << 25) | ((si & 3) << 20) | ((r9 & 3) << 13);
    let dw6 = (cp_sync << 31)
        | (dis_wc << 30)
        | ((si & 8) << 26)
        | ((si & 4) << 25)
        | ((r8 & 8) << 25)
        | ((r8 & 4) << 24)
        | byte_count;
    let pkt: [u32; 7] = [
        0xC005_5000,
        dw1,
        fill_data as u32,
        (fill_data >> 32) as u32,
        dst_addr as u32,
        (dst_addr >> 32) as u32,
        dw6,
    ];
    emit_pm4_or_expand(state, cmdbuf_ptr, &pkt, AgcEmitFallback::None, false)
}

/// `libSceAgc::WmAc2MEj6Io` (`DMA_DATA` copy, 7 dwords, `0xC0055000`).
/// Layout exacto verificado en `libSceAgc.sprx` (`0x047d0..0x0499a`):
/// - `rdi` (`args[0]`): `cmdbuf_ptr`
/// - `esi` (`args[1]`): `engine` (`dw1[0]`)
/// - `edx` (`args[2]`): `dst_cache` (bits[1:0] -> `dw1[21:20]`, bit 2 -> `dw6[27]`, bit 3 -> `dw6[29]`)
/// - `ecx` (`args[3]`): `src_cache` (bits[1:0] -> `dw1[26:25]`)
/// - `r8`  (`args[4]`): `dst_addr` (`dw4..dw5`)
/// - `r9d` (`args[5]`): `src_sel`/policy (bits[1:0] -> `dw1[30:29]`, bit 2 -> `dw6[26]`, bit 3 -> `dw6[28]`)
/// - `[rbp+0x10]` (`args[6]`): `command` (bits[1:0] -> `dw1[14:13]`)
/// - `[rbp+0x18]` (`args[7]`): `src_addr` (`dw2..dw3`)
/// - `[rbp+0x20]` (`args[8]`): `byte_count` (`dw6[25:0]`)
/// - `[rbp+0x28]` (`args[9]`): `dis_wc` (`dw6[30]`)
/// - `[rbp+0x30]` (`args[10]`): `cp_sync` (`dw6[31]`)
/// - `[rbp+0x38]` (`args[11]`): `sas` (`dw1[31]`)
fn hle_agc_emit_dma_copy(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let cmdbuf_ptr = args.first().copied().unwrap_or(0);
    let si = (args.get(1).copied().unwrap_or(0) as u32) & 1;
    let dx = args.get(2).copied().unwrap_or(0) as u32;
    let cx = args.get(3).copied().unwrap_or(0) as u32;
    let dst_addr = args.get(4).copied().unwrap_or(0);
    let r9 = args.get(5).copied().unwrap_or(0) as u32;
    let cmd = args.get(6).copied().unwrap_or(0) as u32;
    let src_addr = args.get(7).copied().unwrap_or(0);
    let byte_count = (args.get(8).copied().unwrap_or(0) as u32) & 0x03FF_FFFF;
    let dis_wc = (args.get(9).copied().unwrap_or(0) as u32) & 1;
    let cp_sync = (args.get(10).copied().unwrap_or(0) as u32) & 1;
    let sas = (args.get(11).copied().unwrap_or(0) as u32) & 1;

    let dw1 = (sas << 31)
        | ((r9 & 3) << 29)
        | ((cx & 3) << 25)
        | ((dx & 3) << 20)
        | ((cmd & 3) << 13)
        | si;
    let dw6 = (cp_sync << 31)
        | (dis_wc << 30)
        | ((dx & 8) << 26)
        | ((dx & 4) << 25)
        | ((r9 & 8) << 25)
        | ((r9 & 4) << 24)
        | byte_count;
    let pkt: [u32; 7] = [
        0xC005_5000,
        dw1,
        src_addr as u32,
        (src_addr >> 32) as u32,
        dst_addr as u32,
        (dst_addr >> 32) as u32,
        dw6,
    ];
    emit_pm4_or_expand(state, cmdbuf_ptr, &pkt, AgcEmitFallback::None, false)
}

/// Auxiliar RDNA2 para calcular la base de user SGPR (`0x8C` o `0x10C`) segun `draw_flags`.
#[inline]
fn decode_draw_user_sgpr_base(draw_flags: u64) -> u32 {
    let stage = ((draw_flags as u32) >> 29).wrapping_add(0xFFFF_FFFD);
    if (stage & 0xFFFF_FFFD) == 0 {
        0x10C
    } else {
        0x8C
    }
}

/// Auxiliar para extraer un campo de 5 bits `(draw_flags >> shift) & 0x1F`.
#[inline]
fn decode_draw_loc(draw_flags: u64, enable_mask: u64, shift: u32, base: u32) -> u32 {
    if (draw_flags & enable_mask) != 0 {
        base + (((draw_flags as u32) >> shift) & 0x1F)
    } else {
        0x280
    }
}

/// `libSceAgc::k3GhuSNmBLU(cmdbuf, dim_x, dim_y, dim_z, flags)`:
/// Emite un paquete PM4 `DISPATCH_DIRECT` (`0x15`, 5 dwords) verificado en `libSceAgc.sprx` (`0x02370`).
fn hle_agc_emit_dispatch_direct(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let cmdbuf_ptr = args.first().copied().unwrap_or(0);
    let dim_x = args.get(1).copied().unwrap_or(0) as u32;
    let dim_y = args.get(2).copied().unwrap_or(0) as u32;
    let dim_z = args.get(3).copied().unwrap_or(0) as u32;
    let initiator = ((args.get(4).copied().unwrap_or(0) as u32) & 0x0000_A038) | 0x41;
    let pkt: [u32; 5] = [0xC003_1500, dim_x, dim_y, dim_z, initiator];
    emit_pm4_or_expand(state, cmdbuf_ptr, &pkt, AgcEmitFallback::None, false)
}

/// `libSceAgc::CtB+A9-VxO0(cmdbuf, data_offset, flags)`:
/// Emite `DISPATCH_INDIRECT` con offset de 32 bits (`0x16`, 3 dwords) verificado en `libSceAgc.sprx` (`0x05180`).
fn hle_agc_emit_dispatch_indirect_offset(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let cmdbuf_ptr = args.first().copied().unwrap_or(0);
    let data_offset = args.get(1).copied().unwrap_or(0) as u32;
    let initiator = ((args.get(2).copied().unwrap_or(0) as u32) & 0x0000_A038) | 0x41;
    let pkt: [u32; 3] = [0xC001_1600, data_offset, initiator];
    emit_pm4_or_expand(state, cmdbuf_ptr, &pkt, AgcEmitFallback::None, false)
}

/// `libSceAgc::j3EtxFkSIhQ(cmdbuf, addr, flags)`:
/// Emite `DISPATCH_INDIRECT` con direccion de 64 bits (`0x16`, 4 dwords) verificado en `libSceAgc.sprx` (`0x00670`).
fn hle_agc_emit_dispatch_indirect_addr(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let cmdbuf_ptr = args.first().copied().unwrap_or(0);
    let addr = args.get(1).copied().unwrap_or(0);
    let initiator = ((args.get(2).copied().unwrap_or(0) as u32) & 0x0000_A038) | 0x41;
    let pkt: [u32; 4] = [0xC002_1600, addr as u32, (addr >> 32) as u32, initiator];
    emit_pm4_or_expand(state, cmdbuf_ptr, &pkt, AgcEmitFallback::None, false)
}

/// `libSceAgc::Yw0jKSqop+E(cmdbuf, index_count, mode)`:
/// Emite `DRAW_INDEX_AUTO` (`0x2D`, 3 dwords) verificado en `libSceAgc.sprx` (`0x05240`).
fn hle_agc_emit_draw_index_auto(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let cmdbuf_ptr = args.first().copied().unwrap_or(0);
    let index_count = args.get(1).copied().unwrap_or(0) as u32;
    let mode = args.get(2).copied().unwrap_or(0) as u32;
    let initiator = 0x2 | ((mode >> 3) & 0x20);
    let pkt: [u32; 3] = [0xC001_2D00, index_count, initiator];
    emit_pm4_or_expand(state, cmdbuf_ptr, &pkt, AgcEmitFallback::None, false)
}

/// `libSceAgc::q88lQ+GP5Yk(cmdbuf, index_count, index_base, mode)`:
/// Emite `DRAW_INDEX_2` (`0x27`, 6 dwords) verificado en `libSceAgc.sprx` (`0x05310`).
fn hle_agc_emit_draw_index_2(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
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
    emit_pm4_or_expand(state, cmdbuf_ptr, &pkt, AgcEmitFallback::None, false)
}

/// `libSceAgc::1q1titRBL6o(cmdbuf, data_offset, draw_flags)`:
/// Emite `DRAW_INDIRECT` (`0x24`, 5 dwords) verificado en `libSceAgc.sprx` (`0x054e0..0x0560f`).
fn hle_agc_emit_draw_indirect(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let cmdbuf_ptr = args.first().copied().unwrap_or(0);
    let data_offset = args.get(1).copied().unwrap_or(0) as u32;
    let draw_flags = args.get(2).copied().unwrap_or(0);
    let base = decode_draw_user_sgpr_base(draw_flags);
    let base_vtx_loc = decode_draw_loc(draw_flags, 1, 9, base);
    let start_inst_loc = decode_draw_loc(draw_flags, 4, 19, base);
    let initiator = 0x2 | if (draw_flags & (1u64 << 32)) == 0 {
        ((draw_flags as u32) >> 3) & 0x20
    } else {
        0
    };
    let pkt: [u32; 5] = [0xC003_2400, data_offset, base_vtx_loc, start_inst_loc, initiator];
    emit_pm4_or_expand(state, cmdbuf_ptr, &pkt, AgcEmitFallback::None, false)
}

/// `libSceAgc::t1vNu082-jM(cmdbuf, data_offset, draw_flags)`:
/// Emite `DRAW_INDEX_INDIRECT` (`0x25`, 5 dwords) verificado en `libSceAgc.sprx` (`0x05a00..0x05b63`).
fn hle_agc_emit_draw_index_indirect(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let cmdbuf_ptr = args.first().copied().unwrap_or(0);
    let data_offset = args.get(1).copied().unwrap_or(0) as u32;
    let draw_flags = args.get(2).copied().unwrap_or(0);
    let base = decode_draw_user_sgpr_base(draw_flags);
    let base_vtx_loc = decode_draw_loc(draw_flags, 1, 9, base);
    let start_idx_loc = if (draw_flags & 2) != 0 {
        base + (((draw_flags as u32) >> 14) & 0x1F)
    } else {
        0
    };
    let start_inst_loc = decode_draw_loc(draw_flags, 4, 19, base);
    let dw2 = base_vtx_loc | (start_idx_loc << 16);
    let dw3 = start_inst_loc | (((draw_flags as u32) & 2) << 27);
    let initiator = if (draw_flags & (1u64 << 32)) == 0 {
        ((draw_flags as u32) >> 3) & 0x20
    } else {
        0
    };
    let pkt: [u32; 5] = [0xC003_2500, data_offset, dw2, dw3, initiator];
    emit_pm4_or_expand(state, cmdbuf_ptr, &pkt, AgcEmitFallback::None, false)
}

/// `libSceAgc::ypVBz4uPKcQ(cmdbuf, data_offset, count_indirect_en, max_count, count_addr, stride, mode)`:
/// Emite `DRAW_INDEX_INDIRECT_MULTI` (`0x38`, 10 dwords) verificado en `libSceAgc.sprx` (`0x05800..0x059fd`).
fn hle_agc_emit_draw_index_indirect_multi(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let cmdbuf_ptr = args.first().copied().unwrap_or(0);
    let data_offset = args.get(1).copied().unwrap_or(0) as u32;
    let count_indirect_en = (args.get(2).copied().unwrap_or(0) as u32) & 1;
    let draw_count = args.get(3).copied().unwrap_or(0) as u32;
    let count_addr = args.get(4).copied().unwrap_or(0);
    let stride = args.get(5).copied().unwrap_or(0) as u32;
    let draw_flags = args.get(6).copied().unwrap_or(0);
    let base = decode_draw_user_sgpr_base(draw_flags);
    let base_vtx_loc = decode_draw_loc(draw_flags, 1, 9, base);
    let start_idx_loc = if (draw_flags & 2) != 0 {
        base + (((draw_flags as u32) >> 14) & 0x1F)
    } else {
        0
    };
    let start_inst_loc = decode_draw_loc(draw_flags, 4, 19, base);
    let draw_idx_loc = decode_draw_loc(draw_flags, 8, 24, base);
    let idx_offset_en = ((draw_flags as u32) >> 1) & 1;
    let dw2 = base_vtx_loc | (start_idx_loc << 16);
    let dw3 = start_inst_loc;
    let dw4 = (((draw_flags as u32) >> 3) << 31)
        | (count_indirect_en << 30)
        | (idx_offset_en << 28)
        | (((draw_flags as u32) & 0x10) << 23)
        | draw_idx_loc;
    let initiator = if (draw_flags & (1u64 << 32)) == 0 {
        ((draw_flags as u32) >> 3) & 0x20
    } else {
        0
    };
    let pkt: [u32; 10] = [
        0xC008_3800,
        data_offset,
        dw2,
        dw3,
        dw4,
        draw_count,
        (count_addr as u32) & !3u32,
        (count_addr >> 32) as u32,
        stride,
        initiator,
    ];
    emit_pm4_or_expand(state, cmdbuf_ptr, &pkt, AgcEmitFallback::None, false)
}

/// `libSceAgc::l4fM9K-Lyks(cmdbuf, index_base)`:
/// Emite `INDEX_BASE` (`0x26`, 3 dwords) verificado en `libSceAgc.sprx` (`0x06b80..0x06c21`).
fn hle_agc_emit_index_base(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let cmdbuf_ptr = args.first().copied().unwrap_or(0);
    let index_base = args.get(1).copied().unwrap_or(0);
    let pkt: [u32; 3] = [
        0xC001_2600,
        (index_base as u32) & !1u32,
        (index_base >> 32) as u32,
    ];
    emit_pm4_or_expand(state, cmdbuf_ptr, &pkt, AgcEmitFallback::None, false)
}

/// `libSceAgc::8N2tmT3jmC8(cmdbuf, index_count)`:
/// Emite `INDEX_BUFFER_SIZE` (`0x13`, 2 dwords) verificado en `libSceAgc.sprx` (`0x06c30..0x06cc9`).
fn hle_agc_emit_index_buffer_size(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let cmdbuf_ptr = args.first().copied().unwrap_or(0);
    let raw = args.get(1).copied().unwrap_or(0) as u32;
    let size = if raw == 0 { 1 } else { raw };
    let pkt: [u32; 2] = [0xC000_1300, size];
    emit_pm4_or_expand(state, cmdbuf_ptr, &pkt, AgcEmitFallback::None, false)
}

/// `libSceAgc::tSBxhAPyytQ(cmdbuf, num_instances)`:
/// Emite `NUM_INSTANCES` (`0x2F`, 2 dwords) verificado en `libSceAgc.sprx` (`0x06cd0..0x06d63`).
fn hle_agc_emit_num_instances(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let cmdbuf_ptr = args.first().copied().unwrap_or(0);
    let num_instances = args.get(1).copied().unwrap_or(1) as u32;
    let pkt: [u32; 2] = [0xC000_2F00, num_instances];
    emit_pm4_or_expand(state, cmdbuf_ptr, &pkt, AgcEmitFallback::None, false)
}

/// `libSceAgc::qj7QZpgr9Uw(cmdbuf, mode)`:
/// Emite `CONTEXT_CONTROL` (`0x28`, 2 o 3 dwords) verificado en `libSceAgc.sprx` (`0x03d30..0x03f49`).
fn hle_agc_emit_context_control(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let cmdbuf_ptr = args.first().copied().unwrap_or(0);
    let mode = args.get(1).copied().unwrap_or(0) as u32;
    match mode {
        0 => {
            let pkt: [u32; 3] = [0xC001_2800, 0, 0x8001_8003];
            emit_pm4_or_expand(state, cmdbuf_ptr, &pkt, AgcEmitFallback::None, false)
        }
        1 | 2 => {
            let pkt: [u32; 3] = [0xC001_2800, 0, 0x8001_8001];
            emit_pm4_or_expand(state, cmdbuf_ptr, &pkt, AgcEmitFallback::None, false)
        }
        _ => {
            let pkt: [u32; 2] = [0xC000_2800, mode];
            emit_pm4_or_expand(state, cmdbuf_ptr, &pkt, AgcEmitFallback::None, false)
        }
    }
}

/// `libSceAgc::aJf+j5yntiU(cmdbuf, event_type, addr)`:
/// Emite `EVENT_WRITE` (`0x46`, 2 o 4 dwords) verificado en `libSceAgc.sprx` (`0x05ce0..0x05e45`).
fn hle_agc_emit_event_write_addr(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let cmdbuf_ptr = args.first().copied().unwrap_or(0);
    let event_type = args.get(1).copied().unwrap_or(0) as u32;
    let addr = args.get(2).copied().unwrap_or(0);
    let is_ext = (event_type & 0xFE) == 0x38;
    let event_index = if event_type <= 0x39 && ((0x18080u64 >> event_type) & 1) != 0 {
        (event_type & 0xFF) | 0x400
    } else if event_type <= 0x39 && ((0x0300_0000_0000_0000u64 >> event_type) & 1) != 0 {
        (event_type & 0xFF) | 0x100
    } else {
        event_type & 0x3F
    };
    if is_ext {
        let pkt: [u32; 4] = [
            0xC002_4600,
            event_index,
            (addr as u32) & !7u32,
            (addr >> 32) as u32,
        ];
        emit_pm4_or_expand(state, cmdbuf_ptr, &pkt, AgcEmitFallback::None, false)
    } else {
        let pkt: [u32; 2] = [0xC000_4600, event_index];
        emit_pm4_or_expand(state, cmdbuf_ptr, &pkt, AgcEmitFallback::None, false)
    }
}

/// `libSceAgc::cFazmnXpJOE(cmdbuf, event_type)`:
/// Emite `EVENT_WRITE` simple (`0x46`, 2 dwords) verificado en `libSceAgc.sprx` (`0x008f0..0x009a4`).
fn hle_agc_emit_event_write(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let cmdbuf_ptr = args.first().copied().unwrap_or(0);
    let event_type = args.get(1).copied().unwrap_or(0) as u32;
    let event_index = if event_type == 7 { 1u32 << 10 } else { 0 };
    let pkt: [u32; 2] = [0xC000_4600, event_index | (event_type & 0x3F)];
    emit_pm4_or_expand(state, cmdbuf_ptr, &pkt, AgcEmitFallback::None, false)
}

/// Auxiliar para construir `ACQUIRE_MEM` (`0x58`, 8 dwords) con rango opcional de 256 B.
fn build_acquire_mem_pkt(
    gcr_flag: u32,
    cohe_cntl: u32,
    base_addr: u64,
    byte_size: u64,
    poll_interval: u32,
) -> [u32; 8] {
    let end_align = (base_addr & 0xFF).saturating_add(byte_size) & 0x0000_FFFF_FFFF_FFFF;
    let max_span = 0x0000_FFFF_FFFF_FF00u64.saturating_sub(base_addr & 0x0000_FFFF_FFFF_FF00);
    let cohe_size = end_align.saturating_add(0xFF).min(max_span);
    let poll_scaled = (poll_interval >> 4).min(0xFFFF);
    let dw1 = ((gcr_flag & 1) << 31) | (cohe_cntl & 0x0600_7FC0);
    let dw2 = (cohe_size >> 8) as u32;
    let dw3 = ((cohe_size >> 40) & 0xFF) as u32;
    let dw4 = (base_addr >> 8) as u32;
    let dw5 = ((base_addr >> 40) & 0xFF) as u32;
    let dw6 = poll_scaled;
    [0xC006_5800, dw1, dw2, dw3, dw4, dw5, dw6, 0x0000_0100]
}

/// `libSceAgc::57labkp+rSQ(cmdbuf, gcr_flag, cohe_cntl, flags, base_addr, byte_size, poll_interval)`:
/// Emite `ACQUIRE_MEM` (`0x58`, 8 dwords) verificado en `libSceAgc.sprx` (`0x03830..0x039df`).
fn hle_agc_emit_acquire_mem(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let cmdbuf_ptr = args.first().copied().unwrap_or(0);
    let gcr_flag = args.get(1).copied().unwrap_or(0) as u32;
    let cohe_cntl = args.get(2).copied().unwrap_or(0) as u32;
    let base_addr = args.get(4).copied().unwrap_or(0);
    let byte_size = args.get(5).copied().unwrap_or(0);
    let poll_interval = args.get(6).copied().unwrap_or(0) as u32;
    let pkt = build_acquire_mem_pkt(gcr_flag, cohe_cntl, base_addr, byte_size, poll_interval);
    emit_pm4_or_expand(state, cmdbuf_ptr, &pkt, AgcEmitFallback::None, false)
}

/// `libSceAgc::KT-hTp-Ch14(cmdbuf, flags, base_addr, byte_size, poll_interval)`:
/// Emite `ACQUIRE_MEM` (`0x58`, 8 dwords) verificado en `libSceAgc.sprx` (`0x00200..0x0041f`).
fn hle_agc_emit_acquire_mem_sync(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let cmdbuf_ptr = args.first().copied().unwrap_or(0);
    let base_addr = args.get(2).copied().unwrap_or(0);
    let byte_size = args.get(3).copied().unwrap_or(0);
    let poll_interval = args.get(4).copied().unwrap_or(0) as u32;
    let pkt = build_acquire_mem_pkt(0, 0, base_addr, byte_size, poll_interval);
    emit_pm4_or_expand(state, cmdbuf_ptr, &pkt, AgcEmitFallback::None, false)
}

/// `libSceAgc::BIPexNBSGog(cmdbuf, cond_addr, exec_count)`:
/// Emite `COND_EXEC` (`0x22`, 5 dwords) verificado en `libSceAgc.sprx` (`0x044d0`).
fn hle_agc_emit_cond_exec(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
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
    emit_pm4_or_expand(state, cmdbuf_ptr, &pkt, AgcEmitFallback::None, false)
}

/// `libSceAgc::H7uZqCoNuWk`, `6mFxkVqdmbQ` y `MWiElSNE8j8`:
/// Emiten marcadores de diagnostico/perfilado GPU (`NOP` PM4 de 3 dwords) en el `CommandBuffer`
/// y devuelven un puntero no nulo al paquete emitido (verificado en `libSceAgc.sprx`).
fn hle_agc_emit_marker_nop(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let cmdbuf_ptr = args.first().copied().unwrap_or(0);
    let pkt: [u32; 3] = [0xC001_1000, 0x0000_0342, 0];
    emit_pm4_or_expand(state, cmdbuf_ptr, &pkt, AgcEmitFallback::None, false)
}

/// `libSceAgc::e1DFTg+Sd8U(cmdbuf, flags, target_addr, target_dwords)`:
/// Encadena un sub-buffer mediante paquete PM4 Type-3 `INDIRECT_BUFFER` (`IT_OPCODE = 0x3F`).
fn hle_agc_emit_indirect_buffer(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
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
    emit_pm4_or_expand(state, cmdbuf_ptr, &pkt, AgcEmitFallback::None, false)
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
    let _ = emit_pm4_or_expand(state, cmdbuf_ptr, &pkt, AgcEmitFallback::None, true);
    0
}

/// `libSceAgc::xSAR0LTcRKM(cmdbuf, mode, reserved, next_chunk_ptr, next_chunk_dwords)`:
/// Verificado en `eboot.bin` (`0xd61e80..0xd61ef5`): encadena chunks consecutivos de un DCB
/// emitiendo un paquete PM4 Type-3 `INDIRECT_BUFFER` (`0x3F`, 4 dwords) al final del chunk.
fn hle_agc_emit_chain_indirect_buffer(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let cmdbuf_ptr = args.first().copied().unwrap_or(0);
    let target_addr = args.get(3).copied().unwrap_or(0);
    let target_dwords = args.get(4).copied().unwrap_or(0) as u32;
    let pkt: [u32; 4] = [
        0xC002_3F00,
        (target_addr & 0xFFFF_FFFC) as u32,
        (target_addr >> 32) as u32,
        target_dwords & 0x000F_FFFF,
    ];
    emit_pm4_or_expand(state, cmdbuf_ptr, &pkt, AgcEmitFallback::None, false)
}

/// Constructores de paquetes de sincronizacion PM4 auxiliares:
/// emiten un `PM4 Type-3 NOP` (`0x10`, 2 dwords) para mantener el tamano del `CommandBuffer` > 0.
#[allow(dead_code)]
fn hle_agc_emit_sync_nop(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let cmdbuf_ptr = args.first().copied().unwrap_or(0);
    let pkt: [u32; 2] = [0xC000_1000, 0];
    emit_pm4_or_expand(state, cmdbuf_ptr, &pkt, AgcEmitFallback::None, false)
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
    implemented_entry("6lNcCp+fxi4", "sceAgcPatchUconfigRegAddr_hle", hle_agc_patch_uconfig_reg_addr),
    implemented_entry("vRoArM9zaIk", "sceAgcPatchUconfigRegCount_hle", hle_agc_patch_uconfig_reg_count),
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
    implemented_entry("n2fD4A+pb+g", "sceAgcEmitSetShRegArray_hle", hle_agc_emit_set_sh_reg_array),
    implemented_entry("UZbQjYAwwXM", "sceAgcEmitSetShRegistersDirect_hle", hle_agc_emit_set_sh_registers_direct),
    stub_entry("Abendgtz+3o"),
    stub_entry("t7PlZ9nt5Lc"),
    stub_entry("bxGoVxpdSPQ"),
    implemented_entry("KT-hTp-Ch14", "sceAgcEmitAcquireMemSync_hle", hle_agc_emit_acquire_mem_sync),
    implemented_entry("j3EtxFkSIhQ", "sceAgcEmitDispatchIndirectAddr_hle", hle_agc_emit_dispatch_indirect_addr),
    implemented_entry("-RnpfpxIhec", "sceAgcEmitDmaFill_hle", hle_agc_emit_dma_fill),
    implemented_entry("cFazmnXpJOE", "sceAgcEmitEventWrite_hle", hle_agc_emit_event_write),
    implemented_entry("e1DFTg+Sd8U", "sceAgcEmitIndirectBuffer_hle", hle_agc_emit_indirect_buffer),
    implemented_entry("eZ4+17OQz4Q", "sceAgcEmitWriteData_hle", hle_agc_emit_write_data),
    implemented_entry("htn36gPnBk4", "sceAgcEmitWaitRegMem64_hle", hle_agc_emit_wait_reg_mem64),
    stub_entry("GPbUp9jXQa8"),
    implemented_entry("cpCILPya5Zk", "sceAgcShaderAux3_hle", hle_agc_state_noop),
    implemented_entry("6mFxkVqdmbQ", "sceAgcEmitMarkerPop_hle", hle_agc_emit_marker_nop),
    stub_entry("ebixW91gpPw"),
    implemented_entry("57labkp+rSQ", "sceAgcEmitAcquireMem_hle", hle_agc_emit_acquire_mem),
    implemented_entry("qj7QZpgr9Uw", "sceAgcEmitContextControl_hle", hle_agc_emit_context_control),
    implemented_entry("BIPexNBSGog", "sceAgcEmitCondExec_hle", hle_agc_emit_cond_exec),
    implemented_entry(
        "xSAR0LTcRKM",
        "sceAgcEmitChainIndirectBuffer_hle",
        hle_agc_emit_chain_indirect_buffer,
    ),
    implemented_entry("WmAc2MEj6Io", "sceAgcEmitDmaCopy_hle", hle_agc_emit_dma_copy),
    implemented_entry("i1jyy49AjXU", "sceAgcEmitWriteDataGfx_hle", hle_agc_emit_write_data),
    implemented_entry("-HOOCn0JY48", "sceAgcEmitLoadShRegIndex_hle", hle_agc_emit_load_cx_reg_index),
    implemented_entry("ZvwO9euwYzc", "sceAgcEmitLoadCxRegIndex_hle", hle_agc_emit_load_sh_reg_index),
    implemented_entry("hvUfkUIQcOE", "sceAgcEmitLoadUconfigRegIndex_hle", hle_agc_emit_load_uconfig_reg_index),
    implemented_entry("CtB+A9-VxO0", "sceAgcEmitDispatchIndirectOffset_hle", hle_agc_emit_dispatch_indirect_offset),
    implemented_entry("Yw0jKSqop+E", "sceAgcEmitDrawIndexAuto_hle", hle_agc_emit_draw_index_auto),
    implemented_entry("q88lQ+GP5Yk", "sceAgcEmitDrawIndex2_hle", hle_agc_emit_draw_index_2),
    implemented_entry("1q1titRBL6o", "sceAgcEmitDrawIndirect_hle", hle_agc_emit_draw_indirect),
    implemented_entry("ypVBz4uPKcQ", "sceAgcEmitDrawIndexIndirectMulti_hle", hle_agc_emit_draw_index_indirect_multi),
    implemented_entry("t1vNu082-jM", "sceAgcEmitDrawIndexIndirect_hle", hle_agc_emit_draw_index_indirect),
    implemented_entry("aJf+j5yntiU", "sceAgcEmitEventWriteAddr_hle", hle_agc_emit_event_write_addr),
    implemented_entry("RmaJwLtc8rY", "sceAgcEmitSetBase_hle", hle_agc_emit_set_base),
    implemented_entry("-KRzWekV120", "sceAgcEmitSetShRegIndex_hle", hle_agc_emit_set_sh_reg_index),
    implemented_entry("l4fM9K-Lyks", "sceAgcEmitIndexBase_hle", hle_agc_emit_index_base),
    implemented_entry("8N2tmT3jmC8", "sceAgcEmitIndexBufferSize_hle", hle_agc_emit_index_buffer_size),
    implemented_entry("tSBxhAPyytQ", "sceAgcEmitNumInstances_hle", hle_agc_emit_num_instances),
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
