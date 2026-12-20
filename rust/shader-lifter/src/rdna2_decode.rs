//! Decodificador binario real para ISA AMD RDNA2 / GFX10.3 (PS5).
//!
//! Etapa 1 del shader lifter: convierte bytes en little-endian (instrucciones
//! de 32 y 64 bits, incluyendo literales inline de 32 bits cuando un operando
//! fuente vale `0xFF`) en una secuencia estructurada de [`DecodedInst`].
//! Nunca hace `panic` ante opcodes desconocidos o buffers truncados/desalineados.

use core::fmt;

/// Identificador de registro escalar (SGPR `s0..s105`).
pub type Sgpr = u8;

/// Identificador de registro vectorial (VGPR `v0..v255`).
pub type Vgpr = u8;

/// Operando fuente unificado en RDNA2 (codificacion de 8 bits para escalares
/// y de 9 bits para vectoriales donde `256..=511` representa `v0..v255`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SrcOperand {
    /// Registro escalar `s0..s105`.
    Sgpr(Sgpr),
    /// Registro vectorial `v0..v255`.
    Vgpr(Vgpr),
    /// Mitad baja/alta de VCC (`106` / `107`).
    VccLo,
    VccHi,
    /// Registro M0 (`124`).
    M0,
    /// Mitad baja/alta de EXEC (`126` / `127`).
    ExecLo,
    ExecHi,
    /// Constante entera inline (`0..=64` y `-1..=-16`).
    InlineInt(i32),
    /// Constante flotante inline estandar (representada en bits IEEE-754 f32).
    InlineFloatBits(u32),
    /// Banderas escalares especiales (`VCCZ`, `EXECZ`, `SCC`).
    Vccz,
    Execz,
    Scc,
    /// Literal de 32 bits que sigue inmediatamente a la instruccion (`src == 0xFF`).
    Literal32(u32),
    /// Cualquier otro codigo especial reservado.
    Special(u16),
}

impl SrcOperand {
    /// Decodifica un codigo de operando RDNA2 (8 bits para SOP o 9 bits para VOP).
    pub fn from_code(code: u16, literal: Option<u32>) -> Self {
        match code {
            0..=105 => Self::Sgpr(code as u8),
            106 => Self::VccLo,
            107 => Self::VccHi,
            124 => Self::M0,
            126 => Self::ExecLo,
            127 => Self::ExecHi,
            128..=192 => Self::InlineInt((code as i32) - 128),
            193..=208 => Self::InlineInt(-((code as i32) - 192)),
            240 => Self::InlineFloatBits(0.5f32.to_bits()),
            241 => Self::InlineFloatBits((-0.5f32).to_bits()),
            242 => Self::InlineFloatBits(1.0f32.to_bits()),
            243 => Self::InlineFloatBits((-1.0f32).to_bits()),
            244 => Self::InlineFloatBits(2.0f32.to_bits()),
            245 => Self::InlineFloatBits((-2.0f32).to_bits()),
            246 => Self::InlineFloatBits(4.0f32.to_bits()),
            247 => Self::InlineFloatBits((-4.0f32).to_bits()),
            // 1.0 / (2.0 * PI) en RDNA2 (valor exacto del hardware AMD).
            248 => Self::InlineFloatBits(0x3E22_F983),
            251 => Self::Vccz,
            252 => Self::Execz,
            253 => Self::Scc,
            255 => Self::Literal32(literal.unwrap_or(0)),
            256..=511 => Self::Vgpr((code - 256) as u8),
            other => Self::Special(other),
        }
    }

    /// Indica si el operando requiere leer una palabra literal de 32 bits (`0xFF`).
    #[inline]
    pub const fn uses_literal(code: u16) -> bool {
        code == 255
    }
}

/// Familia de instruccion RDNA2 para telemetria y diagnostico de opcodes no soportados.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstFamily {
    Sopp,
    Sopc,
    Sop1,
    Sop2,
    Sopk,
    Vop1,
    Vop2,
    Vop3,
    Vopc,
    Smem,
    Exp,
    Mubuf,
    Mtbuf,
    Mimg,
    Ds,
    Flat,
    Vintrp,
    Unknown,
}

/// Destino de exportacion de la instruccion `exp` en PS5 / RDNA2.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportTarget {
    /// Render target de color `mrt0..mrt7` (`target 0..=7`).
    Mrt(u8),
    /// Profundidad Z (`target 8`).
    MrtZ,
    /// Exportacion nula (`target 9`).
    Null,
    /// Posicion de vertice `pos0..pos3` (`target 12..=15`).
    Pos(u8),
    /// Parametro interpolado `param0..param31` (`target 32..=63`).
    Param(u8),
    /// Otro target reservado.
    Other(u8),
}

impl ExportTarget {
    /// Convierte los 6 bits de `TARGET` de una instruccion `EXP` a [`ExportTarget`].
    pub const fn from_raw(raw: u8) -> Self {
        match raw {
            0..=7 => Self::Mrt(raw),
            8 => Self::MrtZ,
            9 => Self::Null,
            12..=15 => Self::Pos(raw - 12),
            32..=63 => Self::Param(raw - 32),
            other => Self::Other(other),
        }
    }

    /// Convierte un [`ExportTarget`] a su valor de 6 bits.
    pub const fn to_raw(self) -> u8 {
        match self {
            Self::Mrt(i) => i & 0x7,
            Self::MrtZ => 8,
            Self::Null => 9,
            Self::Pos(i) => 12 + (i & 0x3),
            Self::Param(i) => 32 + (i & 0x1F),
            Self::Other(v) => v & 0x3F,
        }
    }
}

/// Operaciones escalares SOPP (sin operandos de registro, inmediato de 16 bits).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SoppOp {
    Nop,
    EndPgm,
    Branch,
    CBranchScc0,
    CBranchScc1,
    CBranchVccz,
    CBranchVccnz,
    WaitCnt,
    Other(u8),
}

