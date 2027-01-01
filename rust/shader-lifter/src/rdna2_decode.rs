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
    /// Primitiva NGG (`target 20`).
    Prim,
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
            20 => Self::Prim,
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
            Self::Prim => 20,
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
    CBranchExecz,
    CBranchExecnz,
    Barrier,
    WaitCnt,
    SendMsg,
    Other(u8),
}

/// Operaciones escalares unarias SOP1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sop1Op {
    MovB32,
    MovB64,
    NotB32,
    NotB64,
    WqmB64,
    AndSaveexecB64,
    OrSaveexecB64,
    XorSaveexecB64,
    Andn2SaveexecB64,
    AndSaveexecB32,
    OrSaveexecB32,
    XorSaveexecB32,
    Andn2SaveexecB32,
    Orn2SaveexecB64,
    /// Fase 26 (ABI v31): `s_getpc_b64` (op 0x1F / 31 en GFX10.3).
    GetpcB64,
    Other(u8),
}

/// Operaciones escalares binarias SOP2.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sop2Op {
    AddU32,
    SubU32,
    AddI32,
    SubI32,
    /// Fase 26 (ABI v31): `s_addc_u32` (op 0x04 en GFX10.3).
    AddcU32,
    SubbU32,
    MinI32,
    MinU32,
    MaxI32,
    MaxU32,
    AndB32,
    AndB64,
    OrB32,
    OrB64,
    XorB32,
    XorB64,
    Andn2B32,
    Andn2B64,
    Orn2B32,
    Orn2B64,
    NandB32,
    NandB64,
    NorB32,
    NorB64,
    XnorB32,
    XnorB64,
    LshlB32,
    LshrB32,
    LshrB64,
    AshrI32,
    BfmB32,
    MulI32,
    BfeU32,
    BfeI32,
    BfeU64,
    AbsdiffI32,
    Lshl1AddU32,
    Lshl2AddU32,
    Lshl3AddU32,
    Lshl4AddU32,
    PackLlB32B16,
    PackLhB32B16,
    PackHhB32B16,
    CselectB32,
    CselectB64,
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
    Bitcmp1B32,
    CmpEqU64,
    CmpLgU64,
    Other(u8),
}

/// Operaciones vectoriales unarias VOP1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Vop1Op {
    Nop,
    MovB32,
    ReadfirstlaneB32,
    MovrelsB32,
    CvtF32I32,
    CvtF32U32,
    CvtU32F32,
    CvtI32F32,
    CvtF32F16,
    CvtFlrI32F32,
    /// Fase 26 (ABI v31): `v_cvt_f32_ubyte0..3` (ops 0x11..0x14 en GFX10.3).
    CvtF32Ubyte0,
    CvtF32Ubyte1,
    CvtF32Ubyte2,
    CvtF32Ubyte3,
    FractF32,
    TruncF32,
    CeilF32,
    RndneF32,
    FloorF32,
    ExpF32,
    LogF32,
    RcpF32,
    RsqF32,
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
    MulU32U24,
    MinF32,
    MaxF32,
    MinI32,
    MaxI32,
    MinU32,
    MaxU32,
    LshrrevB32,
    AshrrevI32,
    LshlrevB32,
    AndB32,
    OrB32,
    XorB32,
    MacF32,
    AddNcU32,
    SubNcU32,
    SubrevNcU32,
    AddCoCiU32,
    FmacF32,
    /// `v_fmamk_f32 vdst, src0, K, vsrc1` (op 33 en GFX10.3): `vdst = src0 * K + vsrc1`.
    FmamkF32,
    /// `v_fmaak_f32 vdst, src0, vsrc1, K` (op 34 en GFX10.3): `vdst = src0 * vsrc1 + K`.
    FmaakF32,
    /// `v_cvt_pkrtz_f16_f32` (op 47 en GFX10.3): empaqueta dos f32 a f16x2.
    CvtPkrtzF16F32,
    Other(u8),
}

