//! Decodificador y maquina de estados PM4 Type-3 (AMD RDNA2 / GFX10.3 en PS5).
//!
//! En PS5, los command buffers enviados a `libSceAgcDriver` (`SubmitDcb` / `SubmitAcb`)
//! contienen paquetes PM4 (Packet Manager 4) codificados en palabras de 32 bits little-endian:
//!
//! - **Cabecera PM4 Type-3 (`bits[31:30] == 0b11`)**:
//!   - `bits[31:30] = 3` (tipo de paquete).
//!   - `bits[29:16] = count` (numero de dwords de payload menos 1; `total = count + 2` dwords,
//!     salvo el caso especial `count == 0x3FFF` que codifica un `NOP` de 1 solo dword).
//!   - `bits[15:8]  = IT_OPCODE` (operacion PM4: `SET_CONTEXT_REG`, `SET_SH_REG`, `DRAW_*`, etc.).
//!   - `bits[7:0]   = shader_type / predicate` (`bit 1 = compute` cuando aplica).
//! - **Cabecera PM4 Type-0 (`bits[31:30] == 0b00`)**: escritura secuencial de registros desde
//!   `base_reg = bits[15:0]` con `count = bits[29:16] + 1` dwords (si `word == 0` es padding).
//! - **Cabecera PM4 Type-2 (`bits[31:30] == 0b10`)**: NOP de relleno de 1 dword.
//!
//! Este modulo decodifica de forma segura todos los paquetes en memoria invitada (validando
//! siempre rangos con `ensure_guest_range_readable` / `ensure_guest_range_writable` para evitar
//! cualquier Access Violation bajo `Mutex<HleDispatcher>`), mantiene la maquina de estados de
//! registros RDNA2 (`CONTEXT`, `SH`, `UCONFIG`, `CONFIG`), reconstruye punteros 64-bit LO/HI
//! de render targets y programas de shader, cruza direcciones de shader con los objetos
//! `sce::Agc::Shader` registrados en `AgcState`, ejecuta operaciones seguras de sincronizacion
//! (`RELEASE_MEM`, `WRITE_DATA`, `COPY_DATA`) y transferencias `DMA_DATA`, y registra eventos
//! estructurados de `DRAW_*` y `DISPATCH_*`.

use std::collections::{BTreeMap, HashSet, VecDeque};

use crate::guest_heap::{
    ensure_guest_range_readable, ensure_guest_range_writable, has_registered_guest_ranges,
    is_guest_mapped_address, is_guest_readable_cached,
};

// --- Opcodes PM4 Type-3 relevantes en RDNA2 / GFX10.3 ---
pub const IT_NOP: u8 = 0x10;
pub const IT_SET_BASE: u8 = 0x11;
pub const IT_CLEAR_STATE: u8 = 0x12;
pub const IT_INDEX_BUFFER_SIZE: u8 = 0x13;
pub const IT_DISPATCH_DIRECT: u8 = 0x15;
pub const IT_DISPATCH_INDIRECT: u8 = 0x16;
pub const IT_INDIRECT_BUFFER_END: u8 = 0x17;
pub const IT_SET_PREDICATION: u8 = 0x20;
pub const IT_COND_EXEC: u8 = 0x22;
pub const IT_DRAW_INDIRECT: u8 = 0x24;
pub const IT_DRAW_INDEX_INDIRECT: u8 = 0x25;
pub const IT_INDEX_BASE: u8 = 0x26;
pub const IT_DRAW_INDEX_2: u8 = 0x27;
pub const IT_CONTEXT_CONTROL: u8 = 0x28;
pub const IT_INDEX_TYPE: u8 = 0x2A;
pub const IT_DRAW_INDEX_AUTO: u8 = 0x2D;
pub const IT_DRAW_INDEX_IMMD: u8 = 0x2E;
pub const IT_NUM_INSTANCES: u8 = 0x2F;
pub const IT_DRAW_INDEX_MULTI_AUTO: u8 = 0x30;
pub const IT_INDIRECT_BUFFER_CONST: u8 = 0x33;
pub const IT_STRMOUT_BUFFER_UPDATE: u8 = 0x34;
pub const IT_DRAW_INDEX_OFFSET_2: u8 = 0x35;
pub const IT_WRITE_DATA: u8 = 0x37;
pub const IT_DRAW_INDEX_INDIRECT_MULTI: u8 = 0x38;
pub const IT_MEM_SEMAPHORE: u8 = 0x39;
pub const IT_WAIT_REG_MEM: u8 = 0x3C;
pub const IT_INDIRECT_BUFFER: u8 = 0x3F;
pub const IT_COPY_DATA: u8 = 0x40;
pub const IT_PFP_SYNC_ME: u8 = 0x42;
pub const IT_SURFACE_SYNC: u8 = 0x43;
pub const IT_EVENT_WRITE: u8 = 0x46;
pub const IT_EVENT_WRITE_EOP: u8 = 0x47;
pub const IT_EVENT_WRITE_EOS: u8 = 0x48;
pub const IT_RELEASE_MEM: u8 = 0x49;
pub const IT_PREAMBLE_CNTL: u8 = 0x4A;
pub const IT_DMA_DATA: u8 = 0x50;
pub const IT_ACQUIRE_MEM: u8 = 0x58;
pub const IT_REWIND: u8 = 0x59;
pub const IT_LOAD_UCONFIG_REG: u8 = 0x5E;
pub const IT_LOAD_SH_REG: u8 = 0x5F;
pub const IT_LOAD_CONFIG_REG: u8 = 0x60;
pub const IT_LOAD_CONTEXT_REG: u8 = 0x61;
// En RDNA2 / GFX10.3 (PS5 / libSceAgc.sprx):
//   0x63 = LOAD_SH_REG_INDEX (`PM4_SH_REG_BASE = 0x2C00`, programas VS/PS/CS)
//   0x64 = LOAD_UCONFIG_REG_INDEX (`PM4_UCONFIG_REG_BASE = 0xC000`)
//   0x9F = LOAD_CONTEXT_REG_INDEX (`PM4_CONTEXT_REG_BASE = 0xA000`, CB/VP/SC)
pub const IT_LOAD_SH_REG_INDEX: u8 = 0x63;
pub const IT_LOAD_UCONFIG_REG_INDEX: u8 = 0x64;
pub const IT_SET_CONFIG_REG: u8 = 0x68;
pub const IT_SET_CONTEXT_REG: u8 = 0x69;
pub const IT_SET_SH_REG: u8 = 0x76;
pub const IT_SET_SH_REG_OFFSET: u8 = 0x77;
pub const IT_SET_QUEUE_REG: u8 = 0x78;
pub const IT_SET_UCONFIG_REG: u8 = 0x79;
/// En PS5/RDNA2 el opcode `0x7A` es `SET_UCONFIG_REG_INDEX` (base `0xC000`, no `SH_REG`).
pub const IT_SET_UCONFIG_REG_INDEX: u8 = 0x7A;
pub const IT_WAIT_REG_MEM64: u8 = 0x93;
pub const IT_LOAD_CONTEXT_REG_INDEX: u8 = 0x9F;
pub const IT_SET_CONTEXT_REG_INDEX: u8 = 0xA0;

// --- Bases de espacio de registros RDNA2 / GFX10.3 ---
pub const PM4_CONFIG_REG_BASE: u32 = 0x2000;
pub const PM4_SH_REG_BASE: u32 = 0x2C00;
pub const PM4_CONTEXT_REG_BASE: u32 = 0xA000;
pub const PM4_UCONFIG_REG_BASE: u32 = 0xC000;

// --- Offsets de registros GFX10.3 (RDNA2) para reconstruccion de estado ---
// Render Target 0 (CB_COLOR0_* en espacio CONTEXT):
// Offsets PS5 Oberon verificados en traza PM4 real (`[PM4-CX]`):
//   CB0_BASE = 0xA04B, CB1_BASE = 0xA05A (stride 0x0F), CB2_BASE = 0xA069
//   SCISSOR/VP BR = 0xA02F / 0xA034 / 0xA039 (`0x0870_0F00` = 3840x2160)
//   DB_Z / HTILE = 0xA027 / 0xA028 / 0xA031
// Se conservan ademas los offsets GFX10.3 estandar como respaldo para tests y otras colas.
pub const REG_CB_COLOR0_BASE_OBERON: u32 = 0xA04B;
pub const REG_CB_COLOR1_BASE_OBERON: u32 = 0xA05A;
pub const REG_CB_COLOR2_BASE_OBERON: u32 = 0xA069;
pub const REG_PA_SC_VPORT_SCISSOR_0_TL_OBERON: u32 = 0xA02E;
pub const REG_PA_SC_VPORT_SCISSOR_0_BR_OBERON: u32 = 0xA02F;
pub const REG_PA_SC_GENERIC_SCISSOR_TL_OBERON: u32 = 0xA033;
pub const REG_PA_SC_GENERIC_SCISSOR_BR_OBERON: u32 = 0xA034;
pub const REG_PA_SC_SCREEN_SCISSOR_TL_OBERON: u32 = 0xA038;
pub const REG_PA_SC_SCREEN_SCISSOR_BR_OBERON: u32 = 0xA039;
pub const REG_DB_Z_READ_BASE_OBERON: u32 = 0xA027;
pub const REG_DB_Z_WRITE_BASE_OBERON: u32 = 0xA028;
pub const REG_DB_HTILE_BASE_OBERON: u32 = 0xA031;

pub const REG_PA_SC_SCREEN_SCISSOR_TL: u32 = 0xA00C;
pub const REG_PA_SC_SCREEN_SCISSOR_BR: u32 = 0xA00D;
pub const REG_PA_SC_GENERIC_SCISSOR_TL: u32 = 0xA090;
pub const REG_PA_SC_GENERIC_SCISSOR_BR: u32 = 0xA091;
pub const REG_PA_SC_VPORT_SCISSOR_0_TL: u32 = 0xA094;
pub const REG_PA_SC_VPORT_SCISSOR_0_BR: u32 = 0xA095;
/// Fase 27: marcador de payload `"FLIP"` emitido dentro de `IT_NOP` por `hle_agc_set_flip`.
pub const PM4_NOP_FLIP_MARKER: u32 = 0x464C_4950;
pub const REG_CB_COLOR0_BASE: u32 = 0xA318;
pub const REG_CB_COLOR0_PITCH: u32 = 0xA319;
pub const REG_CB_COLOR0_SLICE: u32 = 0xA31A;
pub const REG_CB_COLOR0_VIEW: u32 = 0xA31B;
pub const REG_CB_COLOR0_INFO: u32 = 0xA31C;
pub const REG_CB_COLOR0_ATTRIB: u32 = 0xA31D;
pub const REG_CB_COLOR0_CLEAR_WORD0: u32 = 0xA323;
pub const REG_CB_COLOR0_CLEAR_WORD1: u32 = 0xA324;
pub const REG_CB_COLOR0_BASE_EXT: u32 = 0xA394;
pub const REG_CB_COLOR0_ATTRIB2: u32 = 0xA3B0;
pub const REG_CB_COLOR0_ATTRIB2_LEGACY: u32 = 0xA3A1;
// Fase 22 (Bloque 1): `DB_*` GFX10.3 con offsets reales (`mmDB_* >> 2`). Antes `0xA010`/`0xA012`
// estaban rotulados como `DB_Z_{READ,WRITE}_BASE`, pero son `DB_Z_INFO`/`DB_Z_READ_BASE`.
/// Fase 32 (Bloque A): `DB_RENDER_CONTROL` (`mmDB_RENDER_CONTROL >> 2`, bit 0 = `DEPTH_CLEAR_ENABLE`, bit 1 = `STENCIL_CLEAR_ENABLE`).
pub const REG_DB_RENDER_CONTROL: u32 = 0xA000;
pub const REG_DB_HTILE_DATA_BASE: u32 = 0xA005;
pub const REG_DB_HTILE_DATA_BASE_EXT: u32 = 0xA01E;
/// PS5 Oberon / GFX10.3 `DB_DEPTH_SIZE_XY` (`0x0007` en `AGC_V11_BANK0_REGS`):
/// `X_MAX[14:0]` y `Y_MAX[30:16]` (ambos menos 1).
pub const REG_DB_DEPTH_SIZE_XY_OBERON: u32 = 0xA007;
pub const REG_DB_STENCIL_CLEAR: u32 = 0xA00A;
pub const REG_DB_DEPTH_CLEAR: u32 = 0xA00B;
pub const REG_DB_DEPTH_SIZE_XY: u32 = 0xA00F;
pub const REG_DB_Z_INFO: u32 = 0xA010;
pub const REG_DB_STENCIL_INFO: u32 = 0xA011;
pub const REG_DB_Z_READ_BASE: u32 = 0xA012;
pub const REG_DB_STENCIL_READ_BASE: u32 = 0xA013;
pub const REG_DB_Z_WRITE_BASE: u32 = 0xA014;
pub const REG_DB_STENCIL_WRITE_BASE: u32 = 0xA015;
pub const REG_DB_Z_READ_BASE_EXT: u32 = 0xA01A;
pub const REG_DB_STENCIL_READ_BASE_EXT: u32 = 0xA01B;
pub const REG_DB_Z_WRITE_BASE_EXT: u32 = 0xA01C;
pub const REG_DB_STENCIL_WRITE_BASE_EXT: u32 = 0xA01D;
pub const REG_DB_DEPTH_SIZE: u32 = 0xA016;
pub const REG_DB_DEPTH_SLICE: u32 = 0xA017;
pub const REG_DB_STENCIL_CONTROL: u32 = 0xA10B;
pub const REG_DB_STENCILREFMASK: u32 = 0xA10C;
pub const REG_DB_STENCILREFMASK_BF: u32 = 0xA10D;
pub const REG_DB_DEPTH_CONTROL: u32 = 0xA200;
pub const REG_DB_SHADER_CONTROL: u32 = 0xA203;
// Fase 22 (Bloque 1): familia MRT `CB_COLOR0..7` (stride `0x0F` en GFX10.3; `BASE_EXT`,
// `ATTRIB2` y `ATTRIB2_LEGACY` usan stride 1). El respaldo Oberon solo cubre `CB0..2`.
pub const REG_CB_COLOR_STRIDE: u32 = 0x0F;
pub const MAX_CB_COLOR_TARGETS: usize = 8;
pub const fn reg_cb_color_base(idx: usize) -> u32 {
    REG_CB_COLOR0_BASE + (idx as u32) * REG_CB_COLOR_STRIDE
}
pub const fn reg_cb_color_pitch(idx: usize) -> u32 {
    REG_CB_COLOR0_PITCH + (idx as u32) * REG_CB_COLOR_STRIDE
}
pub const fn reg_cb_color_slice(idx: usize) -> u32 {
    REG_CB_COLOR0_SLICE + (idx as u32) * REG_CB_COLOR_STRIDE
}
pub const fn reg_cb_color_info(idx: usize) -> u32 {
    REG_CB_COLOR0_INFO + (idx as u32) * REG_CB_COLOR_STRIDE
}
pub const fn reg_cb_color_base_ext(idx: usize) -> u32 {
    // Stride 1 verificado de forma empirica: `0xA394` es preexistente (CB0, render funcional desde
    // Fase 21) y `0xA394 + idx` reprodujo en traza las VAs completas de MRT1/MRT2
    // (`0x5054bb0000`, `0x5056b90000`). No cambiar la base sin evidencia nueva.
    REG_CB_COLOR0_BASE_EXT + (idx as u32)
}
pub const fn reg_cb_color_attrib2(idx: usize) -> u32 {
    REG_CB_COLOR0_ATTRIB2 + (idx as u32)
}
pub const fn reg_cb_color_attrib2_legacy(idx: usize) -> u32 {
    REG_CB_COLOR0_ATTRIB2_LEGACY + (idx as u32)
}
// Fase 15/19: registros de estado de blending, mascara y rasterizacion GFX10.3 / RDNA2.
pub const REG_CB_TARGET_MASK: u32 = 0xA08E;
pub const REG_CB_SHADER_MASK: u32 = 0xA08F;
pub const REG_CB_COLOR_CONTROL: u32 = 0xA202;
pub const REG_CB_BLEND0_CONTROL: u32 = 0xA1E0;
/// Fase 23 (Bloque 2): familia `CB_BLEND0..7_CONTROL` (`0xA1E0..0xA1E7`, stride 1).
pub const fn reg_cb_blend_control(idx: usize) -> u32 {
    REG_CB_BLEND0_CONTROL + (idx as u32)
}
// Fase 21: constantes RGBA f32 de blending (`CB_BLEND_RED..ALPHA`, GFX10.3/RDNA2).
pub const REG_CB_BLEND_RED: u32 = 0xA105;
pub const REG_CB_BLEND_GREEN: u32 = 0xA106;
pub const REG_CB_BLEND_BLUE: u32 = 0xA107;
pub const REG_CB_BLEND_ALPHA: u32 = 0xA108;
pub const REG_PA_CL_CLIP_CNTL: u32 = 0xA204;
pub const REG_PA_SU_SC_MODE_CNTL: u32 = 0xA205;
/// Fase 19/27: parametros del viewport 0 (`PA_CL_VPORT_X/Y/Z_SCALE/OFFSET`, f32).
/// Cuando `YSCALE` es negativo (convencion PS5/DX), Vulkan requiere altura de viewport
/// negativa para preservar tanto la orientacion vertical como el sentido de winding.
pub const REG_PA_CL_VPORT_XSCALE: u32 = 0xA10F;
pub const REG_PA_CL_VPORT_XOFFSET: u32 = 0xA110;
pub const REG_PA_CL_VPORT_YSCALE: u32 = 0xA111;
pub const REG_PA_CL_VPORT_YOFFSET: u32 = 0xA112;
pub const REG_PA_CL_VPORT_ZSCALE: u32 = 0xA113;
pub const REG_PA_CL_VPORT_ZOFFSET: u32 = 0xA114;
pub const REG_VGT_PRIMITIVE_TYPE: u32 = 0xC242;
/// Fase 18: registro UCONFIG alternativo observado en PS5 Oberon para topologia de primitivas.
pub const REG_VGT_PRIMITIVE_TYPE_OBERON: u32 = 0xC003;
/// Fase 18: valor PM4 `DI_PT_RECTLIST` (rectangulos de 3 vertices -> expandir a 6 vertices / 2 triangulos).
pub const DI_PT_RECTLIST: u32 = 0x11;

// Programas de shader en espacio SH (offsets reales AMD RDNA2 / GFX10.3 / PS5 Oberon
// verificados en `libSceAgc.sprx` y captura binaria Fase 14; alineados a 256 B, `addr >> 8`):
//   PS (stage=1): 0x2C08/0x2C09 (MMIO 0xB020), VS clasico: 0x2C48/0x2C49 (MMIO 0xB120),
//   GS/NGG: 0x2C88/0x2C89 (MMIO 0xB220), VS/NGG-ES (stage=2 en PS5): 0x2CC8/0x2CC9 (MMIO 0xB320),
//   HS: 0x2D08/0x2D09 (MMIO 0xB420), LS: 0x2D48/0x2D49 (MMIO 0xB520), CS: 0x2E0C/0x2E0D.
pub const REG_SPI_SHADER_PGM_LO_PS: u32 = 0x2C08;
pub const REG_SPI_SHADER_PGM_HI_PS: u32 = 0x2C09;
pub const REG_SPI_SHADER_PGM_LO_VS_ALT: u32 = 0x2C48;
pub const REG_SPI_SHADER_PGM_HI_VS_ALT: u32 = 0x2C49;
pub const REG_SPI_SHADER_PGM_LO_GS: u32 = 0x2C88;
pub const REG_SPI_SHADER_PGM_HI_GS: u32 = 0x2C89;
pub const REG_SPI_SHADER_PGM_LO_VS: u32 = 0x2CC8;
pub const REG_SPI_SHADER_PGM_HI_VS: u32 = 0x2CC9;
pub const REG_SPI_SHADER_PGM_LO_HS: u32 = 0x2D08;
pub const REG_SPI_SHADER_PGM_HI_HS: u32 = 0x2D09;
pub const REG_SPI_SHADER_PGM_LO_ES: u32 = 0x2CC8;
pub const REG_SPI_SHADER_PGM_HI_ES: u32 = 0x2CC9;
pub const REG_SPI_SHADER_PGM_LO_LS: u32 = 0x2D48;
pub const REG_SPI_SHADER_PGM_HI_LS: u32 = 0x2D49;
pub const REG_COMPUTE_PGM_LO: u32 = 0x2E0C;
pub const REG_COMPUTE_PGM_HI: u32 = 0x2E0D;
pub const REG_COMPUTE_PGM_LO_ALT: u32 = 0x2E00;
pub const REG_COMPUTE_PGM_HI_ALT: u32 = 0x2E01;
pub const REG_COMPUTE_PGM_LO_ALT2: u32 = 0x2E03;
pub const REG_COMPUTE_PGM_HI_ALT2: u32 = 0x2E04;
pub const REG_COMPUTE_NUM_THREAD_X: u32 = 0x2E07;
pub const REG_COMPUTE_NUM_THREAD_Y: u32 = 0x2E08;
pub const REG_COMPUTE_NUM_THREAD_Z: u32 = 0x2E09;
/// Fase 17: registro `COMPUTE_PGM_RSRC2` (`user_sgpr` en `[5:1]`, `tgid_x/y/z_en` en `[7..9]`).
pub const REG_COMPUTE_PGM_RSRC2: u32 = 0x2E13;

/// Fase 17: numero maximo de slots `T#` muestreados por draw/dispatch (ABI v6).
pub const MAX_EVENT_TSHARPS: usize = 8;

// Registros SPI_SHADER_USER_DATA_* en espacio SH (RDNA2 / GFX10.3 / PS5 Oberon).
// Cada etapa expone 16 SGPRs de usuario donde libSceAgc coloca punteros a Shader
// Resource Tables (SRTs) o descriptores inline V#/T#/S#.
pub const REG_SPI_SHADER_USER_DATA_PS_0: u32 = 0x2C0C;
pub const REG_SPI_SHADER_USER_DATA_VS_ALT_0: u32 = 0x2C4C;
pub const REG_SPI_SHADER_USER_DATA_GS_0: u32 = 0x2C8C;
pub const REG_SPI_SHADER_USER_DATA_VS_0: u32 = 0x2CCC;
pub const REG_SPI_SHADER_USER_DATA_ES_0: u32 = 0x2CCC;
pub const REG_SPI_SHADER_USER_DATA_HS_0: u32 = 0x2D0C;
pub const REG_COMPUTE_USER_DATA_0: u32 = 0x2E40;
pub const REG_COMPUTE_USER_DATA_ALT_0: u32 = 0x2E10;

/// Numero de registros `USER_DATA` capturados por Compute (`COMPUTE_USER_DATA_0..15`).
pub const USER_DATA_REG_COUNT: usize = 16;
/// Fase 26: numero de registros `SPI_SHADER_USER_DATA_*` capturados por etapa grafica (`VS/PS/GS/HS`).
pub const GFX_USER_DATA_REG_COUNT: usize = 32;
/// Fase 26: numero maximo de slots `s_buffer_load*` indirectos/inline en `Fragment` (`Set 0 binding 2[256..511]`).
pub const MAX_INDIRECT_SMEM_SLOTS: usize = 16;

// --- Decodificacion de descriptores hardware RDNA2 / GFX10.3 (V#, T#, S#) ---

/// Descriptor de buffer RDNA2 (`V#`, 4 dwords = 16 bytes).
///
/// Layout GFX10.3:
/// - `dw0`: `base_addr[31:0]`
/// - `dw1`: `base_addr[47:32]` en `[15:0]`, `stride` en `[29:16]`
/// - `dw2`: `num_records` (32 bits)
/// - `dw3`: `dst_sel_xyzw[11:0]`, `format[18:12]`, `oob_select[29:28]`, `type[31:30]` (`0` = buffer)
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Rdna2BufferDesc {
    pub base_addr: u64,
    pub stride: u32,
    pub num_records: u32,
    pub format: u8,
    pub dst_sel: u16,
    pub oob_select: u8,
    pub raw: [u32; 4],
}

impl Rdna2BufferDesc {
    /// Decodifica 4 dwords como descriptor `V#` RDNA2. Devuelve `None` si el tipo no es buffer
    /// (`dw3[31:30] != 0`) o si la direccion base/tamano no parecen validos.
    pub fn decode(dw: [u32; 4]) -> Option<Self> {
        let desc_type = (dw[3] >> 30) & 0x3;
        if desc_type != 0 {
            return None;
        }
        let base_lo = u64::from(dw[0]);
        let base_hi = u64::from(dw[1] & 0xFFFF);
        let base_addr = (base_hi << 32) | base_lo;
        let stride = (dw[1] >> 16) & 0x3FFF;
        let num_records = dw[2];
        if base_addr < 0x10000 || num_records == 0 {
            return None;
        }
        // Descartar direcciones fuera del espacio canonico de usuario x64.
        if base_addr >= 0x0000_8000_0000_0000 {
            return None;
        }
        Some(Self {
            base_addr,
            stride,
            num_records,
            format: ((dw[3] >> 12) & 0x7F) as u8,
            dst_sel: (dw[3] & 0x0FFF) as u16,
            oob_select: ((dw[3] >> 28) & 0x3) as u8,
            raw: dw,
        })
    }

    /// Tamano efectivo en bytes cubierto por el buffer `V#`.
    #[inline]
    pub fn byte_size(&self) -> u64 {
        if self.stride > 0 {
            u64::from(self.num_records).saturating_mul(u64::from(self.stride))
        } else {
            u64::from(self.num_records)
        }
    }
}

/// Descriptor de imagen/textura RDNA2 (`T#`, 8 dwords = 32 bytes).
///
/// Layout GFX10.3:
/// - `dw0`: `base_addr_256[31:0]` (`addr >> 8`)
/// - `dw1`: `base_addr_256[39:32]` en `[7:0]`, `format[28:20]`, `width_lo[31:30]`
/// - `dw2`: `width_hi[11:0]`, `height[27:14]` (codificados como `valor - 1`)
/// - `dw3`: `dst_sel[11:0]`, `base_level[15:12]`, `last_level[19:16]`, `sw_mode[24:20]`, `type[31:28]` (`8..=15`)
/// - `dw4`: `depth[12:0]`, `base_array[25:13]`
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Rdna2ImageDesc {
    pub base_addr: u64,
    pub width: u32,
    pub height: u32,
    pub depth: u32,
    pub format: u16,
    pub img_type: u8,
    pub sw_mode: u8,
    pub base_level: u8,
    pub last_level: u8,
    pub raw: [u32; 8],
}

/// Resultado de decodificar una textura `T#` RDNA2 desde memoria invitada a RGBA8.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DecodedTSharpInfo {
    pub base_addr: u64,
    pub src_width: u32,
    pub src_height: u32,
    pub dst_width: u32,
    pub dst_height: u32,
    pub format: u16,
    pub sw_mode: u8,
    pub bytes_per_pixel: u8,
    pub has_nonzero_pixels: bool,
    pub fnv64: u64,
}

/// Fase 28: resultado de linealizar bloques 4x4 BCn (`BC6H`/`BC7`/etc.) para subida nativa Vulkan.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DetiledBcnInfo {
    pub base_addr: u64,
    pub width: u32,
    pub height: u32,
    pub blocks_w: u32,
    pub blocks_h: u32,
    pub block_bytes: u8,
    pub format: u16,
    pub sw_mode: u8,
    pub dst_sel: u16,
    pub has_nonzero_blocks: bool,
    pub fnv64: u64,
}

/// Convierte un float IEEE-754 de 16 bits (`half`) a `u8` normalizado `[0..255]`.
#[inline]
fn f16_to_u8(bits: u16) -> u8 {
    let sign = (bits >> 15) & 1;
    let exp = ((bits >> 10) & 0x1F) as i32;
    let frac = (bits & 0x03FF) as u32;
    if sign != 0 || exp == 0 {
        return 0;
    }
    let val = if exp == 31 {
        1.0f32
    } else {
        let f = (1.0f32 + (frac as f32) / 1024.0f32) * 2.0f32.powi(exp - 15);
        // Tone-mapping suave Reinhard para superficies HDR (`fmt=0x47` RGBA16F / `0x1D` RG16F).
        f / (1.0f32 + f)
    };
    (val.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// Fase 18: convierte un float sin signo de 11 bits (`e5m6`, R11G11B10F) a `u8`.
#[inline]
fn f11_to_u8(bits: u32) -> u8 {
    let exp = ((bits >> 6) & 0x1F) as i32;
    let frac = bits & 0x3F;
    if exp == 0 {
        return 0;
    }
    let val = if exp == 31 {
        1.0f32
    } else {
        let f = (1.0f32 + (frac as f32) / 64.0f32) * 2.0f32.powi(exp - 15);
        f / (1.0f32 + f)
    };
    (val.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// Fase 18: convierte un float sin signo de 10 bits (`e5m5`, R11G11B10F) a `u8`.
#[inline]
fn f10_to_u8(bits: u32) -> u8 {
    let exp = ((bits >> 5) & 0x1F) as i32;
    let frac = bits & 0x1F;
    if exp == 0 {
        return 0;
    }
    let val = if exp == 31 {
        1.0f32
    } else {
        let f = (1.0f32 + (frac as f32) / 32.0f32) * 2.0f32.powi(exp - 15);
        f / (1.0f32 + f)
    };
    (val.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// Fase 18: aplica el swizzle hardware RDNA2 `DST_SEL_X/Y/Z/W` (`dw3[11:0]`, 3 bits por canal).
///
/// Codificación `SQ_SEL_*` en GFX10.3:
/// - `0`: constante `0.0` (0)
/// - `1`: constante `1.0` (255)
/// - `4`: canal X (R)
/// - `5`: canal Y (G)
/// - `6`: canal Z (B)
/// - `7`: canal W (A)
#[inline]
pub fn apply_rdna2_dst_sel(raw: (u8, u8, u8, u8), dst_sel_12: u16) -> (u8, u8, u8, u8) {
    // Fast-path: 0xFAC = (W=7, Z=6, Y=5, X=4) es identidad RGBA.
    if dst_sel_12 == 0x0FAC || dst_sel_12 == 0 {
        return raw;
    }
    let pick = |sel: u16| -> u8 {
        match sel & 0x7 {
            0 => 0,
            1 => 255,
            4 => raw.0,
            5 => raw.1,
            6 => raw.2,
            7 => raw.3,
            _ => 0,
        }
    };
    (
        pick(dst_sel_12),
        pick(dst_sel_12 >> 3),
        pick(dst_sel_12 >> 6),
        pick(dst_sel_12 >> 9),
    )
}

/// Fase 18: clasificación de formatos comprimidos por bloques 4x4 (`BCn`) en GFX10.3 / RDNA2.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BcFormat {
    Bc1,
    Bc2,
    Bc3,
    Bc4,
    Bc5,
    Bc6H,
    Bc7,
}

impl BcFormat {
    #[inline]
    const fn block_bytes(self) -> usize {
        match self {
            Self::Bc1 | Self::Bc4 => 8,
            Self::Bc2 | Self::Bc3 | Self::Bc5 | Self::Bc6H | Self::Bc7 => 16,
        }
    }
}

/// Expande un color RGB565 little-endian a `(r, g, b)` en `[0..255]`.
#[inline]
fn rgb565_to_rgb8(c: u16) -> (u8, u8, u8) {
    let r5 = ((c >> 11) & 0x1F) as u8;
    let g6 = ((c >> 5) & 0x3F) as u8;
    let b5 = (c & 0x1F) as u8;
    ((r5 << 3) | (r5 >> 2), (g6 << 2) | (g6 >> 4), (b5 << 3) | (b5 >> 2))
}

/// Decodifica un texel `(lx, ly)` (`0..3`) dentro de un bloque BC1 de 8 bytes.
#[inline]
fn decode_bc1_texel(blk: &[u8], lx: u32, ly: u32) -> (u8, u8, u8, u8) {
    let c0 = u16::from_le_bytes([blk[0], blk[1]]);
    let c1 = u16::from_le_bytes([blk[2], blk[3]]);
    let (r0, g0, b0) = rgb565_to_rgb8(c0);
    let (r1, g1, b1) = rgb565_to_rgb8(c1);
    let idx_bits = u32::from_le_bytes([blk[4], blk[5], blk[6], blk[7]]);
    let shift = ((ly & 3) * 4 + (lx & 3)) * 2;
    let code = (idx_bits >> shift) & 3;
    if c0 > c1 {
        match code {
            0 => (r0, g0, b0, 255),
            1 => (r1, g1, b1, 255),
            2 => (
                ((2 * u16::from(r0) + u16::from(r1) + 1) / 3) as u8,
                ((2 * u16::from(g0) + u16::from(g1) + 1) / 3) as u8,
                ((2 * u16::from(b0) + u16::from(b1) + 1) / 3) as u8,
                255,
            ),
            _ => (
                ((u16::from(r0) + 2 * u16::from(r1) + 1) / 3) as u8,
                ((u16::from(g0) + 2 * u16::from(g1) + 1) / 3) as u8,
                ((u16::from(b0) + 2 * u16::from(b1) + 1) / 3) as u8,
                255,
            ),
        }
    } else {
        match code {
            0 => (r0, g0, b0, 255),
            1 => (r1, g1, b1, 255),
            2 => (
                ((u16::from(r0) + u16::from(r1)) / 2) as u8,
                ((u16::from(g0) + u16::from(g1)) / 2) as u8,
                ((u16::from(b0) + u16::from(b1)) / 2) as u8,
                255,
            ),
            _ => (0, 0, 0, 0),
        }
    }
}

/// Decodifica un canal interpolado de 8 bytes (alfa de BC3 o canal de BC4/BC5) en `(lx, ly)`.
#[inline]
fn decode_bc4_channel(blk8: &[u8], lx: u32, ly: u32) -> u8 {
    let a0 = blk8[0];
    let a1 = blk8[1];
    let mut bits: u64 = 0;
    for k in 0..6 {
        bits |= u64::from(blk8[2 + k]) << (k * 8);
    }
    let code = ((bits >> (((ly & 3) * 4 + (lx & 3)) * 3)) & 7) as u16;
    if code == 0 {
        return a0;
    }
    if code == 1 {
        return a1;
    }
    if a0 > a1 {
        (((8 - code) * u16::from(a0) + (code - 1) * u16::from(a1) + 3) / 7) as u8
    } else if code < 6 {
        (((6 - code) * u16::from(a0) + (code - 1) * u16::from(a1) + 2) / 5) as u8
    } else if code == 6 {
        0
    } else {
        255
    }
}

/// Decodifica un texel `(lx, ly)` dentro de un bloque BC7 de 16 bytes (soporte para modos 0..7).
///
/// Para modos 4/5/6 (los mas frecuentes en UI/albedo de PS5) reconstruye endpoints RGB/RGBA
/// e interpola los pesos; para los demas modos extrae un promedio representativo seguro sin pánico.
#[inline]
fn decode_bc7_texel(blk: &[u8], lx: u32, ly: u32) -> (u8, u8, u8, u8) {
    let lo = u64::from_le_bytes([
        blk[0], blk[1], blk[2], blk[3], blk[4], blk[5], blk[6], blk[7],
    ]);
    let hi = u64::from_le_bytes([
        blk[8], blk[9], blk[10], blk[11], blk[12], blk[13], blk[14], blk[15],
    ]);
    let raw128 = (u128::from(hi) << 64) | u128::from(lo);
    let mode = (lo & 0xFF).trailing_zeros();
    let read_bits = |pos: u32, len: u32| -> u32 {
        if len == 0 || pos + len > 128 {
            return 0;
        }
        ((raw128 >> pos) & ((1u128 << len) - 1)) as u32
    };
    let texel_idx = ((ly & 3) * 4 + (lx & 3)) as u32;
    if mode == 6 {
        // Modo 6: 1 particion, endpoints RGBA7777 + 2 p-bits (bits 7..65), indices 4-bit (65..128).
        let r0 = (read_bits(7, 7) << 1) | read_bits(63, 1);
        let r1 = (read_bits(14, 7) << 1) | read_bits(64, 1);
        let g0 = (read_bits(21, 7) << 1) | read_bits(63, 1);
        let g1 = (read_bits(28, 7) << 1) | read_bits(64, 1);
        let b0 = (read_bits(35, 7) << 1) | read_bits(63, 1);
        let b1 = (read_bits(42, 7) << 1) | read_bits(64, 1);
        let a0 = (read_bits(49, 7) << 1) | read_bits(63, 1);
        let a1 = (read_bits(56, 7) << 1) | read_bits(64, 1);
        let w = if texel_idx == 0 {
            read_bits(65, 3)
        } else {
            read_bits(68 + (texel_idx - 1) * 4, 4)
        };
        let lerp = |c0: u32, c1: u32| -> u8 { ((c0 * (15 - w) + c1 * w + 7) / 15) as u8 };
        return (lerp(r0, r1), lerp(g0, g1), lerp(b0, b1), lerp(a0, a1));
    }
    if mode == 5 {
        // Modo 5: 1 particion, rot(2), RGB777 + A8, indices 2-bit color y 2-bit alpha.
        let r0 = read_bits(8, 7) << 1;
        let r1 = read_bits(15, 7) << 1;
        let g0 = read_bits(22, 7) << 1;
        let g1 = read_bits(29, 7) << 1;
        let b0 = read_bits(36, 7) << 1;
        let b1 = read_bits(43, 7) << 1;
        let a0 = read_bits(50, 8);
        let a1 = read_bits(58, 8);
        let wc = if texel_idx == 0 {
            read_bits(66, 1)
        } else {
            read_bits(67 + (texel_idx - 1) * 2, 2)
        };
        let wa = if texel_idx == 0 {
            read_bits(97, 1)
        } else {
            read_bits(98 + (texel_idx - 1) * 2, 2)
        };
        let lerp2 = |c0: u32, c1: u32, w: u32| -> u8 { ((c0 * (3 - w) + c1 * w + 1) / 3) as u8 };
        return (lerp2(r0, r1, wc), lerp2(g0, g1, wc), lerp2(b0, b1, wc), lerp2(a0, a1, wa));
    }
    // Otros modos BC7 (0..4, 7): extraer aproximacion determinista de los primeros endpoints RGB.
    let r = (read_bits(mode.min(7) + 1, 8) & 0xFF) as u8;
    let g = (read_bits(mode.min(7) + 9, 8) & 0xFF) as u8;
    let b = (read_bits(mode.min(7) + 17, 8) & 0xFF) as u8;
    (r, g, b, 255)
}

/// Fase 26: decodifica un texel `(lx, ly)` dentro de un bloque BC6H de 16 bytes (14 modos,
/// `0xB3` UF16 / `0xB4` SF16) a RGBA8 con tone-mapping Reinhard via `f16_to_u8`.
#[inline]
fn decode_bc6h_texel(blk: &[u8], lx: u32, ly: u32, signed: bool) -> (u8, u8, u8, u8) {
    // Tabla de particiones BC6H para 2 subconjuntos (32 shapes, 1 bit por texel 0..15).
    const PART2: [u16; 32] = [
        0xCCCC, 0x8888, 0xEEEE, 0xECC8, 0xC880, 0xFEEC, 0xFEC8, 0xEC80,
        0xC800, 0xFFEC, 0xFE80, 0xE800, 0xFFE8, 0xFF00, 0xFFF0, 0xF000,
        0xF710, 0x008E, 0x7100, 0x08CE, 0x008C, 0x7310, 0x3100, 0x8CCE,
        0x088C, 0x3110, 0x6666, 0x366C, 0x17E8, 0x0FF0, 0x718E, 0x399C,
    ];
    const FIXUP2: [u8; 32] = [
        15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15,
        15,  2,  8,  2,  2,  8,  8, 15,  2,  8,  2,  2,  8,  8,  2,  2,
    ];
    const WEIGHTS3: [i32; 8] = [0, 9, 18, 27, 37, 46, 55, 64];
    const WEIGHTS4: [i32; 16] = [0, 4, 9, 13, 17, 21, 26, 30, 34, 38, 43, 47, 51, 55, 60, 64];

    let lo = u64::from_le_bytes([
        blk[0], blk[1], blk[2], blk[3], blk[4], blk[5], blk[6], blk[7],
    ]);
    let hi = u64::from_le_bytes([
        blk[8], blk[9], blk[10], blk[11], blk[12], blk[13], blk[14], blk[15],
    ]);
    let raw128 = (u128::from(hi) << 64) | u128::from(lo);
    let bits = |pos: u32, len: u32| -> i32 {
        ((raw128 >> pos) & ((1u128 << len) - 1)) as i32
    };
    let bit = |pos: u32| -> i32 { ((raw128 >> pos) & 1) as i32 };
    let rev6 = |pos: u32| -> i32 {
        (bit(pos) << 5)
            | (bit(pos + 1) << 4)
            | (bit(pos + 2) << 3)
            | (bit(pos + 3) << 2)
            | (bit(pos + 4) << 1)
            | bit(pos + 5)
    };

    let m2 = (lo & 0x3) as u8;
    let mode = if m2 <= 1 { m2 } else { (lo & 0x1F) as u8 };

    // ep: [[r, g, b]; 4] -> [0]=W(A0), [1]=X(B0), [2]=Y(A1), [3]=Z(B1)
    let mut ep = [[0i32; 3]; 4];
    let two_part: bool;
    let transformed: bool;
    let base_prec: u32;
    let d_prec: [u32; 3];

    match mode {
        0x00 => {
            two_part = true; transformed = true; base_prec = 10; d_prec = [5, 5, 5];
            ep[0] = [bits(5, 10), bits(15, 10), bits(25, 10)];
            ep[1] = [bits(35, 5), bits(45, 5), bits(55, 5)];
            ep[2] = [bits(65, 5), bits(41, 4) | (bit(2) << 4), bits(61, 4) | (bit(3) << 4)];
            ep[3] = [
                bits(71, 5),
                bits(51, 4) | (bit(40) << 4),
                bit(50) | (bit(60) << 1) | (bit(70) << 2) | (bit(76) << 3) | (bit(4) << 4),
            ];
        }
        0x01 => {
            two_part = true; transformed = true; base_prec = 7; d_prec = [6, 6, 6];
            ep[0] = [bits(5, 7), bits(15, 7), bits(25, 7)];
            ep[1] = [bits(35, 6), bits(45, 6), bits(55, 6)];
            ep[2] = [
                bits(65, 6),
                bits(41, 4) | (bit(24) << 4) | (bit(2) << 5),
                bits(61, 4) | (bit(14) << 4) | (bit(22) << 5),
            ];
            ep[3] = [
                bits(71, 6),
                bits(51, 4) | (bit(3) << 4) | (bit(4) << 5),
                bits(12, 2) | (bit(23) << 2) | (bit(32) << 3) | (bit(34) << 4) | (bit(33) << 5),
            ];
        }
        0x02 => {
            two_part = true; transformed = true; base_prec = 11; d_prec = [5, 4, 4];
            ep[0] = [
                bits(5, 10) | (bit(40) << 10),
                bits(15, 10) | (bit(49) << 10),
                bits(25, 10) | (bit(59) << 10),
            ];
            ep[1] = [bits(35, 5), bits(45, 4), bits(55, 4)];
            ep[2] = [bits(65, 5), bits(41, 4), bits(61, 4)];
            ep[3] = [
                bits(71, 5),
                bits(51, 4),
                bit(50) | (bit(60) << 1) | (bit(70) << 2) | (bit(76) << 3),
            ];
        }
        0x06 => {
            two_part = true; transformed = true; base_prec = 11; d_prec = [4, 5, 4];
            ep[0] = [
                bits(5, 10) | (bit(39) << 10),
                bits(15, 10) | (bit(50) << 10),
                bits(25, 10) | (bit(59) << 10),
            ];
            ep[1] = [bits(35, 4), bits(45, 5), bits(55, 4)];
            ep[2] = [bits(65, 4), bits(41, 4) | (bit(75) << 4), bits(61, 4)];
            ep[3] = [
                bits(71, 4),
                bits(51, 4) | (bit(40) << 4),
                bit(69) | (bit(60) << 1) | (bit(70) << 2) | (bit(76) << 3),
            ];
        }
        0x0A => {
            two_part = true; transformed = true; base_prec = 11; d_prec = [4, 4, 5];
            ep[0] = [
                bits(5, 10) | (bit(39) << 10),
                bits(15, 10) | (bit(49) << 10),
                bits(25, 10) | (bit(60) << 10),
            ];
            ep[1] = [bits(35, 4), bits(45, 4), bits(55, 5)];
            ep[2] = [bits(65, 4), bits(41, 4), bits(61, 4) | (bit(40) << 4)];
            ep[3] = [
                bits(71, 4),
                bits(51, 4),
                bit(50) | (bit(69) << 1) | (bit(70) << 2) | (bit(76) << 3) | (bit(75) << 4),
            ];
        }
        0x0E => {
            two_part = true; transformed = true; base_prec = 9; d_prec = [5, 5, 5];
            ep[0] = [bits(5, 9), bits(15, 9), bits(25, 9)];
            ep[1] = [bits(35, 5), bits(45, 5), bits(55, 5)];
            ep[2] = [bits(65, 5), bits(41, 4) | (bit(24) << 4), bits(61, 4) | (bit(14) << 4)];
            ep[3] = [
                bits(71, 5),
                bits(51, 4) | (bit(40) << 4),
                bit(50) | (bit(60) << 1) | (bit(70) << 2) | (bit(76) << 3) | (bit(34) << 4),
            ];
        }
        0x12 => {
            two_part = true; transformed = true; base_prec = 8; d_prec = [6, 5, 5];
            ep[0] = [bits(5, 8), bits(15, 8), bits(25, 8)];
            ep[1] = [bits(35, 6), bits(45, 5), bits(55, 5)];
            ep[2] = [bits(65, 6), bits(41, 4) | (bit(24) << 4), bits(61, 4) | (bit(14) << 4)];
            ep[3] = [
                bits(71, 6),
                bits(51, 4) | (bit(13) << 4),
                bit(50) | (bit(60) << 1) | (bit(23) << 2) | (bit(33) << 3) | (bit(34) << 4),
            ];
        }
        0x16 => {
            two_part = true; transformed = true; base_prec = 8; d_prec = [5, 6, 5];
            ep[0] = [bits(5, 8), bits(15, 8), bits(25, 8)];
            ep[1] = [bits(35, 5), bits(45, 6), bits(55, 5)];
            ep[2] = [
                bits(65, 5),
                bits(41, 4) | (bit(24) << 4) | (bit(23) << 5),
                bits(61, 4) | (bit(14) << 4),
            ];
            ep[3] = [
                bits(71, 5),
                bits(51, 4) | (bit(40) << 4) | (bit(33) << 5),
                bit(13) | (bit(60) << 1) | (bit(70) << 2) | (bit(76) << 3) | (bit(34) << 4),
            ];
        }
        0x1A => {
            two_part = true; transformed = true; base_prec = 8; d_prec = [5, 5, 6];
            ep[0] = [bits(5, 8), bits(15, 8), bits(25, 8)];
            ep[1] = [bits(35, 5), bits(45, 5), bits(55, 6)];
            ep[2] = [
                bits(65, 5),
                bits(41, 4) | (bit(24) << 4),
                bits(61, 4) | (bit(14) << 4) | (bit(23) << 5),
            ];
            ep[3] = [
                bits(71, 5),
                bits(51, 4) | (bit(40) << 4),
                bit(50) | (bit(13) << 1) | (bit(70) << 2) | (bit(76) << 3) | (bit(34) << 4) | (bit(33) << 5),
            ];
        }
        0x1E => {
            two_part = true; transformed = false; base_prec = 6; d_prec = [6, 6, 6];
            ep[0] = [bits(5, 6), bits(15, 6), bits(25, 6)];
            ep[1] = [bits(35, 6), bits(45, 6), bits(55, 6)];
            ep[2] = [
                bits(65, 6),
                bits(41, 4) | (bit(24) << 4) | (bit(21) << 5),
                bits(61, 4) | (bit(14) << 4) | (bit(22) << 5),
            ];
            ep[3] = [
                bits(71, 6),
                bits(51, 4) | (bit(11) << 4) | (bit(31) << 5),
                bits(12, 2) | (bit(23) << 2) | (bit(32) << 3) | (bit(34) << 4) | (bit(33) << 5),
            ];
        }
        0x03 => {
            two_part = false; transformed = false; base_prec = 10; d_prec = [10, 10, 10];
            ep[0] = [bits(5, 10), bits(15, 10), bits(25, 10)];
            ep[1] = [bits(35, 10), bits(45, 10), bits(55, 10)];
        }
        0x07 => {
            two_part = false; transformed = true; base_prec = 11; d_prec = [9, 9, 9];
            ep[0] = [
                bits(5, 10) | (bit(44) << 10),
                bits(15, 10) | (bit(54) << 10),
                bits(25, 10) | (bit(64) << 10),
            ];
            ep[1] = [bits(35, 9), bits(45, 9), bits(55, 9)];
        }
        0x0B => {
            two_part = false; transformed = true; base_prec = 12; d_prec = [8, 8, 8];
            ep[0] = [
                bits(5, 10) | (bit(44) << 10) | (bit(43) << 11),
                bits(15, 10) | (bit(54) << 10) | (bit(53) << 11),
                bits(25, 10) | (bit(64) << 10) | (bit(63) << 11),
            ];
            ep[1] = [bits(35, 8), bits(45, 8), bits(55, 8)];
        }
        0x0F => {
            two_part = false; transformed = true; base_prec = 16; d_prec = [4, 4, 4];
            ep[0] = [
                bits(5, 10) | (rev6(39) << 10),
                bits(15, 10) | (rev6(49) << 10),
                bits(25, 10) | (rev6(59) << 10),
            ];
            ep[1] = [bits(35, 4), bits(45, 4), bits(55, 4)];
        }
        _ => return (0, 0, 0, 255),
    }

    let sign_extend = |val: i32, nb: u32| -> i32 {
        let shift = 32 - nb;
        (val << shift) >> shift
    };
    if signed {
        for c in 0..3 {
            ep[0][c] = sign_extend(ep[0][c], base_prec);
        }
    }
    if signed || transformed {
        let ep_count = if two_part { 4 } else { 2 };
        for k in 1..ep_count {
            for c in 0..3 {
                ep[k][c] = sign_extend(ep[k][c], d_prec[c]);
            }
        }
    }
    if transformed {
        let mask = (1i32 << base_prec) - 1;
        let ep_count = if two_part { 4 } else { 2 };
        for k in 1..ep_count {
            for c in 0..3 {
                let mut v = (ep[k][c].wrapping_add(ep[0][c])) & mask;
                if signed {
                    v = sign_extend(v, base_prec);
                }
                ep[k][c] = v;
            }
        }
    }

    let texel = ((ly & 3) * 4 + (lx & 3)) as usize;
    let (region, weight) = if two_part {
        let shape = (bits(77, 5) as usize) & 31;
        let fixup = FIXUP2[shape] as usize;
        let mut bit_pos = 82u32;
        let mut idx = 0usize;
        for i in 0..=texel {
            let nb = if i == 0 || i == fixup { 2 } else { 3 };
            if i == texel {
                idx = (bits(bit_pos, nb) as usize) & 7;
            }
            bit_pos += nb;
        }
        let reg = ((PART2[shape] >> texel) & 1) as usize;
        (reg, WEIGHTS3[idx])
    } else {
        let bit_pos = if texel == 0 {
            65u32
        } else {
            65u32 + 3 + (texel as u32 - 1) * 4
        };
        let nb = if texel == 0 { 3 } else { 4 };
        let idx = (bits(bit_pos, nb) as usize) & 15;
        (0usize, WEIGHTS4[idx])
    };

    let unquantize = |mut comp: i32| -> i32 {
        if signed {
            if base_prec >= 16 {
                return comp;
            }
            let neg = comp < 0;
            if neg {
                comp = -comp;
            }
            let unq = if comp == 0 {
                0
            } else if comp >= ((1 << (base_prec - 1)) - 1) {
                0x7FFF
            } else {
                ((comp << 15) + 0x4000) >> (base_prec - 1)
            };
            if neg { -unq } else { unq }
        } else if base_prec >= 15 {
            comp
        } else if comp == 0 {
            0
        } else if comp == ((1 << base_prec) - 1) {
            0xFFFF
        } else {
            ((comp << 16) + 0x8000) >> base_prec
        }
    };

    let finish_to_u8 = |a: i32, b: i32| -> u8 {
        let interp = (a * (64 - weight) + b * weight + 32) >> 6;
        let h_bits: u16 = if signed {
            if interp <= 0 {
                return 0;
            }
            ((interp * 31) >> 5).min(0x7BFF) as u16
        } else {
            ((interp.max(0) * 31) >> 6).min(0x7BFF) as u16
        };
        f16_to_u8(h_bits)
    };

    let base_ep = region * 2;
    let r = finish_to_u8(unquantize(ep[base_ep][0]), unquantize(ep[base_ep + 1][0]));
    let g = finish_to_u8(unquantize(ep[base_ep][1]), unquantize(ep[base_ep + 1][1]));
    let b = finish_to_u8(unquantize(ep[base_ep][2]), unquantize(ep[base_ep + 1][2]));
    (r, g, b, 255)
}

// --- Fase 19: tiling PS5 / GFX10 no-RB+ (fuente autoritativa: libSceAgcDriver via AnyPS5) ---

/// Modo de tile PS5 (`resolveTileMode` en GuestTextureResource.cpp). Los valores crudos
/// `sw_mode` del T# (0x00..0x1b) mapean a esta numeracion; otros crudos son error en el driver.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PsTileMode {
    Linear,
    Standard256B,
    D256B,
    Standard4KB,
    D4KB,
    Standard64KB,
    D64KB,
    S64KBT,
    D64KBT,
    S4KBX,
    D4KBX,
    Z64KBX,
    S64KBX,
    D64KBX,
    R64KBX,
}

/// Familia de direccionamiento PS5 (`TILE_FAMILY` en TextureDetile.comp):
/// 0 lineal, 1 estandar (`standardOffset`), 2 ecuacion XOR de tabla.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PsTileFamily {
    Linear,
    Standard,
    Equation,
}

/// Resuelve `sw_mode` crudo del T# a `PsTileMode` (`resolveTileMode` PS5).
fn resolve_ps_tile_mode(raw: u8) -> Option<PsTileMode> {
    match raw {
        0x00 => Some(PsTileMode::Linear),
        0x01 => Some(PsTileMode::Standard256B),
        0x02 => Some(PsTileMode::D256B),
        0x05 => Some(PsTileMode::Standard4KB),
        0x06 => Some(PsTileMode::D4KB),
        0x09 => Some(PsTileMode::Standard64KB),
        0x0a => Some(PsTileMode::D64KB),
        0x11 => Some(PsTileMode::S64KBT),
        0x12 => Some(PsTileMode::D64KBT),
        0x15 => Some(PsTileMode::S4KBX),
        0x16 => Some(PsTileMode::D4KBX),
        0x18 => Some(PsTileMode::Z64KBX),
        0x19 => Some(PsTileMode::S64KBX),
        0x1a => Some(PsTileMode::D64KBX),
        0x1b => Some(PsTileMode::R64KBX),
        _ => None,
    }
}

/// `XorSwizzleMode` PS5: SW_MODE hardware de los modos XOR (0 si no usan ecuacion de tabla).
fn ps_xor_swizzle_mode(mode: PsTileMode) -> u32 {
    match mode {
        PsTileMode::Z64KBX => 24,
        PsTileMode::S64KBX => 25,
        PsTileMode::D64KBX => 26,
        PsTileMode::R64KBX => 27,
        PsTileMode::S64KBT => 17,
        PsTileMode::D64KBT => 18,
        PsTileMode::S4KBX => 21,
        PsTileMode::D4KBX => 22,
        _ => 0,
    }
}

/// `EquationSwizzleMode` PS5: modo con el que se busca la ecuacion XOR en la tabla.
fn ps_equation_swizzle_mode(mode: PsTileMode) -> u32 {
    match mode {
        PsTileMode::D256B => 2,
        PsTileMode::D4KB => 6,
        PsTileMode::D64KB => 10,
        m => ps_xor_swizzle_mode(m),
    }
}

/// `BlockBytesFor` PS5: tamano de bloque por modo de tile.
fn ps_block_bytes(mode: PsTileMode) -> u32 {
    match mode {
        PsTileMode::Linear => 0,
        PsTileMode::Standard256B | PsTileMode::D256B => 256,
        PsTileMode::Standard4KB | PsTileMode::D4KB | PsTileMode::S4KBX | PsTileMode::D4KBX => 4096,
        _ => 65536,
    }
}

/// Alinea `v` hacia arriba a multiplo de `a` (`AlignUp` PS5).
#[inline]
fn ps_align_up(v: u32, a: u32) -> u32 {
    (v + a - 1) / a * a
}

/// `blockExtent()` de TextureDetile.comp: extension del bloque en elementos por bytes de bloque
/// (coincide exactamente con `kLog2BlockThin256B/4KB/64KB` de TextureTiling.cpp).
fn ps_block_extent(block_bytes: u32, element_bytes: u32) -> (u32, u32) {
    let w = if block_bytes <= 256 {
        if element_bytes <= 2 { 16 } else if element_bytes <= 8 { 8 } else { 4 }
    } else if block_bytes <= 4096 {
        if element_bytes <= 2 { 64 } else if element_bytes <= 8 { 32 } else { 16 }
    } else if element_bytes <= 2 {
        256
    } else if element_bytes <= 8 {
        128
    } else {
        64
    };
    (w, block_bytes / (w * element_bytes))
}

/// `equationBit` de TextureDetile.comp: paridad XOR de los bits de x/y/slice que selecciona
/// la mascara (bits 0-11 = x, 12-23 = y, 24-31 = slice).
#[inline]
fn ps_equation_bit(mask: u32, x: u32, y: u32, slice: u32) -> u32 {
    let selected = (x & (mask & 0xfff))
        ^ ((y << 12) & (mask & 0xfff_000))
        ^ ((slice << 24) & (mask & 0xff00_0000));
    selected.count_ones() & 1
}

/// `equationOffset` de TextureDetile.comp: offset dentro del bloque para la familia ecuacion.
fn ps_equation_offset(eq: &[u32; 16], x: u32, y: u32, slice: u32) -> u32 {
    let mut offset = 0;
    for bit in 0..16u32 {
        offset |= ps_equation_bit(eq[bit as usize], x, y, slice) << bit;
    }
    offset
}

/// `standardOffset` de TextureDetile.comp (familia estandar, por bytes por elemento).
fn ps_standard_offset(element_bytes: u32, x: u32, y: u32) -> u32 {
    match element_bytes {
        1 => ((y << 4) & 0x1f0)
            ^ ((y << 5) & 0x400)
            ^ (x & 0x00f)
            ^ ((x << 5) & 0x200)
            ^ ((x << 6) & 0x800),
        2 => ((y << 4) & 0x070)
            ^ ((y << 5) & 0x100)
            ^ ((y << 6) & 0x400)
            ^ ((x << 1) & 0x00e)
            ^ ((x << 4) & 0x080)
            ^ ((x << 5) & 0x200)
            ^ ((x << 6) & 0x800),
        4 => ((y << 4) & 0x070)
            ^ ((y << 5) & 0x100)
            ^ ((y << 6) & 0x400)
            ^ ((x << 2) & 0x00c)
            ^ ((x << 5) & 0x080)
            ^ ((x << 6) & 0x200)
            ^ ((x << 7) & 0x800),
        8 => ((y << 4) & 0x030)
            ^ ((y << 6) & 0x100)
            ^ ((y << 7) & 0x400)
            ^ ((x << 3) & 0x008)
            ^ ((x << 5) & 0x0c0)
            ^ ((x << 6) & 0x200)
            ^ ((x << 7) & 0x800),
        _ => ((y << 4) & 0x030)
            ^ ((y << 6) & 0x100)
            ^ ((y << 7) & 0x400)
            ^ ((x << 6) & 0x0c0)
            ^ ((x << 7) & 0x200)
            ^ ((x << 8) & 0x800),
    }
}

/// `standard64Extra` de TextureDetile.comp: bits extra del bloque de 64 KiB (familia estandar).
fn ps_standard64_extra(element_bytes: u32, x: u32, y: u32) -> u32 {
    match element_bytes {
        1 => ((x << 7) & 0x2000) ^ ((x << 8) & 0x8000) ^ ((y << 6) & 0x1000) ^ ((y << 7) & 0x4000),
        2 => ((x << 7) & 0x2000) ^ ((x << 8) & 0x8000) ^ ((y << 7) & 0x1000) ^ ((y << 8) & 0x4000),
        4 => ((x << 8) & 0x2000) ^ ((x << 9) & 0x8000) ^ ((y << 7) & 0x1000) ^ ((y << 8) & 0x4000),
        8 => ((x << 8) & 0x2000) ^ ((x << 9) & 0x8000) ^ ((y << 8) & 0x1000) ^ ((y << 9) & 0x4000),
        _ => ((x << 9) & 0x2000) ^ ((x << 10) & 0x8000) ^ ((y << 8) & 0x1000) ^ ((y << 9) & 0x4000),
    }
}

/// Fase 19: transcripcion literal de `kTextureSwizzleEquations` del driver PS5
/// (GPU Navi1x-class, 16 pipes, patrones GFX10 no-RB+). Cada entrada es
/// `(swizzle_mode, element_bytes, [16 mascaras u32])`: la mascara `bits[i]` da los bits de
/// coordenada que se XOR al bit `i` del offset de byte dentro del bloque.
const PS_SWIZZLE_EQUATIONS: &[(u32, u32, [u32; 16])] = &[
    (24, 1, [0x00000001, 0x00001000, 0x00000002, 0x00002000, 0x00000004, 0x00004000, 0x00000008, 0x00010000, 0x08008008, 0x04010010, 0x02020040, 0x01040020, 0x00040000, 0x00000040, 0x00080000, 0x00000080]),
    (24, 2, [0x00000000, 0x00000001, 0x00001000, 0x00000002, 0x00002000, 0x00000004, 0x00004000, 0x00000008, 0x08008008, 0x04010010, 0x02020040, 0x01040020, 0x00010000, 0x00000040, 0x00040000, 0x00000080]),
    (24, 4, [0x00000000, 0x00000000, 0x00000001, 0x00001000, 0x00000002, 0x00002000, 0x00000004, 0x00004000, 0x08008008, 0x04010010, 0x02020040, 0x01040020, 0x00008000, 0x00000010, 0x00040000, 0x00000040]),
    (24, 8, [0x00000000, 0x00000000, 0x00000000, 0x00000001, 0x00001000, 0x00000002, 0x00002000, 0x00000004, 0x08008008, 0x04010010, 0x02020040, 0x01040020, 0x00004000, 0x00000008, 0x00010000, 0x00000040]),
    (24, 16, [0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000001, 0x00001000, 0x00000002, 0x00002000, 0x08008008, 0x04010010, 0x02020040, 0x01040020, 0x00004000, 0x00000004, 0x00008000, 0x00000010]),
    (25, 1, [0x00000001, 0x00000002, 0x00000004, 0x00000008, 0x00001000, 0x00002000, 0x00004000, 0x00008000, 0x08010080, 0x04080010, 0x02020040, 0x01040020, 0x00040000, 0x00000040, 0x00080000, 0x00000080]),
    (25, 2, [0x00000000, 0x00000001, 0x00000002, 0x00000004, 0x00001000, 0x00002000, 0x00004000, 0x00000008, 0x08008080, 0x04040010, 0x02010040, 0x01020020, 0x00020000, 0x00000040, 0x00040000, 0x00000080]),
    (25, 4, [0x00000000, 0x00000000, 0x00000001, 0x00000002, 0x00001000, 0x00002000, 0x00004000, 0x00000004, 0x08008040, 0x04040008, 0x02010020, 0x01020010, 0x00020000, 0x00000020, 0x00040000, 0x00000040]),
    (25, 8, [0x00000000, 0x00000000, 0x00000000, 0x00000001, 0x00001000, 0x00002000, 0x00000002, 0x00000004, 0x08004040, 0x04020008, 0x02008020, 0x01010010, 0x00010000, 0x00000020, 0x00020000, 0x00000040]),
    (25, 16, [0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00001000, 0x00002000, 0x00000001, 0x00000002, 0x08004020, 0x04020004, 0x02008010, 0x01010008, 0x00010000, 0x00000010, 0x00020000, 0x00000020]),
    (26, 1, [0x00000001, 0x00000002, 0x00000004, 0x00002000, 0x00001000, 0x00004000, 0x00000008, 0x00008000, 0x08010080, 0x04080010, 0x02020040, 0x01040020, 0x00040000, 0x00000040, 0x00080000, 0x00000080]),
    (26, 2, [0x00000000, 0x00000001, 0x00000002, 0x00000004, 0x00001000, 0x00002000, 0x00004000, 0x00000008, 0x08008080, 0x04040010, 0x02010040, 0x01020020, 0x00020000, 0x00000040, 0x00040000, 0x00000080]),
    (26, 4, [0x00000000, 0x00000000, 0x00000001, 0x00000002, 0x00001000, 0x00002000, 0x00004000, 0x00000004, 0x08008040, 0x04040008, 0x02010020, 0x01020010, 0x00020000, 0x00000020, 0x00040000, 0x00000040]),
    (26, 8, [0x00000000, 0x00000000, 0x00000000, 0x00000001, 0x00001000, 0x00000002, 0x00000004, 0x00002000, 0x08004040, 0x04020008, 0x02008020, 0x01010010, 0x00010000, 0x00000020, 0x00020000, 0x00000040]),
    (26, 16, [0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000001, 0x00001000, 0x00000002, 0x00002000, 0x08004020, 0x04020004, 0x02008010, 0x01010008, 0x00010000, 0x00000010, 0x00020000, 0x00000020]),
    (27, 1, [0x00000001, 0x00000002, 0x00000004, 0x00002000, 0x00001000, 0x00004000, 0x00000008, 0x00010000, 0x08008008, 0x04010010, 0x02020040, 0x01040020, 0x00040000, 0x00000040, 0x00080000, 0x00000080]),
    (27, 2, [0x00000000, 0x00000001, 0x00000002, 0x00000004, 0x00001000, 0x00002000, 0x00004000, 0x00000008, 0x08008008, 0x04010010, 0x02020040, 0x01040020, 0x00010000, 0x00000040, 0x00040000, 0x00000080]),
    (27, 4, [0x00000000, 0x00000000, 0x00000001, 0x00000002, 0x00001000, 0x00002000, 0x00004000, 0x00000004, 0x08008008, 0x04010010, 0x02020040, 0x01040020, 0x00008000, 0x00000010, 0x00040000, 0x00000040]),
    (27, 8, [0x00000000, 0x00000000, 0x00000000, 0x00000001, 0x00001000, 0x00000002, 0x00000004, 0x00002000, 0x08008008, 0x04010010, 0x02020040, 0x01040020, 0x00004000, 0x00000008, 0x00010000, 0x00000040]),
    (27, 16, [0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000001, 0x00001000, 0x00000002, 0x00002000, 0x08008008, 0x04010010, 0x02020040, 0x01040020, 0x00004000, 0x00000004, 0x00008000, 0x00000010]),
    (2, 1, [0x00000001, 0x00000002, 0x00000004, 0x00002000, 0x00001000, 0x00004000, 0x00000008, 0x00008000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000]),
    (2, 2, [0x00000000, 0x00000001, 0x00000002, 0x00000004, 0x00001000, 0x00002000, 0x00004000, 0x00000008, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000]),
    (2, 4, [0x00000000, 0x00000000, 0x00000001, 0x00000002, 0x00001000, 0x00002000, 0x00004000, 0x00000004, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000]),
    (2, 8, [0x00000000, 0x00000000, 0x00000000, 0x00000001, 0x00001000, 0x00000002, 0x00000004, 0x00002000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000]),
    (2, 16, [0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000001, 0x00001000, 0x00000002, 0x00002000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000]),
    (6, 1, [0x00000001, 0x00000002, 0x00000004, 0x00002000, 0x00001000, 0x00004000, 0x00000008, 0x00008000, 0x00010000, 0x00000010, 0x00020000, 0x00000020, 0x00000000, 0x00000000, 0x00000000, 0x00000000]),
    (6, 2, [0x00000000, 0x00000001, 0x00000002, 0x00000004, 0x00001000, 0x00002000, 0x00004000, 0x00000008, 0x00008000, 0x00000010, 0x00010000, 0x00000020, 0x00000000, 0x00000000, 0x00000000, 0x00000000]),
    (6, 4, [0x00000000, 0x00000000, 0x00000001, 0x00000002, 0x00001000, 0x00002000, 0x00004000, 0x00000004, 0x00008000, 0x00000008, 0x00010000, 0x00000010, 0x00000000, 0x00000000, 0x00000000, 0x00000000]),
    (6, 8, [0x00000000, 0x00000000, 0x00000000, 0x00000001, 0x00001000, 0x00000002, 0x00000004, 0x00002000, 0x00004000, 0x00000008, 0x00008000, 0x00000010, 0x00000000, 0x00000000, 0x00000000, 0x00000000]),
    (6, 16, [0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000001, 0x00001000, 0x00000002, 0x00002000, 0x00004000, 0x00000004, 0x00008000, 0x00000008, 0x00000000, 0x00000000, 0x00000000, 0x00000000]),
    (10, 1, [0x00000001, 0x00000002, 0x00000004, 0x00002000, 0x00001000, 0x00004000, 0x00000008, 0x00008000, 0x00010000, 0x00000010, 0x00020000, 0x00000020, 0x00040000, 0x00000040, 0x00080000, 0x00000080]),
    (10, 2, [0x00000000, 0x00000001, 0x00000002, 0x00000004, 0x00001000, 0x00002000, 0x00004000, 0x00000008, 0x00008000, 0x00000010, 0x00010000, 0x00000020, 0x00020000, 0x00000040, 0x00040000, 0x00000080]),
    (10, 4, [0x00000000, 0x00000000, 0x00000001, 0x00000002, 0x00001000, 0x00002000, 0x00004000, 0x00000004, 0x00008000, 0x00000008, 0x00010000, 0x00000010, 0x00020000, 0x00000020, 0x00040000, 0x00000040]),
    (10, 8, [0x00000000, 0x00000000, 0x00000000, 0x00000001, 0x00001000, 0x00000002, 0x00000004, 0x00002000, 0x00004000, 0x00000008, 0x00008000, 0x00000010, 0x00010000, 0x00000020, 0x00020000, 0x00000040]),
    (10, 16, [0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000001, 0x00001000, 0x00000002, 0x00002000, 0x00004000, 0x00000004, 0x00008000, 0x00000008, 0x00010000, 0x00000010, 0x00020000, 0x00000020]),
    (17, 1, [0x00000001, 0x00000002, 0x00000004, 0x00000008, 0x00001000, 0x00002000, 0x00004000, 0x00008000, 0x00010080, 0x00080010, 0x00020040, 0x00040020, 0x00040000, 0x00000040, 0x00080000, 0x00000080]),
    (17, 2, [0x00000000, 0x00000001, 0x00000002, 0x00000004, 0x00001000, 0x00002000, 0x00004000, 0x00000008, 0x00008080, 0x00040010, 0x00010040, 0x00020020, 0x00020000, 0x00000040, 0x00040000, 0x00000080]),
    (17, 4, [0x00000000, 0x00000000, 0x00000001, 0x00000002, 0x00001000, 0x00002000, 0x00004000, 0x00000004, 0x00008040, 0x00040008, 0x00010020, 0x00020010, 0x00020000, 0x00000020, 0x00040000, 0x00000040]),
    (17, 8, [0x00000000, 0x00000000, 0x00000000, 0x00000001, 0x00001000, 0x00002000, 0x00000002, 0x00000004, 0x00004040, 0x00020008, 0x00008020, 0x00010010, 0x00010000, 0x00000020, 0x00020000, 0x00000040]),
    (17, 16, [0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00001000, 0x00002000, 0x00000001, 0x00000002, 0x00004020, 0x00020004, 0x00008010, 0x00010008, 0x00010000, 0x00000010, 0x00020000, 0x00000020]),
    (18, 1, [0x00000001, 0x00000002, 0x00000004, 0x00002000, 0x00001000, 0x00004000, 0x00000008, 0x00008000, 0x00010080, 0x00080010, 0x00020040, 0x00040020, 0x00040000, 0x00000040, 0x00080000, 0x00000080]),
    (18, 2, [0x00000000, 0x00000001, 0x00000002, 0x00000004, 0x00001000, 0x00002000, 0x00004000, 0x00000008, 0x00008080, 0x00040010, 0x00010040, 0x00020020, 0x00020000, 0x00000040, 0x00040000, 0x00000080]),
    (18, 4, [0x00000000, 0x00000000, 0x00000001, 0x00000002, 0x00001000, 0x00002000, 0x00004000, 0x00000004, 0x00008040, 0x00040008, 0x00010020, 0x00020010, 0x00020000, 0x00000020, 0x00040000, 0x00000040]),
    (18, 8, [0x00000000, 0x00000000, 0x00000000, 0x00000001, 0x00001000, 0x00000002, 0x00000004, 0x00002000, 0x00004040, 0x00020008, 0x00008020, 0x00010010, 0x00010000, 0x00000020, 0x00020000, 0x00000040]),
    (18, 16, [0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000001, 0x00001000, 0x00000002, 0x00002000, 0x00004020, 0x00020004, 0x00008010, 0x00010008, 0x00010000, 0x00000010, 0x00020000, 0x00000020]),
    (21, 1, [0x00000001, 0x00000002, 0x00000004, 0x00000008, 0x00001000, 0x00002000, 0x00004000, 0x00008000, 0x08010080, 0x04080010, 0x02020040, 0x01040020, 0x00000000, 0x00000000, 0x00000000, 0x00000000]),
    (21, 2, [0x00000000, 0x00000001, 0x00000002, 0x00000004, 0x00001000, 0x00002000, 0x00004000, 0x00000008, 0x08008080, 0x04040010, 0x02010040, 0x01020020, 0x00000000, 0x00000000, 0x00000000, 0x00000000]),
    (21, 4, [0x00000000, 0x00000000, 0x00000001, 0x00000002, 0x00001000, 0x00002000, 0x00004000, 0x00000004, 0x08008040, 0x04040008, 0x02010020, 0x01020010, 0x00000000, 0x00000000, 0x00000000, 0x00000000]),
    (21, 8, [0x00000000, 0x00000000, 0x00000000, 0x00000001, 0x00001000, 0x00002000, 0x00000002, 0x00000004, 0x08004040, 0x04020008, 0x02008020, 0x01010010, 0x00000000, 0x00000000, 0x00000000, 0x00000000]),
    (21, 16, [0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00001000, 0x00002000, 0x00000001, 0x00000002, 0x08004020, 0x04020004, 0x02008010, 0x01010008, 0x00000000, 0x00000000, 0x00000000, 0x00000000]),
    (22, 1, [0x00000001, 0x00000002, 0x00000004, 0x00002000, 0x00001000, 0x00004000, 0x00000008, 0x00008000, 0x08010080, 0x04080010, 0x02020040, 0x01040020, 0x00000000, 0x00000000, 0x00000000, 0x00000000]),
    (22, 2, [0x00000000, 0x00000001, 0x00000002, 0x00000004, 0x00001000, 0x00002000, 0x00004000, 0x00000008, 0x08008080, 0x04040010, 0x02010040, 0x01020020, 0x00000000, 0x00000000, 0x00000000, 0x00000000]),
    (22, 4, [0x00000000, 0x00000000, 0x00000001, 0x00000002, 0x00001000, 0x00002000, 0x00004000, 0x00000004, 0x08008040, 0x04040008, 0x02010020, 0x01020010, 0x00000000, 0x00000000, 0x00000000, 0x00000000]),
    (22, 8, [0x00000000, 0x00000000, 0x00000000, 0x00000001, 0x00001000, 0x00000002, 0x00000004, 0x00002000, 0x08004040, 0x04020008, 0x02008020, 0x01010010, 0x00000000, 0x00000000, 0x00000000, 0x00000000]),
    (22, 16, [0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000001, 0x00001000, 0x00000002, 0x00002000, 0x08004020, 0x04020004, 0x02008010, 0x01010008, 0x00000000, 0x00000000, 0x00000000, 0x00000000]),
    // Thick 3D (SW_4KB_S / SW_64KB_S / SW_4KB_S_X / SW_64KB_S_X / SW_64KB_D_X), clave 0x100|SW_MODE.
    (0x105, 1, [0x00000001, 0x00000002, 0x01000000, 0x00001000, 0x02000000, 0x00002000, 0x00000004, 0x04000000, 0x00004000, 0x00000008, 0x08000000, 0x00008000, 0x00000000, 0x00000000, 0x00000000, 0x00000000]),
    (0x105, 2, [0x00000000, 0x00000001, 0x01000000, 0x00001000, 0x02000000, 0x00002000, 0x00000002, 0x04000000, 0x00004000, 0x00000004, 0x08000000, 0x00008000, 0x00000000, 0x00000000, 0x00000000, 0x00000000]),
    (0x105, 4, [0x00000000, 0x00000000, 0x00000001, 0x00001000, 0x01000000, 0x00002000, 0x00000002, 0x02000000, 0x00004000, 0x00000004, 0x04000000, 0x00008000, 0x00000000, 0x00000000, 0x00000000, 0x00000000]),
    (0x105, 8, [0x00000000, 0x00000000, 0x00000000, 0x00000001, 0x01000000, 0x00001000, 0x00000002, 0x02000000, 0x00002000, 0x00000004, 0x04000000, 0x00004000, 0x00000000, 0x00000000, 0x00000000, 0x00000000]),
    (0x105, 16, [0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x01000000, 0x00001000, 0x00000001, 0x02000000, 0x00002000, 0x00000002, 0x04000000, 0x00004000, 0x00000000, 0x00000000, 0x00000000, 0x00000000]),
    (0x109, 1, [0x00000001, 0x00000002, 0x01000000, 0x00001000, 0x02000000, 0x00002000, 0x00000004, 0x04000000, 0x00004000, 0x00000008, 0x08000000, 0x00008000, 0x00000010, 0x10000000, 0x00010000, 0x00000020]),
    (0x109, 2, [0x00000000, 0x00000001, 0x01000000, 0x00001000, 0x02000000, 0x00002000, 0x00000002, 0x04000000, 0x00004000, 0x00000004, 0x08000000, 0x00008000, 0x00000008, 0x10000000, 0x00010000, 0x00000010]),
    (0x109, 4, [0x00000000, 0x00000000, 0x00000001, 0x00001000, 0x01000000, 0x00002000, 0x00000002, 0x02000000, 0x00004000, 0x00000004, 0x04000000, 0x00008000, 0x00000008, 0x08000000, 0x00010000, 0x00000010]),
    (0x109, 8, [0x00000000, 0x00000000, 0x00000000, 0x00000001, 0x01000000, 0x00001000, 0x00000002, 0x02000000, 0x00002000, 0x00000004, 0x04000000, 0x00004000, 0x00000008, 0x08000000, 0x00008000, 0x00000010]),
    (0x109, 16, [0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x01000000, 0x00001000, 0x00000001, 0x02000000, 0x00002000, 0x00000002, 0x04000000, 0x00004000, 0x00000004, 0x08000000, 0x00008000, 0x00000008]),
    (0x115, 1, [0x00000001, 0x00000002, 0x01000000, 0x00001000, 0x02000000, 0x00002000, 0x00000004, 0x04000000, 0x40004040, 0x20020008, 0x08010020, 0x10008010, 0x00000000, 0x00000000, 0x00000000, 0x00000000]),
    (0x115, 2, [0x00000000, 0x00000001, 0x01000000, 0x00001000, 0x02000000, 0x00002000, 0x00000002, 0x04000000, 0x40004020, 0x20020004, 0x08010010, 0x10008008, 0x00000000, 0x00000000, 0x00000000, 0x00000000]),
    (0x115, 4, [0x00000000, 0x00000000, 0x00000001, 0x00001000, 0x01000000, 0x00002000, 0x00000002, 0x02000000, 0x20004020, 0x10020004, 0x04010010, 0x08008008, 0x00000000, 0x00000000, 0x00000000, 0x00000000]),
    (0x115, 8, [0x00000000, 0x00000000, 0x00000000, 0x00000001, 0x01000000, 0x00001000, 0x00000002, 0x02000000, 0x20002020, 0x10010004, 0x04008010, 0x08004008, 0x00000000, 0x00000000, 0x00000000, 0x00000000]),
    (0x115, 16, [0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x01000000, 0x00001000, 0x00000001, 0x02000000, 0x20002010, 0x10010002, 0x04008008, 0x08004004, 0x00000000, 0x00000000, 0x00000000, 0x00000000]),
    (0x119, 1, [0x00000001, 0x00000002, 0x01000000, 0x00001000, 0x02000000, 0x00002000, 0x00000004, 0x04000000, 0x40004040, 0x20020008, 0x08010020, 0x10008010, 0x00000010, 0x10000000, 0x00010000, 0x00000020]),
    (0x119, 2, [0x00000000, 0x00000001, 0x01000000, 0x00001000, 0x02000000, 0x00002000, 0x00000002, 0x04000000, 0x40004020, 0x20020004, 0x08010010, 0x10008008, 0x00000008, 0x10000000, 0x00010000, 0x00000010]),
    (0x119, 4, [0x00000000, 0x00000000, 0x00000001, 0x00001000, 0x01000000, 0x00002000, 0x00000002, 0x02000000, 0x20004020, 0x10020004, 0x04010010, 0x08008008, 0x00000008, 0x08000000, 0x00010000, 0x00000010]),
    (0x119, 8, [0x00000000, 0x00000000, 0x00000000, 0x00000001, 0x01000000, 0x00001000, 0x00000002, 0x02000000, 0x20002020, 0x10010004, 0x04008010, 0x08004008, 0x00000008, 0x08000000, 0x00008000, 0x00000010]),
    (0x119, 16, [0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x01000000, 0x00001000, 0x00000001, 0x02000000, 0x20002010, 0x10010002, 0x04008008, 0x08004004, 0x00000004, 0x08000000, 0x00008000, 0x00000008]),
    (0x11a, 1, [0x00000001, 0x00000002, 0x01000000, 0x00001000, 0x00002000, 0x02000000, 0x00000004, 0x04000000, 0x00008008, 0x00010010, 0x00024040, 0x00040020, 0x08000000, 0x00008000, 0x00000010, 0x10000000]),
    (0x11a, 2, [0x00000000, 0x00000001, 0x01000000, 0x00001000, 0x00000002, 0x02000000, 0x00002000, 0x04000000, 0x00008008, 0x00010010, 0x08020040, 0x00044020, 0x00000004, 0x10000000, 0x00008000, 0x00000010]),
    (0x11a, 4, [0x00000000, 0x00000000, 0x00000001, 0x00001000, 0x00000002, 0x01000000, 0x00002000, 0x02000000, 0x00008008, 0x00010010, 0x04020040, 0x00044020, 0x00000004, 0x08000000, 0x00008000, 0x00000010]),
    (0x11a, 8, [0x00000000, 0x00000000, 0x00000000, 0x00000001, 0x00001000, 0x01000000, 0x00000002, 0x02000000, 0x00008008, 0x00010010, 0x04020040, 0x00042020, 0x00000004, 0x08000000, 0x00004000, 0x00000008]),
    (0x11a, 16, [0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000001, 0x01000000, 0x00001000, 0x02000000, 0x00008008, 0x00010012, 0x04020040, 0x00042020, 0x00000004, 0x08000000, 0x00004000, 0x00000008]),
];

/// `FindTextureSwizzleEquation` PS5: coincidencia exacta `(swizzle_mode, element_bytes)`.
fn find_ps_swizzle_equation(swizzle_mode: u32, element_bytes: u32) -> Option<&'static [u32; 16]> {
    PS_SWIZZLE_EQUATIONS
        .iter()
        .find(|e| e.0 == swizzle_mode && e.1 == element_bytes)
        .map(|e| &e.2)
}

/// Geometria de detiling PS5 para un T# de un solo nivel (en vivo `dw5=0x00700000`, maxMip=0).
///
/// Reproduce `ComputeMipLayout` + `locate()` de TextureDetile.comp para 2D: pitch lineal,
/// bloques por fila, `pipeBankXor` (bits bajos de la base en modos XOR,
/// `normalizedDescriptorBaseAddress`) y el offset tiled de cada elemento. Para BCn el
/// "elemento" es el bloque 4x4 y `element_bytes` son los bytes del bloque (como el driver).
#[derive(Debug, Clone, Copy)]
struct PsDetileGeom {
    family: PsTileFamily,
    element_bytes: u32,
    block_bytes: u32,
    block_w: u32,
    block_h: u32,
    padded_w: u32,
    padded_h: u32,
    blocks_per_row: u32,
    pitch_bytes: u32,
    pipe_bank_xor: u32,
    /// Base normalizada (sin los bits XOR); direccion real de lectura del surface tiled.
    norm_base: u64,
    eq: Option<[u32; 16]>,
}

impl PsDetileGeom {
    /// Construye la geometria PS5; `width_elems`/`height_elems` en elementos (texeles o bloques BCn).
    fn new(
        base_addr: u64,
        width_elems: u32,
        height_elems: u32,
        element_bytes: u32,
        sw_mode: u8,
    ) -> Option<Self> {
        if !element_bytes.is_power_of_two() || element_bytes > 16 || element_bytes == 0 {
            return None;
        }
        let mode = resolve_ps_tile_mode(sw_mode)?;
        // pipeBankXor: en modos XOR los bits bajos de la base se aplican como XOR dentro del
        // bloque y la lectura parte de la base normalizada (sin esos bits).
        let (norm_base, pipe_bank_xor) = if ps_xor_swizzle_mode(mode) != 0 {
            let mask: u64 = if matches!(mode, PsTileMode::S4KBX | PsTileMode::D4KBX) {
                0xfff
            } else {
                0xffff
            };
            let xor_bytes = (base_addr & mask) as u32;
            (base_addr - u64::from(xor_bytes), xor_bytes)
        } else {
            (base_addr, 0)
        };
        if mode == PsTileMode::Linear {
            // FillLinearMipLayout (linearPitch=0): pitch = AlignUp(width, 256/bpe) * bpe.
            let block_w = (256 / element_bytes).max(1);
            let padded_w = ps_align_up(width_elems.max(1), block_w);
            let pitch_bytes = padded_w * element_bytes;
            return Some(Self {
                family: PsTileFamily::Linear,
                element_bytes,
                block_bytes: 0,
                block_w: 0,
                block_h: 0,
                padded_w,
                padded_h: height_elems.max(1),
                blocks_per_row: 0,
                pitch_bytes,
                pipe_bank_xor: 0,
                norm_base,
                eq: None,
            });
        }
        let block_bytes = ps_block_bytes(mode);
        let (block_w, block_h) = ps_block_extent(block_bytes, element_bytes);
        let padded_w = ps_align_up(width_elems.max(1), block_w);
        let padded_h = ps_align_up(height_elems.max(1), block_h);
        let blocks_per_row = padded_w / block_w;
        let pitch_bytes = padded_w * element_bytes;
        let eq_mode = ps_equation_swizzle_mode(mode);
        let (family, eq) = if eq_mode != 0 {
            (
                PsTileFamily::Equation,
                Some(*find_ps_swizzle_equation(eq_mode, element_bytes)?),
            )
        } else {
            (PsTileFamily::Standard, None)
        };
        Some(Self {
            family,
            element_bytes,
            block_bytes,
            block_w,
            block_h,
            padded_w,
            padded_h,
            blocks_per_row,
            pitch_bytes,
            pipe_bank_xor,
            norm_base,
            eq,
        })
    }

    /// Tamano total del nivel (tiled: `padded_w*padded_h*bpe`; lineal: `pitch*height`).
    fn total_bytes(&self) -> u64 {
        if self.family == PsTileFamily::Linear {
            u64::from(self.pitch_bytes) * u64::from(self.padded_h)
        } else {
            u64::from(self.padded_w) * u64::from(self.padded_h) * u64::from(self.element_bytes)
        }
    }

    /// `locate()` de TextureDetile.comp (detile, slice 0, sin mip tail): offset de lectura
    /// del elemento `(x, y)` medido desde `norm_base`.
    fn tiled_offset(&self, x: u32, y: u32) -> usize {
        if self.family == PsTileFamily::Linear {
            return (y * self.pitch_bytes + x * self.element_bytes) as usize;
        }
        let block_x = x / self.block_w;
        let block_y = y / self.block_h;
        let block_index = block_y * self.blocks_per_row + block_x;
        let inside = match self.family {
            PsTileFamily::Equation => {
                let eq = self.eq.expect("familia ecuacion requiere tabla XOR");
                ps_equation_offset(&eq, x, y, 0) ^ self.pipe_bank_xor
            }
            PsTileFamily::Standard => {
                let mut off = ps_standard_offset(self.element_bytes, x, y);
                if self.block_bytes > 4096 {
                    off ^= ps_standard64_extra(self.element_bytes, x, y);
                }
                off & (self.block_bytes - 1)
            }
            PsTileFamily::Linear => unreachable!("lineal manejado arriba"),
        };
        (u64::from(block_index) * u64::from(self.block_bytes) + u64::from(inside)) as usize
    }
}

impl Rdna2ImageDesc {
    /// Decodifica 8 dwords como descriptor `T#` RDNA2. Valida `type` en `8..=14` (`resolveDimension`
    /// PS5: 1D/2D/3D/Cube/1DArray/2DArray/2DMsaa) y dimensiones acotadas (`1..=16384`).
    pub fn decode(dw: [u32; 8]) -> Option<Self> {
        let img_type = ((dw[3] >> 28) & 0xF) as u8;
        if !(8..=14).contains(&img_type) {
            return None;
        }
        let base_lo = u64::from(dw[0]);
        let base_hi = u64::from(dw[1] & 0x00FF);
        let base_addr = (base_hi << 40) | (base_lo << 8);
        if base_addr < 0x10000 || base_addr >= 0x0000_8000_0000_0000 {
            return None;
        }
        let width = (((dw[2] & 0x0FFF) << 2) | ((dw[1] >> 30) & 0x3)) + 1;
        let height = ((dw[2] >> 14) & 0x3FFF) + 1;
        let depth = (dw[4] & 0x1FFF) + 1;
        let format = ((dw[1] >> 20) & 0x1FF) as u16;
        if width == 0 || height == 0 || width > 16384 || height > 16384 || format == 0 {
            return None;
        }
        Some(Self {
            base_addr,
            width,
            height,
            depth,
            format,
            img_type,
            sw_mode: ((dw[3] >> 20) & 0x1F) as u8,
            base_level: ((dw[3] >> 12) & 0xF) as u8,
            last_level: ((dw[3] >> 16) & 0xF) as u8,
            raw: dw,
        })
    }

    /// Fase 19: identifica formatos comprimidos BCn con la numeracion PS5 (`kFormatLookup`):
    /// BC1 `0xA9/0xAA`, BC2 `0xAB/0xAC`, BC3 `0xAD/0xAE`, BC4 `0xAF/0xB0`,
    /// BC5 `0xB1/0xB2`, BC6H `0xB3/0xB4`, BC7 `0xB5/0xB6` (pares UNORM/SRGB o UFLOAT/SFLOAT).
    #[inline]
    fn bc_format(&self) -> Option<BcFormat> {
        match self.format {
            0xA9 | 0xAA => Some(BcFormat::Bc1),
            0xAB | 0xAC => Some(BcFormat::Bc2),
            0xAD | 0xAE => Some(BcFormat::Bc3),
            0xAF | 0xB0 => Some(BcFormat::Bc4),
            0xB1 | 0xB2 => Some(BcFormat::Bc5),
            0xB3 | 0xB4 => Some(BcFormat::Bc6H),
            0xB5 | 0xB6 => Some(BcFormat::Bc7),
            _ => None,
        }
    }

    /// Bytes por texel (o por bloque BCn) segun `kFormatLookup` PS5 (`kMaxGuestFormat=182`).
    #[inline]
    pub fn bytes_per_pixel(&self) -> u8 {
        if let Some(bc) = self.bc_format() {
            return bc.block_bytes() as u8;
        }
        match self.format {
            // R8 (1..6) / R8_SRGB (128) / R4G4 (137)
            0x01..=0x06 | 0x80 | 0x89 => 1,
            // R16 (7..13) / R8G8 (14..19) / R8G8_SRGB (129) / R5G6B5..B4G4R4A4 (133..136)
            0x07..=0x13 | 0x81 | 0x85..=0x88 => 2,
            // R32 (20..22) / R16G16 (23..29) / B10G11R11F (36) / A2B10G10R10 (50..55)
            // / RGBA8 (56..61) / RGBA8_SRGB (130) / E5B9G9R9 (132) / D24S8 (141)
            0x14..=0x1D | 0x24 | 0x32..=0x3D | 0x82 | 0x84 | 0x8D => 4,
            // R32G32 (62..64) / R16G16B16A16 (65..71)
            0x3E..=0x47 => 8,
            // R32G32B32 (72..74)
            0x48..=0x4A => 12,
            // R32G32B32A32 (75..77)
            0x4B..=0x4D => 16,
            _ => 4,
        }
    }

    /// Fase 27: calcula el desplazamiento en bytes hasta `mip 0` para texturas GFX10/PS5 con
    /// cadena de mipmaps (`max_mip = dw5[7:4] > 0`), donde el almacenamiento en memoria coloca
    /// `mip_tail .. mip1` delante de `mip 0` en bloques de `geom.block_bytes`.
    fn mip0_byte_offset(&self, geom: &PsDetileGeom) -> u64 {
        if geom.family == PsTileFamily::Linear || geom.block_bytes == 0 {
            return 0;
        }
        let max_mip = ((self.raw[5] >> 4) & 0xF) as u32;
        if max_mip == 0 {
            return 0;
        }
        let is_bc = self.bc_format().is_some();
        let mut prefix_blocks: u64 = 0;
        let mut has_tail = false;
        for m in 1..=max_mip {
            let mw = (self.width >> m).max(1);
            let mh = (self.height >> m).max(1);
            let (mwe, mhe) = if is_bc {
                (mw.div_ceil(4).max(1), mh.div_ceil(4).max(1))
            } else {
                (mw, mh)
            };
            if mwe < geom.block_w || mhe < geom.block_h {
                has_tail = true;
                break;
            }
            let tc = u64::from(mwe.div_ceil(geom.block_w));
            let tr = u64::from(mhe.div_ceil(geom.block_h));
            prefix_blocks = prefix_blocks.saturating_add(tc.saturating_mul(tr));
        }
        if has_tail {
            prefix_blocks = prefix_blocks.saturating_add(1);
        }
        prefix_blocks.saturating_mul(u64::from(geom.block_bytes))
    }

    /// Fase 28: linealiza los bloques 4x4 de una textura BCn (`BC1..BC7`/`BC6H`) reutilizando
    /// `PsDetileGeom` y `mip0_byte_offset` sin decodificar en CPU, para subida nativa Vulkan.
    pub fn detile_bcn_blocks(&self, dst_blocks: &mut [u8]) -> Option<DetiledBcnInfo> {
        let bc = self.bc_format()?;
        if self.width < 4 || self.height < 4 {
            return None;
        }
        let blk_bytes = bc.block_bytes();
        let blocks_w = self.width.div_ceil(4).max(1);
        let blocks_h = self.height.div_ceil(4).max(1);
        let needed_dst = (blocks_w as usize)
            .checked_mul(blocks_h as usize)?
            .checked_mul(blk_bytes)?;
        if dst_blocks.len() < needed_dst {
            return None;
        }
        let geom = PsDetileGeom::new(
            self.base_addr,
            blocks_w,
            blocks_h,
            blk_bytes as u32,
            self.sw_mode,
        )?;
        let src_bytes = usize::try_from(geom.total_bytes()).ok()?;
        let check_bytes = src_bytes.min(64 * 1024 * 1024);
        if check_bytes < blk_bytes {
            return None;
        }
        let mip0_off = self.mip0_byte_offset(&geom);
        let mip0_base = geom.norm_base.wrapping_add(mip0_off);
        let read_base = if mip0_off > 0 && ensure_guest_range_readable(mip0_base, check_bytes) {
            mip0_base
        } else if ensure_guest_range_readable(geom.norm_base, check_bytes) {
            geom.norm_base
        } else {
            return None;
        };
        let src_slice = unsafe {
            std::slice::from_raw_parts(read_base as usize as *const u8, check_bytes)
        };
        let dst_sel = (self.raw[3] & 0x0FFF) as u16;
        let mut fnv64: u64 = 0xcbf2_9ce4_8422_2325;
        let mut has_nonzero = false;
        let row_stride = (blocks_w as usize) * blk_bytes;
        for by in 0..blocks_h {
            let row_off = (by as usize) * row_stride;
            for bx in 0..blocks_w {
                let src_off = geom.tiled_offset(bx, by);
                let dst_off = row_off + (bx as usize) * blk_bytes;
                if src_off + blk_bytes <= check_bytes {
                    let blk = &src_slice[src_off..src_off + blk_bytes];
                    dst_blocks[dst_off..dst_off + blk_bytes].copy_from_slice(blk);
                    if !has_nonzero && blk.iter().any(|&b| b != 0) {
                        has_nonzero = true;
                    }
                    if ((bx ^ by) & 7) == 0 {
                        let w0 = u64::from_le_bytes([blk[0], blk[1], blk[2], blk[3], blk[4], blk[5], blk[6], blk[7]]);
                        fnv64 ^= w0;
                        fnv64 = fnv64.wrapping_mul(0x0000_0100_0000_01b3);
                    }
                } else {
                    dst_blocks[dst_off..dst_off + blk_bytes].fill(0);
                }
            }
        }
        Some(DetiledBcnInfo {
            base_addr: self.base_addr,
            width: self.width,
            height: self.height,
            blocks_w,
            blocks_h,
            block_bytes: blk_bytes as u8,
            format: self.format,
            sw_mode: self.sw_mode,
            dst_sel,
            has_nonzero_blocks: has_nonzero,
            fnv64,
        })
    }

    /// Lee y decodifica de forma segura la textura `T#` desde memoria invitada a un buffer
    /// RGBA8 (`dst_w * dst_h * 4` bytes) con decodificación `BCn`, swizzle `DST_SEL` RDNA2,
    /// formatos HDR (`RGBA16F`/`RG16F`/`R11G11B10F`/`R16F`/`R32F`), detiling y hash FNV-64.
    ///
    /// Valida el rango de memoria antes de leer y devuelve `None` si la direccion no es legible.
    pub fn decode_to_rgba8(
        &self,
        dst_rgba: &mut [u8],
        dst_w: u32,
        dst_h: u32,
    ) -> Option<DecodedTSharpInfo> {
        if dst_w == 0 || dst_h == 0 || self.width == 0 || self.height == 0 {
            return None;
        }
        let needed_dst = (dst_w as usize).checked_mul(dst_h as usize)?.checked_mul(4)?;
        if dst_rgba.len() < needed_dst {
            return None;
        }

        let dst_sel = (self.raw[3] & 0x0FFF) as u16;
        let mut fnv64: u64 = 0xcbf2_9ce4_8422_2325;
        let mut has_nonzero = false;

        // Ruta 1 (Fase 18/19): texturas comprimidas por bloques 4x4 (`BCn`). El "elemento" PS5
        // es el bloque 4x4 (`element_bytes` = bytes del bloque) y `PsDetileGeom` aplica el tiling
        // real de PS5 (pitch lineal, bloques por fila, familia estandar/XOR y `pipeBankXor`).
        if let Some(bc) = self.bc_format() {
            let blk_bytes = bc.block_bytes();
            let blocks_w = self.width.div_ceil(4).max(1);
            let blocks_h = self.height.div_ceil(4).max(1);
            let geom = PsDetileGeom::new(
                self.base_addr,
                blocks_w,
                blocks_h,
                blk_bytes as u32,
                self.sw_mode,
            )?;
            let src_bytes = usize::try_from(geom.total_bytes()).ok()?;
            let check_bytes = src_bytes.min(64 * 1024 * 1024);
            let mip0_off = self.mip0_byte_offset(&geom);
            let mip0_base = geom.norm_base.wrapping_add(mip0_off);
            let read_base = if mip0_off > 0 && ensure_guest_range_readable(mip0_base, check_bytes) {
                mip0_base
            } else if ensure_guest_range_readable(geom.norm_base, check_bytes) {
                geom.norm_base
            } else {
                return None;
            };
            if check_bytes < blk_bytes {
                return None;
            }
            let src_slice = unsafe {
                std::slice::from_raw_parts(read_base as usize as *const u8, check_bytes)
            };
            let one_to_one = dst_w == self.width && dst_h == self.height;
            for dy in 0..dst_h {
                let sy = if one_to_one {
                    dy
                } else {
                    ((u64::from(dy) * u64::from(self.height)) / u64::from(dst_h)) as u32
                };
                let by = sy >> 2;
                let ly = sy & 3;
                for dx in 0..dst_w {
                    let sx = if one_to_one {
                        dx
                    } else {
                        ((u64::from(dx) * u64::from(self.width)) / u64::from(dst_w)) as u32
                    };
                    let bx = sx >> 2;
                    let lx = sx & 3;
                    let off = geom.tiled_offset(bx, by);
                    let raw_rgba = if off + blk_bytes <= src_slice.len() {
                        let blk = &src_slice[off..off + blk_bytes];
                        match bc {
                            BcFormat::Bc1 => decode_bc1_texel(blk, lx, ly),
                            BcFormat::Bc2 => {
                                // BC2: alfa explicito de 4 bits por texel (8 B) + bloque BC1.
                                let a_bits = u32::from_le_bytes([blk[0], blk[1], blk[2], blk[3]]);
                                let nib = (a_bits >> (((ly & 3) * 4 + (lx & 3)) * 4)) & 0xF;
                                let (r, g, b, _) = decode_bc1_texel(&blk[8..16], lx, ly);
                                (r, g, b, (nib * 17) as u8)
                            }
                            BcFormat::Bc3 => {
                                let a = decode_bc4_channel(&blk[0..8], lx, ly);
                                let (r, g, b, _) = decode_bc1_texel(&blk[8..16], lx, ly);
                                (r, g, b, a)
                            }
                            BcFormat::Bc4 => {
                                let r = decode_bc4_channel(blk, lx, ly);
                                (r, 0, 0, 255)
                            }
                            BcFormat::Bc5 => {
                                let r = decode_bc4_channel(&blk[0..8], lx, ly);
                                let g = decode_bc4_channel(&blk[8..16], lx, ly);
                                (r, g, 0, 255)
                            }
                            // Fase 26: decodificacion real de BC6H HDR (`0xB3` UF16 / `0xB4` SF16).
                            BcFormat::Bc6H => decode_bc6h_texel(blk, lx, ly, self.format == 0xB4),
                            BcFormat::Bc7 => decode_bc7_texel(blk, lx, ly),
                        }
                    } else {
                        (0, 0, 0, 255)
                    };
                    let (r, g, b, a) = apply_rdna2_dst_sel(raw_rgba, dst_sel);
                    if (r | g | b) != 0 {
                        has_nonzero = true;
                    }
                    let dst_off = ((dy as usize) * (dst_w as usize) + (dx as usize)) * 4;
                    dst_rgba[dst_off] = r;
                    dst_rgba[dst_off + 1] = g;
                    dst_rgba[dst_off + 2] = b;
                    // Fase 27: preservar el canal alfa real en BC1/BC2/BC3/BC7 (los atlas UI usan
                    // RGB blanco con alpha=0 como color-bleed para filtrado bilineal sin halo).
                    let preserve_alpha = matches!(bc, BcFormat::Bc1 | BcFormat::Bc2 | BcFormat::Bc3 | BcFormat::Bc7);
                    dst_rgba[dst_off + 3] = if !preserve_alpha && a == 0 && (r | g | b) != 0 { 255 } else { a };
                    if ((dx ^ dy) & 7) == 0 {
                        let px = u32::from_le_bytes([r, g, b, a]);
                        fnv64 ^= u64::from(px);
                        fnv64 = fnv64.wrapping_mul(0x0000_0100_0000_01b3);
                    }
                }
            }
            return Some(DecodedTSharpInfo {
                base_addr: self.base_addr,
                src_width: self.width,
                src_height: self.height,
                dst_width: dst_w,
                dst_height: dst_h,
                format: self.format,
                sw_mode: self.sw_mode,
                bytes_per_pixel: blk_bytes as u8,
                has_nonzero_pixels: has_nonzero,
                fnv64,
            });
        }

        // Ruta 2 (Fase 19): formatos sin comprimir GFX10.3 con detiling PS5 real (pitch lineal
        // PS5 `AlignUp(w, 256/bpe)*bpe`, bloques estandar/XOR y `pipeBankXor`).
        let bpp = u32::from(self.bytes_per_pixel());
        let geom = PsDetileGeom::new(self.base_addr, self.width, self.height, bpp, self.sw_mode)?;
        let src_bytes = usize::try_from(geom.total_bytes()).ok()?;
        // Acotar la lectura a 64 MiB para evitar lecturas descontroladas en descriptores corruptos.
        let check_bytes = src_bytes.min(64 * 1024 * 1024);
        if check_bytes == 0 {
            return None;
        }
        let mip0_off = self.mip0_byte_offset(&geom);
        let mip0_base = geom.norm_base.wrapping_add(mip0_off);
        let read_base = if mip0_off > 0 && ensure_guest_range_readable(mip0_base, check_bytes) {
            mip0_base
        } else if ensure_guest_range_readable(geom.norm_base, check_bytes) {
            geom.norm_base
        } else {
            return None;
        };

        let src_slice = unsafe {
            std::slice::from_raw_parts(read_base as usize as *const u8, check_bytes)
        };

        // Flags alineados a `kFormatLookup` PS5 (no a la numeracion antigua GFX10.3).
        let is_rgba16 = matches!(self.format, 0x41..=0x47);
        let is_rgba16f = self.format == 0x47;
        let is_rg16f = self.format == 0x1D;
        let is_r16g16_unorm = self.format == 0x17;
        let is_r11g11b10f = self.format == 0x24;
        let is_r10g10b10a2 = matches!(self.format, 0x32..=0x37);
        let is_r32f = self.format == 0x16;
        let is_r16f = self.format == 0x0D;
        let is_rg8 = matches!(self.format, 0x0E..=0x13);

        // Fase 26 B3: fast-path 1:1 para atlas `R8` (1 BPP, p. ej. fuentes SDF 2048x2048 sw=5).
        // Usa LUT de 256 entradas con `dst_sel` preaplicado y evita divisiones u64 por texel.
        if bpp == 1 && dst_w == self.width && dst_h == self.height {
            let mut lut = [[0u8; 4]; 256];
            for v in 0..256usize {
                let (r, g, b, a) = apply_rdna2_dst_sel((v as u8, 0, 0, 255), dst_sel);
                let out_a = if a == 0 && (r | g | b) != 0 { 255 } else { a };
                lut[v] = [r, g, b, out_a];
            }
            let mut nz_or: u8 = 0;
            let row_stride = (dst_w as usize) * 4;
            for dy in 0..dst_h {
                let row_base = (dy as usize) * row_stride;
                for dx in 0..dst_w {
                    let off = geom.tiled_offset(dx, dy);
                    let px = if off < src_slice.len() {
                        lut[src_slice[off] as usize]
                    } else {
                        lut[0]
                    };
                    nz_or |= px[0] | px[1] | px[2];
                    let dst_off = row_base + (dx as usize) * 4;
                    dst_rgba[dst_off..dst_off + 4].copy_from_slice(&px);
                    if ((dx ^ dy) & 7) == 0 {
                        let w = u32::from_le_bytes(px);
                        fnv64 ^= u64::from(w);
                        fnv64 = fnv64.wrapping_mul(0x0000_0100_0000_01b3);
                    }
                }
            }
            return Some(DecodedTSharpInfo {
                base_addr: self.base_addr,
                src_width: self.width,
                src_height: self.height,
                dst_width: dst_w,
                dst_height: dst_h,
                format: self.format,
                sw_mode: self.sw_mode,
                bytes_per_pixel: bpp as u8,
                has_nonzero_pixels: nz_or != 0,
                fnv64,
            });
        }

        for dy in 0..dst_h {
            let sy = ((u64::from(dy) * u64::from(self.height)) / u64::from(dst_h)) as u32;
            for dx in 0..dst_w {
                let sx = ((u64::from(dx) * u64::from(self.width)) / u64::from(dst_w)) as u32;
                let off = geom.tiled_offset(sx, sy);
                let raw_rgba = if off + (bpp as usize) <= src_slice.len() {
                    if is_rgba16 {
                        let r16 = u16::from_le_bytes([src_slice[off], src_slice[off + 1]]);
                        let g16 = u16::from_le_bytes([src_slice[off + 2], src_slice[off + 3]]);
                        let b16 = u16::from_le_bytes([src_slice[off + 4], src_slice[off + 5]]);
                        let a16 = u16::from_le_bytes([src_slice[off + 6], src_slice[off + 7]]);
                        if is_rgba16f {
                            (f16_to_u8(r16), f16_to_u8(g16), f16_to_u8(b16), f16_to_u8(a16))
                        } else {
                            // 0x41..0x46: 16-bit UNORM/SNORM/USCALED/SSCALED/UINT/SINT (byte alto).
                            ((r16 >> 8) as u8, (g16 >> 8) as u8, (b16 >> 8) as u8, (a16 >> 8) as u8)
                        }
                    } else if is_rg16f {
                        let r16 = u16::from_le_bytes([src_slice[off], src_slice[off + 1]]);
                        let g16 = u16::from_le_bytes([src_slice[off + 2], src_slice[off + 3]]);
                        (f16_to_u8(r16), f16_to_u8(g16), 0, 255)
                    } else if is_r11g11b10f {
                        let w = u32::from_le_bytes([
                            src_slice[off],
                            src_slice[off + 1],
                            src_slice[off + 2],
                            src_slice[off + 3],
                        ]);
                        (f11_to_u8(w & 0x7FF), f11_to_u8((w >> 11) & 0x7FF), f10_to_u8((w >> 22) & 0x3FF), 255)
                    } else if is_r10g10b10a2 {
                        let w = u32::from_le_bytes([
                            src_slice[off],
                            src_slice[off + 1],
                            src_slice[off + 2],
                            src_slice[off + 3],
                        ]);
                        let r = (((w & 0x3FF) * 255 + 511) / 1023) as u8;
                        let g = ((((w >> 10) & 0x3FF) * 255 + 511) / 1023) as u8;
                        let b = ((((w >> 20) & 0x3FF) * 255 + 511) / 1023) as u8;
                        let a = (((w >> 30) & 0x3) * 85) as u8;
                        (r, g, b, a)
                    } else if is_r32f {
                        let f = f32::from_le_bytes([
                            src_slice[off],
                            src_slice[off + 1],
                            src_slice[off + 2],
                            src_slice[off + 3],
                        ]);
                        let v = if f.is_finite() && f > 0.0 {
                            ((f / (1.0 + f)).clamp(0.0, 1.0) * 255.0).round() as u8
                        } else {
                            0
                        };
                        (v, 0, 0, 255)
                    } else if is_r16g16_unorm {
                        // 0x17 = R16G16_UNORM (dos canales de 16 bits; usar el byte alto).
                        (src_slice[off + 1], src_slice[off + 3], 0, 255)
                    } else if bpp == 4 {
                        (src_slice[off], src_slice[off + 1], src_slice[off + 2], src_slice[off + 3])
                    } else if bpp == 2 {
                        if is_r16f {
                            let r16 = u16::from_le_bytes([src_slice[off], src_slice[off + 1]]);
                            (f16_to_u8(r16), 0, 0, 255)
                        } else if is_rg8 {
                            (src_slice[off], src_slice[off + 1], 0, 255)
                        } else {
                            let v = src_slice[off + 1];
                            (v, 0, 0, 255)
                        }
                    } else {
                        let v = src_slice[off];
                        (v, 0, 0, 255)
                    }
                } else {
                    (0, 0, 0, 255)
                };
                let (r, g, b, a) = apply_rdna2_dst_sel(raw_rgba, dst_sel);
                if (r | g | b) != 0 {
                    has_nonzero = true;
                }
                let dst_off = ((dy as usize) * (dst_w as usize) + (dx as usize)) * 4;
                dst_rgba[dst_off] = r;
                dst_rgba[dst_off + 1] = g;
                dst_rgba[dst_off + 2] = b;
                dst_rgba[dst_off + 3] = if a == 0 && (r | g | b) != 0 { 255 } else { a };
                // Muestrear hash FNV-64 cada 8 pixeles para minimizar coste CPU.
                if ((dx ^ dy) & 7) == 0 {
                    let px = u32::from_le_bytes([r, g, b, a]);
                    fnv64 ^= u64::from(px);
                    fnv64 = fnv64.wrapping_mul(0x0000_0100_0000_01b3);
                }
            }
        }

        Some(DecodedTSharpInfo {
            base_addr: self.base_addr,
            src_width: self.width,
            src_height: self.height,
            dst_width: dst_w,
            dst_height: dst_h,
            format: self.format,
            sw_mode: self.sw_mode,
            bytes_per_pixel: bpp as u8,
            has_nonzero_pixels: has_nonzero,
            fnv64,
        })
    }

    /// Fase 26 B3: hash FNV-64 ultrarrapido sobre la memoria cruda del `T#` (metadatos + hasta
    /// 256 muestras distribuidas de 8 bytes) para detectar cambios en atlas HD residentes en GPU
    /// (como fuentes SDF 2048x2048) sin re-decodificar 4 millones de pixeles en CPU cada frame.
    pub fn quick_raw_hash(&self) -> Option<u64> {
        if self.width == 0 || self.height == 0 {
            return None;
        }
        let (w_elems, h_elems, elem_bytes) = if let Some(bc) = self.bc_format() {
            (self.width.div_ceil(4).max(1), self.height.div_ceil(4).max(1), bc.block_bytes() as u32)
        } else {
            (self.width, self.height, u32::from(self.bytes_per_pixel()))
        };
        let geom = PsDetileGeom::new(self.base_addr, w_elems, h_elems, elem_bytes, self.sw_mode)?;
        let src_bytes = usize::try_from(geom.total_bytes()).ok()?;
        let check_bytes = src_bytes.min(64 * 1024 * 1024);
        if check_bytes < (elem_bytes as usize) {
            return None;
        }
        let mip0_off = self.mip0_byte_offset(&geom);
        let mip0_base = geom.norm_base.wrapping_add(mip0_off);
        let read_base = if mip0_off > 0 && ensure_guest_range_readable(mip0_base, check_bytes) {
            mip0_base
        } else if ensure_guest_range_readable(geom.norm_base, check_bytes) {
            geom.norm_base
        } else {
            return None;
        };
        let src = unsafe { std::slice::from_raw_parts(read_base as usize as *const u8, check_bytes) };
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        let meta = [
            self.base_addr,
            (u64::from(self.width) << 32) | u64::from(self.height),
            u64::from(self.raw[3]),
            u64::from(self.format) | (u64::from(self.sw_mode) << 16) | (u64::from(self.raw[5]) << 24),
        ];
        for m in meta {
            h ^= m;
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        let chunks = check_bytes / 8;
        if chunks == 0 {
            for &b in src {
                h ^= u64::from(b);
                h = h.wrapping_mul(0x0000_0100_0000_01b3);
            }
            return Some(h);
        }
        let samples = chunks.min(1024);
        for i in 0..samples {
            let idx = if samples == chunks {
                i
            } else {
                (i * (chunks - 1)) / (samples - 1)
            };
            let off = idx * 8;
            let w = u64::from_le_bytes([src[off], src[off + 1], src[off + 2], src[off + 3], src[off + 4], src[off + 5], src[off + 6], src[off + 7]]);
            h ^= w;
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        Some(h)
    }

    /// Fase 19: decodifica una textura 3D (`SQ_RSRC_IMG_3D`, `sw_mode == 0` lineal) a `RGBA16F`
    /// (`dst_rgba16f` con `width * height * depth * 4` elementos `u16`).
    /// Respeta el pitch lineal de PS5 (`AlignUp(w, 256 / bpe) * bpe`, `slice_pitch = pitch * h`)
    /// y aplica `DST_SEL_X/Y/Z/W` en punto flotante.
    pub fn decode_3d_to_rgba16f(&self, dst_rgba16f: &mut [u16]) -> Option<DecodedTSharpInfo> {
        // Fase 31: soportar texturas 3D lineales (`sw_mode == 0`) y Thick 3D
        // `SW_4KB_S` / `SW_4KB_S_X` / `SW_64KB_S` / `SW_64KB_S_X` (`sw_mode == 5 | 21 | 9 | 25`,
        // ej. LUT 32x32x32 `0x9008aa1000` en `cs=0x80003c7b00`) usando `PS_SWIZZLE_EQUATIONS`.
        if self.img_type != 10 || !matches!(self.sw_mode, 0 | 5 | 9 | 21 | 25) {
            return None;
        }
        let w = self.width;
        let h = self.height;
        let d = self.depth;
        if w == 0 || h == 0 || d == 0 {
            return None;
        }
        let total_texels = (w as usize).checked_mul(h as usize)?.checked_mul(d as usize)?;
        if total_texels > 64 * 64 * 64 {
            return None;
        }
        let needed_u16 = total_texels.checked_mul(4)?;
        if dst_rgba16f.len() < needed_u16 {
            return None;
        }
        let bpp = u32::from(self.bytes_per_pixel());
        if !matches!(bpp, 1 | 2 | 4 | 8 | 16) {
            return None;
        }
        let is_tiled_3d = matches!(self.sw_mode, 5 | 9 | 21 | 25);
        let (norm_base, pipe_bank_xor, pitch_bytes, slice_bytes, blk_bytes, blk_w, blk_h, blk_d, blks_x, blks_y, total_bytes, eq_3d) = if !is_tiled_3d {
            let geom = PsDetileGeom::new(self.base_addr, w, h, bpp, 0)?;
            let pb = geom.pitch_bytes as usize;
            let sb = pb.checked_mul(h as usize)?;
            let tb = sb.checked_mul(d as usize)?;
            (geom.norm_base, 0u32, pb, sb, 0u32, 0u32, 0u32, 0u32, 0u32, 0u32, tb, None)
        } else {
            let eq_key = 0x100u32 | u32::from(self.sw_mode);
            let eq = *find_ps_swizzle_equation(eq_key, bpp)?;
            let is_64kb = matches!(self.sw_mode, 9 | 25);
            let bb: u32 = if is_64kb { 65536 } else { 4096 };
            // ThickBlockExtent PS5 (coincide bit a bit con `PS_SWIZZLE_EQUATIONS` 0x105/0x109/0x115/0x119).
            let (bw, bh, bd) = if is_64kb {
                match bpp {
                    1 => (64u32, 32u32, 32u32),
                    2 => (32u32, 32u32, 32u32),
                    4 => (32u32, 32u32, 16u32),
                    8 => (32u32, 16u32, 16u32),
                    _ => (16u32, 16u32, 16u32),
                }
            } else {
                match bpp {
                    1 => (16u32, 16u32, 16u32),
                    2 => (8u32, 16u32, 16u32),
                    4 => (8u32, 16u32, 8u32),
                    8 => (8u32, 8u32, 8u32),
                    _ => (4u32, 8u32, 8u32),
                }
            };
            let pw = ps_align_up(w, bw);
            let ph = ps_align_up(h, bh);
            let pd = ps_align_up(d, bd);
            let bx = pw / bw;
            let by = ph / bh;
            let bz = pd / bd;
            let tb = (bx as usize).checked_mul(by as usize)?.checked_mul(bz as usize)?.checked_mul(bb as usize)?;
            let (nb, xor_b) = match self.sw_mode {
                21 => {
                    let xb = (self.base_addr & 0xfff) as u32;
                    (self.base_addr - u64::from(xb), xb)
                }
                25 => {
                    let xb = (self.base_addr & 0xffff) as u32;
                    (self.base_addr - u64::from(xb), xb)
                }
                _ => (self.base_addr, 0u32),
            };
            (nb, xor_b, 0usize, 0usize, bb, bw, bh, bd, bx, by, tb, Some(eq))
        };
        if total_bytes == 0 || total_bytes > 16 * 1024 * 1024 {
            return None;
        }
        let readable = if has_registered_guest_ranges() {
            is_guest_readable_cached(norm_base, total_bytes)
                || (is_guest_mapped_address(norm_base, total_bytes)
                    && ensure_guest_range_readable(norm_base, total_bytes))
        } else {
            ensure_guest_range_readable(norm_base, total_bytes)
        };
        if !readable {
            return None;
        }
        let src_slice = unsafe {
            std::slice::from_raw_parts(norm_base as usize as *const u8, total_bytes)
        };
        let dst_sel = (self.raw[3] & 0x0FFF) as u16;
        let is_rgba16f = self.format == 0x47;
        let is_rgba16 = matches!(self.format, 0x41..=0x47);
        let is_rg16f = self.format == 0x1D;
        let is_r11g11b10f = self.format == 0x24;
        let is_r10g10b10a2 = matches!(self.format, 0x32..=0x37);
        let is_r32f = self.format == 0x16;
        let is_r16f = self.format == 0x0D;
        let is_rg8 = matches!(self.format, 0x0E..=0x13);
        let is_rgba8_srgb = self.format == 0x82;

        let f16_to_f32 = |bits: u16| -> f32 {
            let sign = ((bits >> 15) & 1) as u32;
            let exp = ((bits >> 10) & 0x1F) as i32;
            let frac = (bits & 0x03FF) as u32;
            let val = if exp == 0 {
                if frac == 0 { 0.0 } else { (frac as f32 / 1024.0) * 2.0f32.powi(-14) }
            } else if exp == 31 {
                if frac == 0 { f32::INFINITY } else { 0.0 }
            } else {
                (1.0 + frac as f32 / 1024.0) * 2.0f32.powi(exp - 15)
            };
            if sign != 0 { -val } else { val }
        };
        let f11_to_f32 = |bits: u32| -> f32 {
            let exp = ((bits >> 6) & 0x1F) as i32;
            let frac = bits & 0x3F;
            if exp == 0 {
                if frac == 0 { 0.0 } else { (frac as f32 / 64.0) * 2.0f32.powi(-14) }
            } else if exp == 31 {
                0.0
            } else {
                (1.0 + frac as f32 / 64.0) * 2.0f32.powi(exp - 15)
            }
        };
        let f10_to_f32 = |bits: u32| -> f32 {
            let exp = ((bits >> 5) & 0x1F) as i32;
            let frac = bits & 0x1F;
            if exp == 0 {
                if frac == 0 { 0.0 } else { (frac as f32 / 32.0) * 2.0f32.powi(-14) }
            } else if exp == 31 {
                0.0
            } else {
                (1.0 + frac as f32 / 32.0) * 2.0f32.powi(exp - 15)
            }
        };
        let f32_to_f16 = |x: f32| -> u16 {
            let v = if x.is_finite() { x } else { 0.0 };
            let bits = v.to_bits();
            let sign = ((bits >> 16) & 0x8000) as u16;
            let exp = ((bits >> 23) & 0xFF) as i32;
            let mant = bits & 0x007F_FFFF;
            if exp == 0 {
                sign
            } else if exp >= 143 {
                sign | 0x7BFF
            } else if exp <= 112 {
                let shift = 113 - exp;
                if shift > 24 {
                    sign
                } else {
                    let m = (mant | 0x0080_0000) >> (shift + 13);
                    sign | (m as u16)
                }
            } else {
                let e = (exp - 112) as u16;
                let m = (mant >> 13) as u16;
                sign | (e << 10) | m
            }
        };
        let srgb_to_lin = |c: u8| -> f32 {
            let s = c as f32 / 255.0;
            if s <= 0.04045 { s / 12.92 } else { ((s + 0.055) / 1.055).powf(2.4) }
        };

        let mut fnv64: u64 = 0xcbf2_9ce4_8422_2325;
        let mut has_nonzero = false;
        for z in 0..d {
            let z_off = (z as usize) * slice_bytes;
            for y in 0..h {
                let y_off = z_off + (y as usize) * pitch_bytes;
                for x in 0..w {
                    let off = if let Some(eq) = eq_3d.as_ref() {
                        let bx = x / blk_w;
                        let by = y / blk_h;
                        let bz = z / blk_d;
                        let block_idx = (bz * blks_y + by) * blks_x + bx;
                        let inside = (ps_equation_offset(eq, x, y, z) ^ pipe_bank_xor) & (blk_bytes - 1);
                        (block_idx as usize) * (blk_bytes as usize) + (inside as usize)
                    } else {
                        y_off + (x as usize) * (bpp as usize)
                    };
                    let raw = if off + (bpp as usize) <= src_slice.len() {
                        if is_rgba16 {
                            let r16 = u16::from_le_bytes([src_slice[off], src_slice[off + 1]]);
                            let g16 = u16::from_le_bytes([src_slice[off + 2], src_slice[off + 3]]);
                            let b16 = u16::from_le_bytes([src_slice[off + 4], src_slice[off + 5]]);
                            let a16 = u16::from_le_bytes([src_slice[off + 6], src_slice[off + 7]]);
                            if is_rgba16f {
                                (f16_to_f32(r16), f16_to_f32(g16), f16_to_f32(b16), f16_to_f32(a16))
                            } else {
                                (
                                    r16 as f32 / 65535.0,
                                    g16 as f32 / 65535.0,
                                    b16 as f32 / 65535.0,
                                    a16 as f32 / 65535.0,
                                )
                            }
                        } else if is_rg16f {
                            let r16 = u16::from_le_bytes([src_slice[off], src_slice[off + 1]]);
                            let g16 = u16::from_le_bytes([src_slice[off + 2], src_slice[off + 3]]);
                            (f16_to_f32(r16), f16_to_f32(g16), 0.0, 1.0)
                        } else if is_r11g11b10f {
                            let word = u32::from_le_bytes([
                                src_slice[off], src_slice[off + 1], src_slice[off + 2], src_slice[off + 3],
                            ]);
                            (f11_to_f32(word & 0x7FF), f11_to_f32((word >> 11) & 0x7FF), f10_to_f32((word >> 22) & 0x3FF), 1.0)
                        } else if is_r10g10b10a2 {
                            let word = u32::from_le_bytes([
                                src_slice[off], src_slice[off + 1], src_slice[off + 2], src_slice[off + 3],
                            ]);
                            (
                                (word & 0x3FF) as f32 / 1023.0,
                                ((word >> 10) & 0x3FF) as f32 / 1023.0,
                                ((word >> 20) & 0x3FF) as f32 / 1023.0,
                                ((word >> 30) & 0x3) as f32 / 3.0,
                            )
                        } else if is_r32f {
                            let f = f32::from_le_bytes([
                                src_slice[off], src_slice[off + 1], src_slice[off + 2], src_slice[off + 3],
                            ]);
                            (if f.is_finite() { f } else { 0.0 }, 0.0, 0.0, 1.0)
                        } else if bpp == 4 {
                            if is_rgba8_srgb {
                                (
                                    srgb_to_lin(src_slice[off]),
                                    srgb_to_lin(src_slice[off + 1]),
                                    srgb_to_lin(src_slice[off + 2]),
                                    src_slice[off + 3] as f32 / 255.0,
                                )
                            } else {
                                (
                                    src_slice[off] as f32 / 255.0,
                                    src_slice[off + 1] as f32 / 255.0,
                                    src_slice[off + 2] as f32 / 255.0,
                                    src_slice[off + 3] as f32 / 255.0,
                                )
                            }
                        } else if bpp == 2 {
                            if is_r16f {
                                let r16 = u16::from_le_bytes([src_slice[off], src_slice[off + 1]]);
                                (f16_to_f32(r16), 0.0, 0.0, 1.0)
                            } else if is_rg8 {
                                (src_slice[off] as f32 / 255.0, src_slice[off + 1] as f32 / 255.0, 0.0, 1.0)
                            } else {
                                let v = u16::from_le_bytes([src_slice[off], src_slice[off + 1]]) as f32 / 65535.0;
                                (v, 0.0, 0.0, 1.0)
                            }
                        } else if bpp == 1 {
                            (src_slice[off] as f32 / 255.0, 0.0, 0.0, 1.0)
                        } else {
                            (0.0, 0.0, 0.0, 1.0)
                        }
                    } else {
                        (0.0, 0.0, 0.0, 1.0)
                    };
                    let (r, g, b, a) = if dst_sel == 0x0FAC || dst_sel == 0 {
                        raw
                    } else {
                        let pick = |sel: u16| -> f32 {
                            match sel & 0x7 {
                                0 => 0.0,
                                1 => 1.0,
                                4 => raw.0,
                                5 => raw.1,
                                6 => raw.2,
                                7 => raw.3,
                                _ => 0.0,
                            }
                        };
                        (pick(dst_sel), pick(dst_sel >> 3), pick(dst_sel >> 6), pick(dst_sel >> 9))
                    };
                    let h4 = [f32_to_f16(r), f32_to_f16(g), f32_to_f16(b), f32_to_f16(a)];
                    let di = (((z as usize) * (h as usize) + (y as usize)) * (w as usize) + (x as usize)) * 4;
                    dst_rgba16f[di..di + 4].copy_from_slice(&h4);
                    if (h4[0] | h4[1] | h4[2] | h4[3]) != 0 {
                        has_nonzero = true;
                    }
                    for hv in h4 {
                        fnv64 ^= u64::from(hv);
                        fnv64 = fnv64.wrapping_mul(0x0000_0100_0000_01b3);
                    }
                }
            }
        }
        Some(DecodedTSharpInfo {
            base_addr: self.base_addr,
            src_width: w,
            src_height: h,
            dst_width: w,
            dst_height: h,
            format: self.format,
            sw_mode: self.sw_mode,
            bytes_per_pixel: bpp as u8,
            has_nonzero_pixels: has_nonzero,
            fnv64,
        })
    }
}

/// Descriptor de sampler RDNA2 (`S#`, 4 dwords = 16 bytes).
///
/// Layout GFX10.3:
/// - `dw0`: `clamp_x[2:0]`, `clamp_y[5:3]`, `clamp_z[8:6]`, `max_aniso[11:9]`, `depth_cmp[14:12]`
/// - `dw1`: `min_lod[11:0]`, `max_lod[23:12]`
/// - `dw2`: `lod_bias[13:0]`, `mag_filter[21:20]`, `min_filter[23:22]`, `z_filter[25:24]`, `mip_filter[27:26]`
/// - `dw3`: `border_color_ptr[11:0]`, `border_color_type[31:30]`
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Rdna2SamplerDesc {
    pub clamp_x: u8,
    pub clamp_y: u8,
    pub clamp_z: u8,
    pub mag_filter: u8,
    pub min_filter: u8,
    pub mip_filter: u8,
    pub max_aniso: u8,
    pub border_color_type: u8,
    pub raw: [u32; 4],
}

impl Rdna2SamplerDesc {
    /// Decodifica 4 dwords como descriptor `S#` RDNA2.
    pub fn decode(dw: [u32; 4]) -> Option<Self> {
        if dw == [0, 0, 0, 0] {
            return None;
        }
        let mag_filter = ((dw[2] >> 20) & 0x3) as u8;
        let min_filter = ((dw[2] >> 22) & 0x3) as u8;
        let mip_filter = ((dw[2] >> 26) & 0x3) as u8;
        let min_lod = dw[1] & 0x0FFF;
        let max_lod = (dw[1] >> 12) & 0x0FFF;
        if max_lod < min_lod || (dw[0] == 0 && dw[2] == 0 && dw[3] == 0) {
            return None;
        }
        Some(Self {
            clamp_x: (dw[0] & 0x7) as u8,
            clamp_y: ((dw[0] >> 3) & 0x7) as u8,
            clamp_z: ((dw[0] >> 6) & 0x7) as u8,
            mag_filter,
            min_filter,
            mip_filter,
            max_aniso: ((dw[0] >> 9) & 0x7) as u8,
            border_color_type: ((dw[3] >> 30) & 0x3) as u8,
            raw: dw,
        })
    }
}

/// Resumen de recursos RDNA2 decodificados desde `SPI_SHADER_USER_DATA_*` (inline o via SRT).
#[derive(Debug, Clone, Default)]
pub struct DecodedStageResources {
    pub srt_ptrs_followed: u32,
    /// Fase 15: puntero 64-bit a la primera tabla SRT/SMEM valida (tipicamente `s[0:1]`).
    pub primary_srt_ptr: u64,
    pub buffers: Vec<Rdna2BufferDesc>,
    pub images: Vec<Rdna2ImageDesc>,
    pub samplers: Vec<Rdna2SamplerDesc>,
}

/// Inspecciona de forma segura un bloque de SGPRs `USER_DATA` (16 en Compute o 32 en etapas
/// graficas, mas hasta 2 tablas SRT apuntadas por pares contiguos `(lo, hi)` en memoria invitada
/// legible) decodificando descriptores RDNA2 `V#` (4 dwords), `T#` (8 dwords) y `S#` (4 dwords).
pub fn decode_user_data_resources(user_data: &[u32]) -> DecodedStageResources {
    let mut out = DecodedStageResources::default();
    if user_data.len() < 2 || user_data.iter().all(|&w| w == 0) {
        return out;
    }

    // Fase 21: resolver primero los punteros 64-bit validos a Shader Resource Tables (SRT) en
    // pares de SGPRs para evitar que el escaneo inline de `user_data` interprete un par SRT
    // junto con los 2 SGPRs contiguos (p. ej. `ud[0..3]`) como un falso `V#` apuntando a la SRT.
    let mut seen_ptrs = [0u64; 4];
    let mut seen_count = 0usize;
    let mut confirmed_srt_ptrs = [0u64; 2];
    let mut confirmed_srt_slots = [usize::MAX; 2];
    let mut confirmed_srt_count = 0usize;
    let mut srt_chunks: Vec<Vec<u32>> = Vec::with_capacity(2);
    for i in 0..(user_data.len() - 1) {
        if out.srt_ptrs_followed >= 2 {
            break;
        }
        let lo = u64::from(user_data[i]);
        let hi = u64::from(user_data[i + 1]);
        if hi == 0 || hi > 0x0000_7FFF || (lo & 0x3) != 0 {
            continue;
        }
        let ptr = (hi << 32) | lo;
        if ptr < 0x0001_0000_0000
            || ptr == 0x0000_0080_0000_0000
            || seen_ptrs[..seen_count].contains(&ptr)
        {
            continue;
        }
        if seen_count < seen_ptrs.len() {
            seen_ptrs[seen_count] = ptr;
            seen_count += 1;
        }
        // Fase 18: ampliar la ventana SRT hasta 256 dwords (1024 B) para cubrir shaders de
        // composición que cargan `T#` hasta offset `0x338` (824 B), manteniendo validación O(log N).
        const SRT_DWORDS_MAX: usize = 256;
        const SRT_DWORDS_MID: usize = 128;
        const SRT_DWORDS_LOW: usize = 64;
        const SRT_DWORDS_MIN: usize = 32;
        let srt_dwords = if has_registered_guest_ranges() {
            if is_guest_readable_cached(ptr, SRT_DWORDS_MAX * 4) {
                SRT_DWORDS_MAX
            } else if is_guest_readable_cached(ptr, SRT_DWORDS_MID * 4) {
                SRT_DWORDS_MID
            } else if is_guest_readable_cached(ptr, SRT_DWORDS_LOW * 4) {
                SRT_DWORDS_LOW
            } else if is_guest_readable_cached(ptr, SRT_DWORDS_MIN * 4) {
                SRT_DWORDS_MIN
            } else if is_guest_mapped_address(ptr, SRT_DWORDS_MIN * 4) {
                if ensure_guest_range_readable(ptr, SRT_DWORDS_MAX * 4) {
                    SRT_DWORDS_MAX
                } else if ensure_guest_range_readable(ptr, SRT_DWORDS_LOW * 4) {
                    SRT_DWORDS_LOW
                } else if ensure_guest_range_readable(ptr, SRT_DWORDS_MIN * 4) {
                    SRT_DWORDS_MIN
                } else {
                    0
                }
            } else {
                0
            }
        } else if ensure_guest_range_readable(ptr, SRT_DWORDS_MAX * 4) {
            SRT_DWORDS_MAX
        } else if ensure_guest_range_readable(ptr, SRT_DWORDS_LOW * 4) {
            SRT_DWORDS_LOW
        } else if ensure_guest_range_readable(ptr, SRT_DWORDS_MIN * 4) {
            SRT_DWORDS_MIN
        } else {
            0
        };
        if srt_dwords > 0 {
            if out.primary_srt_ptr == 0 {
                out.primary_srt_ptr = ptr;
            }
            if confirmed_srt_count < 2 {
                confirmed_srt_ptrs[confirmed_srt_count] = ptr;
                confirmed_srt_slots[confirmed_srt_count] = i;
                confirmed_srt_count += 1;
            }
            let mut srt_words = vec![0u32; srt_dwords];
            unsafe {
                std::ptr::copy_nonoverlapping(
                    ptr as usize as *const u32,
                    srt_words.as_mut_ptr(),
                    srt_dwords,
                );
            }
            out.srt_ptrs_followed = out.srt_ptrs_followed.saturating_add(1);
            srt_chunks.push(srt_words);
        }
    }

    // Escanear descriptores inline en `user_data` omitiendo cualquier `V#` falso que colisione
    // con los pares SGPR ya confirmados como punteros SRT.
    scan_descriptor_words_filtered(
        user_data,
        &mut out,
        &confirmed_srt_ptrs[..confirmed_srt_count],
        &confirmed_srt_slots[..confirmed_srt_count],
    );
    for srt_words in &srt_chunks {
        scan_descriptor_words(srt_words, &mut out);
    }
    out
}

/// Fase 19: lee un descriptor `T#` exacto (8 dwords = 32 B) desde bytes de SRT ya snapshoteados
/// sin leer el ring buffer vivo del invitado.
pub fn read_tsharp_from_srt_bytes(srt_bytes: &[u8], dword_offset: i32) -> Option<Rdna2ImageDesc> {
    if dword_offset < 0 || dword_offset > 1024 {
        return None;
    }
    let byte_off = (dword_offset as usize).checked_mul(4)?;
    let end = byte_off.checked_add(32)?;
    if end > srt_bytes.len() {
        return None;
    }
    let mut dw8 = [0u32; 8];
    for (i, slot) in dw8.iter_mut().enumerate() {
        let o = byte_off + i * 4;
        *slot = u32::from_le_bytes([
            srt_bytes[o],
            srt_bytes[o + 1],
            srt_bytes[o + 2],
            srt_bytes[o + 3],
        ]);
    }
    let desc = Rdna2ImageDesc::decode(dw8)?;
    if !is_valid_guest_resource_addr(desc.base_addr, 64) {
        return None;
    }
    Some(desc)
}

/// Fase 26: normaliza el codigo de formato `V#` PS5 (`kFormatLookup`) hacia los 6 codigos
/// soportados por `shader-lifter` ABI v26 en `Set 0 binding 2[1984 + slot*4 + 2]`:
/// `0=F32`, `1=UNORM16` (p. ej. `0x17` RG16_UNORM), `2=F16`, `3=UNORM8`, `4=UINT8`, `5=UINT16`.
#[inline]
pub fn vsharp_format_code(format: u8) -> u32 {
    match format {
        0x07 | 0x17 | 0x41 => 1,
        0x0D | 0x1D | 0x47 => 2,
        0x01 | 0x0E | 0x38 => 3,
        0x05 | 0x12 | 0x3C => 4,
        0x0B | 0x1B | 0x45 => 5,
        _ => 0,
    }
}

/// Fase 26: lee un descriptor `V#` exacto (4 dwords = 16 B) desde bytes de SRT ya snapshoteados.
pub fn read_vsharp_from_srt_bytes(srt_bytes: &[u8], dword_offset: i32) -> Option<Rdna2BufferDesc> {
    if dword_offset < 0 || dword_offset > 1024 {
        return None;
    }
    let byte_off = (dword_offset as usize).checked_mul(4)?;
    let end = byte_off.checked_add(16)?;
    if end > srt_bytes.len() {
        return None;
    }
    let mut dw4 = [0u32; 4];
    for (i, slot) in dw4.iter_mut().enumerate() {
        let o = byte_off + i * 4;
        *slot = u32::from_le_bytes([
            srt_bytes[o],
            srt_bytes[o + 1],
            srt_bytes[o + 2],
            srt_bytes[o + 3],
        ]);
    }
    let desc = Rdna2BufferDesc::decode(dw4)?;
    if !is_valid_guest_resource_addr(desc.base_addr, 4) {
        return None;
    }
    Some(desc)
}

/// Fase 26: convierte un indice SGPR de `Vertex` (NGG/GS-merged `s8..s39 -> vs_ud[0..31]`,
/// con respaldo directo `s0..s7 -> vs_ud[0..7]`) a indice en `vs_ud[0..31]`.
#[inline]
pub fn vs_sgpr_to_ud_index(sgpr: u8) -> Option<usize> {
    if sgpr >= 8 {
        let idx = (sgpr - 8) as usize;
        if idx < GFX_USER_DATA_REG_COUNT {
            Some(idx)
        } else {
            None
        }
    } else {
        Some(sgpr as usize)
    }
}

/// Fase 26: lee un puntero 64-bit valido desde un par contiguo en `ud[idx..idx+2]`.
#[inline]
pub fn read_ud_ptr64(ud: &[u32], idx: usize) -> Option<u64> {
    if idx + 2 > ud.len() {
        return None;
    }
    let lo = u64::from(ud[idx]);
    let hi = u64::from(ud[idx + 1]);
    let ptr = (hi << 32) | lo;
    if ptr >= 0x0001_0000 && ptr < 0x0000_8000_0000_0000 && (ptr & 0x3) == 0 {
        Some(ptr)
    } else {
        None
    }
}

/// Fase 26: lee un descriptor `V#` inline (4 dwords) en `ud[idx..idx+4]`.
pub fn read_inline_vsharp_from_ud(ud: &[u32], idx: usize) -> Option<Rdna2BufferDesc> {
    if idx + 4 > ud.len() {
        return None;
    }
    let dw4 = [ud[idx], ud[idx + 1], ud[idx + 2], ud[idx + 3]];
    let desc = Rdna2BufferDesc::decode(dw4)?;
    if !is_valid_guest_resource_addr(desc.base_addr, 4) {
        return None;
    }
    Some(desc)
}

/// Fase 29: detecta una sola vez por draw si `vs_ud[0..2]` aloja el puntero SRT 64-bit y los CBVs
/// inline estan desplazados `+2 dwords` (`ud_idx=2/6/10/14`).
#[inline]
pub fn is_vs_ud_shifted_mode(vs_ud: &[u32], vs_srt_ptr: u64) -> bool {
    vs_srt_ptr >= 0x10000
        && read_ud_ptr64(vs_ud, 0) == Some(vs_srt_ptr)
        && (read_inline_vsharp_from_ud(vs_ud, 2).is_some()
            || read_inline_vsharp_from_ud(vs_ud, 6).is_some())
}

#[inline]
pub fn select_vs_ud_vsharp_slot_with_mode(
    vs_ud: &[u32],
    shifted_mode: bool,
    slot: usize,
) -> Option<(usize, Rdna2BufferDesc)> {
    let aligned = slot * 4;
    let shifted = aligned + 2;
    if shifted_mode {
        if let Some(buf) = read_inline_vsharp_from_ud(vs_ud, shifted) {
            return Some((shifted, buf));
        }
        if slot > 0 {
            if let Some(buf) = read_inline_vsharp_from_ud(vs_ud, aligned) {
                return Some((aligned, buf));
            }
        }
        return None;
    }
    if let Some(buf) = read_inline_vsharp_from_ud(vs_ud, aligned) {
        return Some((aligned, buf));
    }
    if let Some(buf) = read_inline_vsharp_from_ud(vs_ud, shifted) {
        return Some((shifted, buf));
    }
    None
}

/// Fase 29: selecciona el `V#` inline asociado a `slot` (0..4) en `vs_ud`, priorizando offsets
/// desplazados `+2 dwords` (`ud_idx=2/6/10/14`) cuando `vs_ud[0..2]` es el puntero SRT 64-bit.
#[inline]
pub fn select_vs_ud_vsharp_slot(
    vs_ud: &[u32],
    vs_srt_ptr: u64,
    slot: usize,
) -> Option<(usize, Rdna2BufferDesc)> {
    let shifted_mode = is_vs_ud_shifted_mode(vs_ud, vs_srt_ptr);
    select_vs_ud_vsharp_slot_with_mode(vs_ud, shifted_mode, slot)
}

/// Fase 26: lee 4 dwords desde memoria invitada y los decodifica como `Rdna2BufferDesc`.
pub fn read_guest_vsharp_at(addr: u64) -> Option<Rdna2BufferDesc> {
    if addr < 0x0001_0000 || (addr & 0x3) != 0 {
        return None;
    }
    let readable = if has_registered_guest_ranges() {
        is_guest_readable_cached(addr, 16)
            || (is_guest_mapped_address(addr, 16) && ensure_guest_range_readable(addr, 16))
    } else {
        ensure_guest_range_readable(addr, 16)
    };
    if !readable {
        return None;
    }
    let mut dw4 = [0u32; 4];
    unsafe {
        std::ptr::copy_nonoverlapping(addr as usize as *const u32, dw4.as_mut_ptr(), 4);
    }
    let desc = Rdna2BufferDesc::decode(dw4)?;
    if !is_valid_guest_resource_addr(desc.base_addr, 4) {
        return None;
    }
    Some(desc)
}

/// Fase 26: resultado de resolver una entrada de fetch-table o sub-SRT de Vertex Shader.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ResolvedVsSsboSlot {
    pub desc: Rdna2BufferDesc,
    pub format_code: u32,
    pub attr_byte_off: u32,
    pub instanced: bool,
}

/// Fase 26/33: resuelve un slot `SSBO_SLOT_KIND_VS_FETCH_TABLE` (`arg0 = (vtable_sgpr<<16)|fetch_sgpr`,
/// `arg1 = fetch_dword_idx`) priorizando snapshots submit-time en `extra_snap` (`VS_UD_PTR`/`VS_SRT`)
/// sobre la lectura viva de RAM, decodificando el dword de la fetch-table (`vtable_off=(w<<4)&0x1f0`,
/// `fmt=(w>>7)&0x7f`, `attr_off=(w>>14)&0xfff`, `inst=(w>>26)&1`) y leyendo el `V#` de `vtable`.
pub fn resolve_vs_fetch_table_slot_with_snap(
    vs_ud: &[u32; GFX_USER_DATA_REG_COUNT],
    vs_srt_ptr: u64,
    extra_snap: &[u8],
    arg0: i32,
    arg1: i32,
) -> Option<ResolvedVsSsboSlot> {
    if arg1 < 0 || arg1 > 256 {
        return None;
    }
    let vtable_sgpr = ((arg0 >> 16) & 0xFF) as u8;
    let fetch_sgpr = (arg0 & 0xFF) as u8;
    let vtable_idx = vs_sgpr_to_ud_index(vtable_sgpr)?;
    let fetch_idx = vs_sgpr_to_ud_index(fetch_sgpr)?;
    let vtable_ptr = read_ud_ptr64(vs_ud, vtable_idx)?;
    let fetch_ptr = read_ud_ptr64(vs_ud, fetch_idx)?;
    let fetch_byte_off = (arg1 as usize).checked_mul(4)?;
    let find_ptr_snap = |ud_idx: usize, ptr: u64| -> Option<&[u8]> {
        if extra_snap.is_empty() {
            return None;
        }
        read_cbv_snap_entry(extra_snap, pm4_vs_ud_ptr_snap_key(ud_idx)).or_else(|| {
            (ptr == vs_srt_ptr && vs_srt_ptr >= 0x10000)
                .then(|| read_cbv_snap_entry(extra_snap, PM4_VS_SRT_SNAP_KEY))
                .flatten()
        })
    };
    let word = if let Some(fsnap) = find_ptr_snap(fetch_idx, fetch_ptr)
        .filter(|s| fetch_byte_off + 4 <= s.len())
    {
        u32::from_le_bytes([
            fsnap[fetch_byte_off],
            fsnap[fetch_byte_off + 1],
            fsnap[fetch_byte_off + 2],
            fsnap[fetch_byte_off + 3],
        ])
    } else {
        let fetch_addr = fetch_ptr.checked_add(fetch_byte_off as u64)?;
        let readable = if has_registered_guest_ranges() {
            is_guest_readable_cached(fetch_addr, 4)
                || (is_guest_mapped_address(fetch_addr, 4) && ensure_guest_range_readable(fetch_addr, 4))
        } else {
            ensure_guest_range_readable(fetch_addr, 4)
        };
        if !readable {
            return None;
        }
        unsafe { std::ptr::read_unaligned(fetch_addr as usize as *const u32) }
    };
    let vtable_off = ((word << 4) & 0x1F0) as usize;
    let fmt_override = ((word >> 7) & 0x7F) as u8;
    let attr_byte_off = (word >> 14) & 0xFFF;
    let instanced = ((word >> 26) & 1) != 0;
    let desc_from_snap = find_ptr_snap(vtable_idx, vtable_ptr).and_then(|vsnap| {
        if vtable_off + 16 <= vsnap.len() {
            let dw4 = [
                u32::from_le_bytes([vsnap[vtable_off], vsnap[vtable_off + 1], vsnap[vtable_off + 2], vsnap[vtable_off + 3]]),
                u32::from_le_bytes([vsnap[vtable_off + 4], vsnap[vtable_off + 5], vsnap[vtable_off + 6], vsnap[vtable_off + 7]]),
                u32::from_le_bytes([vsnap[vtable_off + 8], vsnap[vtable_off + 9], vsnap[vtable_off + 10], vsnap[vtable_off + 11]]),
                u32::from_le_bytes([vsnap[vtable_off + 12], vsnap[vtable_off + 13], vsnap[vtable_off + 14], vsnap[vtable_off + 15]]),
            ];
            let d = Rdna2BufferDesc::decode(dw4)?;
            is_valid_guest_resource_addr(d.base_addr, 4).then_some(d)
        } else {
            None
        }
    });
    let desc = desc_from_snap
        .or_else(|| vtable_ptr.checked_add(vtable_off as u64).and_then(read_guest_vsharp_at))?;
    let eff_fmt = if fmt_override != 0 { fmt_override } else { desc.format };
    Some(ResolvedVsSsboSlot {
        desc,
        format_code: vsharp_format_code(eff_fmt),
        attr_byte_off,
        instanced,
    })
}

/// Fase 26: wrapper de compatibilidad sin snapshot para `SSBO_SLOT_KIND_VS_FETCH_TABLE`.
pub fn resolve_vs_fetch_table_slot(
    vs_ud: &[u32; GFX_USER_DATA_REG_COUNT],
    arg0: i32,
    arg1: i32,
) -> Option<ResolvedVsSsboSlot> {
    resolve_vs_fetch_table_slot_with_snap(vs_ud, 0, &[], arg0, arg1)
}

/// Fase 26/33: resuelve un slot `SSBO_SLOT_KIND_VS_SUB_SRT` (`arg0 = (parent_sgpr<<16)|parent_byte_off`,
/// `arg1 = sub_byte_off`) priorizando snapshot submit-time del sub-SRT en `extra_snap` sobre lectura viva.
pub fn resolve_vs_sub_srt_slot_with_snap(
    vs_ud: &[u32; GFX_USER_DATA_REG_COUNT],
    vs_srt_ptr: u64,
    extra_snap: &[u8],
    arg0: i32,
    arg1: i32,
) -> Option<ResolvedVsSsboSlot> {
    if arg1 < 0 || arg1 > 4096 {
        return None;
    }
    let parent_sgpr = ((arg0 >> 16) & 0xFF) as u8;
    let parent_off = (arg0 & 0xFFFF) as usize;
    let sub_off = arg1 as usize;
    let ud_idx_opt = vs_sgpr_to_ud_index(parent_sgpr);
    let parent_ptr = if let Some(idx) = ud_idx_opt {
        read_ud_ptr64(vs_ud, idx).or_else(|| (vs_srt_ptr >= 0x10000).then_some(vs_srt_ptr))?
    } else if vs_srt_ptr >= 0x10000 {
        vs_srt_ptr
    } else {
        return None;
    };
    if !extra_snap.is_empty() && parent_ptr == vs_srt_ptr && vs_srt_ptr >= 0x10000 {
        if let Some(sub_snap) = read_cbv_snap_entry(extra_snap, pm4_vs_sub_srt_snap_key(parent_off)) {
            if sub_off + 16 <= sub_snap.len() {
                let dw4 = [
                    u32::from_le_bytes([sub_snap[sub_off], sub_snap[sub_off + 1], sub_snap[sub_off + 2], sub_snap[sub_off + 3]]),
                    u32::from_le_bytes([sub_snap[sub_off + 4], sub_snap[sub_off + 5], sub_snap[sub_off + 6], sub_snap[sub_off + 7]]),
                    u32::from_le_bytes([sub_snap[sub_off + 8], sub_snap[sub_off + 9], sub_snap[sub_off + 10], sub_snap[sub_off + 11]]),
                    u32::from_le_bytes([sub_snap[sub_off + 12], sub_snap[sub_off + 13], sub_snap[sub_off + 14], sub_snap[sub_off + 15]]),
                ];
                if let Some(desc) = Rdna2BufferDesc::decode(dw4)
                    .filter(|d| is_valid_guest_resource_addr(d.base_addr, 4))
                {
                    return Some(ResolvedVsSsboSlot {
                        desc,
                        format_code: vsharp_format_code(desc.format),
                        attr_byte_off: 0,
                        instanced: false,
                    });
                }
            }
        }
    }
    let sub_ptr_from_snap = if !extra_snap.is_empty() {
        let parent_snap = if parent_ptr == vs_srt_ptr && vs_srt_ptr >= 0x10000 {
            read_cbv_snap_entry(extra_snap, PM4_VS_SRT_SNAP_KEY)
        } else {
            ud_idx_opt.and_then(|idx| read_cbv_snap_entry(extra_snap, pm4_vs_ud_ptr_snap_key(idx)))
        };
        parent_snap.and_then(|ps| {
            if parent_off + 8 <= ps.len() {
                let sp = u64::from_le_bytes([
                    ps[parent_off], ps[parent_off + 1], ps[parent_off + 2], ps[parent_off + 3],
                    ps[parent_off + 4], ps[parent_off + 5], ps[parent_off + 6], ps[parent_off + 7],
                ]);
                (sp >= 0x0001_0000 && sp < 0x0000_8000_0000_0000 && (sp & 0x3) == 0).then_some(sp)
            } else {
                None
            }
        })
    } else {
        None
    };
    let sub_ptr = if let Some(sp) = sub_ptr_from_snap {
        sp
    } else {
        let ptr_addr = parent_ptr.checked_add(parent_off as u64)?;
        let readable = if has_registered_guest_ranges() {
            is_guest_readable_cached(ptr_addr, 8)
                || (is_guest_mapped_address(ptr_addr, 8) && ensure_guest_range_readable(ptr_addr, 8))
        } else {
            ensure_guest_range_readable(ptr_addr, 8)
        };
        if !readable {
            return None;
        }
        let sp = unsafe { std::ptr::read_unaligned(ptr_addr as usize as *const u64) };
        if sp < 0x0001_0000 || sp >= 0x0000_8000_0000_0000 || (sp & 0x3) != 0 {
            return None;
        }
        sp
    };
    let vsharp_addr = sub_ptr.checked_add(sub_off as u64)?;
    let desc = read_guest_vsharp_at(vsharp_addr)?;
    Some(ResolvedVsSsboSlot {
        desc,
        format_code: vsharp_format_code(desc.format),
        attr_byte_off: 0,
        instanced: false,
    })
}

/// Fase 26: wrapper de compatibilidad sin snapshot para `SSBO_SLOT_KIND_VS_SUB_SRT`.
pub fn resolve_vs_sub_srt_slot(
    vs_ud: &[u32; GFX_USER_DATA_REG_COUNT],
    vs_srt_ptr: u64,
    arg0: i32,
    arg1: i32,
) -> Option<ResolvedVsSsboSlot> {
    resolve_vs_sub_srt_slot_with_snap(vs_ud, vs_srt_ptr, &[], arg0, arg1)
}

/// Fase 28: resuelve un slot `SSBO_SLOT_KIND_VS_SUB_SRT` (kind == 4) en Compute usando `cs_ud[0..15]`.
pub fn resolve_cs_sub_srt_slot(
    cs_ud: &[u32; USER_DATA_REG_COUNT],
    cs_srt_ptr: u64,
    arg0: i32,
    arg1: i32,
) -> Option<ResolvedVsSsboSlot> {
    if arg1 < 0 || arg1 > 4096 {
        return None;
    }
    let parent_sgpr = ((arg0 >> 16) & 0xFF) as u8;
    let parent_off = (arg0 & 0xFFFF) as u64;
    let parent_ptr = if (parent_sgpr as usize) + 2 <= USER_DATA_REG_COUNT {
        read_ud_ptr64(cs_ud, parent_sgpr as usize)
            .or_else(|| (cs_srt_ptr >= 0x10000).then_some(cs_srt_ptr))?
    } else if cs_srt_ptr >= 0x10000 {
        cs_srt_ptr
    } else {
        return None;
    };
    let ptr_addr = parent_ptr.checked_add(parent_off)?;
    let readable = if has_registered_guest_ranges() {
        is_guest_readable_cached(ptr_addr, 8)
            || (is_guest_mapped_address(ptr_addr, 8) && ensure_guest_range_readable(ptr_addr, 8))
    } else {
        ensure_guest_range_readable(ptr_addr, 8)
    };
    if !readable {
        return None;
    }
    let sub_ptr = unsafe { std::ptr::read_unaligned(ptr_addr as usize as *const u64) };
    if sub_ptr < 0x0001_0000 || sub_ptr >= 0x0000_8000_0000_0000 || (sub_ptr & 0x3) != 0 {
        return None;
    }
    let vsharp_addr = sub_ptr.checked_add(arg1 as u64)?;
    let desc = read_guest_vsharp_at(vsharp_addr)?;
    Some(ResolvedVsSsboSlot {
        desc,
        format_code: vsharp_format_code(desc.format),
        attr_byte_off: 0,
        instanced: false,
    })
}

/// Fase 31 (ABI v33): resuelve un slot `SSBO_SLOT_KIND_VS_SUB_SRT` (kind == 4) en Fragment
/// usando `ps_ud[0..31]` (sin desplazamiento `-8` de NGG VS), `ps_srt_ptr` y el snapshot `srt_bytes`.
pub fn resolve_ps_sub_srt_slot(
    ps_ud: &[u32; GFX_USER_DATA_REG_COUNT],
    ps_srt_ptr: u64,
    srt_bytes: Option<&[u8]>,
    arg0: i32,
    arg1: i32,
) -> Option<ResolvedVsSsboSlot> {
    if arg1 < 0 || arg1 > 4096 {
        return None;
    }
    let parent_sgpr = ((arg0 >> 16) & 0xFF) as u8;
    let parent_off = (arg0 & 0xFFFF) as u64;
    let sub_ptr_from_snap = if parent_sgpr == 0 {
        srt_bytes.and_then(|s| {
            let off = parent_off as usize;
            if off + 8 <= s.len() {
                let p = u64::from_le_bytes([
                    s[off], s[off + 1], s[off + 2], s[off + 3],
                    s[off + 4], s[off + 5], s[off + 6], s[off + 7],
                ]);
                (p >= 0x0001_0000 && p < 0x0000_8000_0000_0000 && (p & 0x3) == 0).then_some(p)
            } else {
                None
            }
        })
    } else {
        None
    };
    let sub_ptr = if let Some(p) = sub_ptr_from_snap {
        p
    } else {
        let parent_ptr = if (parent_sgpr as usize) + 2 <= GFX_USER_DATA_REG_COUNT {
            read_ud_ptr64(ps_ud, parent_sgpr as usize)
                .or_else(|| (parent_sgpr == 0 && ps_srt_ptr >= 0x10000).then_some(ps_srt_ptr))?
        } else if parent_sgpr == 0 && ps_srt_ptr >= 0x10000 {
            ps_srt_ptr
        } else {
            return None;
        };
        let ptr_addr = parent_ptr.checked_add(parent_off)?;
        let readable = if has_registered_guest_ranges() {
            is_guest_readable_cached(ptr_addr, 8)
                || (is_guest_mapped_address(ptr_addr, 8) && ensure_guest_range_readable(ptr_addr, 8))
        } else {
            ensure_guest_range_readable(ptr_addr, 8)
        };
        if !readable {
            return None;
        }
        let p = unsafe { std::ptr::read_unaligned(ptr_addr as usize as *const u64) };
        if p < 0x0001_0000 || p >= 0x0000_8000_0000_0000 || (p & 0x3) != 0 {
            return None;
        }
        p
    };
    let vsharp_addr = sub_ptr.checked_add(arg1 as u64)?;
    let desc = read_guest_vsharp_at(vsharp_addr)?;
    Some(ResolvedVsSsboSlot {
        desc,
        format_code: vsharp_format_code(desc.format),
        attr_byte_off: 0,
        instanced: false,
    })
}

/// Fase 26: clave de snapshot para el SRT principal de Vertex en `extra_snap`.
pub const PM4_VS_SRT_SNAP_KEY: i32 = -100;
/// Fase 33: prefijo de claves submit-time para punteros pares 64-bit en `vs_ud` (`kind:3` `VS_FETCH_TABLE`).
pub const PM4_VS_UD_PTR_SNAP_KEY_BASE: i32 = -200;
/// Fase 33: prefijo de claves submit-time para sub-SRTs de `vs_srt_ptr + parent_off` (`kind:4` `VS_SUB_SRT`).
pub const PM4_VS_SUB_SRT_SNAP_KEY_BASE: i32 = -0x1_0000;
/// Fase 26: tamano por draw del slab compacto submit-time para CBVs `PS_IND`, `VS_SRT`, `VS_UD_PTR` y `VS_SUB_SRT`.
pub const PM4_DRAW_EXTRA_SNAP_MAX_BYTES: usize = 4096;
const PM4_CBV_SNAP_ENTRY_MAX_BYTES: usize = 512;

#[inline]
pub const fn pm4_vs_ud_ptr_snap_key(ud_idx: usize) -> i32 {
    PM4_VS_UD_PTR_SNAP_KEY_BASE - (ud_idx as i32)
}

#[inline]
pub const fn pm4_vs_sub_srt_snap_key(parent_off: usize) -> i32 {
    PM4_VS_SUB_SRT_SNAP_KEY_BASE - (parent_off as i32)
}

/// Fase 26: busca una entrada `(key, len, flags, payload...)` en un slab compacto `extra_snap`.
pub fn read_cbv_snap_entry(blob: &[u8], key: i32) -> Option<&[u8]> {
    let mut off = 0usize;
    while off + 8 <= blob.len() {
        let ekey = i32::from_le_bytes([blob[off], blob[off + 1], blob[off + 2], blob[off + 3]]);
        let elen = u16::from_le_bytes([blob[off + 4], blob[off + 5]]) as usize;
        if elen == 0 && ekey == 0 {
            break;
        }
        let payload_off = off + 8;
        let payload_end = payload_off.checked_add(elen)?;
        if payload_end > blob.len() {
            break;
        }
        if ekey == key {
            return Some(&blob[payload_off..payload_end]);
        }
        let aligned = (elen + 3) & !3;
        off = payload_off.checked_add(aligned)?;
    }
    None
}

fn append_cbv_snap_entry(
    dst: &mut [u8],
    cursor: &mut usize,
    key: i32,
    src_addr: u64,
    guest_bytes: usize,
) -> bool {
    let max_copy = guest_bytes.min(PM4_CBV_SNAP_ENTRY_MAX_BYTES);
    if max_copy == 0 || src_addr < 0x0001_0000 || (src_addr & 0x3) != 0 {
        return false;
    }
    let aligned_max = (max_copy + 3) & !3;
    if *cursor + 8 + aligned_max > dst.len() {
        return false;
    }
    let copied = copy_guest_vsharp_bytes(
        src_addr,
        max_copy as u64,
        &mut dst[*cursor + 8..*cursor + 8 + max_copy],
    );
    if copied == 0 {
        return false;
    }
    let aligned = (copied + 3) & !3;
    if aligned > copied {
        dst[*cursor + 8 + copied..*cursor + 8 + aligned].fill(0);
    }
    dst[*cursor..*cursor + 4].copy_from_slice(&key.to_le_bytes());
    dst[*cursor + 4..*cursor + 6].copy_from_slice(&(copied as u16).to_le_bytes());
    dst[*cursor + 6..*cursor + 8].fill(0);
    *cursor += 8 + aligned;
    true
}

/// Fase 33: captura adaptativa (512/256/128/64/32/16 B) de tablas VS de tamano no declarado
/// (`vtable`, `fetch_table`, `sub_srt`) evitando fallo en bordes de pagina o tablas cortas.
fn append_ptr_snap_entry(
    dst: &mut [u8],
    cursor: &mut usize,
    key: i32,
    src_addr: u64,
    max_bytes: usize,
) -> bool {
    let cap = max_bytes.min(PM4_CBV_SNAP_ENTRY_MAX_BYTES);
    for &cand in &[cap, 256, 128, 64, 32, 16] {
        if cand > cap {
            continue;
        }
        if append_cbv_snap_entry(dst, cursor, key, src_addr, cand) {
            return true;
        }
    }
    false
}

/// Fase 26: copia hasta 4 CBVs de VS (`binding 2[512..1535]`, 4x1024 B) y hasta 2 SRTs de VS
/// (`binding 2[1536..1791]`, 2x512 B), priorizando snapshots submit-time sobre lectura viva.
#[allow(clippy::too_many_arguments)]
pub fn fill_vs_smem_regions(
    vs_ud: &[u32; GFX_USER_DATA_REG_COUNT],
    vs_srt_ptr: u64,
    vs_cbv_sbases: &[i8; 4],
    vs_srt_sbases: &[i8; 2],
    vs_cbv_snaps: &[&[u8]; 4],
    vs_srt_snap: &[u8],
    dst: &mut [u8],
) -> bool {
    const VS_CBV_BASE_BYTES: usize = 512 * 4;
    const VS_CBV_SLOT_BYTES: usize = 256 * 4;
    const VS_SRT_BASE_BYTES: usize = 1536 * 4;
    const VS_SRT_SLOT_BYTES: usize = 128 * 4;
    if dst.len() < VS_SRT_BASE_BYTES + VS_SRT_SLOT_BYTES * 2 {
        return false;
    }
    let mut wrote_any = false;
    for (slot, &sb) in vs_cbv_sbases.iter().enumerate() {
        if sb < 0 {
            continue;
        }
        let Some(ud_idx) = vs_sgpr_to_ud_index(sb as u8) else {
            continue;
        };
        let dst_off = VS_CBV_BASE_BYTES + slot * VS_CBV_SLOT_BYTES;
        // Fase 29: usar snapshot submit-time si `select_vs_ud_vsharp_slot` mapeo exactamente `ud_idx`
        // al slot `ud_idx / 4` (cubre tanto `ud_idx % 4 == 0` como CBVs desplazados `+2` en `s10/s14`).
        let sidx_cand = ud_idx / 4;
        let snap_slot = if sidx_cand < 4
            && select_vs_ud_vsharp_slot(vs_ud, vs_srt_ptr, sidx_cand).map(|(idx, _)| idx)
                == Some(ud_idx)
        {
            Some(sidx_cand)
        } else {
            None
        };
        if let Some(sidx) = snap_slot {
            let snap = vs_cbv_snaps[sidx];
            if !snap.is_empty() {
                let n = snap.len().min(VS_CBV_SLOT_BYTES);
                dst[dst_off..dst_off + n].copy_from_slice(&snap[..n]);
                if n < VS_CBV_SLOT_BYTES {
                    dst[dst_off + n..dst_off + VS_CBV_SLOT_BYTES].fill(0);
                }
                wrote_any = true;
                continue;
            }
        }
        let desc_opt = read_inline_vsharp_from_ud(vs_ud, ud_idx).or_else(|| {
            if sb == 0 && vs_srt_ptr >= 0x10000 {
                read_guest_vsharp_at(vs_srt_ptr)
            } else {
                None
            }
        });
        let Some(desc) = desc_opt else {
            continue;
        };
        let copied = copy_guest_vsharp_bytes(
            desc.base_addr,
            desc.byte_size().min(VS_CBV_SLOT_BYTES as u64),
            &mut dst[dst_off..dst_off + VS_CBV_SLOT_BYTES],
        );
        if copied > 0 {
            if copied < VS_CBV_SLOT_BYTES {
                dst[dst_off + copied..dst_off + VS_CBV_SLOT_BYTES].fill(0);
            }
            wrote_any = true;
        }
    }
    for (slot, &sb) in vs_srt_sbases.iter().enumerate() {
        if sb < 0 {
            continue;
        }
        let ptr = vs_sgpr_to_ud_index(sb as u8)
            .and_then(|idx| read_ud_ptr64(vs_ud, idx))
            .or_else(|| if sb == 0 || sb == 8 { (vs_srt_ptr >= 0x10000).then_some(vs_srt_ptr) } else { None });
        let Some(srt_addr) = ptr else {
            continue;
        };
        let dst_off = VS_SRT_BASE_BYTES + slot * VS_SRT_SLOT_BYTES;
        if !vs_srt_snap.is_empty() && srt_addr == vs_srt_ptr {
            let n = vs_srt_snap.len().min(VS_SRT_SLOT_BYTES);
            dst[dst_off..dst_off + n].copy_from_slice(&vs_srt_snap[..n]);
            if n < VS_SRT_SLOT_BYTES {
                dst[dst_off + n..dst_off + VS_SRT_SLOT_BYTES].fill(0);
            }
            wrote_any = true;
            continue;
        }
        let copied = copy_guest_vsharp_bytes(
            srt_addr,
            VS_SRT_SLOT_BYTES as u64,
            &mut dst[dst_off..dst_off + VS_SRT_SLOT_BYTES],
        );
        if copied > 0 {
            if copied < VS_SRT_SLOT_BYTES {
                dst[dst_off + copied..dst_off + VS_SRT_SLOT_BYTES].fill(0);
            }
            wrote_any = true;
        }
    }
    wrote_any
}

/// Fase 19: copia segura de hasta `max_bytes` de un buffer `V#` desde memoria invitada hacia `dst`
/// evitando `VirtualQuery` innecesarios cuando el mapa de rangos ya está registrado.
#[inline]
fn copy_guest_vsharp_bytes(addr: u64, guest_size: u64, dst: &mut [u8]) -> usize {
    if addr < 0x0001_0000 || guest_size == 0 || dst.is_empty() {
        return 0;
    }
    let copy_len = (guest_size as usize).min(dst.len());
    if copy_len == 0 {
        return 0;
    }
    let readable = if has_registered_guest_ranges() {
        is_guest_readable_cached(addr, copy_len)
            || (is_guest_mapped_address(addr, copy_len)
                && ensure_guest_range_readable(addr, copy_len))
    } else {
        ensure_guest_range_readable(addr, copy_len)
    };
    if !readable {
        return 0;
    }
    unsafe {
        std::ptr::copy_nonoverlapping(addr as usize as *const u8, dst.as_mut_ptr(), copy_len);
    }
    copy_len
}

/// Fase 19/26: copia hasta 4096 B de SRT/SMEM usando `is_guest_readable_cached` antes de caer a
/// `ensure_guest_range_readable`, con fallback a los SGPRs inline `USER_DATA` (64 B o 128 B).
#[inline]
fn capture_srt_snapshot_bytes(
    srt_ptr: u64,
    fallback_user_data: &[u32],
    dst: &mut [u8],
) -> usize {
    if dst.is_empty() {
        return 0;
    }
    if srt_ptr >= 0x0001_0000 && (srt_ptr & 0x3) == 0 {
        let max_len = dst.len().min(PM4_SRT_SNAP_MAX_BYTES) & !3;
        let has_ranges = has_registered_guest_ranges();
        for &cand in &[max_len, 2048, 1024, 512, 256, 128, 64] {
            let len = cand.min(max_len);
            if len < 16 {
                continue;
            }
            let readable = if has_ranges {
                is_guest_readable_cached(srt_ptr, len)
                    || (is_guest_mapped_address(srt_ptr, len)
                        && ensure_guest_range_readable(srt_ptr, len))
            } else {
                ensure_guest_range_readable(srt_ptr, len)
            };
            if readable {
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        srt_ptr as usize as *const u8,
                        dst.as_mut_ptr(),
                        len,
                    );
                }
                return len;
            }
        }
    }
    if fallback_user_data.iter().any(|&w| w != 0) {
        let bytes = (fallback_user_data.len() * 4).min(dst.len());
        let dwords = bytes / 4;
        for (i, &w) in fallback_user_data.iter().take(dwords).enumerate() {
            dst[i * 4..(i + 1) * 4].copy_from_slice(&w.to_le_bytes());
        }
        return dwords * 4;
    }
    0
}

/// Fase 18: lee un descriptor `T#` exacto (8 dwords = 32 B) en `srt_ptr + dword_offset * 4`
/// para emparejar cada slot `sampler2D[slot]` emitido por `shader-lifter` con su descriptor
/// real en la Shader Resource Table sin depender del orden heurístico del escaneo.
pub fn read_srt_tsharp_at_dword(srt_ptr: u64, dword_offset: i32) -> Option<Rdna2ImageDesc> {
    if srt_ptr < 0x0001_0000 || (srt_ptr & 0x3) != 0 || dword_offset < 0 || dword_offset > 1024 {
        return None;
    }
    let addr = srt_ptr.checked_add((dword_offset as u64).checked_mul(4)?)?;
    let readable = if has_registered_guest_ranges() {
        is_guest_readable_cached(addr, 32) || (is_guest_mapped_address(addr, 32) && ensure_guest_range_readable(addr, 32))
    } else {
        ensure_guest_range_readable(addr, 32)
    };
    if !readable {
        return None;
    }
    let mut dw8 = [0u32; 8];
    unsafe {
        std::ptr::copy_nonoverlapping(addr as usize as *const u32, dw8.as_mut_ptr(), 8);
    }
    let desc = Rdna2ImageDesc::decode(dw8)?;
    if !is_valid_guest_resource_addr(desc.base_addr, 64) {
        return None;
    }
    Some(desc)
}

/// Fase 15: copia de forma segura hasta `dst.len()` bytes de constantes SMEM/SRT desde la
/// memoria invitada (priorizando `srt_ptr` para cubrir `s_load_dword*` hasta `offset=1024+ B`,
/// y usando `fallback_user_data` de 64 B cuando la etapa no usa SRT indirecta).
pub fn copy_stage_smem_constants(
    srt_ptr: u64,
    fallback_user_data: &[u32],
    dst: &mut [u8],
) -> usize {
    if dst.is_empty() {
        return 0;
    }
    if srt_ptr >= 0x0001_0000 && (srt_ptr & 0x3) == 0 {
        // Probamos bloques decrecientes para copiar lo maximo legible sin cruzar fin de pagina.
        let max_len = dst.len().min(4096) & !3;
        for &cand in &[max_len, 2048, 1024, 512, 256, 128, 64] {
            let len = cand.min(max_len);
            if len >= 16 && ensure_guest_range_readable(srt_ptr, len) {
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        srt_ptr as usize as *const u8,
                        dst.as_mut_ptr(),
                        len,
                    );
                }
                return len;
            }
        }
    }
    // Respaldo: copiar los SGPRs de USER_DATA inline (64 B o 128 B).
    if fallback_user_data.iter().any(|&w| w != 0) {
        let bytes = (fallback_user_data.len() * 4).min(dst.len());
        let dwords = bytes / 4;
        for (i, &w) in fallback_user_data.iter().take(dwords).enumerate() {
            dst[i * 4..(i + 1) * 4].copy_from_slice(&w.to_le_bytes());
        }
        return dwords * 4;
    }
    0
}

/// Fase 19/26 (ABI v26): pre-resuelve en CPU lecturas `s_buffer_load*` estaticas de `Fragment`
/// hacia la tabla indirecta en bytes `1024..2047` (`dwords 256..511`, hasta 16 slots x 64 B)
/// de `Set 0 binding 2`.
pub fn fill_indirect_smem_table(
    srt_ptr: u64,
    srt_dwords: &[i32],
    byte_offsets: &[i32],
    dst: &mut [u8],
) -> bool {
    const TABLE_BASE: usize = 256 * 4;
    const SLOT_BYTES: usize = 16 * 4;
    let slots = srt_dwords.len().min(byte_offsets.len()).min(MAX_INDIRECT_SMEM_SLOTS);
    if slots == 0 || dst.len() < TABLE_BASE + SLOT_BYTES * slots || srt_ptr < 0x0001_0000 || (srt_ptr & 0x3) != 0 {
        return false;
    }
    let mut wrote_any = false;
    for k in 0..slots {
        let srt_dw = srt_dwords[k];
        if srt_dw < 0 {
            continue;
        }
        let dst_off = TABLE_BASE + k * SLOT_BYTES;
        dst[dst_off..dst_off + SLOT_BYTES].fill(0);
        let Some(desc_addr) = srt_ptr.checked_add((srt_dw as u64).checked_mul(4).unwrap_or(u64::MAX)) else {
            continue;
        };
        if !ensure_guest_range_readable(desc_addr, 16) {
            continue;
        }
        let mut desc = [0u32; 4];
        unsafe {
            std::ptr::copy_nonoverlapping(desc_addr as usize as *const u8, desc.as_mut_ptr() as *mut u8, 16);
        }
        let base_addr = (desc[0] as u64) | (((desc[1] & 0xFFFF) as u64) << 32);
        let off = byte_offsets[k].max(0) as u64;
        let Some(src_addr) = base_addr.checked_add(off) else {
            continue;
        };
        if src_addr < 0x0001_0000 || (src_addr & 0x3) != 0 {
            continue;
        }
        for &cand in &[SLOT_BYTES, 32usize, 16usize, 8usize, 4usize] {
            if ensure_guest_range_readable(src_addr, cand) {
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        src_addr as usize as *const u8,
                        dst.as_mut_ptr().add(dst_off),
                        cand,
                    );
                }
                wrote_any = true;
                break;
            }
        }
    }
    wrote_any
}

/// Fase 19/26 (ABI v26/v30): pre-resuelve hasta 16 slots `s_buffer_load*` de `Fragment` soportando:
/// - Prioridad 1: `extra_snap` capturado en submit-time por clave `srt_dw` (evita ring buffers efimeros)
/// - `srt_dw >= 0` con `orig_ud == 0`: `V#` en `srt_bytes[dw*4..+16]`
/// - `srt_dw >= 0` con `orig_ud = (srt_dw >> 16) > 0`: sub-SRT en `ps_ud[orig_ud..+2]` + `(srt_dw & 0xFFFF)*4`
/// - `srt_dw <= -2`: `V#` inline en `ps_ud[inline_ud..+4]` con `inline_ud = (-srt_dw - 1)`
pub fn fill_indirect_smem_table_from_snapshot(
    srt_bytes: &[u8],
    ps_ud: Option<&[u32; GFX_USER_DATA_REG_COUNT]>,
    extra_snap: &[u8],
    srt_dwords: &[i32],
    byte_offsets: &[i32],
    dst: &mut [u8],
) -> bool {
    const TABLE_BASE: usize = 256 * 4;
    const SLOT_BYTES: usize = 16 * 4;
    let slots = srt_dwords.len().min(byte_offsets.len()).min(MAX_INDIRECT_SMEM_SLOTS);
    if slots == 0 || dst.len() < TABLE_BASE + SLOT_BYTES * slots {
        return false;
    }
    let mut wrote_any = false;
    for k in 0..slots {
        let srt_dw = srt_dwords[k];
        if srt_dw == -1 {
            continue;
        }
        let dst_off = TABLE_BASE + k * SLOT_BYTES;
        dst[dst_off..dst_off + SLOT_BYTES].fill(0);
        if let Some(cbv_bytes) = read_cbv_snap_entry(extra_snap, srt_dw) {
            let off = byte_offsets[k].max(0) as usize;
            if off < cbv_bytes.len() {
                let n = (cbv_bytes.len() - off).min(SLOT_BYTES);
                dst[dst_off..dst_off + n].copy_from_slice(&cbv_bytes[off..off + n]);
                wrote_any = true;
                continue;
            }
        }
        let desc: Option<[u32; 4]> = if srt_dw <= -2 {
            let inline_ud = (-srt_dw - 1) as usize;
            ps_ud.and_then(|ud| {
                if inline_ud + 4 <= ud.len() {
                    Some([ud[inline_ud], ud[inline_ud + 1], ud[inline_ud + 2], ud[inline_ud + 3]])
                } else {
                    None
                }
            })
        } else {
            let orig_ud = ((srt_dw >> 16) & 0xFF) as usize;
            let dw = (srt_dw & 0xFFFF) as usize;
            if orig_ud == 0 {
                let desc_off = dw.saturating_mul(4);
                if desc_off.checked_add(16).map(|e| e <= srt_bytes.len()).unwrap_or(false) {
                    let mut d = [0u32; 4];
                    for (i, slot) in d.iter_mut().enumerate() {
                        let o = desc_off + i * 4;
                        *slot = u32::from_le_bytes([
                            srt_bytes[o],
                            srt_bytes[o + 1],
                            srt_bytes[o + 2],
                            srt_bytes[o + 3],
                        ]);
                    }
                    Some(d)
                } else {
                    None
                }
            } else {
                ps_ud
                    .and_then(|ud| read_ud_ptr64(ud, orig_ud))
                    .and_then(|sub_ptr| sub_ptr.checked_add((dw as u64) * 4))
                    .and_then(read_guest_vsharp_at)
                    .map(|v| v.raw)
            }
        };
        let Some(desc) = desc else {
            continue;
        };
        let base_addr = (desc[0] as u64) | (((desc[1] & 0xFFFF) as u64) << 32);
        let off = byte_offsets[k].max(0) as u64;
        let Some(src_addr) = base_addr.checked_add(off) else {
            continue;
        };
        if src_addr < 0x0001_0000 || (src_addr & 0x3) != 0 {
            continue;
        }
        for &cand in &[SLOT_BYTES, 32usize, 16usize, 8usize, 4usize] {
            let readable = if has_registered_guest_ranges() {
                is_guest_readable_cached(src_addr, cand)
                    || (is_guest_mapped_address(src_addr, cand) && ensure_guest_range_readable(src_addr, cand))
            } else {
                ensure_guest_range_readable(src_addr, cand)
            };
            if readable {
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        src_addr as usize as *const u8,
                        dst.as_mut_ptr().add(dst_off),
                        cand,
                    );
                }
                wrote_any = true;
                break;
            }
        }
    }
    wrote_any
}

/// Valida de forma barata si una direccion GPU/VRAM o heap invitada pertenece al espacio
/// mapeado sin invocar `VirtualQuery` en cada dword (se reserva `VirtualQuery` para el primer
/// descriptor valido de cada tipo por llamada).
#[inline]
fn looks_like_guest_resource_addr(addr: u64) -> bool {
    // En yotei-vk, las arenas de DirectMemory/FlexibleMemory viven en 0x10_0000_0000..0x60_0000_0000
    // y el heap invitado / imagenes mapeadas en >= 0x0001_0000.
    addr >= 0x0001_0000 && addr < 0x0000_8000_0000_0000 && (addr & 0x3) == 0
}

/// Fase 17: valida una direccion de recurso GPU (`T#`/`V#`) en O(log N) contra las regiones
/// mapeadas del invitado (incluye DirectMemory en `MEM_RESERVE`), rechazando falsos positivos
/// sin disparar `VirtualQuery`. En tests unitarios sin regiones registradas mantiene el respaldo.
#[inline]
fn is_valid_guest_resource_addr(addr: u64, min_bytes: usize) -> bool {
    if !looks_like_guest_resource_addr(addr) {
        return false;
    }
    if has_registered_guest_ranges() {
        is_guest_mapped_address(addr, min_bytes)
    } else {
        ensure_guest_range_readable(addr, min_bytes)
    }
}

/// Recorre una secuencia de dwords buscando descriptores RDNA2 `T#` (8 dwords), `V#` (4 dwords)
/// y `S#` (4 dwords), acotando el numero maximo y evitando syscalls `VirtualQuery` repetitivas.
fn scan_descriptor_words(words: &[u32], out: &mut DecodedStageResources) {
    scan_descriptor_words_filtered(words, out, &[], &[]);
}

/// Variante con filtro de punteros/slots SRT confirmados para evitar falsos `V#` inline en `user_data`.
fn scan_descriptor_words_filtered(
    words: &[u32],
    out: &mut DecodedStageResources,
    skip_vsharp_addrs: &[u64],
    skip_srt_slots: &[usize],
) {
    let mut i = 0usize;
    while i + 4 <= words.len() {
        if i + 8 <= words.len() && out.images.len() < 8 {
            let dw8 = [
                words[i],
                words[i + 1],
                words[i + 2],
                words[i + 3],
                words[i + 4],
                words[i + 5],
                words[i + 6],
                words[i + 7],
            ];
            if let Some(img) = Rdna2ImageDesc::decode(dw8) {
                if is_valid_guest_resource_addr(img.base_addr, 64) {
                    out.images.push(img);
                    i += 8;
                    continue;
                }
            }
        }
        let dw4 = [words[i], words[i + 1], words[i + 2], words[i + 3]];
        if out.buffers.len() < 8 {
            let overlaps_srt_slot = skip_srt_slots
                .iter()
                .any(|&s| s != usize::MAX && i < s + 2 && i + 4 > s);
            if !overlaps_srt_slot {
                if let Some(buf) = Rdna2BufferDesc::decode(dw4) {
                    if !skip_vsharp_addrs.contains(&buf.base_addr)
                        && is_valid_guest_resource_addr(buf.base_addr, 16)
                    {
                        out.buffers.push(buf);
                        i += 4;
                        continue;
                    }
                }
            }
        }
        if (i & 3) == 0 && out.samplers.len() < 4 {
            if let Some(samp) = Rdna2SamplerDesc::decode(dw4) {
                if (samp.clamp_x | samp.clamp_y | samp.mag_filter | samp.min_filter | samp.mip_filter) != 0
                    && ((dw4[1] >> 12) & 0x0FFF) > 0
                {
                    out.samplers.push(samp);
                    i += 4;
                    continue;
                }
            }
        }
        i += 1;
    }
}

/// Limite de bytes por transferencia `DMA_DATA` aplicada en memoria invitada (64 MiB).
const MAX_SAFE_DMA_BYTES: usize = 64 * 1024 * 1024;
/// Limite de bytes por buffer PM4 recorrido en una sola llamada (2 MiB).
const MAX_SAFE_PM4_CMD_BYTES: usize = 2 * 1024 * 1024;
/// Profundidad maxima de encadenamiento `INDIRECT_BUFFER` para evitar ciclos infinitos.
const MAX_IB_DEPTH: u32 = 128;

/// Devuelve el nombre simbolico estandar de un opcode PM4 Type-3 RDNA2.
pub fn pm4_opcode_name(opcode: u8) -> &'static str {
    match opcode {
        IT_NOP => "NOP",
        IT_SET_BASE => "SET_BASE",
        IT_CLEAR_STATE => "CLEAR_STATE",
        IT_INDEX_BUFFER_SIZE => "INDEX_BUFFER_SIZE",
        IT_DISPATCH_DIRECT => "DISPATCH_DIRECT",
        IT_DISPATCH_INDIRECT => "DISPATCH_INDIRECT",
        IT_INDIRECT_BUFFER_END => "INDIRECT_BUFFER_END",
        IT_SET_PREDICATION => "SET_PREDICATION",
        IT_COND_EXEC => "COND_EXEC",
        IT_DRAW_INDIRECT => "DRAW_INDIRECT",
        IT_DRAW_INDEX_INDIRECT => "DRAW_INDEX_INDIRECT",
        IT_INDEX_BASE => "INDEX_BASE",
        IT_DRAW_INDEX_2 => "DRAW_INDEX_2",
        IT_CONTEXT_CONTROL => "CONTEXT_CONTROL",
        IT_INDEX_TYPE => "INDEX_TYPE",
        IT_DRAW_INDEX_AUTO => "DRAW_INDEX_AUTO",
        IT_DRAW_INDEX_IMMD => "DRAW_INDEX_IMMD",
        IT_NUM_INSTANCES => "NUM_INSTANCES",
        IT_DRAW_INDEX_MULTI_AUTO => "DRAW_INDEX_MULTI_AUTO",
        IT_INDIRECT_BUFFER_CONST => "INDIRECT_BUFFER_CONST",
        IT_STRMOUT_BUFFER_UPDATE => "STRMOUT_BUFFER_UPDATE",
        IT_DRAW_INDEX_OFFSET_2 => "DRAW_INDEX_OFFSET_2",
        IT_WRITE_DATA => "WRITE_DATA",
        IT_DRAW_INDEX_INDIRECT_MULTI => "DRAW_INDEX_INDIRECT_MULTI",
        IT_MEM_SEMAPHORE => "MEM_SEMAPHORE",
        IT_WAIT_REG_MEM => "WAIT_REG_MEM",
        IT_INDIRECT_BUFFER => "INDIRECT_BUFFER",
        IT_COPY_DATA => "COPY_DATA",
        IT_PFP_SYNC_ME => "PFP_SYNC_ME",
        IT_SURFACE_SYNC => "SURFACE_SYNC",
        IT_EVENT_WRITE => "EVENT_WRITE",
        IT_EVENT_WRITE_EOP => "EVENT_WRITE_EOP",
        IT_EVENT_WRITE_EOS => "EVENT_WRITE_EOS",
        IT_RELEASE_MEM => "RELEASE_MEM",
        IT_PREAMBLE_CNTL => "PREAMBLE_CNTL",
        IT_DMA_DATA => "DMA_DATA",
        IT_ACQUIRE_MEM => "ACQUIRE_MEM",
        IT_REWIND => "REWIND",
        IT_LOAD_UCONFIG_REG => "LOAD_UCONFIG_REG",
        IT_LOAD_SH_REG => "LOAD_SH_REG",
        IT_LOAD_CONFIG_REG => "LOAD_CONFIG_REG",
        IT_LOAD_CONTEXT_REG => "LOAD_CONTEXT_REG",
        IT_LOAD_CONTEXT_REG_INDEX => "LOAD_CONTEXT_REG_INDEX",
        IT_LOAD_UCONFIG_REG_INDEX => "LOAD_UCONFIG_REG_INDEX",
        IT_SET_CONFIG_REG => "SET_CONFIG_REG",
        IT_SET_CONTEXT_REG => "SET_CONTEXT_REG",
        IT_SET_SH_REG => "SET_SH_REG",
        IT_SET_SH_REG_OFFSET => "SET_SH_REG_OFFSET",
        IT_SET_QUEUE_REG => "SET_QUEUE_REG",
        IT_SET_UCONFIG_REG => "SET_UCONFIG_REG",
        IT_SET_UCONFIG_REG_INDEX => "SET_UCONFIG_REG_INDEX",
        IT_WAIT_REG_MEM64 => "WAIT_REG_MEM64",
        IT_LOAD_SH_REG_INDEX => "LOAD_SH_REG_INDEX",
        IT_SET_CONTEXT_REG_INDEX => "SET_CONTEXT_REG_INDEX",
        _ => "UNKNOWN_PM4",
    }
}

/// Reconstruye una direccion 64-bit alineada a 256 bytes a partir de registros LO/HI de RDNA2.
///
/// En GFX10.3 tanto `CB_COLOR*_BASE` como `SPI_SHADER_PGM_LO_*` y `COMPUTE_PGM_LO` almacenan
/// la direccion fisica/virtual desplazada 8 bits a la derecha (`addr >> 8`).
#[inline]
pub fn combine_shifted_addr_256(lo: u32, hi: u32) -> u64 {
    ((u64::from(hi & 0x00FF_FFFF)) << 40) | ((u64::from(lo)) << 8)
}

/// Evento de dibujo capturado al decodificar un paquete `DRAW_*` en el DCB.
#[derive(Debug, Clone, Copy, Default)]
pub struct Pm4DrawEvent {
    /// Fase 15: numero secuencial global monotono del draw (1..N) para drenaje sin perdidas.
    pub draw_seq: u64,
    /// Fase 23 (Bloque 2): secuencia PM4 compartida con `Pm4DispatchEvent` y `Pm4GdsOp`.
    pub op_seq: u64,
    pub submit_seq: u64,
    pub opcode: u8,
    pub count: u32,
    pub instance_count: u32,
    /// Fase 25: metadatos de index buffer para `DRAW_INDEX_2` (`0x27`) / `DRAW_INDEX_OFFSET_2` (`0x35`).
    pub is_indexed: bool,
    /// `0` = `u16` (`VGT_INDEX_16`), `1` = `u32` (`VGT_INDEX_32`).
    pub index_type: u8,
    pub index_base: u64,
    /// Fase 28: numero de indices totales del index buffer (`INDEX_BUFFER_SIZE` / `DRAW_INDEX_*`).
    pub index_buffer_size: u32,
    /// Fase 26/30: soporte real de `DRAW_INDIRECT` (`0x24`), `DRAW_INDEX_INDIRECT` (`0x25`)
    /// y `DRAW_INDEX_INDIRECT_MULTI` (`0x38`).
    pub is_indirect: bool,
    pub is_multi_indirect: bool,
    pub indirect_addr: u64,
    pub indirect_args: [u32; 5],
    pub indirect_draw_count: u32,
    pub indirect_stride: u32,
    pub indirect_count_indirect: bool,
    pub indirect_count_addr: u64,
    pub cb0_base: u64,
    pub cb0_width: u32,
    pub cb0_height: u32,
    pub vs_pgm: u64,
    pub ps_pgm: u64,
    pub gs_pgm: u64,
    pub hs_pgm: u64,
    pub matched_vs_shader: bool,
    pub matched_ps_shader: bool,
    /// Topologia capturada de `VGT_PRIMITIVE_TYPE` (`0xC242`).
    pub primitive_type: u32,
    /// Fase 15/19/23: estado PM4 de blending (`CB_BLEND0..7_CONTROL`), mascara (`CB_TARGET_MASK`),
    /// culling (`PA_SU_SC_MODE_CNTL`) y bandera de clear previo por `DMA_DATA` fill sobre `cb0_base`.
    pub blend_enable: bool,
    pub cb0_blend_control: u32,
    /// Fase 23 (Bloque 2): registros crudos `CB_BLEND0..7_CONTROL` (`0xA1E0..0xA1E7`).
    pub cb_blend_controls: [u32; MAX_CB_COLOR_TARGETS],
    // Fase 21: constantes RGBA f32 de blending (`CB_BLEND_RED..ALPHA`, 0xA105..0xA108).
    pub cb_blend_constants: [f32; 4],
    pub cb0_color_write_mask: u8,
    pub cull_mode: u8,
    /// Fase 19: `PA_SU_SC_MODE_CNTL` bit 2 (`FACE`: 1 = CW, 0 = CCW) y signo negativo de
    /// `PA_CL_VPORT_YSCALE` (`0xA111`, viewport Vulkan con altura negativa).
    pub front_face_cw: bool,
    pub vport_y_flip: bool,
    /// Fase 27: viewport 0 (`PA_CL_VPORT_X/Y_SCALE/OFFSET`) y scissor (`PA_SC_*_SCISSOR`) reales.
    pub has_vport: bool,
    pub vport_xscale: f32,
    pub vport_xoffset: f32,
    pub vport_yscale: f32,
    pub vport_yoffset: f32,
    /// Fase 33: profundidad de viewport 0 (`PA_CL_VPORT_ZSCALE`/`ZOFFSET`, `0xA113`/`0xA114`) y `PA_CL_CLIP_CNTL` (`0xA204`).
    pub has_vport_z: bool,
    pub vport_zscale: f32,
    pub vport_zoffset: f32,
    pub pa_clip_cntl: u32,
    pub has_scissor: bool,
    pub scissor_tl_x: u32,
    pub scissor_tl_y: u32,
    pub scissor_br_x: u32,
    pub scissor_br_y: u32,
    pub cb0_cleared_before: bool,
    /// Fase 15: punteros SRT/SMEM 64-bit del VS y PS para enlazar constantes > 16 B.
    pub vs_srt_ptr: u64,
    pub ps_srt_ptr: u64,
    /// Conteo de descriptores RDNA2 decodificados en este draw (`VS` + `PS` + `GS`).
    pub vsharp_count: u32,
    pub tsharp_count: u32,
    pub ssharp_count: u32,
    pub srt_ptrs_followed: u32,
    /// Primer descriptor de textura `T#` valido enlazado al draw (si existe).
    pub primary_tsharp: Option<Rdna2ImageDesc>,
    /// Fase 17: lista ordenada por SRT de hasta 8 descriptores `T#` para `Set 0` binding 1 (`sampler2D[8]`).
    pub tsharps: [Option<Rdna2ImageDesc>; MAX_EVENT_TSHARPS],
    pub tsharp_slot_count: u8,
    /// Primer descriptor de buffer `V#` valido enlazado al draw (si existe).
    pub primary_vsharp: Option<Rdna2BufferDesc>,
    /// Fase 19 (ABI v14): descriptores `V#` de `USER_DATA_VS` por bloque de 4 SGPRs (`s8/s12/s16/s20`).
    pub vs_ud_vsharps: [Option<Rdna2BufferDesc>; 4],
    /// Fase 26: bloques completos de 32 SGPRs `USER_DATA` de VS y PS capturados en el momento del draw.
    pub vs_ud: [u32; GFX_USER_DATA_REG_COUNT],
    pub ps_ud: [u32; GFX_USER_DATA_REG_COUNT],
    /// Fase 22 (Bloque 1): estado crudo de los productores MRT `CB_COLOR0..7` y depth `DB_Z`
    /// por draw. Es solo telemetria: no crea superficies Vulkan ni entra en
    /// `gpu_written_surfaces`. `cb_bases[0]` coincide con `cb0_base` crudo (sin herencia).
    pub cb_bases: [u64; MAX_CB_COLOR_TARGETS],
    pub cb_infos: [u32; MAX_CB_COLOR_TARGETS],
    pub cb_widths: [u32; MAX_CB_COLOR_TARGETS],
    pub cb_heights: [u32; MAX_CB_COLOR_TARGETS],
    /// `CB_TARGET_MASK` / `CB_SHADER_MASK` crudos (default `0xF` si el registro no llego);
    /// el nibble `i` indica si el target `CBi` puede escribirse en este draw.
    pub cb_target_mask: u32,
    pub cb_shader_mask: u32,
    /// Fase 22 (Bloque 2): `CB_COLOR_CONTROL` (`0xA202`, `MODE = (v >> 4) & 7`; `0` = `CB_DISABLE`).
    pub cb_color_control: u32,
    pub db_z_read_base: u64,
    pub db_z_write_base: u64,
    pub db_stencil_read_base: u64,
    pub db_stencil_write_base: u64,
    pub db_htile_base: u64,
    pub db_z_info: u32,
    pub db_stencil_info: u32,
    pub db_depth_clear: f32,
    pub db_stencil_clear: u32,
    pub db_depth_control: u32,
    pub db_stencil_control: u32,
    pub db_stencil_ref_mask: u32,
    pub db_stencil_ref_mask_bf: u32,
    pub db_shader_control: u32,
    pub db_width: u32,
    pub db_height: u32,
    /// Fase 32 (Bloque A): mascara de clear pendiente de Depth/Stencil (bit 0 = depth, bit 1 = stencil).
    pub db_clear_mask: u8,
}

/// Evento de computo capturado al decodificar `DISPATCH_DIRECT` / `DISPATCH_INDIRECT`.
#[derive(Debug, Clone, Copy, Default)]
pub struct Pm4DispatchEvent {
    /// Fase 15: numero secuencial global monotono del dispatch (1..N) para drenaje sin perdidas.
    pub dispatch_seq: u64,
    /// Fase 19: secuencia PM4 compartida entre dispatches y ops GDS (`DMA_DATA`) para ordenar en GPU.
    pub op_seq: u64,
    pub submit_seq: u64,
    pub is_async_compute: bool,
    pub opcode: u8,
    pub is_indirect: bool,
    pub indirect_addr: u64,
    pub groups_x: u32,
    pub groups_y: u32,
    pub groups_z: u32,
    /// Fase 16: dimensiones de workgroup (`COMPUTE_NUM_THREAD_X/Y/Z`, SH `0x2E07..0x2E09`).
    pub threads_x: u32,
    pub threads_y: u32,
    pub threads_z: u32,
    /// Fase 17: registro `COMPUTE_PGM_RSRC2` (`0x2E13`) para mapear `WorkgroupId` y `LocalInvocationId`.
    pub compute_pgm_rsrc2: u32,
    pub cs_pgm: u64,
    pub matched_cs_shader: bool,
    /// Fase 15: puntero SRT/SMEM 64-bit del Compute Shader.
    pub cs_srt_ptr: u64,
    /// Fase 19: primeros 4 registros inline `COMPUTE_USER_DATA_0..3` (`s0..s3`, p. ej. base GDS en `s2`).
    pub user_data_head: [u32; 4],
    /// Fase 28: bloque completo `COMPUTE_USER_DATA_0..15` para resolver SSBOs Compute inline/sub-SRT.
    pub cs_ud: [u32; USER_DATA_REG_COUNT],
    /// Conteo de descriptores RDNA2 decodificados desde `COMPUTE_USER_DATA_*`.
    pub vsharp_count: u32,
    pub tsharp_count: u32,
    pub ssharp_count: u32,
    pub srt_ptrs_followed: u32,
    pub primary_tsharp: Option<Rdna2ImageDesc>,
    /// Fase 17: lista ordenada por SRT de hasta 8 descriptores `T#` muestreados por Compute.
    pub tsharps: [Option<Rdna2ImageDesc>; MAX_EVENT_TSHARPS],
    pub tsharp_slot_count: u8,
    pub primary_vsharp: Option<Rdna2BufferDesc>,
}

/// Fase 19: operacion GDS ordenada en cola PM4 (`DMA_DATA` fill/copy) para ejecutarse en GPU
/// intercalada con `DISPATCH_*` y `vkCmdDispatchIndirect` por `op_seq`.
#[derive(Debug, Clone, Copy)]
pub struct Pm4GdsOp {
    pub op_seq: u64,
    /// 1 = Fill GDS, 2 = Copy GDS -> Mem/IndirectArgs, 3 = Copy Mem -> GDS, 4 = Copy GDS -> GDS,
    /// 5 = Fill Mem, 6 = Write Mem, 7 = Copy Mem -> Mem.
    pub kind: u8,
    /// Fase 32 (Bloque C): bit 0 = `PM4_GDS_OP_FLAG_INDIRECT_HINT` (`mem_va` pertenece a `indirect_page_hints`).
    pub flags: u8,
    pub src_gds_off: u32,
    pub dst_gds_off: u32,
    pub src_mem_va: u64,
    pub mem_va: u64,
    pub size_bytes: u32,
    pub fill_value: u32,
    pub inline_len: u32,
    pub inline_data: [u8; 256],
}

/// Fase 32 (Bloque C): indica que `mem_va` pertenece a una pagina de buffers indirectos.
pub const PM4_GDS_OP_FLAG_INDIRECT_HINT: u8 = 1;

impl Default for Pm4GdsOp {
    fn default() -> Self {
        Self {
            op_seq: 0,
            kind: 0,
            flags: 0,
            src_gds_off: 0,
            dst_gds_off: 0,
            src_mem_va: 0,
            mem_va: 0,
            size_bytes: 0,
            fill_value: 0,
            inline_len: 0,
            inline_data: [0u8; 256],
        }
    }
}

pub const PM4_GDS_OP_FILL: u8 = 1;
pub const PM4_GDS_OP_COPY_GDS_TO_MEM: u8 = 2;
pub const PM4_GDS_OP_COPY_MEM_TO_GDS: u8 = 3;
pub const PM4_GDS_OP_COPY_GDS_TO_GDS: u8 = 4;
/// Fase 26: relleno `DMA_DATA` hacia memoria GPU (`<= 65536 B`) para mantener coherencia con `ssbo_buffer_cache_`.
pub const PM4_GDS_OP_MEM_FILL: u8 = 5;
/// Fase 26: escritura `WRITE_DATA` hacia memoria GPU (`<= 64 B`) para mantener coherencia con `ssbo_buffer_cache_`.
pub const PM4_GDS_OP_MEM_WRITE: u8 = 6;
/// Fase 28: copia `DMA_DATA` Mem -> Mem (`<= 65536 B`) para propagar SSBOs GPU-written hacia buffers indirectos.
pub const PM4_GDS_OP_MEM_COPY: u8 = 7;

/// Evento `DMA_DATA` (fill o copy) registrado durante el procesamiento de un command buffer.
#[derive(Debug, Clone, Copy, Default)]
pub struct Pm4DmaEvent {
    pub submit_seq: u64,
    pub is_fill: bool,
    pub src_or_pattern: u64,
    pub dst_addr: u64,
    pub size_bytes: u32,
    pub applied: bool,
}

/// Estado de registros de una cola PM4 (DCB grafica o ACB de computo asincrono).
#[derive(Debug, Default, Clone)]
pub struct Pm4QueueState {
    pub context_regs: BTreeMap<u32, u32>,
    pub sh_regs: BTreeMap<u32, u32>,
    pub uconfig_regs: BTreeMap<u32, u32>,
    pub config_regs: BTreeMap<u32, u32>,
    /// Fase 26 B3: ultimo bloque SH escrito para `VS_PGM` (`1=VS`, `2=VS_ALT`) y `USER_DATA_VS` (`1=VS_0`, `2=VS_ALT_0`, `3=GS_0`).
    pub last_vs_pgm_block: u8,
    pub last_vs_ud_block: u8,
    pub num_instances: u32,
    pub index_type: u32,
    pub index_base: u64,
    pub index_buffer_size: u32,
    pub dispatch_indirect_base: u64,
    pub draw_indirect_base: u64,
}

impl Pm4QueueState {
    /// Escribe una secuencia de registros en el espacio indicado (`base_reg + offset + i`).
    pub fn write_regs(target: &mut BTreeMap<u32, u32>, base_reg: u32, reg_offset: u32, values: &[u32]) {
        for (i, &val) in values.iter().enumerate() {
            let reg = base_reg.wrapping_add(reg_offset).wrapping_add(i as u32);
            target.insert(reg, val);
        }
    }

    /// Fase 26 B3: escribe un registro SH registrando el bloque VS/USER_DATA mas reciente
    /// para evitar lecturas sticky entre `VS_0`, `VS_ALT_0` y `GS_0`.
    pub fn record_sh_reg(&mut self, abs_reg: u32, val: u32) {
        self.sh_regs.insert(abs_reg, val);
        if val == 0 {
            return;
        }
        if abs_reg == REG_SPI_SHADER_PGM_LO_VS || abs_reg == REG_SPI_SHADER_PGM_HI_VS {
            self.last_vs_pgm_block = 1;
        } else if abs_reg == REG_SPI_SHADER_PGM_LO_VS_ALT || abs_reg == REG_SPI_SHADER_PGM_HI_VS_ALT {
            self.last_vs_pgm_block = 2;
        } else if abs_reg >= REG_SPI_SHADER_USER_DATA_VS_0
            && abs_reg < REG_SPI_SHADER_USER_DATA_VS_0 + GFX_USER_DATA_REG_COUNT as u32
        {
            self.last_vs_ud_block = 1;
        } else if abs_reg >= REG_SPI_SHADER_USER_DATA_VS_ALT_0
            && abs_reg < REG_SPI_SHADER_USER_DATA_VS_ALT_0 + GFX_USER_DATA_REG_COUNT as u32
        {
            self.last_vs_ud_block = 2;
        } else if abs_reg >= REG_SPI_SHADER_USER_DATA_GS_0
            && abs_reg < REG_SPI_SHADER_USER_DATA_GS_0 + GFX_USER_DATA_REG_COUNT as u32
        {
            self.last_vs_ud_block = 3;
        }
    }

    pub fn write_sh_regs(&mut self, reg_offset: u32, values: &[u32]) {
        for (i, &val) in values.iter().enumerate() {
            let reg = PM4_SH_REG_BASE.wrapping_add(reg_offset).wrapping_add(i as u32);
            self.record_sh_reg(reg, val);
        }
    }

    /// Reconstruye la direccion base de `CB_COLOR0` (GFX10.3 real `0xA318` + `0xA394`).
    pub fn cb0_base_addr(&self) -> u64 {
        if let Some(&lo) = self.context_regs.get(&REG_CB_COLOR0_BASE) {
            if lo != 0 {
                let hi = self
                    .context_regs
                    .get(&REG_CB_COLOR0_BASE_EXT)
                    .copied()
                    .unwrap_or(0);
                return combine_shifted_addr_256(lo, hi);
            }
        }
        if let Some(&lo_oberon) = self.context_regs.get(&REG_CB_COLOR0_BASE_OBERON) {
            if lo_oberon != 0 {
                return combine_shifted_addr_256(lo_oberon, 0);
            }
        }
        0
    }

    /// Reconstruye la direccion base de Depth Buffer (`DB_Z`): primero la de escritura
    /// (`DB_Z_WRITE_BASE` `0xA014` + `0xA01C`) y luego la de lectura (`0xA012` + `0xA01A`),
    /// con respaldo Oberon (`0xA028`/`0xA027`/`0xA031`).
    /// Fase 22: offsets GFX10.3 corregidos (`0xA010` es `DB_Z_INFO`, no una direccion).
    pub fn db_z_base_addr(&self) -> u64 {
        for &(lo_reg, hi_reg) in &[
            (REG_DB_Z_WRITE_BASE, REG_DB_Z_WRITE_BASE_EXT),
            (REG_DB_Z_READ_BASE, REG_DB_Z_READ_BASE_EXT),
        ] {
            if let Some(&lo) = self.context_regs.get(&lo_reg) {
                if lo != 0 {
                    let hi = self.context_regs.get(&hi_reg).copied().unwrap_or(0);
                    return combine_shifted_addr_256(lo, hi);
                }
            }
        }
        for &reg in &[
            REG_DB_Z_WRITE_BASE_OBERON,
            REG_DB_Z_READ_BASE_OBERON,
            REG_DB_HTILE_BASE_OBERON,
        ] {
            if let Some(&lo) = self.context_regs.get(&reg) {
                if lo != 0 {
                    return combine_shifted_addr_256(lo, 0);
                }
            }
        }
        0
    }

    /// Fase 22 (Bloque 1): direccion base de `CB_COLOR<idx>` en GFX10.3
    /// (`0xA318 + idx*0x0F` + `BASE_EXT`). El respaldo Oberon solo existe para `idx <= 2`
    /// (`0xA04B`/`0xA05A`/`0xA069`); para `idx >= 3` no se extrapola porque `0xA04B + idx*0x0F`
    /// colisionaria con `CB_TARGET_MASK` (`0xA08E`) y `CB_SHADER_MASK` (`0xA08F`).
    pub fn cb_color_base_addr(&self, idx: usize) -> u64 {
        if idx >= MAX_CB_COLOR_TARGETS {
            return 0;
        }
        if let Some(&lo) = self.context_regs.get(&reg_cb_color_base(idx)) {
            if lo != 0 {
                let hi = self
                    .context_regs
                    .get(&reg_cb_color_base_ext(idx))
                    .copied()
                    .unwrap_or(0);
                return combine_shifted_addr_256(lo, hi);
            }
        }
        const OBERON_BASE: [u32; 3] = [
            REG_CB_COLOR0_BASE_OBERON,
            REG_CB_COLOR1_BASE_OBERON,
            REG_CB_COLOR2_BASE_OBERON,
        ];
        if idx < OBERON_BASE.len() {
            if let Some(&lo_oberon) = self.context_regs.get(&OBERON_BASE[idx]) {
                if lo_oberon != 0 {
                    return combine_shifted_addr_256(lo_oberon, 0);
                }
            }
        }
        0
    }

    /// Fase 22/23: `CB_COLOR<idx>_INFO` crudo en GFX10/GFX10.3 (bits [6:2] = formato, [10:8] = number_type, [12:11] = comp_swap; `0` = target inactivo).
    pub fn cb_color_info(&self, idx: usize) -> u32 {
        if idx >= MAX_CB_COLOR_TARGETS {
            return 0;
        }
        self.context_regs
            .get(&reg_cb_color_info(idx))
            .copied()
            .unwrap_or(0)
    }

    /// Fase 22: `CB_COLOR<idx>_PITCH` crudo.
    pub fn cb_color_pitch(&self, idx: usize) -> u32 {
        if idx >= MAX_CB_COLOR_TARGETS {
            return 0;
        }
        self.context_regs
            .get(&reg_cb_color_pitch(idx))
            .copied()
            .unwrap_or(0)
    }

    /// Fase 22: `CB_COLOR<idx>_SLICE` crudo.
    pub fn cb_color_slice(&self, idx: usize) -> u32 {
        if idx >= MAX_CB_COLOR_TARGETS {
            return 0;
        }
        self.context_regs
            .get(&reg_cb_color_slice(idx))
            .copied()
            .unwrap_or(0)
    }

    /// Fase 22: dimensiones `(width, height)` de `CB_COLOR<idx>` desde `ATTRIB2` (misma
    /// codificacion que `cb0_dimensions`, sin respaldo de scissor). `(0, 0)` si no llego.
    pub fn cb_color_dimensions(&self, idx: usize) -> (u32, u32) {
        if idx >= MAX_CB_COLOR_TARGETS {
            return (0, 0);
        }
        if let Some(&attr2) = self.context_regs.get(&reg_cb_color_attrib2(idx)) {
            let h = (attr2 & 0x3FFF) + 1;
            let w = ((attr2 >> 14) & 0x3FFF) + 1;
            if w > 1 && h > 1 && w <= 16384 && h <= 16384 {
                return (w, h);
            }
        }
        if let Some(&attr2) = self.context_regs.get(&reg_cb_color_attrib2_legacy(idx)) {
            let w = (attr2 & 0x3FFF) + 1;
            let h = ((attr2 >> 14) & 0x3FFF) + 1;
            if w > 1 && h > 1 && w <= 16384 && h <= 16384 {
                return (w, h);
            }
        }
        (0, 0)
    }

    fn db_base_from(&self, lo_reg: u32, hi_reg: u32, oberon_reg: u32) -> u64 {
        if let Some(&lo) = self.context_regs.get(&lo_reg) {
            if lo != 0 {
                let hi = self.context_regs.get(&hi_reg).copied().unwrap_or(0);
                return combine_shifted_addr_256(lo, hi);
            }
        }
        if let Some(&lo_oberon) = self.context_regs.get(&oberon_reg) {
            if lo_oberon != 0 {
                return combine_shifted_addr_256(lo_oberon, 0);
            }
        }
        0
    }

    /// Fase 22: base `DB_Z` de lectura (`0xA012` + `0xA01A`; respaldo Oberon `0xA027`).
    pub fn db_z_read_base_addr(&self) -> u64 {
        self.db_base_from(
            REG_DB_Z_READ_BASE,
            REG_DB_Z_READ_BASE_EXT,
            REG_DB_Z_READ_BASE_OBERON,
        )
    }

    /// Fase 22: base `DB_Z` de escritura (`0xA014` + `0xA01C`; respaldo Oberon `0xA028`).
    pub fn db_z_write_base_addr(&self) -> u64 {
        self.db_base_from(
            REG_DB_Z_WRITE_BASE,
            REG_DB_Z_WRITE_BASE_EXT,
            REG_DB_Z_WRITE_BASE_OBERON,
        )
    }

    /// Fase 22: base `DB_HTILE_DATA_BASE` (`0xA005` + `0xA01E`; respaldo Oberon `0xA031`).
    pub fn db_htile_base_addr(&self) -> u64 {
        self.db_base_from(
            REG_DB_HTILE_DATA_BASE,
            REG_DB_HTILE_DATA_BASE_EXT,
            REG_DB_HTILE_BASE_OBERON,
        )
    }

    /// Fase 22: `DB_Z_INFO` crudo (bits [2:0] = `FORMAT`; en GFX10.3 `1` = `Z_16`, `2` = `Z_24`,
    /// `3` = `Z_32_FLOAT`, `4` = `Z_16_FLOAT`; `0` = invalido).
    pub fn db_z_info(&self) -> u32 {
        self.context_regs.get(&REG_DB_Z_INFO).copied().unwrap_or(0)
    }

    /// Fase 32 (Bloque A): `DB_RENDER_CONTROL` (`0xA000`, bit 0 = `DEPTH_CLEAR_ENABLE`, bit 1 = `STENCIL_CLEAR_ENABLE`).
    pub fn db_render_control(&self) -> u32 {
        self.context_regs
            .get(&REG_DB_RENDER_CONTROL)
            .copied()
            .unwrap_or(0)
    }

    /// Fase 22: `DB_DEPTH_CONTROL` crudo (bit 1 = `Z_ENABLE`, bit 2 = `Z_WRITE_ENABLE`).
    pub fn db_depth_control(&self) -> u32 {
        self.context_regs
            .get(&REG_DB_DEPTH_CONTROL)
            .copied()
            .unwrap_or(0)
    }

    /// Fase 25: base `DB_STENCIL` de lectura (`0xA013` + `0xA01B`).
    pub fn db_stencil_read_base_addr(&self) -> u64 {
        self.db_base_from(REG_DB_STENCIL_READ_BASE, REG_DB_STENCIL_READ_BASE_EXT, 0)
    }

    /// Fase 25: base `DB_STENCIL` de escritura (`0xA015` + `0xA01D`).
    pub fn db_stencil_write_base_addr(&self) -> u64 {
        self.db_base_from(REG_DB_STENCIL_WRITE_BASE, REG_DB_STENCIL_WRITE_BASE_EXT, 0)
    }

    /// Fase 25: `DB_STENCIL_INFO` crudo (`0xA011`, bits `[2:0]` = `FORMAT`, `1` = `STENCIL_8`).
    pub fn db_stencil_info(&self) -> u32 {
        self.context_regs
            .get(&REG_DB_STENCIL_INFO)
            .copied()
            .unwrap_or(0)
    }

    /// Fase 25: `DB_DEPTH_CLEAR` (`0xA00B`, IEEE f32). Default `0.0` (reversed-Z `GEQUAL`).
    pub fn db_depth_clear(&self) -> f32 {
        if let Some(&bits) = self.context_regs.get(&REG_DB_DEPTH_CLEAR) {
            let v = f32::from_bits(bits);
            if v.is_finite() {
                return v.clamp(0.0, 1.0);
            }
        }
        0.0
    }

    /// Fase 25: `DB_STENCIL_CLEAR` (`0xA00A`, byte bajo).
    pub fn db_stencil_clear(&self) -> u32 {
        self.context_regs
            .get(&REG_DB_STENCIL_CLEAR)
            .copied()
            .unwrap_or(0)
            & 0xFF
    }

    /// Fase 25: `DB_STENCIL_CONTROL` (`0xA10B`).
    pub fn db_stencil_control(&self) -> u32 {
        self.context_regs
            .get(&REG_DB_STENCIL_CONTROL)
            .copied()
            .unwrap_or(0)
    }

    /// Fase 25: `DB_STENCILREFMASK` (`0xA10C`, front).
    pub fn db_stencil_ref_mask(&self) -> u32 {
        self.context_regs
            .get(&REG_DB_STENCILREFMASK)
            .copied()
            .unwrap_or(0x00FF_FF00)
    }

    /// Fase 25: `DB_STENCILREFMASK_BF` (`0xA10D`, back).
    pub fn db_stencil_ref_mask_bf(&self) -> u32 {
        self.context_regs
            .get(&REG_DB_STENCILREFMASK_BF)
            .copied()
            .unwrap_or(0x00FF_FF00)
    }

    /// Fase 25: `DB_SHADER_CONTROL` (`0xA203`, bit 0 = `Z_EXPORT_ENABLE`).
    pub fn db_shader_control(&self) -> u32 {
        self.context_regs
            .get(&REG_DB_SHADER_CONTROL)
            .copied()
            .unwrap_or(0)
    }

    /// Fase 22: `DB_DEPTH_SIZE` crudo.
    pub fn db_depth_size(&self) -> u32 {
        self.context_regs
            .get(&REG_DB_DEPTH_SIZE)
            .copied()
            .unwrap_or(0)
    }

    /// Fase 22: `DB_DEPTH_SLICE` crudo.
    pub fn db_depth_slice(&self) -> u32 {
        self.context_regs
            .get(&REG_DB_DEPTH_SLICE)
            .copied()
            .unwrap_or(0)
    }

    /// Fase 22/24: dimensiones `(width, height)` del depth buffer desde `DB_DEPTH_SIZE_XY`
    /// Oberon (`0xA007`, escrito por el guest en PS5 / `AGC_V11_BANK0_REGS`) con respaldo GFX9
    /// (`0xA00F`). Salta valores `0` (default V11) para evitar falsos `1x1`. `(0, 0)` si no hay
    /// dimensiones validas.
    pub fn db_dimensions(&self) -> (u32, u32) {
        for &reg in &[REG_DB_DEPTH_SIZE_XY_OBERON, REG_DB_DEPTH_SIZE_XY] {
            if let Some(&v) = self.context_regs.get(&reg) {
                if v == 0 {
                    continue;
                }
                let w = (v & 0x7FFF) + 1;
                let h = ((v >> 16) & 0x7FFF) + 1;
                if w > 1 && h > 1 && w <= 16384 && h <= 16384 {
                    return (w, h);
                }
            }
        }
        (0, 0)
    }

    /// Reconstruye dimensiones `(width, height)` activas desde `CB_COLOR0_ATTRIB2` o scissor
    /// GFX10.3 (`0xA095`/`0xA091`/`0xA00D`).
    pub fn cb0_dimensions(&self) -> (u32, u32) {
        // En PS5 Oberon / GFX10.3, `CB_COLOR0_ATTRIB2` (`0xA3B0`, p. ej. `0x03bfc86f` = 3840x2160)
        // codifica `MIP0_WIDTH[27:14]` y `MIP0_HEIGHT[13:0]` (menos 1).
        if let Some(&attr2) = self.context_regs.get(&REG_CB_COLOR0_ATTRIB2) {
            let h = (attr2 & 0x3FFF) + 1;
            let w = ((attr2 >> 14) & 0x3FFF) + 1;
            if w > 1 && h > 1 && w <= 16384 && h <= 16384 {
                return (w, h);
            }
        }
        if let Some(&attr2) = self.context_regs.get(&REG_CB_COLOR0_ATTRIB2_LEGACY) {
            let w = (attr2 & 0x3FFF) + 1;
            let h = ((attr2 >> 14) & 0x3FFF) + 1;
            if w > 1 && h > 1 && w <= 16384 && h <= 16384 {
                return (w, h);
            }
        }
        // Scissor/viewport `BR_Y[30:16]`, `BR_X[14:0]` en GFX10.3.
        for &reg in &[
            REG_PA_SC_VPORT_SCISSOR_0_BR,
            REG_PA_SC_GENERIC_SCISSOR_BR,
            REG_PA_SC_SCREEN_SCISSOR_BR,
            REG_PA_SC_VPORT_SCISSOR_0_BR_OBERON,
            REG_PA_SC_GENERIC_SCISSOR_BR_OBERON,
            REG_PA_SC_SCREEN_SCISSOR_BR_OBERON,
        ] {
            if let Some(&br) = self.context_regs.get(&reg) {
                let w = br & 0x7FFF;
                let h = (br >> 16) & 0x7FFF;
                if w > 0 && h > 0 && w <= 16384 && h <= 16384 {
                    return (w, h);
                }
            }
        }
        (0, 0)
    }

    /// Reconstruye una direccion de programa de shader desde el par `(lo_reg, hi_reg)` en espacio SH.
    pub fn shader_pgm_addr(&self, lo_reg: u32, hi_reg: u32) -> u64 {
        let Some(&lo) = self.sh_regs.get(&lo_reg) else {
            return 0;
        };
        let hi = self.sh_regs.get(&hi_reg).copied().unwrap_or(0);
        if lo == 0 && hi == 0 {
            return 0;
        }
        combine_shifted_addr_256(lo, hi)
    }

    pub fn vs_pgm(&self) -> u64 {
        let ngg_vs = self.shader_pgm_addr(REG_SPI_SHADER_PGM_LO_VS, REG_SPI_SHADER_PGM_HI_VS);
        let legacy_vs =
            self.shader_pgm_addr(REG_SPI_SHADER_PGM_LO_VS_ALT, REG_SPI_SHADER_PGM_HI_VS_ALT);
        if self.last_vs_pgm_block == 2 && legacy_vs != 0 {
            legacy_vs
        } else if ngg_vs != 0 {
            ngg_vs
        } else {
            legacy_vs
        }
    }

    pub fn ps_pgm(&self) -> u64 {
        self.shader_pgm_addr(REG_SPI_SHADER_PGM_LO_PS, REG_SPI_SHADER_PGM_HI_PS)
    }

    pub fn gs_pgm(&self) -> u64 {
        self.shader_pgm_addr(REG_SPI_SHADER_PGM_LO_GS, REG_SPI_SHADER_PGM_HI_GS)
    }

    pub fn hs_pgm(&self) -> u64 {
        self.shader_pgm_addr(REG_SPI_SHADER_PGM_LO_HS, REG_SPI_SHADER_PGM_HI_HS)
    }

    pub fn cs_pgm(&self) -> u64 {
        let primary = self.shader_pgm_addr(REG_COMPUTE_PGM_LO, REG_COMPUTE_PGM_HI);
        if primary != 0 {
            return primary;
        }
        let alt = self.shader_pgm_addr(REG_COMPUTE_PGM_LO_ALT, REG_COMPUTE_PGM_HI_ALT);
        if alt != 0 {
            alt
        } else {
            self.shader_pgm_addr(REG_COMPUTE_PGM_LO_ALT2, REG_COMPUTE_PGM_HI_ALT2)
        }
    }

    /// Devuelve el color de clear de `CB_COLOR0` si se escribio en `CLEAR_WORD0/1`.
    pub fn cb0_clear_color_rgba(&self) -> Option<[f32; 4]> {
        let w0 = self.context_regs.get(&REG_CB_COLOR0_CLEAR_WORD0).copied()?;
        let r = ((w0) & 0xFF) as f32 / 255.0;
        let g = ((w0 >> 8) & 0xFF) as f32 / 255.0;
        let b = ((w0 >> 16) & 0xFF) as f32 / 255.0;
        let a = ((w0 >> 24) & 0xFF) as f32 / 255.0;
        Some([r, g, b, a])
    }

    /// Fase 15/19: lee `CB_BLEND0_CONTROL` (`0xA1E0`) crudo.
    pub fn cb0_blend_control(&self) -> u32 {
        self.cb_blend_control(0)
    }

    /// Fase 23 (Bloque 2): lee `CB_BLEND<i>_CONTROL` (`0xA1E0..0xA1E7`) crudo.
    pub fn cb_blend_control(&self, idx: usize) -> u32 {
        if idx >= MAX_CB_COLOR_TARGETS {
            return 0;
        }
        self.context_regs
            .get(&reg_cb_blend_control(idx))
            .copied()
            .unwrap_or(0)
    }

    /// Fase 23 (Bloque 2): snapshot de `CB_BLEND0..7_CONTROL` crudos.
    pub fn cb_blend_controls(&self) -> [u32; MAX_CB_COLOR_TARGETS] {
        let mut out = [0u32; MAX_CB_COLOR_TARGETS];
        for (i, slot) in out.iter_mut().enumerate() {
            *slot = self.cb_blend_control(i);
        }
        out
    }

    /// Fase 23 (Bloque 2): indica si `CB_BLEND<i>_CONTROL` (bit 30 `ENABLE`) habilita blending
    /// y `CB_COLOR<i>_INFO` (bit 16 `BLEND_BYPASS`) no lo desactiva.
    pub fn cb_blend_enabled(&self, idx: usize) -> bool {
        let blend = self.cb_blend_control(idx);
        let cb_info = self.cb_color_info(idx);
        ((blend >> 30) & 1) != 0 && (cb_info & 0x10000) == 0
    }

    /// Fase 21: lee las constantes RGBA f32 de blending (`CB_BLEND_RED..ALPHA`, `0xA105..0xA108`).
    pub fn cb_blend_constants(&self) -> [f32; 4] {
        let read_f32 = |reg: u32| -> f32 {
            self.context_regs
                .get(&reg)
                .map(|&v| {
                    let f = f32::from_bits(v);
                    if f.is_finite() { f } else { 0.0 }
                })
                .unwrap_or(0.0)
        };
        [
            read_f32(REG_CB_BLEND_RED),
            read_f32(REG_CB_BLEND_GREEN),
            read_f32(REG_CB_BLEND_BLUE),
            read_f32(REG_CB_BLEND_ALPHA),
        ]
    }

    /// Fase 15/19: indica si `CB_BLEND0_CONTROL` (`0xA1E0`, bit 30 `ENABLE`) habilita blending
    /// y `CB_COLOR0_INFO` (`0xA31C`, bit 16 `BLEND_BYPASS`) no lo desactiva.
    pub fn cb0_blend_enabled(&self) -> bool {
        self.cb_blend_enabled(0)
    }

    /// Fase 19: mascara de escritura de `CB_TARGET_MASK` (`0xA08E`) para MRT0 (bits `[3:0]`).
    pub fn cb0_color_write_mask(&self) -> u8 {
        self.context_regs
            .get(&REG_CB_TARGET_MASK)
            .map(|&v| (v & 0xF) as u8)
            .unwrap_or(0xF)
    }

    /// Fase 15/19: decodifica `PA_SU_SC_MODE_CNTL` (`0xA205`): `0=none`, `1=front`, `2=back`, `3=both`.
    pub fn pa_cull_mode(&self) -> u8 {
        let v = self
            .context_regs
            .get(&REG_PA_SU_SC_MODE_CNTL)
            .copied()
            .unwrap_or(0);
        let cull_front = (v & 1) != 0;
        let cull_back = (v & 2) != 0;
        match (cull_front, cull_back) {
            (true, false) => 1,
            (false, true) => 2,
            (true, true) => 3,
            (false, false) => 0,
        }
    }

    /// Fase 19: `PA_SU_SC_MODE_CNTL` (`0xA205`) bit 2 (`FACE`): `true=CW`, `false=CCW`.
    pub fn pa_front_face_cw(&self) -> bool {
        self.context_regs
            .get(&REG_PA_SU_SC_MODE_CNTL)
            .map(|&v| (v & 4) != 0)
            .unwrap_or(false)
    }

    /// Fase 19: devuelve `true` si `PA_CL_VPORT_YSCALE` (`0xA111`) es negativo (flip Y estilo PS5/DX).
    pub fn pa_vport_y_flip(&self) -> bool {
        self.context_regs
            .get(&REG_PA_CL_VPORT_YSCALE)
            .map(|&v| {
                let ys = f32::from_bits(v);
                ys.is_finite() && ys < 0.0
            })
            .unwrap_or(false)
    }

    /// Fase 27: devuelve `(has_vport, xscale, xoffset, yscale, yoffset)` del viewport 0.
    pub fn pa_vport0(&self) -> (bool, f32, f32, f32, f32) {
        let read_f32 = |reg: u32| -> Option<f32> {
            let v = *self.context_regs.get(&reg)?;
            let f = f32::from_bits(v);
            f.is_finite().then_some(f)
        };
        if let (Some(xs), Some(xo), Some(ys), Some(yo)) = (
            read_f32(REG_PA_CL_VPORT_XSCALE),
            read_f32(REG_PA_CL_VPORT_XOFFSET),
            read_f32(REG_PA_CL_VPORT_YSCALE),
            read_f32(REG_PA_CL_VPORT_YOFFSET),
        ) {
            if xs.abs() >= 1.0 && ys.abs() >= 1.0 && xs.abs() <= 16384.0 && ys.abs() <= 16384.0 {
                return (true, xs, xo, ys, yo);
            }
        }
        (false, 0.0, 0.0, 0.0, 0.0)
    }

    /// Fase 33: devuelve `(has_vport_z, zscale, zoffset)` de `PA_CL_VPORT_ZSCALE`/`ZOFFSET` (`0xA113`/`0xA114`).
    pub fn pa_vport0_z(&self) -> (bool, f32, f32) {
        let read_f32 = |reg: u32| -> Option<f32> {
            let v = *self.context_regs.get(&reg)?;
            let f = f32::from_bits(v);
            f.is_finite().then_some(f)
        };
        if let (Some(zs), Some(zo)) = (
            read_f32(REG_PA_CL_VPORT_ZSCALE),
            read_f32(REG_PA_CL_VPORT_ZOFFSET),
        ) {
            return (true, zs, zo);
        }
        (false, 0.0, 0.0)
    }

    /// Fase 33: devuelve `PA_CL_CLIP_CNTL` (`0xA204`, bits DX_CLIP_SPACE_DEF/ZCLIP_NEAR_DISABLE/etc.).
    pub fn pa_clip_cntl(&self) -> u32 {
        self.context_regs
            .get(&REG_PA_CL_CLIP_CNTL)
            .copied()
            .unwrap_or(0)
    }

    /// Fase 27: devuelve `(has_scissor, tl_x, tl_y, br_x, br_y)` del scissor activo (GFX10.3/Oberon).
    pub fn pa_scissor0(&self) -> (bool, u32, u32, u32, u32) {
        const PAIRS: [(u32, u32); 6] = [
            (REG_PA_SC_VPORT_SCISSOR_0_TL, REG_PA_SC_VPORT_SCISSOR_0_BR),
            (REG_PA_SC_VPORT_SCISSOR_0_TL_OBERON, REG_PA_SC_VPORT_SCISSOR_0_BR_OBERON),
            (REG_PA_SC_GENERIC_SCISSOR_TL, REG_PA_SC_GENERIC_SCISSOR_BR),
            (REG_PA_SC_GENERIC_SCISSOR_TL_OBERON, REG_PA_SC_GENERIC_SCISSOR_BR_OBERON),
            (REG_PA_SC_SCREEN_SCISSOR_TL, REG_PA_SC_SCREEN_SCISSOR_BR),
            (REG_PA_SC_SCREEN_SCISSOR_TL_OBERON, REG_PA_SC_SCREEN_SCISSOR_BR_OBERON),
        ];
        for &(tl_reg, br_reg) in &PAIRS {
            if let Some(&br) = self.context_regs.get(&br_reg) {
                let br_x = br & 0x7FFF;
                let br_y = (br >> 16) & 0x7FFF;
                let tl = self.context_regs.get(&tl_reg).copied().unwrap_or(0);
                let tl_x = tl & 0x7FFF;
                let tl_y = (tl >> 16) & 0x7FFF;
                if br_x > tl_x && br_y > tl_y && br_x <= 16384 && br_y <= 16384 {
                    return (true, tl_x, tl_y, br_x, br_y);
                }
            }
        }
        (false, 0, 0, 0, 0)
    }

    /// Devuelve la topologia de primitivas configurada en `VGT_PRIMITIVE_TYPE` (`0xC242` o
    /// offset alternativo Oberon `0xC003`, bits `[5:0]`).
    pub fn primitive_type(&self) -> u32 {
        if let Some(&v) = self.uconfig_regs.get(&REG_VGT_PRIMITIVE_TYPE) {
            if (v & 0x3F) != 0 {
                return v & 0x3F;
            }
        }
        self.uconfig_regs
            .get(&REG_VGT_PRIMITIVE_TYPE_OBERON)
            .copied()
            .map(|v| v & 0x3F)
            .unwrap_or(0)
    }

    /// Extrae un bloque de 16 SGPRs `COMPUTE_USER_DATA_*` desde `base_reg` en espacio SH.
    pub fn read_user_data(&self, base_reg: u32) -> [u32; USER_DATA_REG_COUNT] {
        let mut out = [0u32; USER_DATA_REG_COUNT];
        for (i, slot) in out.iter_mut().enumerate() {
            *slot = self
                .sh_regs
                .get(&base_reg.wrapping_add(i as u32))
                .copied()
                .unwrap_or(0);
        }
        out
    }

    /// Fase 26: extrae un bloque de 32 SGPRs `SPI_SHADER_USER_DATA_*` para etapas graficas.
    pub fn read_gfx_user_data(&self, base_reg: u32) -> [u32; GFX_USER_DATA_REG_COUNT] {
        let mut out = [0u32; GFX_USER_DATA_REG_COUNT];
        for (i, slot) in out.iter_mut().enumerate() {
            *slot = self
                .sh_regs
                .get(&base_reg.wrapping_add(i as u32))
                .copied()
                .unwrap_or(0);
        }
        out
    }

    pub fn user_data_vs(&self) -> [u32; GFX_USER_DATA_REG_COUNT] {
        let primary = self.read_gfx_user_data(REG_SPI_SHADER_USER_DATA_VS_0);
        let alt = self.read_gfx_user_data(REG_SPI_SHADER_USER_DATA_VS_ALT_0);
        let gs = self.read_gfx_user_data(REG_SPI_SHADER_USER_DATA_GS_0);
        // Fase 26 B3: priorizar el bloque SH escrito mas recientemente para evitar residuos sticky.
        match self.last_vs_ud_block {
            1 if primary.iter().any(|&w| w != 0) => return primary,
            2 if alt.iter().any(|&w| w != 0) => return alt,
            3 if gs.iter().any(|&w| w != 0) => return gs,
            _ => {}
        }
        let ngg_vs = self.shader_pgm_addr(REG_SPI_SHADER_PGM_LO_VS, REG_SPI_SHADER_PGM_HI_VS);
        let legacy_vs =
            self.shader_pgm_addr(REG_SPI_SHADER_PGM_LO_VS_ALT, REG_SPI_SHADER_PGM_HI_VS_ALT);
        // Fase 26 B3 (ABI v29): correlacionar `user_data_vs()` con el bloque SH del `vs_pgm()` activo.
        if (self.last_vs_pgm_block == 2 || ngg_vs == 0) && legacy_vs != 0 {
            if alt.iter().any(|&w| w != 0) {
                return alt;
            }
            if primary.iter().any(|&w| w != 0) {
                return primary;
            }
        } else {
            if primary.iter().any(|&w| w != 0) {
                return primary;
            }
            if ngg_vs != 0 && gs.iter().any(|&w| w != 0) {
                // En RDNA2/PS5 (NGG / GS-merged), los USER_DATA del vertex shader viven en GS_0
                // cuando VS_0 esta en cero.
                return gs;
            }
            if alt.iter().any(|&w| w != 0) {
                return alt;
            }
        }
        // Respaldo final GS_0 -> HS_0.
        if gs.iter().any(|&w| w != 0) {
            gs
        } else {
            self.read_gfx_user_data(REG_SPI_SHADER_USER_DATA_HS_0)
        }
    }

    pub fn user_data_ps(&self) -> [u32; GFX_USER_DATA_REG_COUNT] {
        self.read_gfx_user_data(REG_SPI_SHADER_USER_DATA_PS_0)
    }

    pub fn user_data_gs(&self) -> [u32; GFX_USER_DATA_REG_COUNT] {
        self.read_gfx_user_data(REG_SPI_SHADER_USER_DATA_GS_0)
    }

    pub fn user_data_cs(&self) -> [u32; USER_DATA_REG_COUNT] {
        let primary = self.read_user_data(REG_COMPUTE_USER_DATA_0);
        if primary.iter().any(|&w| w != 0) {
            primary
        } else {
            self.read_user_data(REG_COMPUTE_USER_DATA_ALT_0)
        }
    }

    /// Fase 16: lee el tamano real del workgroup (`COMPUTE_NUM_THREAD_X/Y/Z`, registros SH
    /// `0x2E07..0x2E09` en RDNA2/GFX10.3; los bits `[15:0]` indican hilos por dimension).
    pub fn compute_num_threads(&self) -> (u32, u32, u32) {
        let tx = self
            .sh_regs
            .get(&REG_COMPUTE_NUM_THREAD_X)
            .copied()
            .map(|v| v & 0xFFFF)
            .unwrap_or(0);
        let ty = self
            .sh_regs
            .get(&REG_COMPUTE_NUM_THREAD_Y)
            .copied()
            .map(|v| v & 0xFFFF)
            .unwrap_or(0);
        let tz = self
            .sh_regs
            .get(&REG_COMPUTE_NUM_THREAD_Z)
            .copied()
            .map(|v| v & 0xFFFF)
            .unwrap_or(0);
        (tx.max(1), ty.max(1), tz.max(1))
    }

    /// Fase 17: lee `COMPUTE_PGM_RSRC2` (`0x2E13`) para conocer `user_sgpr` y `tgid_x/y/z_en`.
    pub fn compute_pgm_rsrc2(&self) -> u32 {
        self.sh_regs
            .get(&REG_COMPUTE_PGM_RSRC2)
            .copied()
            .unwrap_or(0)
    }
}

/// Resultado resumido de procesar un command buffer individual (`SubmitDcb` / `SubmitAcb`).
#[derive(Debug, Clone, Copy, Default)]
pub struct Pm4SubmitSummary {
    pub type3_packets: u32,
    pub first_opcode: u8,
    pub draws_in_submit: u32,
    pub dispatches_in_submit: u32,
    /// Numero de paquetes `RELEASE_MEM`/`EVENT_WRITE_EOP` con `int_sel != 0` ejecutados.
    pub eop_interrupts: u32,
}

/// Espacio de registros RDNA2 destino para `LOAD_*_REG_INDEX`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pm4RegSpace {
    Context,
    Sh,
    UConfig,
}

/// Maquina de estados y telemetria PM4 global compartida por DCB y ACB dentro de `AgcState`.
/// Fase 19/20/25: tamano del pool circular de snapshots inmutables de SRT/`V#` para draws.
/// En runtime se amplia a 4096 para absorber pausas de compilacion de shaders sin `snap_miss`.
#[cfg(not(test))]
pub const PM4_SNAPSHOT_POOL_LEN: usize = 4096;
#[cfg(test)]
pub const PM4_SNAPSHOT_POOL_LEN: usize = 1024;
/// Fase 25: tamano ampliado del pool circular de snapshots para dispatches Compute
/// (absorbe rafagas de compilacion de shaders sin provocar `undrained_dispatches_dropped`).
#[cfg(not(test))]
pub const PM4_DISPATCH_SNAPSHOT_POOL_LEN: usize = 16384;
#[cfg(test)]
pub const PM4_DISPATCH_SNAPSHOT_POOL_LEN: usize = 1024;
pub const PM4_SRT_SNAP_MAX_BYTES: usize = 4096;
pub const PM4_VSHARP_SNAP_MAX_BYTES: usize = 8192;
pub const PM4_INDEX_SNAP_MAX_BYTES: usize = 16384;
/// Fase 27: snapshot submit-time dedicado de 32 KiB para el `V#` de vertices dinamico en `VS_SRT`
/// (p. ej. texto UI SDF `vs=0x80003f9700`, hasta ~23 KiB por draw).
pub const PM4_VS_SRT_VB_SNAP_MAX_BYTES: usize = 32768;
/// Pool compacto (256 slots = 8 MiB) solo para draws no-indexados con VB dinamico en `VS_SRT`.
pub const PM4_VS_SRT_VB_POOL_LEN: usize = 256;

#[derive(Debug, Clone, Copy, Default)]
struct Pm4DrawSnapMeta {
    seq: u64,
    srt_len: u32,
    primary_vsharp_len: u32,
    vs_vsharp_lens: [u32; 4],
    index_len: u32,
    extra_len: u32,
    vs_srt_vb_va: u64,
    vs_srt_vb_len: u32,
    vs_srt_vb_slot: u16,
}

pub struct Pm4DrawSnapPool {
    metas: Vec<Pm4DrawSnapMeta>,
    srt: Vec<u8>,
    primary_v: Vec<u8>,
    vs_v: Vec<u8>,
    index_buf: Vec<u8>,
    extra: Vec<u8>,
    vs_srt_vb_seqs: Vec<u64>,
    vs_srt_vb: Vec<u8>,
    vs_srt_vb_cursor: usize,
}

impl std::fmt::Debug for Pm4DrawSnapPool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pm4DrawSnapPool")
            .field("slots", &self.metas.len())
            .finish()
    }
}

impl Pm4DrawSnapPool {
    fn new() -> Self {
        Self {
            metas: vec![Pm4DrawSnapMeta::default(); PM4_SNAPSHOT_POOL_LEN],
            srt: vec![0u8; PM4_SNAPSHOT_POOL_LEN * PM4_SRT_SNAP_MAX_BYTES],
            primary_v: vec![0u8; PM4_SNAPSHOT_POOL_LEN * PM4_VSHARP_SNAP_MAX_BYTES],
            vs_v: vec![0u8; PM4_SNAPSHOT_POOL_LEN * 4 * PM4_VSHARP_SNAP_MAX_BYTES],
            index_buf: vec![0u8; PM4_SNAPSHOT_POOL_LEN * PM4_INDEX_SNAP_MAX_BYTES],
            extra: vec![0u8; PM4_SNAPSHOT_POOL_LEN * PM4_DRAW_EXTRA_SNAP_MAX_BYTES],
            vs_srt_vb_seqs: vec![0u64; PM4_VS_SRT_VB_POOL_LEN],
            vs_srt_vb: vec![0u8; PM4_VS_SRT_VB_POOL_LEN * PM4_VS_SRT_VB_SNAP_MAX_BYTES],
            vs_srt_vb_cursor: 0,
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct Pm4DispatchSnapMeta {
    seq: u64,
    srt_len: u32,
    vsharp_len: u32,
}

pub struct Pm4DispatchSnapPool {
    metas: Vec<Pm4DispatchSnapMeta>,
    srt: Vec<u8>,
    v: Vec<u8>,
}

impl std::fmt::Debug for Pm4DispatchSnapPool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pm4DispatchSnapPool")
            .field("slots", &self.metas.len())
            .finish()
    }
}

impl Pm4DispatchSnapPool {
    fn new() -> Self {
        Self {
            metas: vec![Pm4DispatchSnapMeta::default(); PM4_DISPATCH_SNAPSHOT_POOL_LEN],
            srt: vec![0u8; PM4_DISPATCH_SNAPSHOT_POOL_LEN * PM4_SRT_SNAP_MAX_BYTES],
            v: vec![0u8; PM4_DISPATCH_SNAPSHOT_POOL_LEN * PM4_VSHARP_SNAP_MAX_BYTES],
        }
    }
}

#[derive(Debug, Default)]
pub struct Pm4Tracker {
    pub dcb_state: Pm4QueueState,
    pub acb_state: Pm4QueueState,
    pub submit_seq: u64,
    pub total_packets: u64,
    pub type3_packets: u64,
    pub type0_packets: u64,
    pub type2_packets: u64,
    pub nop_packets: u64,
    pub ib_followed: u64,
    pub set_context_reg_pkts: u64,
    pub set_sh_reg_pkts: u64,
    pub set_uconfig_reg_pkts: u64,
    pub set_config_reg_pkts: u64,
    pub release_mem_pkts: u64,
    pub write_data_pkts: u64,
    pub copy_data_pkts: u64,
    pub dma_fill_pkts: u64,
    pub dma_copy_pkts: u64,
    pub cond_exec_pkts: u64,
    pub cond_exec_skipped: u64,
    pub event_write_pkts: u64,
    pub acquire_mem_pkts: u64,
    pub context_control_pkts: u64,
    pub draw_count: u64,
    pub dispatch_count: u64,
    pub matched_shader_draws: u64,
    pub matched_shader_dispatches: u64,
    pub opcode_histogram: BTreeMap<u8, u64>,
    pub recent_draws: VecDeque<Pm4DrawEvent>,
    pub recent_dispatches: VecDeque<Pm4DispatchEvent>,
    pub recent_dmas: Vec<Pm4DmaEvent>,
    /// Ultimo color de clear observado en `DMA_DATA` fill o `CB_COLOR0_CLEAR_WORD0`.
    pub last_clear_rgba: Option<[f32; 4]>,
    /// Ultimo puntero de programa de shader visto (cruzado o directo).
    pub last_vs_pgm: u64,
    pub last_ps_pgm: u64,
    pub last_cs_pgm: u64,
    pub last_cb0_base: u64,
    pub last_cb0_width: u32,
    pub last_cb0_height: u32,
    /// Fase 12: telemetria y ultimos descriptores RDNA2 (`V#`/`T#`/`S#`) decodificados.
    pub vsharp_decoded_total: u64,
    pub tsharp_decoded_total: u64,
    pub ssharp_decoded_total: u64,
    pub srt_ptrs_followed_total: u64,
    pub draws_with_descriptors: u64,
    pub dispatches_with_descriptors: u64,
    pub last_primitive_type: u32,
    pub last_vsharp: Option<Rdna2BufferDesc>,
    pub last_tsharp: Option<Rdna2ImageDesc>,
    pub last_ssharp: Option<Rdna2SamplerDesc>,
    pub last_vs_user_data: [u32; GFX_USER_DATA_REG_COUNT],
    pub last_ps_user_data: [u32; GFX_USER_DATA_REG_COUNT],
    pub last_cs_user_data: [u32; USER_DATA_REG_COUNT],
    /// Fase 15: ultimos punteros SRT/SMEM 64-bit capturados por etapa y marca de DMA clear.
    pub last_vs_srt_ptr: u64,
    pub last_ps_srt_ptr: u64,
    pub last_cs_srt_ptr: u64,
    pub pending_cb0_clear_addr: u64,
    /// Fase 32 (Bloque A): mapas acotados (`<= 64`) de `HTILE -> DepthVA`, DepthVAs conocidos,
    /// flags de clear D/S pendientes por `DepthVA` (bit 0 = depth, bit 1 = stencil) y contadores `[reg, dma, cs_htile]`.
    pub known_htile_to_depth: BTreeMap<u64, u64>,
    pub known_depth_vas: HashSet<u64>,
    pub pending_db_clear_flags: BTreeMap<u64, u8>,
    /// Fase 33: mascara de clear D/S preservada de draws saltados por `floor_op`, eviccion o
    /// `advance_all_drained_to_latest` para aplicarse al siguiente draw elegible drenado en `drain_batch`.
    pub deferred_drain_db_clears: BTreeMap<u64, u8>,
    pub db_clear_hits: [u64; 3],
    /// Fase 16: direcciones VRAM de superficies escritas por GPU (CB0 o UAV de Compute)
    /// para priorizar el encadenamiento GPU-to-GPU sobre texturas vacias en RAM.
    pub gpu_written_surfaces: HashSet<u64>,
    /// Fase 29/30: paginas de 4 KiB (`va >> 12`) de buffers `V#` de Compute observadas en PM4
    /// para filtrar `MEM_FILL`/`MEM_WRITE`/`MEM_COPY` irrelevantes.
    pub gpu_ssbo_page_hints: HashSet<u64>,
    /// Fase 31: conjunto dedicado de paginas de 4 KiB para buffers indirectos (`IT_SET_BASE`,
    /// `DISPATCH_INDIRECT`, `DRAW_INDIRECT` y copias DMA relacionadas), inmune a la saturacion
    /// de `MAX_HINT_PAGES` en `gpu_ssbo_page_hints`.
    pub indirect_page_hints: HashSet<u64>,
    pub gpu_ssbo_hints_active: bool,
    /// Fase 19: memoria GDS de 64 KiB (Global Data Share) compartida para `DMA_DATA` (`0x50`).
    pub gds_mem: Vec<u8>,
    /// Fase 19 (ABI v12): generacion de escrituras CPU->GDS (`DMA_DATA`) para sincronizar `Set 0 binding 4`.
    pub gds_gen: u64,
    /// Fase 19: secuencia monotona compartida entre ops GDS y dispatches PM4.
    pub op_seq: u64,
    /// Fase 19/20: cola acotada (2048 entradas) de ops GDS (`DMA_DATA`) para ejecucion ordenada en GPU.
    pub recent_gds_ops: VecDeque<Pm4GdsOp>,
    pub gds_ops_count: u64,
    pub gds_ops_dropped: u64,
    /// Fase 20: contadores de expulsiones en los ring buffers circulares de draws/dispatches (`>= PM4_SNAPSHOT_POOL_LEN`, incluye eventos ya drenados).
    pub draws_dropped: u64,
    pub dispatches_dropped: u64,
    /// Fase 21: separacion honesta entre expulsiones historicas y eventos realmente no drenados.
    pub undrained_draws_dropped: u64,
    pub undrained_dispatches_dropped: u64,
    pub undrained_gds_ops_dropped: u64,
    pub last_drained_draw_seq: u64,
    pub last_drained_dispatch_seq: u64,
    pub last_drained_gds_op_seq: u64,
    /// Fase 25: frontera `op_seq` comun tras cualquier eviccion no drenada para evitar
    /// starvation asimetrica entre colas de distinto tamano (`4096` vs `16384` vs `2048`).
    pub min_live_op_seq: u64,
    /// Fase 27: marcadores PM4 `IT_NOP` `"FLIP"` (`0x464C_4950`) `(op_seq, fb_va)` para cierre de frame.
    pub flip_marker_count: u64,
    pub last_drained_flip_op_seq: u64,
    pub recent_flip_op_seqs: VecDeque<(u64, u64)>,
    /// Fase 19: pools circulares de snapshots inmutables (SRT/`V#`) capturados antes de EOP/RELEASE_MEM.
    pub draw_snaps: Option<Box<Pm4DrawSnapPool>>,
    pub dispatch_snaps: Option<Box<Pm4DispatchSnapPool>>,
}

/// Datos decodificados de `CB_COLOR<idx>_INFO` en GFX10/GFX10.3 (RDNA2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CbColorInfoDecoded {
    /// Bits [6:2]: formato de color (0 = invalido, 1 = 8, 2 = 16, ..., 9 = 2_10_10_10, 10 = 8_8_8_8, 12 = 16_16_16_16).
    pub format: u8,
    /// Bits [10:8]: tipo numerico (0 = UNORM, 1 = SNORM, 4 = UINT, 5 = SINT, 6 = SRGB, 7 = FLOAT).
    pub number_type: u8,
    /// Bits [12:11]: permutacion de componentes (0 = STD, 1 = ALT, 2 = STD_REV, 3 = ALT_REV).
    pub comp_swap: u8,
    /// Valor crudo original de 32 bits.
    pub raw: u32,
}

/// Decodifica `CB_COLOR<idx>_INFO` segun el layout GFX10/GFX10.3 (bits [6:2] formato, [10:8] tipo numerico, [12:11] comp_swap).
pub fn decode_cb_color_info(raw: u32) -> CbColorInfoDecoded {
    CbColorInfoDecoded {
        format: ((raw >> 2) & 0x1F) as u8,
        number_type: ((raw >> 8) & 0x07) as u8,
        comp_swap: ((raw >> 11) & 0x03) as u8,
        raw,
    }
}

impl Pm4Tracker {
    #[allow(clippy::too_many_arguments)]
    fn capture_draw_snapshot(
        &mut self,
        draw_seq: u64,
        srt_ptr: u64,
        fallback_ud: &[u32],
        primary_vsharp: Option<Rdna2BufferDesc>,
        vs_ud_vsharps: &[Option<Rdna2BufferDesc>; 4],
        vs_ud: &[u32; GFX_USER_DATA_REG_COUNT],
        ps_ud: &[u32; GFX_USER_DATA_REG_COUNT],
        vs_srt_ptr: u64,
        want_vs_srt_vb: bool,
        index_base: u64,
        index_bytes_want: usize,
    ) {
        let pool = self
            .draw_snaps
            .get_or_insert_with(|| Box::new(Pm4DrawSnapPool::new()));
        let slot = (draw_seq as usize) % PM4_SNAPSHOT_POOL_LEN;
        let srt_base = slot * PM4_SRT_SNAP_MAX_BYTES;
        let srt_len = capture_srt_snapshot_bytes(
            srt_ptr,
            fallback_ud,
            &mut pool.srt[srt_base..srt_base + PM4_SRT_SNAP_MAX_BYTES],
        );
        let pv_base = slot * PM4_VSHARP_SNAP_MAX_BYTES;
        let pv_len = if let Some(v) = primary_vsharp {
            copy_guest_vsharp_bytes(
                v.base_addr,
                v.byte_size(),
                &mut pool.primary_v[pv_base..pv_base + PM4_VSHARP_SNAP_MAX_BYTES],
            )
        } else {
            0
        };
        let mut vs_lens = [0u32; 4];
        for (k, v_opt) in vs_ud_vsharps.iter().enumerate() {
            if let Some(v) = *v_opt {
                let off = (slot * 4 + k) * PM4_VSHARP_SNAP_MAX_BYTES;
                vs_lens[k] = copy_guest_vsharp_bytes(
                    v.base_addr,
                    v.byte_size(),
                    &mut pool.vs_v[off..off + PM4_VSHARP_SNAP_MAX_BYTES],
                ) as u32;
            }
        }
        let idx_len = if index_base >= 0x10000 && index_bytes_want > 0 {
            let idx_off = slot * PM4_INDEX_SNAP_MAX_BYTES;
            copy_guest_vsharp_bytes(
                index_base,
                index_bytes_want as u64,
                &mut pool.index_buf[idx_off..idx_off + PM4_INDEX_SNAP_MAX_BYTES],
            )
        } else {
            0
        };
        let extra_off = slot * PM4_DRAW_EXTRA_SNAP_MAX_BYTES;
        let extra_dst = &mut pool.extra[extra_off..extra_off + PM4_DRAW_EXTRA_SNAP_MAX_BYTES];
        let mut extra_cur = 0usize;
        let mut vs_srt_vb_va = 0u64;
        let mut vs_srt_vb_len = 0usize;
        let mut vs_srt_vb_slot = 0u16;
        if vs_srt_ptr >= 0x0001_0000 && vs_srt_ptr != 0x0000_0080_0000_0000 {
            if append_cbv_snap_entry(extra_dst, &mut extra_cur, PM4_VS_SRT_SNAP_KEY, vs_srt_ptr, 512)
                && want_vs_srt_vb
            {
                // Fase 27: capturar snapshot submit-time (hasta 32 KiB) del V# de vertices dinamico
                // en VS_SRT solo para draws no-indexados (ej. texto UI SDF en dw_off=84 = 0x150),
                // evitando 114M escaneos bajo lock y el sesgo de elegir el mayor byte_size.
                if let Some(vs_snap) = read_cbv_snap_entry(&extra_dst[..extra_cur], PM4_VS_SRT_SNAP_KEY) {
                    let try_decode_vb = |off: usize| -> Option<Rdna2BufferDesc> {
                        if off + 16 > vs_snap.len() {
                            return None;
                        }
                        let dw4 = [
                            u32::from_le_bytes([vs_snap[off], vs_snap[off + 1], vs_snap[off + 2], vs_snap[off + 3]]),
                            u32::from_le_bytes([vs_snap[off + 4], vs_snap[off + 5], vs_snap[off + 6], vs_snap[off + 7]]),
                            u32::from_le_bytes([vs_snap[off + 8], vs_snap[off + 9], vs_snap[off + 10], vs_snap[off + 11]]),
                            u32::from_le_bytes([vs_snap[off + 12], vs_snap[off + 13], vs_snap[off + 14], vs_snap[off + 15]]),
                        ];
                        let v = Rdna2BufferDesc::decode(dw4)?;
                        let bsz = v.byte_size();
                        if v.stride >= 4
                            && bsz >= 16
                            && bsz <= PM4_VS_SRT_VB_SNAP_MAX_BYTES as u64
                            && is_valid_guest_resource_addr(v.base_addr, 16)
                        {
                            Some(v)
                        } else {
                            None
                        }
                    };
                    let mut chosen_vb = try_decode_vb(84 * 4);
                    if chosen_vb.is_none() {
                        let mut off = 0usize;
                        while off + 16 <= vs_snap.len() {
                            let dw3 = u32::from_le_bytes([
                                vs_snap[off + 12],
                                vs_snap[off + 13],
                                vs_snap[off + 14],
                                vs_snap[off + 15],
                            ]);
                            // Saltar T# (type 8..=15 en dw3[31:28], 32 bytes).
                            if (dw3 >> 28) >= 8 {
                                off += 32;
                                continue;
                            }
                            if let Some(v) = try_decode_vb(off) {
                                chosen_vb = Some(v);
                                break;
                            }
                            off += 16;
                        }
                    }
                    if let Some(vb) = chosen_vb {
                        let vb_slot = pool.vs_srt_vb_cursor % PM4_VS_SRT_VB_POOL_LEN;
                        let vb_off = vb_slot * PM4_VS_SRT_VB_SNAP_MAX_BYTES;
                        let n = copy_guest_vsharp_bytes(
                            vb.base_addr,
                            vb.byte_size(),
                            &mut pool.vs_srt_vb[vb_off..vb_off + PM4_VS_SRT_VB_SNAP_MAX_BYTES],
                        );
                        if n > 0 {
                            pool.vs_srt_vb_seqs[vb_slot] = draw_seq;
                            pool.vs_srt_vb_cursor = pool.vs_srt_vb_cursor.wrapping_add(1);
                            vs_srt_vb_va = vb.base_addr;
                            vs_srt_vb_len = n;
                            vs_srt_vb_slot = vb_slot as u16;
                        }
                    }
                }
            }
        }
        // Fase 33: prioridad #2 en `extra_snap` -> hasta 3 punteros pares 64-bit en `vs_ud` (!= `vs_srt_ptr`)
        // para `kind:3` (`VS_FETCH_TABLE`: `vtable` y `fetch_table`, hasta 512 B c/u), antes de `PS_IND`.
        let mut vs_ud_ptr_captured = 0usize;
        let mut vu = 0usize;
        let has_ranges_vs = has_registered_guest_ranges();
        while vu + 2 <= GFX_USER_DATA_REG_COUNT && vs_ud_ptr_captured < 3 {
            if vs_srt_ptr >= 0x10000 && read_ud_ptr64(vs_ud, vu) == Some(vs_srt_ptr) {
                vu += 2;
                continue;
            }
            if vu + 8 <= GFX_USER_DATA_REG_COUNT {
                let dw8 = [
                    vs_ud[vu],
                    vs_ud[vu + 1],
                    vs_ud[vu + 2],
                    vs_ud[vu + 3],
                    vs_ud[vu + 4],
                    vs_ud[vu + 5],
                    vs_ud[vu + 6],
                    vs_ud[vu + 7],
                ];
                if let Some(img) = Rdna2ImageDesc::decode(dw8) {
                    if is_valid_guest_resource_addr(img.base_addr, 64) {
                        vu += 8;
                        continue;
                    }
                }
            }
            if vu + 4 <= GFX_USER_DATA_REG_COUNT {
                if let Some(v) = read_inline_vsharp_from_ud(vs_ud, vu) {
                    let next_is_guest_ptr = read_ud_ptr64(vs_ud, vu + 2).is_some_and(|p| {
                        !has_ranges_vs
                            || is_guest_readable_cached(p, 16)
                            || is_guest_mapped_address(p, 16)
                    });
                    if v.raw[3] >= 0x8000 || v.stride > 0 || !next_is_guest_ptr {
                        vu += 4;
                        continue;
                    }
                }
            }
            if let Some(ptr) = read_ud_ptr64(vs_ud, vu) {
                if ptr != vs_srt_ptr
                    && ptr != 0x0000_0080_0000_0000
                    && (!has_ranges_vs
                        || is_guest_readable_cached(ptr, 16)
                        || is_guest_mapped_address(ptr, 16))
                    && append_ptr_snap_entry(
                        extra_dst,
                        &mut extra_cur,
                        pm4_vs_ud_ptr_snap_key(vu),
                        ptr,
                        512,
                    )
                {
                    vs_ud_ptr_captured += 1;
                }
            }
            vu += 2;
        }
        let mut u = 0usize;
        while u < GFX_USER_DATA_REG_COUNT {
            if u + 8 <= GFX_USER_DATA_REG_COUNT {
                let dw8 = [
                    ps_ud[u],
                    ps_ud[u + 1],
                    ps_ud[u + 2],
                    ps_ud[u + 3],
                    ps_ud[u + 4],
                    ps_ud[u + 5],
                    ps_ud[u + 6],
                    ps_ud[u + 7],
                ];
                if let Some(img) = Rdna2ImageDesc::decode(dw8) {
                    if is_valid_guest_resource_addr(img.base_addr, 64) {
                        u += 8;
                        continue;
                    }
                }
            }
            if u < 2 {
                u += 2;
                continue;
            }
            let mut captured_sub = false;
            if u + 2 <= GFX_USER_DATA_REG_COUNT {
                let lo = u64::from(ps_ud[u]);
                let hi = u64::from(ps_ud[u + 1]);
                if hi != 0 && hi <= 0x0000_7FFF && (lo & 0x3) == 0 {
                    let sub_ptr = (hi << 32) | lo;
                    if sub_ptr >= 0x0001_0000_0000 && sub_ptr != 0x0000_0080_0000_0000 {
                        for &dw in &[0usize, 4, 8, 12, 16, 20, 24, 28] {
                            let Some(vaddr) = sub_ptr.checked_add((dw as u64) * 4) else {
                                break;
                            };
                            if let Some(vdesc) = read_guest_vsharp_at(vaddr) {
                                let key = ((u as i32) << 16) | (dw as i32);
                                if append_cbv_snap_entry(
                                    extra_dst,
                                    &mut extra_cur,
                                    key,
                                    vdesc.base_addr,
                                    vdesc.byte_size() as usize,
                                ) {
                                    captured_sub = true;
                                }
                            }
                        }
                    }
                }
            }
            if captured_sub {
                u += 2;
                continue;
            }
            if u + 4 <= GFX_USER_DATA_REG_COUNT {
                if let Some(desc) = read_inline_vsharp_from_ud(ps_ud, u) {
                    append_cbv_snap_entry(
                        extra_dst,
                        &mut extra_cur,
                        -(u as i32 + 1),
                        desc.base_addr,
                        desc.byte_size() as usize,
                    );
                    u += 4;
                    continue;
                }
            }
            u += 2;
        }
        // Fase 33: prioridad #4 en `extra_snap` -> hasta 4 sub-SRTs de `vs_srt_ptr + parent_off`
        // (256 B c/u) para `kind:4` (`VS_SUB_SRT`), priorizando los offsets observados en VS 3D
        // (`0x58`, `0x60`, `0x98`, `0x248` que excede los 512 B de `VS_SRT`).
        if vs_srt_ptr >= 0x0001_0000 && vs_srt_ptr != 0x0000_0080_0000_0000 {
            const PRIORITY_SUB_OFFS: [usize; 4] = [0x58, 0x60, 0x98, 0x248];
            let mut captured_sub_offs = [usize::MAX; 4];
            let mut vs_sub_captured = 0usize;
            let has_ranges = has_registered_guest_ranges();
            let read_sub_ptr = |off: usize| -> Option<u64> {
                let ptr_addr = vs_srt_ptr.checked_add(off as u64)?;
                let readable = if has_ranges {
                    is_guest_readable_cached(ptr_addr, 8)
                        || (is_guest_mapped_address(ptr_addr, 8)
                            && ensure_guest_range_readable(ptr_addr, 8))
                } else {
                    ensure_guest_range_readable(ptr_addr, 8)
                };
                if !readable {
                    return None;
                }
                let sp = unsafe { std::ptr::read_unaligned(ptr_addr as usize as *const u64) };
                if sp >= 0x0001_0000
                    && sp < 0x0000_8000_0000_0000
                    && (sp & 0x3) == 0
                    && sp != 0x0000_0080_0000_0000
                    && sp != vs_srt_ptr
                {
                    Some(sp)
                } else {
                    None
                }
            };
            for &off in &PRIORITY_SUB_OFFS {
                if vs_sub_captured >= 4 {
                    break;
                }
                if let Some(sp) = read_sub_ptr(off) {
                    if (!has_ranges
                        || is_guest_readable_cached(sp, 16)
                        || is_guest_mapped_address(sp, 16))
                        && append_ptr_snap_entry(
                            extra_dst,
                            &mut extra_cur,
                            pm4_vs_sub_srt_snap_key(off),
                            sp,
                            256,
                        )
                    {
                        captured_sub_offs[vs_sub_captured] = off;
                        vs_sub_captured += 1;
                    }
                }
            }
            if vs_sub_captured < 4 {
                let mut off = 0usize;
                while off + 8 <= 512 && vs_sub_captured < 4 {
                    if !captured_sub_offs[..vs_sub_captured].contains(&off) {
                        if let Some(sp) = read_sub_ptr(off) {
                            let has_vsharp = (0..5usize).any(|k| {
                                sp.checked_add((k * 16) as u64)
                                    .and_then(read_guest_vsharp_at)
                                    .is_some()
                            });
                            if has_vsharp
                                && append_ptr_snap_entry(
                                    extra_dst,
                                    &mut extra_cur,
                                    pm4_vs_sub_srt_snap_key(off),
                                    sp,
                                    256,
                                )
                            {
                                captured_sub_offs[vs_sub_captured] = off;
                                vs_sub_captured += 1;
                            }
                        }
                    }
                    off += 8;
                }
            }
        }
        pool.metas[slot] = Pm4DrawSnapMeta {
            seq: draw_seq,
            srt_len: srt_len as u32,
            primary_vsharp_len: pv_len as u32,
            vs_vsharp_lens: vs_lens,
            index_len: idx_len as u32,
            extra_len: extra_cur as u32,
            vs_srt_vb_va,
            vs_srt_vb_len: vs_srt_vb_len as u32,
            vs_srt_vb_slot,
        };
    }

    fn capture_dispatch_snapshot(
        &mut self,
        dispatch_seq: u64,
        srt_ptr: u64,
        fallback_ud: &[u32; USER_DATA_REG_COUNT],
        primary_vsharp: Option<Rdna2BufferDesc>,
    ) {
        let pool = self
            .dispatch_snaps
            .get_or_insert_with(|| Box::new(Pm4DispatchSnapPool::new()));
        let slot = (dispatch_seq as usize) % PM4_DISPATCH_SNAPSHOT_POOL_LEN;
        let srt_base = slot * PM4_SRT_SNAP_MAX_BYTES;
        let srt_len = capture_srt_snapshot_bytes(
            srt_ptr,
            fallback_ud,
            &mut pool.srt[srt_base..srt_base + PM4_SRT_SNAP_MAX_BYTES],
        );
        let v_base = slot * PM4_VSHARP_SNAP_MAX_BYTES;
        let v_len = if let Some(v) = primary_vsharp {
            copy_guest_vsharp_bytes(
                v.base_addr,
                v.byte_size(),
                &mut pool.v[v_base..v_base + PM4_VSHARP_SNAP_MAX_BYTES],
            )
        } else {
            0
        };
        pool.metas[slot] = Pm4DispatchSnapMeta {
            seq: dispatch_seq,
            srt_len: srt_len as u32,
            vsharp_len: v_len as u32,
        };
    }

    /// Copia el snapshot inmutable de un `DRAW` si su `draw_seq` sigue vivo en el pool circular.
    #[allow(clippy::too_many_arguments)]
    pub fn copy_draw_snapshot(
        &self,
        draw_seq: u64,
        dst_srt: &mut [u8],
        vs_mubuf_slot: i32,
        dst_vsharp: &mut [u8],
        vs_smem_slot: i32,
        dst_vs_smem: &mut [u8],
    ) -> Option<(usize, usize, usize)> {
        let pool = self.draw_snaps.as_ref()?;
        let slot = (draw_seq as usize) % PM4_SNAPSHOT_POOL_LEN;
        let meta = pool.metas[slot];
        if meta.seq != draw_seq || draw_seq == 0 {
            return None;
        }
        let srt_base = slot * PM4_SRT_SNAP_MAX_BYTES;
        let srt_len = (meta.srt_len as usize).min(dst_srt.len());
        if srt_len > 0 {
            dst_srt[..srt_len].copy_from_slice(&pool.srt[srt_base..srt_base + srt_len]);
        }
        let mut v_len = 0usize;
        if !dst_vsharp.is_empty() {
            if (0..4).contains(&vs_mubuf_slot) && meta.vs_vsharp_lens[vs_mubuf_slot as usize] > 0 {
                let k = vs_mubuf_slot as usize;
                let off = (slot * 4 + k) * PM4_VSHARP_SNAP_MAX_BYTES;
                v_len = (meta.vs_vsharp_lens[k] as usize).min(dst_vsharp.len());
                dst_vsharp[..v_len].copy_from_slice(&pool.vs_v[off..off + v_len]);
            } else if meta.primary_vsharp_len > 0 {
                let pv_base = slot * PM4_VSHARP_SNAP_MAX_BYTES;
                v_len = (meta.primary_vsharp_len as usize).min(dst_vsharp.len());
                dst_vsharp[..v_len].copy_from_slice(&pool.primary_v[pv_base..pv_base + v_len]);
            }
        }
        let mut vs_smem_len = 0usize;
        if !dst_vs_smem.is_empty() && (0..4).contains(&vs_smem_slot) {
            let k = vs_smem_slot as usize;
            let raw_len = meta.vs_vsharp_lens[k] as usize;
            if raw_len > 0 {
                let off = (slot * 4 + k) * PM4_VSHARP_SNAP_MAX_BYTES;
                vs_smem_len = raw_len.min(dst_vs_smem.len());
                dst_vs_smem[..vs_smem_len].copy_from_slice(&pool.vs_v[off..off + vs_smem_len]);
            }
        }
        Some((srt_len, v_len, vs_smem_len))
    }

    /// Fase 25: copia el snapshot inmutable del index buffer capturado para un `DRAW_INDEX_*`.
    pub fn copy_draw_index_snapshot(&self, draw_seq: u64, dst_index: &mut [u8]) -> Option<usize> {
        let pool = self.draw_snaps.as_ref()?;
        let slot = (draw_seq as usize) % PM4_SNAPSHOT_POOL_LEN;
        let meta = pool.metas[slot];
        if meta.seq != draw_seq || draw_seq == 0 {
            return None;
        }
        let idx_len = (meta.index_len as usize).min(dst_index.len());
        if idx_len > 0 {
            let idx_off = slot * PM4_INDEX_SNAP_MAX_BYTES;
            dst_index[..idx_len].copy_from_slice(&pool.index_buf[idx_off..idx_off + idx_len]);
        }
        Some(idx_len)
    }

    /// Fase 25: copia bajo el mismo lock de drenaje todos los buffers del snapshot de un `DRAW`
    /// (`srt`, `primary_v`, los 4 slots `vs_v` activos e `index_buf`) para evitar `snap_miss`
    /// entre el drenaje de eventos y la compilacion de pipelines.
    #[allow(clippy::too_many_arguments)]
    pub fn copy_draw_snapshot_all(
        &self,
        draw_seq: u64,
        dst_srt: &mut [u8],
        dst_primary_v: &mut [u8],
        dst_vs_v: &mut [&mut [u8]; 4],
        dst_index: &mut [u8],
        dst_extra: &mut [u8],
    ) -> Option<(usize, usize, [usize; 4], usize, usize)> {
        let pool = self.draw_snaps.as_ref()?;
        let slot = (draw_seq as usize) % PM4_SNAPSHOT_POOL_LEN;
        let meta = pool.metas[slot];
        if meta.seq != draw_seq || draw_seq == 0 {
            return None;
        }
        let srt_len = (meta.srt_len as usize).min(dst_srt.len());
        if srt_len > 0 {
            let srt_base = slot * PM4_SRT_SNAP_MAX_BYTES;
            dst_srt[..srt_len].copy_from_slice(&pool.srt[srt_base..srt_base + srt_len]);
        }
        let pv_len = (meta.primary_vsharp_len as usize).min(dst_primary_v.len());
        if pv_len > 0 {
            let pv_base = slot * PM4_VSHARP_SNAP_MAX_BYTES;
            dst_primary_v[..pv_len].copy_from_slice(&pool.primary_v[pv_base..pv_base + pv_len]);
        }
        let mut vs_lens = [0usize; 4];
        for (k, dst_k) in dst_vs_v.iter_mut().enumerate() {
            let raw_len = meta.vs_vsharp_lens[k] as usize;
            let n = raw_len.min(dst_k.len());
            if n > 0 {
                let off = (slot * 4 + k) * PM4_VSHARP_SNAP_MAX_BYTES;
                dst_k[..n].copy_from_slice(&pool.vs_v[off..off + n]);
                vs_lens[k] = n;
            }
        }
        let idx_len = (meta.index_len as usize).min(dst_index.len());
        if idx_len > 0 {
            let idx_off = slot * PM4_INDEX_SNAP_MAX_BYTES;
            dst_index[..idx_len].copy_from_slice(&pool.index_buf[idx_off..idx_off + idx_len]);
        }
        let extra_len = (meta.extra_len as usize).min(dst_extra.len());
        if extra_len > 0 {
            let extra_off = slot * PM4_DRAW_EXTRA_SNAP_MAX_BYTES;
            dst_extra[..extra_len].copy_from_slice(&pool.extra[extra_off..extra_off + extra_len]);
        }
        Some((srt_len, pv_len, vs_lens, idx_len, extra_len))
    }

    /// Fase 27: copia el snapshot submit-time (hasta 32 KiB) del `V#` de vertices en `VS_SRT`.
    pub fn copy_draw_vs_srt_vb_snapshot(&self, draw_seq: u64, dst_vb: &mut [u8]) -> Option<(u64, usize)> {
        let pool = self.draw_snaps.as_ref()?;
        let slot = (draw_seq as usize) % PM4_SNAPSHOT_POOL_LEN;
        let meta = pool.metas[slot];
        if meta.seq != draw_seq || draw_seq == 0 || meta.vs_srt_vb_va < 0x10000 || meta.vs_srt_vb_len == 0 {
            return None;
        }
        let vb_slot = meta.vs_srt_vb_slot as usize;
        if vb_slot >= PM4_VS_SRT_VB_POOL_LEN || pool.vs_srt_vb_seqs[vb_slot] != draw_seq {
            return None;
        }
        let n = (meta.vs_srt_vb_len as usize).min(dst_vb.len());
        if n > 0 {
            let off = vb_slot * PM4_VS_SRT_VB_SNAP_MAX_BYTES;
            dst_vb[..n].copy_from_slice(&pool.vs_srt_vb[off..off + n]);
        }
        Some((meta.vs_srt_vb_va, n))
    }

    /// Copia el snapshot inmutable de un `DISPATCH` si su `dispatch_seq` sigue vivo en el pool circular.
    pub fn copy_dispatch_snapshot(
        &self,
        dispatch_seq: u64,
        dst_srt: &mut [u8],
        dst_vsharp: &mut [u8],
    ) -> Option<(usize, usize)> {
        let pool = self.dispatch_snaps.as_ref()?;
        let slot = (dispatch_seq as usize) % PM4_DISPATCH_SNAPSHOT_POOL_LEN;
        let meta = pool.metas[slot];
        if meta.seq != dispatch_seq || dispatch_seq == 0 {
            return None;
        }
        let srt_base = slot * PM4_SRT_SNAP_MAX_BYTES;
        let srt_len = (meta.srt_len as usize).min(dst_srt.len());
        if srt_len > 0 {
            dst_srt[..srt_len].copy_from_slice(&pool.srt[srt_base..srt_base + srt_len]);
        }
        let v_base = slot * PM4_VSHARP_SNAP_MAX_BYTES;
        let v_len = (meta.vsharp_len as usize).min(dst_vsharp.len());
        if v_len > 0 {
            dst_vsharp[..v_len].copy_from_slice(&pool.v[v_base..v_base + v_len]);
        }
        Some((srt_len, v_len))
    }

    /// Decodifica y ejecuta un command buffer PM4 en memoria invitada.
    ///
    /// `has_shader_fn` permite cruzar direcciones de programa RDNA2 (reconstruidas desde
    /// `SPI_SHADER_PGM_*` / `COMPUTE_PGM_*`) con el catalogo de shaders reales registrados
    /// en `AgcState` mediante `libSceAgc::f3dg2CSgRKY`.
    pub fn process_guest_command_buffer<F>(
        &mut self,
        cmd_addr: u64,
        size_bytes: u32,
        is_async_compute: bool,
        elapsed_ticks: u64,
        has_shader_fn: &F,
    ) -> Pm4SubmitSummary
    where
        F: Fn(u64) -> bool,
    {
        self.submit_seq = self.submit_seq.saturating_add(1);
        let mut visited: HashSet<(u64, u32)> = HashSet::new();
        let mut summary = Pm4SubmitSummary::default();
        self.process_guest_cb_depth(
            cmd_addr,
            size_bytes,
            is_async_compute,
            elapsed_ticks,
            0,
            &mut visited,
            &mut summary,
            has_shader_fn,
        );
        summary
    }

    #[allow(clippy::too_many_arguments)]
    fn process_guest_cb_depth<F>(
        &mut self,
        cmd_addr: u64,
        size_bytes: u32,
        is_async_compute: bool,
        elapsed_ticks: u64,
        depth: u32,
        visited: &mut HashSet<(u64, u32)>,
        summary: &mut Pm4SubmitSummary,
        has_shader_fn: &F,
    ) where
        F: Fn(u64) -> bool,
    {
        if cmd_addr == 0 || size_bytes < 4 || depth > MAX_IB_DEPTH {
            return;
        }
        let clamped_bytes = (size_bytes as usize).min(MAX_SAFE_PM4_CMD_BYTES) & !3;
        if clamped_bytes < 4 || !visited.insert((cmd_addr, clamped_bytes as u32)) {
            return;
        }
        // Validamos antes de leer memoria invitada para evitar AV bajo Mutex<HleDispatcher>.
        if !ensure_guest_range_readable(cmd_addr, clamped_bytes) {
            return;
        }
        let dword_count = clamped_bytes / 4;
        let mut words = vec![0u32; dword_count];
        unsafe {
            std::ptr::copy_nonoverlapping(
                cmd_addr as usize as *const u32,
                words.as_mut_ptr(),
                dword_count,
            );
        }
        self.process_slice_depth(
            &words,
            is_async_compute,
            elapsed_ticks,
            depth,
            visited,
            summary,
            has_shader_fn,
        );
    }

    /// Decodifica y ejecuta un slice de dwords PM4 (util tanto para buffers invitados como tests).
    pub fn process_words<F>(
        &mut self,
        words: &[u32],
        is_async_compute: bool,
        elapsed_ticks: u64,
        has_shader_fn: &F,
    ) -> Pm4SubmitSummary
    where
        F: Fn(u64) -> bool,
    {
        self.submit_seq = self.submit_seq.saturating_add(1);
        let mut visited: HashSet<(u64, u32)> = HashSet::new();
        let mut summary = Pm4SubmitSummary::default();
        self.process_slice_depth(
            words,
            is_async_compute,
            elapsed_ticks,
            0,
            &mut visited,
            &mut summary,
            has_shader_fn,
        );
        summary
    }

    #[allow(clippy::too_many_arguments)]
    fn process_slice_depth<F>(
        &mut self,
        words: &[u32],
        is_async_compute: bool,
        elapsed_ticks: u64,
        depth: u32,
        visited: &mut HashSet<(u64, u32)>,
        summary: &mut Pm4SubmitSummary,
        has_shader_fn: &F,
    ) where
        F: Fn(u64) -> bool,
    {
        let mut idx = 0usize;
        let len = words.len();

        while idx < len {
            let hdr = words[idx];
            if hdr == 0 {
                // Relleno 0x0000_0000: avanzar 1 dword de forma segura.
                idx += 1;
                continue;
            }
            let pkt_type = hdr >> 30;
            match pkt_type {
                3 => {
                    // PM4 Type-3:
                    //   bits[29:16] = count_field
                    //   bits[15:8]  = IT_OPCODE
                    // Si `count_field == 0x3FFF` (p. ej. 0xFFFF_1000), es un NOP de 1 dword.
                    let opcode = ((hdr >> 8) & 0xFF) as u8;
                    let count_field = (hdr >> 16) & 0x3FFF;
                    let payload_dwords = if count_field == 0x3FFF {
                        0usize
                    } else {
                        (count_field as usize) + 1
                    };
                    let total_dwords = 1 + payload_dwords;
                    if idx + total_dwords > len {
                        // Paquete truncado al final del buffer: detenerse sin panic.
                        break;
                    }
                    let payload = &words[idx + 1..idx + total_dwords];
                    self.total_packets = self.total_packets.saturating_add(1);
                    self.type3_packets = self.type3_packets.saturating_add(1);
                    summary.type3_packets = summary.type3_packets.saturating_add(1);
                    if summary.first_opcode == 0 {
                        summary.first_opcode = opcode;
                    }
                    *self.opcode_histogram.entry(opcode).or_insert(0) += 1;

                    // Evaluacion de `IT_COND_EXEC (0x22)` en RDNA2:
                    // payload = [addr_lo, addr_hi, reserved, exec_count].
                    // Si el dword condicional en memoria invitada vale 0, se omiten los
                    // `exec_count` dwords siguientes del mismo stream de comandos; si la lectura
                    // no es segura, ejecutamos el bloque para no perder draws ni sincronizacion.
                    if opcode == IT_COND_EXEC && payload.len() >= 4 {
                        self.cond_exec_pkts = self.cond_exec_pkts.saturating_add(1);
                        let cond_addr =
                            (u64::from(payload[1]) << 32) | (u64::from(payload[0]) & !3u64);
                        let exec_count = (payload[3] & 0x3FFF) as usize;
                        let skip_block = if cond_addr >= 0x10000
                            && ensure_guest_range_readable(cond_addr, 4)
                        {
                            unsafe {
                                std::ptr::read_unaligned(cond_addr as usize as *const u32) == 0
                            }
                        } else {
                            false
                        };
                        idx += total_dwords;
                        if skip_block {
                            self.cond_exec_skipped = self.cond_exec_skipped.saturating_add(1);
                            idx = idx.saturating_add(exec_count).min(len);
                        }
                        continue;
                    }

                    self.execute_type3(
                        hdr,
                        opcode,
                        payload,
                        is_async_compute,
                        elapsed_ticks,
                        depth,
                        visited,
                        summary,
                        has_shader_fn,
                    );
                    idx += total_dwords;
                }
                2 => {
                    // PM4 Type-2: paquete de relleno/NOP de 1 dword.
                    self.total_packets = self.total_packets.saturating_add(1);
                    self.type2_packets = self.type2_packets.saturating_add(1);
                    idx += 1;
                }
                0 => {
                    // PM4 Type-0: escritura secuencial de registros MMIO.
                    let base_reg = hdr & 0xFFFF;
                    let count = (((hdr >> 16) & 0x3FFF) as usize) + 1;
                    let total = 1 + count;
                    if idx + total > len {
                        idx += 1;
                        continue;
                    }
                    self.total_packets = self.total_packets.saturating_add(1);
                    self.type0_packets = self.type0_packets.saturating_add(1);
                    let q = self.queue_mut(is_async_compute);
                    Pm4QueueState::write_regs(&mut q.config_regs, base_reg, 0, &words[idx + 1..idx + total]);
                    idx += total;
                }
                _ => {
                    // Tipo 1 (obsoleto en GFX10+) o datos inline: avanzar 1 dword.
                    idx += 1;
                }
            }
        }
    }

    fn queue_mut(&mut self, is_async_compute: bool) -> &mut Pm4QueueState {
        if is_async_compute {
            &mut self.acb_state
        } else {
            &mut self.dcb_state
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn execute_type3<F>(
        &mut self,
        _hdr: u32,
        opcode: u8,
        payload: &[u32],
        is_async_compute: bool,
        elapsed_ticks: u64,
        depth: u32,
        visited: &mut HashSet<(u64, u32)>,
        summary: &mut Pm4SubmitSummary,
        has_shader_fn: &F,
    ) where
        F: Fn(u64) -> bool,
    {
        match opcode {
            IT_NOP => {
                self.nop_packets = self.nop_packets.saturating_add(1);
                // Fase 27: detectar marcador "FLIP" emitido por `hle_agc_set_flip` para cortar
                // lotes PM4 exactamente al cierre del frame y sincronizar presentacion Ruta 1B.
                if payload.first().copied() == Some(PM4_NOP_FLIP_MARKER) {
                    self.flip_marker_count = self.flip_marker_count.saturating_add(1);
                    let flip_op = self.next_op_seq();
                    let flip_fb_va = if payload.len() >= 3 {
                        (u64::from(payload[2]) << 32) | u64::from(payload[1])
                    } else {
                        0
                    };
                    if self.recent_flip_op_seqs.len() >= 256 {
                        let _ = self.recent_flip_op_seqs.pop_front();
                    }
                    self.recent_flip_op_seqs.push_back((flip_op, flip_fb_va));
                }
            }
            IT_SET_CONTEXT_REG | IT_SET_CONTEXT_REG_INDEX => {
                self.set_context_reg_pkts = self.set_context_reg_pkts.saturating_add(1);
                if payload.len() >= 2 {
                    let reg_off = payload[0] & 0xFFFF;
                    let (cb0, (w, h), clr) = {
                        let q = self.queue_mut(is_async_compute);
                        Pm4QueueState::write_regs(
                            &mut q.context_regs,
                            PM4_CONTEXT_REG_BASE,
                            reg_off,
                            &payload[1..],
                        );
                        (q.cb0_base_addr(), q.cb0_dimensions(), q.cb0_clear_color_rgba())
                    };
                    if cb0 != 0 {
                        self.last_cb0_base = cb0;
                    }
                    if w > 0 && h > 0 {
                        self.last_cb0_width = w;
                        self.last_cb0_height = h;
                    }
                    if let Some(clr) = clr {
                        self.last_clear_rgba = Some(clr);
                    }
                }
            }
            IT_SET_SH_REG | IT_SET_SH_REG_OFFSET => {
                self.set_sh_reg_pkts = self.set_sh_reg_pkts.saturating_add(1);
                if payload.len() >= 2 {
                    let reg_off = payload[0] & 0xFFFF;
                    let q = self.queue_mut(is_async_compute);
                    q.write_sh_regs(reg_off, &payload[1..]);
                    let vs = q.vs_pgm();
                    let ps = q.ps_pgm();
                    let cs = q.cs_pgm();
                    if vs != 0 {
                        self.last_vs_pgm = vs;
                    }
                    if ps != 0 {
                        if self.last_ps_pgm != 0 && self.last_ps_pgm != ps {
                            self.last_ps_srt_ptr = 0;
                        }
                        self.last_ps_pgm = ps;
                    }
                    if cs != 0 {
                        self.last_cs_pgm = cs;
                    }
                }
            }
            // Fase 19: `LOAD_UCONFIG/SH/CONFIG/CONTEXT_REG` (`0x5E..0x61`). El driver PS5
            // (`libSceAgc`) no los emite, pero el microcodigo PM4 los usa con la misma forma que
            // `SET_*_REG`: `[offset, valores...]`. Antes caian en `_ => {}` y `primitive_type()`
            // leia 0 (topologia perdida en Oberon).
            IT_LOAD_UCONFIG_REG => {
                self.set_uconfig_reg_pkts = self.set_uconfig_reg_pkts.saturating_add(1);
                if payload.len() >= 2 {
                    let reg_off = payload[0] & 0xFFFF;
                    let q = self.queue_mut(is_async_compute);
                    Pm4QueueState::write_regs(
                        &mut q.uconfig_regs,
                        PM4_UCONFIG_REG_BASE,
                        reg_off,
                        &payload[1..],
                    );
                }
            }
            IT_LOAD_SH_REG => {
                self.set_sh_reg_pkts = self.set_sh_reg_pkts.saturating_add(1);
                if payload.len() >= 2 {
                    let reg_off = payload[0] & 0xFFFF;
                    let q = self.queue_mut(is_async_compute);
                    q.write_sh_regs(reg_off, &payload[1..]);
                    let vs = q.vs_pgm();
                    let ps = q.ps_pgm();
                    let cs = q.cs_pgm();
                    if vs != 0 {
                        self.last_vs_pgm = vs;
                    }
                    if ps != 0 {
                        if self.last_ps_pgm != 0 && self.last_ps_pgm != ps {
                            self.last_ps_srt_ptr = 0;
                        }
                        self.last_ps_pgm = ps;
                    }
                    if cs != 0 {
                        self.last_cs_pgm = cs;
                    }
                }
            }
            IT_LOAD_CONFIG_REG => {
                self.set_config_reg_pkts = self.set_config_reg_pkts.saturating_add(1);
                if payload.len() >= 2 {
                    let reg_off = payload[0] & 0xFFFF;
                    let q = self.queue_mut(is_async_compute);
                    Pm4QueueState::write_regs(
                        &mut q.config_regs,
                        PM4_CONFIG_REG_BASE,
                        reg_off,
                        &payload[1..],
                    );
                }
            }
            IT_LOAD_CONTEXT_REG => {
                self.set_context_reg_pkts = self.set_context_reg_pkts.saturating_add(1);
                if payload.len() >= 2 {
                    let reg_off = payload[0] & 0xFFFF;
                    let (cb0, (w, h), clr) = {
                        let q = self.queue_mut(is_async_compute);
                        Pm4QueueState::write_regs(
                            &mut q.context_regs,
                            PM4_CONTEXT_REG_BASE,
                            reg_off,
                            &payload[1..],
                        );
                        (q.cb0_base_addr(), q.cb0_dimensions(), q.cb0_clear_color_rgba())
                    };
                    if cb0 != 0 {
                        self.last_cb0_base = cb0;
                    }
                    if w > 0 && h > 0 {
                        self.last_cb0_width = w;
                        self.last_cb0_height = h;
                    }
                    if let Some(clr) = clr {
                        self.last_clear_rgba = Some(clr);
                    }
                }
            }
            IT_LOAD_CONTEXT_REG_INDEX => {
                self.set_context_reg_pkts = self.set_context_reg_pkts.saturating_add(1);
                self.apply_load_reg_index(payload, is_async_compute, Pm4RegSpace::Context);
            }
            IT_LOAD_UCONFIG_REG_INDEX => {
                self.set_uconfig_reg_pkts = self.set_uconfig_reg_pkts.saturating_add(1);
                self.apply_load_reg_index(payload, is_async_compute, Pm4RegSpace::UConfig);
            }
            IT_LOAD_SH_REG_INDEX => {
                self.set_sh_reg_pkts = self.set_sh_reg_pkts.saturating_add(1);
                self.apply_load_reg_index(payload, is_async_compute, Pm4RegSpace::Sh);
            }
            IT_CONTEXT_CONTROL => {
                self.context_control_pkts = self.context_control_pkts.saturating_add(1);
            }
            IT_EVENT_WRITE => {
                self.event_write_pkts = self.event_write_pkts.saturating_add(1);
            }
            IT_ACQUIRE_MEM => {
                self.acquire_mem_pkts = self.acquire_mem_pkts.saturating_add(1);
            }
            IT_SET_UCONFIG_REG | IT_SET_UCONFIG_REG_INDEX => {
                self.set_uconfig_reg_pkts = self.set_uconfig_reg_pkts.saturating_add(1);
                if payload.len() >= 2 {
                    let reg_off = payload[0] & 0xFFFF;
                    let q = self.queue_mut(is_async_compute);
                    Pm4QueueState::write_regs(
                        &mut q.uconfig_regs,
                        PM4_UCONFIG_REG_BASE,
                        reg_off,
                        &payload[1..],
                    );
                }
            }
            IT_SET_CONFIG_REG => {
                self.set_config_reg_pkts = self.set_config_reg_pkts.saturating_add(1);
                if payload.len() >= 2 {
                    let reg_off = payload[0] & 0xFFFF;
                    let q = self.queue_mut(is_async_compute);
                    Pm4QueueState::write_regs(
                        &mut q.config_regs,
                        PM4_CONFIG_REG_BASE,
                        reg_off,
                        &payload[1..],
                    );
                }
            }
            IT_NUM_INSTANCES => {
                if let Some(&n) = payload.first() {
                    self.queue_mut(is_async_compute).num_instances = n;
                }
            }
            IT_INDEX_TYPE => {
                if let Some(&ty) = payload.first() {
                    self.queue_mut(is_async_compute).index_type = ty;
                }
            }
            IT_INDEX_BASE => {
                if payload.len() >= 2 {
                    let base = (u64::from(payload[1]) << 32) | u64::from(payload[0] & !1u32);
                    self.queue_mut(is_async_compute).index_base = base;
                }
            }
            IT_INDEX_BUFFER_SIZE => {
                if let Some(&sz) = payload.first() {
                    self.queue_mut(is_async_compute).index_buffer_size = sz;
                }
            }
            IT_DRAW_INDEX_AUTO
            | IT_DRAW_INDEX_2
            | IT_DRAW_INDEX_OFFSET_2
            | IT_DRAW_INDEX_IMMD
            | IT_DRAW_INDIRECT
            | IT_DRAW_INDEX_INDIRECT
            | IT_DRAW_INDEX_MULTI_AUTO => {
                self.record_draw(opcode, payload, is_async_compute, summary, has_shader_fn);
            }
            IT_DRAW_INDEX_INDIRECT_MULTI => {
                // Fase 30: decodificar paquete completo de 9-10 dwords (`libSceAgc` 0x05800);
                // ignorar paquetes cortos malformados para no emitir draws falsos.
                if payload.len() >= 8 {
                    self.record_draw(opcode, payload, is_async_compute, summary, has_shader_fn);
                }
            }
            IT_SET_BASE => {
                if payload.len() >= 3 {
                    let base_index = payload[0] & 0xF;
                    let addr = (u64::from(payload[2]) << 32) | u64::from(payload[1] & !7u32);
                    let mut reg_ind_hint = false;
                    {
                        let q = self.queue_mut(is_async_compute);
                        match base_index {
                            // En PS5/GFX10 `SET_BASE` con `base_index=1` fija la base de buffers
                            // indirectos (`DISPATCH_INDIRECT` / `DRAW_INDIRECT`), verificado en vivo.
                            1 => {
                                q.dispatch_indirect_base = addr;
                                q.draw_indirect_base = addr;
                                reg_ind_hint = addr >= 0x10000;
                            }
                            _ => {}
                        }
                    }
                    // Fase 31/32: registrar 32 KiB desde la base indirecta en el conjunto dedicado
                    // (cubre offsets > 16 KiB como C#0..C#3 en `FRAME=7121`, offset `17152`, sin inflar `mem_ops`).
                    if reg_ind_hint {
                        self.register_indirect_hint_range(addr, 32768);
                    }
                }
            }
            IT_DISPATCH_DIRECT | IT_DISPATCH_INDIRECT => {
                self.record_dispatch(opcode, payload, is_async_compute, summary, has_shader_fn);
            }
            IT_INDIRECT_BUFFER | IT_INDIRECT_BUFFER_CONST => {
                if payload.len() >= 3 {
                    let ib_lo = u64::from(payload[0]) & !3u64;
                    let ib_hi = u64::from(payload[1]);
                    let ib_dwords = payload[2] & 0x000F_FFFF;
                    let ib_addr = (ib_hi << 32) | ib_lo;
                    if ib_addr != 0 && ib_dwords > 0 {
                        self.ib_followed = self.ib_followed.saturating_add(1);
                        self.process_guest_cb_depth(
                            ib_addr,
                            ib_dwords.saturating_mul(4),
                            is_async_compute,
                            elapsed_ticks,
                            depth + 1,
                            visited,
                            summary,
                            has_shader_fn,
                        );
                    }
                }
            }
            IT_RELEASE_MEM => {
                self.release_mem_pkts = self.release_mem_pkts.saturating_add(1);
                if Self::apply_release_mem(payload, elapsed_ticks) {
                    summary.eop_interrupts = summary.eop_interrupts.saturating_add(1);
                }
            }
            IT_EVENT_WRITE_EOP => {
                self.release_mem_pkts = self.release_mem_pkts.saturating_add(1);
                Self::apply_event_write_eop(payload, elapsed_ticks);
            }
            IT_WRITE_DATA => {
                self.write_data_pkts = self.write_data_pkts.saturating_add(1);
                self.apply_write_data(payload);
            }
            IT_COPY_DATA => {
                self.copy_data_pkts = self.copy_data_pkts.saturating_add(1);
                self.apply_copy_data(payload);
            }
            IT_DMA_DATA => {
                self.apply_dma_data(payload);
            }
            _ => {}
        }
    }

    /// Decodifica `LOAD_SH_REG_INDEX` (`0x63`), `LOAD_UCONFIG_REG_INDEX` (`0x64`) y
    /// `LOAD_CONTEXT_REG_INDEX` (`0x9F`) usados por `libSceAgc` (`StateBuffer` / `Shader`) para cargar
    /// tablas de registros `{offset, data}` desde memoria invitada, actualizando `Pm4QueueState`
    /// y reconstruyendo direcciones 64-bit.
    fn apply_load_reg_index(
        &mut self,
        payload: &[u32],
        is_async_compute: bool,
        space: Pm4RegSpace,
    ) {
        if payload.len() < 4 {
            return;
        }
        let addr = (u64::from(payload[1]) << 32) | (u64::from(payload[0]) & !3u64);
        let direct_or_off = payload[2];
        let num_entries = (payload[3] & 0x3FFF) as usize;
        if addr < 0x10000 || num_entries == 0 || num_entries > 4096 {
            return;
        }
        let is_direct_pairs = (direct_or_off & 0x8000_0000) != 0;
        let base = match space {
            Pm4RegSpace::Context => PM4_CONTEXT_REG_BASE,
            Pm4RegSpace::Sh => PM4_SH_REG_BASE,
            Pm4RegSpace::UConfig => PM4_UCONFIG_REG_BASE,
        };
        if is_direct_pairs {
            // Modo lista de pares `sce::Agc::Register { u32 m_offset, u32 m_data }` (8 B cada uno).
            let bytes = num_entries.saturating_mul(8);
            if !ensure_guest_range_readable(addr, bytes) {
                return;
            }
            let mut pairs = vec![0u32; num_entries * 2];
            unsafe {
                std::ptr::copy_nonoverlapping(
                    addr as usize as *const u32,
                    pairs.as_mut_ptr(),
                    pairs.len(),
                );
            }
            let q = self.queue_mut(is_async_compute);
            for i in 0..num_entries {
                let raw_off = pairs[i * 2];
                let val = pairs[i * 2 + 1];
                let abs_reg = if raw_off >= PM4_CONFIG_REG_BASE {
                    raw_off
                } else {
                    base.wrapping_add(raw_off)
                };
                match space {
                    Pm4RegSpace::Context => {
                        q.context_regs.insert(abs_reg, val);
                    }
                    Pm4RegSpace::Sh => {
                        q.record_sh_reg(abs_reg, val);
                    }
                    Pm4RegSpace::UConfig => {
                        q.uconfig_regs.insert(abs_reg, val);
                    }
                }
            }
        } else {
            // Modo bloque secuencial desde `direct_or_off` con `num_entries` dwords.
            let bytes = num_entries.saturating_mul(4);
            if !ensure_guest_range_readable(addr, bytes) {
                return;
            }
            let mut vals = vec![0u32; num_entries];
            unsafe {
                std::ptr::copy_nonoverlapping(
                    addr as usize as *const u32,
                    vals.as_mut_ptr(),
                    num_entries,
                );
            }
            let reg_off = direct_or_off & 0xFFFF;
            let q = self.queue_mut(is_async_compute);
            match space {
                Pm4RegSpace::Context => {
                    Pm4QueueState::write_regs(
                        &mut q.context_regs,
                        PM4_CONTEXT_REG_BASE,
                        reg_off,
                        &vals,
                    );
                }
                Pm4RegSpace::Sh => {
                    q.write_sh_regs(reg_off, &vals);
                }
                Pm4RegSpace::UConfig => {
                    Pm4QueueState::write_regs(
                        &mut q.uconfig_regs,
                        PM4_UCONFIG_REG_BASE,
                        reg_off,
                        &vals,
                    );
                }
            }
        }

        // Sincronizar punteros reconstruidos de render target y programas de shader.
        match space {
            Pm4RegSpace::Context => {
                let (cb0, (w, h), clr) = {
                    let q = self.queue_mut(is_async_compute);
                    (q.cb0_base_addr(), q.cb0_dimensions(), q.cb0_clear_color_rgba())
                };
                if cb0 != 0 {
                    self.last_cb0_base = cb0;
                }
                if w > 0 && h > 0 {
                    self.last_cb0_width = w;
                    self.last_cb0_height = h;
                }
                if let Some(clr) = clr {
                    self.last_clear_rgba = Some(clr);
                }
            }
            Pm4RegSpace::Sh => {
                let (vs, ps, cs) = {
                    let q = self.queue_mut(is_async_compute);
                    (q.vs_pgm(), q.ps_pgm(), q.cs_pgm())
                };
                if vs != 0 {
                    self.last_vs_pgm = vs;
                }
                if ps != 0 {
                    if self.last_ps_pgm != 0 && self.last_ps_pgm != ps {
                        self.last_ps_srt_ptr = 0;
                    }
                    self.last_ps_pgm = ps;
                }
                if cs != 0 {
                    self.last_cs_pgm = cs;
                }
            }
            Pm4RegSpace::UConfig => {}
        }
    }

    fn record_draw<F>(
        &mut self,
        opcode: u8,
        payload: &[u32],
        is_async_compute: bool,
        summary: &mut Pm4SubmitSummary,
        has_shader_fn: &F,
    ) where
        F: Fn(u64) -> bool,
    {
        let is_multi_indirect = opcode == IT_DRAW_INDEX_INDIRECT_MULTI;
        let is_indirect = matches!(
            opcode,
            IT_DRAW_INDIRECT | IT_DRAW_INDEX_INDIRECT | IT_DRAW_INDEX_INDIRECT_MULTI
        );
        let q = if is_async_compute {
            &self.acb_state
        } else {
            &self.dcb_state
        };
        let (indirect_draw_count, indirect_stride, indirect_count_indirect, indirect_count_addr) =
            if is_multi_indirect {
                let dw4 = payload.get(3).copied().unwrap_or(0);
                let cnt_en = (dw4 & (1u32 << 30)) != 0;
                let draw_cnt = payload.get(4).copied().unwrap_or(0);
                let cnt_lo = u64::from(payload.get(5).copied().unwrap_or(0) & !3u32);
                let cnt_hi = u64::from(payload.get(6).copied().unwrap_or(0));
                let stride = payload.get(7).copied().unwrap_or(20);
                let cnt_addr = if cnt_en { (cnt_hi << 32) | cnt_lo } else { 0 };
                (draw_cnt, stride, cnt_en, cnt_addr)
            } else {
                (0u32, 0u32, false, 0u64)
            };
        let (indirect_addr, indirect_args) = if is_indirect {
            let base = q.draw_indirect_base;
            let data_off = payload.first().copied().unwrap_or(0);
            let addr = if base >= 0x10000 {
                base.wrapping_add(u64::from(data_off))
            } else {
                0
            };
            let mut args_snap = [0u32; 5];
            let need_dwords: usize = if opcode == IT_DRAW_INDIRECT { 4 } else { 5 };
            let need_bytes = need_dwords * 4;
            let readable = addr >= 0x10000
                && (addr & 3) == 0
                && (if has_registered_guest_ranges() {
                    is_guest_readable_cached(addr, need_bytes)
                } else {
                    ensure_guest_range_readable(addr, need_bytes)
                });
            if readable {
                let raw = unsafe {
                    std::slice::from_raw_parts(addr as usize as *const u32, need_dwords)
                };
                args_snap[..need_dwords].copy_from_slice(raw);
            }
            (addr, args_snap)
        } else {
            (0u64, [0u32; 5])
        };
        let count = match opcode {
            IT_DRAW_INDEX_AUTO => payload.first().copied().unwrap_or(0),
            IT_DRAW_INDEX_2 => payload.get(3).copied().unwrap_or(0),
            IT_DRAW_INDEX_OFFSET_2 => payload.get(2).copied().unwrap_or(0),
            IT_DRAW_INDEX_IMMD => payload.first().copied().unwrap_or(0),
            IT_DRAW_INDIRECT | IT_DRAW_INDEX_INDIRECT | IT_DRAW_INDEX_INDIRECT_MULTI => {
                indirect_args[0]
            }
            _ => payload.first().copied().unwrap_or(0),
        };
        // Fase 15/19/22: preservar `cb0_base` y dimensiones activas solo cuando un draw consecutivo
        // del mismo render pass no reescribe `CB_COLOR0_BASE`, las dimensiones coinciden y la
        // mascara de color / `CB_COLOR_CONTROL` habilitan MRT0 (evita `CB0_INH` en pases depth-only).
        let cb_target_mask = q.context_regs.get(&REG_CB_TARGET_MASK).copied().unwrap_or(0xF);
        let cb_shader_mask = q.context_regs.get(&REG_CB_SHADER_MASK).copied().unwrap_or(0xF);
        let cb_color_control = q
            .context_regs
            .get(&REG_CB_COLOR_CONTROL)
            .copied()
            .unwrap_or(0x00CC_0010);
        let cb_color_enabled =
            (cb_target_mask & 0xF) != 0 && (cb_shader_mask & 0xF) != 0 && ((cb_color_control >> 4) & 7) != 0;
        let raw_cb0_base = q.cb0_base_addr();
        let (raw_w, raw_h) = q.cb0_dimensions();
        let dims_match_last = raw_w == 0
            || raw_h == 0
            || (raw_w == self.last_cb0_width && raw_h == self.last_cb0_height);
        let cb0_base = if raw_cb0_base != 0 {
            raw_cb0_base
        } else if dims_match_last && cb_color_enabled {
            self.last_cb0_base
        } else {
            0
        };
        let (cb0_w, cb0_h) = if raw_w > 0 && raw_h > 0 {
            (raw_w, raw_h)
        } else {
            (self.last_cb0_width, self.last_cb0_height)
        };
        let index_type_raw = (q.index_type & 0x3) as u8;
        let (is_indexed, index_base, index_buffer_size, index_bytes_want) = match opcode {
            IT_DRAW_INDEX_2 => {
                let max_sz = payload.first().copied().unwrap_or(0);
                let ib = (u64::from(payload.get(2).copied().unwrap_or(0)) << 32)
                    | u64::from(payload.get(1).copied().unwrap_or(0));
                let elem_bytes: usize = if index_type_raw == 1 { 4 } else { 2 };
                let eff_cnt = if max_sz > 0 { count.min(max_sz) } else { count };
                let want = (eff_cnt as usize).saturating_mul(elem_bytes);
                (ib >= 0x10000 && eff_cnt > 0, ib, eff_cnt, want)
            }
            IT_DRAW_INDEX_OFFSET_2 => {
                let max_sz = payload.first().copied().unwrap_or(0);
                let idx_off = payload.get(1).copied().unwrap_or(0);
                let elem_bytes: usize = if index_type_raw == 1 { 4 } else { 2 };
                let ib = q
                    .index_base
                    .wrapping_add((idx_off as u64).saturating_mul(elem_bytes as u64));
                let eff_cnt = if max_sz > 0 { count.min(max_sz) } else { count };
                let want = (eff_cnt as usize).saturating_mul(elem_bytes);
                (q.index_base >= 0x10000 && eff_cnt > 0, ib, eff_cnt, want)
            }
            IT_DRAW_INDEX_INDIRECT | IT_DRAW_INDEX_INDIRECT_MULTI => {
                let elem_bytes: usize = if index_type_raw == 1 { 4 } else { 2 };
                let total_idx = if q.index_buffer_size > 0 {
                    q.index_buffer_size
                } else if indirect_args[0] > 0 {
                    indirect_args[0].saturating_add(indirect_args[2])
                } else {
                    (PM4_INDEX_SNAP_MAX_BYTES / elem_bytes) as u32
                };
                let want = (total_idx as usize)
                    .saturating_mul(elem_bytes)
                    .min(PM4_INDEX_SNAP_MAX_BYTES);
                (q.index_base >= 0x10000, q.index_base, total_idx, want)
            }
            _ => (false, 0, 0, 0),
        };
        let index_type = if index_type_raw == 1 { 1u8 } else { 0u8 };
        let vs_pgm = q.vs_pgm();
        let ps_pgm = q.ps_pgm();
        let gs_pgm = q.gs_pgm();
        let hs_pgm = q.hs_pgm();
        let instance_count = if is_indirect {
            indirect_args[1].max(1)
        } else {
            q.num_instances.max(1)
        };
        let primitive_type = q.primitive_type();
        let blend_enable = q.cb0_blend_enabled();
        let cb0_blend_control = q.cb0_blend_control();
        let cb_blend_controls = q.cb_blend_controls();
        let cb_blend_constants = q.cb_blend_constants();
        let cb0_color_write_mask = q.cb0_color_write_mask();
        let cull_mode = q.pa_cull_mode();
        let front_face_cw = q.pa_front_face_cw();
        let vport_y_flip = q.pa_vport_y_flip();
        let (has_vport, vport_xscale, vport_xoffset, vport_yscale, vport_yoffset) = q.pa_vport0();
        let (has_vport_z, vport_zscale, vport_zoffset) = q.pa_vport0_z();
        let pa_clip_cntl = q.pa_clip_cntl();
        let (has_scissor, scissor_tl_x, scissor_tl_y, scissor_br_x, scissor_br_y) = q.pa_scissor0();
        let vs_ud = q.user_data_vs();
        let ps_ud = q.user_data_ps();
        let gs_ud = q.user_data_gs();

        // Fase 22 (Bloque 1/2): capturar el estado crudo de los productores MRT `CB_COLOR0..7`
        // y depth `DB_Z` tal como llegan por SET/LOAD_CONTEXT_REG. `cb_target_mask`,
        // `cb_shader_mask` y `cb_color_control` ya se calcularon arriba para la herencia `CB0`.
        let mut cb_bases = [0u64; MAX_CB_COLOR_TARGETS];
        let mut cb_infos = [0u32; MAX_CB_COLOR_TARGETS];
        let mut cb_widths = [0u32; MAX_CB_COLOR_TARGETS];
        let mut cb_heights = [0u32; MAX_CB_COLOR_TARGETS];
        for i in 0..MAX_CB_COLOR_TARGETS {
            cb_bases[i] = q.cb_color_base_addr(i);
            cb_infos[i] = q.cb_color_info(i);
            let (mrt_w, mrt_h) = q.cb_color_dimensions(i);
            cb_widths[i] = mrt_w;
            cb_heights[i] = mrt_h;
        }
        let db_z_read_base = q.db_z_read_base_addr();
        let db_z_write_base = q.db_z_write_base_addr();
        let db_stencil_read_base = q.db_stencil_read_base_addr();
        let db_stencil_write_base = q.db_stencil_write_base_addr();
        let db_htile_base = q.db_htile_base_addr();
        let db_z_info = q.db_z_info();
        let db_stencil_info = q.db_stencil_info();
        let db_depth_clear = q.db_depth_clear();
        let db_stencil_clear = q.db_stencil_clear();
        let db_render_control = q.db_render_control();
        let db_depth_control = q.db_depth_control();
        let db_stencil_control = q.db_stencil_control();
        let db_stencil_ref_mask = q.db_stencil_ref_mask();
        let db_stencil_ref_mask_bf = q.db_stencil_ref_mask_bf();
        let db_shader_control = q.db_shader_control();
        // Fase 22/24/25: `0xA007` es pegajoso en `context_regs`; emitir `(0, 0)` cuando el draw no
        // tiene depth ni stencil activo.
        let (db_width, db_height) = if ((db_z_info & 0x7) != 0
            && (db_z_read_base != 0 || db_z_write_base != 0))
            || ((db_stencil_info & 0x7) != 0
                && (db_stencil_read_base != 0 || db_stencil_write_base != 0))
        {
            q.db_dimensions()
        } else {
            (0, 0)
        };

        // Fase 12/15: decodificar descriptores RDNA2 (V#/T#/S#) y punteros SRT desde USER_DATA.
        let vs_res = decode_user_data_resources(&vs_ud);
        let ps_res = decode_user_data_resources(&ps_ud);
        let gs_res = decode_user_data_resources(&gs_ud);
        let vs_srt_ptr = if vs_res.primary_srt_ptr != 0 {
            vs_res.primary_srt_ptr
        } else if gs_res.primary_srt_ptr != 0 {
            gs_res.primary_srt_ptr
        } else {
            self.last_vs_srt_ptr
        };
        let ps_srt_ptr = if ps_res.primary_srt_ptr != 0 {
            ps_res.primary_srt_ptr
        } else if ps_ud.iter().any(|&w| w != 0)
            || (ps_pgm != 0 && self.last_ps_pgm != 0 && ps_pgm != self.last_ps_pgm)
        {
            0
        } else {
            self.last_ps_srt_ptr
        };
        let vsharp_count = (vs_res.buffers.len() + ps_res.buffers.len() + gs_res.buffers.len()) as u32;
        let tsharp_count = (vs_res.images.len() + ps_res.images.len() + gs_res.images.len()) as u32;
        let ssharp_count = (vs_res.samplers.len() + ps_res.samplers.len() + gs_res.samplers.len()) as u32;
        let srt_ptrs_followed = vs_res
            .srt_ptrs_followed
            .saturating_add(ps_res.srt_ptrs_followed)
            .saturating_add(gs_res.srt_ptrs_followed);
        // Fase 15/16: priorizar texturas 2D reales (>= 16x16) dentro de la SRT siguiendo este orden:
        // 1) Superficie ya escrita en GPU (`gpu_written_surfaces`: CB0 o UAV de Compute) para encadenar GPU->GPU.
        // 2) Textura con pixeles no nulos en RAM invitada (p. ej. atlas UI / LUTs como `0x9000020000`).
        // 3) Mayor resolucion >= 16x16 como respaldo.
        let gpu_written = &self.gpu_written_surfaces;
        // Fase 17: comprobar RAM CPU solo si el rango ya esta comprometido en `GuestRangeCache`
        // (si sigue en `MEM_RESERVE`, la CPU nunca escribio en el y evitamos `VirtualQuery`).
        let tsharp_ram_nonzero = |addr: u64| -> bool {
            if addr < 0x10000 {
                return false;
            }
            let readable = if has_registered_guest_ranges() {
                is_guest_readable_cached(addr, 256)
            } else {
                ensure_guest_range_readable(addr, 256)
            };
            if !readable {
                return false;
            }
            let sl = unsafe { std::slice::from_raw_parts(addr as usize as *const u8, 256) };
            sl.iter().any(|&b| b != 0)
        };
        // Fase 31: excluir `img_type == 10` (`SQ_RSRC_IMG_3D`) del fallback 2D `tsharps` y
        // `primary_tsharp` (los slots 3D usan exclusivamente `peek_srt_bytes_tsharp_ext`).
        let pick_best_tsharp = |imgs: &[Rdna2ImageDesc]| -> Option<Rdna2ImageDesc> {
            imgs.iter()
                .copied()
                .filter(|t| t.img_type != 10 && t.width >= 16 && t.height >= 16)
                .max_by_key(|t| {
                    let in_gpu = u8::from(gpu_written.contains(&t.base_addr));
                    let in_ram = u8::from(in_gpu == 0 && tsharp_ram_nonzero(t.base_addr));
                    let area = u64::from(t.width) * u64::from(t.height);
                    (in_gpu, in_ram, area)
                })
                .or_else(|| imgs.iter().copied().find(|t| t.img_type != 10))
        };
        let primary_tsharp = pick_best_tsharp(&ps_res.images)
            .or_else(|| pick_best_tsharp(&vs_res.images))
            .or_else(|| pick_best_tsharp(&gs_res.images));
        // Fase 17/31: preservar el orden exacto de la SRT (PS primero, luego VS/GS) solo para 2D.
        let mut tsharps: [Option<Rdna2ImageDesc>; MAX_EVENT_TSHARPS] = [None; MAX_EVENT_TSHARPS];
        let mut tsharp_slot_count: usize = 0;
        for img in ps_res
            .images
            .iter()
            .chain(vs_res.images.iter())
            .chain(gs_res.images.iter())
        {
            if img.img_type == 10 {
                continue;
            }
            if tsharp_slot_count >= MAX_EVENT_TSHARPS {
                break;
            }
            if tsharps[..tsharp_slot_count]
                .iter()
                .any(|existing| existing.map(|e| e.base_addr == img.base_addr).unwrap_or(false))
            {
                continue;
            }
            tsharps[tsharp_slot_count] = Some(*img);
            tsharp_slot_count += 1;
        }
        // En draws graficos, priorizar V# del Vertex/NGG shader (vertex buffer) sobre PS.
        let mut vs_ud_vsharps: [Option<Rdna2BufferDesc>; 4] = [None; 4];
        let vs_shifted_mode = is_vs_ud_shifted_mode(&vs_ud, vs_srt_ptr);
        for slot in 0..4 {
            vs_ud_vsharps[slot] =
                select_vs_ud_vsharp_slot_with_mode(&vs_ud, vs_shifted_mode, slot).map(|(_, b)| b);
        }
        let primary_vsharp = vs_res
            .buffers
            .first()
            .copied()
            .or_else(|| gs_res.buffers.first().copied())
            .or_else(|| ps_res.buffers.first().copied());
        let primary_ssharp = ps_res
            .samplers
            .first()
            .copied()
            .or_else(|| vs_res.samplers.first().copied())
            .or_else(|| gs_res.samplers.first().copied());

        let matched_vs = vs_pgm != 0 && has_shader_fn(vs_pgm);
        let matched_ps = ps_pgm != 0 && has_shader_fn(ps_pgm);
        if matched_vs || matched_ps {
            self.matched_shader_draws = self.matched_shader_draws.saturating_add(1);
        }
        self.draw_count = self.draw_count.saturating_add(1);
        summary.draws_in_submit = summary.draws_in_submit.saturating_add(1);
        self.vsharp_decoded_total = self.vsharp_decoded_total.saturating_add(u64::from(vsharp_count));
        self.tsharp_decoded_total = self.tsharp_decoded_total.saturating_add(u64::from(tsharp_count));
        self.ssharp_decoded_total = self.ssharp_decoded_total.saturating_add(u64::from(ssharp_count));
        self.srt_ptrs_followed_total = self
            .srt_ptrs_followed_total
            .saturating_add(u64::from(srt_ptrs_followed));
        if vsharp_count > 0 || tsharp_count > 0 || ssharp_count > 0 {
            self.draws_with_descriptors = self.draws_with_descriptors.saturating_add(1);
        }
        if primitive_type != 0 {
            self.last_primitive_type = primitive_type;
        }
        if vs_ud.iter().any(|&w| w != 0) {
            self.last_vs_user_data = vs_ud;
        }
        if ps_ud.iter().any(|&w| w != 0) {
            self.last_ps_user_data = ps_ud;
        }
        if let Some(t) = primary_tsharp {
            self.last_tsharp = Some(t);
        }
        if let Some(v) = primary_vsharp {
            self.last_vsharp = Some(v);
        }
        if let Some(s) = primary_ssharp {
            self.last_ssharp = Some(s);
        }
        if is_indirect && indirect_addr >= 0x10000 {
            let span = if is_multi_indirect {
                let dc = u64::from(indirect_draw_count.clamp(1, 4096));
                let st = u64::from(indirect_stride.max(20));
                dc.saturating_mul(st).max(64)
            } else {
                64
            };
            self.register_indirect_hint_range(indirect_addr, span);
        }
        if is_multi_indirect && indirect_count_indirect && indirect_count_addr >= 0x10000 {
            self.register_indirect_hint_range(indirect_count_addr, 64);
        }
        if raw_cb0_base != 0 {
            self.last_cb0_base = raw_cb0_base;
        }
        if ((cb_color_control >> 4) & 7) != 0 {
            for (i, &raw_va) in cb_bases.iter().enumerate() {
                let va = if i == 0 && raw_va < 0x10000 { cb0_base } else { raw_va };
                let t_on = ((cb_target_mask >> (4 * i)) & 0xF) != 0;
                let s_on = ((cb_shader_mask >> (4 * i)) & 0xF) != 0;
                if va >= 0x10000 && t_on && s_on && self.gpu_written_surfaces.len() < 1024 {
                    self.gpu_written_surfaces.insert(va);
                }
            }
        }
        // Fase 25: marcar depth/stencil escritos por GPU para que selecciones T# los prioricen.
        let z_write_on = (db_depth_control & 0x6) == 0x6;
        if z_write_on
            && (db_z_info & 0x7) != 0
            && db_z_write_base >= 0x10000
            && self.gpu_written_surfaces.len() < 1024
        {
            self.gpu_written_surfaces.insert(db_z_write_base);
        }
        let s_write_on = (db_depth_control & 0x1) != 0;
        if s_write_on
            && (db_stencil_info & 0x7) != 0
            && db_stencil_write_base >= 0x10000
            && self.gpu_written_surfaces.len() < 1024
        {
            self.gpu_written_surfaces.insert(db_stencil_write_base);
        }
        // Fase 32 (Bloque A): asociar DepthVA <-> HTILE (acotado a 64 entradas) y consumir
        // mascara de clear D/S (bit 0 = depth, bit 1 = stencil) desde DB_RENDER_CONTROL o DMA/CS.
        let db_va = if db_z_write_base >= 0x10000 {
            db_z_write_base
        } else if db_z_read_base >= 0x10000 {
            db_z_read_base
        } else {
            0
        };
        let mut db_clear_mask: u8 = 0;
        if db_va >= 0x10000 && (db_z_info & 0x7) != 0 {
            if self.known_depth_vas.len() < 64 {
                self.known_depth_vas.insert(db_va);
            }
            if db_htile_base >= 0x10000
                && (self.known_htile_to_depth.len() < 64
                    || self.known_htile_to_depth.contains_key(&db_htile_base))
            {
                self.known_htile_to_depth.insert(db_htile_base, db_va);
            }
            let reg_mask = (db_render_control & 0x3) as u8;
            if reg_mask != 0 {
                self.db_clear_hits[0] = self.db_clear_hits[0].saturating_add(1);
            }
            let z_clear_eligible = (db_depth_control & 0x6) == 0x6 && vs_pgm != 0;
            let pend_mask = if reg_mask != 0 || z_clear_eligible {
                self.pending_db_clear_flags.remove(&db_va).unwrap_or(0)
            } else {
                0
            };
            db_clear_mask = reg_mask | pend_mask;
        }
        if cb0_w > 0 && cb0_h > 0 {
            self.last_cb0_width = cb0_w;
            self.last_cb0_height = cb0_h;
        }
        if vs_pgm != 0 {
            self.last_vs_pgm = vs_pgm;
        }
        if ps_pgm != 0 {
            if self.last_ps_pgm != 0 && self.last_ps_pgm != ps_pgm {
                self.last_ps_srt_ptr = 0;
            }
            self.last_ps_pgm = ps_pgm;
        }
        if vs_srt_ptr != 0 {
            self.last_vs_srt_ptr = vs_srt_ptr;
        }
        if ps_srt_ptr != 0 {
            self.last_ps_srt_ptr = ps_srt_ptr;
        }
        // Consumir la marca de clear por DMA_DATA solo si el draw habilita color y coincide con CB0 actual.
        let cb0_cleared_before = self.pending_cb0_clear_addr != 0
            && cb_color_enabled
            && cb0_base != 0
            && self.pending_cb0_clear_addr == cb0_base;
        if cb0_cleared_before {
            self.pending_cb0_clear_addr = 0;
        }
        if self.recent_draws.len() >= PM4_SNAPSHOT_POOL_LEN {
            if let Some(evicted) = self.recent_draws.pop_front() {
                self.draws_dropped = self.draws_dropped.saturating_add(1);
                // Fase 21: solo contar como perdida real si el evento nunca fue entregado al consumidor.
                if evicted.draw_seq > self.last_drained_draw_seq {
                    self.undrained_draws_dropped = self.undrained_draws_dropped.saturating_add(1);
                    self.min_live_op_seq =
                        self.min_live_op_seq.max(evicted.op_seq.saturating_add(1));
                    // Fase 33: preservar `db_clear_mask` si el draw evictado llevaba un clear D/S
                    // pendiente de drenar, propagandolo al siguiente draw sin drenar de la misma VA
                    // o reinsertandolo en `pending_db_clear_flags`.
                    if evicted.db_clear_mask != 0 {
                        let ev_db_va = if evicted.db_z_write_base != 0 {
                            evicted.db_z_write_base
                        } else {
                            evicted.db_z_read_base
                        };
                        if ev_db_va >= 0x10000 {
                            let mut propagated = false;
                            for d in self.recent_draws.iter_mut() {
                                if d.draw_seq <= self.last_drained_draw_seq
                                    || d.op_seq < self.min_live_op_seq
                                {
                                    continue;
                                }
                                if (d.db_z_info & 0x7) == 0
                                    || (d.db_depth_control & 0x6) != 0x6
                                    || d.vs_pgm == 0
                                {
                                    continue;
                                }
                                let d_va = if d.db_z_write_base != 0 {
                                    d.db_z_write_base
                                } else {
                                    d.db_z_read_base
                                };
                                if d_va == ev_db_va {
                                    d.db_clear_mask |= evicted.db_clear_mask;
                                    propagated = true;
                                    break;
                                }
                            }
                            if !propagated
                                && ev_db_va == db_va
                                && (db_z_info & 0x7) != 0
                                && (((db_depth_control & 0x6) == 0x6 && vs_pgm != 0)
                                    || (db_render_control & 0x3) != 0)
                            {
                                db_clear_mask |= evicted.db_clear_mask;
                                propagated = true;
                            }
                            if !propagated
                                && (self.deferred_drain_db_clears.len() < 64
                                    || self.deferred_drain_db_clears.contains_key(&ev_db_va))
                            {
                                *self.deferred_drain_db_clears.entry(ev_db_va).or_insert(0) |=
                                    evicted.db_clear_mask;
                            }
                        }
                    }
                }
            }
        }
        let ps_has_inline_desc =
            ps_srt_ptr == 0 && (!ps_res.images.is_empty() || !ps_res.buffers.is_empty());
        let draw_srt_ptr = if ps_srt_ptr != 0 {
            ps_srt_ptr
        } else if ps_has_inline_desc {
            0
        } else {
            vs_srt_ptr
        };
        let draw_srt_ud = if ps_srt_ptr != 0
            || ps_has_inline_desc
            || (vs_srt_ptr == 0 && ps_ud.iter().any(|&w| w != 0))
        {
            &ps_ud
        } else {
            &vs_ud
        };
        let want_vs_srt_vb = !is_indexed && count >= 6 && vs_srt_ptr >= 0x0001_0000;
        self.capture_draw_snapshot(
            self.draw_count,
            draw_srt_ptr,
            draw_srt_ud,
            primary_vsharp,
            &vs_ud_vsharps,
            &vs_ud,
            &ps_ud,
            vs_srt_ptr,
            want_vs_srt_vb,
            index_base,
            index_bytes_want,
        );
        let op_seq = self.next_op_seq();
        self.recent_draws.push_back(Pm4DrawEvent {
            draw_seq: self.draw_count,
            op_seq,
            submit_seq: self.submit_seq,
            opcode,
            count,
            instance_count,
            is_indexed,
            index_type,
            index_base,
            index_buffer_size,
            is_indirect,
            is_multi_indirect,
            indirect_addr,
            indirect_args,
            indirect_draw_count,
            indirect_stride,
            indirect_count_indirect,
            indirect_count_addr,
            cb0_base,
            cb0_width: cb0_w,
            cb0_height: cb0_h,
            vs_pgm,
            ps_pgm,
            gs_pgm,
            hs_pgm,
            matched_vs_shader: matched_vs,
            matched_ps_shader: matched_ps,
            primitive_type,
            blend_enable,
            cb0_blend_control,
            cb_blend_controls,
            cb_blend_constants,
            cb0_color_write_mask,
            cull_mode,
            front_face_cw,
            vport_y_flip,
            has_vport,
            vport_xscale,
            vport_xoffset,
            vport_yscale,
            vport_yoffset,
            has_vport_z,
            vport_zscale,
            vport_zoffset,
            pa_clip_cntl,
            has_scissor,
            scissor_tl_x,
            scissor_tl_y,
            scissor_br_x,
            scissor_br_y,
            cb0_cleared_before,
            vs_srt_ptr,
            ps_srt_ptr,
            vsharp_count,
            tsharp_count,
            ssharp_count,
            srt_ptrs_followed,
            primary_tsharp,
            tsharps,
            tsharp_slot_count: tsharp_slot_count as u8,
            primary_vsharp,
            vs_ud_vsharps,
            vs_ud,
            ps_ud,
            cb_bases,
            cb_infos,
            cb_widths,
            cb_heights,
            cb_target_mask,
            cb_shader_mask,
            cb_color_control,
            db_z_read_base,
            db_z_write_base,
            db_stencil_read_base,
            db_stencil_write_base,
            db_htile_base,
            db_z_info,
            db_stencil_info,
            db_depth_clear,
            db_stencil_clear,
            db_depth_control,
            db_stencil_control,
            db_stencil_ref_mask,
            db_stencil_ref_mask_bf,
            db_shader_control,
            db_width,
            db_height,
            db_clear_mask,
        });
    }

    fn record_dispatch<F>(
        &mut self,
        opcode: u8,
        payload: &[u32],
        is_async_compute: bool,
        summary: &mut Pm4SubmitSummary,
        has_shader_fn: &F,
    ) where
        F: Fn(u64) -> bool,
    {
        let mut indirect_addr_out = 0u64;
        let is_indirect = opcode == IT_DISPATCH_INDIRECT;
        let (gx, gy, gz) = if opcode == IT_DISPATCH_DIRECT && payload.len() >= 3 {
            (payload[0], payload[1], payload[2])
        } else if is_indirect {
            let base = if is_async_compute {
                self.acb_state.dispatch_indirect_base
            } else {
                self.dcb_state.dispatch_indirect_base
            };
            let indirect_addr = if payload.len() >= 3 {
                (u64::from(payload[1]) << 32) | u64::from(payload[0])
            } else if !payload.is_empty() {
                base.wrapping_add(u64::from(payload[0]))
            } else {
                0
            };
            indirect_addr_out = indirect_addr;
            if indirect_addr >= 0x10000 {
                self.register_indirect_hint_range(indirect_addr, 4096);
            }
            let mut dims = (0u32, 0u32, 0u32);
            let readable = indirect_addr >= 0x10000
                && (if has_registered_guest_ranges() {
                    is_guest_readable_cached(indirect_addr, 12)
                } else {
                    ensure_guest_range_readable(indirect_addr, 12)
                });
            if readable {
                let raw = unsafe {
                    std::slice::from_raw_parts(indirect_addr as usize as *const u32, 3)
                };
                if raw[0] > 0
                    && raw[1] > 0
                    && raw[2] > 0
                    && raw[0] <= 65535
                    && raw[1] <= 65535
                    && raw[2] <= 65535
                {
                    dims = (raw[0], raw[1], raw[2]);
                }
            }
            dims
        } else {
            (0, 0, 0)
        };
        let (cs_pgm, cs_ud, (threads_x, threads_y, threads_z), compute_pgm_rsrc2) = if is_async_compute {
            (
                self.acb_state.cs_pgm(),
                self.acb_state.user_data_cs(),
                self.acb_state.compute_num_threads(),
                self.acb_state.compute_pgm_rsrc2(),
            )
        } else {
            (
                self.dcb_state.cs_pgm(),
                self.dcb_state.user_data_cs(),
                self.dcb_state.compute_num_threads(),
                self.dcb_state.compute_pgm_rsrc2(),
            )
        };
        // Fase 33: acotar la decodificacion de `COMPUTE_USER_DATA` al rango declarado por
        // `COMPUTE_PGM_RSRC2.USER_SGPR` (`[5:1]`) cuando esta presente (`1..=16`), evitando
        // que `ud[4..15]` pegajosos de shaders 3D previos contaminen `cs_res` y `DBCLR_CS`.
        let cs_user_sgpr = if compute_pgm_rsrc2 != 0 {
            let n = ((compute_pgm_rsrc2 >> 1) & 0x1F) as usize;
            if (1..=USER_DATA_REG_COUNT).contains(&n) {
                n
            } else {
                USER_DATA_REG_COUNT
            }
        } else {
            USER_DATA_REG_COUNT
        };
        let eff_cs_ud = &cs_ud[..cs_user_sgpr];
        let cs_res = decode_user_data_resources(eff_cs_ud);
        let vsharp_count = cs_res.buffers.len() as u32;
        let tsharp_count = cs_res.images.len() as u32;
        let ssharp_count = cs_res.samplers.len() as u32;
        let srt_ptrs_followed = cs_res.srt_ptrs_followed;
        // Fase 16: priorizar la textura UAV/T# 2D (>= 16x16) que NO este poblada en RAM CPU,
        // ya que las texturas pobladas en RAM (p. ej. LUTs/atlas como 0x9000020000) son entradas
        // de solo lectura y no deben secuestrarse como destinos UAV vacios en el GPU Surface Cache.
        let cs_ram_nonzero = |addr: u64| -> bool {
            if addr < 0x10000 {
                return false;
            }
            let readable = if has_registered_guest_ranges() {
                is_guest_readable_cached(addr, 256)
            } else {
                ensure_guest_range_readable(addr, 256)
            };
            if !readable {
                return false;
            }
            let sl = unsafe { std::slice::from_raw_parts(addr as usize as *const u8, 256) };
            sl.iter().any(|&b| b != 0)
        };
        let primary_tsharp = cs_res
            .images
            .iter()
            .copied()
            .filter(|t| t.img_type != 10 && t.width >= 16 && t.height >= 16 && !cs_ram_nonzero(t.base_addr))
            .max_by_key(|t| u64::from(t.width) * u64::from(t.height));
        let primary_vsharp = cs_res.buffers.first().copied();
        let primary_ssharp = cs_res.samplers.first().copied();
        // Fase 17/31: recolectar hasta 16 descriptores `T#` 2D (excluyendo `img_type == 10`) en orden SRT.
        let mut tsharps: [Option<Rdna2ImageDesc>; MAX_EVENT_TSHARPS] = [None; MAX_EVENT_TSHARPS];
        let mut tsharp_slot_count: usize = 0;
        for img in &cs_res.images {
            if img.img_type == 10 {
                continue;
            }
            if tsharp_slot_count >= MAX_EVENT_TSHARPS {
                break;
            }
            if tsharps[..tsharp_slot_count]
                .iter()
                .any(|existing| existing.map(|e| e.base_addr == img.base_addr).unwrap_or(false))
            {
                continue;
            }
            tsharps[tsharp_slot_count] = Some(*img);
            tsharp_slot_count += 1;
        }

        let matched_cs = cs_pgm != 0 && has_shader_fn(cs_pgm);
        if matched_cs {
            self.matched_shader_dispatches = self.matched_shader_dispatches.saturating_add(1);
        }
        self.dispatch_count = self.dispatch_count.saturating_add(1);
        summary.dispatches_in_submit = summary.dispatches_in_submit.saturating_add(1);
        self.vsharp_decoded_total = self.vsharp_decoded_total.saturating_add(u64::from(vsharp_count));
        self.tsharp_decoded_total = self.tsharp_decoded_total.saturating_add(u64::from(tsharp_count));
        self.ssharp_decoded_total = self.ssharp_decoded_total.saturating_add(u64::from(ssharp_count));
        self.srt_ptrs_followed_total = self
            .srt_ptrs_followed_total
            .saturating_add(u64::from(srt_ptrs_followed));
        if vsharp_count > 0 || tsharp_count > 0 || ssharp_count > 0 {
            self.dispatches_with_descriptors = self.dispatches_with_descriptors.saturating_add(1);
        }
        if cs_ud.iter().any(|&w| w != 0) {
            self.last_cs_user_data = cs_ud;
        }
        if let Some(t) = primary_tsharp {
            self.last_tsharp = Some(t);
            // Fase 16: no marcar como superficie UAV escrita por GPU las texturas que ya
            // contienen datos poblados en RAM CPU (p. ej. atlas/LUTs como 0x9000020000),
            // para evitar que un compute de solo lectura secuestre su carga desde RAM.
            let ram_populated = cs_ram_nonzero(t.base_addr);
            if !ram_populated
                && t.width >= 16
                && t.height >= 16
                && self.gpu_written_surfaces.len() < 1024
            {
                self.gpu_written_surfaces.insert(t.base_addr);
            }
        }
        // Fase 30: si un compute escribe/usa como UAV 2D la VA exacta pendiente de clear CB0,
        // invalidar `pending_cb0_clear_addr` para que un draw posterior con blending no borre la salida CS.
        if self.pending_cb0_clear_addr != 0 {
            let target_cb0 = self.pending_cb0_clear_addr;
            let touched_by_uav = cs_res.images.iter().any(|img| {
                img.base_addr == target_cb0
                    && img.width >= 16
                    && img.height >= 16
                    && !cs_ram_nonzero(img.base_addr)
            });
            if touched_by_uav {
                self.pending_cb0_clear_addr = 0;
            }
        }
        if let Some(v) = primary_vsharp {
            self.last_vsharp = Some(v);
        }
        let cs_srt_ptr = if cs_res.primary_srt_ptr != 0 {
            cs_res.primary_srt_ptr
        } else {
            self.last_cs_srt_ptr
        };
        // Fase 29 (Bloque C): registrar paginas 64 KiB de V# Compute y args indirectos
        // para filtrar `MEM_FILL`/`MEM_WRITE`/`MEM_COPY` que no tocan SSBOs en GPU.
        // Fase 32/33: detectar clears Compute sobre HTILE/Depth.
        // Primero comprobar el `V#` inline directo en `eff_cs_ud[0..4]` contra `known_htile_to_depth`
        // (caso `cs=...8200` fast-clear HTILE incluso si `ud` conserva cola pegajosa), y luego el
        // camino general exigiendo `tsharp_count == 0`, sin imagenes UAV y `cs_res.buffers.len() <= 1`
        // (excluye shaders multi-buffer como `cs=0x8000417600` con 4 V#).
        if !self.known_htile_to_depth.is_empty() || !self.known_depth_vas.is_empty() {
            let mut matched_clear: Option<(u64, u8)> = None;
            if let Some(desc) = read_inline_vsharp_from_ud(eff_cs_ud, 0) {
                if desc.byte_size() >= 16384 {
                    if let Some(&depth_va) = self.known_htile_to_depth.get(&desc.base_addr) {
                        matched_clear = Some((depth_va, 0x3));
                    }
                }
            }
            if matched_clear.is_none()
                && tsharp_count == 0
                && cs_res.images.is_empty()
                && cs_res.buffers.len() <= 1
            {
                for buf in &cs_res.buffers {
                    if buf.byte_size() < 16384 {
                        continue;
                    }
                    if let Some(&depth_va) = self.known_htile_to_depth.get(&buf.base_addr) {
                        matched_clear = Some((depth_va, 0x3));
                        break;
                    }
                    if self.known_depth_vas.contains(&buf.base_addr) {
                        matched_clear = Some((buf.base_addr, 0x1));
                        break;
                    }
                }
                if matched_clear.is_none() {
                    let ud_pairs_end = eff_cs_ud.len() & !1usize;
                    for i in (0..ud_pairs_end).step_by(2) {
                        let ptr = (u64::from(eff_cs_ud[i + 1]) << 32) | u64::from(eff_cs_ud[i]);
                        if ptr < 0x10000 || (ptr & 0xFF) != 0 {
                            continue;
                        }
                        if let Some(&depth_va) = self.known_htile_to_depth.get(&ptr) {
                            matched_clear = Some((depth_va, 0x3));
                            break;
                        }
                        if self.known_depth_vas.contains(&ptr) {
                            matched_clear = Some((ptr, 0x1));
                            break;
                        }
                    }
                }
                if matched_clear.is_none()
                    && cs_srt_ptr >= 0x10000
                    && (cs_srt_ptr & 3) == 0
                    && (is_guest_readable_cached(cs_srt_ptr, 256) || ensure_guest_range_readable(cs_srt_ptr, 256))
                {
                    let mut srt_words = [0u32; 64];
                    unsafe {
                        std::ptr::copy_nonoverlapping(
                            cs_srt_ptr as usize as *const u32,
                            srt_words.as_mut_ptr(),
                            64,
                        );
                    }
                    for i in (0..64).step_by(2) {
                        let ptr = (u64::from(srt_words[i + 1]) << 32) | u64::from(srt_words[i]);
                        if ptr < 0x10000 || (ptr & 0xFF) != 0 {
                            continue;
                        }
                        if let Some(&depth_va) = self.known_htile_to_depth.get(&ptr) {
                            matched_clear = Some((depth_va, 0x3));
                            break;
                        }
                        if self.known_depth_vas.contains(&ptr) {
                            matched_clear = Some((ptr, 0x1));
                            break;
                        }
                    }
                }
            }
            if let Some((depth_va, mask)) = matched_clear {
                if self.pending_db_clear_flags.len() < 64
                    || self.pending_db_clear_flags.contains_key(&depth_va)
                {
                    let entry = self.pending_db_clear_flags.entry(depth_va).or_insert(0);
                    *entry |= mask;
                    self.db_clear_hits[2] = self.db_clear_hits[2].saturating_add(1);
                }
            }
        }
        if !cs_res.buffers.is_empty() {
            self.gpu_ssbo_hints_active = true;
            for buf in &cs_res.buffers {
                self.register_gpu_ssbo_hint_range(buf.base_addr, buf.byte_size());
            }
        }
        if indirect_addr_out >= 0x10000 {
            self.register_indirect_hint_range(indirect_addr_out, 64);
        }
        if let Some(s) = primary_ssharp {
            self.last_ssharp = Some(s);
        }
        if cs_srt_ptr != 0 {
            self.last_cs_srt_ptr = cs_srt_ptr;
        }
        if cs_pgm != 0 {
            self.last_cs_pgm = cs_pgm;
        }
        let op_seq = self.next_op_seq();
        if self.recent_dispatches.len() >= PM4_DISPATCH_SNAPSHOT_POOL_LEN {
            if let Some(evicted) = self.recent_dispatches.pop_front() {
                self.dispatches_dropped = self.dispatches_dropped.saturating_add(1);
                // Fase 21: distinguir expulsiones historicas de dispatches realmente no drenados.
                if evicted.dispatch_seq > self.last_drained_dispatch_seq {
                    self.undrained_dispatches_dropped =
                        self.undrained_dispatches_dropped.saturating_add(1);
                    self.min_live_op_seq =
                        self.min_live_op_seq.max(evicted.op_seq.saturating_add(1));
                }
            }
        }
        self.capture_dispatch_snapshot(
            self.dispatch_count,
            cs_srt_ptr,
            &cs_ud,
            primary_vsharp,
        );
        self.recent_dispatches.push_back(Pm4DispatchEvent {
            dispatch_seq: self.dispatch_count,
            op_seq,
            submit_seq: self.submit_seq,
            is_async_compute,
            opcode,
            is_indirect,
            indirect_addr: indirect_addr_out,
            groups_x: gx,
            groups_y: gy,
            groups_z: gz,
            threads_x,
            threads_y,
            threads_z,
            compute_pgm_rsrc2,
            cs_pgm,
            matched_cs_shader: matched_cs,
            cs_srt_ptr,
            user_data_head: [cs_ud[0], cs_ud[1], cs_ud[2], cs_ud[3]],
            cs_ud,
            vsharp_count,
            tsharp_count,
            ssharp_count,
            srt_ptrs_followed,
            primary_tsharp,
            tsharps,
            tsharp_slot_count: tsharp_slot_count as u8,
            primary_vsharp,
        });
    }

    /// Completa un paquete PM4 `RELEASE_MEM` (`0x49`) escribiendo el GPU label de 32 o 64 bits
    /// en memoria invitada validada para desbloquear esperas de CPU/JobWorkers.
    /// Devuelve `true` si el paquete solicita interrupcion EOP (`int_sel != 0` en bits `[26:24]`).
    fn apply_release_mem(payload: &[u32], elapsed_ticks: u64) -> bool {
        if payload.len() < 6 {
            return false;
        }
        let data_sel = (payload[1] >> 29) & 0x7;
        let int_sel = (payload[1] >> 24) & 0x7;
        let addr_lo = u64::from(payload[2]) & !3u64;
        let addr_hi = u64::from(payload[3]);
        let dst_addr = (addr_hi << 32) | addr_lo;
        let data_lo = u64::from(payload[4]);
        let data_hi = payload.get(5).copied().map(u64::from).unwrap_or(0);
        match data_sel {
            1 => {
                // Escritura inmediata de 32 bits.
                if ensure_guest_range_writable(dst_addr, 4) {
                    unsafe {
                        std::ptr::write_unaligned(dst_addr as usize as *mut u32, data_lo as u32);
                    }
                }
            }
            2 => {
                // Escritura inmediata de 64 bits.
                if ensure_guest_range_writable(dst_addr, 8) {
                    unsafe {
                        std::ptr::write_unaligned(
                            dst_addr as usize as *mut u64,
                            (data_hi << 32) | data_lo,
                        );
                    }
                }
            }
            3 | 4 => {
                // Timestamp monotono de 64 bits (GPU clock / perf counter).
                if ensure_guest_range_writable(dst_addr, 8) {
                    unsafe {
                        std::ptr::write_unaligned(dst_addr as usize as *mut u64, elapsed_ticks);
                    }
                }
            }
            _ => {}
        }
        int_sel != 0
    }

    /// Completa `EVENT_WRITE_EOP` (`0x47`) cuando selecciona escritura a memoria.
    fn apply_event_write_eop(payload: &[u32], elapsed_ticks: u64) {
        if payload.len() < 5 {
            return;
        }
        let addr_lo = u64::from(payload[1]) & !3u64;
        let addr_hi = u64::from(payload[2] & 0xFFFF);
        let data_sel = (payload[2] >> 29) & 0x7;
        let dst_addr = (addr_hi << 32) | addr_lo;
        let data_lo = u64::from(payload[3]);
        let data_hi = u64::from(payload[4]);
        match data_sel {
            1 => {
                if ensure_guest_range_writable(dst_addr, 4) {
                    unsafe {
                        std::ptr::write_unaligned(dst_addr as usize as *mut u32, data_lo as u32);
                    }
                }
            }
            2 => {
                if ensure_guest_range_writable(dst_addr, 8) {
                    unsafe {
                        std::ptr::write_unaligned(
                            dst_addr as usize as *mut u64,
                            (data_hi << 32) | data_lo,
                        );
                    }
                }
            }
            3 | 4 => {
                if ensure_guest_range_writable(dst_addr, 8) {
                    unsafe {
                        std::ptr::write_unaligned(dst_addr as usize as *mut u64, elapsed_ticks);
                    }
                }
            }
            _ => {}
        }
    }

    /// Completa `WRITE_DATA` (`0x37`) cuando el destino es memoria del sistema/GPU (`dst_sel = 2 | 5`).
    fn apply_write_data(&mut self, payload: &[u32]) {
        if payload.len() < 4 {
            return;
        }
        let control = payload[0];
        let dst_sel = (control >> 8) & 0xF;
        let addr_lo = u64::from(payload[1]) & !3u64;
        let addr_hi = u64::from(payload[2]);
        let dst_addr = (addr_hi << 32) | addr_lo;
        // `2` = memory_async, `5` = memory_sync en PM4 GFX10+.
        let data = &payload[3..];
        let bytes = data.len().saturating_mul(4);
        if dst_sel != 2 && dst_sel != 5 {
            return;
        }
        let writable = bytes > 0 && ensure_guest_range_writable(dst_addr, bytes);
        if writable {
            unsafe {
                std::ptr::copy_nonoverlapping(
                    data.as_ptr(),
                    dst_addr as usize as *mut u32,
                    data.len(),
                );
            }
            // Fase 26/29/31/32: encolar escrituras <= 64 B en paginas SSBO Compute y hasta
            // 256 B en una sola op sobre `indirect_page_hints` con `PM4_GDS_OP_FLAG_INDIRECT_HINT`.
            let is_ind = dst_addr >= 0x10000 && self.indirect_page_hints.contains(&(dst_addr >> 12));
            if dst_addr >= 0x10000
                && ((bytes <= 64 && self.is_gpu_ssbo_hint(dst_addr)) || (bytes <= 256 && is_ind))
            {
                let mut inline_data = [0u8; 256];
                for (i, &w) in data.iter().enumerate() {
                    inline_data[i * 4..(i + 1) * 4].copy_from_slice(&w.to_le_bytes());
                }
                self.push_gds_op(Pm4GdsOp {
                    kind: PM4_GDS_OP_MEM_WRITE,
                    flags: if is_ind { PM4_GDS_OP_FLAG_INDIRECT_HINT } else { 0 },
                    mem_va: dst_addr,
                    size_bytes: bytes as u32,
                    inline_len: bytes as u32,
                    inline_data,
                    ..Pm4GdsOp::default()
                });
            }
        }
    }

    /// Completa `COPY_DATA` (`0x40`) para copias inmediatas o memoria->memoria de 32/64 bits.
    fn apply_copy_data(&mut self, payload: &[u32]) {
        if payload.len() < 5 {
            return;
        }
        let flags = payload[0];
        let src_sel = flags & 0xF;
        let dst_sel = (flags >> 8) & 0xF;
        let is_64 = ((flags >> 16) & 1) != 0;
        let dst_addr = (u64::from(payload[4]) << 32) | (u64::from(payload[3]) & !3u64);
        let dst_is_mem = dst_sel == 2 || dst_sel == 5;
        if !dst_is_mem {
            return;
        }
        let src_val: Option<u64> = match src_sel {
            // `src_sel == 4`: valor inmediato en payload[1..=2].
            4 => Some((u64::from(payload[2]) << 32) | u64::from(payload[1])),
            // `src_sel == 1 | 2`: lectura desde memoria invitada.
            1 | 2 => {
                let src_addr = (u64::from(payload[2]) << 32) | (u64::from(payload[1]) & !3u64);
                let sz = if is_64 { 8 } else { 4 };
                if ensure_guest_range_readable(src_addr, sz) {
                    unsafe {
                        if is_64 {
                            Some(std::ptr::read_unaligned(src_addr as usize as *const u64))
                        } else {
                            Some(u64::from(std::ptr::read_unaligned(
                                src_addr as usize as *const u32,
                            )))
                        }
                    }
                } else {
                    None
                }
            }
            _ => None,
        };
        if let Some(val) = src_val {
            let mut wrote_bytes: u32 = 0;
            if is_64 {
                if ensure_guest_range_writable(dst_addr, 8) {
                    unsafe {
                        std::ptr::write_unaligned(dst_addr as usize as *mut u64, val);
                    }
                    wrote_bytes = 8;
                }
            } else if ensure_guest_range_writable(dst_addr, 4) {
                unsafe {
                    std::ptr::write_unaligned(dst_addr as usize as *mut u32, val as u32);
                }
                wrote_bytes = 4;
            }
            // Fase 30/32: propagar `COPY_DATA` a GPU si el destino toca una pagina SSBO/indirect conocida.
            if wrote_bytes > 0 && dst_addr >= 0x10000 && self.is_gpu_ssbo_hint(dst_addr) {
                let is_ind = self.indirect_page_hints.contains(&(dst_addr >> 12));
                let mut inline_data = [0u8; 256];
                if wrote_bytes == 8 {
                    inline_data[0..8].copy_from_slice(&val.to_le_bytes());
                } else {
                    inline_data[0..4].copy_from_slice(&(val as u32).to_le_bytes());
                }
                self.push_gds_op(Pm4GdsOp {
                    kind: PM4_GDS_OP_MEM_WRITE,
                    flags: if is_ind { PM4_GDS_OP_FLAG_INDIRECT_HINT } else { 0 },
                    mem_va: dst_addr,
                    size_bytes: wrote_bytes,
                    inline_len: wrote_bytes,
                    inline_data,
                    ..Pm4GdsOp::default()
                });
            }
        }
    }

    /// Procesa `DMA_DATA` (`0x50`): soporta rellenos (`src_sel == 2`), copias memoria<->memoria
    /// (`sel == 0 | 3 TC_L2`) y buffer GDS de 64 KiB (`sel == 1`, segun `anyps5_Pm4.cpp`).
    #[inline]
    fn next_op_seq(&mut self) -> u64 {
        self.op_seq = self.op_seq.saturating_add(1);
        self.op_seq
    }

    #[inline]
    fn register_gpu_ssbo_hint_range(&mut self, addr: u64, byte_size: u64) {
        const MAX_HINT_PAGES: usize = 32768;
        if addr < 0x10000 || self.gpu_ssbo_page_hints.len() >= MAX_HINT_PAGES {
            return;
        }
        // Fase 30: granularidad de 4 KiB (`addr >> 12`) para reducir falsos positivos
        // de WRITE_DATA/DMA_DATA vecinos sobre `ssbo_buffer_cache_`.
        let start_page = addr >> 12;
        let span = byte_size.clamp(1, 256 * 1024); // Fase 32: hasta 64 paginas (256 KiB) por V#
        let end_page = addr.saturating_add(span.saturating_sub(1)) >> 12;
        let mut p = start_page;
        while p <= end_page && self.gpu_ssbo_page_hints.len() < MAX_HINT_PAGES {
            self.gpu_ssbo_page_hints.insert(p);
            p = p.saturating_add(1);
        }
    }

    #[inline]
    fn register_indirect_hint_range(&mut self, addr: u64, byte_size: u64) {
        const MAX_INDIRECT_HINT_PAGES: usize = 8192;
        if addr < 0x10000 {
            return;
        }
        let start_page = addr >> 12;
        let span = byte_size.clamp(1, 65536);
        let end_page = addr.saturating_add(span.saturating_sub(1)) >> 12;
        let mut p = start_page;
        while p <= end_page && self.indirect_page_hints.len() < MAX_INDIRECT_HINT_PAGES {
            self.indirect_page_hints.insert(p);
            p = p.saturating_add(1);
        }
        self.register_gpu_ssbo_hint_range(addr, byte_size);
    }

    #[inline]
    fn is_gpu_ssbo_hint(&self, addr: u64) -> bool {
        if !self.gpu_ssbo_hints_active {
            return true;
        }
        if addr < 0x10000 {
            return false;
        }
        let page = addr >> 12;
        self.indirect_page_hints.contains(&page) || self.gpu_ssbo_page_hints.contains(&page)
    }

    fn push_gds_op(&mut self, mut op: Pm4GdsOp) {
        const MAX_GDS_OPS: usize = 16384;
        // Fase 30: coalescing conservador solo cuando el ultimo op en cola es inmediatamente
        // adyacente en `op_seq` (sin draw/dispatch intermedio) y aun no fue drenado.
        if let Some(prev) = self.recent_gds_ops.back_mut() {
            if prev.op_seq == self.op_seq && prev.op_seq > self.last_drained_gds_op_seq {
                if prev.kind == PM4_GDS_OP_MEM_WRITE && op.kind == PM4_GDS_OP_MEM_WRITE {
                    let prev_len = prev.inline_len as usize;
                    let cur_len = op.inline_len as usize;
                    if prev.mem_va == op.mem_va && prev_len == cur_len && cur_len <= 256 {
                        prev.inline_data[..cur_len].copy_from_slice(&op.inline_data[..cur_len]);
                        prev.flags |= op.flags;
                        return;
                    }
                    if prev.mem_va.saturating_add(prev.inline_len as u64) == op.mem_va
                        && prev_len + cur_len <= 256
                    {
                        prev.inline_data[prev_len..prev_len + cur_len]
                            .copy_from_slice(&op.inline_data[..cur_len]);
                        prev.inline_len = (prev_len + cur_len) as u32;
                        prev.size_bytes = prev.inline_len;
                        prev.flags |= op.flags;
                        return;
                    }
                } else if prev.kind == PM4_GDS_OP_MEM_FILL
                    && op.kind == PM4_GDS_OP_MEM_FILL
                    && prev.fill_value == op.fill_value
                {
                    if prev.mem_va == op.mem_va && prev.size_bytes == op.size_bytes {
                        prev.flags |= op.flags;
                        return;
                    }
                    let merged = prev.size_bytes.saturating_add(op.size_bytes);
                    if prev.mem_va.saturating_add(prev.size_bytes as u64) == op.mem_va
                        && merged <= 65536
                    {
                        prev.size_bytes = merged;
                        prev.flags |= op.flags;
                        return;
                    }
                }
            }
        }
        op.op_seq = self.next_op_seq();
        self.gds_ops_count = self.gds_ops_count.saturating_add(1);
        if self.recent_gds_ops.len() >= MAX_GDS_OPS {
            if let Some(evicted) = self.recent_gds_ops.pop_front() {
                if evicted.op_seq > self.last_drained_gds_op_seq {
                    self.undrained_gds_ops_dropped =
                        self.undrained_gds_ops_dropped.saturating_add(1);
                    self.min_live_op_seq =
                        self.min_live_op_seq.max(evicted.op_seq.saturating_add(1));
                }
            }
            self.gds_ops_dropped = self.gds_ops_dropped.saturating_add(1);
        }
        self.recent_gds_ops.push_back(op);
    }

    fn apply_dma_data(&mut self, payload: &[u32]) {
        const GDS_BYTES: usize = 0x1_0000;
        if payload.len() < 6 {
            return;
        }
        let header = payload[0];
        let command = payload[5];
        let raw_dst_sel =
            ((header >> 20) & 0x3) | ((command >> 25) & 0x4) | ((command >> 26) & 0x8);
        let raw_src_sel =
            ((header >> 29) & 0x3) | ((command >> 24) & 0x4) | ((command >> 25) & 0x8);
        let dst_sel = if raw_dst_sel == (1 | 12) { 1 } else { raw_dst_sel };
        let src_sel = if raw_src_sel == (1 | 12) { 1 } else { raw_src_sel };
        let src_lo = u64::from(payload[1]);
        let src_hi = u64::from(payload[2]);
        let dst_lo = u64::from(payload[3]);
        let dst_hi = u64::from(payload[4]);
        let byte_count = command & 0x03FF_FFFF;

        let src_or_pattern = (src_hi << 32) | src_lo;
        let dst_addr = (dst_hi << 32) | dst_lo;
        let is_fill = src_sel == 2;
        if is_fill {
            self.dma_fill_pkts = self.dma_fill_pkts.saturating_add(1);
        } else {
            self.dma_copy_pkts = self.dma_copy_pkts.saturating_add(1);
        }

        let is_mem_sel = |sel: u32| sel == 0 || sel == 3;
        let gds_ok = |off: u64, len: usize| {
            off <= GDS_BYTES as u64 && len <= GDS_BYTES - (off as usize)
        };

        let mut applied = false;
        let count_usize = byte_count as usize;
        if count_usize > 0 && count_usize <= MAX_SAFE_DMA_BYTES && dst_sel != 2 {
            if is_fill && dst_sel == 1 {
                if dst_hi == 0 && gds_ok(dst_lo, count_usize) {
                    if self.gds_mem.len() < GDS_BYTES {
                        self.gds_mem.resize(GDS_BYTES, 0);
                    }
                    let pat = payload[1].to_le_bytes();
                    let base = dst_lo as usize;
                    for i in 0..count_usize {
                        self.gds_mem[base + i] = pat[i & 3];
                    }
                    self.gds_gen = self.gds_gen.wrapping_add(1);
                    self.push_gds_op(Pm4GdsOp {
                        kind: PM4_GDS_OP_FILL,
                        dst_gds_off: dst_lo as u32,
                        size_bytes: byte_count,
                        fill_value: payload[1],
                        ..Pm4GdsOp::default()
                    });
                    applied = true;
                }
            } else if is_fill && is_mem_sel(dst_sel) {
                if ensure_guest_range_writable(dst_addr, count_usize) {
                    let pattern = payload[1];
                    let dwords = count_usize / 4;
                    let rem = count_usize % 4;
                    unsafe {
                        let dst_u32 = dst_addr as usize as *mut u32;
                        for i in 0..dwords {
                            std::ptr::write_unaligned(dst_u32.add(i), pattern);
                        }
                        if rem > 0 {
                            let pat_bytes = pattern.to_le_bytes();
                            let tail = (dst_addr as usize + dwords * 4) as *mut u8;
                            std::ptr::copy_nonoverlapping(pat_bytes.as_ptr(), tail, rem);
                        }
                    }
                    applied = true;
                    // Fase 32 (Bloque A): detectar DMA_FILL >= 16 KiB sobre HTILE o DepthVA conocidos.
                    if count_usize >= 16384 && dst_addr >= 0x10000 {
                        let matched_db = if let Some(&depth_va) = self.known_htile_to_depth.get(&dst_addr) {
                            Some((depth_va, 0x3u8))
                        } else if self.known_depth_vas.contains(&dst_addr) {
                            Some((dst_addr, 0x1u8))
                        } else {
                            None
                        };
                        if let Some((depth_va, mask)) = matched_db {
                            if self.pending_db_clear_flags.len() < 64
                                || self.pending_db_clear_flags.contains_key(&depth_va)
                            {
                                let entry = self.pending_db_clear_flags.entry(depth_va).or_insert(0);
                                *entry |= mask;
                                self.db_clear_hits[1] = self.db_clear_hits[1].saturating_add(1);
                            }
                        }
                    }
                    // Fase 26/29/32: encolar rellenos de memoria <= 65536 B solo si tocan paginas SSBO/indirect.
                    if dst_addr >= 0x10000 && count_usize <= 65536 && self.is_gpu_ssbo_hint(dst_addr) {
                        let is_ind = self.indirect_page_hints.contains(&(dst_addr >> 12));
                        self.push_gds_op(Pm4GdsOp {
                            kind: PM4_GDS_OP_MEM_FILL,
                            flags: if is_ind { PM4_GDS_OP_FLAG_INDIRECT_HINT } else { 0 },
                            mem_va: dst_addr,
                            size_bytes: byte_count,
                            fill_value: pattern,
                            ..Pm4GdsOp::default()
                        });
                    }
                    // Guardamos pista de color y direccion si el relleno parece un clear de superficie (>= 64 KiB).
                    if count_usize >= 65536 {
                        self.pending_cb0_clear_addr = dst_addr;
                        self.last_clear_rgba = Some([
                            (pattern & 0xFF) as f32 / 255.0,
                            ((pattern >> 8) & 0xFF) as f32 / 255.0,
                            ((pattern >> 16) & 0xFF) as f32 / 255.0,
                            ((pattern >> 24) & 0xFF) as f32 / 255.0,
                        ]);
                    }
                }
            } else if src_sel == 1 && is_mem_sel(dst_sel) {
                if src_hi == 0 && gds_ok(src_lo, count_usize) {
                    if self.gds_mem.len() < GDS_BYTES {
                        self.gds_mem.resize(GDS_BYTES, 0);
                    }
                    // Fase 19: NO pisar dst_addr en RAM CPU con ceros frios de self.gds_mem;
                    // encolamos la copia GDS -> indirect_args_buf en GPU con su op_seq exacto.
                    if dst_addr >= 0x10000 {
                        self.push_gds_op(Pm4GdsOp {
                            kind: PM4_GDS_OP_COPY_GDS_TO_MEM,
                            src_gds_off: src_lo as u32,
                            mem_va: dst_addr,
                            size_bytes: byte_count,
                            ..Pm4GdsOp::default()
                        });
                        applied = true;
                    }
                }
            } else if is_mem_sel(src_sel) && dst_sel == 1 {
                if dst_hi == 0
                    && gds_ok(dst_lo, count_usize)
                    && ensure_guest_range_readable(src_or_pattern, count_usize)
                {
                    if self.gds_mem.len() < GDS_BYTES {
                        self.gds_mem.resize(GDS_BYTES, 0);
                    }
                    let base = dst_lo as usize;
                    unsafe {
                        std::ptr::copy_nonoverlapping(
                            src_or_pattern as usize as *const u8,
                            self.gds_mem[base..base + count_usize].as_mut_ptr(),
                            count_usize,
                        );
                    }
                    self.gds_gen = self.gds_gen.wrapping_add(1);
                    let mut inline_data = [0u8; 256];
                    let inline_len = count_usize.min(256);
                    inline_data[..inline_len]
                        .copy_from_slice(&self.gds_mem[base..base + inline_len]);
                    self.push_gds_op(Pm4GdsOp {
                        kind: PM4_GDS_OP_COPY_MEM_TO_GDS,
                        dst_gds_off: dst_lo as u32,
                        mem_va: src_or_pattern,
                        size_bytes: byte_count,
                        inline_len: inline_len as u32,
                        inline_data,
                        ..Pm4GdsOp::default()
                    });
                    applied = true;
                }
            } else if src_sel == 1 && dst_sel == 1 {
                if src_hi == 0
                    && dst_hi == 0
                    && gds_ok(src_lo, count_usize)
                    && gds_ok(dst_lo, count_usize)
                {
                    if self.gds_mem.len() < GDS_BYTES {
                        self.gds_mem.resize(GDS_BYTES, 0);
                    }
                    let s = src_lo as usize;
                    let d = dst_lo as usize;
                    self.gds_mem.copy_within(s..s + count_usize, d);
                    self.gds_gen = self.gds_gen.wrapping_add(1);
                    self.push_gds_op(Pm4GdsOp {
                        kind: PM4_GDS_OP_COPY_GDS_TO_GDS,
                        src_gds_off: src_lo as u32,
                        dst_gds_off: dst_lo as u32,
                        size_bytes: byte_count,
                        ..Pm4GdsOp::default()
                    });
                    applied = true;
                }
            } else if is_mem_sel(src_sel)
                && is_mem_sel(dst_sel)
                && ensure_guest_range_readable(src_or_pattern, count_usize)
                && ensure_guest_range_writable(dst_addr, count_usize)
            {
                unsafe {
                    std::ptr::copy(
                        src_or_pattern as usize as *const u8,
                        dst_addr as usize as *mut u8,
                        count_usize,
                    );
                }
                applied = true;
                // Fase 28/29/30: propagar copias DMA Mem->Mem <= 65536 B si origen o destino toca
                // una pagina SSBO Compute/indirect conocida (evita saturar `recent_gds_ops` con copias CPU).
                if src_or_pattern >= 0x10000
                    && dst_addr >= 0x10000
                    && count_usize <= 65536
                    && (self.is_gpu_ssbo_hint(src_or_pattern) || self.is_gpu_ssbo_hint(dst_addr))
                {
                    if self.gpu_ssbo_hints_active {
                        let src_is_ind = self.indirect_page_hints.contains(&(src_or_pattern >> 12));
                        let dst_is_ind = self.indirect_page_hints.contains(&(dst_addr >> 12));
                        if (src_is_ind || dst_is_ind) && count_usize <= 1024 {
                            self.register_indirect_hint_range(dst_addr, byte_count as u64);
                            self.register_indirect_hint_range(src_or_pattern, byte_count as u64);
                        } else {
                            self.register_gpu_ssbo_hint_range(dst_addr, byte_count as u64);
                        }
                    }
                    let dst_is_ind = self.indirect_page_hints.contains(&(dst_addr >> 12));
                    self.push_gds_op(Pm4GdsOp {
                        kind: PM4_GDS_OP_MEM_COPY,
                        flags: if dst_is_ind { PM4_GDS_OP_FLAG_INDIRECT_HINT } else { 0 },
                        src_mem_va: src_or_pattern,
                        mem_va: dst_addr,
                        size_bytes: byte_count,
                        ..Pm4GdsOp::default()
                    });
                }
            }
        }

        if self.recent_dmas.len() >= 32 {
            self.recent_dmas.remove(0);
        }
        self.recent_dmas.push(Pm4DmaEvent {
            submit_seq: self.submit_seq,
            is_fill,
            src_or_pattern,
            dst_addr,
            size_bytes: byte_count,
            applied,
        });
    }

    /// Devuelve el histograma de opcodes PM4 Type-3 ordenado por frecuencia descendente.
    pub fn sorted_opcode_histogram(&self) -> Vec<(u8, u64, &'static str)> {
        let mut out: Vec<(u8, u64, &'static str)> = self
            .opcode_histogram
            .iter()
            .map(|(&op, &cnt)| (op, cnt, pm4_opcode_name(op)))
            .collect();
        out.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        out
    }

    /// Numero total de registros unicos escritos entre DCB y ACB por espacio.
    pub fn unique_context_reg_count(&self) -> u32 {
        (self.dcb_state.context_regs.len() + self.acb_state.context_regs.len()) as u32
    }

    pub fn unique_sh_reg_count(&self) -> u32 {
        (self.dcb_state.sh_regs.len() + self.acb_state.sh_regs.len()) as u32
    }

    pub fn unique_uconfig_reg_count(&self) -> u32 {
        (self.dcb_state.uconfig_regs.len() + self.acb_state.uconfig_regs.len()) as u32
    }
}

/// Fase 24/27: resultado del calculo de corte `op_seq` compartido entre colas PM4 activas,
/// incluyendo fronteras de frame marcadas por `IT_NOP` `"FLIP"` (`0x464C_4950`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pm4BatchCutoff {
    pub cutoff_op_seq: u64,
    pub has_more: bool,
    pub flip_reached: bool,
    pub flip_op_seq: u64,
    pub flip_fb_va: u64,
}

impl Pm4Tracker {
    /// Calcula el techo `cutoff_op_seq` compartido entre las colas PM4 activas (`max_* > 0`)
    /// para que un drenado atomico nunca adelante una cola respecto a otra en orden `op_seq`,
    /// deteniendo ademas el lote en el siguiente marcador `IT_NOP` `"FLIP"` pendiente.
    pub fn compute_drain_batch_cutoff(
        &self,
        after_dispatch_seq: u64,
        max_dispatches: usize,
        after_gds_op_seq: u64,
        max_gds_ops: usize,
        after_draw_seq: u64,
        max_draws: usize,
    ) -> Pm4BatchCutoff {
        let mut cutoff = u64::MAX;
        let mut has_more = false;
        let floor_op = self.min_live_op_seq;
        if max_dispatches > 0 {
            let start = self
                .recent_dispatches
                .partition_point(|ev| ev.dispatch_seq <= after_dispatch_seq || ev.op_seq < floor_op);
            if self.recent_dispatches.len().saturating_sub(start) > max_dispatches {
                cutoff = cutoff.min(self.recent_dispatches[start + max_dispatches - 1].op_seq);
                has_more = true;
            }
        }
        if max_gds_ops > 0 {
            let start = self
                .recent_gds_ops
                .partition_point(|op| op.op_seq <= after_gds_op_seq || op.op_seq < floor_op);
            if self.recent_gds_ops.len().saturating_sub(start) > max_gds_ops {
                cutoff = cutoff.min(self.recent_gds_ops[start + max_gds_ops - 1].op_seq);
                has_more = true;
            }
        }
        if max_draws > 0 {
            let start = self
                .recent_draws
                .partition_point(|ev| ev.draw_seq <= after_draw_seq || ev.op_seq < floor_op);
            if self.recent_draws.len().saturating_sub(start) > max_draws {
                cutoff = cutoff.min(self.recent_draws[start + max_draws - 1].op_seq);
                has_more = true;
            }
        }
        let mut flip_reached = false;
        let mut flip_op_seq = 0u64;
        let mut flip_fb_va = 0u64;
        // Fase 28: cortar en el PRIMER marcador FLIP <= cutoff para no mezclar 2 frames
        // invitados en el mismo submit Vulkan (evita agotar `kMaxTexUploadsPerFrame` en el 2o frame
        // y reduce la latencia por submit para WASAPI). Si el backlog excede 1 frame, `has_more`
        // permite drenar el siguiente frame en el tick consecutivo.
        if let Some(&(target_flip, fb_va)) = self
            .recent_flip_op_seqs
            .iter()
            .find(|&&(op, _)| op > self.last_drained_flip_op_seq && op >= floor_op && op <= cutoff)
        {
            cutoff = target_flip;
            flip_reached = true;
            flip_op_seq = target_flip;
            flip_fb_va = fb_va;
            if !has_more {
                let more_d = max_dispatches > 0
                    && self
                        .recent_dispatches
                        .back()
                        .is_some_and(|e| e.dispatch_seq > after_dispatch_seq && e.op_seq > cutoff);
                let more_g = max_gds_ops > 0
                    && self
                        .recent_gds_ops
                        .back()
                        .is_some_and(|o| o.op_seq > after_gds_op_seq && o.op_seq > cutoff);
                let more_dr = max_draws > 0
                    && self
                        .recent_draws
                        .back()
                        .is_some_and(|e| e.draw_seq > after_draw_seq && e.op_seq > cutoff);
                let more_f = self.recent_flip_op_seqs.iter().any(|&(op, _)| op > cutoff);
                has_more = more_d || more_g || more_dr || more_f;
            }
        }
        Pm4BatchCutoff {
            cutoff_op_seq: cutoff,
            has_more,
            flip_reached,
            flip_op_seq,
            flip_fb_va,
        }
    }

    /// Fase 25/27: avanza los cursores `last_drained_*` hasta el final actual de las 3 colas
    /// (p. ej. mientras un video a pantalla completa de `Videodec2` cubre la ventana) y devuelve
    /// `(last_dispatch_seq, last_gds_op_seq, last_draw_seq, dma_total_pkts)`.
    pub fn advance_all_drained_to_latest(&mut self) -> (u64, u64, u64, u64) {
        // Fase 33: preservar `db_clear_mask` de draws no drenados que se saltan al avanzar cursores.
        for d in &self.recent_draws {
            if d.draw_seq <= self.last_drained_draw_seq || d.db_clear_mask == 0 {
                continue;
            }
            let d_va = if d.db_z_write_base >= 0x10000 {
                d.db_z_write_base
            } else if d.db_z_read_base >= 0x10000 {
                d.db_z_read_base
            } else {
                0
            };
            if d_va >= 0x10000
                && (self.deferred_drain_db_clears.len() < 64
                    || self.deferred_drain_db_clears.contains_key(&d_va))
            {
                *self.deferred_drain_db_clears.entry(d_va).or_insert(0) |= d.db_clear_mask;
            }
        }
        let last_d = self
            .recent_dispatches
            .back()
            .map(|e| e.dispatch_seq)
            .unwrap_or(self.last_drained_dispatch_seq);
        let last_g = self
            .recent_gds_ops
            .back()
            .map(|o| o.op_seq)
            .unwrap_or(self.last_drained_gds_op_seq);
        let last_dr = self
            .recent_draws
            .back()
            .map(|e| e.draw_seq)
            .unwrap_or(self.last_drained_draw_seq);
        let last_f = self
            .recent_flip_op_seqs
            .back()
            .map(|&(op, _)| op)
            .unwrap_or(self.last_drained_flip_op_seq);
        self.last_drained_dispatch_seq = self.last_drained_dispatch_seq.max(last_d);
        self.last_drained_gds_op_seq = self.last_drained_gds_op_seq.max(last_g);
        self.last_drained_draw_seq = self.last_drained_draw_seq.max(last_dr);
        self.last_drained_flip_op_seq = self.last_drained_flip_op_seq.max(last_f);
        self.recent_flip_op_seqs.clear();
        (
            self.last_drained_dispatch_seq,
            self.last_drained_gds_op_seq,
            self.last_drained_draw_seq,
            self.dma_fill_pkts.saturating_add(self.dma_copy_pkts),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pm4_type3(opcode: u8, payload_len: usize) -> u32 {
        assert!(payload_len >= 1);
        let count_field = (payload_len - 1) as u32;
        (3u32 << 30) | ((count_field & 0x3FFF) << 16) | (u32::from(opcode) << 8)
    }

    #[test]
    fn decodes_context_sh_draw_dispatch_and_matches_shaders() {
        let mut tracker = Pm4Tracker::default();
        let cb0_addr: u64 = 0x0000_0012_3456_7800;
        let vs_addr: u64 = 0x0000_0008_0001_2300;
        let ps_addr: u64 = 0x0000_0008_0004_5600;
        let cs_addr: u64 = 0x0000_0008_0009_AB00;

        let dcb = vec![
            // NOP de 1 dword (count = 0x3FFF)
            0xFFFF_1000,
            // SET_CONTEXT_REG: CB_COLOR0_BASE (0xA318 -> off 0x318)
            pm4_type3(IT_SET_CONTEXT_REG, 2),
            REG_CB_COLOR0_BASE - PM4_CONTEXT_REG_BASE,
            (cb0_addr >> 8) as u32,
            // SET_CONTEXT_REG: CB_COLOR0_BASE_EXT (0xA394 -> off 0x394)
            pm4_type3(IT_SET_CONTEXT_REG, 2),
            REG_CB_COLOR0_BASE_EXT - PM4_CONTEXT_REG_BASE,
            (cb0_addr >> 40) as u32,
            // SET_CONTEXT_REG: PA_SC_VPORT_SCISSOR_0_BR (1920x1080)
            pm4_type3(IT_SET_CONTEXT_REG, 2),
            REG_PA_SC_VPORT_SCISSOR_0_BR - PM4_CONTEXT_REG_BASE,
            (1080u32 << 16) | 1920u32,
            // SET_SH_REG: SPI_SHADER_PGM_LO/HI_VS
            pm4_type3(IT_SET_SH_REG, 3),
            REG_SPI_SHADER_PGM_LO_VS - PM4_SH_REG_BASE,
            (vs_addr >> 8) as u32,
            (vs_addr >> 40) as u32,
            // SET_SH_REG: SPI_SHADER_PGM_LO/HI_PS
            pm4_type3(IT_SET_SH_REG, 3),
            REG_SPI_SHADER_PGM_LO_PS - PM4_SH_REG_BASE,
            (ps_addr >> 8) as u32,
            (ps_addr >> 40) as u32,
            // NUM_INSTANCES = 4
            pm4_type3(IT_NUM_INSTANCES, 1),
            4,
            // DRAW_INDEX_AUTO (36 vertices)
            pm4_type3(IT_DRAW_INDEX_AUTO, 2),
            36,
            0x02,
            // Type-2 NOP
            0x8000_0000,
        ];

        let summary = tracker.process_words(&dcb, false, 1234, &|addr| {
            addr == vs_addr || addr == ps_addr || addr == cs_addr
        });
        assert_eq!(summary.type3_packets, 8);
        assert_eq!(summary.draws_in_submit, 1);
        assert_eq!(tracker.type2_packets, 1);
        assert_eq!(tracker.draw_count, 1);
        assert_eq!(tracker.matched_shader_draws, 1);
        assert_eq!(tracker.last_cb0_base, cb0_addr);
        assert_eq!(tracker.last_cb0_width, 1920);
        assert_eq!(tracker.last_cb0_height, 1080);
        let draw = tracker.recent_draws[0];
        assert_eq!(draw.count, 36);
        assert_eq!(draw.instance_count, 4);
        assert!(draw.matched_vs_shader);
        assert!(draw.matched_ps_shader);

        let acb = vec![
            pm4_type3(IT_SET_SH_REG, 3),
            REG_COMPUTE_PGM_LO - PM4_SH_REG_BASE,
            (cs_addr >> 8) as u32,
            (cs_addr >> 40) as u32,
            pm4_type3(IT_DISPATCH_DIRECT, 4),
            16,
            8,
            1,
            0x21,
        ];
        let sum_acb = tracker.process_words(&acb, true, 2000, &|addr| addr == cs_addr);
        assert_eq!(sum_acb.dispatches_in_submit, 1);
        assert_eq!(tracker.dispatch_count, 1);
        assert_eq!(tracker.matched_shader_dispatches, 1);
        assert_eq!(tracker.recent_dispatches[0].groups_x, 16);
        assert_eq!(tracker.recent_dispatches[0].groups_y, 8);
    }

    #[test]
    fn executes_release_mem_write_data_and_dma_fill_safely() {
        let mut tracker = Pm4Tracker::default();
        let mut label64: u64 = 0;
        let mut write_target: [u32; 2] = [0; 2];
        let mut dma_dst: [u32; 16] = [0; 16];

        let label_addr = (&mut label64 as *mut u64) as usize as u64;
        let write_addr = write_target.as_mut_ptr() as usize as u64;
        let dma_addr = dma_dst.as_mut_ptr() as usize as u64;

        let pkt = vec![
            // RELEASE_MEM (data_sel = 2 -> 64-bit)
            pm4_type3(IT_RELEASE_MEM, 7),
            0x28,
            2u32 << 29,
            (label_addr & 0xFFFF_FFFC) as u32,
            (label_addr >> 32) as u32,
            0xDEAD_BEEF,
            0x0123_4567,
            0,
            // WRITE_DATA (dst_sel = 5 -> memory sync)
            pm4_type3(IT_WRITE_DATA, 5),
            5u32 << 8,
            (write_addr & 0xFFFF_FFFC) as u32,
            (write_addr >> 32) as u32,
            0x1122_3344,
            0x5566_7788,
            // DMA_DATA fill (src_sel = 2, dst_sel = 0, 64 bytes con 0xFF336699)
            pm4_type3(IT_DMA_DATA, 6),
            2u32 << 29,
            0xFF33_6699,
            0,
            dma_addr as u32,
            (dma_addr >> 32) as u32,
            64,
        ];

        tracker.process_words(&pkt, false, 9999, &|_| false);
        assert_eq!(label64, 0x0123_4567_DEAD_BEEF);
        assert_eq!(write_target, [0x1122_3344, 0x5566_7788]);
        assert!(dma_dst.iter().all(|&w| w == 0xFF33_6699));
        assert_eq!(tracker.release_mem_pkts, 1);
        assert_eq!(tracker.write_data_pkts, 1);
        assert_eq!(tracker.dma_fill_pkts, 1);
    }

    #[test]
    fn truncated_or_invalid_pm4_never_panics() {
        let mut tracker = Pm4Tracker::default();
        // Paquete que declara 500 dwords cuando solo hay 3.
        let bad = vec![0xC1F4_6900, 0x0000_0318, 0x1234_5678];
        let summary = tracker.process_words(&bad, false, 0, &|_| false);
        assert_eq!(summary.type3_packets, 0);
        // Puntero nulo o direccion invalida no debe crashear.
        let s2 = tracker.process_guest_command_buffer(0x100, 1024, false, 0, &|_| false);
        assert_eq!(s2.type3_packets, 0);
    }

    #[test]
    fn fase12_decodes_rdna2_vsharp_tsharp_ssharp_and_user_data_srt() {
        // Backing buffers reales en el proceso para que `ensure_guest_range_readable` valide.
        let v_backing = vec![0xAAu8; 4096];
        let t_backing = vec![0x55u8; 4096];
        let v_addr = v_backing.as_ptr() as usize as u64;
        let t_addr_raw = t_backing.as_ptr() as usize as u64;
        let t_addr = (t_addr_raw + 255) & !255u64;

        // V# (4 dwords): base_addr, stride=16, num_records=64, format=0x14.
        let v_dw = [
            (v_addr & 0xFFFF_FFFF) as u32,
            (((v_addr >> 32) & 0xFFFF) as u32) | (16u32 << 16),
            64u32,
            (0x14u32 << 12) | 0x0FAC,
        ];
        let v_desc = Rdna2BufferDesc::decode(v_dw).expect("V# valido");
        assert_eq!(v_desc.base_addr, v_addr);
        assert_eq!(v_desc.stride, 16);
        assert_eq!(v_desc.byte_size(), 1024);

        // T# (8 dwords): 1920x1080, fmt=0x32, img_type=9 (2D).
        let w_m1 = 1920u32 - 1;
        let h_m1 = 1080u32 - 1;
        let t_dw = [
            ((t_addr >> 8) & 0xFFFF_FFFF) as u32,
            (((t_addr >> 40) & 0xFF) as u32) | (0x32u32 << 20) | ((w_m1 & 0x3) << 30),
            ((w_m1 >> 2) & 0x0FFF) | ((h_m1 & 0x3FFF) << 14),
            (9u32 << 28) | 0x0FAC,
            0,
            0,
            0,
            0,
        ];
        let t_desc = Rdna2ImageDesc::decode(t_dw).expect("T# valido");
        assert_eq!(t_desc.base_addr, t_addr);
        assert_eq!(t_desc.width, 1920);
        assert_eq!(t_desc.height, 1080);
        assert_eq!(t_desc.format, 0x32);

        // S# (4 dwords): mag=1, min=1, max_lod >= min_lod.
        let s_dw = [0x0000_0049, 0x00FF_0000, (1u32 << 20) | (1u32 << 22), 0];
        let s_desc = Rdna2SamplerDesc::decode(s_dw).expect("S# valido");
        assert_eq!(s_desc.mag_filter, 1);
        assert_eq!(s_desc.min_filter, 1);

        // Construir una SRT de 32 dwords con T# + V# + S# y apuntarla desde SPI_SHADER_USER_DATA_PS_0..1.
        let mut srt = [0u32; 32];
        srt[0..8].copy_from_slice(&t_dw);
        srt[8..12].copy_from_slice(&v_dw);
        srt[12..16].copy_from_slice(&s_dw);
        let srt_addr = srt.as_ptr() as usize as u64;

        // Registrar rangos temporales en GuestRangeCache para aislar el test en ejecucion paralela.
        let _g_v = ScopedGuestReadable::new(v_addr, v_backing.len());
        let _g_t = ScopedGuestReadable::new(t_addr_raw, t_backing.len());
        let _g_srt = ScopedGuestReadable::new(srt_addr, std::mem::size_of_val(&srt));

        let mut tracker = Pm4Tracker::default();
        let ps_addr: u64 = 0x0000_0008_0004_5600;
        let dcb = vec![
            pm4_type3(IT_SET_SH_REG, 3),
            REG_SPI_SHADER_PGM_LO_PS - PM4_SH_REG_BASE,
            (ps_addr >> 8) as u32,
            (ps_addr >> 40) as u32,
            pm4_type3(IT_SET_SH_REG, 3),
            REG_SPI_SHADER_USER_DATA_PS_0 - PM4_SH_REG_BASE,
            (srt_addr & 0xFFFF_FFFF) as u32,
            (srt_addr >> 32) as u32,
            pm4_type3(IT_DRAW_INDEX_AUTO, 2),
            3,
            0x02,
        ];
        tracker.process_words(&dcb, false, 500, &|addr| addr == ps_addr);
        assert_eq!(tracker.draws_with_descriptors, 1);
        assert!(tracker.vsharp_decoded_total >= 1);
        assert!(tracker.tsharp_decoded_total >= 1);
        assert!(tracker.ssharp_decoded_total >= 1);
        assert!(tracker.srt_ptrs_followed_total >= 1);
        let draw = tracker.recent_draws[0];
        assert_eq!(draw.primary_tsharp.map(|t| (t.width, t.height)), Some((1920, 1080)));
        assert_eq!(draw.primary_vsharp.map(|v| v.byte_size()), Some(1024));
    }

    /// Alinea `raw` hacia arriba a `align` bytes y devuelve el offset dentro del buffer.
    fn aligned_offset(raw: usize, align: usize) -> (usize, usize) {
        let a = (raw + align - 1) & !(align - 1);
        (a, a - raw)
    }

    #[test]
    fn decodes_rdna2_tsharp_linear_and_swizzled_to_rgba8() {
        // Fase 19: RGBA8 (`0x38` PS5) con sw_mode=27 (R64KBX, bloque 64 KiB) sobre base
        // alineada a 64 KiB (pipeBankXor=0) y patron RGBA8 8x8 colocado con `PsDetileGeom`.
        let mut backing = vec![0u8; 128 * 1024];
        let (aligned, off_in_vec) = aligned_offset(backing.as_ptr() as usize, 64 * 1024);
        let addr = aligned as u64;
        let geom = PsDetileGeom::new(addr, 8, 8, 4, 27).expect("geometria R64KBX");
        // Offsets conocidos de la tabla XOR PS5 (modo 27, elemento 4): (1,0)=4, (4,0)=128, (0,1)=16.
        assert_eq!(geom.pipe_bank_xor, 0);
        assert_eq!(geom.tiled_offset(0, 0), 0);
        assert_eq!(geom.tiled_offset(1, 0), 4);
        assert_eq!(geom.tiled_offset(4, 0), 128);
        assert_eq!(geom.tiled_offset(0, 1), 16);
        for y in 0..8u32 {
            for x in 0..8u32 {
                let p = off_in_vec + geom.tiled_offset(x, y);
                backing[p] = (x * 16 + 3) as u8;
                backing[p + 1] = 0x80;
                backing[p + 2] = 0xFF;
                backing[p + 3] = 0xFF;
            }
        }
        let _g = ScopedGuestReadable::new(backing.as_ptr() as u64, backing.len());
        let w_m1 = 8u32 - 1;
        let h_m1 = 8u32 - 1;
        let t_dw = [
            ((addr >> 8) & 0xFFFF_FFFF) as u32,
            (((addr >> 40) & 0xFF) as u32) | (0x38u32 << 20) | ((w_m1 & 0x3) << 30),
            ((w_m1 >> 2) & 0x0FFF) | ((h_m1 & 0x3FFF) << 14),
            (9u32 << 28) | (27u32 << 20) | 0x0FAC,
            0,
            0,
            0,
            0,
        ];
        let desc = Rdna2ImageDesc::decode(t_dw).expect("T# swizzled valido");
        assert_eq!(desc.sw_mode, 27);
        assert_eq!(desc.bytes_per_pixel(), 4);
        let mut out = vec![0u8; 8 * 8 * 4];
        let info = desc.decode_to_rgba8(&mut out, 8, 8).expect("decode_to_rgba8 ok");
        assert!(info.has_nonzero_pixels);
        assert_ne!(info.fnv64, 0);
        for y in 0..8usize {
            for x in 0..8usize {
                let o = (y * 8 + x) * 4;
                assert_eq!(out[o], (x * 16 + 3) as u8, "R en ({x},{y})");
                assert_eq!(out[o + 1], 0x80, "G en ({x},{y})");
                assert_eq!(out[o + 2], 0xFF, "B en ({x},{y})");
            }
        }
    }

    #[test]
    fn fase19_ps5_pipe_bank_xor_and_standard4kb_detile() {
        // 1) sw=27 con base = norm_base + 0x1000: pipeBankXor=0x1000 se aplica como XOR dentro
        // del bloque y la lectura parte de norm_base (normalizedDescriptorBaseAddress).
        let mut backing = vec![0u8; 128 * 1024];
        let (norm, off) = aligned_offset(backing.as_ptr() as usize, 64 * 1024);
        let base = norm as u64 + 0x1000;
        let geom = PsDetileGeom::new(base, 8, 8, 4, 27).expect("geometria con xor");
        assert_eq!(geom.norm_base, norm as u64);
        assert_eq!(geom.pipe_bank_xor, 0x1000);
        assert_eq!(geom.tiled_offset(0, 0), 0x1000);
        assert_eq!(geom.tiled_offset(1, 0), 0x1004);
        assert_eq!(geom.tiled_offset(4, 0), 0x1080);
        assert_eq!(geom.tiled_offset(0, 1), 0x1010);
        for y in 0..8u32 {
            for x in 0..8u32 {
                let p = off + geom.tiled_offset(x, y);
                backing[p] = 10 + x as u8;
                backing[p + 1] = 20 + y as u8;
                backing[p + 2] = 30;
                backing[p + 3] = 255;
            }
        }
        let _g = ScopedGuestReadable::new(backing.as_ptr() as u64, backing.len());
        let w_m1 = 8u32 - 1;
        let h_m1 = 8u32 - 1;
        let dw = [
            ((base >> 8) & 0xFFFF_FFFF) as u32,
            (((base >> 40) & 0xFF) as u32) | (0x38u32 << 20) | ((w_m1 & 0x3) << 30),
            ((w_m1 >> 2) & 0x0FFF) | ((h_m1 & 0x3FFF) << 14),
            (9u32 << 28) | (27u32 << 20) | 0x0FAC,
            0, 0, 0, 0,
        ];
        let desc = Rdna2ImageDesc::decode(dw).expect("T# con xor valido");
        let mut out = vec![0u8; 8 * 8 * 4];
        let info = desc.decode_to_rgba8(&mut out, 8, 8).expect("decode con xor ok");
        assert!(info.has_nonzero_pixels);
        for y in 0..8usize {
            for x in 0..8usize {
                let o = (y * 8 + x) * 4;
                assert_eq!(out[o], 10 + x as u8);
                assert_eq!(out[o + 1], 20 + y as u8);
                assert_eq!(out[o + 2], 30);
            }
        }

        // 2) sw=5 = Standard4KB (`standardOffset`, sin pipeBankXor), RGBA8 8x8.
        let mut back2 = vec![0u8; 8192];
        let (a2, off2) = aligned_offset(back2.as_ptr() as usize, 256);
        let g2 = PsDetileGeom::new(a2 as u64, 8, 8, 4, 5).expect("geometria Standard4KB");
        assert_eq!(g2.family, PsTileFamily::Standard);
        assert_eq!(g2.block_bytes, 4096);
        assert_eq!(g2.tiled_offset(0, 0), 0);
        assert_eq!(g2.tiled_offset(1, 0), 4);
        assert_eq!(g2.tiled_offset(0, 1), 16);
        assert_eq!(g2.tiled_offset(4, 0), 128);
        for y in 0..8u32 {
            for x in 0..8u32 {
                let p = off2 + g2.tiled_offset(x, y);
                back2[p] = 100 + x as u8;
                back2[p + 1] = 50 + y as u8;
                back2[p + 2] = 7;
                back2[p + 3] = 255;
            }
        }
        let _g2 = ScopedGuestReadable::new(back2.as_ptr() as u64, back2.len());
        let dw2 = [
            (((a2 as u64) >> 8) & 0xFFFF_FFFF) as u32,
            ((((a2 as u64) >> 40) & 0xFF) as u32) | (0x38u32 << 20) | ((w_m1 & 0x3) << 30),
            ((w_m1 >> 2) & 0x0FFF) | ((h_m1 & 0x3FFF) << 14),
            (9u32 << 28) | (5u32 << 20) | 0x0FAC,
            0, 0, 0, 0,
        ];
        let d2 = Rdna2ImageDesc::decode(dw2).expect("T# Standard4KB valido");
        let mut out2 = vec![0u8; 8 * 8 * 4];
        d2.decode_to_rgba8(&mut out2, 8, 8).expect("decode Standard4KB ok");
        for y in 0..8usize {
            for x in 0..8usize {
                let o = (y * 8 + x) * 4;
                assert_eq!(out2[o], 100 + x as u8);
                assert_eq!(out2[o + 1], 50 + y as u8);
                assert_eq!(out2[o + 2], 7);
            }
        }

        // 3) Fase 26 B3: R8 Standard4KB 1:1 fast-path con dst_sel=0x924 (SDF UI RRRR) + quick_raw_hash.
        let mut back3 = vec![0u8; 8192];
        let (a3, off3) = aligned_offset(back3.as_ptr() as usize, 256);
        let g3 = PsDetileGeom::new(a3 as u64, 64, 64, 1, 5).expect("geometria R8 Standard4KB");
        for y in 0..64u32 {
            for x in 0..64u32 {
                let p = off3 + g3.tiled_offset(x, y);
                back3[p] = ((x + y * 3) & 0xFF) as u8;
            }
        }
        let _g3 = ScopedGuestReadable::new(back3.as_ptr() as u64, back3.len());
        let w63 = 63u32;
        let dw3 = [
            (((a3 as u64) >> 8) & 0xFFFF_FFFF) as u32,
            ((((a3 as u64) >> 40) & 0xFF) as u32) | (0x01u32 << 20) | ((w63 & 0x3) << 30),
            ((w63 >> 2) & 0x0FFF) | ((w63 & 0x3FFF) << 14),
            (9u32 << 28) | (5u32 << 20) | 0x0924,
            0, 0, 0, 0,
        ];
        let d3 = Rdna2ImageDesc::decode(dw3).expect("T# R8 Standard4KB valido");
        let h_before = d3.quick_raw_hash().expect("quick_raw_hash valido");
        let mut out3 = vec![0u8; 64 * 64 * 4];
        let info3 = d3.decode_to_rgba8(&mut out3, 64, 64).expect("decode R8 1:1 ok");
        assert!(info3.has_nonzero_pixels);
        for y in 0..64usize {
            for x in 0..64usize {
                let expected = ((x + y * 3) & 0xFF) as u8;
                let o = (y * 64 + x) * 4;
                assert_eq!(&out3[o..o + 4], &[expected, expected, expected, expected]);
            }
        }
        // Mutar un byte en memoria debe cambiar `quick_raw_hash`.
        let p_mut = off3 + g3.tiled_offset(0, 0);
        back3[p_mut] ^= 0x5A;
        let h_after = d3.quick_raw_hash().expect("quick_raw_hash tras mutacion");
        assert_ne!(h_before, h_after);
    }

    #[test]
    fn fase27_ps_detile_geom_standard4kb_1bpp_bijection_and_multitile() {
        // 1) Biyeccion completa dentro de un tile Standard4KB 64x64 a 1 BPP (sw_mode=5).
        let mut seen = vec![false; 4096];
        for y in 0..64u32 {
            for x in 0..64u32 {
                let off = ps_standard_offset(1, x, y) as usize;
                assert!(off < 4096, "offset fuera de rango: {off} en ({x},{y})");
                assert!(!seen[off], "colision Standard4KB 1 BPP en offset {off} para ({x},{y})");
                seen[off] = true;
            }
        }
        assert!(seen.iter().all(|&v| v), "Standard4KB 1 BPP debe cubrir todos los 4096 bytes");
        // Verificar propiedad de bloques de 256 B (16x16 pixeles dentro de cada cuarto de microtile).
        for y in 0..16u32 {
            for x in 0..16u32 {
                assert!(ps_standard_offset(1, x, y) < 256);
            }
        }

        // 2) Textura multi-tile 256x128 (4x2 tiles de 64x64) 1 BPP sw_mode=5 + decode_to_rgba8 1:1.
        let w = 256u32;
        let h = 128u32;
        let mut back = vec![0u8; (w * h) as usize + 4096];
        let (addr, off0) = aligned_offset(back.as_ptr() as usize, 256);
        let g = PsDetileGeom::new(addr as u64, w, h, 1, 5).expect("geom 256x128 1 BPP sw=5");
        assert_eq!(g.element_bytes, 1);
        assert_eq!((g.block_w, g.block_h, g.block_bytes), (64, 64, 4096));
        for y in 0..h {
            for x in 0..w {
                let p = off0 + g.tiled_offset(x, y);
                back[p] = ((x.wrapping_mul(7) ^ y.wrapping_mul(13) ^ 0x5A) & 0xFF) as u8;
            }
        }
        let _guard = ScopedGuestReadable::new(back.as_ptr() as u64, back.len());
        let dw = [
            (((addr as u64) >> 8) & 0xFFFF_FFFF) as u32,
            ((((addr as u64) >> 40) & 0xFF) as u32) | (0x01u32 << 20) | (((w - 1) & 0x3) << 30),
            (((w - 1) >> 2) & 0x0FFF) | (((h - 1) & 0x3FFF) << 14),
            (9u32 << 28) | (5u32 << 20) | 0x0924,
            0, 0, 0, 0,
        ];
        let desc = Rdna2ImageDesc::decode(dw).expect("T# 256x128 R8 Standard4KB valido");
        let mut out = vec![0u8; (w * h * 4) as usize];
        let info = desc.decode_to_rgba8(&mut out, w, h).expect("decode 256x128 1 BPP ok");
        assert!(info.has_nonzero_pixels);
        for y in 0..h as usize {
            for x in 0..w as usize {
                let expected = (((x as u32).wrapping_mul(7) ^ (y as u32).wrapping_mul(13) ^ 0x5A) & 0xFF) as u8;
                let o = (y * w as usize + x) * 4;
                assert_eq!(&out[o..o + 4], &[expected, expected, expected, expected]);
            }
        }

        // 3) Cadena de mips GFX10/PS5 (`max_mip > 0` en dw5[7:4]): 256x256 R8 sw_mode=5
        //    prefix = mip1(128x128 -> 4 tiles) + mip2(64x64 -> 1 tile) + mip_tail(1 tile) = 6 tiles = 0x6000 B.
        let mw = 256u32;
        let mh = 256u32;
        let expected_mip0_off = 6usize * 4096;
        let mut mback = vec![0xAAu8; expected_mip0_off + (mw * mh) as usize + 4096];
        let (maddr, moff0) = aligned_offset(mback.as_ptr() as usize, 4096);
        let mg = PsDetileGeom::new(maddr as u64, mw, mh, 1, 5).expect("geom 256x256 1 BPP sw=5");
        for y in 0..mh {
            for x in 0..mw {
                let p = moff0 + expected_mip0_off + mg.tiled_offset(x, y);
                mback[p] = ((x.wrapping_mul(3) ^ y.wrapping_mul(11) ^ 0x33) & 0xFF) as u8;
            }
        }
        let _mguard = ScopedGuestReadable::new(mback.as_ptr() as u64, mback.len());
        let mdw = [
            (((maddr as u64) >> 8) & 0xFFFF_FFFF) as u32,
            ((((maddr as u64) >> 40) & 0xFF) as u32) | (0x01u32 << 20) | (((mw - 1) & 0x3) << 30),
            (((mw - 1) >> 2) & 0x0FFF) | (((mh - 1) & 0x3FFF) << 14),
            (9u32 << 28) | (5u32 << 20) | (8u32 << 16) | 0x0924,
            0,
            0x80, // max_mip = 8
            0,
            0,
        ];
        let mdesc = Rdna2ImageDesc::decode(mdw).expect("T# 256x256 mip-chain valido");
        assert_eq!(mdesc.mip0_byte_offset(&mg), expected_mip0_off as u64);
        let mut mout = vec![0u8; (mw * mh * 4) as usize];
        let minfo = mdesc.decode_to_rgba8(&mut mout, mw, mh).expect("decode mip0 ok");
        assert!(minfo.has_nonzero_pixels);
        for y in 0..mh as usize {
            for x in 0..mw as usize {
                let expected = (((x as u32).wrapping_mul(3) ^ (y as u32).wrapping_mul(11) ^ 0x33) & 0xFF) as u8;
                let o = (y * mw as usize + x) * 4;
                assert_eq!(&mout[o..o + 4], &[expected, expected, expected, expected]);
            }
        }

        // 4) BC3 con RGB blanco y alpha=0 (color-bleed de atlas UI): no debe forzarse alpha=255.
        let mut bc3_back = vec![0u8; 4096];
        let (baddr, boff0) = aligned_offset(bc3_back.as_ptr() as usize, 256);
        // Bloque BC3 4x4 (16 B): alpha0=0, alpha1=0, indices=0; color0=0xFFFF (blanco), color1=0xFFFF, indices=0.
        bc3_back[boff0..boff0 + 8].copy_from_slice(&[0u8; 8]);
        bc3_back[boff0 + 8..boff0 + 16].copy_from_slice(&[0xFF, 0xFF, 0xFF, 0xFF, 0, 0, 0, 0]);
        let _bguard = ScopedGuestReadable::new(bc3_back.as_ptr() as u64, bc3_back.len());
        let bdw = [
            (((baddr as u64) >> 8) & 0xFFFF_FFFF) as u32,
            ((((baddr as u64) >> 40) & 0xFF) as u32) | (0xADu32 << 20) | ((3u32 & 0x3) << 30),
            ((3u32 >> 2) & 0x0FFF) | ((3u32 & 0x3FFF) << 14),
            (9u32 << 28) | 0x0FAC,
            0,
            0,
            0,
            0,
        ];
        let bdesc = Rdna2ImageDesc::decode(bdw).expect("T# BC3 4x4 lineal valido");
        let mut bout = vec![0u8; 4 * 4 * 4];
        let _ = bdesc.decode_to_rgba8(&mut bout, 4, 4).expect("decode BC3 ok");
        assert_eq!(&bout[0..4], &[255, 255, 255, 0]);
    }

    #[test]
    fn fase27_flip_marker_cutoff_viewport_scissor_and_vs_srt_vb_snap() {
        let mut tr = Pm4Tracker::default();
        // 1) Configurar viewport 3840x2160 con YSCALE negativo + scissor Oberon y emitir draw + IT_NOP "FLIP" + draw.
        let mut pkt: Vec<u32> = Vec::new();
        let push_ctx = |v: &mut Vec<u32>, reg: u32, vals: &[u32]| {
            let cnt = vals.len() as u32;
            v.push((3u32 << 30) | (cnt << 16) | ((IT_SET_CONTEXT_REG as u32) << 8));
            v.push(reg - PM4_CONTEXT_REG_BASE);
            v.extend_from_slice(vals);
        };
        push_ctx(
            &mut pkt,
            REG_PA_CL_VPORT_XSCALE,
            &[
                1920.0f32.to_bits(),
                1920.0f32.to_bits(),
                (-1080.0f32).to_bits(),
                1080.0f32.to_bits(),
            ],
        );
        push_ctx(&mut pkt, REG_PA_SC_VPORT_SCISSOR_0_TL_OBERON, &[0x0010_0020, (2160u32 << 16) | 3840u32]);
        // DRAW_INDEX_AUTO (0x2D): count=6
        pkt.push((3u32 << 30) | (1u32 << 16) | ((IT_DRAW_INDEX_AUTO as u32) << 8));
        pkt.push(6);
        pkt.push(0);
        // IT_NOP "FLIP" (0x464C_4950) con fb_va=0x5007190000
        pkt.push(0xC002_1000);
        pkt.push(PM4_NOP_FLIP_MARKER);
        pkt.push(0x0719_0000);
        pkt.push(0x0000_0050);
        // Segundo DRAW tras el flip
        pkt.push((3u32 << 30) | (1u32 << 16) | ((IT_DRAW_INDEX_AUTO as u32) << 8));
        pkt.push(12);
        pkt.push(0);

        let _ = tr.process_words(&pkt, false, 0, &|_| false);
        assert_eq!(tr.flip_marker_count, 1);
        assert_eq!(tr.recent_draws.len(), 2);
        let d0 = tr.recent_draws[0];
        assert!(d0.has_vport && d0.vport_y_flip);
        assert_eq!((d0.vport_xscale, d0.vport_xoffset, d0.vport_yscale, d0.vport_yoffset), (1920.0, 1920.0, -1080.0, 1080.0));
        assert!(d0.has_scissor);
        assert_eq!((d0.scissor_tl_x, d0.scissor_tl_y, d0.scissor_br_x, d0.scissor_br_y), (0x20, 0x10, 3840, 2160));

        // El primer lote debe cortar justo en el FLIP (op_seq=2) y dejar has_more=true para el draw 2 (op_seq=3).
        let c1 = tr.compute_drain_batch_cutoff(0, 10, 0, 10, 0, 10);
        assert!(c1.flip_reached);
        assert!(c1.has_more);
        assert!(c1.cutoff_op_seq >= d0.op_seq && c1.cutoff_op_seq < tr.recent_draws[1].op_seq);
        assert_eq!(c1.flip_op_seq, c1.cutoff_op_seq);
        assert_eq!(c1.flip_fb_va, 0x0000_0050_0719_0000);

        // Al consumir el flip, el segundo lote llega hasta el final sin flip pendiente.
        tr.last_drained_flip_op_seq = c1.flip_op_seq;
        let c2 = tr.compute_drain_batch_cutoff(0, 10, 0, 10, d0.draw_seq, 10);
        assert!(!c2.flip_reached);
        assert!(!c2.has_more);
    }

    #[test]
    fn fase19_ps5_linear_pitch_bcn_tiled_and_bijective_tables() {
        // 1) Lineal PS5: pitch = AlignUp(8, 256/4)*4 = 256 B (no 32 B).
        let mut back = vec![0u8; 4096];
        let (a, off) = aligned_offset(back.as_ptr() as usize, 256);
        let gl = PsDetileGeom::new(a as u64, 8, 8, 4, 0).expect("geometria lineal");
        assert_eq!(gl.family, PsTileFamily::Linear);
        assert_eq!(gl.pitch_bytes, 256);
        assert_eq!(gl.total_bytes(), 2048);
        let p77 = off + gl.tiled_offset(7, 7);
        assert_eq!(gl.tiled_offset(7, 7), 7 * 256 + 7 * 4);
        back[p77..p77 + 4].copy_from_slice(&[9, 8, 7, 255]);
        let _g = ScopedGuestReadable::new(back.as_ptr() as u64, back.len());
        let dw = [
            ((a as u64) >> 8) as u32,
            ((((a as u64) >> 40) & 0xFF) as u32) | (0x38u32 << 20) | ((7u32 & 0x3) << 30),
            ((7u32 >> 2) & 0x0FFF) | ((7u32 & 0x3FFF) << 14),
            (9u32 << 28) | 0x0FAC,
            0, 0, 0, 0,
        ];
        let d = Rdna2ImageDesc::decode(dw).expect("T# lineal valido");
        let mut out = vec![0u8; 8 * 8 * 4];
        d.decode_to_rgba8(&mut out, 8, 8).expect("decode lineal ok");
        let o = (7 * 8 + 7) * 4;
        assert_eq!((out[o], out[o + 1], out[o + 2]), (9, 8, 7));

        // 2) BC1 tiled (`0xA9`) con sw=27 (R64KBX, elemento=bloque 8 B): 4x4 texeles = 1 bloque
        // 4x4; offset (0,0)=0 y lectura desde la base normalizada.
        let mut back_bc = vec![0u8; 128 * 1024];
        let (abc, offbc) = aligned_offset(back_bc.as_ptr() as usize, 64 * 1024);
        let gbc = PsDetileGeom::new(abc as u64, 1, 1, 8, 27).expect("geometria BC1 tiled");
        assert_eq!(gbc.family, PsTileFamily::Equation);
        assert_eq!(gbc.total_bytes(), 65536);
        let p = offbc + gbc.tiled_offset(0, 0);
        back_bc[p..p + 8].copy_from_slice(&[0x00, 0xF8, 0x1F, 0x00, 0, 0, 0, 0]);
        let _g2 = ScopedGuestReadable::new(back_bc.as_ptr() as u64, back_bc.len());
        let dw_bc = [
            ((abc as u64) >> 8) as u32,
            ((((abc as u64) >> 40) & 0xFF) as u32) | (0xA9u32 << 20) | ((3u32 & 0x3) << 30),
            ((3u32 >> 2) & 0x0FFF) | ((3u32 & 0x3FFF) << 14),
            (9u32 << 28) | (27u32 << 20) | 0x0FAC,
            0, 0, 0, 0,
        ];
        let dbc = Rdna2ImageDesc::decode(dw_bc).expect("T# BC1 tiled valido");
        assert_eq!(dbc.bytes_per_pixel(), 8);
        let mut out_bc = vec![0u8; 4 * 4 * 4];
        dbc.decode_to_rgba8(&mut out_bc, 4, 4).expect("decode BC1 tiled ok");
        assert_eq!((out_bc[0], out_bc[1], out_bc[2], out_bc[3]), (255, 0, 0, 255));

        // 3) Modo crudo no PS5 (0x03) y modo no potencia de 2 (12 B) se rechazan explicitamente.
        assert!(PsDetileGeom::new(abc as u64, 1, 1, 4, 3).is_none());
        assert!(PsDetileGeom::new(abc as u64, 4, 4, 12, 0).is_none());

        // 4) Tabla XOR: 80 entradas unicas (16 modos x 5 elementos) y biyectividad de offsets
        // dentro de un bloque para modos representativos de cada familia.
        assert_eq!(PS_SWIZZLE_EQUATIONS.len(), 80);
        let mut keys: Vec<(u32, u32)> = PS_SWIZZLE_EQUATIONS.iter().map(|e| (e.0, e.1)).collect();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), 80);
        let mut base = vec![0u8; 128 * 1024];
        let (norm, _) = aligned_offset(base.as_mut_ptr() as usize, 64 * 1024);
        let _g3 = ScopedGuestReadable::new(base.as_ptr() as u64, base.len());
        let cases: &[(u8, u32)] = &[
            (0x01, 1), (0x01, 4), (0x02, 4), (0x05, 4), (0x06, 4), (0x09, 4), (0x0a, 4),
            (0x11, 4), (0x12, 4), (0x15, 4), (0x16, 4), (0x18, 4), (0x19, 4), (0x1a, 4),
            (0x1b, 4), (0x1b, 1), (0x1b, 2), (0x1b, 8), (0x1b, 16), (0x05, 1), (0x05, 8),
        ];
        for &(sw, elem) in cases {
            let probe = PsDetileGeom::new(norm as u64, 1, 1, elem, sw).expect("modo PS5 valido");
            let bw = probe.block_w;
            let bh = probe.block_h;
            let g = PsDetileGeom::new(norm as u64, bw, bh, elem, sw).expect("geom bloque");
            assert_eq!(g.padded_w, bw);
            assert_eq!(g.padded_h, bh);
            let count = (bw as usize) * (bh as usize);
            let mut seen = vec![false; g.block_bytes as usize / elem as usize];
            assert_eq!(seen.len(), count, "sw={sw:#x} elem={elem}");
            for y in 0..bh {
                for x in 0..bw {
                    let o = g.tiled_offset(x, y) as u32;
                    assert_eq!(o % elem, 0, "sw={sw:#x} elem={elem} ({x},{y})");
                    let idx = (o / elem) as usize;
                    assert!(idx < seen.len(), "sw={sw:#x} elem={elem} o={o}");
                    assert!(!seen[idx], "colision sw={sw:#x} elem={elem} idx={idx}");
                    seen[idx] = true;
                }
            }
            assert!(seen.into_iter().all(|s| s), "offsets no cubren bloque sw={sw:#x} elem={elem}");
        }
    }

    #[test]
    fn fase14_sh_ps_vs_ngg_registers_are_distinct() {
        let mut tracker = Pm4Tracker::default();
        let ps_addr: u64 = 0x0080_003F_9B00;
        let vs_addr: u64 = 0x0080_0041_6A00;
        let mut dcb = Vec::new();
        // SET_SH_REG PS (0x2C08/0x2C0C -> offset 0x0008)
        dcb.push(pm4_type3(IT_SET_SH_REG, 3));
        dcb.push(REG_SPI_SHADER_PGM_LO_PS - PM4_SH_REG_BASE);
        dcb.push((ps_addr >> 8) as u32);
        dcb.push((ps_addr >> 40) as u32);
        // SET_SH_REG VS/NGG (0x2CC8/0x2CCC -> offset 0x00C8)
        dcb.push(pm4_type3(IT_SET_SH_REG, 3));
        dcb.push(REG_SPI_SHADER_PGM_LO_VS - PM4_SH_REG_BASE);
        dcb.push((vs_addr >> 8) as u32);
        dcb.push((vs_addr >> 40) as u32);
        // DRAW_INDEX_AUTO con 3 vertices
        dcb.push(pm4_type3(IT_DRAW_INDEX_AUTO, 2));
        dcb.push(3);
        dcb.push(0);

        tracker.process_words(&dcb, false, 600, &|a| a == ps_addr || a == vs_addr);
        assert_eq!(tracker.recent_draws.len(), 1);
        assert_eq!(tracker.recent_draws[0].ps_pgm, ps_addr);
        assert_eq!(tracker.recent_draws[0].vs_pgm, vs_addr);
    }

    #[test]
    fn fase15_pm4_blend_cull_clear_and_chronological_draw_seq() {
        let mut tracker = Pm4Tracker::default();
        // Buffer real de 64 KiB alineado a 256 B para que DMA_DATA fill (>= 65536 B) sea escribible.
        let mut backing = vec![0u8; 65536 + 256];
        let raw_ptr = backing.as_mut_ptr() as usize;
        let cb0_addr = ((raw_ptr + 255) & !255) as u64;
        let mut dcb = Vec::new();
        // SET_CONTEXT_REG: CB_COLOR0_BASE (0xA318) + CB_COLOR0_BASE_EXT (0xA394)
        dcb.push(pm4_type3(IT_SET_CONTEXT_REG, 2));
        dcb.push(REG_CB_COLOR0_BASE - PM4_CONTEXT_REG_BASE);
        dcb.push((cb0_addr >> 8) as u32);
        dcb.push(pm4_type3(IT_SET_CONTEXT_REG, 2));
        dcb.push(REG_CB_COLOR0_BASE_EXT - PM4_CONTEXT_REG_BASE);
        dcb.push((cb0_addr >> 40) as u32);
        // SET_CONTEXT_REG: CB_BLEND0_CONTROL (0xA1E0 -> off 0x1E0), bit 30 ENABLE=1
        dcb.push(pm4_type3(IT_SET_CONTEXT_REG, 2));
        dcb.push(REG_CB_BLEND0_CONTROL - PM4_CONTEXT_REG_BASE);
        dcb.push(1u32 << 30);
        // SET_CONTEXT_REG: PA_SU_SC_MODE_CNTL (0xA205 -> off 0x205), cull_back (bit 1)
        dcb.push(pm4_type3(IT_SET_CONTEXT_REG, 2));
        dcb.push(REG_PA_SU_SC_MODE_CNTL - PM4_CONTEXT_REG_BASE);
        dcb.push(0x0000_0002);
        // DMA_DATA fill de 64 KiB sobre cb0_addr (src_sel=2 en bits [30:29] -> 0x4000_0000)
        dcb.push(pm4_type3(IT_DMA_DATA, 6));
        dcb.push(0x4000_0000);
        dcb.push(0xFF00_8040);
        dcb.push(0);
        dcb.push((cb0_addr & 0xFFFF_FFFF) as u32);
        dcb.push((cb0_addr >> 32) as u32);
        dcb.push(65536);
        // Primer draw: debe ver cb0_cleared_before=true
        dcb.push(pm4_type3(IT_DRAW_INDEX_AUTO, 2));
        dcb.push(3);
        dcb.push(0);
        // Segundo draw consecutivo: debe acumular con cb0_cleared_before=false
        dcb.push(pm4_type3(IT_DRAW_INDEX_AUTO, 2));
        dcb.push(6);
        dcb.push(0);

        tracker.process_words(&dcb, false, 1000, &|_| false);
        assert_eq!(tracker.recent_draws.len(), 2);
        let d0 = &tracker.recent_draws[0];
        let d1 = &tracker.recent_draws[1];
        assert_eq!(d0.draw_seq, 1);
        assert_eq!(d1.draw_seq, 2);
        assert_eq!(d0.cb0_base, cb0_addr);
        assert_eq!(d1.cb0_base, cb0_addr);
        assert!(d0.blend_enable);
        assert_eq!(d0.cull_mode, 2);
        assert!(d0.cb0_cleared_before);
        assert!(!d1.cb0_cleared_before);
        let _ = backing[0];
    }

    #[test]
    fn fase15_copy_stage_smem_constants_reads_srt_and_fallback() {
        let mut srt_buf = vec![0u32; 64];
        srt_buf[0] = 0x1122_3344;
        srt_buf[16] = 0x3F80_0000; // 1.0f32
        srt_buf[31] = 0x4270_0000; // 60.0f32
        let srt_ptr = srt_buf.as_ptr() as u64;
        let empty_ud = [0u32; USER_DATA_REG_COUNT];
        let mut dst = vec![0u8; 256];
        let copied = copy_stage_smem_constants(srt_ptr, &empty_ud, &mut dst);
        assert!(copied >= 128);
        assert_eq!(u32::from_le_bytes(dst[0..4].try_into().unwrap()), 0x1122_3344);
        assert_eq!(u32::from_le_bytes(dst[64..68].try_into().unwrap()), 0x3F80_0000);
        assert_eq!(u32::from_le_bytes(dst[124..128].try_into().unwrap()), 0x4270_0000);

        // Respaldo inline cuando srt_ptr == 0.
        let mut ud = [0u32; USER_DATA_REG_COUNT];
        ud[2] = 0xDEAD_BEEF;
        let mut dst_fb = vec![0u8; 128];
        let fb_copied = copy_stage_smem_constants(0, &ud, &mut dst_fb);
        assert_eq!(fb_copied, 64);
        assert_eq!(u32::from_le_bytes(dst_fb[8..12].try_into().unwrap()), 0xDEAD_BEEF);
    }

    #[test]
    fn fase16_dispatch_captures_compute_num_threads() {
        let mut tracker = Pm4Tracker::default();
        let cs_addr: u64 = 0x0000_0008_0003_EA400;
        let dcb = vec![
            // SET_SH_REG: COMPUTE_PGM_LO/HI
            pm4_type3(IT_SET_SH_REG, 3),
            REG_COMPUTE_PGM_LO - PM4_SH_REG_BASE,
            (cs_addr >> 8) as u32,
            (cs_addr >> 40) as u32,
            // SET_SH_REG: COMPUTE_NUM_THREAD_X/Y/Z (32, 2, 1)
            pm4_type3(IT_SET_SH_REG, 4),
            REG_COMPUTE_NUM_THREAD_X - PM4_SH_REG_BASE,
            32,
            2,
            1,
            // DISPATCH_DIRECT (15, 1, 1)
            pm4_type3(IT_DISPATCH_DIRECT, 4),
            15,
            1,
            1,
            0,
        ];
        let summary = tracker.process_words(&dcb, false, 99, &|addr| addr == cs_addr);
        assert_eq!(summary.dispatches_in_submit, 1);
        assert_eq!(tracker.recent_dispatches.len(), 1);
        let ev = tracker.recent_dispatches[0];
        assert_eq!(ev.groups_x, 15);
        assert_eq!(ev.groups_y, 1);
        assert_eq!(ev.groups_z, 1);
        assert_eq!((ev.threads_x, ev.threads_y, ev.threads_z), (32, 2, 1));
        assert!(ev.matched_cs_shader);
    }

    /// Guard RAII para registrar y limpiar rangos de prueba en `GuestRangeCache`
    /// evitando condiciones de carrera cuando `cargo test` ejecuta pruebas en paralelo.
    struct ScopedGuestReadable {
        start: u64,
        len: usize,
    }

    impl ScopedGuestReadable {
        fn new(start: u64, len: usize) -> Self {
            crate::guest_heap::register_guest_readable_range(start, len);
            Self { start, len }
        }
    }

    impl Drop for ScopedGuestReadable {
        fn drop(&mut self) {
            crate::guest_heap::unregister_guest_range(self.start, self.len);
        }
    }

    #[test]
    fn fase17_srt_256b_multitex_slots_and_compute_rsrc2() {
        // Tres backing buffers reales en RAM para que los descriptores T# sean validos.
        let tex0 = vec![0x11u8; 4096];
        let tex1 = vec![0x22u8; 4096];
        let tex2 = vec![0x33u8; 4096];
        let make_tsharp = |addr: u64, w: u32, h: u32| -> [u32; 8] {
            let a = addr & !0xFFu64;
            let dw0 = (a >> 8) as u32;
            let dw1 = ((a >> 40) as u32 & 0xFF) | (0x32u32 << 20) | (((w - 1) & 0x3) << 30);
            let dw2 = (((w - 1) >> 2) & 0x0FFF) | (((h - 1) & 0x3FFF) << 14);
            let dw3 = 9u32 << 28; // IMG_2D
            [dw0, dw1, dw2, dw3, 0, 0, 0, 0]
        };
        let a0 = (tex0.as_ptr() as u64 + 255) & !255;
        let a1 = (tex1.as_ptr() as u64 + 255) & !255;
        let a2 = (tex2.as_ptr() as u64 + 255) & !255;
        // SRT de 64 dwords (256 B): T0 en [0..8], T1 en [16..24], T2 en [40..48] (>128 B).
        let mut srt = vec![0u32; 64];
        srt[0..8].copy_from_slice(&make_tsharp(a0, 64, 64));
        srt[16..24].copy_from_slice(&make_tsharp(a1, 128, 128));
        srt[40..48].copy_from_slice(&make_tsharp(a2, 256, 256));
        let srt_ptr = srt.as_ptr() as u64;

        // Registrar rangos temporales en GuestRangeCache para aislar el test en ejecucion paralela.
        let _g0 = ScopedGuestReadable::new(tex0.as_ptr() as u64, tex0.len());
        let _g1 = ScopedGuestReadable::new(tex1.as_ptr() as u64, tex1.len());
        let _g2 = ScopedGuestReadable::new(tex2.as_ptr() as u64, tex2.len());
        let _gs = ScopedGuestReadable::new(srt_ptr, srt.len() * 4);

        let mut ud = [0u32; USER_DATA_REG_COUNT];
        ud[0] = srt_ptr as u32;
        ud[1] = (srt_ptr >> 32) as u32;
        let res = decode_user_data_resources(&ud);
        assert_eq!(res.images.len(), 3, "SRT de 256 B debe decodificar los 3 T#");
        assert_eq!(res.images[0].base_addr, a0);
        assert_eq!(res.images[1].base_addr, a1);
        assert_eq!(res.images[2].base_addr, a2);

        // Verificar captura de COMPUTE_PGM_RSRC2 en Pm4DispatchEvent.
        let mut tracker = Pm4Tracker::default();
        let cs_addr: u64 = 0x0000_0008_0004_0000;
        let rsrc2_val: u32 = (4u32 << 1) | (1u32 << 7) | (1u32 << 8);
        let dcb = vec![
            pm4_type3(IT_SET_SH_REG, 3),
            REG_COMPUTE_PGM_LO - PM4_SH_REG_BASE,
            (cs_addr >> 8) as u32,
            (cs_addr >> 40) as u32,
            pm4_type3(IT_SET_SH_REG, 2),
            REG_COMPUTE_PGM_RSRC2 - PM4_SH_REG_BASE,
            rsrc2_val,
            pm4_type3(IT_DISPATCH_DIRECT, 4),
            4,
            4,
            1,
            0,
        ];
        tracker.process_words(&dcb, false, 100, &|addr| addr == cs_addr);
        assert_eq!(tracker.recent_dispatches.len(), 1);
        assert_eq!(tracker.recent_dispatches[0].compute_pgm_rsrc2, rsrc2_val);
        let _ = (tex0[0], tex1[0], tex2[0], srt[0]);
    }

    #[test]
    fn fase18_bcn_dst_sel_rgba16f_exact_srt_and_rectlist() {
        // 1) Swizzle hardware RDNA2 `DST_SEL`: 0xFAC=RGBA identidad, 0x204=(0,0,0,R) -> B=0, G=0, A=1? -> X=4(R), Y=0(0), Z=0(0), W=1(1.0)
        assert_eq!(apply_rdna2_dst_sel((10, 20, 30, 40), 0x0FAC), (10, 20, 30, 40));
        // 0x204 = X=4(R), Y=0(0), Z=0(0), W=1(255)
        assert_eq!(apply_rdna2_dst_sel((77, 88, 99, 11), 0x0204), (77, 0, 0, 255));
        // 0x924 = X=4(R), Y=4(R), Z=4(R), W=4(R)
        assert_eq!(apply_rdna2_dst_sel((55, 10, 20, 30), 0x0924), (55, 55, 55, 55));

        // 2) Decodificación BC1 (`0xA9` PS5, UNORM) lineal 4x4: c0=0xF800 (rojo puro), c1=0x001F (azul puro), todos índice 0.
        // Lineal PS5 con elemento 8 B: pitch = AlignUp(1 bloque, 256/8=32)*8 = 256 B; el bloque vive en offset 0.
        let mut bc1_buf = vec![0u8; 1024];
        let (bc1_addr, bc1_off) = aligned_offset(bc1_buf.as_ptr() as usize, 256);
        bc1_buf[bc1_off..bc1_off + 8].copy_from_slice(&[0x00, 0xF8, 0x1F, 0x00, 0x00, 0x00, 0x00, 0x00]);
        let _g_bc1 = ScopedGuestReadable::new(bc1_buf.as_ptr() as u64, bc1_buf.len());
        let bc1_dw = [
            ((bc1_addr as u64) >> 8) as u32,
            (((bc1_addr as u64) >> 40) as u32 & 0xFF) | (0xA9u32 << 20) | ((3u32 & 0x3) << 30),
            ((3u32 >> 2) & 0x0FFF) | ((3u32 & 0x3FFF) << 14),
            (9u32 << 28) | 0x0FAC,
            0, 0, 0, 0,
        ];
        let bc1_desc = Rdna2ImageDesc::decode(bc1_dw).expect("T# BC1 valido");
        assert_eq!(bc1_desc.bytes_per_pixel(), 8);
        let mut bc1_rgba = vec![0u8; 4 * 4 * 4];
        let bc1_info = bc1_desc.decode_to_rgba8(&mut bc1_rgba, 4, 4).expect("decode BC1 ok");
        assert!(bc1_info.has_nonzero_pixels);
        assert_eq!((bc1_rgba[0], bc1_rgba[1], bc1_rgba[2], bc1_rgba[3]), (255, 0, 0, 255));

        // 3) Lectura exacta de T# en SRT > 256 B (offset 0x338 = dword 206) con RGBA16F (fmt=0x47).
        let mut fp16_buf = vec![0u8; 4096];
        let (fp16_addr, fp16_off) = aligned_offset(fp16_buf.as_ptr() as usize, 256);
        // 1.0 en half = 0x3C00 -> Reinhard(1.0)=0.5 -> ~128. Lineal PS5 con elemento 8 B:
        // pitch = AlignUp(8, 256/8=32)*8 = 256 B; texel (x,y) en fp16_off + y*256 + x*8.
        for y in 0..8usize {
            for x in 0..8usize {
                let p = fp16_off + y * 256 + x * 8;
                fp16_buf[p..p + 2].copy_from_slice(&0x3C00u16.to_le_bytes());
                fp16_buf[p + 2..p + 4].copy_from_slice(&0x0000u16.to_le_bytes());
                fp16_buf[p + 4..p + 6].copy_from_slice(&0x3C00u16.to_le_bytes());
                fp16_buf[p + 6..p + 8].copy_from_slice(&0x3C00u16.to_le_bytes());
            }
        }
        let mut srt = vec![0u32; 256];
        let w_m1 = 8u32 - 1;
        let h_m1 = 8u32 - 1;
        let fp16_dw = [
            ((fp16_addr as u64) >> 8) as u32,
            (((fp16_addr as u64) >> 40) as u32 & 0xFF) | (0x47u32 << 20) | ((w_m1 & 0x3) << 30),
            ((w_m1 >> 2) & 0x0FFF) | ((h_m1 & 0x3FFF) << 14),
            (9u32 << 28) | 0x0FAC,
            0, 0, 0, 0,
        ];
        srt[206..214].copy_from_slice(&fp16_dw);
        let srt_ptr = srt.as_ptr() as u64;
        let _g_fp16 = ScopedGuestReadable::new(fp16_buf.as_ptr() as u64, fp16_buf.len());
        let _g_srt = ScopedGuestReadable::new(srt_ptr, srt.len() * 4);
        let exact = read_srt_tsharp_at_dword(srt_ptr, 206).expect("T# exacto en dword 206");
        assert_eq!(exact.base_addr, fp16_addr as u64);
        assert_eq!(exact.format, 0x47);
        assert_eq!(exact.bytes_per_pixel(), 8);
        let mut fp16_rgba = vec![0u8; 8 * 8 * 4];
        let fp16_info = exact.decode_to_rgba8(&mut fp16_rgba, 8, 8).expect("decode RGBA16F ok");
        assert!(fp16_info.has_nonzero_pixels);
        assert!((120..=135).contains(&fp16_rgba[0]));
        assert_eq!(fp16_rgba[1], 0);
        assert!((120..=135).contains(&fp16_rgba[2]));

        // 4) Topología DI_PT_RECTLIST (0x11) en UCONFIG Oberon (0xC003).
        let mut tracker = Pm4Tracker::default();
        let dcb = vec![
            pm4_type3(IT_SET_UCONFIG_REG, 2),
            REG_VGT_PRIMITIVE_TYPE_OBERON - PM4_UCONFIG_REG_BASE,
            DI_PT_RECTLIST,
            pm4_type3(IT_DRAW_INDEX_AUTO, 2),
            3,
            0,
        ];
        tracker.process_words(&dcb, false, 123, &|_| false);
        assert_eq!(tracker.recent_draws.len(), 1);
        assert_eq!(tracker.recent_draws[0].primitive_type, DI_PT_RECTLIST);
        let _ = (bc1_buf[0], fp16_buf[0], srt[0]);
    }

    #[test]
    fn fase19_load_reg_opcodes_0x5e_0x61_update_state_and_primitive() {
        // Fase 19: `LOAD_UCONFIG_REG` (0x5E), `LOAD_SH_REG` (0x5F), `LOAD_CONFIG_REG` (0x60) y
        // `LOAD_CONTEXT_REG` (0x61) usan `[offset, valores...]` y antes se ignoraban.
        let vs_addr: u64 = 0x0000_0080_0040_B500;
        let ps_addr: u64 = 0x0000_0080_0041_6A00;
        let cb0: u64 = 0x0000_5056_B900_00;
        let mut tracker = Pm4Tracker::default();
        let dcb = vec![
            // prim = TRIANGLELIST (4) en UCONFIG Oberon 0xC003 (offset 0x003).
            pm4_type3(IT_LOAD_UCONFIG_REG, 2),
            REG_VGT_PRIMITIVE_TYPE_OBERON - PM4_UCONFIG_REG_BASE,
            4,
            // VS en SH (REG_SPI_SHADER_PGM_LO_VS - PM4_SH_REG_BASE).
            pm4_type3(IT_LOAD_SH_REG, 3),
            REG_SPI_SHADER_PGM_LO_VS - PM4_SH_REG_BASE,
            (vs_addr >> 8) as u32,
            (vs_addr >> 40) as u32,
            // PS en SH.
            pm4_type3(IT_LOAD_SH_REG, 3),
            REG_SPI_SHADER_PGM_LO_PS - PM4_SH_REG_BASE,
            (ps_addr >> 8) as u32,
            (ps_addr >> 40) as u32,
            // CB0 en CONTEXT (Oberon 0xA04B -> offset 0x4B; 40-bit en unidades de 256 B).
            pm4_type3(IT_LOAD_CONTEXT_REG, 2),
            REG_CB_COLOR0_BASE_OBERON - PM4_CONTEXT_REG_BASE,
            (cb0 >> 8) as u32,
            // CONFIG: un valor cualquiera (no debe paniquear ni alterar el estado).
            pm4_type3(IT_LOAD_CONFIG_REG, 2),
            0x0010,
            0xDEAD_BEEF,
            pm4_type3(IT_DRAW_INDEX_AUTO, 2),
            3,
            0,
        ];
        tracker.process_words(&dcb, false, 321, &|a| a == vs_addr || a == ps_addr);
        assert_eq!(tracker.recent_draws.len(), 1);
        let d = tracker.recent_draws[0];
        assert_eq!(d.primitive_type, 4, "LOAD_UCONFIG_REG debe fijar VGT_PRIMITIVE_TYPE");
        assert_eq!(d.vs_pgm, vs_addr);
        assert_eq!(d.ps_pgm, ps_addr);
        assert_eq!(tracker.last_primitive_type, 4);
        assert_eq!(tracker.last_cb0_base, cb0);
        // Los contadores de paquetes SET_* reflejan tambien los LOAD_* equivalentes.
        assert!(tracker.set_uconfig_reg_pkts >= 1);
        assert!(tracker.set_sh_reg_pkts >= 2);
        assert!(tracker.set_context_reg_pkts >= 1);
        assert!(tracker.set_config_reg_pkts >= 1);
    }

    #[test]
    fn fase22_decodes_mrt_cb0_to_7_and_db_z_gfx103_and_oberon_fallback() {
        // Fase 22 (Bloque 1): `CB_COLOR1..7` (MRT) y `DB_Z` deben decodificarse en cada draw para
        // localizar el productor real de `0x5004850000` y los slots STALE_UNBOUND de D#046.
        let vs_addr: u64 = 0x0000_0080_0041_7E00;
        let ps_addr: u64 = 0x0000_0080_0041_7B00;
        let cb0: u64 = 0x0000_5056_B900_00;
        let cb1: u64 = 0x0000_5054_BB00_00;
        let cb4: u64 = 0x0000_5004_8500_00;
        let cb7: u64 = 0x0000_5063_3B00_00;
        let db_z_read: u64 = 0x0000_5009_1C08_00;
        let db_z_write: u64 = 0x0000_5062_BE00_00;
        let db_htile: u64 = 0x0000_5063_3000_00;
        fn set_ctx(reg: u32, val: u32) -> [u32; 3] {
            [pm4_type3(IT_SET_CONTEXT_REG, 2), reg - PM4_CONTEXT_REG_BASE, val]
        }
        fn load_ctx(reg: u32, val: u32) -> [u32; 3] {
            [pm4_type3(IT_LOAD_CONTEXT_REG, 2), reg - PM4_CONTEXT_REG_BASE, val]
        }
        fn set_vs(addr: u64) -> [u32; 4] {
            [
                pm4_type3(IT_LOAD_SH_REG, 3),
                REG_SPI_SHADER_PGM_LO_VS - PM4_SH_REG_BASE,
                (addr >> 8) as u32,
                (addr >> 40) as u32,
            ]
        }
        let mut dcb: Vec<u32> = Vec::new();
        dcb.extend_from_slice(&set_vs(vs_addr));
        dcb.extend_from_slice(&[
            pm4_type3(IT_LOAD_SH_REG, 3),
            REG_SPI_SHADER_PGM_LO_PS - PM4_SH_REG_BASE,
            (ps_addr >> 8) as u32,
            (ps_addr >> 40) as u32,
        ]);
        // Familia GFX10.3: `CB_COLOR<i>_BASE = 0xA318 + i*0x0F`.
        dcb.extend_from_slice(&set_ctx(reg_cb_color_base(0), (cb0 >> 8) as u32));
        dcb.extend_from_slice(&set_ctx(reg_cb_color_base(1), (cb1 >> 8) as u32));
        dcb.extend_from_slice(&set_ctx(reg_cb_color_info(1), 0x0000_0050));
        dcb.extend_from_slice(&set_ctx(reg_cb_color_base(4), (cb4 >> 8) as u32));
        // `ATTRIB2`: `MIP0_WIDTH[27:14]`, `MIP0_HEIGHT[13:0]` (menos 1) -> 1920x1080.
        dcb.extend_from_slice(&set_ctx(reg_cb_color_attrib2(4), (1919u32 << 14) | 1079u32));
        dcb.extend_from_slice(&set_ctx(reg_cb_color_base(7), (cb7 >> 8) as u32));
        dcb.extend_from_slice(&set_ctx(REG_CB_TARGET_MASK, 0x00F1));
        dcb.extend_from_slice(&set_ctx(REG_CB_SHADER_MASK, 0x00FF));
        // `DB_Z_INFO` (`0xA010`) debe quedar en `db_z_info` y no contaminar la base de lectura
        // (`0xA012`), que era el bug de rotulado anterior. `FORMAT = 3` (`Z_32_FLOAT` en GFX10.3).
        dcb.extend_from_slice(&set_ctx(REG_DB_Z_INFO, 3));
        dcb.extend_from_slice(&set_ctx(REG_DB_Z_READ_BASE, (db_z_read >> 8) as u32));
        dcb.extend_from_slice(&load_ctx(REG_DB_Z_WRITE_BASE, (db_z_write >> 8) as u32));
        dcb.extend_from_slice(&set_ctx(REG_DB_HTILE_DATA_BASE, (db_htile >> 8) as u32));
        dcb.extend_from_slice(&set_ctx(REG_DB_DEPTH_SIZE_XY, (1079u32 << 16) | 1919u32));
        dcb.extend_from_slice(&set_ctx(REG_DB_DEPTH_SIZE, 0x1000));
        dcb.extend_from_slice(&set_ctx(REG_DB_DEPTH_SLICE, 0x800));
        dcb.extend_from_slice(&set_ctx(REG_DB_DEPTH_CONTROL, 0x6));
        dcb.extend_from_slice(&[pm4_type3(IT_DRAW_INDEX_AUTO, 2), 3, 0]);

        let mut tracker = Pm4Tracker::default();
        tracker.process_words(&dcb, false, 322, &|a| a == vs_addr || a == ps_addr);
        assert_eq!(tracker.recent_draws.len(), 1);
        let d = tracker.recent_draws[0];
        assert_eq!(d.cb_bases, [cb0, cb1, 0, 0, cb4, 0, 0, cb7]);
        assert_eq!(d.cb_infos[1] & 0xFF, 0x50);
        assert_eq!((d.cb_widths[4], d.cb_heights[4]), (1920, 1080));
        assert_eq!(d.cb_target_mask, 0x00F1);
        assert_eq!(d.cb_shader_mask, 0x00FF);
        assert_eq!(d.db_z_read_base, db_z_read, "DB_Z_READ_BASE es 0xA012; 0xA010 es DB_Z_INFO");
        assert_eq!(d.db_z_write_base, db_z_write);
        assert_eq!(d.db_htile_base, db_htile);
        assert_eq!(d.db_z_info, 3);
        assert_eq!(d.db_z_info & 0x7, 3, "FORMAT esta en los bits [2:0]");
        assert_eq!(d.db_depth_control, 0x6);
        // `DB_DEPTH_SIZE`/`DB_DEPTH_SLICE` ya no viajan en el evento; el decode del registro se
        // sigue cubriendo sobre el estado del contexto.
        assert_eq!(tracker.dcb_state.db_depth_size(), 0x1000);
        assert_eq!(tracker.dcb_state.db_depth_slice(), 0x800);
        assert_eq!((d.db_width, d.db_height), (1920, 1080));
        assert_eq!(tracker.dcb_state.db_z_base_addr(), db_z_write);

        // Respaldo Oberon solo para CB0..2 + pase Z-only (sin PS): el draw igual queda registrado
        // y `0xA04B + idx*0x0F` no se extrapola a CB4 (colisionaria con `CB_TARGET_MASK`).
        let cb0_ob: u64 = 0x0000_5052_BD00_00;
        let mut dcb2: Vec<u32> = Vec::new();
        dcb2.extend_from_slice(&set_ctx(REG_CB_COLOR0_BASE_OBERON, (cb0_ob >> 8) as u32));
        dcb2.extend_from_slice(&set_ctx(REG_CB_COLOR1_BASE_OBERON, (cb1 >> 8) as u32));
        dcb2.extend_from_slice(&set_ctx(REG_DB_Z_WRITE_BASE_OBERON, (db_z_write >> 8) as u32));
        dcb2.extend_from_slice(&set_ctx(REG_DB_HTILE_BASE_OBERON, (db_htile >> 8) as u32));
        dcb2.extend_from_slice(&set_vs(vs_addr));
        dcb2.extend_from_slice(&[pm4_type3(IT_DRAW_INDEX_AUTO, 2), 3, 0]);
        let mut tracker2 = Pm4Tracker::default();
        tracker2.process_words(&dcb2, false, 323, &|a| a == vs_addr);
        assert_eq!(tracker2.recent_draws.len(), 1);
        let d2 = tracker2.recent_draws[0];
        assert_eq!(d2.ps_pgm, 0);
        assert_eq!(d2.cb_bases[0], cb0_ob);
        assert_eq!(d2.cb_bases[1], cb1);
        assert_eq!(d2.cb_bases[4], 0);
        assert_eq!(
            tracker2.dcb_state.context_regs.get(&REG_CB_TARGET_MASK),
            None,
            "el fallback Oberon no debe pisar CB_TARGET_MASK (0xA08E)"
        );
        assert_eq!(d2.cb_target_mask, 0xF);
        assert_eq!(d2.db_z_write_base, db_z_write);
        assert_eq!(d2.db_htile_base, db_htile);
    }

    #[test]
    fn fase22_clear_state_keeps_context_regs_so_db_writes_need_z_info_format() {
        // Fase 22 (Bloque 1): `IT_CLEAR_STATE` (0x12) no tiene handler que borre `context_regs`, asi
        // que un `DB_DEPTH_CONTROL` con `Z_ENABLE`/`Z_WRITE_ENABLE` queda pegajoso en pases 2D sin
        // depth target. Por eso el lado C++ solo considera activa una escritura a `DB_Z` si ademas
        // `DB_Z_INFO.FORMAT` (bits [2:0]) es distinto de cero y la base es no nula.
        fn set_ctx(reg: u32, val: u32) -> [u32; 3] {
            [pm4_type3(IT_SET_CONTEXT_REG, 2), reg - PM4_CONTEXT_REG_BASE, val]
        }
        let vs_addr: u64 = 0x0000_0080_0041_7E00;
        let mut dcb: Vec<u32> = Vec::new();
        dcb.extend_from_slice(&set_ctx(REG_DB_DEPTH_CONTROL, 0x6));
        dcb.extend_from_slice(&[pm4_type3(IT_CLEAR_STATE, 1), 0]);
        dcb.extend_from_slice(&[
            pm4_type3(IT_LOAD_SH_REG, 3),
            REG_SPI_SHADER_PGM_LO_VS - PM4_SH_REG_BASE,
            (vs_addr >> 8) as u32,
            (vs_addr >> 40) as u32,
        ]);
        dcb.extend_from_slice(&[pm4_type3(IT_DRAW_INDEX_AUTO, 2), 3, 0]);
        let mut tracker = Pm4Tracker::default();
        tracker.process_words(&dcb, false, 324, &|a| a == vs_addr);
        assert_eq!(tracker.recent_draws.len(), 1);
        let d = tracker.recent_draws[0];
        assert_eq!(d.db_depth_control, 0x6, "CLEAR_STATE no resetea el contexto");
        assert_eq!(d.db_z_info, 0, "sin DB_Z_INFO el formato es invalido (bits [2:0] = 0)");
        assert_eq!(d.db_z_write_base, 0);
        assert_eq!(d.db_z_read_base, 0);
        assert_eq!(d.db_htile_base, 0);
    }

    #[test]
    fn fase19_set_uconfig_reg_index_0x7a_updates_primitive_type() {
        // AnyPS5 (`Pm4.cpp`): en PS5/RDNA2 el opcode `0x7A` es `SET_UCONFIG_REG_INDEX`
        // (base 0xC000). `0x1000_0242` fija `VGT_PRIMITIVE_TYPE` (0xC242), y `0x2000_0243`
        // escribe en `0xC243` (`VGT_INDEX_TYPE`).
        let mut tracker = Pm4Tracker::default();
        let dcb = vec![
            pm4_type3(IT_SET_UCONFIG_REG_INDEX, 2),
            0x1000_0242,
            DI_PT_RECTLIST,
            pm4_type3(IT_SET_UCONFIG_REG_INDEX, 2),
            0x2000_0243,
            1,
            pm4_type3(IT_DRAW_INDEX_AUTO, 2),
            3,
            0,
        ];
        tracker.process_words(&dcb, false, 456, &|_| false);
        assert_eq!(tracker.recent_draws.len(), 1);
        assert_eq!(tracker.recent_draws[0].primitive_type, DI_PT_RECTLIST);
        assert_eq!(tracker.last_primitive_type, DI_PT_RECTLIST);
        assert_eq!(tracker.set_uconfig_reg_pkts, 2);
        assert_eq!(tracker.set_sh_reg_pkts, 0);
        assert_eq!(tracker.dcb_state.uconfig_regs.get(&0xC243), Some(&1));
    }

    #[test]
    fn fase19_set_base_idx1_and_dispatch_indirect() {
        let args: [u32; 4] = [0, 7, 5, 2]; // en offset +4 bytes: (7, 5, 2)
        let base_ptr = args.as_ptr() as u64;
        let _g = ScopedGuestReadable::new(base_ptr, args.len() * 4);
        let mut tracker = Pm4Tracker::default();
        let cs_addr: u64 = 0x0000_0080_0036_ED00;
        let dcb = vec![
            pm4_type3(IT_SET_SH_REG, 3),
            REG_COMPUTE_PGM_LO - PM4_SH_REG_BASE,
            (cs_addr >> 8) as u32,
            (cs_addr >> 40) as u32,
            // SET_BASE (0x11) con base_index=1 fijando `dispatch_indirect_base` y `draw_indirect_base`.
            pm4_type3(0x11, 3),
            1,
            (base_ptr & 0xFFFF_FFFF) as u32,
            (base_ptr >> 32) as u32,
            // DISPATCH_INDIRECT plen=2 (offset relativo = 4 bytes desde base_ptr).
            pm4_type3(IT_DISPATCH_INDIRECT, 2),
            4,
            0x41,
            // DISPATCH_INDIRECT plen=3 (direccion absoluta de 64 bits en base_ptr + 4).
            pm4_type3(IT_DISPATCH_INDIRECT, 3),
            ((base_ptr + 4) & 0xFFFF_FFFF) as u32,
            ((base_ptr + 4) >> 32) as u32,
            0x41,
        ];
        tracker.process_words(&dcb, false, 789, &|a| a == cs_addr);
        assert_eq!(tracker.dcb_state.dispatch_indirect_base, base_ptr);
        assert_eq!(tracker.dcb_state.draw_indirect_base, base_ptr);
        assert_eq!(tracker.recent_dispatches.len(), 2);
        for d in &tracker.recent_dispatches {
            assert_eq!((d.groups_x, d.groups_y, d.groups_z), (7, 5, 2));
        }
        let _ = args[0];
    }

    #[test]
    fn phase26_draw_indirect_0x24_0x25_and_bc6h_decode() {
        // 1) DRAW_INDIRECT (0x24) + DRAW_INDEX_INDIRECT (0x25) usando SET_BASE idx=1.
        let ind_buf: [u32; 10] = [
            // +0 B (0x24): vertexCount=18, instanceCount=2, firstVertex=3, firstInstance=0
            18, 2, 3, 0, 0,
            // +20 B (0x25): indexCount=36, instanceCount=3, firstIndex=6, vertexOffset=1, firstInstance=0
            36, 3, 6, 1, 0,
        ];
        let idx_data: [u16; 48] = std::array::from_fn(|i| i as u16);
        let base_ptr = ind_buf.as_ptr() as u64;
        let idx_ptr = idx_data.as_ptr() as u64;
        let _g1 = ScopedGuestReadable::new(base_ptr, ind_buf.len() * 4);
        let _g2 = ScopedGuestReadable::new(idx_ptr, idx_data.len() * 2);
        let mut tracker = Pm4Tracker::default();
        let dcb = vec![
            // SET_BASE (0x11) base_index=1 -> draw_indirect_base
            pm4_type3(IT_SET_BASE, 3),
            1,
            (base_ptr & 0xFFFF_FFFF) as u32,
            (base_ptr >> 32) as u32,
            // INDEX_TYPE = 16-bit (0), INDEX_BASE = idx_ptr, INDEX_BUFFER_SIZE = 48
            pm4_type3(IT_INDEX_TYPE, 1),
            0,
            pm4_type3(IT_INDEX_BASE, 2),
            (idx_ptr & 0xFFFF_FFFF) as u32,
            (idx_ptr >> 32) as u32,
            pm4_type3(IT_INDEX_BUFFER_SIZE, 1),
            48,
            // DRAW_INDIRECT (0x24) en offset +0
            pm4_type3(IT_DRAW_INDIRECT, 4),
            0, 0, 0, 0x2,
            // DRAW_INDEX_INDIRECT (0x25) en offset +20
            pm4_type3(IT_DRAW_INDEX_INDIRECT, 4),
            20, 0, 0, 0,
        ];
        tracker.process_words(&dcb, false, 901, &|_| false);
        assert_eq!(tracker.recent_draws.len(), 2);
        let d0 = tracker.recent_draws[0];
        assert_eq!(d0.opcode, IT_DRAW_INDIRECT);
        assert!(d0.is_indirect);
        assert!(!d0.is_indexed);
        assert_eq!(d0.indirect_addr, base_ptr);
        assert_eq!(d0.count, 18);
        assert_eq!(d0.instance_count, 2);
        assert_eq!(d0.indirect_args[..4], [18, 2, 3, 0]);
        let d1 = tracker.recent_draws[1];
        assert_eq!(d1.opcode, IT_DRAW_INDEX_INDIRECT);
        assert!(d1.is_indirect);
        assert!(d1.is_indexed);
        assert_eq!(d1.indirect_addr, base_ptr + 20);
        assert_eq!(d1.index_base, idx_ptr);
        assert_eq!(d1.count, 36);
        assert_eq!(d1.instance_count, 3);
        assert_eq!(d1.indirect_args, [36, 3, 6, 1, 0]);

        // 2) Decodificador BC6H Mode 11 (0x03, 1-particion 10-bit): R=0x200 (~1.0), G=0x100, B=0x000.
        let mut blk_bits: u128 = 0x03;
        blk_bits |= 0x200u128 << 5;   // rw
        blk_bits |= 0x100u128 << 15;  // gw
        blk_bits |= 0x200u128 << 35;  // rx
        blk_bits |= 0x100u128 << 45;  // gx
        let blk = blk_bits.to_le_bytes();
        let (r, g, b, a) = decode_bc6h_texel(&blk, 2, 1, false);
        assert!(r > 100 && r < 200, "esperado R Reinhard ~128, obtenido {r}");
        assert!(g > 0 && g < r, "esperado G positivo menor que R, obtenido {g}");
        assert_eq!(b, 0);
        assert_eq!(a, 255);
        // Signed mode con valor negativo en R (-1 en 10 bits = 0x3FF) debe clampearse a 0.
        let mut s_bits: u128 = 0x03;
        s_bits |= 0x3FFu128 << 5;
        s_bits |= 0x1FFu128 << 15;
        s_bits |= 0x3FFu128 << 35;
        s_bits |= 0x1FFu128 << 45;
        let (sr, sg, sb, sa) = decode_bc6h_texel(&s_bits.to_le_bytes(), 0, 0, true);
        assert_eq!(sr, 0);
        assert!(sg > 100, "esperado G positivo en BC6H SF16, obtenido {sg}");
        assert_eq!(sb, 0);
        assert_eq!(sa, 255);
    }

    #[test]
    fn phase19_blending_user_data_vs_gs_and_gds_gen() {
        let mut tracker = Pm4Tracker::default();
        assert!(!tracker.dcb_state.cb0_blend_enabled());
        assert_eq!(tracker.dcb_state.cb0_color_write_mask(), 0xF);

        let dcb: [u32; 22] = [
            // CB_BLEND0_CONTROL (0xA1E0): ENABLE=1 (bit 30)
            pm4_type3(IT_SET_CONTEXT_REG, 2),
            REG_CB_BLEND0_CONTROL - PM4_CONTEXT_REG_BASE,
            (1u32 << 30) | 0x0001_0001,
            // CB_TARGET_MASK (0xA08E): solo RG (0b0011)
            pm4_type3(IT_SET_CONTEXT_REG, 2),
            REG_CB_TARGET_MASK - PM4_CONTEXT_REG_BASE,
            0x0000_0003,
            // USER_DATA_GS_0 (0x2C8C): poblar cuando VS_0 esta en cero (NGG/GS-merged)
            pm4_type3(IT_SET_SH_REG, 3),
            REG_SPI_SHADER_USER_DATA_GS_0 - PM4_SH_REG_BASE,
            0x1234_5678,
            0x0000_0050,
            // DMA_DATA fill a GDS (dst_sel=1 en bits [21:20], src_sel=2 en bits [30:29])
            pm4_type3(IT_DMA_DATA, 6),
            0x4010_0000,
            0xDEAD_BEEF,
            0,
            0x0000_0010,
            0,
            16,
            // CB_COLOR0_INFO (0xA31C): BLEND_BYPASS=1 (bit 16)
            pm4_type3(IT_SET_CONTEXT_REG, 2),
            REG_CB_COLOR0_INFO - PM4_CONTEXT_REG_BASE,
            0x0001_0000,
            0,
            0,
        ];
        // Procesar primero hasta antes de CB_COLOR0_INFO para confirmar ENABLE=1 sin bypass.
        tracker.process_words(&dcb[..17], false, 901, &|_| false);
        assert!(tracker.dcb_state.cb0_blend_enabled());
        assert_eq!(tracker.dcb_state.cb0_color_write_mask(), 0x3);
        let vs_ud = tracker.dcb_state.user_data_vs();
        assert_eq!(vs_ud[0], 0x1234_5678);
        assert_eq!(vs_ud[1], 0x0000_0050);
        assert!(tracker.gds_gen >= 1);
        assert_eq!(
            &tracker.gds_mem[0x10..0x14],
            &0xDEAD_BEEFu32.to_le_bytes()
        );

        // Ahora activar BLEND_BYPASS (bit 16 de CB_COLOR0_INFO).
        tracker.process_words(&dcb[17..20], false, 902, &|_| false);
        assert!(!tracker.dcb_state.cb0_blend_enabled());
    }

    #[test]
    fn phase19_gds_ops_order_and_dispatch_indirect_addr() {
        let mut tracker = Pm4Tracker::default();
        let mut indirect_args = [0u32; 3];
        indirect_args[0] = 0;
        indirect_args[1] = 1;
        indirect_args[2] = 1;
        let ind_addr = indirect_args.as_ptr() as u64;

        let hdr = |op: u32, payload_len: u32| -> u32 {
            (3u32 << 30) | ((payload_len - 1) << 16) | (op << 8)
        };
        let dma_fill_hdr = (0u32 << 20) | (1u32 << 20) | (2u32 << 29); // dst_sel=1 (GDS), src_sel=2 (fill)
        let dma_gds_to_mem_hdr = (3u32 << 20) | (1u32 << 29); // dst_sel=3 (TC_L2), src_sel=1 (GDS)
        let dcb: Vec<u32> = vec![
            // 1) DMA_DATA fill GDS[0xd18..0xd28] = 0
            hdr(IT_DMA_DATA as u32, 6),
            dma_fill_hdr,
            0,
            0,
            0x0d18,
            0,
            16,
            // 2) DISPATCH_DIRECT 60x34x1
            hdr(IT_DISPATCH_DIRECT as u32, 3),
            60,
            34,
            1,
            // 3) DMA_DATA copy GDS[0xd18] (4 B) -> ind_addr
            hdr(IT_DMA_DATA as u32, 6),
            dma_gds_to_mem_hdr,
            0x0d18,
            0,
            ind_addr as u32,
            (ind_addr >> 32) as u32,
            4,
            // 4) IT_SET_BASE (base_index=1) -> ind_addr
            hdr(IT_SET_BASE as u32, 3),
            1,
            ind_addr as u32,
            (ind_addr >> 32) as u32,
            // 5) DISPATCH_INDIRECT (2 dwords, offset 0)
            hdr(IT_DISPATCH_INDIRECT as u32, 2),
            0,
            0,
        ];
        // Pre-cargar un valor testigo != 0 en RAM para confirmar que GdsToMem NO lo pisa con ceros frios.
        indirect_args[0] = 0x55;
        tracker.process_words(&dcb, false, 910, &|_| false);

        assert_eq!(tracker.recent_gds_ops.len(), 2);
        assert_eq!(tracker.recent_dispatches.len(), 2);
        let fill = tracker.recent_gds_ops[0];
        let cs0 = tracker.recent_dispatches[0];
        let copy = tracker.recent_gds_ops[1];
        let ind = tracker.recent_dispatches[1];
        assert_eq!(fill.kind, PM4_GDS_OP_FILL);
        assert_eq!(fill.dst_gds_off, 0x0d18);
        assert_eq!(fill.size_bytes, 16);
        assert_eq!(copy.kind, PM4_GDS_OP_COPY_GDS_TO_MEM);
        assert_eq!(copy.src_gds_off, 0x0d18);
        assert_eq!(copy.mem_va, ind_addr);
        assert_eq!(copy.size_bytes, 4);
        assert!(fill.op_seq < cs0.op_seq);
        assert!(cs0.op_seq < copy.op_seq);
        assert!(copy.op_seq < ind.op_seq);
        assert!(!cs0.is_indirect);
        assert!(ind.is_indirect);
        assert_eq!(ind.indirect_addr, ind_addr);
        // No debe haberse pisado RAM CPU con 0 desde gds_mem frio.
        assert_eq!(indirect_args[0], 0x55);
    }

    #[test]
    fn fase22_cb0_not_inherited_when_target_mask_or_color_control_disabled() {
        let mut tracker = Pm4Tracker::default();
        let vs_addr: u64 = 0x8000_1000_00;
        let ps_addr: u64 = 0x8000_2000_00;
        let cb0: u64 = 0x0000_505c_b300_00;
        fn set_ctx(reg: u32, val: u32) -> [u32; 3] {
            [pm4_type3(IT_SET_CONTEXT_REG, 2), reg - PM4_CONTEXT_REG_BASE, val]
        }
        fn set_vs(addr: u64) -> [u32; 4] {
            [
                pm4_type3(IT_LOAD_SH_REG, 3),
                REG_SPI_SHADER_PGM_LO_VS - PM4_SH_REG_BASE,
                (addr >> 8) as u32,
                (addr >> 40) as u32,
            ]
        }
        fn set_ps(addr: u64) -> [u32; 4] {
            [
                pm4_type3(IT_LOAD_SH_REG, 3),
                REG_SPI_SHADER_PGM_LO_PS - PM4_SH_REG_BASE,
                (addr >> 8) as u32,
                (addr >> 40) as u32,
            ]
        }

        let mut dcb1: Vec<u32> = Vec::new();
        dcb1.extend_from_slice(&set_ctx(reg_cb_color_base(0), (cb0 >> 8) as u32));
        dcb1.extend_from_slice(&set_ctx(REG_CB_TARGET_MASK, 0xF));
        dcb1.extend_from_slice(&set_ctx(REG_CB_SHADER_MASK, 0xF));
        dcb1.extend_from_slice(&set_ctx(REG_CB_COLOR_CONTROL, 0x00CC_0010));
        dcb1.extend_from_slice(&set_vs(vs_addr));
        dcb1.extend_from_slice(&set_ps(ps_addr));
        dcb1.extend_from_slice(&[pm4_type3(IT_DRAW_INDEX_AUTO, 2), 3, 0]);
        tracker.process_words(&dcb1, false, 1, &|_| false);
        assert_eq!(tracker.recent_draws.back().unwrap().cb0_base, cb0);

        // Limpiar CB_COLOR0_BASE (0) y poner CB_TARGET_MASK=0 -> no debe heredar last_cb0_base
        // ni consumir pending_cb0_clear_addr.
        tracker.pending_cb0_clear_addr = cb0;
        let mut dcb2: Vec<u32> = Vec::new();
        dcb2.extend_from_slice(&set_ctx(reg_cb_color_base(0), 0));
        dcb2.extend_from_slice(&set_ctx(REG_CB_TARGET_MASK, 0));
        dcb2.extend_from_slice(&[pm4_type3(IT_DRAW_INDEX_AUTO, 2), 3, 0]);
        tracker.process_words(&dcb2, false, 2, &|_| false);
        assert_eq!(tracker.recent_draws.back().unwrap().cb0_base, 0);
        assert!(!tracker.recent_draws.back().unwrap().cb0_cleared_before);
        assert_eq!(tracker.pending_cb0_clear_addr, cb0);

        // Con CB_TARGET_MASK=0xF pero CB_COLOR_CONTROL MODE=0 (CB_DISABLE) -> tampoco hereda ni consume clear.
        let mut dcb3: Vec<u32> = Vec::new();
        dcb3.extend_from_slice(&set_ctx(REG_CB_TARGET_MASK, 0xF));
        dcb3.extend_from_slice(&set_ctx(REG_CB_COLOR_CONTROL, 0x00CC_0000));
        dcb3.extend_from_slice(&[pm4_type3(IT_DRAW_INDEX_AUTO, 2), 3, 0]);
        tracker.process_words(&dcb3, false, 3, &|_| false);
        assert_eq!(tracker.recent_draws.back().unwrap().cb0_base, 0);
        assert_eq!(tracker.recent_draws.back().unwrap().cb_color_control, 0x00CC_0000);
        assert!(!tracker.recent_draws.back().unwrap().cb0_cleared_before);
        assert_eq!(tracker.pending_cb0_clear_addr, cb0);

        // Con CB_TARGET_MASK=0xF, CB_SHADER_MASK=0xF y MODE=1 -> herencia legitima activa y consume clear.
        tracker.gpu_written_surfaces.clear();
        let mut dcb4: Vec<u32> = Vec::new();
        dcb4.extend_from_slice(&set_ctx(REG_CB_COLOR_CONTROL, 0x00CC_0010));
        dcb4.extend_from_slice(&[pm4_type3(IT_DRAW_INDEX_AUTO, 2), 3, 0]);
        tracker.process_words(&dcb4, false, 4, &|_| false);
        assert_eq!(tracker.recent_draws.back().unwrap().cb0_base, cb0);
        assert!(tracker.recent_draws.back().unwrap().cb0_cleared_before);
        assert_eq!(tracker.pending_cb0_clear_addr, 0);
        assert!(tracker.gpu_written_surfaces.contains(&cb0));
    }

    #[test]
    fn fase23_cb_color_info_decodes_observed_rdna2_formats_and_num_types() {
        let cases: &[(u32, u8, u8, u8)] = &[
            (0x0000_0000, 0, 0, 0),
            (0x0000_8004, 1, 0, 0),  // R8_UNORM
            (0x1000_8004, 1, 0, 0),  // R8_UNORM (DCC bit)
            (0x0000_8008, 2, 0, 0),  // R16_UNORM
            (0x0004_0708, 2, 7, 0),  // R16_SFLOAT
            (0x0000_800C, 3, 0, 0),  // R8G8_UNORM
            (0x0005_0410, 4, 4, 0),  // R32_UINT
            (0x0000_8014, 5, 0, 0),  // R16G16_UNORM
            (0x1004_0714, 5, 7, 0),  // R16G16_SFLOAT
            (0x0004_0718, 6, 7, 0),  // B10G11R11_UFLOAT_PACK32
            (0x0000_8018, 6, 0, 0),  // fmt=6 UNORM
            (0x1000_8024, 9, 0, 0),  // COLOR_2_10_10_10 (VideoOut)
            (0x0000_8028, 10, 0, 0), // R8G8B8A8_UNORM
            (0x0004_0730, 12, 7, 0), // R16G16B16A16_SFLOAT
            (0x1004_0730, 12, 7, 0), // R16G16B16A16_SFLOAT (DCC bit)
        ];
        for &(raw, fmt, num, swap) in cases {
            let d = decode_cb_color_info(raw);
            assert_eq!(d.format, fmt, "raw=0x{raw:08x} format");
            assert_eq!(d.number_type, num, "raw=0x{raw:08x} number_type");
            assert_eq!(d.comp_swap, swap, "raw=0x{raw:08x} comp_swap");
            assert_eq!(d.raw, raw);
        }
        // Verifica extraccion de comp_swap en bits [12:11].
        let swapped = decode_cb_color_info((2u32 << 11) | (6u32 << 8) | (10u32 << 2));
        assert_eq!(swapped.format, 10);
        assert_eq!(swapped.number_type, 6);
        assert_eq!(swapped.comp_swap, 2);
    }

    #[test]
    fn op_seq_total_order_across_gds_dispatch_draw() {
        let mut tracker = Pm4Tracker::default();
        let dma_fill_hdr = (1u32 << 20) | (2u32 << 29); // dst_sel=1 (GDS), src_sel=2 (fill)
        let dcb: Vec<u32> = vec![
            // 1) GDS fill
            pm4_type3(IT_DMA_DATA, 6),
            dma_fill_hdr,
            0,
            0,
            0x0100,
            0,
            16,
            // 2) DISPATCH_DIRECT
            pm4_type3(IT_DISPATCH_DIRECT, 3),
            4,
            4,
            1,
            // 3) DRAW_INDEX_AUTO
            pm4_type3(IT_DRAW_INDEX_AUTO, 2),
            3,
            0,
            // 4) GDS fill
            pm4_type3(IT_DMA_DATA, 6),
            dma_fill_hdr,
            0,
            0,
            0x0110,
            0,
            16,
            // 5) DISPATCH_DIRECT
            pm4_type3(IT_DISPATCH_DIRECT, 3),
            2,
            2,
            1,
            // 6) DRAW_INDEX_AUTO
            pm4_type3(IT_DRAW_INDEX_AUTO, 2),
            6,
            0,
        ];
        tracker.process_words(&dcb, false, 920, &|_| false);
        let gds = &tracker.recent_gds_ops;
        let disps = &tracker.recent_dispatches;
        let draws = &tracker.recent_draws;
        assert_eq!(gds.len(), 2);
        assert_eq!(disps.len(), 2);
        assert_eq!(draws.len(), 2);
        let mut seqs = [
            gds[0].op_seq,
            disps[0].op_seq,
            draws[0].op_seq,
            gds[1].op_seq,
            disps[1].op_seq,
            draws[1].op_seq,
        ];
        for s in &seqs {
            assert!(*s > 0, "op_seq debe ser estrictamente positivo");
        }
        assert!(
            seqs.windows(2).all(|w| w[0] < w[1]),
            "orden cronologico esperado gds0 < disp0 < draw0 < gds1 < disp1 < draw1, real={seqs:?}"
        );
        seqs.sort_unstable();
        assert!(seqs.windows(2).all(|w| w[0] != w[1]));
    }

    #[test]
    fn per_mrt_blend_controls_and_bypass() {
        let mut tracker = Pm4Tracker::default();
        let b0 = 0x4001_0504u32; // ENABLE=1, src=SRC_ALPHA, dst=ONE_MINUS_SRC_ALPHA
        let b1 = 0x4000_0101u32; // ENABLE=1, ONE + ONE
        let b2 = 0x6005_0401u32; // ENABLE=1, SEPARATE_ALPHA=1
        let b3 = 0x0001_0504u32; // ENABLE=0
        let dcb: Vec<u32> = vec![
            // CB_BLEND0..3_CONTROL (0xA1E0..0xA1E3)
            pm4_type3(IT_SET_CONTEXT_REG, 5),
            REG_CB_BLEND0_CONTROL - PM4_CONTEXT_REG_BASE,
            b0,
            b1,
            b2,
            b3,
            // CB_COLOR0_INFO: sin BLEND_BYPASS
            pm4_type3(IT_SET_CONTEXT_REG, 2),
            reg_cb_color_info(0) - PM4_CONTEXT_REG_BASE,
            0x0000_0730,
            // CB_COLOR1_INFO: con BLEND_BYPASS (bit 16)
            pm4_type3(IT_SET_CONTEXT_REG, 2),
            reg_cb_color_info(1) - PM4_CONTEXT_REG_BASE,
            0x0001_0730,
            // DRAW_INDEX_AUTO
            pm4_type3(IT_DRAW_INDEX_AUTO, 2),
            3,
            0,
        ];
        tracker.process_words(&dcb, false, 921, &|_| false);
        let draws = &tracker.recent_draws;
        assert_eq!(draws.len(), 1);
        let ev = &draws[0];
        assert!(ev.blend_enable);
        assert_eq!(ev.cb0_blend_control, b0);
        assert_eq!(ev.cb_blend_controls[0], b0);
        assert_eq!(ev.cb_blend_controls[1], b1);
        assert_eq!(ev.cb_blend_controls[2], b2);
        assert_eq!(ev.cb_blend_controls[3], b3);
        assert!(tracker.dcb_state.cb_blend_enabled(0));
        assert!(!tracker.dcb_state.cb_blend_enabled(1), "BLEND_BYPASS debe desactivar MRT1");
        assert!(tracker.dcb_state.cb_blend_enabled(2));
        assert!(!tracker.dcb_state.cb_blend_enabled(3), "ENABLE=0 debe desactivar MRT3");
    }

    #[test]
    fn fase24_oberon_db_depth_size_xy_y_guarda_zvalid() {
        let set_ctx = |reg: u32, val: u32| -> [u32; 3] {
            [pm4_type3(IT_SET_CONTEXT_REG, 2), reg - 0xA000, val]
        };
        let vs_addr: u64 = 0x0000_8000_0030_0000;
        let ps_addr: u64 = 0x0000_8000_0030_1000;
        let set_vs = |addr: u64| -> [u32; 4] {
            [
                pm4_type3(IT_SET_SH_REG, 3),
                REG_SPI_SHADER_PGM_LO_VS - PM4_SH_REG_BASE,
                (addr >> 8) as u32,
                (addr >> 40) as u32,
            ]
        };
        let set_ps = |addr: u64| -> [u32; 4] {
            [
                pm4_type3(IT_SET_SH_REG, 3),
                REG_SPI_SHADER_PGM_LO_PS - PM4_SH_REG_BASE,
                (addr >> 8) as u32,
                (addr >> 40) as u32,
            ]
        };

        // 1) 0xA007=0x086f0eff -> 3840x2160 con zvalid=1 (zr y zw validos).
        let mut dcb: Vec<u32> = Vec::new();
        dcb.extend_from_slice(&set_vs(vs_addr));
        dcb.extend_from_slice(&set_ps(ps_addr));
        dcb.extend_from_slice(&set_ctx(REG_DB_Z_INFO, 0xA000_0183));
        dcb.extend_from_slice(&set_ctx(REG_DB_Z_READ_BASE, 0x5002_8700));
        dcb.extend_from_slice(&set_ctx(REG_DB_Z_WRITE_BASE, 0x5002_8700));
        dcb.extend_from_slice(&set_ctx(REG_DB_DEPTH_SIZE_XY_OBERON, 0x086F_0EFF));
        dcb.extend_from_slice(&[pm4_type3(IT_DRAW_INDEX_AUTO, 2), 3, 0]);
        let mut tr = Pm4Tracker::default();
        tr.process_words(&dcb, false, 1, &|a| a == vs_addr || a == ps_addr);
        assert_eq!(tr.recent_draws[0].vs_pgm, vs_addr);
        assert_eq!(tr.recent_draws[0].ps_pgm, ps_addr);
        assert_eq!((tr.recent_draws[0].db_width, tr.recent_draws[0].db_height), (3840, 2160));

        // 2) Precedencia 0xA007 sobre 0xA00F.
        tr.dcb_state.context_regs.insert(REG_DB_DEPTH_SIZE_XY, (1079u32 << 16) | 1919u32);
        assert_eq!(tr.dcb_state.db_dimensions(), (3840, 2160));

        // 3) 0xA007=0 (default V11) cae limpiamente a 0xA00F o (0, 0).
        tr.dcb_state.context_regs.insert(REG_DB_DEPTH_SIZE_XY_OBERON, 0);
        assert_eq!(tr.dcb_state.db_dimensions(), (1920, 1080));
        tr.dcb_state.context_regs.remove(&REG_DB_DEPTH_SIZE_XY);
        assert_eq!(tr.dcb_state.db_dimensions(), (0, 0));

        // 4) Extremos validos (2x2, 16384x16384) y casos aislados fuera de rango (w=1, h=1, w=16385, h=16385).
        tr.dcb_state.context_regs.insert(REG_DB_DEPTH_SIZE_XY_OBERON, 0x0001_0001);
        assert_eq!(tr.dcb_state.db_dimensions(), (2, 2));
        tr.dcb_state.context_regs.insert(REG_DB_DEPTH_SIZE_XY_OBERON, 0x3FFF_3FFF);
        assert_eq!(tr.dcb_state.db_dimensions(), (16384, 16384));
        tr.dcb_state.context_regs.insert(REG_DB_DEPTH_SIZE_XY_OBERON, 1079u32 << 16);
        assert_eq!(tr.dcb_state.db_dimensions(), (0, 0));
        tr.dcb_state.context_regs.insert(REG_DB_DEPTH_SIZE_XY_OBERON, 1919u32);
        assert_eq!(tr.dcb_state.db_dimensions(), (0, 0));
        tr.dcb_state.context_regs.insert(REG_DB_DEPTH_SIZE_XY_OBERON, (1079u32 << 16) | 0x4000u32);
        assert_eq!(tr.dcb_state.db_dimensions(), (0, 0));
        tr.dcb_state.context_regs.insert(REG_DB_DEPTH_SIZE_XY_OBERON, (0x4000u32 << 16) | 1919u32);
        assert_eq!(tr.dcb_state.db_dimensions(), (0, 0));

        // 5) 0xA007 pegajoso con DB_Z_INFO FORMAT=0 (0x80000180) -> evento emite (0, 0).
        tr.dcb_state.context_regs.insert(REG_DB_DEPTH_SIZE_XY_OBERON, 0x086F_0EFF);
        let mut dcb2: Vec<u32> = Vec::new();
        dcb2.extend_from_slice(&set_ctx(REG_DB_Z_INFO, 0x8000_0180));
        dcb2.extend_from_slice(&[pm4_type3(IT_DRAW_INDEX_AUTO, 2), 3, 0]);
        tr.process_words(&dcb2, false, 2, &|a| a == vs_addr || a == ps_addr);
        assert_eq!((tr.recent_draws.back().unwrap().db_width, tr.recent_draws.back().unwrap().db_height), (0, 0));

        // 6) FORMAT != 0 pero zr==0 && zw==0 -> (0, 0); solo zr!=0 -> (3840, 2160).
        let mut dcb3: Vec<u32> = Vec::new();
        dcb3.extend_from_slice(&set_ctx(REG_DB_Z_INFO, 0xA000_0183));
        dcb3.extend_from_slice(&set_ctx(REG_DB_Z_READ_BASE, 0));
        dcb3.extend_from_slice(&set_ctx(REG_DB_Z_WRITE_BASE, 0));
        dcb3.extend_from_slice(&[pm4_type3(IT_DRAW_INDEX_AUTO, 2), 3, 0]);
        tr.process_words(&dcb3, false, 3, &|a| a == vs_addr || a == ps_addr);
        assert_eq!((tr.recent_draws.back().unwrap().db_width, tr.recent_draws.back().unwrap().db_height), (0, 0));

        let mut dcb4: Vec<u32> = Vec::new();
        dcb4.extend_from_slice(&set_ctx(REG_DB_Z_READ_BASE, 0x5002_8700));
        dcb4.extend_from_slice(&[pm4_type3(IT_DRAW_INDEX_AUTO, 2), 3, 0]);
        tr.process_words(&dcb4, false, 4, &|a| a == vs_addr || a == ps_addr);
        assert_eq!((tr.recent_draws.back().unwrap().db_width, tr.recent_draws.back().unwrap().db_height), (3840, 2160));
    }

    #[test]
    fn fase24_compute_drain_batch_cutoff_ordena_y_respeta_max_cero() {
        let mut tr = Pm4Tracker::default();
        tr.recent_dispatches.push_back(Pm4DispatchEvent { dispatch_seq: 1, op_seq: 1, ..Pm4DispatchEvent::default() });
        tr.recent_gds_ops.push_back(Pm4GdsOp { op_seq: 2, ..Pm4GdsOp::default() });
        tr.recent_draws.push_back(Pm4DrawEvent { draw_seq: 1, op_seq: 3, ..Pm4DrawEvent::default() });
        tr.recent_dispatches.push_back(Pm4DispatchEvent { dispatch_seq: 2, op_seq: 4, ..Pm4DispatchEvent::default() });
        tr.recent_draws.push_back(Pm4DrawEvent { draw_seq: 2, op_seq: 5, ..Pm4DrawEvent::default() });

        let c_full = tr.compute_drain_batch_cutoff(0, 10, 0, 10, 0, 10);
        assert_eq!(c_full, Pm4BatchCutoff { cutoff_op_seq: u64::MAX, has_more: false, flip_reached: false, flip_op_seq: 0, flip_fb_va: 0 });

        let c_disp = tr.compute_drain_batch_cutoff(0, 1, 0, 10, 0, 10);
        assert_eq!(c_disp, Pm4BatchCutoff { cutoff_op_seq: 1, has_more: true, flip_reached: false, flip_op_seq: 0, flip_fb_va: 0 });

        let c_gds = tr.compute_drain_batch_cutoff(1, 10, 0, 1, 0, 10);
        assert_eq!(c_gds, Pm4BatchCutoff { cutoff_op_seq: u64::MAX, has_more: false, flip_reached: false, flip_op_seq: 0, flip_fb_va: 0 });

        let c_draw = tr.compute_drain_batch_cutoff(0, 10, 0, 10, 0, 1);
        assert_eq!(c_draw, Pm4BatchCutoff { cutoff_op_seq: 3, has_more: true, flip_reached: false, flip_op_seq: 0, flip_fb_va: 0 });

        tr.recent_gds_ops.push_back(Pm4GdsOp { op_seq: 6, ..Pm4GdsOp::default() });
        let c_gds_cap = tr.compute_drain_batch_cutoff(0, 10, 0, 1, 0, 10);
        assert_eq!(c_gds_cap, Pm4BatchCutoff { cutoff_op_seq: 2, has_more: true, flip_reached: false, flip_op_seq: 0, flip_fb_va: 0 });

        let c_skip_disp = tr.compute_drain_batch_cutoff(0, 0, 0, 10, 0, 10);
        assert_eq!(c_skip_disp, Pm4BatchCutoff { cutoff_op_seq: u64::MAX, has_more: false, flip_reached: false, flip_op_seq: 0, flip_fb_va: 0 });
    }

    #[test]
    fn fase25_min_live_op_seq_evita_starvation_asimetrica() {
        let mut tr = Pm4Tracker::default();
        tr.recent_dispatches.push_back(Pm4DispatchEvent { dispatch_seq: 1, op_seq: 10, ..Pm4DispatchEvent::default() });
        tr.recent_dispatches.push_back(Pm4DispatchEvent { dispatch_seq: 2, op_seq: 11, ..Pm4DispatchEvent::default() });
        tr.recent_dispatches.push_back(Pm4DispatchEvent { dispatch_seq: 3, op_seq: 50, ..Pm4DispatchEvent::default() });
        tr.recent_draws.push_back(Pm4DrawEvent { draw_seq: 1, op_seq: 51, ..Pm4DrawEvent::default() });
        tr.recent_dispatches.push_back(Pm4DispatchEvent { dispatch_seq: 4, op_seq: 52, ..Pm4DispatchEvent::default() });

        // Sin frontera comun, el cutoff queda retenido en los dispatches viejos (op_seq=10).
        let c_before = tr.compute_drain_batch_cutoff(0, 1, 0, 10, 0, 10);
        assert_eq!(c_before, Pm4BatchCutoff { cutoff_op_seq: 10, has_more: true, flip_reached: false, flip_op_seq: 0, flip_fb_va: 0 });

        // Tras una eviccion no drenada hasta op_seq=49, la frontera avanza a 50 y libera los draws.
        tr.min_live_op_seq = 50;
        let c_after = tr.compute_drain_batch_cutoff(0, 1, 0, 10, 0, 10);
        assert_eq!(c_after, Pm4BatchCutoff { cutoff_op_seq: 50, has_more: true, flip_reached: false, flip_op_seq: 0, flip_fb_va: 0 });

        // advance_all_drained_to_latest sincroniza los 3 cursores sin perder la coherencia de dma_total.
        tr.dma_fill_pkts = 3;
        tr.dma_copy_pkts = 4;
        assert_eq!(tr.advance_all_drained_to_latest(), (4, 0, 1, 7));
        assert_eq!((tr.last_drained_dispatch_seq, tr.last_drained_draw_seq), (4, 1));
    }

    #[test]
    fn fase25_db_stencil_clear_and_gpu_written_tracking() {
        let mut tr = Pm4Tracker::default();
        tr.dcb_state.context_regs.insert(REG_DB_Z_INFO, 0xA000_0183);
        tr.dcb_state.context_regs.insert(REG_DB_STENCIL_INFO, 0x2000_0181);
        tr.dcb_state.context_regs.insert(REG_DB_Z_READ_BASE, 0x5002_8700);
        tr.dcb_state.context_regs.insert(REG_DB_Z_WRITE_BASE, 0x5002_8700);
        tr.dcb_state.context_regs.insert(REG_DB_STENCIL_READ_BASE, 0x5004_8500);
        tr.dcb_state.context_regs.insert(REG_DB_STENCIL_WRITE_BASE, 0x5004_8500);
        tr.dcb_state.context_regs.insert(REG_DB_DEPTH_SIZE_XY_OBERON, 0x086F_0EFF);
        tr.dcb_state.context_regs.insert(REG_DB_DEPTH_CONTROL, 0x77);
        tr.dcb_state.context_regs.insert(REG_DB_STENCILREFMASK, 0x00FF_FFAA);
        tr.dcb_state.context_regs.insert(REG_DB_STENCILREFMASK_BF, 0x00FF_EEBB);
        tr.dcb_state.context_regs.insert(REG_DB_SHADER_CONTROL, 0x1);
        // Default reversed-Z clear = 0.0 cuando 0xA00B no esta escrito.
        assert_eq!(tr.dcb_state.db_depth_clear(), 0.0);
        tr.dcb_state.context_regs.insert(REG_DB_DEPTH_CLEAR, 0.25f32.to_bits());
        assert!((tr.dcb_state.db_depth_clear() - 0.25).abs() < 1e-6);
        assert_eq!(tr.dcb_state.db_stencil_read_base_addr(), 0x50_0485_0000);
        assert_eq!(tr.dcb_state.db_stencil_write_base_addr(), 0x50_0485_0000);
        assert_eq!(tr.dcb_state.db_stencil_ref_mask(), 0x00FF_FFAA);
        assert_eq!(tr.dcb_state.db_stencil_ref_mask_bf(), 0x00FF_EEBB);
        assert_eq!(tr.dcb_state.db_shader_control(), 0x1);

        let mut summary = Pm4SubmitSummary::default();
        tr.record_draw(IT_DRAW_INDEX_AUTO, &[3, 0], false, &mut summary, &|_| false);
        let ev = tr.recent_draws.back().expect("draw event");
        assert_eq!(ev.db_width, 3840);
        assert_eq!(ev.db_height, 2160);
        assert_eq!(ev.db_stencil_write_base, 0x50_0485_0000);
        assert!((ev.db_depth_clear - 0.25).abs() < 1e-6);
        assert!(tr.gpu_written_surfaces.contains(&0x50_0287_0000));
        assert!(tr.gpu_written_surfaces.contains(&0x50_0485_0000));
    }

    #[test]
    fn phase26_vs_fetch_table_sub_srt_and_inline_ps_smem() {
        // Buffer de vertices y CBVs en heap del test (memoria legible real).
        let vbuf0 = vec![0x3F80_0000u32; 64]; // pos float3
        let vbuf1 = vec![0x8000_4000u32; 64]; // uv RG16_UNORM
        let cbv0 = vec![0x4040_0000u32; 32];
        let cbv1 = vec![0x4120_0000u32; 32];
        let ps_cb = vec![0x3F00_0000u32; 32];

        let make_vsharp = |ptr: u64, stride: u32, num_rec: u32, fmt: u8| -> [u32; 4] {
            [
                ptr as u32,
                (((ptr >> 32) as u32) & 0xFFFF) | ((stride & 0x3FFF) << 16),
                num_rec,
                (u32::from(fmt) << 12) | 0x0FAC,
            ]
        };

        // vtable con dos V# contiguos: slot 0 (off 0) = vbuf0 (stride 12, fmt 74 F32),
        // slot 1 (off 16) = vbuf1 (stride 4, fmt 23 RG16_UNORM).
        let mut vtable = [0u32; 16];
        vtable[0..4].copy_from_slice(&make_vsharp(vbuf0.as_ptr() as u64, 12, 16, 74));
        vtable[4..8].copy_from_slice(&make_vsharp(vbuf1.as_ptr() as u64, 4, 16, 23));

        // fetch_table: dw0 -> vtable_idx=0, fmt=74, attr_off=0; dw1 -> vtable_idx=1, fmt=23, attr_off=4, inst=1.
        let fetch_dw0: u32 = 0 | (74u32 << 7) | (0u32 << 14);
        let fetch_dw1: u32 = 1 | (23u32 << 7) | (4u32 << 14) | (1u32 << 26);
        let fetch_table = [fetch_dw0, fetch_dw1];

        // Sub-SRT en *(s8 + 0x60) con un V# en +0x10.
        let mut sub_srt = [0u32; 16];
        sub_srt[4..8].copy_from_slice(&make_vsharp(vbuf0.as_ptr() as u64, 16, 8, 0x38));
        let mut parent_srt = [0u64; 16];
        parent_srt[0x60 / 8] = sub_srt.as_ptr() as u64;

        let _g0 = ScopedGuestReadable::new(vbuf0.as_ptr() as u64, vbuf0.len() * 4);
        let _g1 = ScopedGuestReadable::new(vbuf1.as_ptr() as u64, vbuf1.len() * 4);
        let _g2 = ScopedGuestReadable::new(cbv0.as_ptr() as u64, cbv0.len() * 4);
        let _g3 = ScopedGuestReadable::new(cbv1.as_ptr() as u64, cbv1.len() * 4);
        let _g4 = ScopedGuestReadable::new(ps_cb.as_ptr() as u64, ps_cb.len() * 4);
        let _g5 = ScopedGuestReadable::new(vtable.as_ptr() as u64, vtable.len() * 4);
        let _g6 = ScopedGuestReadable::new(fetch_table.as_ptr() as u64, fetch_table.len() * 4);
        let _g7 = ScopedGuestReadable::new(sub_srt.as_ptr() as u64, sub_srt.len() * 4);
        let _g8 = ScopedGuestReadable::new(parent_srt.as_ptr() as u64, parent_srt.len() * 8);

        // vs_ud[0..31] mapeado desde s8..s39:
        // s8 (ud[0..1]) = parent_srt; s10 (ud[2..5]) = cbv0; s14 (ud[6..9]) = cbv1;
        // s20 (ud[12..13]) = vtable; s22 (ud[14..15]) = fetch_table.
        let mut vs_ud = [0u32; GFX_USER_DATA_REG_COUNT];
        let p_ptr = parent_srt.as_ptr() as u64;
        vs_ud[0] = p_ptr as u32;
        vs_ud[1] = (p_ptr >> 32) as u32;
        vs_ud[2..6].copy_from_slice(&make_vsharp(cbv0.as_ptr() as u64, 16, 8, 74));
        vs_ud[6..10].copy_from_slice(&make_vsharp(cbv1.as_ptr() as u64, 16, 8, 74));
        let vt_ptr = vtable.as_ptr() as u64;
        vs_ud[12] = vt_ptr as u32;
        vs_ud[13] = (vt_ptr >> 32) as u32;
        let ft_ptr = fetch_table.as_ptr() as u64;
        vs_ud[14] = ft_ptr as u32;
        vs_ud[15] = (ft_ptr >> 32) as u32;

        let arg0 = (20i32 << 16) | 22i32;
        let r0 = resolve_vs_fetch_table_slot(&vs_ud, arg0, 0).expect("fetch slot 0");
        assert_eq!(r0.desc.base_addr, vbuf0.as_ptr() as u64);
        assert_eq!(r0.desc.stride, 12);
        assert_eq!(r0.format_code, 0);
        assert_eq!(r0.attr_byte_off, 0);
        assert!(!r0.instanced);

        let r1 = resolve_vs_fetch_table_slot(&vs_ud, arg0, 1).expect("fetch slot 1");
        assert_eq!(r1.desc.base_addr, vbuf1.as_ptr() as u64);
        assert_eq!(r1.desc.stride, 4);
        assert_eq!(r1.format_code, 1);
        assert_eq!(r1.attr_byte_off, 4);
        assert!(r1.instanced);

        let sub = resolve_vs_sub_srt_slot(&vs_ud, 0, (8i32 << 16) | 0x60, 0x10).expect("sub srt");
        assert_eq!(sub.desc.base_addr, vbuf0.as_ptr() as u64);
        assert_eq!(sub.format_code, 3);

        let mut smem = vec![0u8; 8192];
        assert!(fill_vs_smem_regions(&vs_ud, 0, &[10, 14, -1, -1], &[8, -1], &[&[]; 4], &[], &mut smem));
        let w0 = u32::from_le_bytes(smem[512 * 4..512 * 4 + 4].try_into().unwrap());
        let w1 = u32::from_le_bytes(smem[768 * 4..768 * 4 + 4].try_into().unwrap());
        assert_eq!(w0, 0x4040_0000);
        assert_eq!(w1, 0x4120_0000);

        // PS inline V# en ps_ud[16..19] (`srt_dw = -(16 + 1) = -17`).
        let mut ps_ud = [0u32; GFX_USER_DATA_REG_COUNT];
        ps_ud[16..20].copy_from_slice(&make_vsharp(ps_cb.as_ptr() as u64, 16, 8, 74));
        let mut dws = [-1i32; MAX_INDIRECT_SMEM_SLOTS];
        let mut offs = [0i32; MAX_INDIRECT_SMEM_SLOTS];
        dws[0] = -17;
        offs[0] = 16;
        assert!(fill_indirect_smem_table_from_snapshot(&[], Some(&ps_ud), &[], &dws, &offs, &mut smem));
        let ps_val = u32::from_le_bytes(smem[256 * 4..256 * 4 + 4].try_into().unwrap());
        assert_eq!(ps_val, 0x3F00_0000);
    }

    #[test]
    fn p26_b3_user_data_vs_correlates_pgm_and_skips_0x38_direct_draw() {
        let mut q = Pm4QueueState::default();
        // Caso 1: solo legacy VS_ALT activo -> prefiere VS_ALT_0 sobre VS_0 obsoleto.
        q.sh_regs.insert(REG_SPI_SHADER_PGM_LO_VS_ALT, 0x0010_0000);
        q.sh_regs.insert(REG_SPI_SHADER_PGM_HI_VS_ALT, 0x0000_0008);
        q.sh_regs.insert(REG_SPI_SHADER_USER_DATA_VS_0, 0xDEAD_BEEF);
        q.sh_regs.insert(REG_SPI_SHADER_USER_DATA_VS_ALT_0, 0xCAFE_1234);
        assert_eq!(q.user_data_vs()[0], 0xCAFE_1234);

        // Caso 2: NGG VS activo con VS_0 en cero -> prefiere GS_0 sobre VS_ALT_0.
        q.sh_regs.insert(REG_SPI_SHADER_PGM_LO_VS, 0x0020_0000);
        q.sh_regs.insert(REG_SPI_SHADER_PGM_HI_VS, 0x0000_0008);
        q.sh_regs.insert(REG_SPI_SHADER_USER_DATA_VS_0, 0);
        q.sh_regs.insert(REG_SPI_SHADER_USER_DATA_GS_0, 0xABCD_4321);
        assert_eq!(q.user_data_vs()[0], 0xABCD_4321);

        // Caso 2b: registros sticky en VS_0 -> record_sh_reg sobre VS_ALT_0/GS_0 actualiza bloque activo.
        q.record_sh_reg(REG_SPI_SHADER_USER_DATA_VS_0, 0xDEAD_BEEF);
        assert_eq!(q.user_data_vs()[0], 0xDEAD_BEEF);
        q.record_sh_reg(REG_SPI_SHADER_USER_DATA_VS_ALT_0, 0xBEEF_5678);
        assert_eq!(q.user_data_vs()[0], 0xBEEF_5678);
        q.record_sh_reg(REG_SPI_SHADER_USER_DATA_GS_0, 0x1122_3344);
        assert_eq!(q.user_data_vs()[0], 0x1122_3344);

        // Caso 3: fill_vs_smem_regions con sb==0 lee V# desde vs_srt_ptr.
        let make_vsharp = |ptr: u64, stride: u32, num_rec: u32, fmt: u8| -> [u32; 4] {
            [
                ptr as u32,
                (((ptr >> 32) as u32) & 0xFFFF) | ((stride & 0x3FFF) << 16),
                num_rec,
                (u32::from(fmt) << 12) | 0x0FAC,
            ]
        };
        let cbv_data = [0x3F80_0000u32, 0x4000_0000u32, 0x4040_0000u32, 0x4080_0000u32];
        let vsharp = make_vsharp(cbv_data.as_ptr() as u64, 16, 1, 74);
        let _g0 = ScopedGuestReadable::new(cbv_data.as_ptr() as u64, 16);
        let _g1 = ScopedGuestReadable::new(vsharp.as_ptr() as u64, 16);
        let mut smem = vec![0u8; 7168];
        let vs_ud = [0u32; GFX_USER_DATA_REG_COUNT];
        assert!(fill_vs_smem_regions(&vs_ud, vsharp.as_ptr() as u64, &[0, -1, -1, -1], &[-1, -1], &[&[]; 4], &[], &mut smem));
        assert_eq!(u32::from_le_bytes(smem[512 * 4..512 * 4 + 4].try_into().unwrap()), 0x3F80_0000);

        // Caso 4: opcode 0x38 (IT_DRAW_INDEX_INDIRECT_MULTI) no debe emitir draw directo falso.
        let mut tracker = Pm4Tracker::default();
        let pkt_hdr = (3u32 << 30) | (3u32 << 16) | (u32::from(IT_DRAW_INDEX_INDIRECT_MULTI) << 8);
        let cb = [pkt_hdr, 0x0000_1000, 0x0000_0000, 0x0000_0001, 0x0000_0000];
        let _g_cb = ScopedGuestReadable::new(cb.as_ptr() as u64, cb.len() * 4);
        let mut summary = Pm4SubmitSummary::default();
        let mut visited = std::collections::HashSet::new();
        tracker.process_guest_cb_depth(
            cb.as_ptr() as u64,
            (cb.len() * 4) as u32,
            false,
            0,
            0,
            &mut visited,
            &mut summary,
            &|_| false,
        );
        assert_eq!(summary.draws_in_submit, 0);

        // Caso 5 (Fase 30): opcode 0x38 completo de 10 dwords decodifica multi-indirect real.
        #[repr(C, align(8))]
        struct AlignedArgs([u32; 5]);
        let mut tracker_m = Pm4Tracker::default();
        let mut ind_args = AlignedArgs([36, 1, 0, 0, 0]);
        let ind_base = ind_args.0.as_mut_ptr() as u64;
        let _g_ind = ScopedGuestReadable::new(ind_base, 20);
        let mut ib_dummy: [u16; 36] = [0; 36];
        let ib_va = ib_dummy.as_mut_ptr() as u64;
        let _g_ib = ScopedGuestReadable::new(ib_va, 72);
        let cnt_va: u64 = 0x50_0085_D540;
        let set_base_hdr = (3u32 << 30) | (2u32 << 16) | (u32::from(IT_SET_BASE) << 8);
        let idx_base_hdr = (3u32 << 30) | (1u32 << 16) | (u32::from(IT_INDEX_BASE) << 8);
        let idx_sz_hdr = (3u32 << 30) | (u32::from(IT_INDEX_BUFFER_SIZE) << 8);
        let multi_hdr = (3u32 << 30) | (8u32 << 16) | (u32::from(IT_DRAW_INDEX_INDIRECT_MULTI) << 8);
        let cb_m: [u32; 19] = [
            set_base_hdr, 1, ind_base as u32, (ind_base >> 32) as u32,
            idx_base_hdr, ib_va as u32, (ib_va >> 32) as u32,
            idx_sz_hdr, 36,
            multi_hdr,
            0,                      // data_offset
            0,                      // dw2
            0,                      // dw3
            1u32 << 30,             // dw4 (count_indirect_en=1)
            16,                     // draw_count
            (cnt_va as u32) & !3u32,
            (cnt_va >> 32) as u32,
            20,                     // stride
            0,                      // initiator
        ];
        let _g_cbm = ScopedGuestReadable::new(cb_m.as_ptr() as u64, cb_m.len() * 4);
        let mut summary_m = Pm4SubmitSummary::default();
        let mut visited_m = std::collections::HashSet::new();
        tracker_m.process_guest_cb_depth(
            cb_m.as_ptr() as u64,
            (cb_m.len() * 4) as u32,
            false,
            0,
            0,
            &mut visited_m,
            &mut summary_m,
            &|_| false,
        );
        assert_eq!(summary_m.draws_in_submit, 1);
        let ev_m = tracker_m.recent_draws.back().expect("multi draw event");
        assert!(ev_m.is_indirect);
        assert!(ev_m.is_multi_indirect);
        assert!(ev_m.is_indexed);
        assert_eq!(ev_m.indirect_addr, ind_base);
        assert_eq!(ev_m.indirect_draw_count, 16);
        assert_eq!(ev_m.indirect_stride, 20);
        assert!(ev_m.indirect_count_indirect);
        assert_eq!(ev_m.indirect_count_addr, cnt_va);
    }

    #[test]
    fn p26_b3_cbv_submit_snapshots_preserve_ephemeral_vs_and_ps_cbvs() {
        let make_vsharp = |ptr: u64, stride: u32, num_rec: u32, fmt: u8| -> [u32; 4] {
            [
                ptr as u32,
                (((ptr >> 32) as u32) & 0xFFFF) | ((stride & 0x3FFF) << 16),
                num_rec,
                (u32::from(fmt) << 12) | 0x0FAC,
            ]
        };
        // 1) Buffers efimeros de VS CBV0 y PS inline/sub-SRT CBV capturados en submit-time y luego puestos a cero.
        let mut vs_cbv0_live = [0x3F80_0000u32; 16];
        let mut ps_inline_live = [0x0u32; 64];
        ps_inline_live[51] = 0x4120_0000; // offset 204
        let mut ps_sub_cbv_live = [0x0u32; 64];
        ps_sub_cbv_live[8] = 0x42C8_0000; // offset 32
        let mut ps_sub_srt = [0u32; 16];
        ps_sub_srt[4..8].copy_from_slice(&make_vsharp(ps_sub_cbv_live.as_ptr() as u64, 16, 16, 74));

        let _g0 = ScopedGuestReadable::new(vs_cbv0_live.as_ptr() as u64, 64);
        let _g1 = ScopedGuestReadable::new(ps_inline_live.as_ptr() as u64, 256);
        let _g2 = ScopedGuestReadable::new(ps_sub_cbv_live.as_ptr() as u64, 256);
        let _g3 = ScopedGuestReadable::new(ps_sub_srt.as_ptr() as u64, 64);

        let mut vs_ud = [0u32; GFX_USER_DATA_REG_COUNT];
        vs_ud[0..4].copy_from_slice(&make_vsharp(vs_cbv0_live.as_ptr() as u64, 16, 4, 74));
        let mut ps_ud = [0u32; GFX_USER_DATA_REG_COUNT];
        ps_ud[12..16].copy_from_slice(&make_vsharp(ps_inline_live.as_ptr() as u64, 16, 16, 74));
        let sub_ptr = ps_sub_srt.as_ptr() as u64;
        ps_ud[28] = sub_ptr as u32;
        ps_ud[29] = (sub_ptr >> 32) as u32;

        let mut tracker = Pm4Tracker::default();
        let mut vs_vsharps = [None; 4];
        vs_vsharps[0] = Rdna2BufferDesc::decode([vs_ud[0], vs_ud[1], vs_ud[2], vs_ud[3]]);
        tracker.capture_draw_snapshot(1, 0, &ps_ud, None, &vs_vsharps, &vs_ud, &ps_ud, 0, false, 0, 0);

        // Sobrescribir la RAM viva como hace el ring buffer efimero del motor.
        vs_cbv0_live.fill(0);
        ps_inline_live.fill(0);
        ps_sub_cbv_live.fill(0);

        let mut srt_out = vec![0u8; 256];
        let mut pv_out = vec![0u8; 256];
        let mut vs0 = vec![0u8; 256];
        let mut vs1 = vec![0u8; 16];
        let mut vs2 = vec![0u8; 16];
        let mut vs3 = vec![0u8; 16];
        let mut idx_out = vec![0u8; 16];
        let mut extra_out = vec![0u8; PM4_DRAW_EXTRA_SNAP_MAX_BYTES];
        let mut vs_slices: [&mut [u8]; 4] = [&mut vs0, &mut vs1, &mut vs2, &mut vs3];
        let (_, _, vs_lens, _, extra_len) = tracker
            .copy_draw_snapshot_all(1, &mut srt_out, &mut pv_out, &mut vs_slices, &mut idx_out, &mut extra_out)
            .expect("snap draw 1");
        assert_eq!(vs_lens[0], 64);
        assert!(extra_len > 0);

        let mut smem = vec![0u8; 8192];
        assert!(fill_vs_smem_regions(
            &vs_ud,
            0,
            &[8, -1, -1, -1],
            &[-1, -1],
            &[&vs0[..vs_lens[0]], &[], &[], &[]],
            &[],
            &mut smem,
        ));
        assert_eq!(u32::from_le_bytes(smem[512 * 4..512 * 4 + 4].try_into().unwrap()), 0x3F80_0000);

        let mut dws = [-1i32; MAX_INDIRECT_SMEM_SLOTS];
        let mut offs = [0i32; MAX_INDIRECT_SMEM_SLOTS];
        dws[0] = -13; // ps_ud[12..15]
        offs[0] = 204;
        dws[1] = (28 << 16) | 4; // sub-SRT ps_ud[28..29] + 16 B
        offs[1] = 32;
        assert!(fill_indirect_smem_table_from_snapshot(
            &[],
            Some(&ps_ud),
            &extra_out[..extra_len],
            &dws,
            &offs,
            &mut smem,
        ));
        assert_eq!(u32::from_le_bytes(smem[256 * 4..256 * 4 + 4].try_into().unwrap()), 0x4120_0000);
        assert_eq!(u32::from_le_bytes(smem[(256 + 16) * 4..(256 + 16) * 4 + 4].try_into().unwrap()), 0x42C8_0000);

        // 2) decode_user_data_resources debe rechazar exactamente 0x80_0000_0000.
        let mut bad_ud = [0u32; 8];
        bad_ud[0] = 0x0000_0000;
        bad_ud[1] = 0x0000_0080;
        let decoded = decode_user_data_resources(&bad_ud);
        assert_eq!(decoded.primary_srt_ptr, 0);

        // 3) Layout ps=0x8001a49a00: ps_ud[24..27]=V# inline, ps_ud[28..29]=sub_ptr,
        //    ps_ud[30]=basura sticky != 0, ps_ud[31]=0. sub_ptr debe tener precedencia
        //    sobre un falso V# inline en [28..31] y preservar (28<<16)|0 y (28<<16)|4.
        let mut cbv_sub0 = [0u32; 64];
        cbv_sub0[49] = 0x3F80_0000; // offset 196
        let mut cbv_sub4 = [0u32; 64];
        cbv_sub4[0] = 0x4040_0000; // offset 0
        let mut cbv_inl24 = [0u32; 64];
        cbv_inl24[51] = 0x4080_0000; // offset 204
        let mut sub_srt_9a = [0u32; 16];
        sub_srt_9a[0..4].copy_from_slice(&make_vsharp(cbv_sub0.as_ptr() as u64, 16, 16, 74));
        sub_srt_9a[4..8].copy_from_slice(&make_vsharp(cbv_sub4.as_ptr() as u64, 16, 16, 74));
        let _g4 = ScopedGuestReadable::new(cbv_sub0.as_ptr() as u64, 256);
        let _g5 = ScopedGuestReadable::new(cbv_sub4.as_ptr() as u64, 256);
        let _g6 = ScopedGuestReadable::new(cbv_inl24.as_ptr() as u64, 256);
        let _g7 = ScopedGuestReadable::new(sub_srt_9a.as_ptr() as u64, 64);

        let mut ps_ud_9a = [0u32; GFX_USER_DATA_REG_COUNT];
        ps_ud_9a[24..28].copy_from_slice(&make_vsharp(cbv_inl24.as_ptr() as u64, 16, 16, 74));
        let sp9a = sub_srt_9a.as_ptr() as u64;
        ps_ud_9a[28] = sp9a as u32;
        ps_ud_9a[29] = (sp9a >> 32) as u32;
        ps_ud_9a[30] = 0x0000_0010; // sticky != 0 que antes disparaba falso V# inline en u=28
        ps_ud_9a[31] = 0x0000_0000;

        tracker.capture_draw_snapshot(2, 0, &ps_ud_9a, None, &[None; 4], &[0u32; GFX_USER_DATA_REG_COUNT], &ps_ud_9a, 0, false, 0, 0);
        cbv_sub0.fill(0);
        cbv_sub4.fill(0);
        cbv_inl24.fill(0);
        sub_srt_9a.fill(0);

        let mut vs_slices2: [&mut [u8]; 4] = [&mut vs0, &mut vs1, &mut vs2, &mut vs3];
        let (_, _, _, _, extra_len2) = tracker
            .copy_draw_snapshot_all(2, &mut srt_out, &mut pv_out, &mut vs_slices2, &mut idx_out, &mut extra_out)
            .expect("snap draw 2");
        let mut dws2 = [-1i32; MAX_INDIRECT_SMEM_SLOTS];
        let mut offs2 = [0i32; MAX_INDIRECT_SMEM_SLOTS];
        dws2[0] = (28 << 16) | 4;
        offs2[0] = 0;
        dws2[1] = -25;
        offs2[1] = 204;
        dws2[2] = 28 << 16;
        offs2[2] = 196;
        assert!(fill_indirect_smem_table_from_snapshot(
            &[],
            Some(&ps_ud_9a),
            &extra_out[..extra_len2],
            &dws2,
            &offs2,
            &mut smem,
        ));
        assert_eq!(u32::from_le_bytes(smem[256 * 4..256 * 4 + 4].try_into().unwrap()), 0x4040_0000);
        assert_eq!(u32::from_le_bytes(smem[(256 + 16) * 4..(256 + 16) * 4 + 4].try_into().unwrap()), 0x4080_0000);
        assert_eq!(u32::from_le_bytes(smem[(256 + 32) * 4..(256 + 32) * 4 + 4].try_into().unwrap()), 0x3F80_0000);
    }

    #[test]
    fn fase28_draw_indirect_0x24_0x25_null_ps_and_dma_mem_copy() {
        let mut tr = Pm4Tracker::default();
        let mut ind_mem = [0u32; 16];
        // Args 0x24 en offset 0: vertexCount=48, instanceCount=2, firstVertex=0, firstInstance=0.
        ind_mem[0..4].copy_from_slice(&[48, 2, 0, 0]);
        // Args 0x25 en offset 32 (dw 8): indexCount=12000, instanceCount=1, firstIndex=20000, vtxOff=0, firstInst=0.
        ind_mem[8..13].copy_from_slice(&[12000, 1, 20000, 0, 0]);
        let ind_base = ind_mem.as_ptr() as u64;
        let idx_buf = vec![0u16; 40000];
        let idx_base = idx_buf.as_ptr() as u64;
        let dma_src = vec![0xA5u8; 64];
        let dma_dst = vec![0u8; 64];
        let _g1 = ScopedGuestReadable::new(ind_base, ind_mem.len() * 4);
        let _g2 = ScopedGuestReadable::new(idx_base, idx_buf.len() * 2);
        let _g3 = ScopedGuestReadable::new(dma_src.as_ptr() as u64, dma_src.len());
        let _g4 = ScopedGuestReadable::new(dma_dst.as_ptr() as u64, dma_dst.len());

        let mut pkt: Vec<u32> = Vec::new();
        // SET_BASE (0x79) base_index=1 (draw/dispatch indirect base)
        pkt.push((3u32 << 30) | (2u32 << 16) | ((IT_SET_BASE as u32) << 8));
        pkt.push(1);
        pkt.push((ind_base & 0xFFFF_FFFF) as u32);
        pkt.push((ind_base >> 32) as u32);
        // SET_SH_REG: VS_PGM=0x8000100000, PS_PGM=0 (Null-PS Z-only)
        pkt.push((3u32 << 30) | (2u32 << 16) | ((IT_SET_SH_REG as u32) << 8));
        pkt.push(REG_SPI_SHADER_PGM_LO_VS - PM4_SH_REG_BASE);
        pkt.push((0x0000_0080_0010_0000u64 >> 8) as u32);
        pkt.push((0x0000_0080_0010_0000u64 >> 40) as u32);
        pkt.push((3u32 << 30) | (2u32 << 16) | ((IT_SET_SH_REG as u32) << 8));
        pkt.push(REG_SPI_SHADER_PGM_LO_PS - PM4_SH_REG_BASE);
        pkt.push(0);
        pkt.push(0);
        // SET_CONTEXT_REG: DB_DEPTH_SIZE_XY_OBERON (3840x2160), DB_Z_INFO, DB_Z_WRITE_BASE, DB_DEPTH_CONTROL
        let push_ctx = |v: &mut Vec<u32>, reg: u32, vals: &[u32]| {
            v.push((3u32 << 30) | ((vals.len() as u32) << 16) | ((IT_SET_CONTEXT_REG as u32) << 8));
            v.push(reg - PM4_CONTEXT_REG_BASE);
            v.extend_from_slice(vals);
        };
        push_ctx(&mut pkt, REG_DB_DEPTH_SIZE_XY_OBERON, &[((2159u32) << 16) | 3839u32]);
        push_ctx(&mut pkt, REG_DB_Z_INFO, &[0xA000_0183]);
        push_ctx(&mut pkt, REG_DB_Z_WRITE_BASE, &[(0x50_0287_0000u64 >> 8) as u32]);
        push_ctx(&mut pkt, REG_DB_DEPTH_CONTROL, &[0x0000_0066]); // Z_EN | Z_WRITE | ZFUNC=GEQUAL(6)
        // DRAW_INDIRECT (0x24) data_offset=0
        pkt.push((3u32 << 30) | (3u32 << 16) | ((IT_DRAW_INDIRECT as u32) << 8));
        pkt.extend_from_slice(&[0, 0, 0, 0]);
        // INDEX_BASE (0x26) + INDEX_BUFFER_SIZE (0x13) = 40000 + DRAW_INDEX_INDIRECT (0x25) data_offset=32
        pkt.push((3u32 << 30) | (1u32 << 16) | ((IT_INDEX_BASE as u32) << 8));
        pkt.push((idx_base & 0xFFFF_FFFF) as u32);
        pkt.push((idx_base >> 32) as u32);
        pkt.push((3u32 << 30) | (0u32 << 16) | ((IT_INDEX_BUFFER_SIZE as u32) << 8));
        pkt.push(40000);
        pkt.push((3u32 << 30) | (3u32 << 16) | ((IT_DRAW_INDEX_INDIRECT as u32) << 8));
        pkt.extend_from_slice(&[32, 0, 0, 0]);
        // DMA_DATA (0x50) Mem -> Mem (64 B)
        let src_va = dma_src.as_ptr() as u64;
        let dst_va = dma_dst.as_ptr() as u64;
        pkt.push((3u32 << 30) | (5u32 << 16) | ((IT_DMA_DATA as u32) << 8));
        pkt.push(0); // src_sel=0 (MEM), dst_sel=0 (MEM)
        pkt.push(src_va as u32);
        pkt.push((src_va >> 32) as u32);
        pkt.push(dst_va as u32);
        pkt.push((dst_va >> 32) as u32);
        pkt.push(64);

        let _ = tr.process_words(&pkt, false, 0, &|_| false);
        assert_eq!(tr.recent_draws.len(), 2);
        let d24 = tr.recent_draws[0];
        assert_eq!(d24.opcode, IT_DRAW_INDIRECT);
        assert!(d24.is_indirect && !d24.is_indexed);
        assert_eq!(d24.indirect_addr, ind_base);
        assert_eq!(d24.indirect_args[0], 48);
        assert_eq!(d24.ps_pgm, 0);
        assert_eq!(d24.db_z_write_base, 0x50_0287_0000u64);
        assert_eq!((d24.db_width, d24.db_height), (3840, 2160));
        assert_eq!(d24.db_depth_control & 0x76, 0x66);

        let d25 = tr.recent_draws[1];
        assert_eq!(d25.opcode, IT_DRAW_INDEX_INDIRECT);
        assert!(d25.is_indirect && d25.is_indexed);
        assert_eq!(d25.indirect_addr, ind_base + 32);
        assert_eq!(d25.indirect_args[0], 12000);
        assert_eq!(d25.indirect_args[2], 20000);
        assert_eq!(d25.index_base, idx_base);
        assert_eq!(d25.index_buffer_size, 40000);

        assert_eq!(dma_dst, dma_src);
        let copy_op = tr
            .recent_gds_ops
            .iter()
            .find(|op| op.kind == PM4_GDS_OP_MEM_COPY)
            .expect("DMA_DATA MEM->MEM debe encolar PM4_GDS_OP_MEM_COPY");
        assert_eq!(copy_op.src_mem_va, src_va);
        assert_eq!(copy_op.mem_va, dst_va);
        assert_eq!(copy_op.size_bytes, 64);
    }

    #[test]
    fn fase28_detile_bcn_blocks_bc6h_and_bc7_mip0() {
        // 1) BC7 (0xB5) 256x256 (64x64 bloques 4x4 de 16 B) sw_mode=5 (Standard4KB) con max_mip=8.
        //    bloques_w=64, block_w=16 (4x4 tiles de 16x16 bloques = 4 KiB/tile).
        //    mip1=32x32 blks (4 tiles) + mip2=16x16 blks (1 tile) + tail (1 tile) = 6 tiles = 0x6000 B.
        let w = 256u32;
        let h = 256u32;
        let bw = w / 4;
        let bh = h / 4;
        let expected_mip0_off = 6usize * 4096;
        let mip0_bytes = (bw * bh * 16) as usize;
        let mut back = vec![0xEEu8; expected_mip0_off + mip0_bytes + 4096];
        let (addr, off0) = aligned_offset(back.as_ptr() as usize, 4096);
        let geom = PsDetileGeom::new(addr as u64, bw, bh, 16, 5).expect("geom BC7 64x64 blk sw=5");
        assert_eq!((geom.block_w, geom.block_h, geom.block_bytes), (16, 16, 4096));
        for by in 0..bh {
            for bx in 0..bw {
                let p = off0 + expected_mip0_off + geom.tiled_offset(bx, by);
                for k in 0..16usize {
                    back[p + k] = ((bx.wrapping_mul(5) ^ by.wrapping_mul(17) ^ (k as u32 * 3)) & 0xFF) as u8;
                }
            }
        }
        let _g = ScopedGuestReadable::new(back.as_ptr() as u64, back.len());
        let dw_bc7 = [
            (((addr as u64) >> 8) & 0xFFFF_FFFF) as u32,
            ((((addr as u64) >> 40) & 0xFF) as u32) | (0xB5u32 << 20) | (((w - 1) & 0x3) << 30),
            (((w - 1) >> 2) & 0x0FFF) | (((h - 1) & 0x3FFF) << 14),
            (9u32 << 28) | (5u32 << 20) | (8u32 << 16) | 0x0FAC,
            0,
            0x80, // max_mip = 8
            0,
            0,
        ];
        let desc_bc7 = Rdna2ImageDesc::decode(dw_bc7).expect("T# BC7 valido");
        assert_eq!(desc_bc7.mip0_byte_offset(&geom), expected_mip0_off as u64);
        let mut out_bc7 = vec![0u8; mip0_bytes];
        let info_bc7 = desc_bc7.detile_bcn_blocks(&mut out_bc7).expect("detile BC7 ok");
        assert_eq!((info_bc7.width, info_bc7.height, info_bc7.blocks_w, info_bc7.blocks_h), (256, 256, 64, 64));
        assert_eq!((info_bc7.format, info_bc7.block_bytes, info_bc7.dst_sel), (0xB5, 16, 0x0FAC));
        assert!(info_bc7.has_nonzero_blocks);
        for by in 0..bh {
            for bx in 0..bw {
                let d = ((by * bw + bx) * 16) as usize;
                for k in 0..16usize {
                    let exp = ((bx.wrapping_mul(5) ^ by.wrapping_mul(17) ^ (k as u32 * 3)) & 0xFF) as u8;
                    assert_eq!(out_bc7[d + k], exp, "mismatch BC7 bloque ({bx},{by}) byte {k}");
                }
            }
        }

        // 2) BC6H UF16 (0xB3) y SF16 (0xB4) 16x16 lineal (4x4 bloques de 16 B), preservando bits exactos.
        for &fmt in &[0xB3u32, 0xB4u32] {
            let mut b6 = vec![0u8; 4096];
            let (a6, o6) = aligned_offset(b6.as_ptr() as usize, 256);
            let g6 = PsDetileGeom::new(a6 as u64, 4, 4, 16, 0).expect("geom BC6H lineal");
            for by in 0..4u32 {
                for bx in 0..4u32 {
                    let p = o6 + g6.tiled_offset(bx, by);
                    for k in 0..16usize {
                        b6[p + k] = ((fmt ^ (bx * 11) ^ (by * 23) ^ (k as u32)) & 0xFF) as u8;
                    }
                }
            }
            let _g6 = ScopedGuestReadable::new(b6.as_ptr() as u64, b6.len());
            let dw6 = [
                (((a6 as u64) >> 8) & 0xFFFF_FFFF) as u32,
                ((((a6 as u64) >> 40) & 0xFF) as u32) | (fmt << 20) | ((15u32 & 0x3) << 30),
                ((15u32 >> 2) & 0x0FFF) | ((15u32 & 0x3FFF) << 14),
                (9u32 << 28) | 0x0FAC,
                0,
                0,
                0,
                0,
            ];
            let d6 = Rdna2ImageDesc::decode(dw6).expect("T# BC6H valido");
            let mut out6 = vec![0u8; 4 * 4 * 16];
            let i6 = d6.detile_bcn_blocks(&mut out6).expect("detile BC6H ok");
            assert_eq!(i6.format, fmt as u16);
            assert_eq!(i6.block_bytes, 16);
            assert!(i6.has_nonzero_blocks);
            for by in 0..4u32 {
                for bx in 0..4u32 {
                    let d = ((by * 4 + bx) * 16) as usize;
                    for k in 0..16usize {
                        let exp = ((fmt ^ (bx * 11) ^ (by * 23) ^ (k as u32)) & 0xFF) as u8;
                        assert_eq!(out6[d + k], exp);
                    }
                }
            }
        }
    }

    #[test]
    fn fase29_vs_cbv_unaligned_snapshot_and_ssbo_hint_filter() {
        // 1) CBV VS en s10/s14 (ud_idx=2/6 tras puntero SRT en s8:s9): captura y lectura desde snapshot.
        let mut cbv0_live = [0x4120_0000u32; 16]; // 10.0f
        let mut cbv1_live = [0x4248_0000u32; 16]; // 50.0f
        let srt_dummy = [0u32; 16];
        let _g0 = ScopedGuestReadable::new(cbv0_live.as_ptr() as u64, 64);
        let _g1 = ScopedGuestReadable::new(cbv1_live.as_ptr() as u64, 64);
        let _g2 = ScopedGuestReadable::new(srt_dummy.as_ptr() as u64, 64);
        let mut vs_ud = [0u32; GFX_USER_DATA_REG_COUNT];
        let srt_ptr = srt_dummy.as_ptr() as u64;
        vs_ud[0] = srt_ptr as u32;
        vs_ud[1] = (srt_ptr >> 32) as u32;
        let make_vsharp = |base: u64, num_records: u32, stride: u32, format: u8| -> [u32; 4] {
            [
                base as u32,
                (((base >> 32) as u32) & 0xFFFF) | ((stride & 0x3FFF) << 16),
                num_records,
                ((u32::from(format) & 0x7F) << 12) | 0x0FAC,
            ]
        };
        vs_ud[2..6].copy_from_slice(&make_vsharp(cbv0_live.as_ptr() as u64, 16, 4, 74));
        vs_ud[6..10].copy_from_slice(&make_vsharp(cbv1_live.as_ptr() as u64, 16, 4, 74));
        let mut vs_ud_vsharps = [None; 4];
        for slot in 0..4 {
            vs_ud_vsharps[slot] = select_vs_ud_vsharp_slot(&vs_ud, srt_ptr, slot).map(|(_, b)| b);
        }
        assert!(vs_ud_vsharps[0].is_some() && vs_ud_vsharps[1].is_some());
        let mut tr = Pm4Tracker::default();
        let ps_ud = [0u32; GFX_USER_DATA_REG_COUNT];
        tr.capture_draw_snapshot(1, 0, &ps_ud, None, &vs_ud_vsharps, &vs_ud, &ps_ud, srt_ptr, false, 0, 0);
        // Destruir la RAM viva despues del submit: fill_vs_smem_regions debe leer el snapshot.
        cbv0_live.fill(0);
        cbv1_live.fill(0);
        let mut srt_out = vec![0u8; PM4_SRT_SNAP_MAX_BYTES];
        let mut pv_out = vec![0u8; PM4_VSHARP_SNAP_MAX_BYTES];
        let mut vs0 = vec![0u8; PM4_VSHARP_SNAP_MAX_BYTES];
        let mut vs1 = vec![0u8; PM4_VSHARP_SNAP_MAX_BYTES];
        let mut vs2 = vec![0u8; PM4_VSHARP_SNAP_MAX_BYTES];
        let mut vs3 = vec![0u8; PM4_VSHARP_SNAP_MAX_BYTES];
        let mut vs_slices: [&mut [u8]; 4] = [&mut vs0, &mut vs1, &mut vs2, &mut vs3];
        let mut idx_out = vec![0u8; PM4_INDEX_SNAP_MAX_BYTES];
        let mut extra_out = vec![0u8; PM4_DRAW_EXTRA_SNAP_MAX_BYTES];
        let (_, _, vs_lens, _, _) = tr
            .copy_draw_snapshot_all(1, &mut srt_out, &mut pv_out, &mut vs_slices, &mut idx_out, &mut extra_out)
            .expect("snapshot draw 1");
        assert_eq!(vs_lens[0], 64);
        assert_eq!(vs_lens[1], 64);
        let snaps: [&[u8]; 4] = [&vs0[..vs_lens[0]], &vs1[..vs_lens[1]], &[], &[]];
        let mut smem = vec![0u8; 7168];
        assert!(fill_vs_smem_regions(&vs_ud, srt_ptr, &[10, 14, -1, -1], &[-1, -1], &snaps, &[], &mut smem));
        assert_eq!(u32::from_le_bytes(smem[2048..2052].try_into().unwrap()), 0x4120_0000);
        assert_eq!(u32::from_le_bytes(smem[3072..3076].try_into().unwrap()), 0x4248_0000);

        // 2) Filtrado `gpu_ssbo_page_hints` (4 KiB): ignora vecinos fuera de 4 KiB y deja pasar paginas Compute.
        tr.gpu_ssbo_hints_active = true;
        tr.register_gpu_ssbo_hint_range(0x50_0100_0000, 4096);
        assert!(tr.is_gpu_ssbo_hint(0x50_0100_0100));
        assert!(!tr.is_gpu_ssbo_hint(0x50_0100_2000));
        assert!(!tr.is_gpu_ssbo_hint(0x50_0900_0000));

        // 3) Coalescing de MEM_WRITE adyacentes y MEM_FILL consecutivos sin draw/dispatch intermedio.
        let mut w1 = Pm4GdsOp {
            kind: PM4_GDS_OP_MEM_WRITE,
            mem_va: 0x50_0100_0000,
            size_bytes: 4,
            inline_len: 4,
            ..Pm4GdsOp::default()
        };
        w1.inline_data[0..4].copy_from_slice(&0x1122_3344u32.to_le_bytes());
        let mut w2 = Pm4GdsOp {
            kind: PM4_GDS_OP_MEM_WRITE,
            mem_va: 0x50_0100_0004,
            size_bytes: 4,
            inline_len: 4,
            ..Pm4GdsOp::default()
        };
        w2.inline_data[0..4].copy_from_slice(&0x5566_7788u32.to_le_bytes());
        tr.push_gds_op(w1);
        tr.push_gds_op(w2);
        assert_eq!(tr.recent_gds_ops.len(), 1);
        assert_eq!(tr.recent_gds_ops[0].inline_len, 8);
        assert_eq!(&tr.recent_gds_ops[0].inline_data[4..8], &0x5566_7788u32.to_le_bytes());

        tr.push_gds_op(Pm4GdsOp {
            kind: PM4_GDS_OP_MEM_FILL,
            mem_va: 0x50_0100_0100,
            size_bytes: 16,
            fill_value: 0,
            ..Pm4GdsOp::default()
        });
        tr.push_gds_op(Pm4GdsOp {
            kind: PM4_GDS_OP_MEM_FILL,
            mem_va: 0x50_0100_0110,
            size_bytes: 16,
            fill_value: 0,
            ..Pm4GdsOp::default()
        });
        assert_eq!(tr.recent_gds_ops.len(), 2);
        assert_eq!(tr.recent_gds_ops[1].size_bytes, 32);

        // 4) Fase 30: `COPY_DATA` hacia una pagina con hint emite `PM4_GDS_OP_MEM_WRITE`.
        let mut dst_mem: [u32; 4] = [0; 4];
        let dst_va = dst_mem.as_mut_ptr() as u64;
        let _g_dst = ScopedGuestReadable::new(dst_va, 16);
        tr.register_gpu_ssbo_hint_range(dst_va, 16);
        let gds_before = tr.recent_gds_ops.len();
        let copy_flags = (2u32 << 8) | 4u32; // dst_sel=2 (mem), src_sel=4 (imm 32-bit)
        let copy_payload = [copy_flags, 0x1234_5678, 0, dst_va as u32, (dst_va >> 32) as u32];
        tr.apply_copy_data(&copy_payload);
        assert_eq!(dst_mem[0], 0x1234_5678);
        assert_eq!(tr.recent_gds_ops.len(), gds_before + 1);
        assert_eq!(tr.recent_gds_ops.back().unwrap().kind, PM4_GDS_OP_MEM_WRITE);
        assert_eq!(tr.recent_gds_ops.back().unwrap().mem_va, dst_va);
    }

    #[test]
    fn phase31_decode_3d_thick_sw4kb_identity_lut_and_indirect_hints() {
        // 1) LUT 3D 32x32x32 RGBA8 (`format=0x38`, `sw_mode=5` SW_4KB_S y `sw_mode=21` SW_4KB_S_X):
        //    empaqueta cada voxel (x,y,z) con `PS_SWIZZLE_EQUATIONS` (0x105/0x115) y verifica
        //    que `decode_3d_to_rgba16f` recupera la LUT identidad sin transposicion de ejes.
        const W: u32 = 32;
        const H: u32 = 32;
        const D: u32 = 32;
        const BLK_W: u32 = 8;
        const BLK_H: u32 = 16;
        const BLK_D: u32 = 8;
        const BLKS_X: u32 = W / BLK_W;
        const BLKS_Y: u32 = H / BLK_H;
        const TOTAL_BYTES: usize = (W * H * D * 4) as usize;

        for &(sw_mode, eq_key, xor_bits) in &[(5u8, 0x105u32, 0u32), (21u8, 0x115u32, 0x300u32)] {
            let eq = *find_ps_swizzle_equation(eq_key, 4).expect("ecuacion 3D thick bpp=4");
            // Alinear el respaldo a 4096 B para poder aplicar `pipe_bank_xor` exacto en `base_addr`.
            let mut backing = vec![0u8; TOTAL_BYTES + 4096];
            let raw_ptr = backing.as_mut_ptr() as usize;
            let aligned_off = (4096 - (raw_ptr & 0xfff)) & 0xfff;
            let slice = &mut backing[aligned_off..aligned_off + TOTAL_BYTES];
            for z in 0..D {
                for y in 0..H {
                    for x in 0..W {
                        let bx = x / BLK_W;
                        let by = y / BLK_H;
                        let bz = z / BLK_D;
                        let block_idx = (bz * BLKS_Y + by) * BLKS_X + bx;
                        let inside = (ps_equation_offset(&eq, x, y, z) ^ xor_bits) & 0xfff;
                        let off = (block_idx as usize) * 4096 + (inside as usize);
                        slice[off] = (x * 8) as u8;
                        slice[off + 1] = (y * 8) as u8;
                        slice[off + 2] = (z * 8) as u8;
                        slice[off + 3] = 255;
                    }
                }
            }
            let norm_va = slice.as_ptr() as u64;
            let _guard = ScopedGuestReadable::new(norm_va, TOTAL_BYTES);
            let base_va = norm_va + u64::from(xor_bits);
            let desc = Rdna2ImageDesc {
                base_addr: base_va,
                width: W,
                height: H,
                depth: D,
                format: 0x38,
                img_type: 10,
                sw_mode,
                base_level: 0,
                last_level: 0,
                raw: [0, 0, 0, 0x0FAC, 0, 0, 0, 0],
            };
            let mut out = vec![0u16; (W * H * D * 4) as usize];
            let info = desc.decode_3d_to_rgba16f(&mut out).expect("decode_3d_to_rgba16f ok");
            assert!(info.has_nonzero_pixels);
            let f16_approx = |bits: u16| -> f32 {
                let exp = ((bits >> 10) & 0x1F) as i32;
                let frac = (bits & 0x03FF) as u32;
                if exp == 0 { 0.0 } else { (1.0 + frac as f32 / 1024.0) * 2.0f32.powi(exp - 15) }
            };
            for &(tx, ty, tz) in &[(0u32, 0, 0), (31, 0, 0), (0, 31, 0), (0, 0, 31), (13, 21, 7), (31, 31, 31)] {
                let idx = (((tz * H + ty) * W + tx) * 4) as usize;
                let r = f16_approx(out[idx]);
                let g = f16_approx(out[idx + 1]);
                let b = f16_approx(out[idx + 2]);
                let a = f16_approx(out[idx + 3]);
                assert!((r - (tx * 8) as f32 / 255.0).abs() < 0.01, "sw={sw_mode} R mismatch at ({tx},{ty},{tz}): {r}");
                assert!((g - (ty * 8) as f32 / 255.0).abs() < 0.01, "sw={sw_mode} G mismatch at ({tx},{ty},{tz}): {g}");
                assert!((b - (tz * 8) as f32 / 255.0).abs() < 0.01, "sw={sw_mode} B mismatch at ({tx},{ty},{tz}): {b}");
                assert!((a - 1.0).abs() < 0.01, "sw={sw_mode} A mismatch at ({tx},{ty},{tz}): {a}");
            }
        }

        // 2) `indirect_page_hints` permanece operativo incluso cuando `gpu_ssbo_page_hints` satura 32768.
        let mut tr = Pm4Tracker::default();
        tr.gpu_ssbo_hints_active = true;
        for i in 0..32768u64 {
            tr.gpu_ssbo_page_hints.insert(0x5000_0000 + i);
        }
        tr.register_indirect_hint_range(0x50_0085_0000, 65536);
        assert!(tr.is_gpu_ssbo_hint(0x50_0085_0000));
        assert!(tr.is_gpu_ssbo_hint(0x50_0085_d540));
        assert!(tr.is_gpu_ssbo_hint(0x50_0085_f000));
        assert!(!tr.is_gpu_ssbo_hint(0x50_0086_0000));

        // 3) `IT_WRITE_DATA` de 128 B sobre `indirect_page_hints` se encola en 1 sola op (<= 256 B) con flag indirecto.
        let mut ind_buf = [0u32; 32];
        let dst_va = ind_buf.as_mut_ptr() as u64;
        let _ind_guard = ScopedGuestReadable::new(dst_va, 128);
        tr.register_indirect_hint_range(dst_va, 128);
        let mut wd_payload = Vec::with_capacity(3 + 32);
        wd_payload.push(5u32 << 8); // dst_sel = 5 (memory_sync)
        wd_payload.push((dst_va & 0xFFFF_FFFF) as u32);
        wd_payload.push((dst_va >> 32) as u32);
        for i in 0..32u32 {
            wd_payload.push(0x1000 + i);
        }
        let before_ops = tr.recent_gds_ops.len();
        tr.apply_write_data(&wd_payload);
        assert_eq!(tr.recent_gds_ops.len(), before_ops + 1);
        assert_eq!(tr.recent_gds_ops[before_ops].kind, PM4_GDS_OP_MEM_WRITE);
        assert_eq!(tr.recent_gds_ops[before_ops].flags, PM4_GDS_OP_FLAG_INDIRECT_HINT);
        assert_eq!(tr.recent_gds_ops[before_ops].mem_va, dst_va);
        assert_eq!(tr.recent_gds_ops[before_ops].inline_len, 128);
        assert_eq!(ind_buf[0], 0x1000);
        assert_eq!(ind_buf[31], 0x101F);
    }

    #[test]
    fn fase32_db_clear_tracking_reg_dma_cs_htile_and_indirect_64k() {
        let set_ctx = |reg: u32, val: u32| -> [u32; 3] {
            [pm4_type3(IT_SET_CONTEXT_REG, 2), reg - PM4_CONTEXT_REG_BASE, val]
        };
        let mut tr = Pm4Tracker::default();
        let depth_va: u64 = 0x50_0287_0000;
        let htile_va: u64 = 0x50_050c_0000;

        // 1) Primer draw registra DepthVA <-> HTILE y consume DB_RENDER_CONTROL (bits 0..1).
        let mut dcb = Vec::new();
        dcb.extend_from_slice(&[
            pm4_type3(IT_SET_SH_REG, 3),
            REG_SPI_SHADER_PGM_LO_VS - PM4_SH_REG_BASE,
            0x0001_0000,
            0x0000_0008,
        ]);
        dcb.extend_from_slice(&set_ctx(REG_DB_Z_INFO, 0xA000_0183));
        dcb.extend_from_slice(&set_ctx(REG_DB_Z_READ_BASE, (depth_va >> 8) as u32));
        dcb.extend_from_slice(&set_ctx(REG_DB_Z_WRITE_BASE, (depth_va >> 8) as u32));
        dcb.extend_from_slice(&set_ctx(REG_DB_HTILE_DATA_BASE, (htile_va >> 8) as u32));
        dcb.extend_from_slice(&set_ctx(REG_DB_DEPTH_CONTROL, 0x6));
        dcb.extend_from_slice(&set_ctx(REG_DB_RENDER_CONTROL, 0x3));
        dcb.extend_from_slice(&[pm4_type3(IT_DRAW_INDEX_AUTO, 2), 3, 0]);
        let _ = tr.process_words(&dcb, false, 0, &|_| false);
        assert_eq!(tr.recent_draws.back().unwrap().db_clear_mask, 0x3);
        assert_eq!(tr.db_clear_hits[0], 1);
        assert_eq!(tr.known_htile_to_depth.get(&htile_va), Some(&depth_va));

        // 2) Limpiar DB_RENDER_CONTROL y verificar que un DMA_DATA fill >= 16 KiB sobre HTILE marca clear D+S.
        let mut htile_mem = vec![0u32; 4096]; // 16384 B
        let htile_real = htile_mem.as_mut_ptr() as u64;
        let _hguard = ScopedGuestReadable::new(htile_real, 16384);
        tr.known_htile_to_depth.insert(htile_real, depth_va);
        let mut dcb2 = Vec::new();
        dcb2.extend_from_slice(&set_ctx(REG_DB_RENDER_CONTROL, 0x0));
        // DMA_DATA fill (src_sel=2 -> header bit 30, dst_sel=0 -> mem, byte_count=16384)
        dcb2.extend_from_slice(&[
            pm4_type3(IT_DMA_DATA, 6),
            2u32 << 29,
            0xFFFF_FC0F,
            0,
            (htile_real & 0xFFFF_FFFF) as u32,
            (htile_real >> 32) as u32,
            16384,
        ]);
        dcb2.extend_from_slice(&[pm4_type3(IT_DRAW_INDEX_AUTO, 2), 3, 0]);
        let _ = tr.process_words(&dcb2, false, 0, &|_| false);
        assert_eq!(tr.recent_draws.back().unwrap().db_clear_mask, 0x3);
        assert_eq!(tr.db_clear_hits[1], 1);
        assert!(tr.pending_db_clear_flags.get(&depth_va).is_none());

        // 3) Compute clear sobre HTILE con tsharp_count == 0 (via par alineado en cs_ud) dispara clear,
        // mientras que un compute con T# (tipo C#5) NO debe dispararlo.
        let mut cs_dcb = Vec::new();
        // COMPUTE_USER_DATA_0..1 = htile_va (SH reg 0x2E40 -> offset 0x240)
        cs_dcb.extend_from_slice(&[
            pm4_type3(IT_SET_SH_REG, 3),
            REG_COMPUTE_USER_DATA_0 - PM4_SH_REG_BASE,
            (htile_va & 0xFFFF_FFFF) as u32,
            (htile_va >> 32) as u32,
        ]);
        cs_dcb.extend_from_slice(&[pm4_type3(IT_DISPATCH_DIRECT, 4), 16, 16, 1, 0]);
        cs_dcb.extend_from_slice(&[pm4_type3(IT_DRAW_INDEX_AUTO, 2), 3, 0]);
        let _ = tr.process_words(&cs_dcb, false, 0, &|_| false);
        assert_eq!(tr.recent_draws.back().unwrap().db_clear_mask, 0x3);
        assert_eq!(tr.db_clear_hits[2], 1);

        // 4) IT_SET_BASE (base_index=1) registra 32 KiB (cubre offset 17152 > 16384).
        let base_va: u64 = 0x20_0a3a_0000;
        let sb_pkt = [
            pm4_type3(IT_SET_BASE, 3),
            1,
            (base_va & 0xFFFF_FFFF) as u32,
            (base_va >> 32) as u32,
        ];
        let _ = tr.process_words(&sb_pkt, false, 0, &|_| false);
        assert!(tr.indirect_page_hints.contains(&((base_va + 17152) >> 12)));
        assert!(tr.indirect_page_hints.contains(&((base_va + 28672) >> 12)));
    }

    #[test]
    fn fase33_db_clear_cs_bufs_limit_and_undrained_preservation_and_pa_cl_z() {
        let set_ctx = |reg: u32, val: u32| -> [u32; 3] {
            [pm4_type3(IT_SET_CONTEXT_REG, 2), reg - PM4_CONTEXT_REG_BASE, val]
        };
        let mut tr = Pm4Tracker::default();
        let depth_va: u64 = 0x50_0287_0000;
        let htile_va: u64 = 0x50_050c_0000;

        // 1) PA_CL_VPORT_ZSCALE / ZOFFSET y PA_CL_CLIP_CNTL se capturan en Pm4DrawEvent.
        let mut dcb = Vec::new();
        dcb.extend_from_slice(&set_ctx(REG_DB_Z_INFO, 0xA000_0183));
        dcb.extend_from_slice(&set_ctx(REG_DB_Z_READ_BASE, (depth_va >> 8) as u32));
        dcb.extend_from_slice(&set_ctx(REG_DB_Z_WRITE_BASE, (depth_va >> 8) as u32));
        dcb.extend_from_slice(&set_ctx(REG_DB_HTILE_DATA_BASE, (htile_va >> 8) as u32));
        dcb.extend_from_slice(&set_ctx(REG_DB_DEPTH_CONTROL, 0x6));
        dcb.extend_from_slice(&set_ctx(REG_PA_CL_VPORT_ZSCALE, (-0.5f32).to_bits()));
        dcb.extend_from_slice(&set_ctx(REG_PA_CL_VPORT_ZOFFSET, 0.5f32.to_bits()));
        dcb.extend_from_slice(&set_ctx(REG_PA_CL_CLIP_CNTL, 0x0008_0000));
        dcb.extend_from_slice(&[pm4_type3(IT_DRAW_INDEX_AUTO, 2), 3, 0]);
        let _ = tr.process_words(&dcb, false, 0, &|_| false);
        let ev0 = tr.recent_draws.back().unwrap();
        assert!(ev0.has_vport_z);
        assert_eq!(ev0.vport_zscale, -0.5f32);
        assert_eq!(ev0.vport_zoffset, 0.5f32);
        assert_eq!(ev0.pa_clip_cntl, 0x0008_0000);

        // 2) Compute multi-buffer (>= 2 V# en SRT, ej. cs=0x8000417600 con 4 V#) NO dispara DBCLR_CS.
        struct ScopedGuestReserved {
            start: u64,
            len: usize,
        }
        impl ScopedGuestReserved {
            fn new(start: u64, len: usize) -> Self {
                crate::guest_heap::register_guest_reserved_range(start, len);
                Self { start, len }
            }
        }
        impl Drop for ScopedGuestReserved {
            fn drop(&mut self) {
                crate::guest_heap::unregister_guest_range(self.start, self.len);
            }
        }
        let _r_htile = ScopedGuestReserved::new(htile_va, 65536);
        let _r_extra = ScopedGuestReserved::new(0x50_0900_0000, 0x30_0000);
        let make_vsharp = |addr: u64, size: u32| -> [u32; 4] {
            [
                (addr & 0xFFFF_FFFF) as u32,
                (((addr >> 32) & 0xFFFF) as u32) | (4u32 << 16),
                size,
                0x0002_0000,
            ]
        };
        let mut srt_multi = [0u32; 64];
        srt_multi[0..4].copy_from_slice(&make_vsharp(htile_va, 65536));
        srt_multi[4..8].copy_from_slice(&make_vsharp(0x50_0900_0000, 65536));
        srt_multi[8..12].copy_from_slice(&make_vsharp(0x50_0910_0000, 65536));
        srt_multi[12..16].copy_from_slice(&make_vsharp(0x50_0920_0000, 65536));
        let srt_multi_va = srt_multi.as_ptr() as u64;
        let _g_multi = ScopedGuestReadable::new(srt_multi_va, std::mem::size_of_val(&srt_multi));
        let mut cs_multi = Vec::new();
        cs_multi.extend_from_slice(&[
            pm4_type3(IT_SET_SH_REG, 3),
            REG_COMPUTE_USER_DATA_0 - PM4_SH_REG_BASE,
            (srt_multi_va & 0xFFFF_FFFF) as u32,
            (srt_multi_va >> 32) as u32,
        ]);
        cs_multi.extend_from_slice(&[pm4_type3(IT_DISPATCH_DIRECT, 4), 2560, 1, 1, 0]);
        let _ = tr.process_words(&cs_multi, false, 0, &|_| false);
        assert_eq!(tr.recent_dispatches.back().unwrap().vsharp_count, 4);
        assert_eq!(tr.db_clear_hits[2], 0);
        assert!(tr.pending_db_clear_flags.get(&depth_va).is_none());

        // 3) Compute de 1 solo buffer V# sobre HTILE (ej. cs=0x167b64d8200) SI dispara DBCLR_CS.
        let mut srt_single = [0u32; 64];
        srt_single[0..4].copy_from_slice(&make_vsharp(htile_va, 65536));
        let srt_single_va = srt_single.as_ptr() as u64;
        let _g_single = ScopedGuestReadable::new(srt_single_va, std::mem::size_of_val(&srt_single));
        let mut cs_single = Vec::new();
        cs_single.extend_from_slice(&[
            pm4_type3(IT_SET_SH_REG, 3),
            REG_COMPUTE_USER_DATA_0 - PM4_SH_REG_BASE,
            (srt_single_va & 0xFFFF_FFFF) as u32,
            (srt_single_va >> 32) as u32,
        ]);
        cs_single.extend_from_slice(&[pm4_type3(IT_DISPATCH_DIRECT, 4), 16, 16, 1, 0]);
        let _ = tr.process_words(&cs_single, false, 0, &|_| false);
        assert_eq!(tr.recent_dispatches.back().unwrap().vsharp_count, 1);
        assert_eq!(tr.db_clear_hits[2], 1);
        assert_eq!(tr.pending_db_clear_flags.get(&depth_va), Some(&0x3));

        // 4) Si un draw sin drenar con `db_clear_mask != 0` es evictado de `recent_draws`, su clear
        // se preserva en el siguiente draw sin drenar de la misma VA (sin perder el clear por overflow).
        let mut tr2 = Pm4Tracker::default();
        tr2.last_drained_draw_seq = 0;
        tr2.recent_draws.push_back(Pm4DrawEvent {
            draw_seq: 1,
            op_seq: 1,
            db_z_write_base: depth_va,
            db_clear_mask: 0x3,
            ..Pm4DrawEvent::default()
        });
        for k in 2..=PM4_SNAPSHOT_POOL_LEN {
            // k=2 tiene dc=0x70 (zen=0, zwr=0): NO debe robar el db_clear_mask evictado.
            let dc = if k == 2 { 0x70 } else { 0x6 };
            tr2.recent_draws.push_back(Pm4DrawEvent {
                draw_seq: k as u64,
                op_seq: k as u64,
                vs_pgm: 0x8000_10000,
                db_z_info: 0xA000_0183,
                db_depth_control: dc,
                db_z_write_base: depth_va,
                db_clear_mask: 0,
                ..Pm4DrawEvent::default()
            });
        }
        tr2.draw_count = PM4_SNAPSHOT_POOL_LEN as u64;
        let mut dcb_over = Vec::new();
        dcb_over.extend_from_slice(&set_ctx(REG_DB_Z_INFO, 0xA000_0183));
        dcb_over.extend_from_slice(&set_ctx(REG_DB_Z_WRITE_BASE, (depth_va >> 8) as u32));
        dcb_over.extend_from_slice(&set_ctx(REG_DB_DEPTH_CONTROL, 0x6));
        dcb_over.extend_from_slice(&[pm4_type3(IT_DRAW_INDEX_AUTO, 2), 3, 0]);
        let _ = tr2.process_words(&dcb_over, false, 0, &|_| false);
        assert_eq!(tr2.undrained_draws_dropped, 1);
        assert_eq!(tr2.recent_draws.front().unwrap().draw_seq, 2);
        assert_eq!(tr2.recent_draws.front().unwrap().db_clear_mask, 0);
        assert_eq!(tr2.recent_draws.get(1).unwrap().draw_seq, 3);
        assert_eq!(tr2.recent_draws.get(1).unwrap().db_clear_mask, 0x3);

        // 5) `advance_all_drained_to_latest` devuelve `db_clear_mask` saltado a `deferred_drain_db_clears`.
        let _ = tr2.advance_all_drained_to_latest();
        assert_eq!(tr2.deferred_drain_db_clears.get(&depth_va), Some(&0x3));

        // 6) Fase 33: `COMPUTE_USER_DATA_4..15` pegajoso de un CS 3D previo NO bloquea `DBCLR_CS`
        // cuando el clear HTILE declara `USER_SGPR=4` y pasa un `V#` inline en `ud[0..4]`.
        let mut tr3 = Pm4Tracker::default();
        tr3.known_htile_to_depth.insert(htile_va, depth_va);
        tr3.known_depth_vas.insert(depth_va);
        let mut cs_sticky = Vec::new();
        cs_sticky.extend_from_slice(&[
            pm4_type3(IT_SET_SH_REG, 2),
            REG_COMPUTE_PGM_RSRC2 - PM4_SH_REG_BASE,
            8u32 << 1,
        ]);
        cs_sticky.extend_from_slice(&[
            pm4_type3(IT_SET_SH_REG, 3),
            (REG_COMPUTE_USER_DATA_0 + 4) - PM4_SH_REG_BASE,
            (srt_multi_va & 0xFFFF_FFFF) as u32,
            (srt_multi_va >> 32) as u32,
        ]);
        cs_sticky.extend_from_slice(&[pm4_type3(IT_DISPATCH_DIRECT, 4), 1, 1, 1, 0]);
        let _ = tr3.process_words(&cs_sticky, false, 0, &|_| false);
        assert_eq!(tr3.db_clear_hits[2], 0);

        let htile_vsharp = make_vsharp(htile_va, 655_360);
        let mut cs_htile_clr = Vec::new();
        cs_htile_clr.extend_from_slice(&[
            pm4_type3(IT_SET_SH_REG, 2),
            REG_COMPUTE_PGM_RSRC2 - PM4_SH_REG_BASE,
            4u32 << 1,
        ]);
        cs_htile_clr.extend_from_slice(&[
            pm4_type3(IT_SET_SH_REG, 5),
            REG_COMPUTE_USER_DATA_0 - PM4_SH_REG_BASE,
            htile_vsharp[0],
            htile_vsharp[1],
            htile_vsharp[2],
            htile_vsharp[3],
        ]);
        cs_htile_clr.extend_from_slice(&[pm4_type3(IT_DISPATCH_DIRECT, 4), 40960, 1, 1, 0]);
        let _ = tr3.process_words(&cs_htile_clr, false, 0, &|_| false);
        assert_eq!(tr3.recent_dispatches.back().unwrap().vsharp_count, 1);
        assert_eq!(tr3.recent_dispatches.back().unwrap().tsharp_count, 0);
        assert_eq!(tr3.db_clear_hits[2], 1);
        assert_eq!(tr3.pending_db_clear_flags.get(&depth_va), Some(&0x3));
    }

    #[test]
    fn fase33_vs_fetch_table_and_sub_srt_submit_time_snapshots() {
        let make_vsharp = |base: u64, num_records: u32, stride: u32, format: u8| -> [u32; 4] {
            [
                base as u32,
                (((base >> 32) as u32) & 0xFFFF) | ((stride & 0x3FFF) << 16),
                num_records,
                ((u32::from(format) & 0x7F) << 12) | 0x0FAC,
            ]
        };
        let vb_dummy = [0u32; 16];
        let vb_va = vb_dummy.as_ptr() as u64;
        let _g_vb = ScopedGuestReadable::new(vb_va, 64);

        // `kind:3` (`VS_FETCH_TABLE`): vtable en s[10:11] (`vs_ud[2..4]`), fetch_table en s[12:13] (`vs_ud[4..6]`).
        let mut vtable = [0u32; 32];
        vtable[4..8].copy_from_slice(&make_vsharp(vb_va, 64, 12, 74)); // vtable_off = 0x10 (word_idx=1)
        let mut fetch_table = [0u32; 16];
        // word: vtable_off=(w<<4)&0x1F0 -> w&0x1F = 1 => 0x10; fmt=74 en [13:7]; attr_off=8 en [25:14]; inst=1 en [26].
        fetch_table[2] = 1u32 | (74u32 << 7) | (8u32 << 14) | (1u32 << 26);
        let _g_vt = ScopedGuestReadable::new(vtable.as_ptr() as u64, 128);
        let _g_ft = ScopedGuestReadable::new(fetch_table.as_ptr() as u64, 64);

        // `kind:4` (`VS_SUB_SRT`): `vs_srt_ptr + 0x58` y `vs_srt_ptr + 0x248` (> 512 B).
        let mut sub_58 = [0u32; 64];
        sub_58[4..8].copy_from_slice(&make_vsharp(vb_va, 32, 16, 74)); // sub_off = 0x10
        let mut sub_248 = [0u32; 64];
        sub_248[48..52].copy_from_slice(&make_vsharp(vb_va, 128, 8, 74)); // sub_off = 192 (0xC0)
        let mut vs_srt = [0u32; 160]; // 640 B (cubre 0x248 = 584 B)
        let sub_58_ptr = sub_58.as_ptr() as u64;
        let sub_248_ptr = sub_248.as_ptr() as u64;
        vs_srt[0x58 / 4] = sub_58_ptr as u32;
        vs_srt[0x58 / 4 + 1] = (sub_58_ptr >> 32) as u32;
        vs_srt[0x248 / 4] = sub_248_ptr as u32;
        vs_srt[0x248 / 4 + 1] = (sub_248_ptr >> 32) as u32;
        let vs_srt_ptr = vs_srt.as_ptr() as u64;
        let _g_s58 = ScopedGuestReadable::new(sub_58_ptr, 256);
        let _g_s248 = ScopedGuestReadable::new(sub_248_ptr, 256);
        let _g_srt = ScopedGuestReadable::new(vs_srt_ptr, 640);

        let mut vs_ud = [0u32; GFX_USER_DATA_REG_COUNT];
        vs_ud[0] = vs_srt_ptr as u32;
        vs_ud[1] = (vs_srt_ptr >> 32) as u32;
        let vt_ptr = vtable.as_ptr() as u64;
        let ft_ptr = fetch_table.as_ptr() as u64;
        vs_ud[2] = vt_ptr as u32;
        vs_ud[3] = (vt_ptr >> 32) as u32;
        vs_ud[4] = ft_ptr as u32;
        vs_ud[5] = (ft_ptr >> 32) as u32;
        let ps_ud = [0u32; GFX_USER_DATA_REG_COUNT];

        let mut tr = Pm4Tracker::default();
        tr.capture_draw_snapshot(1, 0, &ps_ud, None, &[None; 4], &vs_ud, &ps_ud, vs_srt_ptr, false, 0, 0);

        // Destruir toda la RAM viva tras submit: `kind:3` y `kind:4` deben resolver desde `extra_snap`.
        vtable.fill(0);
        fetch_table.fill(0);
        sub_58.fill(0);
        sub_248.fill(0);
        vs_srt.fill(0);
        let _ = vb_dummy[0];

        let mut srt_out = vec![0u8; 64];
        let mut pv_out = vec![0u8; 64];
        let mut vs0 = vec![0u8; 64];
        let mut vs1 = vec![0u8; 64];
        let mut vs2 = vec![0u8; 64];
        let mut vs3 = vec![0u8; 64];
        let mut vs_slices: [&mut [u8]; 4] = [&mut vs0, &mut vs1, &mut vs2, &mut vs3];
        let mut idx_out = vec![0u8; 64];
        let mut extra_out = vec![0u8; PM4_DRAW_EXTRA_SNAP_MAX_BYTES];
        let (_, _, _, _, extra_len) = tr
            .copy_draw_snapshot_all(1, &mut srt_out, &mut pv_out, &mut vs_slices, &mut idx_out, &mut extra_out)
            .expect("snap draw 1");
        assert!(extra_len > 0);
        let extra = &extra_out[..extra_len];

        let r3 = resolve_vs_fetch_table_slot_with_snap(&vs_ud, vs_srt_ptr, extra, (10 << 16) | 12, 2)
            .expect("kind:3 desde extra_snap tras wipe RAM");
        assert_eq!(r3.desc.base_addr, vb_va);
        assert_eq!(r3.desc.stride, 12);
        assert_eq!(r3.attr_byte_off, 8);
        assert!(r3.instanced);

        let r4_58 = resolve_vs_sub_srt_slot_with_snap(&vs_ud, vs_srt_ptr, extra, (8 << 16) | 0x58, 0x10)
            .expect("kind:4 off=0x58 desde extra_snap tras wipe RAM");
        assert_eq!(r4_58.desc.base_addr, vb_va);
        assert_eq!(r4_58.desc.stride, 16);

        let r4_248 = resolve_vs_sub_srt_slot_with_snap(&vs_ud, vs_srt_ptr, extra, (8 << 16) | 0x248, 192)
            .expect("kind:4 off=0x248 desde extra_snap tras wipe RAM");
        assert_eq!(r4_248.desc.base_addr, vb_va);
        assert_eq!(r4_248.desc.stride, 8);
    }
}