/// Operaciones escalares unarias SOP1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sop1Op {
    MovB32,
    MovB64,
    NotB32,
    WqmB64,
    Other(u8),
}

/// Operaciones escalares binarias SOP2.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sop2Op {
    AddU32,
    SubU32,
    AddI32,
    SubI32,
    AndB32,
    OrB32,
    XorB32,
    LshlB32,
    LshrB32,
    MulI32,
    CselectB32,
    Other(u8),
}

/// Operaciones escalares con inmediato de 16 bits SOPK.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SopkOp {
    MovkI32,
    AddkI32,
    MulkI32,
    CmpkEqI32,
    Other(u8),
}

/// Comparaciones escalares SOPC (escriben resultado en SCC).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SopcOp {
    CmpEqI32,
    CmpLgI32,
    CmpGtI32,
    CmpGeI32,
    CmpLtI32,
    CmpLeI32,
    CmpEqU32,
    CmpLgU32,
    CmpGtU32,
    CmpGeU32,
    CmpLtU32,
    CmpLeU32,
    Other(u8),
}

/// Operaciones vectoriales unarias VOP1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Vop1Op {
    Nop,
    MovB32,
    CvtF32I32,
    CvtF32U32,
    CvtU32F32,
    CvtI32F32,
    ExpF32,
    LogF32,
    RcpF32,
    SqrtF32,
    SinF32,
    CosF32,
    Other(u8),
}

/// Operaciones vectoriales binarias VOP2.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Vop2Op {
    CndmaskB32,
    AddF32,
    SubF32,
    SubrevF32,
    MulF32,
    MinF32,
    MaxF32,
    LshrrevB32,
    LshlrevB32,
    AndB32,
    OrB32,
    XorB32,
    AddNcU32,
    SubNcU32,
    FmacF32,
    /// `v_fmamk_f32 vdst, src0, K, vsrc1` (op 33 en GFX10.3): `vdst = src0 * K + vsrc1`.
    FmamkF32,
    /// `v_fmaak_f32 vdst, src0, vsrc1, K` (op 34 en GFX10.3): `vdst = src0 * vsrc1 + K`.
    FmaakF32,
    /// `v_cvt_pkrtz_f16_f32` (op 47 en GFX10.3): empaqueta dos f32 a f16x2.
    CvtPkrtzF16F32,
    Other(u8),
}

/// Comparaciones vectoriales VOPC (escriben la mascara de resultado en VCC).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VopcOp {
    CmpLtF32,
    CmpEqF32,
    CmpLeF32,
    CmpGtF32,
    CmpNeqF32,
    CmpGeF32,
    CmpLtI32,
    CmpEqI32,
    CmpLeI32,
    CmpGtI32,
    CmpNeI32,
    CmpGeI32,
    CmpLtU32,
    CmpEqU32,
    CmpLeU32,
    CmpGtU32,
    CmpNeU32,
    CmpGeU32,
    Other(u8),
}

/// Operaciones vectoriales de 3 operandos VOP3 (64 bits en GFX10.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Vop3Op {
    FmaF32,
    AddF32,
    SubF32,
    MulF32,
    MinF32,
    MaxF32,
    Min3F32,
    Max3F32,
    CndmaskB32,
    MovB32,
    CvtPkrtzF16F32,
    MadU32,
    LshlAddU32,
    AddLshlU32,
    LshlOrB32,
    AndOrB32,
    Or3B32,
    Other(u16),
}

/// Operaciones de interpolacion de atributos en Pixel Shader (`VINTRP`, 32 bits en GFX10.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VintrpOp {
    P1F32,
    P2F32,
    MovF32,
    Other(u8),
}

/// Operaciones de muestreo/carga/escritura de imagen (`MIMG`, 64 bits + NSA en GFX10.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MimgOp {
    /// `image_load*` (opcodes 0..=7): carga directa de texel por coordenadas enteras (`OpImageFetch`).
    Load,
    /// `image_store*` (opcodes 8..=13): escritura UAV de texel (`OpImageWrite`).
    Store,
    /// `image_get_resinfo` (opcode 0x0E / 14): consulta dimensiones `(w, h, d, mips)` (`OpImageQuerySizeLod`).
    GetResInfo,
    Sample,
    SampleLz,
    /// Variantes de muestreo GFX10.3 (`image_sample_b/c/d/l/o/lz_o`, opcodes 33..=63).
    SampleExt(u8),
    Other(u8),
}

/// Operaciones de acceso a buffer descriptor `V#` (`MUBUF`, 64 bits en GFX10.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MubufOp {
    LoadDword,
    LoadDwordx2,
    LoadDwordx3,
    LoadDwordx4,
    StoreDword,
    StoreDwordx2,
    StoreDwordx4,
    Other(u8),
}

/// Operaciones de carga de memoria escalar SMEM (64 bits en GFX10.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SmemOp {
    LoadDword,
    LoadDwordx2,
    LoadDwordx4,
    LoadDwordx8,
    LoadDwordx16,
    BufferLoadDword,
    BufferLoadDwordx2,
    BufferLoadDwordx4,
    BufferLoadDwordx8,
    BufferLoadDwordx16,
    Other(u8),
}

impl SmemOp {
    /// Cantidad de dwords de 32 bits cargados por esta operacion SMEM.
    pub const fn dword_count(self) -> u8 {
        match self {
            Self::LoadDword | Self::BufferLoadDword => 1,
            Self::LoadDwordx2 | Self::BufferLoadDwordx2 => 2,
            Self::LoadDwordx4 | Self::BufferLoadDwordx4 => 4,
            Self::LoadDwordx8 | Self::BufferLoadDwordx8 => 8,
            Self::LoadDwordx16 | Self::BufferLoadDwordx16 => 16,
            Self::Other(_) => 1,
        }
    }
}

