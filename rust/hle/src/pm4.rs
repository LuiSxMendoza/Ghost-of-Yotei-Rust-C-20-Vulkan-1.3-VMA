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

use std::collections::{BTreeMap, HashSet};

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
pub const IT_SET_SH_REG_INDEX: u8 = 0x7A;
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
pub const REG_PA_SC_VPORT_SCISSOR_0_BR_OBERON: u32 = 0xA02F;
pub const REG_PA_SC_GENERIC_SCISSOR_BR_OBERON: u32 = 0xA034;
pub const REG_PA_SC_SCREEN_SCISSOR_BR_OBERON: u32 = 0xA039;
pub const REG_DB_Z_READ_BASE_OBERON: u32 = 0xA027;
pub const REG_DB_Z_WRITE_BASE_OBERON: u32 = 0xA028;
pub const REG_DB_HTILE_BASE_OBERON: u32 = 0xA031;

pub const REG_PA_SC_SCREEN_SCISSOR_TL: u32 = 0xA00C;
pub const REG_PA_SC_SCREEN_SCISSOR_BR: u32 = 0xA00D;
pub const REG_PA_SC_GENERIC_SCISSOR_BR: u32 = 0xA091;
pub const REG_PA_SC_VPORT_SCISSOR_0_BR: u32 = 0xA095;
pub const REG_CB_COLOR0_BASE: u32 = 0xA318;
pub const REG_CB_COLOR0_PITCH: u32 = 0xA319;
pub const REG_CB_COLOR0_SLICE: u32 = 0xA31A;
pub const REG_CB_COLOR0_VIEW: u32 = 0xA31B;
pub const REG_CB_COLOR0_INFO: u32 = 0xA31C;
pub const REG_CB_COLOR0_ATTRIB: u32 = 0xA31D;
pub const REG_CB_COLOR0_CLEAR_WORD0: u32 = 0xA323;
pub const REG_CB_COLOR0_CLEAR_WORD1: u32 = 0xA324;
pub const REG_CB_COLOR0_BASE_EXT: u32 = 0xA394;
pub const REG_CB_COLOR0_ATTRIB2: u32 = 0xA3A1;
pub const REG_DB_Z_READ_BASE: u32 = 0xA010;
pub const REG_DB_Z_WRITE_BASE: u32 = 0xA012;
pub const REG_DB_Z_READ_BASE_EXT: u32 = 0xA01A;
pub const REG_DB_Z_WRITE_BASE_EXT: u32 = 0xA01C;
// Fase 15: registros de estado de blending y rasterizacion GFX10.3 / RDNA2.
pub const REG_CB_BLEND0_CONTROL: u32 = 0xA1E0;
pub const REG_PA_SU_SC_MODE_CNTL: u32 = 0xA205;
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

/// Numero de registros `USER_DATA` capturados por etapa grafica/compute.
pub const USER_DATA_REG_COUNT: usize = 16;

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
    Bc3,
    Bc4,
    Bc5,
    Bc7,
}