/// Comparaciones vectoriales VOPC (escriben la mascara de resultado en VCC o SDST/EXEC).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VopcOp {
    CmpFF32,
    CmpLtF32,
    CmpEqF32,
    CmpLeF32,
    CmpGtF32,
    CmpNeqF32,
    CmpGeF32,
    CmpOF32,
    CmpUF32,
    CmpNgeF32,
    CmpNlgF32,
    CmpNgtF32,
    CmpNleF32,
    CmpNeqUnordF32,
    CmpNltF32,
    CmpTF32,
    CmpClassF32,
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
    Med3F32,
    Med3I32,
    Med3U32,
    /// Fase 29 (ABI v32): `v_sad_u32` (op 0x15D en GFX10.3): `abs(src0 - src1) + src2`.
    SadU32,
    CmpGtU64,
    AddCoU32,
    AddCoCiU32,
    MacF32,
    CndmaskB32,
    MovB32,
    CvtPkrtzF16F32,
    MadU32U24,
    BfeU32,
    BfeI32,
    BfiB32,
    MulLoU32,
    /// Fase 26 (ABI v31): `v_mul_hi_u32` (op 0x16C en GFX10.3).
    MulHiU32,
    XadU32,
    LshlAddU32,
    AddLshlU32,
    ReadlaneB32,
    BcntU32B32,
    MbcntLoU32B32,
    MbcntHiU32B32,
    Add3U32,
    LshlOrB32,
    AndOrB32,
    Or3B32,
    Xor3B32,
    Permlanex16B32,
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
    /// Fase 24 (ABI v23): `image_sample_l` (0x24): muestreo con LOD explicito `(u, v, lod)`.
    SampleL,
    /// Fase 26 (ABI v25): `image_sample_d` (0x22): muestreo con gradientes explicitos; en `rdna2_decode`
    /// `(vaddr, vaddr_y, vaddr_z)` ya apuntan a `(u, v[, w])` tras saltar los gradientes `dPdx/dPdy`.
    SampleD,
    /// Fase 26 (ABI v25): `image_sample_c_lz` (0x2f): muestreo con comparacion (`zcompare` en `vaddr`,
    /// `(u, v)` en `(vaddr_y, vaddr_z)`).
    SampleCLz,
    /// Fase 24 (ABI v23): `image_sample_lz_o` (0x37): muestreo LOD 0 con offset entero empaquetado en `vaddr[0]`.
    SampleLzO,
    /// Fase 19: `image_gather4_lz` (0x47) y su variante con offset `image_gather4_lz_o` (0x57):
    /// recolecta 4 texels alrededor de `(u, v)` con LOD 0 (`OpImageGather`).
    Gather4Lz,
    /// Fase 24 (ABI v23): `image_gather4_c_lz` (0x4f): gather con comparacion (`zcompare` en `vaddr[0]`, `(u, v)` en `(vaddr_y, vaddr_z)`).
    Gather4CLz,
    /// Fase 24 (ABI v23): `image_atomic_fmax` (0x1f): reconocido explicitamente (no-op seguro sin `VK_EXT_shader_atomic_float`).
    AtomicFmax,
    /// Variantes de muestreo GFX10.3 (`image_sample_b/c/d/l/o/lz_o`, opcodes 33..=63).
    SampleExt(u8),
    Other(u8),
}