/// Representacion decodificada de una instruccion individual GFX10.3 / RDNA2.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecodedKind {
    Sopp {
        op: SoppOp,
        simm16: i16,
    },
    Sop1 {
        op: Sop1Op,
        sdst: Sgpr,
        ssrc0: SrcOperand,
    },
    Sop2 {
        op: Sop2Op,
        sdst: Sgpr,
        ssrc0: SrcOperand,
        ssrc1: SrcOperand,
    },
    Sopk {
        op: SopkOp,
        sdst: Sgpr,
        simm16: i16,
    },
    Sopc {
        op: SopcOp,
        ssrc0: SrcOperand,
        ssrc1: SrcOperand,
    },
    Vop1 {
        op: Vop1Op,
        vdst: Vgpr,
        src0: SrcOperand,
    },
    Vop2 {
        op: Vop2Op,
        vdst: Vgpr,
        src0: SrcOperand,
        vsrc1: Vgpr,
        /// Literal inline de 32 bits usado por `v_fmamk_f32` (op 33) y `v_fmaak_f32` (op 34).
        literal: Option<u32>,
    },
    Vopc {
        op: VopcOp,
        src0: SrcOperand,
        vsrc1: Vgpr,
    },
    Vop3 {
        op: Vop3Op,
        vdst: Vgpr,
        src0: SrcOperand,
        src1: SrcOperand,
        src2: SrcOperand,
        neg: u8,
        abs: u8,
    },
    Smem {
        op: SmemOp,
        sdata: Sgpr,
        sbase: Sgpr,
        offset: i32,
        soffset: u8,
    },
    Exp {
        target: ExportTarget,
        en_mask: u8,
        done: bool,
        compr: bool,
        vm: bool,
        vsrcs: [Vgpr; 4],
    },
    /// Interpolacion de parametros en Pixel Shader (`v_interp_p1/p2/mov_f32`).
    Vintrp {
        op: VintrpOp,
        vdst: Vgpr,
        attr: u8,
        attr_chan: u8,
        vsrc: Vgpr,
    },
    /// Acceso a textura `T#`/`S#` (`image_sample*`, `image_load`, `image_store`, `image_get_resinfo`).
    Mimg {
        op: MimgOp,
        dmask: u8,
        vdata: Vgpr,
        vaddr: Vgpr,
        /// Fase 18: segundo registro de coordenada (Y/V). En modo NSA (`nsa > 0`) proviene del
        /// byte 0 del tercer dword; en modo contiguo (`nsa == 0`) equivale a `vaddr + 1`.
        vaddr_y: Vgpr,
        srsrc: Sgpr,
        ssamp: Sgpr,
    },
    /// Acceso a buffer `V#` (`buffer_load_*`, `buffer_store_*`).
    Mubuf {
        op: MubufOp,
        vdata: Vgpr,
        vaddr: Vgpr,
        srsrc: Sgpr,
        offset: u16,
    },
    /// Operaciones empaquetadas 16-bit (`VOP3P`, 64 bits en GFX10.3, `0b110011`).
    Vop3p {
        raw_op: u8,
        vdst: Vgpr,
        src0: SrcOperand,
        src1: SrcOperand,
    },
    /// Acceso a memoria local compartida LDS/GDS (`DS`, 64 bits en GFX10.3, `0b110110`).
    Ds {
        raw_op: u8,
        vdst: Vgpr,
        addr: Vgpr,
        data0: Vgpr,
        offset: u16,
    },
    /// Acceso plano a memoria global/scratch (`FLAT`, 64 bits en GFX10.3, `0b110111`).
    Flat {
        raw_op: u8,
        vdst: Vgpr,
        addr: Vgpr,
        data: Vgpr,
        offset: u16,
    },
    /// Acceso tipado a buffer (`MTBUF`, 64 bits en GFX10.3, `0b111010`).
    Mtbuf {
        raw_op: u8,
        vdata: Vgpr,
        vaddr: Vgpr,
        srsrc: Sgpr,
        offset: u16,
    },
    /// Instruccion aun no implementada o bytes truncados (nunca hace panic).
    Unknown {
        family: InstFamily,
        word0: u32,
        word1: Option<u32>,
    },
}

/// Instruccion decodificada junto con su desplazamiento en bytes y tamano real.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedInst {
    pub offset: usize,
    pub byte_len: usize,
    pub kind: DecodedKind,
}

impl fmt::Display for DecodedInst {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "0x{:04X} ({}B): {:?}", self.offset, self.byte_len, self.kind)
    }
}

/// Estadisticas del proceso de decodificacion binaria.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DecodeStats {
    pub total_instructions: u32,
    pub unknown_opcodes: u32,
    pub truncated_tail_bytes: u32,
}

/// Resultado completo de decodificar un flujo RDNA2.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedProgram {
    pub instructions: Vec<DecodedInst>,
    pub stats: DecodeStats,
}

