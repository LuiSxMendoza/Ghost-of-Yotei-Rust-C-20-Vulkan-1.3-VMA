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

use std::collections::{BTreeSet, HashMap};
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
    /// Fase 25: mapa sin tope `code_ptr -> code_size` (exacto y alineado a 256 B) para evitar
    /// truncamiento a 4096 B al levantar shaders creados mas alla de la entrada #4096.
    pub shader_code_sizes: HashMap<u64, u32>,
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

// Tablas publicas de sceAgcGetRegisterDefaults2 (version 13 / GFX10.3 Oberon V11),
// con el ajuste 0x0201 |= 0x00010000. Sustituyen los offsets sinteticos 1..=60.
pub const AGC_REG_DEFAULTS_COUNT: usize = 137;
const AGC_V11_BANK0_REGS: &[(u16, u32)] = &[
    (0x0202, 0x00cc0010), (0x0109, 0x00000010), (0x01e0, 0x20010001), (0x0104, 0x00000000), (0x008f, 0x00000000),
    (0x008e, 0x00000000), (0x02dc, 0x0000aa00), (0x0001, 0x11000100), (0x0200, 0x00000000), (0x0201, 0x00010000),
    (0x02af, 0x00040000), (0x0000, 0x00000000), (0x0006, 0x00000000), (0x001f, 0x00000000), (0x0203, 0x00000000),
    (0x00db, 0x00000000), (0x02b0, 0x00000000), (0x02b1, 0x00000000), (0x010c, 0x00000000), (0x010d, 0x00000000),
    (0x010b, 0x00000000), (0x00db, 0x00000000), (0x01ff, 0x00000000), (0x0204, 0x00000000), (0x020d, 0x00000000),
    (0x00db, 0x00002000), (0x0206, 0x0000043f), (0x02f8, 0x00000000), (0x0083, 0x0000ffff), (0x0313, 0x00006000),
    (0x00f0, 0x00000000), (0x00ea, 0x00000000), (0x00e9, 0x00000000), (0x0292, 0x00000002), (0x0293, 0x06020000),
    (0x00e8, 0x00000000), (0x0080, 0x00000000), (0x0211, 0x00000000), (0x0210, 0x04000000), (0x008d, 0x00000000),
    (0x0282, 0x00000008), (0x0281, 0xffff0000), (0x0280, 0x00080008), (0x02df, 0x00000000), (0x02de, 0x000001e9),
    (0x0205, 0x00000240), (0x020c, 0x00000021), (0x02f9, 0x0000002d), (0x00db, 0x00000000), (0x01ba, 0x00000000),
    (0x02a6, 0x00000000), (0x02ce, 0x00000400), (0x029b, 0x00000002), (0x02d6, 0x00000000), (0x0103, 0xffffffff),
    (0x02a1, 0x00000000), (0x02ad, 0x00000000), (0x02d5, 0x00002000), (0x02d4, 0x88101000), (0x02db, 0x00000000),
    (0x02f5, 0x00000000), (0x02f6, 0x00000000), (0x02fe, 0x00000000), (0x02ff, 0x00000000), (0x0300, 0x00000000),
    (0x0301, 0x00000000), (0x0302, 0x00000000), (0x0303, 0x00000000), (0x0304, 0x00000000), (0x0305, 0x00000000),
    (0x0306, 0x00000000), (0x0307, 0x00000000), (0x0308, 0x00000000), (0x0309, 0x00000000), (0x030a, 0x00000000),
    (0x030b, 0x00000000), (0x030c, 0x00000000), (0x030d, 0x00000000), (0x030e, 0xffffffff), (0x030f, 0xffffffff),
    (0x0311, 0x01fd2002), (0x0312, 0x03ff0080), (0x0105, 0x00000000), (0x0106, 0x00000000), (0x0107, 0x00000000),
    (0x0108, 0x00000000), (0x01e0, 0x20010001), (0x01e1, 0x20010001), (0x01e2, 0x20010001), (0x01e3, 0x20010001),
    (0x01e4, 0x20010001), (0x01e5, 0x20010001), (0x01e6, 0x20010001), (0x01e7, 0x20010001), (0x0020, 0x00000000),
    (0x0021, 0x00000000), (0x0084, 0x00000000), (0x0085, 0x20002000), (0x0086, 0x00000000), (0x0087, 0x20002000),
    (0x0088, 0x00000000), (0x0089, 0x20002000), (0x008a, 0x00000000), (0x008b, 0x20002000), (0x00db, 0x00000000),
    (0x0008, 0x00000000), (0x0009, 0x00000000), (0x0010, 0x80000180), (0x0011, 0x20000180), (0x0012, 0x00000000),
    (0x0013, 0x00000000), (0x0014, 0x00000000), (0x0015, 0x00000000), (0x001a, 0x00000000), (0x001b, 0x00000000),
    (0x001c, 0x00000000), (0x001d, 0x00000000), (0x001e, 0x00000000), (0x0002, 0x00000000), (0x0005, 0x00000000),
    (0x02af, 0x00040000), (0x0007, 0x00000000), (0x000b, 0x00000000), (0x000a, 0x00000000), (0x00eb, 0xff00ff00),
    (0x00ec, 0x00010000), (0x00f1, 0x00000000), (0x00f2, 0x00000000), (0x0090, 0x80000000), (0x0091, 0x40004000),
    (0x02fa, 0x3f800000), (0x02fb, 0x3f800000), (0x02fc, 0x3f800000), (0x02fd, 0x3f800000), (0x02e2, 0x00000000),
    (0x02e3, 0x00000000), (0x02e0, 0x00000000), (0x02e1, 0x00000000), (0x0003, 0x00000000), (0x0004, 0x00000000),
    (0x0318, 0x00000000), (0x031b, 0x00000000), (0x031c, 0x00000000), (0x031d, 0x00000000), (0x031e, 0x00000048),
    (0x031f, 0x00000000), (0x0321, 0x00000000), (0x0323, 0x00000000), (0x0324, 0x00000000), (0x0325, 0x00000000),
    (0x0390, 0x00000000), (0x0398, 0x00000000), (0x03a0, 0x00000000), (0x03a8, 0x00000000), (0x03b0, 0x00000000),
    (0x03b8, 0x08c6c000), (0x0327, 0x00000000), (0x032a, 0x00000000), (0x032b, 0x00000000), (0x032c, 0x00000000),
    (0x032d, 0x00000048), (0x032e, 0x00000000), (0x0330, 0x00000000), (0x0332, 0x00000000), (0x0333, 0x00000000),
    (0x0334, 0x00000000), (0x0391, 0x00000000), (0x0399, 0x00000000), (0x03a1, 0x00000000), (0x03a9, 0x00000000),
    (0x03b1, 0x00000000), (0x03b9, 0x08c6c000), (0x0336, 0x00000000), (0x0339, 0x00000000), (0x033a, 0x00000000),
    (0x033b, 0x00000000), (0x033c, 0x00000048), (0x033d, 0x00000000), (0x033f, 0x00000000), (0x0341, 0x00000000),
    (0x0342, 0x00000000), (0x0343, 0x00000000), (0x0392, 0x00000000), (0x039a, 0x00000000), (0x03a2, 0x00000000),
    (0x03aa, 0x00000000), (0x03b2, 0x00000000), (0x03ba, 0x08c6c000), (0x0345, 0x00000000), (0x0348, 0x00000000),
    (0x0349, 0x00000000), (0x034a, 0x00000000), (0x034b, 0x00000048), (0x034c, 0x00000000), (0x034e, 0x00000000),
    (0x0350, 0x00000000), (0x0351, 0x00000000), (0x0352, 0x00000000), (0x0393, 0x00000000), (0x039b, 0x00000000),
    (0x03a3, 0x00000000), (0x03ab, 0x00000000), (0x03b3, 0x00000000), (0x03bb, 0x08c6c000), (0x0354, 0x00000000),
    (0x0357, 0x00000000), (0x0358, 0x00000000), (0x0359, 0x00000000), (0x035a, 0x00000048), (0x035b, 0x00000000),
    (0x035d, 0x00000000), (0x035f, 0x00000000), (0x0360, 0x00000000), (0x0361, 0x00000000), (0x0394, 0x00000000),
    (0x039c, 0x00000000), (0x03a4, 0x00000000), (0x03ac, 0x00000000), (0x03b4, 0x00000000), (0x03bc, 0x08c6c000),
    (0x0363, 0x00000000), (0x0366, 0x00000000), (0x0367, 0x00000000), (0x0368, 0x00000000), (0x0369, 0x00000048),
    (0x036a, 0x00000000), (0x036c, 0x00000000), (0x036e, 0x00000000), (0x036f, 0x00000000), (0x0370, 0x00000000),
    (0x0395, 0x00000000), (0x039d, 0x00000000), (0x03a5, 0x00000000), (0x03ad, 0x00000000), (0x03b5, 0x00000000),
    (0x03bd, 0x08c6c000), (0x0372, 0x00000000), (0x0375, 0x00000000), (0x0376, 0x00000000), (0x0377, 0x00000000),
    (0x0378, 0x00000048), (0x0379, 0x00000000), (0x037b, 0x00000000), (0x037d, 0x00000000), (0x037e, 0x00000000),
    (0x037f, 0x00000000), (0x0396, 0x00000000), (0x039e, 0x00000000), (0x03a6, 0x00000000), (0x03ae, 0x00000000),
    (0x03b6, 0x00000000), (0x03be, 0x08c6c000), (0x0381, 0x00000000), (0x0384, 0x00000000), (0x0385, 0x00000000),
    (0x0386, 0x00000000), (0x0387, 0x00000048), (0x0388, 0x00000000), (0x038a, 0x00000000), (0x038c, 0x00000000),
    (0x038d, 0x00000000), (0x038e, 0x00000000), (0x0397, 0x00000000), (0x039f, 0x00000000), (0x03a7, 0x00000000),
    (0x03af, 0x00000000), (0x03b7, 0x00000000), (0x03bf, 0x08c6c000), (0x000c, 0x00000000), (0x000d, 0x40004000),
    (0x0191, 0x00000000), (0x0192, 0x00000000), (0x0193, 0x00000000), (0x0194, 0x00000000), (0x0195, 0x00000000),
    (0x0196, 0x00000000), (0x0197, 0x00000000), (0x0198, 0x00000000), (0x0199, 0x00000000), (0x019a, 0x00000000),
    (0x019b, 0x00000000), (0x019c, 0x00000000), (0x019d, 0x00000000), (0x019e, 0x00000000), (0x019f, 0x00000000),
    (0x01a0, 0x00000000), (0x01a1, 0x00000000), (0x01a2, 0x00000000), (0x01a3, 0x00000000), (0x01a4, 0x00000000),
    (0x01a5, 0x00000000), (0x01a6, 0x00000000), (0x01a7, 0x00000000), (0x01a8, 0x00000000), (0x01a9, 0x00000000),
    (0x01aa, 0x00000000), (0x01ab, 0x00000000), (0x01ac, 0x00000000), (0x01ad, 0x00000000), (0x01ae, 0x00000000),
    (0x01af, 0x00000000), (0x01b0, 0x00000000), (0x016f, 0x00000000), (0x0170, 0x00000000), (0x0171, 0x00000000),
    (0x0172, 0x00000000), (0x0173, 0x00000000), (0x0174, 0x00000000), (0x0175, 0x00000000), (0x0176, 0x00000000),
    (0x0177, 0x00000000), (0x0178, 0x00000000), (0x0179, 0x00000000), (0x017a, 0x00000000), (0x017b, 0x00000000),
    (0x017c, 0x00000000), (0x017d, 0x00000000), (0x017e, 0x00000000), (0x017f, 0x00000000), (0x0180, 0x00000000),
    (0x0181, 0x00000000), (0x0182, 0x00000000), (0x0183, 0x00000000), (0x0184, 0x00000000), (0x0185, 0x00000000),
    (0x0186, 0x00000000), (0x010f, 0x3f800000), (0x0111, 0x3f800000), (0x0113, 0x3f800000), (0x0110, 0x00000000),
    (0x0112, 0x00000000), (0x0114, 0x00000000), (0x0094, 0x80000000), (0x0095, 0x40004000), (0x00b4, 0x00000000),
    (0x00b5, 0x00000000), (0x0115, 0x3f800000), (0x0117, 0x3f800000), (0x0119, 0x3f800000), (0x0116, 0x00000000),
    (0x0118, 0x00000000), (0x011a, 0x00000000), (0x0096, 0x80000000), (0x0097, 0x40004000), (0x00b6, 0x00000000),
    (0x00b7, 0x00000000), (0x011b, 0x3f800000), (0x011d, 0x3f800000), (0x011f, 0x3f800000), (0x011c, 0x00000000),
    (0x011e, 0x00000000), (0x0120, 0x00000000), (0x0098, 0x80000000), (0x0099, 0x40004000), (0x00b8, 0x00000000),
    (0x00b9, 0x00000000), (0x0121, 0x3f800000), (0x0123, 0x3f800000), (0x0125, 0x3f800000), (0x0122, 0x00000000),
    (0x0124, 0x00000000), (0x0126, 0x00000000), (0x009a, 0x80000000), (0x009b, 0x40004000), (0x00ba, 0x00000000),
    (0x00bb, 0x00000000), (0x0127, 0x3f800000), (0x0129, 0x3f800000), (0x012b, 0x3f800000), (0x0128, 0x00000000),
    (0x012a, 0x00000000), (0x012c, 0x00000000), (0x009c, 0x80000000), (0x009d, 0x40004000), (0x00bc, 0x00000000),
    (0x00bd, 0x00000000), (0x012d, 0x3f800000), (0x012f, 0x3f800000), (0x0131, 0x3f800000), (0x012e, 0x00000000),
    (0x0130, 0x00000000), (0x0132, 0x00000000), (0x009e, 0x80000000), (0x009f, 0x40004000), (0x00be, 0x00000000),
    (0x00bf, 0x00000000), (0x0133, 0x3f800000), (0x0135, 0x3f800000), (0x0137, 0x3f800000), (0x0134, 0x00000000),
    (0x0136, 0x00000000), (0x0138, 0x00000000), (0x00a0, 0x80000000), (0x00a1, 0x40004000), (0x00c0, 0x00000000),
    (0x00c1, 0x00000000), (0x0139, 0x3f800000), (0x013b, 0x3f800000), (0x013d, 0x3f800000), (0x013a, 0x00000000),
    (0x013c, 0x00000000), (0x013e, 0x00000000), (0x00a2, 0x80000000), (0x00a3, 0x40004000), (0x00c2, 0x00000000),
    (0x00c3, 0x00000000), (0x013f, 0x3f800000), (0x0141, 0x3f800000), (0x0143, 0x3f800000), (0x0140, 0x00000000),
    (0x0142, 0x00000000), (0x0144, 0x00000000), (0x00a4, 0x80000000), (0x00a5, 0x40004000), (0x00c4, 0x00000000),
    (0x00c5, 0x00000000), (0x0145, 0x3f800000), (0x0147, 0x3f800000), (0x0149, 0x3f800000), (0x0146, 0x00000000),
    (0x0148, 0x00000000), (0x014a, 0x00000000), (0x00a6, 0x80000000), (0x00a7, 0x40004000), (0x00c6, 0x00000000),
    (0x00c7, 0x00000000), (0x014b, 0x3f800000), (0x014d, 0x3f800000), (0x014f, 0x3f800000), (0x014c, 0x00000000),
    (0x014e, 0x00000000), (0x0150, 0x00000000), (0x00a8, 0x80000000), (0x00a9, 0x40004000), (0x00c8, 0x00000000),
    (0x00c9, 0x00000000), (0x0151, 0x3f800000), (0x0153, 0x3f800000), (0x0155, 0x3f800000), (0x0152, 0x00000000),
    (0x0154, 0x00000000), (0x0156, 0x00000000), (0x00aa, 0x80000000), (0x00ab, 0x40004000), (0x00ca, 0x00000000),
    (0x00cb, 0x00000000), (0x0157, 0x3f800000), (0x0159, 0x3f800000), (0x015b, 0x3f800000), (0x0158, 0x00000000),
    (0x015a, 0x00000000), (0x015c, 0x00000000), (0x00ac, 0x80000000), (0x00ad, 0x40004000), (0x00cc, 0x00000000),
    (0x00cd, 0x00000000), (0x015d, 0x3f800000), (0x015f, 0x3f800000), (0x0161, 0x3f800000), (0x015e, 0x00000000),
    (0x0160, 0x00000000), (0x0162, 0x00000000), (0x00ae, 0x80000000), (0x00af, 0x40004000), (0x00ce, 0x00000000),
    (0x00cf, 0x00000000), (0x0163, 0x3f800000), (0x0165, 0x3f800000), (0x0167, 0x3f800000), (0x0164, 0x00000000),
    (0x0166, 0x00000000), (0x0168, 0x00000000), (0x00b0, 0x80000000), (0x00b1, 0x40004000), (0x00d0, 0x00000000),
    (0x00d1, 0x00000000), (0x0169, 0x3f800000), (0x016b, 0x3f800000), (0x016d, 0x3f800000), (0x016a, 0x00000000),
    (0x016c, 0x00000000), (0x016e, 0x00000000), (0x00b2, 0x80000000), (0x00b3, 0x40004000), (0x00d2, 0x00000000),
    (0x00d3, 0x00000000), (0x0081, 0x80000000), (0x0082, 0x40004000),
];
const AGC_V11_BANK0_PTRS: &[u16] = &[
    0x0000, 0x0001, 0x0002, 0x0003, 0x0004, 0x0005, 0x0006, 0x0007, 0x0008, 0x0009, 0x000a, 0x000b,
    0x000c, 0x000d, 0x000e, 0x000f, 0x0010, 0x0011, 0x0012, 0x0013, 0x0014, 0x0015, 0x0016, 0x0017,
    0x0018, 0x0019, 0x001a, 0x001b, 0x001c, 0x001d, 0x001e, 0x001f, 0x0020, 0x0021, 0x0022, 0x0023,
    0x0024, 0x0025, 0x0026, 0x0027, 0x0028, 0x0029, 0x002a, 0x002b, 0x002c, 0x002d, 0x002e, 0x002f,
    0x0030, 0x0031, 0x0032, 0x0033, 0x0034, 0x0035, 0x0036, 0x0037, 0x0038, 0x0039, 0x003a, 0x003b,
    0x003c, 0x003e, 0x004e, 0x0050, 0x0052, 0x0056, 0x005e, 0x0060, 0x0068, 0x0069, 0x006b, 0x007c,
    0x007e, 0x0080, 0x0082, 0x0086, 0x0088, 0x008a, 0x008c, 0x010c, 0x010e, 0x012e, 0x0146, 0x01e6,
];
const AGC_V11_BANK1_REGS: &[(u16, u32)] = &[
    (0x0212, 0x00000000), (0x0213, 0x00000000), (0x0228, 0x00000000), (0x0215, 0x00000000), (0x022a, 0x00ffffff),
    (0x0218, 0x00000000), (0x0080, 0x00ffffff), (0x0006, 0x00ffffff), (0x008a, 0x00000000), (0x010a, 0x00000000),
    (0x000a, 0x00000000), (0x008b, 0x00000000), (0x010b, 0x00000000), (0x000b, 0x00000000), (0x0224, 0x00000000),
    (0x0225, 0x00000000), (0x0226, 0x00000000), (0x0227, 0x00000000), (0x0107, 0xffff0000), (0x0087, 0x0000ffff),
    (0x0007, 0x0000ffff), (0x020c, 0x00000000), (0x020d, 0x00000000), (0x00c8, 0x00000000), (0x00c9, 0x00000000),
    (0x0088, 0x00000000), (0x0089, 0x00000000), (0x0108, 0x00000000), (0x0109, 0x00000000), (0x0148, 0x00000000),
    (0x0149, 0x00000000), (0x0008, 0x00000000), (0x0009, 0x00000000), (0x0280, 0x00000000), (0x00b2, 0x00000000),
    (0x00b3, 0x00000000), (0x00b4, 0x00000000), (0x00b5, 0x00000000), (0x0132, 0x00000000), (0x0133, 0x00000000),
    (0x0134, 0x00000000), (0x0135, 0x00000000), (0x0032, 0x00000000), (0x0033, 0x00000000), (0x0034, 0x00000000),
    (0x0035, 0x00000000), (0x0082, 0x00000000), (0x0083, 0x00000000), (0x0102, 0x00000000), (0x0103, 0x00000000),
    (0x0240, 0x00000000), (0x0241, 0x00000000), (0x0242, 0x00000000), (0x0243, 0x00000000), (0x0244, 0x00000000),
    (0x0245, 0x00000000), (0x0246, 0x00000000), (0x0247, 0x00000000), (0x0248, 0x00000000), (0x0249, 0x00000000),
    (0x024a, 0x00000000), (0x024b, 0x00000000), (0x024c, 0x00000000), (0x024d, 0x00000000), (0x024e, 0x00000000),
    (0x024f, 0x00000000), (0x008c, 0x00000000), (0x008d, 0x00000000), (0x008e, 0x00000000), (0x008f, 0x00000000),
    (0x0090, 0x00000000), (0x0091, 0x00000000), (0x0092, 0x00000000), (0x0093, 0x00000000), (0x0094, 0x00000000),
    (0x0095, 0x00000000), (0x0096, 0x00000000), (0x0097, 0x00000000), (0x0098, 0x00000000), (0x0099, 0x00000000),
    (0x009a, 0x00000000), (0x009b, 0x00000000), (0x009c, 0x00000000), (0x009d, 0x00000000), (0x009e, 0x00000000),
    (0x009f, 0x00000000), (0x00a0, 0x00000000), (0x00a1, 0x00000000), (0x00a2, 0x00000000), (0x00a3, 0x00000000),
    (0x00a4, 0x00000000), (0x00a5, 0x00000000), (0x00a6, 0x00000000), (0x00a7, 0x00000000), (0x00a8, 0x00000000),
    (0x00a9, 0x00000000), (0x00aa, 0x00000000), (0x00ab, 0x00000000), (0x010c, 0x00000000), (0x010d, 0x00000000),
    (0x010e, 0x00000000), (0x010f, 0x00000000), (0x0110, 0x00000000), (0x0111, 0x00000000), (0x0112, 0x00000000),
    (0x0113, 0x00000000), (0x0114, 0x00000000), (0x0115, 0x00000000), (0x0116, 0x00000000), (0x0117, 0x00000000),
    (0x0118, 0x00000000), (0x0119, 0x00000000), (0x011a, 0x00000000), (0x011b, 0x00000000), (0x011c, 0x00000000),
    (0x011d, 0x00000000), (0x011e, 0x00000000), (0x011f, 0x00000000), (0x0120, 0x00000000), (0x0121, 0x00000000),
    (0x0122, 0x00000000), (0x0123, 0x00000000), (0x0124, 0x00000000), (0x0125, 0x00000000), (0x0126, 0x00000000),
    (0x0127, 0x00000000), (0x0128, 0x00000000), (0x0129, 0x00000000), (0x012a, 0x00000000), (0x012b, 0x00000000),
    (0x000c, 0x00000000), (0x000d, 0x00000000), (0x000e, 0x00000000), (0x000f, 0x00000000), (0x0010, 0x00000000),
    (0x0011, 0x00000000), (0x0012, 0x00000000), (0x0013, 0x00000000), (0x0014, 0x00000000), (0x0015, 0x00000000),
    (0x0016, 0x00000000), (0x0017, 0x00000000), (0x0018, 0x00000000), (0x0019, 0x00000000), (0x001a, 0x00000000),
    (0x001b, 0x00000000), (0x001c, 0x00000000), (0x001d, 0x00000000), (0x001e, 0x00000000), (0x001f, 0x00000000),
    (0x0020, 0x00000000), (0x0021, 0x00000000), (0x0022, 0x00000000), (0x0023, 0x00000000), (0x0024, 0x00000000),
    (0x0025, 0x00000000), (0x0026, 0x00000000), (0x0027, 0x00000000), (0x0028, 0x00000000), (0x0029, 0x00000000),
    (0x002a, 0x00000000), (0x002b, 0x00000000),
];
const AGC_V11_BANK1_PTRS: &[u16] = &[
    0x0000, 0x0001, 0x0002, 0x0003, 0x0004, 0x0005, 0x0006, 0x0007, 0x0008, 0x0009, 0x000a, 0x000b,
    0x000c, 0x000d, 0x000e, 0x0012, 0x0015, 0x0017, 0x0019, 0x001b, 0x001d, 0x001f, 0x0021, 0x0022,
    0x0026, 0x002a, 0x002e, 0x0030, 0x0032, 0x0042, 0x0062, 0x0082,
];
const AGC_V11_BANK2_REGS: &[(u16, u32)] = &[
    (0x041f, 0x00000000), (0x041d, 0x00000000), (0x041e, 0x00000000), (0x025b, 0x00000000), (0x024a, 0x00000000),
    (0x024b, 0x00000000), (0x025f, 0x00000000), (0x0262, 0x00000000), (0x00a2, 0x00000000), (0x02bb, 0x00000000),
    (0x0384, 0x00000000), (0x0383, 0x40000040), (0x0248, 0x00000000), (0x0242, 0x00000000), (0x0380, 0x00000000),
    (0x0381, 0x00000000), (0x02e4, 0x00000000), (0x02e5, 0x00000000), (0x02e6, 0x00000000), (0x02e7, 0x00000000),
    (0x02e8, 0x00000000), (0x02e9, 0x00000000), (0x02ea, 0x00000000), (0x02eb, 0x00000000), (0x02c4, 0x00000000),
    (0x02c5, 0x00000000), (0x02c6, 0x00000000), (0x02c7, 0x00000000), (0x02c8, 0x00000000), (0x02c9, 0x00000000),
    (0x02ca, 0x00000000), (0x02cb, 0x00000000), (0x02cc, 0x00000000), (0x02cd, 0x00000000), (0x02ce, 0x00000000),
    (0x02cf, 0x00000000), (0x02d0, 0x00000000), (0x02d1, 0x00000000), (0x02d2, 0x00000000), (0x02d3, 0x00000000),
    (0x02bc, 0x00000000), (0x02bd, 0x00000000), (0x02be, 0x00000000), (0x02bf, 0x00000000), (0x0035, 0x00000000),
    (0x0036, 0x00000000), (0x0037, 0x00000000), (0x0038, 0x00000000), (0x0039, 0x00000000), (0x003a, 0x00000000),
    (0x003b, 0x00000000), (0x003c, 0x00000000), (0x00a2, 0x00000000), (0x025c, 0x00000000), (0x025d, 0x00000000),
    (0x025e, 0x00000000),
];
const AGC_V11_BANK2_PTRS: &[u16] = &[
    0x0000, 0x0001, 0x0002, 0x0003, 0x0004, 0x0005, 0x0006, 0x0007, 0x0008, 0x0009, 0x000a, 0x000b,
    0x000c, 0x000d, 0x000e, 0x0010, 0x0018, 0x0028, 0x002c, 0x0034, 0x0035,
];
const AGC_V11_TYPES: &[(u32, u32)] = &[
    (0xe24f806d, 0x00040400), (0xf6c28182, 0x00040404), (0xa6d12629, 0x00040408), (0x6f6e55a5, 0x0004040c),
    (0x0bc65da4, 0x00040410), (0x9e5ad592, 0x00040414), (0xbb513b98, 0x00040418), (0xab64b23b, 0x0004041c),
    (0x53c39964, 0x00040420), (0x01396b11, 0x00040424), (0xb994ad29, 0x00040428), (0x7d42019a, 0x0004042c),
    (0x3548f523, 0x00040430), (0xf43ad28a, 0x00040434), (0x6de4c312, 0x00040438), (0x26ae2080, 0x0004043c),
    (0x00a77ae0, 0x00040440), (0x00a779b7, 0x00040444), (0x5100100c, 0x00040448), (0x59958bba, 0x0004044c),
    (0x0c06f17c, 0x00040450), (0x9e0feb34, 0x00040454), (0x6f104b72, 0x00040458), (0x25c70d9c, 0x0004045c),
    (0x3881201e, 0x00040460), (0x381c673c, 0x00040464), (0x09afddaf, 0x00040468), (0x367d63cf, 0x0004046c),
    (0x43707db8, 0x00040470), (0xf6ae26ba, 0x00040474), (0x1b917652, 0x00040478), (0x94b1e4f7, 0x0004047c),
    (0xe3661b6c, 0x00040480), (0x1eb8d73a, 0x00040484), (0x15051fa3, 0x00040488), (0x9c51a7f1, 0x0004048c),
    (0xa20efc70, 0x00040490), (0x0ec09f6e, 0x00040494), (0x34a7d6d3, 0x00040498), (0xce831b94, 0x0004049c),
    (0x5cc72a74, 0x000404a0), (0x3b77713c, 0x000404a4), (0x40f64410, 0x000404a8), (0x69441268, 0x000404ac),
    (0x2e418b83, 0x000404b0), (0xa00d0c8d, 0x000404b4), (0xb1289fb3, 0x000404b8), (0x144832fb, 0x000404bc),
    (0xa14657c5, 0x000404c0), (0x9890d9fa, 0x000404c4), (0x9016faf1, 0x000404c8), (0x4b73ce27, 0x000404cc),
    (0x5f5a3e7b, 0x000404d0), (0xd4af3a51, 0x000404d4), (0x6cf4f543, 0x000404d8), (0x5fb86ccb, 0x000404dc),
    (0xedefa188, 0x000404e0), (0xd0de9ee6, 0x000404e4), (0xc5831803, 0x000404e8), (0x8e6de84b, 0x000404ec),
    (0xd0771662, 0x000408f0), (0x569f7444, 0x004004f4), (0x5c6637cd, 0x000408f8), (0xcae3e690, 0x000408fc),
    (0x43fbd769, 0x00041100), (0xef550356, 0x00200504), (0x8f52e279, 0x00040908), (0x1f2d8149, 0x0010090c),
    (0x853d0614, 0x00040510), (0x4413c6f9, 0x00040914), (0x67096014, 0x00044518), (0x88f5e915, 0x0004091c),
    (0x033f1eff, 0x00040920), (0x918106bb, 0x00040924), (0x95f0e7ac, 0x00041128), (0xb48cbab2, 0x0004092c),
    (0x05bb3bc6, 0x00040930), (0x94faba07, 0x00040934), (0x38e92c91, 0x00204138), (0x0b177b43, 0x0004093c),
    (0x48531062, 0x00800540), (0xaaa964b9, 0x00181144), (0x7690af6f, 0x00402948), (0x078d7060, 0x0004094c),
    (0x5d6e3ec7, 0x00040401), (0x57e7079a, 0x00040405), (0x7467fafd, 0x00040409), (0x9e826b50, 0x0004040d),
    (0xf899653a, 0x00040411), (0xdc484f18, 0x00040415), (0xf9754e16, 0x00040419), (0xf8e274f5, 0x0004041d),
    (0x5da8bca3, 0x00040421), (0x5ca726d8, 0x00040425), (0x5dd28360, 0x00040429), (0x57efa0be, 0x0004042d),
    (0x502363d5, 0x00040431), (0x506d14bd, 0x00040435), (0xb2609506, 0x00100439), (0x9e5cfb8a, 0x00040c3d),
    (0xc918df3e, 0x00040841), (0xc9751c9c, 0x00040845), (0xc97ef77a, 0x00040849), (0xc927c6b9, 0x0004084d),
    (0xc92a1ec5, 0x00040851), (0xc9e01b31, 0x00040855), (0x50685f29, 0x00040459), (0xb26219ca, 0x0010045d),
    (0xb25b6cf9, 0x00100461), (0xb2f86101, 0x00100465), (0x07e3b155, 0x00040869), (0x07e383c6, 0x0004086d),
    (0xbda98653, 0x00400471), (0xbdbd1d0f, 0x00800475), (0xbd946fd4, 0x00800479), (0xbdf02a4c, 0x0080047d),
    (0x19e93e85, 0x00040402), (0x3b5c2af3, 0x00040406), (0x47974a35, 0x0004040a), (0x105971c2, 0x0004040e),
    (0x7d137765, 0x00040412), (0xd187febc, 0x00040416), (0x12f854ac, 0x0004041a), (0x40d49ad1, 0x0004041e),
    (0xe3a37123, 0x00040422), (0x8c0923da, 0x00040426), (0xbb8df494, 0x0004042a), (0xf6d8a76e, 0x0004042e),
    (0x7620f1e9, 0x00040432), (0x9ebfab10, 0x00040436), (0x98a09d0e, 0x0004083a), (0x195d37d2, 0x0010083e),
    (0xf9ec4f85, 0x00101042), (0x4626b750, 0x00080846), (0x4cc673a0, 0x0020044a), (0xde5b3431, 0x0004044e),
    (0x036ac8a6, 0x000c0452),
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

    let count = AGC_V11_TYPES.len();
    let table_ptr = state.guest_heap.alloc(128, 64);
    let entries_ptr = state.guest_heap.alloc(count * 12 + 64, 16);
    if table_ptr == 0 || entries_ptr == 0 {
        return 0;
    }

    let banks: [(&[(u16, u32)], &[u16]); 3] = [
        (AGC_V11_BANK0_REGS, AGC_V11_BANK0_PTRS),
        (AGC_V11_BANK1_REGS, AGC_V11_BANK1_PTRS),
        (AGC_V11_BANK2_REGS, AGC_V11_BANK2_PTRS),
    ];

    let mut subtables = [0u64; 4];
    let mut reg_counts = [0u32; 4];
    for (bank_idx, &(regs, ptrs)) in banks.iter().enumerate() {
        // Padding de +160 B al final para lecturas AVX / bloques de hasta 136 B cerca del limite.
        let regs_bytes = regs.len() * 8 + 160;
        let regs_ptr = state.guest_heap.alloc(regs_bytes, 64);
        let sub_ptr = state.guest_heap.alloc(ptrs.len().max(1) * 8 + 64, 64);
        if regs_ptr == 0 || sub_ptr == 0 {
            return 0;
        }
        unsafe {
            let dst_regs = regs_ptr as usize as *mut u32;
            for (i, &(off, val)) in regs.iter().enumerate() {
                std::ptr::write_unaligned(dst_regs.add(i * 2), u32::from(off));
                std::ptr::write_unaligned(dst_regs.add(i * 2 + 1), val);
            }
            let dst_ptrs = sub_ptr as usize as *mut u64;
            for (i, &start_idx) in ptrs.iter().enumerate() {
                let elem_ptr = regs_ptr + (start_idx as u64) * 8;
                std::ptr::write_unaligned(dst_ptrs.add(i), elem_ptr);
            }
        }
        subtables[bank_idx] = sub_ptr;
        reg_counts[bank_idx] = regs.len() as u32;
    }

    unsafe {
        let ptrs = table_ptr as usize as *mut u64;
        for (i, &sub) in subtables.iter().enumerate() {
            std::ptr::write_unaligned(ptrs.add(i), sub);
        }
        // +0x20..+0x2F: `u32 registerCounts[4]`.
        let counts_ptr = (table_ptr as usize + 0x20) as *mut u32;
        for (i, &rc) in reg_counts.iter().enumerate() {
            std::ptr::write_unaligned(counts_ptr.add(i), rc);
        }
        // +0x30 (indice 6 de u64): puntero al array de entradas de 12 bytes.
        std::ptr::write_unaligned(ptrs.add(6), entries_ptr);
        // +0x38 (indice 7 de u64): `u32 count = 137`.
        std::ptr::write_unaligned(ptrs.add(7), count as u64);

        let entries_base = entries_ptr as usize as *mut u8;
        for (idx, &(hash, slot_ref)) in AGC_V11_TYPES.iter().enumerate() {
            let entry_off = idx * 12;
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
            state.agc.shader_code_sizes.insert(code_ptr, code_size);
            state.agc.shader_code_sizes.entry(code_ptr & !0xFFu64).or_insert(code_size);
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
        state.agc.shader_code_sizes.insert(code_ptr, code_size);
        state.agc.shader_code_sizes.entry(code_ptr & !0xFFu64).or_insert(code_size);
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
/// Emite `SET_UCONFIG_REG_INDEX` (`0x7A`, 3 dwords, base `0xC000`) verificado en `libSceAgc.sprx`
/// (`0x06b50`) y `AnyPS5` (`Pm4.cpp`: `0x2000_0243` indexa `0xC243` `VGT_INDEX_TYPE`, `0x1000_0242`
/// indexa `0xC242` `VGT_PRIMITIVE_TYPE`).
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
    let flip_addr = state.video_out.last_flip_snapshot.buffer_addr;
    if flip_addr >= 0x10000 {
        // Fase 27: incluir `flip_fb_va` (lo, hi) dentro del `IT_NOP "FLIP"` (3 dwords de payload).
        // Si el chunk actual solo tiene 2-3 dwords libres, caer al marcador compacto de 2 dwords
        // antes de disparar `AgcExpandAndEmit`, preservando `maybe_schedule_vsync_pacing`.
        let pkt4: [u32; 4] = [
            0xC002_1000,
            0x464C_4950,
            flip_addr as u32,
            (flip_addr >> 32) as u32,
        ];
        if try_emit_pm4_dwords_direct(cmdbuf_ptr, &pkt4, true) == 0 {
            let pkt2: [u32; 2] = [0xC000_1000, 0x464C_4950];
            if try_emit_pm4_dwords_direct(cmdbuf_ptr, &pkt2, true) == 0 {
                let _ = emit_pm4_or_expand(state, cmdbuf_ptr, &pkt4, AgcEmitFallback::None, true);
            }
        }
    } else {
        let pkt: [u32; 2] = [0xC000_1000, 0x464C_4950]; // "FLIP" marker dentro de NOP PM4
        let _ = emit_pm4_or_expand(state, cmdbuf_ptr, &pkt, AgcEmitFallback::None, true);
    }
    if state.pending_blocking_op.is_none() {
        crate::video_out::maybe_schedule_vsync_pacing(state, elapsed_us);
    }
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

/// `libSceAgc::dbOlWdppb4o(out_regs_32, ...)`: inicializa los 32 `sce::Agc::Register`
/// de `SPI_PS_INPUT_CNTL_0..31` (`0x0191..=0x01B0`, `m_data = 0`, 256 B) en la pila antes
/// de `StateBuffer::setState(ctx, out_regs, 0x20)` (`eboot+0x16c9e45`). Antes escribia
/// `0x0001..=0x0020`, pisando `0xA001..=0xA020` (`DB_Z_INFO`, `DB_Z_READ/WRITE_BASE`,
/// `DB_DEPTH_SIZE*` y `0xA00D`).
fn hle_agc_build_cx_registers_32(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    const SPI_PS_INPUT_CNTL_0_OFF: u32 = 0x0191;
    const REG_COUNT: usize = 32;
    let out_regs = args.first().copied().unwrap_or(0);
    let bytes = REG_COUNT * 8;
    if out_regs != 0 && ensure_guest_range_writable(out_regs, bytes) {
        unsafe {
            let dst = out_regs as usize as *mut u32;
            for i in 0..REG_COUNT {
                std::ptr::write_unaligned(dst.add(i * 2), SPI_PS_INPUT_CNTL_0_OFF + i as u32);
                std::ptr::write_unaligned(dst.add(i * 2 + 1), 0u32);
            }
        }
    }
    0
}

/// Mapea `ShaderRegs::PrimitiveType` a `GsOutputPrimitiveType` segun `anyps5_ShaderUtils.cpp`.
fn graphics_prim_type_to_gs_out(prim_type: u32) -> u32 {
    match prim_type {
        1 => 0,                               // PointList -> Points
        2 | 3 | 10 | 11 | 18 => 1,            // Line* -> Lines
        7 => 3,                               // RectList -> Rectangle2D
        17 => 4,                              // RectListLegacy -> RectList
        _ => 2,                               // Tri*, Patch, None -> Triangles
    }
}

/// Lee un par `{ offset, value }` de `ShaderRegister` en `addr + byte_off`.
unsafe fn read_shader_reg(addr: u64, byte_off: usize) -> (u32, u32) {
    let p = (addr as usize + byte_off) as *const u32;
    (
        std::ptr::read_unaligned(p),
        std::ptr::read_unaligned(p.add(1)),
    )
}

/// Escribe un par `{ offset, value }` de `ShaderRegister` en `dst + idx * 8`.
unsafe fn write_shader_reg(dst: u64, idx: usize, off: u32, val: u32) {
    let p = (dst as usize as *mut u32).add(idx * 2);
    std::ptr::write_unaligned(p, off);
    std::ptr::write_unaligned(p.add(1), val);
}

/// `libSceAgc::D9sr1xGUriE(cx_regs, uc_regs, hs, gs, prim_type)` = `sceAgcCreatePrimState`.
/// Lee `ShaderSpecialRegs` del `gs` (y `hs` opcional) segun `SceShaders.hpp` y escribe:
/// - `cx_regs[0..2]`: `VGT_SHADER_STAGES_EN` (`0x2D5`), `VGT_GS_OUT_PRIM_TYPE` (`0x29B`)
/// - `uc_regs[0..3]`: `GE_CNTL` (`0x25B`), `GE_USER_VGPR_EN` (`0x262`), `VGT_PRIMITIVE_TYPE` (`0x242`)
fn hle_agc_build_linkage_registers(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    use crate::guest_heap::{ensure_guest_range_readable, ensure_guest_range_writable};

    const VGT_GS_OUT_PRIM_TYPE: u32 = 0x29B;
    const VGT_SHADER_STAGES_EN: u32 = 0x2D5;
    const VGT_PRIMITIVE_TYPE: u32 = 0x242;
    const GE_CNTL: u32 = 0x25B;
    const GE_USER_VGPR_EN: u32 = 0x262;
    const VGT_SHADER_STAGES_GS_BIT: u32 = 0x20;
    const SHADER_MAGIC: u32 = 0x3433_3231;

    let out_cx = args.first().copied().unwrap_or(0);
    let out_uc = args.get(1).copied().unwrap_or(0);
    let hs_ptr = args.get(2).copied().unwrap_or(0);
    let gs_ptr = args.get(3).copied().unwrap_or(0);
    let prim_type = args.get(4).copied().unwrap_or(0) as u32;

    let mut cx0 = (VGT_SHADER_STAGES_EN, 0u32);
    let mut cx1 = (VGT_GS_OUT_PRIM_TYPE, graphics_prim_type_to_gs_out(prim_type));
    let mut uc0 = (GE_CNTL, 0u32);
    let mut uc1 = (GE_USER_VGPR_EN, 0u32);
    let uc2 = (VGT_PRIMITIVE_TYPE, prim_type);

    if gs_ptr != 0 && ensure_guest_range_readable(gs_ptr, 0x60) {
        unsafe {
            let gs_hdr = std::ptr::read_unaligned(gs_ptr as usize as *const u32);
            let gs_specials = std::ptr::read_unaligned((gs_ptr as usize + 0x28) as *const u64);
            if gs_hdr == SHADER_MAGIC
                && gs_specials != 0
                && ensure_guest_range_readable(gs_specials, 0x30)
            {
                let ge_cntl = read_shader_reg(gs_specials, 0x00);
                let stages = read_shader_reg(gs_specials, 0x08);
                let gs_out = read_shader_reg(gs_specials, 0x20);
                let uvgpr = read_shader_reg(gs_specials, 0x28);
                if stages.0 == VGT_SHADER_STAGES_EN && ge_cntl.0 == GE_CNTL {
                    cx0 = stages;
                    uc0 = ge_cntl;
                    uc1 = uvgpr;
                    let mut hs_loaded = false;
                    let mut hs_gs_out = cx1;
                    let mut hs_uvgpr = uvgpr;
                    if hs_ptr != 0 && ensure_guest_range_readable(hs_ptr, 0x60) {
                        let hs_hdr = std::ptr::read_unaligned(hs_ptr as usize as *const u32);
                        let hs_specials =
                            std::ptr::read_unaligned((hs_ptr as usize + 0x28) as *const u64);
                        if hs_hdr == SHADER_MAGIC
                            && hs_specials != 0
                            && ensure_guest_range_readable(hs_specials, 0x30)
                        {
                            let h_stages = read_shader_reg(hs_specials, 0x08);
                            if h_stages.0 == VGT_SHADER_STAGES_EN {
                                cx0.1 |= h_stages.1;
                                hs_gs_out = read_shader_reg(hs_specials, 0x20);
                                hs_uvgpr = read_shader_reg(hs_specials, 0x28);
                                hs_loaded = true;
                            }
                        }
                    }
                    if (cx0.1 & VGT_SHADER_STAGES_GS_BIT) != 0 && gs_out.0 == VGT_GS_OUT_PRIM_TYPE {
                        cx1 = gs_out;
                    } else if hs_loaded && hs_gs_out.0 == VGT_GS_OUT_PRIM_TYPE {
                        cx1 = hs_gs_out;
                    }
                    if hs_loaded {
                        uc1 = hs_uvgpr;
                    }
                }
            }
        }
    }

    if out_cx != 0 && ensure_guest_range_writable(out_cx, 16) {
        unsafe {
            write_shader_reg(out_cx, 0, cx0.0, cx0.1);
            write_shader_reg(out_cx, 1, cx1.0, cx1.1);
        }
    }
    if out_uc != 0 && ensure_guest_range_writable(out_uc, 24) {
        unsafe {
            write_shader_reg(out_uc, 0, uc0.0, uc0.1);
            write_shader_reg(out_uc, 1, uc1.0, uc1.1);
            write_shader_reg(out_uc, 2, uc2.0, uc2.1);
        }
    }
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

/// Fase 25: camino rapido lock-free (sin `Mutex<HleDispatcher>`) para los parcheadores y emisores
/// PM4 directos mas calientes de `libSceAgc` cuando `fast_path_allowed()` esta activo.
/// Si un emisor no cabe en el chunk actual del `CommandBuffer` (`try_emit_pm4_dwords_direct == 0`),
/// devuelve `None` para que el despachador normal ejecute `emit_pm4_or_expand` con el expansor.
pub fn try_fast_path_agc(nid: &str, args: &[u64]) -> Option<u64> {
    let try_emit = |cmdbuf_ptr: u64, dwords: &[u32]| -> Option<u64> {
        let emitted = try_emit_pm4_dwords_direct(cmdbuf_ptr, dwords, true);
        if emitted != 0 {
            Some(emitted)
        } else {
            None
        }
    };
    match nid {
        // Parcheadores puros y getters constantes (nunca expanden ni tocan `HleRuntimeState`).
        "d-6uF9sZDIU" => Some(patch_load_reg_index_count(
            args.first().copied().unwrap_or(0),
            args.get(1).copied().unwrap_or(0) as u32,
            crate::pm4::IT_LOAD_CONTEXT_REG_INDEX,
        )),
        "z2duB-hHQSM" => Some(patch_load_reg_index_count(
            args.first().copied().unwrap_or(0),
            args.get(1).copied().unwrap_or(0) as u32,
            crate::pm4::IT_LOAD_SH_REG_INDEX,
        )),
        "vRoArM9zaIk" => Some(patch_load_reg_index_count(
            args.first().copied().unwrap_or(0),
            args.get(1).copied().unwrap_or(0) as u32,
            crate::pm4::IT_LOAD_UCONFIG_REG_INDEX,
        )),
        "vcmNN+AAXnY" => Some(patch_load_reg_index_addr(
            args.first().copied().unwrap_or(0),
            args.get(1).copied().unwrap_or(0),
            crate::pm4::IT_LOAD_CONTEXT_REG_INDEX,
        )),
        "Qrj4c+61z4A" => Some(patch_load_reg_index_addr(
            args.first().copied().unwrap_or(0),
            args.get(1).copied().unwrap_or(0),
            crate::pm4::IT_LOAD_SH_REG_INDEX,
        )),
        "6lNcCp+fxi4" => Some(patch_load_reg_index_addr(
            args.first().copied().unwrap_or(0),
            args.get(1).copied().unwrap_or(0),
            crate::pm4::IT_LOAD_UCONFIG_REG_INDEX,
        )),
        "VEGu4dixjUg" => Some(16),
        "V++UgBtQhn0" => {
            let out_ptr = args.first().copied().unwrap_or(0);
            let nop_ptr = args.get(1).copied().unwrap_or(0);
            let align_flag = args.get(2).copied().unwrap_or(0) as u32;
            if !ensure_guest_range_writable(out_ptr, 8) {
                return Some(SCE_AGC_ERROR_INVALID_PACKET);
            }
            let resolved = if align_flag != 0 {
                nop_ptr.wrapping_add(8)
            } else if nop_ptr >= 0x10000 && ensure_guest_range_readable(nop_ptr, 4) {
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
            Some(0)
        }
        // Emisores PM4 directos (si el chunk esta lleno, cae a la ruta con expansor).
        "aJf+j5yntiU" => {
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
                try_emit(cmdbuf_ptr, &pkt)
            } else {
                let pkt: [u32; 2] = [0xC000_4600, event_index];
                try_emit(cmdbuf_ptr, &pkt)
            }
        }
        "cFazmnXpJOE" => {
            let cmdbuf_ptr = args.first().copied().unwrap_or(0);
            let event_type = args.get(1).copied().unwrap_or(0) as u32;
            let event_index = if event_type == 7 { 1u32 << 10 } else { 0 };
            let pkt: [u32; 2] = [0xC000_4600, event_index | (event_type & 0x3F)];
            try_emit(cmdbuf_ptr, &pkt)
        }
        "57labkp+rSQ" => {
            let cmdbuf_ptr = args.first().copied().unwrap_or(0);
            let gcr_flag = args.get(1).copied().unwrap_or(0) as u32;
            let cohe_cntl = args.get(2).copied().unwrap_or(0) as u32;
            let base_addr = args.get(4).copied().unwrap_or(0);
            let byte_size = args.get(5).copied().unwrap_or(0);
            let poll_interval = args.get(6).copied().unwrap_or(0) as u32;
            let pkt = build_acquire_mem_pkt(gcr_flag, cohe_cntl, base_addr, byte_size, poll_interval);
            try_emit(cmdbuf_ptr, &pkt)
        }
        "KT-hTp-Ch14" => {
            let cmdbuf_ptr = args.first().copied().unwrap_or(0);
            let base_addr = args.get(2).copied().unwrap_or(0);
            let byte_size = args.get(3).copied().unwrap_or(0);
            let poll_interval = args.get(4).copied().unwrap_or(0) as u32;
            let pkt = build_acquire_mem_pkt(0, 0, base_addr, byte_size, poll_interval);
            try_emit(cmdbuf_ptr, &pkt)
        }
        "k3GhuSNmBLU" => {
            let cmdbuf_ptr = args.first().copied().unwrap_or(0);
            let dim_x = args.get(1).copied().unwrap_or(0) as u32;
            let dim_y = args.get(2).copied().unwrap_or(0) as u32;
            let dim_z = args.get(3).copied().unwrap_or(0) as u32;
            let initiator = ((args.get(4).copied().unwrap_or(0) as u32) & 0x0000_A038) | 0x41;
            let pkt: [u32; 5] = [0xC003_1500, dim_x, dim_y, dim_z, initiator];
            try_emit(cmdbuf_ptr, &pkt)
        }
        "Yw0jKSqop+E" => {
            let cmdbuf_ptr = args.first().copied().unwrap_or(0);
            let index_count = args.get(1).copied().unwrap_or(0) as u32;
            let mode = args.get(2).copied().unwrap_or(0) as u32;
            let initiator = 0x2 | ((mode >> 3) & 0x20);
            let pkt: [u32; 3] = [0xC001_2D00, index_count, initiator];
            try_emit(cmdbuf_ptr, &pkt)
        }
        "q88lQ+GP5Yk" => {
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
            try_emit(cmdbuf_ptr, &pkt)
        }
        "n2fD4A+pb+g" => {
            let cmdbuf_ptr = args.first().copied().unwrap_or(0);
            let reg_off = (args.get(1).copied().unwrap_or(0) as u32) & 0xFFFF;
            let values_ptr = args.get(2).copied().unwrap_or(0);
            let count = (args.get(3).copied().unwrap_or(0) as usize).min(256);
            if count == 0 {
                return Some(0);
            }
            let mut pkt = [0u32; 258];
            pkt[0] = 0xC000_7600 | (((count as u32) & 0x3FFF) << 16);
            pkt[1] = reg_off;
            if values_ptr >= 0x10000 && ensure_guest_range_readable(values_ptr, count * 4) {
                unsafe {
                    let src = values_ptr as usize as *const u32;
                    for i in 0..count {
                        pkt[2 + i] = std::ptr::read_unaligned(src.add(i));
                    }
                }
            }
            try_emit(cmdbuf_ptr, &pkt[..2 + count])
        }
        "UZbQjYAwwXM" => {
            let cmdbuf_ptr = args.first().copied().unwrap_or(0);
            let regs_ptr = args.get(1).copied().unwrap_or(0);
            let num_regs = (args.get(2).copied().unwrap_or(0) as usize).min(256);
            if num_regs == 0 || regs_ptr < 0x10000 {
                return Some(0);
            }
            let bytes = num_regs.saturating_mul(8);
            if !ensure_guest_range_readable(regs_ptr, bytes) {
                return Some(0);
            }
            let mut pairs = [(0u32, 0u32); 256];
            unsafe {
                let src = regs_ptr as usize as *const u32;
                for (i, slot) in pairs[..num_regs].iter_mut().enumerate() {
                    let off = std::ptr::read_unaligned(src.add(i * 2));
                    let val = std::ptr::read_unaligned(src.add(i * 2 + 1));
                    *slot = (off, val);
                }
            }
            let mut combined = [0u32; 768];
            let mut out_len = 0usize;
            let mut idx = 0usize;
            while idx < num_regs {
                let base_off = pairs[idx].0;
                let mut run_end = idx + 1;
                while run_end < num_regs
                    && pairs[run_end].0 == base_off.wrapping_add((run_end - idx) as u32)
                {
                    run_end += 1;
                }
                let run_len = run_end - idx;
                combined[out_len] = 0xC000_7600 | (((run_len as u32) & 0x3FFF) << 16);
                combined[out_len + 1] = base_off & 0xFFFF;
                out_len += 2;
                for &(_, v) in &pairs[idx..run_end] {
                    combined[out_len] = v;
                    out_len += 1;
                }
                idx = run_end;
            }
            try_emit(cmdbuf_ptr, &combined[..out_len])
        }
        "H7uZqCoNuWk" | "6mFxkVqdmbQ" | "MWiElSNE8j8" => {
            let cmdbuf_ptr = args.first().copied().unwrap_or(0);
            let pkt: [u32; 3] = [0xC001_1000, 0x0000_0342, 0];
            try_emit(cmdbuf_ptr, &pkt)
        }
        "BIPexNBSGog" => {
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
            try_emit(cmdbuf_ptr, &pkt)
        }
        "e1DFTg+Sd8U" => {
            let cmdbuf_ptr = args.first().copied().unwrap_or(0);
            let target_addr = args.get(2).copied().unwrap_or(0);
            let target_dwords = args.get(3).copied().unwrap_or(0) as u32;
            let pkt: [u32; 4] = [
                0xC002_3F00,
                (target_addr & 0xFFFF_FFFC) as u32,
                (target_addr >> 32) as u32,
                target_dwords & 0x000F_FFFF,
            ];
            try_emit(cmdbuf_ptr, &pkt)
        }
        // Fase 29: emisores y parcheadores puros adicionales de alto volumen para liberar
        // `Mutex<HleDispatcher>` en escena 3D sostenida.
        "-HOOCn0JY48" => {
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
            try_emit(cmdbuf_ptr, &pkt)
        }
        "ZvwO9euwYzc" => {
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
            try_emit(cmdbuf_ptr, &pkt)
        }
        "hvUfkUIQcOE" => {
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
            try_emit(cmdbuf_ptr, &pkt)
        }
        "dbOlWdppb4o" => {
            const SPI_PS_INPUT_CNTL_0_OFF: u32 = 0x0191;
            const REG_COUNT: usize = 32;
            let out_regs = args.first().copied().unwrap_or(0);
            if out_regs != 0 && ensure_guest_range_writable(out_regs, REG_COUNT * 8) {
                unsafe {
                    let dst = out_regs as usize as *mut u32;
                    for i in 0..REG_COUNT {
                        std::ptr::write_unaligned(dst.add(i * 2), SPI_PS_INPUT_CNTL_0_OFF + i as u32);
                        std::ptr::write_unaligned(dst.add(i * 2 + 1), 0u32);
                    }
                }
            }
            Some(0)
        }
        "D9sr1xGUriE" => {
            const VGT_GS_OUT_PRIM_TYPE: u32 = 0x29B;
            const VGT_SHADER_STAGES_EN: u32 = 0x2D5;
            const VGT_PRIMITIVE_TYPE: u32 = 0x242;
            const GE_CNTL: u32 = 0x25B;
            const GE_USER_VGPR_EN: u32 = 0x262;
            const VGT_SHADER_STAGES_GS_BIT: u32 = 0x20;
            const SHADER_MAGIC: u32 = 0x3433_3231;

            let out_cx = args.first().copied().unwrap_or(0);
            let out_uc = args.get(1).copied().unwrap_or(0);
            let hs_ptr = args.get(2).copied().unwrap_or(0);
            let gs_ptr = args.get(3).copied().unwrap_or(0);
            let prim_type = args.get(4).copied().unwrap_or(0) as u32;

            let mut cx0 = (VGT_SHADER_STAGES_EN, 0u32);
            let mut cx1 = (VGT_GS_OUT_PRIM_TYPE, graphics_prim_type_to_gs_out(prim_type));
            let mut uc0 = (GE_CNTL, 0u32);
            let mut uc1 = (GE_USER_VGPR_EN, 0u32);
            let uc2 = (VGT_PRIMITIVE_TYPE, prim_type);

            if gs_ptr != 0 && ensure_guest_range_readable(gs_ptr, 0x60) {
                unsafe {
                    let gs_hdr = std::ptr::read_unaligned(gs_ptr as usize as *const u32);
                    let gs_specials = std::ptr::read_unaligned((gs_ptr as usize + 0x28) as *const u64);
                    if gs_hdr == SHADER_MAGIC
                        && gs_specials != 0
                        && ensure_guest_range_readable(gs_specials, 0x30)
                    {
                        let ge_cntl = read_shader_reg(gs_specials, 0x00);
                        let stages = read_shader_reg(gs_specials, 0x08);
                        let gs_out = read_shader_reg(gs_specials, 0x20);
                        let uvgpr = read_shader_reg(gs_specials, 0x28);
                        if stages.0 == VGT_SHADER_STAGES_EN && ge_cntl.0 == GE_CNTL {
                            cx0 = stages;
                            uc0 = ge_cntl;
                            uc1 = uvgpr;
                            let mut hs_loaded = false;
                            let mut hs_gs_out = cx1;
                            let mut hs_uvgpr = uvgpr;
                            if hs_ptr != 0 && ensure_guest_range_readable(hs_ptr, 0x60) {
                                let hs_hdr = std::ptr::read_unaligned(hs_ptr as usize as *const u32);
                                let hs_specials =
                                    std::ptr::read_unaligned((hs_ptr as usize + 0x28) as *const u64);
                                if hs_hdr == SHADER_MAGIC
                                    && hs_specials != 0
                                    && ensure_guest_range_readable(hs_specials, 0x30)
                                {
                                    let h_stages = read_shader_reg(hs_specials, 0x08);
                                    if h_stages.0 == VGT_SHADER_STAGES_EN {
                                        cx0.1 |= h_stages.1;
                                        hs_gs_out = read_shader_reg(hs_specials, 0x20);
                                        hs_uvgpr = read_shader_reg(hs_specials, 0x28);
                                        hs_loaded = true;
                                    }
                                }
                            }
                            if (cx0.1 & VGT_SHADER_STAGES_GS_BIT) != 0 && gs_out.0 == VGT_GS_OUT_PRIM_TYPE {
                                cx1 = gs_out;
                            } else if hs_loaded && hs_gs_out.0 == VGT_GS_OUT_PRIM_TYPE {
                                cx1 = hs_gs_out;
                            }
                            if hs_loaded {
                                uc1 = hs_uvgpr;
                            }
                        }
                    }
                }
            }
            if out_cx != 0 && ensure_guest_range_writable(out_cx, 16) {
                unsafe {
                    write_shader_reg(out_cx, 0, cx0.0, cx0.1);
                    write_shader_reg(out_cx, 1, cx1.0, cx1.1);
                }
            }
            if out_uc != 0 && ensure_guest_range_writable(out_uc, 24) {
                unsafe {
                    write_shader_reg(out_uc, 0, uc0.0, uc0.1);
                    write_shader_reg(out_uc, 1, uc1.0, uc1.1);
                    write_shader_reg(out_uc, 2, uc2.0, uc2.1);
                }
            }
            Some(0)
        }
        "+kSrjIVxKFE" | "cpCILPya5Zk" => Some(0),
        "VmW0Tdpy420" | "htn36gPnBk4" => {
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
            try_emit(cmdbuf_ptr, &pkt)
        }
        "tSBxhAPyytQ" => {
            let cmdbuf_ptr = args.first().copied().unwrap_or(0);
            let num_instances = args.get(1).copied().unwrap_or(1) as u32;
            let pkt: [u32; 2] = [0xC000_2F00, num_instances];
            try_emit(cmdbuf_ptr, &pkt)
        }
        "i1jyy49AjXU" | "eZ4+17OQz4Q" => {
            let cmdbuf_ptr = args.first().copied().unwrap_or(0);
            let dst_addr = args.get(3).copied().unwrap_or(0);
            let src_ptr = args.get(4).copied().unwrap_or(0);
            let raw_count = args.get(5).copied().unwrap_or(2) as usize;
            let num_dwords = if raw_count == 0 { 2 } else { raw_count.min(256) };
            let mut payload_words = vec![0u32; num_dwords];
            let src_bytes = num_dwords.saturating_mul(4);
            if src_ptr >= 0x10000 && ensure_guest_range_readable(src_ptr, src_bytes) {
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
            let count_field = ((num_dwords as u32).saturating_add(2) & 0x3FFF) << 16;
            let mut pkt = Vec::with_capacity(4 + num_dwords);
            pkt.push(0xC000_3700 | count_field);
            pkt.push(0x0010_0500);
            pkt.push((dst_addr & 0xFFFF_FFFC) as u32);
            pkt.push((dst_addr >> 32) as u32);
            pkt.extend_from_slice(&payload_words);
            try_emit(cmdbuf_ptr, &pkt)
        }
        "fPSCdQxgpSw" => {
            let pkt_ptr = args.first().copied().unwrap_or(0);
            let new_addr = args.get(1).copied().unwrap_or(0);
            if !ensure_guest_range_writable(pkt_ptr, 16) {
                return Some(SCE_AGC_ERROR_INVALID_PACKET);
            }
            unsafe {
                let p = pkt_ptr as usize as *mut u32;
                let hdr = std::ptr::read_unaligned(p);
                if ((hdr >> 8) & 0xFF) as u8 != crate::pm4::IT_WRITE_DATA {
                    return Some(SCE_AGC_ERROR_INVALID_PACKET);
                }
                std::ptr::write_unaligned(p.add(2), (new_addr & 0xFFFF_FFFC) as u32);
                std::ptr::write_unaligned(p.add(3), (new_addr >> 32) as u32);
            }
            Some(0)
        }
        "0fWWK5uG9rQ" => {
            let pkt_ptr = args.first().copied().unwrap_or(0);
            let new_addr = args.get(1).copied().unwrap_or(0);
            if !ensure_guest_range_writable(pkt_ptr, 20) {
                return Some(SCE_AGC_ERROR_INVALID_PACKET);
            }
            unsafe {
                let p = pkt_ptr as usize as *mut u32;
                let hdr = std::ptr::read_unaligned(p);
                if ((hdr >> 8) & 0xFF) as u8 != crate::pm4::IT_RELEASE_MEM {
                    return Some(SCE_AGC_ERROR_INVALID_PACKET);
                }
                let old_lo = std::ptr::read_unaligned(p.add(3));
                let patched_lo = (old_lo & 0x3) | ((new_addr as u32) & !0x3u32);
                std::ptr::write_unaligned(p.add(3), patched_lo);
                std::ptr::write_unaligned(p.add(4), (new_addr >> 32) as u32);
            }
            Some(0)
        }
        "3KDcnM3lrcU" => {
            let mut pkt_ptr = args.first().copied().unwrap_or(0);
            let new_addr = args.get(1).copied().unwrap_or(0);
            if !ensure_guest_range_writable(pkt_ptr, 16) {
                return Some(SCE_AGC_ERROR_INVALID_PACKET);
            }
            unsafe {
                let p0 = pkt_ptr as usize as *mut u32;
                let hdr0 = std::ptr::read_unaligned(p0);
                let op0 = ((hdr0 >> 8) & 0xFF) as u8;
                if op0 == crate::pm4::IT_SET_UCONFIG_REG {
                    let cnt = ((hdr0 >> 16) & 0x3FFF) as u64;
                    pkt_ptr = pkt_ptr.wrapping_add((cnt + 2) * 4);
                    if !ensure_guest_range_writable(pkt_ptr, 16) {
                        return Some(SCE_AGC_ERROR_INVALID_PACKET);
                    }
                }
                let p = pkt_ptr as usize as *mut u32;
                let hdr = std::ptr::read_unaligned(p);
                let op = ((hdr >> 8) & 0xFF) as u8;
                if op != crate::pm4::IT_WAIT_REG_MEM && op != crate::pm4::IT_WAIT_REG_MEM64 {
                    return Some(SCE_AGC_ERROR_INVALID_PACKET);
                }
                let mask = if op == crate::pm4::IT_WAIT_REG_MEM64 { !7u32 } else { !3u32 };
                let old_lo = std::ptr::read_unaligned(p.add(2));
                let patched_lo = (old_lo & !mask) | ((new_addr as u32) & mask);
                std::ptr::write_unaligned(p.add(2), patched_lo);
                std::ptr::write_unaligned(p.add(3), (new_addr >> 32) as u32);
            }
            Some(0)
        }
        "RmaJwLtc8rY" => {
            let cmdbuf_ptr = args.first().copied().unwrap_or(0);
            let base_index = (args.get(1).copied().unwrap_or(0) as u32) & 0xF;
            let addr = args.get(2).copied().unwrap_or(0);
            let pkt: [u32; 4] = [
                0xC002_1100,
                base_index,
                (addr & 0xFFFF_FFF8) as u32,
                (addr >> 32) as u32,
            ];
            try_emit(cmdbuf_ptr, &pkt)
        }
        "u2T2DiA5hRI" => {
            let cmdbuf_ptr = args.first().copied().unwrap_or(0);
            let pkt: [u32; 2] = [0xC000_4200, 0];
            try_emit(cmdbuf_ptr, &pkt)
        }
        "LtTouSCZjHM" => {
            let cmdbuf_ptr = args.first().copied().unwrap_or(0);
            let num_dwords = (args.get(1).copied().unwrap_or(0) as usize).min(4096);
            if num_dwords == 0 {
                return Some(0);
            }
            let count_field = ((num_dwords as u32).wrapping_sub(2) & 0x3FFF) << 16;
            if num_dwords <= 64 {
                let mut pkt = [0u32; 64];
                pkt[0] = 0xC000_1000 | count_field;
                try_emit(cmdbuf_ptr, &pkt[..num_dwords])
            } else {
                let mut pkt = vec![0u32; num_dwords];
                pkt[0] = 0xC000_1000 | count_field;
                try_emit(cmdbuf_ptr, &pkt)
            }
        }
        "wr23dPKyWc0" => {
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
            try_emit(cmdbuf_ptr, &pkt)
        }
        _ => None,
    }
}

/// Registra los 71 NIDs de `libSceAgc` en el despachador HLE.
pub fn register(dispatcher: &mut HleDispatcher) {
    dispatcher.register_entries(AGC_ENTRIES);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn db_ol_wdppb4o_writes_spi_ps_input_cntl_not_db_regs() {
        let mut regs = vec![0xDEAD_BEEFu32; 64];
        let mut state = HleRuntimeState::default();
        let ret = hle_agc_build_cx_registers_32(&mut state, &[regs.as_mut_ptr() as u64]);
        assert_eq!(ret, 0);
        for i in 0..32usize {
            let m_offset = regs[i * 2];
            let m_data = regs[i * 2 + 1];
            assert_eq!(m_offset, 0x0191 + i as u32, "slot {i} debe escribir SPI_PS_INPUT_CNTL_{i}");
            assert_eq!(m_data, 0u32, "slot {i} debe inicializarse a 0");
            assert!(
                !(0x0001..=0x0020).contains(&m_offset),
                "slot {i} no debe pisar 0xA001..=0xA020 (DB_Z_* / 0xA00D)"
            );
        }
    }

    #[test]
    fn fase25_agc_fast_path_matches_direct_emit_and_patch() {
        let mut buf = [0u32; 64];
        let begin = buf.as_mut_ptr() as u64;
        let end = begin + (buf.len() * 4) as u64;
        let mut cmdbuf: [u64; 7] = [begin, end, begin, end, 0, 0, 0];
        let cb_ptr = cmdbuf.as_mut_ptr() as u64;
        // Emitir DISPATCH_DIRECT via fast-path.
        let emitted = try_fast_path_agc("k3GhuSNmBLU", &[cb_ptr, 8, 4, 1, 0]).expect("fast emit");
        assert_eq!(emitted, begin);
        assert_eq!(buf[0], 0xC003_1500);
        assert_eq!((buf[1], buf[2], buf[3]), (8, 4, 1));
        assert_eq!(cmdbuf[2], begin + 20);
        // GetChainPacketSize constante.
        assert_eq!(try_fast_path_agc("VEGu4dixjUg", &[]), Some(16));
        // PatchShRegCount sobre paquete LOAD_CONTEXT_REG_INDEX (0x9F).
        let mut pkt = [0xC003_9F00u32, 0, 0, 0x8000_0000, 2];
        assert_eq!(try_fast_path_agc("d-6uF9sZDIU", &[pkt.as_mut_ptr() as u64, 3]), Some(0));
        assert_eq!(pkt[4], 5);
    }
}