/// Operaciones de acceso a buffer descriptor `V#` (`MUBUF`, 64 bits en GFX10.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MubufOp {
    LoadFormatX,
    LoadFormatXy,
    LoadFormatXyz,
    LoadFormatXyzw,
    StoreFormatX,
    StoreFormatXy,
    StoreFormatXyz,
    StoreFormatXyzw,
    LoadUbyte,
    LoadSbyte,
    LoadUshort,
    LoadSshort,
    LoadDword,
    LoadDwordx2,
    LoadDwordx3,
    LoadDwordx4,
    StoreDword,
    StoreDwordx2,
    StoreDwordx3,
    StoreDwordx4,
    AtomicSwap,
    AtomicCmpswap,
    AtomicAdd,
    AtomicSub,
    AtomicSmin,
    AtomicUmin,
    AtomicSmax,
    AtomicUmax,
    AtomicAnd,
    AtomicOr,
    AtomicXor,
    AtomicInc,
    AtomicDec,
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
        neg: bool,
        abs: bool,
        clamp: bool,
        /// Modificador de salida SDWA (`w1[15:14]`): 0=none, 1=*2.0, 2=*4.0, 3=*0.5.
        omod: u8,
        /// Control DPP (`w1[16:8]`) cuando `src0 == 250` (p. ej. `quad_perm` `0x00`/`0x55`).
        dpp_ctrl: Option<u16>,
    },
    Vop2 {
        op: Vop2Op,
        vdst: Vgpr,
        src0: SrcOperand,
        src1: SrcOperand,
        neg: u8,
        abs: u8,
        clamp: bool,
        /// Modificador de salida SDWA (`w1[15:14]`): 0=none, 1=*2.0, 2=*4.0, 3=*0.5.
        omod: u8,
        /// Control DPP (`w1[16:8]`) cuando `src0 == 250`.
        dpp_ctrl: Option<u16>,
        /// Literal inline de 32 bits usado por `v_fmamk_f32` (op 33) y `v_fmaak_f32` (op 34).
        literal: Option<u32>,
        /// SDWA `src1_sel == WORD_0 (4)` con `src1_sext == 1` (usado p. ej. por `v_add_co_ci_u32_sdwa`).
        sdwa_src1_word0_sext: bool,
    },
    Vopc {
        op: VopcOp,
        src0: SrcOperand,
        src1: SrcOperand,
        neg: u8,
        abs: u8,
        sdst: Option<Sgpr>,
        exec_write: bool,
    },
    Vop3 {
        op: Vop3Op,
        vdst: Vgpr,
        /// Destino escalar de carry en instrucciones VOP3b (`v_add_co_u32`, `v_add_co_ci_u32_e64`).
        sdst: Sgpr,
        src0: SrcOperand,
        src1: SrcOperand,
        src2: SrcOperand,
        neg: u8,
        abs: u8,
        clamp: bool,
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
        /// Dimensión RDNA2/GFX10.3 (`(w0 >> 3) & 7`): 0=1D, 1=2D, 2=3D (`SQ_RSRC_IMG_3D`).
        dim: u8,
        dmask: u8,
        vdata: Vgpr,
        vaddr: Vgpr,
        /// Fase 18: segundo registro de coordenada (Y/V). En modo NSA (`nsa > 0`) proviene del
        /// byte 0 del tercer dword; en modo contiguo (`nsa == 0`) equivale a `vaddr + 1`.
        vaddr_y: Vgpr,
        /// Fase 19 (ABI v18): tercer registro de coordenada (Z/W) para `SQ_RSRC_IMG_3D` (`dim=2`).
        /// En modo NSA (`nsa > 0`) proviene del byte 1 de `w2`; en modo contiguo equivale a `vaddr + 2`.
        vaddr_z: Vgpr,
        srsrc: Sgpr,
        ssamp: Sgpr,
    },
    /// Acceso a buffer `V#` (`buffer_load_*`, `buffer_store_*`, `buffer_atomic_*`).
    Mubuf {
        op: MubufOp,
        vdata: Vgpr,
        vaddr: Vgpr,
        srsrc: Sgpr,
        soffset: Sgpr,
        offset: u16,
        offen: bool,
        idxen: bool,
        glc: bool,
    },
    /// Operaciones empaquetadas 16-bit y mixtas (`VOP3P`, 64 bits en GFX10.3, `0b110011`).
    Vop3p {
        raw_op: u8,
        vdst: Vgpr,
        src0: SrcOperand,
        src1: SrcOperand,
        src2: SrcOperand,
        op_sel: u8,
        op_sel_hi: u8,
        neg_lo: u8,
        neg_hi: u8,
        clamp: bool,
    },
    /// Acceso a memoria local compartida LDS/GDS (`DS`, 64 bits en GFX10.3, `0b110110`).
    Ds {
        raw_op: u8,
        gds: bool,
        vdst: Vgpr,
        addr: Vgpr,
        data0: Vgpr,
        /// Fase 21 (ABI v20): segundo registro de datos (`w1[23:16]`) para `DS_WRITE2_B32` (`0x0e`).
        data1: Vgpr,
        /// Offset de direccion (`w0[7:0]` = `off0`). En operaciones de 2 elementos (`0x0e`/`0x37`) el segundo offset es `w0[15:8]` (`off1`).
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
    /// Copia cruda del bytecode ISA original para resolver tablas constantes PC-relativas (`s_getpc_b64`).
    pub raw_bytes: Vec<u8>,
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

    DecodedProgram {
        instructions,
        stats,
        raw_bytes: bytes.to_vec(),
    }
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
                8 => SoppOp::CBranchExecz,
                9 => SoppOp::CBranchExecnz,
                10 => SoppOp::Barrier,
                12 => SoppOp::WaitCnt,
                16 => SoppOp::SendMsg,
                // GFX10.3 `s_inst_prefetch` (0x20): hint no-op.
                32 => SoppOp::Nop,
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
                13 => SopcOp::Bitcmp1B32,
                18 => SopcOp::CmpEqU64,
                19 => SopcOp::CmpLgU64,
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
                8 => Sop1Op::NotB64,
                10 => Sop1Op::WqmB64,
                // Fase 26 (ABI v31): `s_getpc_b64` (0x1F = 31).
                31 => Sop1Op::GetpcB64,
                // Opcodes GFX10.3 verificados en vivo sobre binarios PS5 (p. ej. 0x24 en cs_800036ed00).
                36 => Sop1Op::AndSaveexecB64,
                37 => Sop1Op::OrSaveexecB64,
                38 => Sop1Op::XorSaveexecB64,
                39 => Sop1Op::Andn2SaveexecB64,
                40 => Sop1Op::Orn2SaveexecB64,
                60 => Sop1Op::AndSaveexecB32,
                61 => Sop1Op::OrSaveexecB32,
                62 => Sop1Op::XorSaveexecB32,
                63 => Sop1Op::Andn2SaveexecB32,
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
        // Opcodes verificados contra LLVM AMDGPU `SOP2_Real_*gfx10*` (SOPInstructions.td).
        let op = match raw_op {
            0x00 => Sop2Op::AddU32,
            0x01 => Sop2Op::SubU32,
            0x02 => Sop2Op::AddI32,
            0x03 => Sop2Op::SubI32,
            0x04 => Sop2Op::AddcU32,
            0x05 => Sop2Op::SubbU32,
            0x06 => Sop2Op::MinI32,
            0x07 => Sop2Op::MinU32,
            0x08 => Sop2Op::MaxI32,
            0x09 => Sop2Op::MaxU32,
            0x0A => Sop2Op::CselectB32,
            0x0B => Sop2Op::CselectB64,
            0x0E => Sop2Op::AndB32,
            0x0F => Sop2Op::AndB64,
            0x10 => Sop2Op::OrB32,
            0x11 => Sop2Op::OrB64,
            0x12 => Sop2Op::XorB32,
            0x13 => Sop2Op::XorB64,
            0x14 => Sop2Op::Andn2B32,
            0x15 => Sop2Op::Andn2B64,
            0x16 => Sop2Op::Orn2B32,
            0x17 => Sop2Op::Orn2B64,
            0x18 => Sop2Op::NandB32,
            0x19 => Sop2Op::NandB64,
            0x1A => Sop2Op::NorB32,
            0x1B => Sop2Op::NorB64,
            0x1C => Sop2Op::XnorB32,
            0x1D => Sop2Op::XnorB64,
            0x1E => Sop2Op::LshlB32,
            0x20 => Sop2Op::LshrB32,
            0x21 => Sop2Op::LshrB64,
            0x22 => Sop2Op::AshrI32,
            0x24 => Sop2Op::BfmB32,
            0x26 => Sop2Op::MulI32,
            0x27 => Sop2Op::BfeU32,
            0x28 => Sop2Op::BfeI32,
            0x29 => Sop2Op::BfeU64,
            0x2C => Sop2Op::AbsdiffI32,
            0x2E => Sop2Op::Lshl1AddU32,
            0x2F => Sop2Op::Lshl2AddU32,
            0x30 => Sop2Op::Lshl3AddU32,
            0x31 => Sop2Op::Lshl4AddU32,
            0x32 => Sop2Op::PackLlB32B16,
            0x33 => Sop2Op::PackLhB32B16,
            0x34 => Sop2Op::PackHhB32B16,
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
    let parse_sdwa_src = |code: u8, is_scalar: bool| -> SrcOperand {
        if is_scalar {
            SrcOperand::from_code(code as u16, None)
        } else {
            SrcOperand::Vgpr(code)
        }
    };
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
            // Si es SDWA (src0 == 249), w1 codifica src0 (bits[7:0]), clmp (bit 13), omod (bits[15:14]), neg (20), abs (21), s0 (23).
            let (resolved_src0, neg, abs, clamp, omod, dpp_ctrl) = if src0_code == 249 {
                let w1 = lit.unwrap_or(0);
                let sdwa_src = (w1 & 0xFF) as u8;
                let s0 = ((w1 >> 23) & 1) != 0;
                let neg = ((w1 >> 20) & 1) != 0;
                let abs = ((w1 >> 21) & 1) != 0;
                let clamp = ((w1 >> 13) & 1) != 0;
                let omod = ((w1 >> 14) & 0x3) as u8;
                (parse_sdwa_src(sdwa_src, s0), neg, abs, clamp, omod, None)
            } else if src0_code == 250 {
                // DPP: el verdadero src0 esta en bits[7:0], dpp_ctrl en bits[16:8], neg/abs en bits[20:21].
                let w1 = lit.unwrap_or(0);
                let dpp_ctrl = ((w1 >> 8) & 0x1FF) as u16;
                let neg = ((w1 >> 20) & 1) != 0;
                let abs = ((w1 >> 21) & 1) != 0;
                (SrcOperand::Vgpr((w1 & 0xFF) as u8), neg, abs, false, 0, Some(dpp_ctrl))
            } else {
                (SrcOperand::from_code(src0_code, lit), false, false, false, 0, None)
            };
            let op = match raw_op {
                0 => Vop1Op::Nop,
                1 => Vop1Op::MovB32,
                2 => Vop1Op::ReadfirstlaneB32,
                5 => Vop1Op::CvtF32I32,
                6 => Vop1Op::CvtF32U32,
                7 => Vop1Op::CvtU32F32,
                8 => Vop1Op::CvtI32F32,
                11 => Vop1Op::CvtF32F16,
                13 => Vop1Op::CvtFlrI32F32,
                17 => Vop1Op::CvtF32Ubyte0,
                18 => Vop1Op::CvtF32Ubyte1,
                19 => Vop1Op::CvtF32Ubyte2,
                20 => Vop1Op::CvtF32Ubyte3,
                32 => Vop1Op::FractF32,
                33 => Vop1Op::TruncF32,
                34 => Vop1Op::CeilF32,
                35 => Vop1Op::RndneF32,
                36 => Vop1Op::FloorF32,
                37 => Vop1Op::ExpF32,
                39 => Vop1Op::LogF32,
                42 => Vop1Op::RcpF32,
                46 => Vop1Op::RsqF32,
                51 => Vop1Op::SqrtF32,
                53 => Vop1Op::SinF32,
                54 => Vop1Op::CosF32,
                67 => Vop1Op::MovrelsB32,
                other => Vop1Op::Other(other),
            };
            return DecodedInst {
                offset,
                byte_len: len,
                kind: DecodedKind::Vop1 {
                    op,
                    vdst,
                    src0: resolved_src0,
                    neg,
                    abs,
                    clamp,
                    omod,
                    dpp_ctrl,
                },
            };
        }

        if top7 == 0b0111_110 {
            // VOPC: bits[31:25] == 0b0111110 (0x7C00_0000); escribe resultado en VCC, SDST (SDWA sd=1) o EXEC (V_CMPX).
            let raw_op = ((w0 >> 17) & 0xFF) as u8;
            let vsrc1 = ((w0 >> 9) & 0xFF) as u8;
            let src0_code = (w0 & 0x1FF) as u16;
            let has_extra = SrcOperand::uses_literal(src0_code) || src0_code == 249 || src0_code == 250;
            let (lit, len) = read_optional_literal(bytes, offset + 4, has_extra);
            if has_extra && lit.is_none() {
                return truncated_inst(InstFamily::Vopc, offset, bytes.len() - offset, w0, None);
            }
            let (resolved_src0, resolved_src1, neg, abs, sdst) = if src0_code == 249 {
                let w1 = lit.unwrap_or(0);
                let sdwa_src0 = (w1 & 0xFF) as u8;
                let s0 = ((w1 >> 23) & 1) != 0;
                let s1 = ((w1 >> 31) & 1) != 0;
                let neg0 = ((w1 >> 20) & 1) as u8;
                let abs0 = ((w1 >> 21) & 1) as u8;
                let neg1 = ((w1 >> 28) & 1) as u8;
                let abs1 = ((w1 >> 29) & 1) as u8;
                let sd = ((w1 >> 15) & 1) != 0;
                let sdst = if sd {
                    Some(((w1 >> 8) & 0x7F) as Sgpr)
                } else {
                    None
                };
                (
                    parse_sdwa_src(sdwa_src0, s0),
                    parse_sdwa_src(vsrc1, s1),
                    neg0 | (neg1 << 1),
                    abs0 | (abs1 << 1),
                    sdst,
                )
            } else if src0_code == 250 {
                let w1 = lit.unwrap_or(0);
                (
                    SrcOperand::Vgpr((w1 & 0xFF) as u8),
                    SrcOperand::Vgpr(vsrc1),
                    0,
                    0,
                    None,
                )
            } else {
                (
                    SrcOperand::from_code(src0_code, lit),
                    SrcOperand::Vgpr(vsrc1),
                    0,
                    0,
                    None,
                )
            };
            let decode_f32_cmp = |sub: u8| -> VopcOp {
                match sub {
                    0x00 => VopcOp::CmpFF32,
                    0x01 => VopcOp::CmpLtF32,
                    0x02 => VopcOp::CmpEqF32,
                    0x03 => VopcOp::CmpLeF32,
                    0x04 => VopcOp::CmpGtF32,
                    0x05 => VopcOp::CmpNeqF32,
                    0x06 => VopcOp::CmpGeF32,
                    0x07 => VopcOp::CmpOF32,
                    0x08 => VopcOp::CmpUF32,
                    0x09 => VopcOp::CmpNgeF32,
                    0x0A => VopcOp::CmpNlgF32,
                    0x0B => VopcOp::CmpNgtF32,
                    0x0C => VopcOp::CmpNleF32,
                    0x0D => VopcOp::CmpNeqUnordF32,
                    0x0E => VopcOp::CmpNltF32,
                    0x0F => VopcOp::CmpTF32,
                    other => VopcOp::Other(other),
                }
            };
            let (op, exec_write) = match raw_op {
                0x00..=0x0F => (decode_f32_cmp(raw_op), false),
                0x10..=0x1F => (decode_f32_cmp(raw_op & 0x0F), true),
                0x81 => (VopcOp::CmpLtI32, false),
                0x82 => (VopcOp::CmpEqI32, false),
                0x83 => (VopcOp::CmpLeI32, false),
                0x84 => (VopcOp::CmpGtI32, false),
                0x85 => (VopcOp::CmpNeI32, false),
                0x86 => (VopcOp::CmpGeI32, false),
                0x88 => (VopcOp::CmpClassF32, false),
                0x91 => (VopcOp::CmpLtI32, true),
                0x92 => (VopcOp::CmpEqI32, true),
                0x93 => (VopcOp::CmpLeI32, true),
                0x94 => (VopcOp::CmpGtI32, true),
                0x95 => (VopcOp::CmpNeI32, true),
                0x96 => (VopcOp::CmpGeI32, true),
                0x98 => (VopcOp::CmpClassF32, true),
                0xC1 => (VopcOp::CmpLtU32, false),
                0xC2 => (VopcOp::CmpEqU32, false),
                0xC3 => (VopcOp::CmpLeU32, false),
                0xC4 => (VopcOp::CmpGtU32, false),
                0xC5 => (VopcOp::CmpNeU32, false),
                0xC6 => (VopcOp::CmpGeU32, false),
                0xD1 => (VopcOp::CmpLtU32, true),
                0xD2 => (VopcOp::CmpEqU32, true),
                0xD3 => (VopcOp::CmpLeU32, true),
                0xD4 => (VopcOp::CmpGtU32, true),
                0xD5 => (VopcOp::CmpNeU32, true),
                0xD6 => (VopcOp::CmpGeU32, true),
                other => (VopcOp::Other(other), false),
            };
            return DecodedInst {
                offset,
                byte_len: len,
                kind: DecodedKind::Vopc {
                    op,
                    src0: resolved_src0,
                    src1: resolved_src1,
                    neg,
                    abs,
                    sdst,
                    exec_write,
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
        let (resolved_src0, resolved_src1, neg, abs, clamp, omod, dpp_ctrl, sdwa_src1_word0_sext) = if src0_code == 249 {
            let w1 = lit.unwrap_or(0);
            let sdwa_src0 = (w1 & 0xFF) as u8;
            let s0 = ((w1 >> 23) & 1) != 0;
            let s1 = ((w1 >> 31) & 1) != 0;
            let neg0 = ((w1 >> 20) & 1) as u8;
            let abs0 = ((w1 >> 21) & 1) as u8;
            let neg1 = ((w1 >> 28) & 1) as u8;
            let abs1 = ((w1 >> 29) & 1) as u8;
            let clamp = ((w1 >> 13) & 1) != 0;
            let omod = ((w1 >> 14) & 0x3) as u8;
            let src1_sel = (w1 >> 24) & 0x7;
            let src1_sext = ((w1 >> 27) & 1) != 0;
            (
                parse_sdwa_src(sdwa_src0, s0),
                parse_sdwa_src(vsrc1, s1),
                neg0 | (neg1 << 1),
                abs0 | (abs1 << 1),
                clamp,
                omod,
                None,
                src1_sel == 4 && src1_sext,
            )
        } else if src0_code == 250 {
            let w1 = lit.unwrap_or(0);
            let dpp_ctrl = ((w1 >> 8) & 0x1FF) as u16;
            let neg0 = ((w1 >> 20) & 1) as u8;
            let abs0 = ((w1 >> 21) & 1) as u8;
            let neg1 = ((w1 >> 22) & 1) as u8;
            let abs1 = ((w1 >> 23) & 1) as u8;
            (
                SrcOperand::Vgpr((w1 & 0xFF) as u8),
                SrcOperand::Vgpr(vsrc1),
                neg0 | (neg1 << 1),
                abs0 | (abs1 << 1),
                false,
                0,
                Some(dpp_ctrl),
                false,
            )
        } else {
            (
                SrcOperand::from_code(src0_code, lit),
                SrcOperand::Vgpr(vsrc1),
                0,
                0,
                false,
                0,
                None,
                false,
            )
        };
        let op = match raw_op {
            1 => Vop2Op::CndmaskB32,
            3 => Vop2Op::AddF32,
            4 => Vop2Op::SubF32,
            5 => Vop2Op::SubrevF32,
            8 => Vop2Op::MulF32,
            11 => Vop2Op::MulU32U24,
            15 => Vop2Op::MinF32,
            16 => Vop2Op::MaxF32,
            17 => Vop2Op::MinI32,
            18 => Vop2Op::MaxI32,
            19 => Vop2Op::MinU32,
            20 => Vop2Op::MaxU32,
            22 => Vop2Op::LshrrevB32,
            24 => Vop2Op::AshrrevI32,
            26 => Vop2Op::LshlrevB32,
            27 => Vop2Op::AndB32,
            28 => Vop2Op::OrB32,
            29 => Vop2Op::XorB32,
            31 => Vop2Op::MacF32,
            32 | 44 => Vop2Op::FmamkF32,
            33 | 34 | 45 => Vop2Op::FmaakF32,
            37 => Vop2Op::AddNcU32,
            38 => Vop2Op::SubNcU32,
            39 => Vop2Op::SubrevNcU32,
            40 => Vop2Op::AddCoCiU32,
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
                src1: resolved_src1,
                neg,
                abs,
                clamp,
                omod,
                dpp_ctrl,
                literal: lit,
                sdwa_src1_word0_sext,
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
            let clamp = ((w0 >> 15) & 1) != 0;
            let abs = ((w0 >> 8) & 0x7) as u8;
            let sdst = ((w0 >> 8) & 0x7F) as u8;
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
                0x0E4 => Vop3Op::CmpGtU64,
                0x141 | 0x14B => Vop3Op::FmaF32,
                // Promocion VOP2 -> VOP3 en GFX10 (0x100 + op VOP2).
                0x101 => Vop3Op::CndmaskB32,
                0x103 => Vop3Op::AddF32,
                0x104 => Vop3Op::SubF32,
                0x108 => Vop3Op::MulF32,
                0x10F => Vop3Op::MinF32,
                0x110 => Vop3Op::MaxF32,
                0x11F => Vop3Op::MacF32,
                0x128 => Vop3Op::AddCoCiU32,
                0x12F => Vop3Op::CvtPkrtzF16F32,
                0x143 => Vop3Op::MadU32U24,
                0x148 => Vop3Op::BfeU32,
                0x149 => Vop3Op::BfeI32,
                0x14A => Vop3Op::BfiB32,
                0x151 => Vop3Op::Min3F32,
                0x154 => Vop3Op::Max3F32,
                0x157 => Vop3Op::Med3F32,
                0x158 => Vop3Op::Med3I32,
                0x159 => Vop3Op::Med3U32,
                0x15D => Vop3Op::SadU32,
                0x169 => Vop3Op::MulLoU32,
                0x16C => Vop3Op::MulHiU32,
                0x178 => Vop3Op::Xor3B32,
                // Promocion VOP1 -> VOP3 en GFX10 (0x181 = v_mov_b32).
                0x181 => Vop3Op::MovB32,
                // Operaciones enteras 3-operandos GFX10.3 (verificadas contra LLVM AMDGPU Real_gfx10).
                0x30F => Vop3Op::AddCoU32,
                0x345 => Vop3Op::XadU32,
                0x346 => Vop3Op::LshlAddU32,
                0x347 => Vop3Op::AddLshlU32,
                0x360 => Vop3Op::ReadlaneB32,
                0x364 => Vop3Op::BcntU32B32,
                0x365 => Vop3Op::MbcntLoU32B32,
                0x366 => Vop3Op::MbcntHiU32B32,
                0x36D => Vop3Op::Add3U32,
                0x36F => Vop3Op::LshlOrB32,
                0x371 => Vop3Op::AndOrB32,
                0x372 => Vop3Op::Or3B32,
                0x378 => Vop3Op::Permlanex16B32,
                other => Vop3Op::Other(other),
            };
            DecodedInst {
                offset,
                byte_len: lit_total_after_w0,
                kind: DecodedKind::Vop3 {
                    op,
                    vdst,
                    sdst,
                    src0: SrcOperand::from_code(src0_code, lit),
                    src1: SrcOperand::from_code(src1_code, lit),
                    src2: SrcOperand::from_code(src2_code, lit),
                    neg,
                    abs,
                    clamp,
                },
            }
        }

        // MIMG (64 bits + nsa*4 en GFX10.3, top6 = 0b111100 -> 0xF0000000).
        0b1111_00 => {
            let raw_op = ((w0 >> 18) & 0xFF) as u8;
            let dim = ((w0 >> 3) & 0x07) as u8;
            let dmask = ((w0 >> 8) & 0x0F) as u8;
            let nsa = ((w0 >> 1) & 0x03) as usize;
            let vaddr_raw = (w1 & 0xFF) as u8;
            let nsa_addr = |idx: usize| -> u8 {
                if idx == 0 {
                    return vaddr_raw;
                }
                if nsa > 0 {
                    let word_idx = (idx - 1) / 4;
                    if word_idx < nsa {
                        if let Some(wn) = read_u32_le(bytes, offset + 8 + word_idx * 4) {
                            let shift = ((idx - 1) % 4) * 8;
                            return ((wn >> shift) & 0xFF) as u8;
                        }
                    }
                }
                vaddr_raw.saturating_add(idx as u8)
            };
            let vdata = ((w1 >> 8) & 0xFF) as u8;
            let srsrc = (((w1 >> 16) & 0x1F) as u8).saturating_mul(4);
            let ssamp = (((w1 >> 21) & 0x1F) as u8).saturating_mul(4);
            let op = match raw_op {
                0..=7 => MimgOp::Load,
                8..=13 => MimgOp::Store,
                // En RDNA2 / GFX10.3, opcode 0x0E (14) es `image_get_resinfo`, no `image_store`.
                14 => MimgOp::GetResInfo,
                // Fase 24 (ABI v23): `0x1f` = IMAGE_ATOMIC_FMAX.
                0x1F => MimgOp::AtomicFmax,
                32 => MimgOp::Sample,
                // Fase 26 (ABI v25): `0x22` = IMAGE_SAMPLE_D (gradientes explicitos antes de u,v[,w]).
                0x22 => MimgOp::SampleD,
                // Fase 24 (ABI v23): `0x24` = IMAGE_SAMPLE_L con `(u, v, lod)`.
                0x24 => MimgOp::SampleL,
                // Fase 26 (ABI v25): `0x2f` = IMAGE_SAMPLE_C_LZ con `zcompare` en `vaddr[0]` y `(u, v)` en `(vaddr_y, vaddr_z)`.
                0x2F => MimgOp::SampleCLz,
                39 => MimgOp::SampleLz,
                // Fase 24 (ABI v23): `0x37` = IMAGE_SAMPLE_LZ_O con offset en `vaddr[0]` y `(u, v)` en `(vaddr_y, vaddr_z)`.
                0x37 => MimgOp::SampleLzO,
                // Fase 19: `0x47` = IMAGE_GATHER4_LZ y `0x57` = IMAGE_GATHER4_LZ_O (mismo
                // muestreo LOD 0 con 4 texels; el offset de `_O` se modela en logica).
                0x47 | 0x57 => MimgOp::Gather4Lz,
                // Fase 24 (ABI v23): `0x4f` = IMAGE_GATHER4_C_LZ con `zcompare` en `vaddr[0]` y `(u, v)` en `(vaddr_y, vaddr_z)`.
                0x4F => MimgOp::Gather4CLz,
                33..=63 => MimgOp::SampleExt(raw_op),
                other => MimgOp::Other(other),
            };
            // En `image_sample_d` (`0x22`), los gradientes ocupan 2 dwords (1D), 4 dwords (2D) o 6 dwords (3D) antes de `(u, v[, w])`.
            let (vaddr, vaddr_y, vaddr_z) = if matches!(op, MimgOp::SampleD) {
                let skip = match dim {
                    0 | 4 => 2,
                    2 => 6,
                    _ => 4,
                };
                (nsa_addr(skip), nsa_addr(skip + 1), nsa_addr(skip + 2))
            } else {
                (vaddr_raw, nsa_addr(1), nsa_addr(2))
            };
            let total_len = (8 + nsa * 4).min(bytes.len().saturating_sub(offset));
            DecodedInst {
                offset,
                byte_len: total_len.max(8),
                kind: DecodedKind::Mimg {
                    op,
                    dim,
                    dmask,
                    vdata,
                    vaddr,
                    vaddr_y,
                    vaddr_z,
                    srsrc,
                    ssamp,
                },
            }
        }

        // MUBUF (64 bits en GFX10.3, top6 = 0b111000 -> 0xE0000000).
        0b1110_00 => {
            let raw_op = ((w0 >> 18) & 0x7F) as u8;
            let offen = ((w0 >> 12) & 1) != 0;
            let idxen = ((w0 >> 13) & 1) != 0;
            let glc = ((w0 >> 14) & 1) != 0;
            let off = (w0 & 0x0FFF) as u16;
            let vaddr = (w1 & 0xFF) as u8;
            let vdata = ((w1 >> 8) & 0xFF) as u8;
            let srsrc = (((w1 >> 16) & 0x1F) as u8).saturating_mul(4);
            let soffset = ((w1 >> 24) & 0xFF) as u8;
            let op = match raw_op {
                0 => MubufOp::LoadFormatX,
                1 => MubufOp::LoadFormatXy,
                2 => MubufOp::LoadFormatXyz,
                3 => MubufOp::LoadFormatXyzw,
                4 => MubufOp::StoreFormatX,
                5 => MubufOp::StoreFormatXy,
                6 => MubufOp::StoreFormatXyz,
                7 => MubufOp::StoreFormatXyzw,
                8 => MubufOp::LoadUbyte,
                9 => MubufOp::LoadSbyte,
                10 => MubufOp::LoadUshort,
                11 => MubufOp::LoadSshort,
                12 => MubufOp::LoadDword,
                13 => MubufOp::LoadDwordx2,
                // En GFX10.3/RDNA2: 14 (0x0E) = LoadDwordx4 y 15 (0x0F) = LoadDwordx3.
                14 => MubufOp::LoadDwordx4,
                15 => MubufOp::LoadDwordx3,
                28 => MubufOp::StoreDword,
                29 => MubufOp::StoreDwordx2,
                // En GFX10.3/RDNA2: 30 (0x1E) = StoreDwordx4 y 31 (0x1F) = StoreDwordx3.
                30 => MubufOp::StoreDwordx4,
                31 => MubufOp::StoreDwordx3,
                0x30 => MubufOp::AtomicSwap,
                0x31 => MubufOp::AtomicCmpswap,
                0x32 => MubufOp::AtomicAdd,
                0x33 => MubufOp::AtomicSub,
                0x35 => MubufOp::AtomicSmin,
                0x36 => MubufOp::AtomicUmin,
                0x37 => MubufOp::AtomicSmax,
                0x38 => MubufOp::AtomicUmax,
                0x39 => MubufOp::AtomicAnd,
                0x3A => MubufOp::AtomicOr,
                0x3B => MubufOp::AtomicXor,
                0x3C => MubufOp::AtomicInc,
                0x3D => MubufOp::AtomicDec,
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
                    soffset,
                    offset: off,
                    offen,
                    idxen,
                    glc,
                },
            }
        }

        // VOP3P (64 bits + literal opcional en GFX10.3, top6 = 0b110011 -> 0xCC000000).
        0b1100_11 => {
            let raw_op = ((w0 >> 16) & 0x7F) as u8;
            let vdst = (w0 & 0xFF) as u8;
            let neg_hi = ((w0 >> 8) & 0x7) as u8;
            let op_sel = ((w0 >> 11) & 0x7) as u8;
            let op_sel_hi2 = ((w0 >> 14) & 0x1) as u8;
            let clamp = ((w0 >> 15) & 0x1) != 0;
            let src0_code = (w1 & 0x1FF) as u16;
            let src1_code = ((w1 >> 9) & 0x1FF) as u16;
            let src2_code = ((w1 >> 18) & 0x1FF) as u16;
            let op_sel_hi01 = ((w1 >> 27) & 0x3) as u8;
            let op_sel_hi = op_sel_hi01 | (op_sel_hi2 << 2);
            let neg_lo = ((w1 >> 29) & 0x7) as u8;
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
                    src2: SrcOperand::from_code(src2_code, lit),
                    op_sel,
                    op_sel_hi,
                    neg_lo,
                    neg_hi,
                    clamp,
                },
            }
        }

        // DS / LDS / GDS (64 bits en GFX10.3, top6 = 0b110110 -> 0xD8000000, bit 17 = GDS).
        0b1101_10 => {
            let raw_op = ((w0 >> 18) & 0xFF) as u8;
            let gds = ((w0 >> 17) & 1) != 0;
            let off = (w0 & 0xFFFF) as u16;
            let addr = (w1 & 0xFF) as u8;
            let data0 = ((w1 >> 8) & 0xFF) as u8;
            // Fase 21 (ABI v20): `data1 = w1[23:16]` para `DS_WRITE2_B32` (`0x0e`).
            let data1 = ((w1 >> 16) & 0xFF) as u8;
            let vdst = ((w1 >> 24) & 0xFF) as u8;
            DecodedInst {
                offset,
                byte_len: 8,
                kind: DecodedKind::Ds {
                    raw_op,
                    gds,
                    vdst,
                    addr,
                    data0,
                    data1,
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
