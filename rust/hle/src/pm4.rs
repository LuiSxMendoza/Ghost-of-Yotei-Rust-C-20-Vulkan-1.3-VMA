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

use crate::guest_heap::{ensure_guest_range_readable, ensure_guest_range_writable};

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
pub const REG_VGT_PRIMITIVE_TYPE: u32 = 0xC242;

// Programas de shader en espacio SH (offsets reales AMD RDNA2 / GFX10.3 verificados en
// `libSceAgc.sprx`; las direcciones de programa estan alineadas a 256 B, `addr >> 8`):
//   VS: 0x2C08/0x2C09 (off SH 0x008), HS: 0x2C88/0x2C89 (off 0x088),
//   PS: 0x2CC8/0x2CC9 (off 0x0C8), ES: 0x2D08/0x2D09 (off 0x108),
//   GS: 0x2D48/0x2D49 (off 0x148), CS: 0x2E0C/0x2E0D (off 0x20C).
pub const REG_SPI_SHADER_PGM_LO_VS: u32 = 0x2C08;
pub const REG_SPI_SHADER_PGM_HI_VS: u32 = 0x2C09;
pub const REG_SPI_SHADER_PGM_LO_HS: u32 = 0x2C88;
pub const REG_SPI_SHADER_PGM_HI_HS: u32 = 0x2C89;
pub const REG_SPI_SHADER_PGM_LO_PS: u32 = 0x2CC8;
pub const REG_SPI_SHADER_PGM_HI_PS: u32 = 0x2CC9;
pub const REG_SPI_SHADER_PGM_LO_ES: u32 = 0x2D08;
pub const REG_SPI_SHADER_PGM_HI_ES: u32 = 0x2D09;
pub const REG_SPI_SHADER_PGM_LO_GS: u32 = 0x2D48;
pub const REG_SPI_SHADER_PGM_HI_GS: u32 = 0x2D49;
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
}

/// Evento de computo capturado al decodificar `DISPATCH_DIRECT` / `DISPATCH_INDIRECT`.
#[derive(Debug, Clone, Copy, Default)]
pub struct Pm4DispatchEvent {
    pub submit_seq: u64,
    pub is_async_compute: bool,
    pub opcode: u8,
    pub groups_x: u32,
    pub groups_y: u32,
    pub groups_z: u32,
    pub cs_pgm: u64,
    pub matched_cs_shader: bool,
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
        self.shader_pgm_addr(REG_SPI_SHADER_PGM_LO_VS, REG_SPI_SHADER_PGM_HI_VS)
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
        let cb0_base = q.cb0_base_addr();
        let (cb0_w, cb0_h) = q.cb0_dimensions();
        let vs_pgm = q.vs_pgm();
        let ps_pgm = q.ps_pgm();
        let gs_pgm = q.gs_pgm();
        let hs_pgm = q.hs_pgm();
        let instance_count = q.num_instances.max(1);

        let matched_vs = vs_pgm != 0 && has_shader_fn(vs_pgm);
        let matched_ps = ps_pgm != 0 && has_shader_fn(ps_pgm);
        if matched_vs || matched_ps {
            self.matched_shader_draws = self.matched_shader_draws.saturating_add(1);
        }
        self.draw_count = self.draw_count.saturating_add(1);
        summary.draws_in_submit = summary.draws_in_submit.saturating_add(1);
        if cb0_base != 0 {
            self.last_cb0_base = cb0_base;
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
        if self.recent_draws.len() >= 64 {
            self.recent_draws.remove(0);
        }
        self.recent_draws.push(Pm4DrawEvent {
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
        let cs_pgm = if is_async_compute {
            self.acb_state.cs_pgm()
        } else {
            self.dcb_state.cs_pgm()
        };
        let matched_cs = cs_pgm != 0 && has_shader_fn(cs_pgm);
        if matched_cs {
            self.matched_shader_dispatches = self.matched_shader_dispatches.saturating_add(1);
        }
        self.dispatch_count = self.dispatch_count.saturating_add(1);
        summary.dispatches_in_submit = summary.dispatches_in_submit.saturating_add(1);
        if cs_pgm != 0 {
            self.last_cs_pgm = cs_pgm;
        }
        if self.recent_dispatches.len() >= 64 {
            self.recent_dispatches.remove(0);
        }
        self.recent_dispatches.push(Pm4DispatchEvent {
            submit_seq: self.submit_seq,
            is_async_compute,
            opcode,
            groups_x: gx,
            groups_y: gy,
            groups_z: gz,
            cs_pgm,
            matched_cs_shader: matched_cs,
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
                    // Guardamos pista de color si el relleno parece un clear de superficie (>= 64 KiB).
                    if count_usize >= 65536 {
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
}