#[inline]
fn read_u32_le(bytes: &[u8], offset: usize) -> Option<u32> {
    let slice = bytes.get(offset..offset + 4)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

/// Decodifica una secuencia binaria de ISA RDNA2 / GFX10.3.
///
/// Maneja de forma segura instrucciones de 32 y 64 bits, literales inline `0xFF`,
/// opcodes no implementados y buffers truncados o desalineados sin hacer `panic`.
pub fn decode_rdna2(bytes: &[u8]) -> DecodedProgram {
    let mut instructions = Vec::new();
    let mut stats = DecodeStats::default();
    let mut offset = 0usize;

    while offset < bytes.len() {
        let Some(w0) = read_u32_le(bytes, offset) else {
            // Cola desalineada (< 4 bytes al final del flujo): se registra sin panic.
            let rem = bytes.len() - offset;
            let mut padded = [0u8; 4];
            padded[..rem].copy_from_slice(&bytes[offset..]);
            stats.truncated_tail_bytes += rem as u32;
            stats.unknown_opcodes += 1;
            stats.total_instructions += 1;
            instructions.push(DecodedInst {
                offset,
                byte_len: rem,
                kind: DecodedKind::Unknown {
                    family: InstFamily::Unknown,
                    word0: u32::from_le_bytes(padded),
                    word1: None,
                },
            });
            break;
        };

        let inst = decode_one(bytes, offset, w0);
        let is_endpgm = matches!(inst.kind, DecodedKind::Sopp { op: SoppOp::EndPgm, .. });
        if matches!(inst.kind, DecodedKind::Unknown { .. }) {
            stats.unknown_opcodes += 1;
        }
        stats.total_instructions += 1;
        offset += inst.byte_len;
        instructions.push(inst);
        // Detener la decodificacion al alcanzar `s_endpgm` (0xBF810000) para no
        // interpretar el padding `s_code_end` ni el footer de metadatos `sl00`/`barefoot`.
        if is_endpgm {
            break;
        }
    }

    DecodedProgram { instructions, stats }
}

fn decode_one(bytes: &[u8], offset: usize, w0: u32) -> DecodedInst {
    // 1) Familias escalares SOPP / SOPC / SOP1 / SOPK / SOP2 (prefijo bits[31:30] == 0b10).
    if (w0 >> 30) == 0b10 {
        let top9 = (w0 >> 23) & 0x1FF;
        if top9 == 0b10111_1111 {
            // SOPP: 32 bits, bits[31:23] == 0b101111111 (0xBF80_0000).
            let raw_op = ((w0 >> 16) & 0x7F) as u8;
            let simm16 = (w0 & 0xFFFF) as i16;
            let op = match raw_op {
                0 => SoppOp::Nop,
                1 => SoppOp::EndPgm,
                2 => SoppOp::Branch,
                4 => SoppOp::CBranchScc0,
                5 => SoppOp::CBranchScc1,
                6 => SoppOp::CBranchVccz,
                7 => SoppOp::CBranchVccnz,
                12 => SoppOp::WaitCnt,
                other => SoppOp::Other(other),
            };
            return DecodedInst {
                offset,
                byte_len: 4,
                kind: DecodedKind::Sopp { op, simm16 },
            };
        }

        if top9 == 0b10111_1110 {
            // SOPC: 32 bits (+ literal si ssrc0 == 0xFF o ssrc1 == 0xFF).
            let raw_op = ((w0 >> 16) & 0x7F) as u8;
            let ssrc1_code = ((w0 >> 8) & 0xFF) as u16;
            let ssrc0_code = (w0 & 0xFF) as u16;
            let has_lit = SrcOperand::uses_literal(ssrc0_code) || SrcOperand::uses_literal(ssrc1_code);
            let (lit, len) = read_optional_literal(bytes, offset + 4, has_lit);
            if has_lit && lit.is_none() {
                return truncated_inst(InstFamily::Sopc, offset, bytes.len() - offset, w0, None);
            }
            let op = match raw_op {
                0 => SopcOp::CmpEqI32,
                1 => SopcOp::CmpLgI32,
                2 => SopcOp::CmpGtI32,
                3 => SopcOp::CmpGeI32,
                4 => SopcOp::CmpLtI32,
                5 => SopcOp::CmpLeI32,
                6 => SopcOp::CmpEqU32,
                7 => SopcOp::CmpLgU32,
                8 => SopcOp::CmpGtU32,
                9 => SopcOp::CmpGeU32,
                10 => SopcOp::CmpLtU32,
                11 => SopcOp::CmpLeU32,
                other => SopcOp::Other(other),
            };
            return DecodedInst {
                offset,
                byte_len: len,
                kind: DecodedKind::Sopc {
                    op,
                    ssrc0: SrcOperand::from_code(ssrc0_code, lit),
                    ssrc1: SrcOperand::from_code(ssrc1_code, lit),
                },
            };
        }

        if top9 == 0b10111_1101 {
            // SOP1: 32 bits (+ literal si ssrc0 == 0xFF).
            let sdst = ((w0 >> 16) & 0x7F) as u8;
            let raw_op = ((w0 >> 8) & 0xFF) as u8;
            let ssrc0_code = (w0 & 0xFF) as u16;
            let has_lit = SrcOperand::uses_literal(ssrc0_code);
            let (lit, len) = read_optional_literal(bytes, offset + 4, has_lit);
            if has_lit && lit.is_none() {
                return truncated_inst(InstFamily::Sop1, offset, bytes.len() - offset, w0, None);
            }
            let op = match raw_op {
                3 => Sop1Op::MovB32,
                4 => Sop1Op::MovB64,
                7 => Sop1Op::NotB32,
                10 => Sop1Op::WqmB64,
                other => Sop1Op::Other(other),
            };
            return DecodedInst {
                offset,
                byte_len: len,
                kind: DecodedKind::Sop1 {
                    op,
                    sdst,
                    ssrc0: SrcOperand::from_code(ssrc0_code, lit),
                },
            };
        }

        if (w0 >> 28) == 0b1011 {
            // SOPK: bits[31:28] == 0b1011 (excluyendo SOP1/SOPC/SOPP ya tratados).
            let raw_op = ((w0 >> 23) & 0x1F) as u8;
            let sdst = ((w0 >> 16) & 0x7F) as u8;
            let simm16 = (w0 & 0xFFFF) as i16;
            let op = match raw_op {
                0 => SopkOp::MovkI32,
                3 => SopkOp::CmpkEqI32,
                15 => SopkOp::AddkI32,
                16 => SopkOp::MulkI32,
                other => SopkOp::Other(other),
            };
            // Nota: s_setreg_imm32_b32 (op 21 en GFX10) lleva literal extra de 32 bits.
            let has_lit = raw_op == 21;
            let (lit, len) = read_optional_literal(bytes, offset + 4, has_lit);
            if has_lit && lit.is_none() {
                return truncated_inst(InstFamily::Sopk, offset, bytes.len() - offset, w0, None);
            }
            return DecodedInst {
                offset,
                byte_len: len,
                kind: DecodedKind::Sopk { op, sdst, simm16 },
            };
        }

        // SOP2: bits[31:30] == 0b10 y no es 0b1011.
        let raw_op = ((w0 >> 23) & 0x7F) as u8;
        let sdst = ((w0 >> 16) & 0x7F) as u8;
        let ssrc1_code = ((w0 >> 8) & 0xFF) as u16;
        let ssrc0_code = (w0 & 0xFF) as u16;
        let has_lit = SrcOperand::uses_literal(ssrc0_code) || SrcOperand::uses_literal(ssrc1_code);
        let (lit, len) = read_optional_literal(bytes, offset + 4, has_lit);
        if has_lit && lit.is_none() {
            return truncated_inst(InstFamily::Sop2, offset, bytes.len() - offset, w0, None);
        }
        let op = match raw_op {
            0 => Sop2Op::AddU32,
            1 => Sop2Op::SubU32,
            2 => Sop2Op::AddI32,
            3 => Sop2Op::SubI32,
            10 => Sop2Op::CselectB32,
            14 => Sop2Op::AndB32,
            16 => Sop2Op::OrB32,
            18 => Sop2Op::XorB32,
            26 => Sop2Op::LshlB32,
            28 => Sop2Op::LshrB32,
            36 => Sop2Op::MulI32,
            other => Sop2Op::Other(other),
        };
        return DecodedInst {
            offset,
            byte_len: len,
            kind: DecodedKind::Sop2 {
                op,
                sdst,
                ssrc0: SrcOperand::from_code(ssrc0_code, lit),
                ssrc1: SrcOperand::from_code(ssrc1_code, lit),
            },
        };
    }

    // 2) Familias vectoriales de 32 bits: VOP1, VOPC, VOP2 (bit 31 == 0).
    if (w0 >> 31) == 0 {
        let top7 = w0 >> 25;
        if top7 == 0b0111_111 {
            // VOP1: bits[31:25] == 0b0111111.
            let vdst = ((w0 >> 17) & 0xFF) as u8;
            let raw_op = ((w0 >> 9) & 0xFF) as u8;
            let src0_code = (w0 & 0x1FF) as u16;
            // En GFX10.3, src0 == 249 (SDWA), 250 (DPP) o 255 (literal) anaden 1 dword extra.
            let has_extra = SrcOperand::uses_literal(src0_code) || src0_code == 249 || src0_code == 250;
            let (lit, len) = read_optional_literal(bytes, offset + 4, has_extra);
            if has_extra && lit.is_none() {
                return truncated_inst(InstFamily::Vop1, offset, bytes.len() - offset, w0, None);
            }
            // Si es SDWA (src0 == 249), el verdadero operando fuente esta en bits[7:0] del dword extra.
            let resolved_src0 = if src0_code == 249 {
                let sdwa_src = (lit.unwrap_or(0) & 0xFF) as u16;
                SrcOperand::Vgpr(sdwa_src as u8)
            } else {
                SrcOperand::from_code(src0_code, lit)
            };
            let op = match raw_op {
                0 => Vop1Op::Nop,
                1 => Vop1Op::MovB32,
                5 => Vop1Op::CvtF32I32,
                6 => Vop1Op::CvtF32U32,
                7 => Vop1Op::CvtU32F32,
                8 => Vop1Op::CvtI32F32,
                37 => Vop1Op::ExpF32,
                39 => Vop1Op::LogF32,
                42 => Vop1Op::RcpF32,
                51 => Vop1Op::SqrtF32,
                53 => Vop1Op::SinF32,
                54 => Vop1Op::CosF32,
                other => Vop1Op::Other(other),
            };
            return DecodedInst {
                offset,
                byte_len: len,
                kind: DecodedKind::Vop1 {
                    op,
                    vdst,
                    src0: resolved_src0,
                },
            };
        }

        if top7 == 0b0111_110 {
            // VOPC: bits[31:25] == 0b0111110 (0x7C00_0000); escribe resultado en VCC.
            let raw_op = ((w0 >> 17) & 0xFF) as u8;
            let vsrc1 = ((w0 >> 9) & 0xFF) as u8;
            let src0_code = (w0 & 0x1FF) as u16;
            let has_extra = SrcOperand::uses_literal(src0_code) || src0_code == 249 || src0_code == 250;
            let (lit, len) = read_optional_literal(bytes, offset + 4, has_extra);
            if has_extra && lit.is_none() {
                return truncated_inst(InstFamily::Vopc, offset, bytes.len() - offset, w0, None);
            }
            let resolved_src0 = if src0_code == 249 {
                let sdwa_src = (lit.unwrap_or(0) & 0xFF) as u16;
                SrcOperand::from_code(sdwa_src, None)
            } else {
                SrcOperand::from_code(src0_code, lit)
            };
            let op = match raw_op {
                0x01 => VopcOp::CmpLtF32,
                0x02 => VopcOp::CmpEqF32,
                0x03 => VopcOp::CmpLeF32,
                0x04 => VopcOp::CmpGtF32,
                0x05 => VopcOp::CmpNeqF32,
                0x06 => VopcOp::CmpGeF32,
                0x81 => VopcOp::CmpLtI32,
                0x82 => VopcOp::CmpEqI32,
                0x83 => VopcOp::CmpLeI32,
                0x84 => VopcOp::CmpGtI32,
                0x85 => VopcOp::CmpNeI32,
                0x86 => VopcOp::CmpGeI32,
                0xC1 => VopcOp::CmpLtU32,
                0xC2 => VopcOp::CmpEqU32,
                0xC3 => VopcOp::CmpLeU32,
                0xC4 => VopcOp::CmpGtU32,
                0xC5 => VopcOp::CmpNeU32,
                0xC6 => VopcOp::CmpGeU32,
                other => VopcOp::Other(other),
            };
            return DecodedInst {
                offset,
                byte_len: len,
                kind: DecodedKind::Vopc {
                    op,
                    src0: resolved_src0,
                    vsrc1,
                },
            };
        }

        // VOP2: bit 31 == 0 y distinto de VOP1/VOPC.
        let raw_op = ((w0 >> 25) & 0x3F) as u8;
        let vdst = ((w0 >> 17) & 0xFF) as u8;
        let vsrc1 = ((w0 >> 9) & 0xFF) as u8;
        let src0_code = (w0 & 0x1FF) as u16;
        // En GFX10/RDNA2: v_fmamk_f32 (32/44), v_fmaak_f32 (33/45) y v_madak_f32 (34)
        // asi como los modificadores SDWA (249) / DPP (250) llevan siempre 1 dword extra.
        let has_lit = SrcOperand::uses_literal(src0_code)
            || src0_code == 249
            || src0_code == 250
            || matches!(raw_op, 32 | 33 | 34 | 44 | 45);
        let (lit, len) = read_optional_literal(bytes, offset + 4, has_lit);
        if has_lit && lit.is_none() {
            return truncated_inst(InstFamily::Vop2, offset, bytes.len() - offset, w0, None);
        }
        let resolved_src0 = if src0_code == 249 {
            let sdwa_src = (lit.unwrap_or(0) & 0xFF) as u16;
            SrcOperand::Vgpr(sdwa_src as u8)
        } else {
            SrcOperand::from_code(src0_code, lit)
        };
        let op = match raw_op {
            1 => Vop2Op::CndmaskB32,
            3 => Vop2Op::AddF32,
            4 => Vop2Op::SubF32,
            5 => Vop2Op::SubrevF32,
            8 => Vop2Op::MulF32,
            15 => Vop2Op::MinF32,
            16 => Vop2Op::MaxF32,
            22 => Vop2Op::LshrrevB32,
            26 => Vop2Op::LshlrevB32,
            27 => Vop2Op::AndB32,
            28 => Vop2Op::OrB32,
            29 => Vop2Op::XorB32,
            32 | 44 => Vop2Op::FmamkF32,
            33 | 34 | 45 => Vop2Op::FmaakF32,
            37 => Vop2Op::AddNcU32,
            38 => Vop2Op::SubNcU32,
            43 => Vop2Op::FmacF32,
            47 => Vop2Op::CvtPkrtzF16F32,
            other => Vop2Op::Other(other),
        };
        return DecodedInst {
            offset,
            byte_len: len,
            kind: DecodedKind::Vop2 {
                op,
                vdst,
                src0: resolved_src0,
                vsrc1,
                literal: lit,
            },
        };
    }

    // 3) Familias de 64 bits (bits[31:30] == 0b11).
    let top6 = (w0 >> 26) & 0x3F;

    // VINTRP es 32 bits en GFX10.3 (0b110010 = 0x32 -> 0xC800_0000).
    if top6 == 0b1100_10 {
        let vdst = ((w0 >> 18) & 0xFF) as u8;
        let raw_op = ((w0 >> 16) & 0x03) as u8;
        let attr = ((w0 >> 10) & 0x3F) as u8;
        let attr_chan = ((w0 >> 8) & 0x03) as u8;
        let vsrc = (w0 & 0xFF) as u8;
        let op = match raw_op {
            0 => VintrpOp::P1F32,
            1 => VintrpOp::P2F32,
            2 => VintrpOp::MovF32,
            other => VintrpOp::Other(other),
        };
        return DecodedInst {
            offset,
            byte_len: 4,
            kind: DecodedKind::Vintrp {
                op,
                vdst,
                attr,
                attr_chan,
                vsrc,
            },
        };
    }

    let Some(w1) = read_u32_le(bytes, offset + 4) else {
        let fam = classify_64bit_family(top6);
        return truncated_inst(fam, offset, bytes.len() - offset, w0, None);
    };

    match top6 {
        // EXP (64 bits, encoding 0xF8000000 -> top6 = 0b111110 = 0x3E).
        0b1111_10 => {
            let vm = ((w0 >> 12) & 1) != 0;
            let done = ((w0 >> 11) & 1) != 0;
            let compr = ((w0 >> 10) & 1) != 0;
            let target_raw = ((w0 >> 4) & 0x3F) as u8;
            let en_mask = (w0 & 0xF) as u8;
            let vsrc0 = (w1 & 0xFF) as u8;
            let vsrc1 = ((w1 >> 8) & 0xFF) as u8;
            let vsrc2 = ((w1 >> 16) & 0xFF) as u8;
            let vsrc3 = ((w1 >> 24) & 0xFF) as u8;
            DecodedInst {
                offset,
                byte_len: 8,
                kind: DecodedKind::Exp {
                    target: ExportTarget::from_raw(target_raw),
                    en_mask,
                    done,
                    compr,
                    vm,
                    vsrcs: [vsrc0, vsrc1, vsrc2, vsrc3],
                },
            }
        }

        // SMEM (64 bits en GFX10.3, top6 = 0b111101 -> 0xF4000000).
        0b1111_01 => {
            let raw_op = ((w0 >> 18) & 0xFF) as u8;
            let sdata = ((w0 >> 6) & 0x7F) as u8;
            let sbase = ((w0 & 0x3F) as u8).saturating_mul(2);
            let soffset = ((w1 >> 25) & 0x7F) as u8;
            // Offset de 21 bits con signo (extension de signo desde bit 20).
            let raw_off = (w1 & 0x1F_FFFF) as i32;
            let offset_signed = (raw_off << 11) >> 11;
            let op = match raw_op {
                0 => SmemOp::LoadDword,
                1 => SmemOp::LoadDwordx2,
                2 => SmemOp::LoadDwordx4,
                3 => SmemOp::LoadDwordx8,
                4 => SmemOp::LoadDwordx16,
                8 => SmemOp::BufferLoadDword,
                9 => SmemOp::BufferLoadDwordx2,
                10 => SmemOp::BufferLoadDwordx4,
                11 => SmemOp::BufferLoadDwordx8,
                12 => SmemOp::BufferLoadDwordx16,
                other => SmemOp::Other(other),
            };
            DecodedInst {
                offset,
                byte_len: 8,
                kind: DecodedKind::Smem {
                    op,
                    sdata,
                    sbase,
                    offset: offset_signed,
                    soffset,
                },
            }
        }

        // VOP3 (64 bits en GFX10.3, top6 = 0b110101 -> 0xD4000000).
        0b1101_01 => {
            let raw_op = ((w0 >> 16) & 0x3FF) as u16;
            let abs = ((w0 >> 8) & 0x7) as u8;
            let vdst = (w0 & 0xFF) as u8;

            let neg = ((w1 >> 29) & 0x7) as u8;
            let src2_code = ((w1 >> 18) & 0x1FF) as u16;
            let src1_code = ((w1 >> 9) & 0x1FF) as u16;
            let src0_code = (w1 & 0x1FF) as u16;

            let has_lit = SrcOperand::uses_literal(src0_code)
                || SrcOperand::uses_literal(src1_code)
                || SrcOperand::uses_literal(src2_code);
            let (lit, lit_total_after_w0) = if has_lit {
                match read_u32_le(bytes, offset + 8) {
                    Some(v) => (Some(v), 12),
                    None => {
                        return truncated_inst(
                            InstFamily::Vop3,
                            offset,
                            bytes.len() - offset,
                            w0,
                            Some(w1),
                        )
                    }
                }
            } else {
                (None, 8)
            };

            let op = match raw_op {
                0x141 | 0x14B => Vop3Op::FmaF32,
                // Promocion VOP2 -> VOP3 en GFX10 (0x100 + op VOP2).
                0x101 => Vop3Op::CndmaskB32,
                0x103 => Vop3Op::AddF32,
                0x104 => Vop3Op::SubF32,
                0x108 => Vop3Op::MulF32,
                0x10F => Vop3Op::MinF32,
                0x110 => Vop3Op::MaxF32,
                0x12F => Vop3Op::CvtPkrtzF16F32,
                0x148 | 0x169 => Vop3Op::MadU32,
                0x151 => Vop3Op::Min3F32,
                0x154 => Vop3Op::Max3F32,
                // Promocion VOP1 -> VOP3 en GFX10 (0x181 = v_mov_b32).
                0x181 => Vop3Op::MovB32,
                // Operaciones enteras 3-operandos GFX10.3 usadas en Compute/UI.
                0x345 => Vop3Op::LshlAddU32,
                0x346 => Vop3Op::AddLshlU32,
                0x347 => Vop3Op::LshlOrB32,
                0x371 => Vop3Op::AndOrB32,
                0x372 => Vop3Op::Or3B32,
                other => Vop3Op::Other(other),
            };
            DecodedInst {
                offset,
                byte_len: lit_total_after_w0,
                kind: DecodedKind::Vop3 {
                    op,
                    vdst,
                    src0: SrcOperand::from_code(src0_code, lit),
                    src1: SrcOperand::from_code(src1_code, lit),
                    src2: SrcOperand::from_code(src2_code, lit),
                    neg,
                    abs,
                },
            }
        }

        // MIMG (64 bits + nsa*4 en GFX10.3, top6 = 0b111100 -> 0xF0000000).
        0b1111_00 => {
            let raw_op = ((w0 >> 18) & 0xFF) as u8;
            let dmask = ((w0 >> 8) & 0x0F) as u8;
            let nsa = ((w0 >> 1) & 0x03) as usize;
            let vaddr = (w1 & 0xFF) as u8;
            // Fase 18: en GFX10.3, cuando `nsa > 0` (Non-Sequential Address), el segundo VGPR
            // de dirección (coordenada Y/V) está codificado en los bits [7:0] del dword `offset+8`.
            let vaddr_y = if nsa > 0 {
                read_u32_le(bytes, offset + 8)
                    .map(|w2| (w2 & 0xFF) as u8)
                    .unwrap_or_else(|| vaddr.saturating_add(1))
            } else {
                vaddr.saturating_add(1)
            };
            let vdata = ((w1 >> 8) & 0xFF) as u8;
            let srsrc = (((w1 >> 16) & 0x1F) as u8).saturating_mul(4);
            let ssamp = (((w1 >> 21) & 0x1F) as u8).saturating_mul(4);
            let op = match raw_op {
                0..=7 => MimgOp::Load,
                8..=13 => MimgOp::Store,
                // En RDNA2 / GFX10.3, opcode 0x0E (14) es `image_get_resinfo`, no `image_store`.
                14 => MimgOp::GetResInfo,
                32 => MimgOp::Sample,
                39 => MimgOp::SampleLz,
                33..=63 => MimgOp::SampleExt(raw_op),
                other => MimgOp::Other(other),
            };
            let total_len = (8 + nsa * 4).min(bytes.len().saturating_sub(offset));
            DecodedInst {
                offset,
                byte_len: total_len.max(8),
                kind: DecodedKind::Mimg {
                    op,
                    dmask,
                    vdata,
                    vaddr,
                    vaddr_y,
                    srsrc,
                    ssamp,
                },
            }
        }

        // MUBUF (64 bits en GFX10.3, top6 = 0b111000 -> 0xE0000000).
        0b1110_00 => {
            let raw_op = ((w0 >> 18) & 0x7F) as u8;
            let off = (w0 & 0x0FFF) as u16;
            let vaddr = (w1 & 0xFF) as u8;
            let vdata = ((w1 >> 8) & 0xFF) as u8;
            let srsrc = (((w1 >> 16) & 0x1F) as u8).saturating_mul(4);
            let op = match raw_op {
                0..=3 | 12 => MubufOp::LoadDword,
                13 => MubufOp::LoadDwordx2,
                14 => MubufOp::LoadDwordx3,
                15 => MubufOp::LoadDwordx4,
                4..=7 | 28 => MubufOp::StoreDword,
                29 => MubufOp::StoreDwordx2,
                30 | 31 => MubufOp::StoreDwordx4,
                other => MubufOp::Other(other),
            };
            DecodedInst {
                offset,
                byte_len: 8,
                kind: DecodedKind::Mubuf {
                    op,
                    vdata,
                    vaddr,
                    srsrc,
                    offset: off,
                },
            }
        }

        // VOP3P (64 bits + literal opcional en GFX10.3, top6 = 0b110011 -> 0xCC000000).
        0b1100_11 => {
            let raw_op = ((w0 >> 16) & 0x7F) as u8;
            let vdst = (w0 & 0xFF) as u8;
            let src0_code = (w1 & 0x1FF) as u16;
            let src1_code = ((w1 >> 9) & 0x1FF) as u16;
            let src2_code = ((w1 >> 18) & 0x1FF) as u16;
            let has_lit = SrcOperand::uses_literal(src0_code)
                || SrcOperand::uses_literal(src1_code)
                || SrcOperand::uses_literal(src2_code);
            let (lit, byte_len) = if has_lit {
                match read_u32_le(bytes, offset + 8) {
                    Some(v) => (Some(v), 12),
                    None => {
                        return truncated_inst(
                            InstFamily::Vop3,
                            offset,
                            bytes.len() - offset,
                            w0,
                            Some(w1),
                        )
                    }
                }
            } else {
                (None, 8)
            };
            DecodedInst {
                offset,
                byte_len,
                kind: DecodedKind::Vop3p {
                    raw_op,
                    vdst,
                    src0: SrcOperand::from_code(src0_code, lit),
                    src1: SrcOperand::from_code(src1_code, lit),
                },
            }
        }

        // DS / LDS (64 bits en GFX10.3, top6 = 0b110110 -> 0xD8000000).
        0b1101_10 => {
            let raw_op = ((w0 >> 18) & 0xFF) as u8;
            let off = (w0 & 0xFFFF) as u16;
            let addr = (w1 & 0xFF) as u8;
            let data0 = ((w1 >> 8) & 0xFF) as u8;
            let vdst = ((w1 >> 24) & 0xFF) as u8;
            DecodedInst {
                offset,
                byte_len: 8,
                kind: DecodedKind::Ds {
                    raw_op,
                    vdst,
                    addr,
                    data0,
                    offset: off,
                },
            }
        }

        // FLAT / GLOBAL / SCRATCH (64 bits en GFX10.3, top6 = 0b110111 -> 0xDC000000).
        0b1101_11 => {
            let raw_op = ((w0 >> 18) & 0x7F) as u8;
            let off = (w0 & 0x0FFF) as u16;
            let addr = (w1 & 0xFF) as u8;
            let data = ((w1 >> 8) & 0xFF) as u8;
            let vdst = ((w1 >> 24) & 0xFF) as u8;
            DecodedInst {
                offset,
                byte_len: 8,
                kind: DecodedKind::Flat {
                    raw_op,
                    vdst,
                    addr,
                    data,
                    offset: off,
                },
            }
        }

        // MTBUF (64 bits en GFX10.3, top6 = 0b111010 -> 0xE8000000).
        0b1110_10 => {
            let raw_op = ((w0 >> 15) & 0x0F) as u8;
            let off = (w0 & 0x0FFF) as u16;
            let vaddr = (w1 & 0xFF) as u8;
            let vdata = ((w1 >> 8) & 0xFF) as u8;
            let srsrc = (((w1 >> 16) & 0x1F) as u8).saturating_mul(4);
            DecodedInst {
                offset,
                byte_len: 8,
                kind: DecodedKind::Mtbuf {
                    raw_op,
                    vdata,
                    vaddr,
                    srsrc,
                    offset: off,
                },
            }
        }

        // Otras familias de 64 bits reconocidas estructuralmente como Unknown seguro.
        other => DecodedInst {
            offset,
            byte_len: 8,
            kind: DecodedKind::Unknown {
                family: classify_64bit_family(other),
                word0: w0,
                word1: Some(w1),
            },
        },
    }
}

fn read_optional_literal(bytes: &[u8], lit_offset: usize, has_lit: bool) -> (Option<u32>, usize) {
    if !has_lit {
        return (None, 4);
    }
    match read_u32_le(bytes, lit_offset) {
        Some(v) => (Some(v), 8),
        None => (None, 4),
    }
}

fn truncated_inst(
    family: InstFamily,
    offset: usize,
    rem_len: usize,
    w0: u32,
    w1: Option<u32>,
) -> DecodedInst {
    DecodedInst {
        offset,
        byte_len: rem_len.max(4),
        kind: DecodedKind::Unknown {
            family,
            word0: w0,
            word1: w1,
        },
    }
}

const fn classify_64bit_family(top6: u32) -> InstFamily {
    match top6 {
        0b1111_10 => InstFamily::Exp,
        0b1111_01 => InstFamily::Smem,
        0b1101_01 => InstFamily::Vop3,
        0b1110_00 => InstFamily::Mubuf,
        0b1110_10 => InstFamily::Mtbuf,
        0b1111_00 => InstFamily::Mimg,
        0b1101_10 => InstFamily::Ds,
        0b1101_11 => InstFamily::Flat,
        _ => InstFamily::Unknown,
    }
}