impl BcFormat {
    #[inline]
    const fn block_bytes(self) -> usize {
        match self {
            Self::Bc1 | Self::Bc4 => 8,
            Self::Bc3 | Self::Bc5 | Self::Bc7 => 16,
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

/// Offset de byte para un bloque BCn `(bx, by)` con soporte lineal (`sw_mode == 0`) y Morton 8x8.
#[inline]
fn rdna2_bc_block_byte_offset(bx: u32, by: u32, blocks_w: u32, blk_bytes: usize, sw_mode: u8) -> usize {
    if sw_mode == 0 {
        return ((by as usize) * (blocks_w as usize) + (bx as usize)) * blk_bytes;
    }
    let tile_w = (blocks_w.max(8) + 7) / 8;
    let tx = bx >> 3;
    let ty = by >> 3;
    let lx = bx & 7;
    let ly = by & 7;
    let morton = (lx & 1)
        | ((ly & 1) << 1)
        | (((lx >> 1) & 1) << 2)
        | (((ly >> 1) & 1) << 3)
        | (((lx >> 2) & 1) << 4)
        | (((ly >> 2) & 1) << 5);
    let tile_idx = (ty as usize) * (tile_w as usize) + (tx as usize);
    (tile_idx * 64 + (morton as usize)) * blk_bytes
}

/// Calcula el desplazamiento de byte en memoria para un texel `(x, y)` segun `sw_mode` RDNA2.
///
/// - `sw_mode == 0`: lineal (`y * width + x`).
/// - `sw_mode != 0` (p. ej. `sw=24` / `sw=27`, modos `SW_64KB_S_X` / `SW_64KB_D_X` en Oberon):
///   aplica micro-tiling Morton 8x8 dentro de tiles de 64x64 para deshacer el entrelazado
///   2D de bloques RDNA2 sin requerir tablas propietarias de `AddrLib`.
#[inline]
fn rdna2_texel_byte_offset(x: u32, y: u32, width: u32, bpp: u32, sw_mode: u8) -> usize {
    if sw_mode == 0 {
        return ((y as usize) * (width as usize) + (x as usize)) * (bpp as usize);
    }
    // Micro-tile 8x8 con orden Morton (Z-order) dentro de macro-tiles de 64x64.
    let tile_w = (width.max(8) + 7) / 8;
    let tx = x >> 3;
    let ty = y >> 3;
    let lx = x & 7;
    let ly = y & 7;
    // Intercalar 3 bits de lx y ly: b0=lx0, b1=ly0, b2=lx1, b3=ly1, b4=lx2, b5=ly2.
    let morton = ((lx & 1))
        | ((ly & 1) << 1)
        | (((lx >> 1) & 1) << 2)
        | (((ly >> 1) & 1) << 3)
        | (((lx >> 2) & 1) << 4)
        | (((ly >> 2) & 1) << 5);
    let tile_idx = (ty as usize) * (tile_w as usize) + (tx as usize);
    (tile_idx * 64 + (morton as usize)) * (bpp as usize)
}

impl Rdna2ImageDesc {
    /// Decodifica 8 dwords como descriptor `T#` RDNA2. Valida `type` en `8..=15` (1D/2D/3D/Cube/Array)
    /// y dimensiones acotadas (`1..=16384`).
    pub fn decode(dw: [u32; 8]) -> Option<Self> {
        let img_type = ((dw[3] >> 28) & 0xF) as u8;
        if !(8..=15).contains(&img_type) {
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

    /// Fase 18: identifica si `self.format` corresponde a un formato comprimido BCn (GFX10.3).
    #[inline]
    fn bc_format(&self) -> Option<BcFormat> {
        match self.format {
            0x7A..=0x7D | 0x82..=0x83 => Some(BcFormat::Bc1),
            0x7E..=0x81 | 0x84..=0x87 => Some(BcFormat::Bc3),
            0x88..=0x8A => Some(BcFormat::Bc4),
            0x8B..=0x8D => Some(BcFormat::Bc5),
            0x8E..=0x94 => Some(BcFormat::Bc7),
            _ => None,
        }
    }

    /// Bytes por texel estimados para los formatos GFX10.3/Oberon observados en Ghost of Yotei:
    /// - `0x46`/`0x47`/`0x3B`/`0x3C` (`IMG_FORMAT_16_16_16_16_FLOAT` = 8 B/px)
    /// - `0x32`..`0x38` (`IMG_FORMAT_8_8_8_8_UNORM/SRGB/UINT` = 4 B/px)
    /// - `0x1D` (`RG16F` = 4 B/px), `0x24` (`R11G11B10F` = 4 B/px), `0x16`/`0x17` (`R32F` = 4 B/px)
    /// - `0x05`..`0x0A` (`R16`/`R16F`/`RG8` = 2 B/px), `0x01`..`0x04` (`R8` = 1 B/px)
    #[inline]
    pub fn bytes_per_pixel(&self) -> u8 {
        if let Some(bc) = self.bc_format() {
            return bc.block_bytes() as u8;
        }
        match self.format {
            0x3B | 0x3C | 0x46 | 0x47 | 0x48 => 8,
            0x01..=0x04 => 1,
            0x05..=0x0A => 2,
            _ => 4,
        }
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

        // Ruta 1 (Fase 18): texturas comprimidas por bloques 4x4 (`BC1`/`BC3`/`BC4`/`BC5`/`BC7`).
        if let Some(bc) = self.bc_format() {
            let blk_bytes = bc.block_bytes();
            let blocks_w = self.width.div_ceil(4).max(1);
            let blocks_h = self.height.div_ceil(4).max(1);
            let aligned_bw = if self.sw_mode == 0 { blocks_w } else { (blocks_w + 7) & !7 };
            let aligned_bh = if self.sw_mode == 0 { blocks_h } else { (blocks_h + 7) & !7 };
            let src_bytes = (aligned_bw as usize)
                .checked_mul(aligned_bh as usize)?
                .checked_mul(blk_bytes)?;
            let check_bytes = src_bytes.min(64 * 1024 * 1024);
            if check_bytes < blk_bytes || !ensure_guest_range_readable(self.base_addr, check_bytes) {
                return None;
            }
            let src_slice = unsafe {
                std::slice::from_raw_parts(self.base_addr as usize as *const u8, check_bytes)
            };
            for dy in 0..dst_h {
                let sy = ((u64::from(dy) * u64::from(self.height)) / u64::from(dst_h)) as u32;
                let by = sy >> 2;
                let ly = sy & 3;
                for dx in 0..dst_w {
                    let sx = ((u64::from(dx) * u64::from(self.width)) / u64::from(dst_w)) as u32;
                    let bx = sx >> 2;
                    let lx = sx & 3;
                    let off = rdna2_bc_block_byte_offset(bx, by, aligned_bw, blk_bytes, self.sw_mode);
                    let raw_rgba = if off + blk_bytes <= src_slice.len() {
                        let blk = &src_slice[off..off + blk_bytes];
                        match bc {
                            BcFormat::Bc1 => decode_bc1_texel(blk, lx, ly),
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
                    dst_rgba[dst_off + 3] = if a == 0 && (r | g | b) != 0 { 255 } else { a };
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

        // Ruta 2: formatos sin comprimir GFX10.3 (RGBA16F, RG16F, R11G11B10F, R10G10B10A2, RGBA8, R16F/R16, R8).
        let bpp = u32::from(self.bytes_per_pixel());
        let aligned_w = if self.sw_mode == 0 {
            self.width
        } else {
            (self.width + 7) & !7
        };
        let aligned_h = if self.sw_mode == 0 {
            self.height
        } else {
            (self.height + 7) & !7
        };
        let src_bytes = (aligned_w as usize)
            .checked_mul(aligned_h as usize)?
            .checked_mul(bpp as usize)?;
        // Acotar la lectura a 64 MiB para evitar lecturas descontroladas en descriptores corruptos.
        let check_bytes = src_bytes.min(64 * 1024 * 1024);
        if check_bytes == 0 || !ensure_guest_range_readable(self.base_addr, check_bytes) {
            return None;
        }

        let src_slice = unsafe {
            std::slice::from_raw_parts(self.base_addr as usize as *const u8, check_bytes)
        };

        let is_rgba16f = matches!(self.format, 0x3B | 0x3C | 0x46 | 0x47 | 0x48);
        let is_rg16f = self.format == 0x1D;
        let is_r11g11b10f = self.format == 0x24;
        let is_r10g10b10a2 = matches!(self.format, 0x2A..=0x30);
        let is_r32f = matches!(self.format, 0x16 | 0x17);
        let is_r16f = self.format == 0x07;
        let is_rg8 = matches!(self.format, 0x09 | 0x0A);

        for dy in 0..dst_h {
            let sy = ((u64::from(dy) * u64::from(self.height)) / u64::from(dst_h)) as u32;
            for dx in 0..dst_w {
                let sx = ((u64::from(dx) * u64::from(self.width)) / u64::from(dst_w)) as u32;
                let off = rdna2_texel_byte_offset(sx, sy, aligned_w, bpp, self.sw_mode);
                let raw_rgba = if off + (bpp as usize) <= src_slice.len() {
                    if is_rgba16f {
                        let r16 = u16::from_le_bytes([src_slice[off], src_slice[off + 1]]);
                        let g16 = u16::from_le_bytes([src_slice[off + 2], src_slice[off + 3]]);
                        let b16 = u16::from_le_bytes([src_slice[off + 4], src_slice[off + 5]]);
                        let a16 = u16::from_le_bytes([src_slice[off + 6], src_slice[off + 7]]);
                        (f16_to_u8(r16), f16_to_u8(g16), f16_to_u8(b16), f16_to_u8(a16))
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

/// Inspecciona de forma segura un bloque de 16 SGPRs `USER_DATA` (y hasta 2 tablas SRT
/// apuntadas por pares contiguos `(lo, hi)` en memoria invitada legible) decodificando
/// descriptores RDNA2 `V#` (4 dwords), `T#` (8 dwords) y `S#` (4 dwords).
pub fn decode_user_data_resources(user_data: &[u32; USER_DATA_REG_COUNT]) -> DecodedStageResources {
    let mut out = DecodedStageResources::default();
    if user_data.iter().all(|&w| w == 0) {
        return out;
    }
    scan_descriptor_words(user_data, &mut out);

    // Buscar hasta 2 punteros 64-bit validos a Shader Resource Tables (SRT) en pares de SGPRs.
    let mut seen_ptrs = [0u64; 4];
    let mut seen_count = 0usize;
    for i in 0..(USER_DATA_REG_COUNT - 1) {
        if out.srt_ptrs_followed >= 2 {
            break;
        }
        let lo = u64::from(user_data[i]);
        let hi = u64::from(user_data[i + 1]);
        if hi == 0 || hi > 0x0000_7FFF || (lo & 0x3) != 0 {
            continue;
        }
        let ptr = (hi << 32) | lo;
        if ptr < 0x0001_0000_0000 || seen_ptrs[..seen_count].contains(&ptr) {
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
            let mut srt_words = [0u32; SRT_DWORDS_MAX];
            unsafe {
                std::ptr::copy_nonoverlapping(
                    ptr as usize as *const u32,
                    srt_words.as_mut_ptr(),
                    srt_dwords,
                );
            }
            out.srt_ptrs_followed = out.srt_ptrs_followed.saturating_add(1);
            scan_descriptor_words(&srt_words[..srt_dwords], &mut out);
        }
    }
    out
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
    fallback_user_data: &[u32; USER_DATA_REG_COUNT],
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
    // Respaldo: copiar los 16 SGPRs de USER_DATA inline (64 B).
    if fallback_user_data.iter().any(|&w| w != 0) {
        let bytes = (USER_DATA_REG_COUNT * 4).min(dst.len());
        let dwords = bytes / 4;
        for (i, &w) in fallback_user_data.iter().take(dwords).enumerate() {
            dst[i * 4..(i + 1) * 4].copy_from_slice(&w.to_le_bytes());
        }
        return dwords * 4;
    }
    0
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
            if let Some(buf) = Rdna2BufferDesc::decode(dw4) {
                if is_valid_guest_resource_addr(buf.base_addr, 16) {
                    out.buffers.push(buf);
                    i += 4;
                    continue;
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
        IT_SET_SH_REG_INDEX => "SET_SH_REG_INDEX",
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
    pub submit_seq: u64,
    pub opcode: u8,
    pub count: u32,
    pub instance_count: u32,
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
    /// Fase 15: estado PM4 de blending (`CB_BLEND0_CONTROL`), culling (`PA_SU_SC_MODE_CNTL`)
    /// y bandera de clear previo por `DMA_DATA` fill sobre `cb0_base`.
    pub blend_enable: bool,
    pub cull_mode: u8,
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
}

/// Evento de computo capturado al decodificar `DISPATCH_DIRECT` / `DISPATCH_INDIRECT`.
#[derive(Debug, Clone, Copy, Default)]
pub struct Pm4DispatchEvent {
    /// Fase 15: numero secuencial global monotono del dispatch (1..N) para drenaje sin perdidas.
    pub dispatch_seq: u64,
    pub submit_seq: u64,
    pub is_async_compute: bool,
    pub opcode: u8,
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
    pub num_instances: u32,
    pub index_type: u32,
    pub index_base: u64,
    pub index_buffer_size: u32,
}

impl Pm4QueueState {
    /// Escribe una secuencia de registros en el espacio indicado (`base_reg + offset + i`).
    pub fn write_regs(target: &mut BTreeMap<u32, u32>, base_reg: u32, reg_offset: u32, values: &[u32]) {
        for (i, &val) in values.iter().enumerate() {
            let reg = base_reg.wrapping_add(reg_offset).wrapping_add(i as u32);
            target.insert(reg, val);
        }
    }

    /// Reconstruye la direccion base de `CB_COLOR0` priorizando el offset PS5 Oberon
    /// (`0xA04B`, direccion 40-bit en unidades de 256 B) con respaldo GFX10.3 (`0xA318` + `0xA394`).
    pub fn cb0_base_addr(&self) -> u64 {
        if let Some(&lo_oberon) = self.context_regs.get(&REG_CB_COLOR0_BASE_OBERON) {
            if lo_oberon != 0 {
                return combine_shifted_addr_256(lo_oberon, 0);
            }
        }
        let Some(&lo) = self.context_regs.get(&REG_CB_COLOR0_BASE) else {
            return 0;
        };
        if lo == 0 {
            return 0;
        }
        let hi = self
            .context_regs
            .get(&REG_CB_COLOR0_BASE_EXT)
            .copied()
            .unwrap_or(0);
        combine_shifted_addr_256(lo, hi)
    }

    /// Reconstruye la direccion base de Depth Buffer (`DB_Z`) priorizando offsets PS5 Oberon
    /// (`0xA028`/`0xA027`/`0xA031`) con respaldo GFX10.3 (`0xA012`/`0xA010`).
    pub fn db_z_base_addr(&self) -> u64 {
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
        0
    }

    /// Reconstruye dimensiones `(width, height)` activas desde `CB_COLOR0_ATTRIB2` o scissor
    /// (priorizando offsets PS5 Oberon `0xA02F`/`0xA034`/`0xA039` y respaldo GFX10.3).
    pub fn cb0_dimensions(&self) -> (u32, u32) {
        // En GFX10+, `CB_COLOR0_ATTRIB2` codifica `MIP0_HEIGHT[27:14]` y `MIP0_WIDTH[13:0]` (menos 1).
        if let Some(&attr2) = self.context_regs.get(&REG_CB_COLOR0_ATTRIB2) {
            let w = (attr2 & 0x3FFF) + 1;
            let h = ((attr2 >> 14) & 0x3FFF) + 1;
            if w > 1 && h > 1 && w <= 16384 && h <= 16384 {
                return (w, h);
            }
        }
        // Scissor/viewport `BR_Y[30:16]`, `BR_X[14:0]` en PS5 Oberon y GFX10.3.
        for &reg in &[
            REG_PA_SC_VPORT_SCISSOR_0_BR_OBERON,
            REG_PA_SC_GENERIC_SCISSOR_BR_OBERON,
            REG_PA_SC_SCREEN_SCISSOR_BR_OBERON,
            REG_PA_SC_VPORT_SCISSOR_0_BR,
            REG_PA_SC_GENERIC_SCISSOR_BR,
            REG_PA_SC_SCREEN_SCISSOR_BR,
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
        if ngg_vs != 0 {
            ngg_vs
        } else {
            self.shader_pgm_addr(REG_SPI_SHADER_PGM_LO_VS_ALT, REG_SPI_SHADER_PGM_HI_VS_ALT)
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

    /// Fase 15: indica si `CB_BLEND0_CONTROL` (`0xA1E0`, bit 30 `ENABLE`) habilita alpha blending.
    pub fn cb0_blend_enabled(&self) -> bool {
        self.context_regs
            .get(&REG_CB_BLEND0_CONTROL)
            .map(|&v| (v & (1 << 30)) != 0)
            .unwrap_or(false)
    }

    /// Fase 15: decodifica `PA_SU_SC_MODE_CNTL` (`0xA205`): `0=none`, `1=front`, `2=back`.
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
            _ => 0,
        }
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

    /// Extrae un bloque de 16 SGPRs `SPI_SHADER_USER_DATA_*` desde `base_reg` en espacio SH.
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

    pub fn user_data_vs(&self) -> [u32; USER_DATA_REG_COUNT] {
        let primary = self.read_user_data(REG_SPI_SHADER_USER_DATA_VS_0);
        if primary.iter().any(|&w| w != 0) {
            primary
        } else {
            self.read_user_data(REG_SPI_SHADER_USER_DATA_VS_ALT_0)
        }
    }

    pub fn user_data_ps(&self) -> [u32; USER_DATA_REG_COUNT] {
        self.read_user_data(REG_SPI_SHADER_USER_DATA_PS_0)
    }

    pub fn user_data_gs(&self) -> [u32; USER_DATA_REG_COUNT] {
        self.read_user_data(REG_SPI_SHADER_USER_DATA_GS_0)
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
    pub recent_draws: Vec<Pm4DrawEvent>,
    pub recent_dispatches: Vec<Pm4DispatchEvent>,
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
    pub last_vs_user_data: [u32; USER_DATA_REG_COUNT],
    pub last_ps_user_data: [u32; USER_DATA_REG_COUNT],
    pub last_cs_user_data: [u32; USER_DATA_REG_COUNT],
    /// Fase 15: ultimos punteros SRT/SMEM 64-bit capturados por etapa y marca de DMA clear.
    pub last_vs_srt_ptr: u64,
    pub last_ps_srt_ptr: u64,
    pub last_cs_srt_ptr: u64,
    pub pending_cb0_clear_addr: u64,
    /// Fase 16: direcciones VRAM de superficies escritas por GPU (CB0 o UAV de Compute)
    /// para priorizar el encadenamiento GPU-to-GPU sobre texturas vacias en RAM.
    pub gpu_written_surfaces: HashSet<u64>,
}

impl Pm4Tracker {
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
            IT_SET_SH_REG | IT_SET_SH_REG_INDEX | IT_SET_SH_REG_OFFSET => {
                self.set_sh_reg_pkts = self.set_sh_reg_pkts.saturating_add(1);
                if payload.len() >= 2 {
                    let reg_off = payload[0] & 0xFFFF;
                    let q = self.queue_mut(is_async_compute);
                    Pm4QueueState::write_regs(
                        &mut q.sh_regs,
                        PM4_SH_REG_BASE,
                        reg_off,
                        &payload[1..],
                    );
                    let vs = q.vs_pgm();
                    let ps = q.ps_pgm();
                    let cs = q.cs_pgm();
                    if vs != 0 {
                        self.last_vs_pgm = vs;
                    }
                    if ps != 0 {
                        self.last_ps_pgm = ps;
                    }
                    if cs != 0 {
                        self.last_cs_pgm = cs;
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
            IT_SET_UCONFIG_REG => {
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
            | IT_DRAW_INDEX_INDIRECT_MULTI
            | IT_DRAW_INDEX_MULTI_AUTO => {
                self.record_draw(opcode, payload, is_async_compute, summary, has_shader_fn);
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
                Self::apply_write_data(payload);
            }
            IT_COPY_DATA => {
                self.copy_data_pkts = self.copy_data_pkts.saturating_add(1);
                Self::apply_copy_data(payload);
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
            let regs = match space {
                Pm4RegSpace::Context => &mut q.context_regs,
                Pm4RegSpace::Sh => &mut q.sh_regs,
                Pm4RegSpace::UConfig => &mut q.uconfig_regs,
            };
            for i in 0..num_entries {
                let raw_off = pairs[i * 2];
                let val = pairs[i * 2 + 1];
                let abs_reg = if raw_off >= PM4_CONFIG_REG_BASE {
                    raw_off
                } else {
                    base.wrapping_add(raw_off)
                };
                regs.insert(abs_reg, val);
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
                    Pm4QueueState::write_regs(&mut q.sh_regs, PM4_SH_REG_BASE, reg_off, &vals);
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
        let count = match opcode {
            IT_DRAW_INDEX_AUTO => payload.first().copied().unwrap_or(0),
            IT_DRAW_INDEX_2 => payload.get(3).copied().unwrap_or(0),
            IT_DRAW_INDEX_OFFSET_2 => payload.get(2).copied().unwrap_or(0),
            IT_DRAW_INDEX_IMMD => payload.first().copied().unwrap_or(0),
            _ => payload.first().copied().unwrap_or(0),
        };
        let q = if is_async_compute {
            &self.acb_state
        } else {
            &self.dcb_state
        };
        // Fase 15: preservar `cb0_base` y dimensiones activas cuando un draw consecutivo
        // del mismo render pass no reescribe `CB_COLOR0_BASE` en el command buffer.
        let raw_cb0_base = q.cb0_base_addr();
        let cb0_base = if raw_cb0_base != 0 {
            raw_cb0_base
        } else {
            self.last_cb0_base
        };
        let (raw_w, raw_h) = q.cb0_dimensions();
        let (cb0_w, cb0_h) = if raw_w > 0 && raw_h > 0 {
            (raw_w, raw_h)
        } else {
            (self.last_cb0_width, self.last_cb0_height)
        };
        let vs_pgm = q.vs_pgm();
        let ps_pgm = q.ps_pgm();
        let gs_pgm = q.gs_pgm();
        let hs_pgm = q.hs_pgm();
        let instance_count = q.num_instances.max(1);
        let primitive_type = q.primitive_type();
        let blend_enable = q.cb0_blend_enabled();
        let cull_mode = q.pa_cull_mode();
        let vs_ud = q.user_data_vs();
        let ps_ud = q.user_data_ps();
        let gs_ud = q.user_data_gs();

        // Fase 12/15: decodificar descriptores RDNA2 (V#/T#/S#) y punteros SRT desde USER_DATA.
        let vs_res = decode_user_data_resources(&vs_ud);
        let ps_res = decode_user_data_resources(&ps_ud);
        let gs_res = decode_user_data_resources(&gs_ud);
        let vs_srt_ptr = if vs_res.primary_srt_ptr != 0 {
            vs_res.primary_srt_ptr
        } else {
            self.last_vs_srt_ptr
        };
        let ps_srt_ptr = if ps_res.primary_srt_ptr != 0 {
            ps_res.primary_srt_ptr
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
        let pick_best_tsharp = |imgs: &[Rdna2ImageDesc]| -> Option<Rdna2ImageDesc> {
            imgs.iter()
                .copied()
                .filter(|t| t.width >= 16 && t.height >= 16)
                .max_by_key(|t| {
                    let in_gpu = u8::from(gpu_written.contains(&t.base_addr));
                    let in_ram = u8::from(in_gpu == 0 && tsharp_ram_nonzero(t.base_addr));
                    let area = u64::from(t.width) * u64::from(t.height);
                    (in_gpu, in_ram, area)
                })
                .or_else(|| imgs.first().copied())
        };
        let primary_tsharp = pick_best_tsharp(&ps_res.images)
            .or_else(|| pick_best_tsharp(&vs_res.images))
            .or_else(|| pick_best_tsharp(&gs_res.images));
        // Fase 17: preservar el orden exacto de la SRT (PS primero, luego VS/GS) para que cada
        // slot `0..7` de `sampler2D[8]` corresponda al descriptor `T#` que el shader indexa.
        let mut tsharps: [Option<Rdna2ImageDesc>; MAX_EVENT_TSHARPS] = [None; MAX_EVENT_TSHARPS];
        let mut tsharp_slot_count: usize = 0;
        for img in ps_res
            .images
            .iter()
            .chain(vs_res.images.iter())
            .chain(gs_res.images.iter())
        {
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
        if cb0_base != 0 {
            self.last_cb0_base = cb0_base;
            if self.gpu_written_surfaces.len() < 256 {
                self.gpu_written_surfaces.insert(cb0_base);
            }
        }
        if cb0_w > 0 && cb0_h > 0 {
            self.last_cb0_width = cb0_w;
            self.last_cb0_height = cb0_h;
        }
        if vs_pgm != 0 {
            self.last_vs_pgm = vs_pgm;
        }
        if ps_pgm != 0 {
            self.last_ps_pgm = ps_pgm;
        }
        if vs_srt_ptr != 0 {
            self.last_vs_srt_ptr = vs_srt_ptr;
        }
        if ps_srt_ptr != 0 {
            self.last_ps_srt_ptr = ps_srt_ptr;
        }
        // Consumir la marca de clear por DMA_DATA si coincide con la superficie CB0 actual.
        let cb0_cleared_before = self.pending_cb0_clear_addr != 0
            && (cb0_base == 0 || self.pending_cb0_clear_addr == cb0_base);
        if cb0_cleared_before {
            self.pending_cb0_clear_addr = 0;
        }
        if self.recent_draws.len() >= 256 {
            self.recent_draws.remove(0);
        }
        self.recent_draws.push(Pm4DrawEvent {
            draw_seq: self.draw_count,
            submit_seq: self.submit_seq,
            opcode,
            count,
            instance_count,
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
            cull_mode,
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
        let (gx, gy, gz) = if opcode == IT_DISPATCH_DIRECT && payload.len() >= 3 {
            (payload[0], payload[1], payload[2])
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
        let cs_res = decode_user_data_resources(&cs_ud);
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
            .filter(|t| t.width >= 16 && t.height >= 16 && !cs_ram_nonzero(t.base_addr))
            .max_by_key(|t| u64::from(t.width) * u64::from(t.height));
        let primary_vsharp = cs_res.buffers.first().copied();
        let primary_ssharp = cs_res.samplers.first().copied();
        // Fase 17: recolectar hasta 8 descriptores `T#` en orden SRT para lectura multi-textura en Compute.
        let mut tsharps: [Option<Rdna2ImageDesc>; MAX_EVENT_TSHARPS] = [None; MAX_EVENT_TSHARPS];
        let mut tsharp_slot_count: usize = 0;
        for img in &cs_res.images {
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
                && self.gpu_written_surfaces.len() < 256
            {
                self.gpu_written_surfaces.insert(t.base_addr);
            }
        }
        if let Some(v) = primary_vsharp {
            self.last_vsharp = Some(v);
        }
        if let Some(s) = primary_ssharp {
            self.last_ssharp = Some(s);
        }
        let cs_srt_ptr = if cs_res.primary_srt_ptr != 0 {
            cs_res.primary_srt_ptr
        } else {
            self.last_cs_srt_ptr
        };
        if cs_srt_ptr != 0 {
            self.last_cs_srt_ptr = cs_srt_ptr;
        }
        if cs_pgm != 0 {
            self.last_cs_pgm = cs_pgm;
        }
        if self.recent_dispatches.len() >= 256 {
            self.recent_dispatches.remove(0);
        }
        self.recent_dispatches.push(Pm4DispatchEvent {
            dispatch_seq: self.dispatch_count,
            submit_seq: self.submit_seq,
            is_async_compute,
            opcode,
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
    fn apply_write_data(payload: &[u32]) {
        if payload.len() < 4 {
            return;
        }
        let control = payload[0];
        let dst_sel = (control >> 8) & 0xF;
        // `2` = memory_async, `5` = memory_sync en PM4 GFX10+.
        if dst_sel != 2 && dst_sel != 5 {
            return;
        }
        let addr_lo = u64::from(payload[1]) & !3u64;
        let addr_hi = u64::from(payload[2]);
        let dst_addr = (addr_hi << 32) | addr_lo;
        let data = &payload[3..];
        let bytes = data.len().saturating_mul(4);
        if bytes > 0 && ensure_guest_range_writable(dst_addr, bytes) {
            unsafe {
                std::ptr::copy_nonoverlapping(
                    data.as_ptr(),
                    dst_addr as usize as *mut u32,
                    data.len(),
                );
            }
        }
    }

    /// Completa `COPY_DATA` (`0x40`) para copias inmediatas o memoria->memoria de 32/64 bits.
    fn apply_copy_data(payload: &[u32]) {
        if payload.len() < 5 {
            return;
        }
        let flags = payload[0];
        let src_sel = flags & 0xF;
        let dst_sel = (flags >> 8) & 0xF;
        let is_64 = ((flags >> 16) & 1) != 0;
        let dst_is_mem = dst_sel == 2 || dst_sel == 5;
        if !dst_is_mem {
            return;
        }
        let dst_addr = (u64::from(payload[4]) << 32) | (u64::from(payload[3]) & !3u64);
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
            if is_64 {
                if ensure_guest_range_writable(dst_addr, 8) {
                    unsafe {
                        std::ptr::write_unaligned(dst_addr as usize as *mut u64, val);
                    }
                }
            } else if ensure_guest_range_writable(dst_addr, 4) {
                unsafe {
                    std::ptr::write_unaligned(dst_addr as usize as *mut u32, val as u32);
                }
            }
        }
    }

    /// Procesa `DMA_DATA` (`0x50`): soporta rellenos (`src_sel == 2`) y copias memoria->memoria
    /// (`src_sel == 0`, `dst_sel == 0`) en memoria invitada validada.
    fn apply_dma_data(&mut self, payload: &[u32]) {
        if payload.len() < 6 {
            return;
        }
        let header = payload[0];
        let dst_sel = (header >> 20) & 0x3;
        let src_sel = (header >> 29) & 0x3;
        let src_lo = u64::from(payload[1]);
        let src_hi = u64::from(payload[2]);
        let dst_lo = u64::from(payload[3]);
        let dst_hi = u64::from(payload[4]);
        let command = payload[5];
        let byte_count = command & 0x03FF_FFFF;

        let src_or_pattern = (src_hi << 32) | src_lo;
        let dst_addr = (dst_hi << 32) | dst_lo;
        let is_fill = src_sel == 2;
        if is_fill {
            self.dma_fill_pkts = self.dma_fill_pkts.saturating_add(1);
        } else {
            self.dma_copy_pkts = self.dma_copy_pkts.saturating_add(1);
        }

        let mut applied = false;
        let count_usize = byte_count as usize;
        if dst_sel == 0 && count_usize > 0 && count_usize <= MAX_SAFE_DMA_BYTES {
            if is_fill {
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
            } else if src_sel == 0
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

    #[test]
    fn decodes_rdna2_tsharp_linear_and_swizzled_to_rgba8() {
        // Buffer alineado a 256 bytes con patron RGBA8 8x8.
        let mut backing = vec![0u8; 4096];
        let base_raw = backing.as_ptr() as usize;
        let aligned = (base_raw + 255) & !255usize;
        let off_in_vec = aligned - base_raw;
        for i in 0..64usize {
            let p = off_in_vec + i * 4;
            backing[p] = (i * 3) as u8;
            backing[p + 1] = 0x80;
            backing[p + 2] = 0xFF;
            backing[p + 3] = 0xFF;
        }
        let addr = aligned as u64;
        let w_m1 = 8u32 - 1;
        let h_m1 = 8u32 - 1;
        // T# sw_mode=27 (swizzled) y fmt=0x32 (RGBA8).
        let t_dw = [
            ((addr >> 8) & 0xFFFF_FFFF) as u32,
            (((addr >> 40) & 0xFF) as u32) | (0x32u32 << 20) | ((w_m1 & 0x3) << 30),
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
        assert_eq!(out[1], 0x80);
        assert_eq!(out[2], 0xFF);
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

        // 2) Decodificación BC1 (fmt=0x82) lineal 4x4: c0=0xF800 (rojo puro), c1=0x001F (azul puro), todos índice 0.
        let mut bc1_buf = vec![0u8; 512];
        let bc1_addr = ((bc1_buf.as_ptr() as usize) + 255) & !255;
        let bc1_off = bc1_addr - (bc1_buf.as_ptr() as usize);
        bc1_buf[bc1_off..bc1_off + 8].copy_from_slice(&[0x00, 0xF8, 0x1F, 0x00, 0x00, 0x00, 0x00, 0x00]);
        let _g_bc1 = ScopedGuestReadable::new(bc1_buf.as_ptr() as u64, bc1_buf.len());
        let bc1_dw = [
            ((bc1_addr as u64) >> 8) as u32,
            (((bc1_addr as u64) >> 40) as u32 & 0xFF) | (0x82u32 << 20) | ((3u32 & 0x3) << 30),
            ((3u32 >> 2) & 0x0FFF) | ((3u32 & 0x3FFF) << 14),
            (9u32 << 28) | 0x0FAC,
            0, 0, 0, 0,
        ];
        let bc1_desc = Rdna2ImageDesc::decode(bc1_dw).expect("T# BC1 valido");
        let mut bc1_rgba = vec![0u8; 4 * 4 * 4];
        let bc1_info = bc1_desc.decode_to_rgba8(&mut bc1_rgba, 4, 4).expect("decode BC1 ok");
        assert!(bc1_info.has_nonzero_pixels);
        assert_eq!((bc1_rgba[0], bc1_rgba[1], bc1_rgba[2], bc1_rgba[3]), (255, 0, 0, 255));

        // 3) Lectura exacta de T# en SRT > 256 B (offset 0x338 = dword 206) con RGBA16F (fmt=0x47).
        let mut fp16_buf = vec![0u8; 4096];
        let fp16_addr = ((fp16_buf.as_ptr() as usize) + 255) & !255;
        let fp16_off = fp16_addr - (fp16_buf.as_ptr() as usize);
        // 1.0 en half = 0x3C00 -> Reinhard(1.0)=0.5 -> ~128
        for i in 0..64usize {
            let p = fp16_off + i * 8;
            fp16_buf[p..p + 2].copy_from_slice(&0x3C00u16.to_le_bytes());
            fp16_buf[p + 2..p + 4].copy_from_slice(&0x0000u16.to_le_bytes());
            fp16_buf[p + 4..p + 6].copy_from_slice(&0x3C00u16.to_le_bytes());
            fp16_buf[p + 6..p + 8].copy_from_slice(&0x3C00u16.to_le_bytes());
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
}
