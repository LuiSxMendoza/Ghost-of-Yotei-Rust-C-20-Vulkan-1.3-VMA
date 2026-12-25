//! Representación intermedia (IR) SSA tipada para el shader lifter RDNA2 -> SPIR-V 1.6.
//!
//! Etapa 2 del lifter: traduce la secuencia lineal de instrucciones decodificadas
//! (`DecodedProgram`) a un grafo SSA fuertemente tipado (`F32`, `I32`, `U32`, `Bool`),
//! resolviendo:
//! - Convención de registros iniciales por etapa (`v0` = `VertexIndex` en Vertex;
//!   `v0..v3` = `param0` interpolado en Fragment; `v0..v2` = `GlobalInvocationId` en Compute;
//!   `s0..s3` / `SMEM` = PushConstants de 16 bytes).
//! - Coerción automática sin pérdida de bits (`OpBitcast` o reinterpretación de constantes)
//!   cuando una instrucción vectorial o escalar lee un registro sin tipo fijo (`b32`).
//! - Exportaciones (`exp pos0`, `exp param0`, `exp mrt0`) hacia las salidas SPIR-V.

use crate::rdna2_decode::{
    DecodedKind, DecodedProgram, ExportTarget, MimgOp, MubufOp, Sgpr, SmemOp, Sop1Op, Sop2Op,
    SopcOp, SopkOp, SoppOp, SrcOperand, Vgpr, VintrpOp, Vop1Op, Vop2Op, Vop3Op, VopcOp,
};

/// Etapa del pipeline gráfico o compute asociada al shader.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum ShaderStage {
    Vertex = 0,
    Fragment = 1,
    Compute = 2,
}

impl ShaderStage {
    #[inline]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }
}

/// Tipo escalar SSA en la IR.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ValueType {
    F32,
    I32,
    U32,
    Bool,
}

/// Identificador SSA único dentro de un [`IrModule`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ValueId(pub u32);

/// Número máximo de texturas muestreadas `T#`/`S#` simultáneas en `Set 0` binding 1 (ABI v17).
pub const MAX_SAMPLED_TEXTURES: usize = 16;

/// Número máximo de imágenes UAV `storageImage` simultáneas en `Set 0` binding 3 (ABI v10).
pub const MAX_UAV_IMAGES: usize = 8;

/// Fase 19 (ABI v18): máximo de texturas 3D muestreadas (`Set 0` binding 5, `sampler3D[4]`).
pub const MAX_SAMPLED_TEX3D: usize = 4;

/// Fase 19 (ABI v18): máximo de imágenes UAV 3D (`Set 0` binding 6, `image3D[4]` RGBA16F).
pub const MAX_UAV_3D_IMAGES: usize = 4;

/// Número máximo de slots `s_buffer_load*` indirectos en `Fragment` (ABI v16, dwords 256..383).
pub const MAX_INDIRECT_SMEM_SLOTS: usize = 8;
pub const INDIRECT_SMEM_BASE_DWORD: u32 = 256;
pub const INDIRECT_SMEM_SLOT_DWORDS: u32 = 16;

/// Opciones de levantamiento para inyectar estado PM4 real (p. ej. `LocalSize` y `COMPUTE_PGM_RSRC2`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LiftOptions {
    /// Dimensiones del workgroup Compute (`COMPUTE_NUM_THREAD_X/Y/Z`). `(1, 1, 1)` por defecto.
    pub workgroup_size: [u32; 3],
    /// Registro `COMPUTE_PGM_RSRC2` (`0x2E13`): `user_sgpr` en `[5:1]`, `tgid_x/y/z_en` en `[7..9]`.
    pub compute_pgm_rsrc2: u32,
}

impl Default for LiftOptions {
    fn default() -> Self {
        Self {
            workgroup_size: [1, 1, 1],
            compute_pgm_rsrc2: 0,
        }
    }
}

impl LiftOptions {
    /// Acota el `LocalSize` a límites portables de Vulkan 1.3 (`x<=256, y<=256, z<=64, x*y*z<=256`).
    pub fn clamped_workgroup_size(self) -> [u32; 3] {
        let mut x = self.workgroup_size[0].clamp(1, 256);
        let mut y = self.workgroup_size[1].clamp(1, 256);
        let mut z = self.workgroup_size[2].clamp(1, 64);
        while (x as u64) * (y as u64) * (z as u64) > 256 {
            if z > 1 {
                z = (z / 2).max(1);
            } else if y > 1 {
                y = (y / 2).max(1);
            } else {
                x = (x / 2).max(1);
            }
        }
        [x, y, z]
    }
}

/// Origen semántico de una entrada del shader.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InputSemantic {
    /// `gl_VertexIndex` (`BuiltIn VertexIndex`, tipo `U32`).
    VertexIndex,
    /// Parámetro interpolado recibido en Fragment (`Location(index)`, componente `0..3`, `F32`).
    FragParam { index: u8, component: u8 },
    /// Dword dentro del bloque PushConstant de 16 bytes (`0..3`, `F32`).
    PushConstF32 { dword_index: u8 },
    /// `gl_GlobalInvocationID` componente `0..2` (`U32`).
    GlobalInvocationId { component: u8 },
    /// Fase 17: `gl_LocalInvocationID` componente `0..2` (`U32`) en Compute con `LocalSize` real.
    LocalInvocationId { component: u8 },
    /// Fase 17: `gl_WorkGroupID` componente `0..2` (`U32`) en Compute según `COMPUTE_PGM_RSRC2`.
    WorkgroupId { component: u8 },
}

/// Destino semántico de exportación del shader.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ExportTargetIr {
    /// Posición homogénea de vértice (`BuiltIn Position`, `vec4<f32>`).
    Position,
    /// Parámetro interpolado hacia el Fragment Shader (`Location(index)`, `vec4<f32>`).
    Param(u8),
    /// Render target de color en Fragment (`Location(index)`, `vec4<f32>`).
    Color(u8),
    /// Fase 25: profundidad explícita en Fragment (`exp mrtz`, `BuiltIn FragDepth`, `f32`).
    Depth,
}

/// Operación comparativa unificada para `SOPC` y `VOPC`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CmpOp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

/// Operaciones SSA de la IR.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IrOp {
    ConstF32(u32),
    ConstI32(i32),
    ConstU32(u32),
    ConstBool(bool),
    LoadInput(InputSemantic),
    Bitcast(ValueType, ValueId),

    AddF32(ValueId, ValueId),
    SubF32(ValueId, ValueId),
    MulF32(ValueId, ValueId),
    FmaF32(ValueId, ValueId, ValueId),
    MinF32(ValueId, ValueId),
    MaxF32(ValueId, ValueId),
    MinI32(ValueId, ValueId),
    MaxI32(ValueId, ValueId),
    NegF32(ValueId),
    AbsF32(ValueId),
    RcpF32(ValueId),
    RsqF32(ValueId),
    SqrtF32(ValueId),
    FractF32(ValueId),
    TruncF32(ValueId),
    CeilF32(ValueId),
    FloorF32(ValueId),
    SinF32(ValueId),
    CosF32(ValueId),
    Exp2F32(ValueId),
    Log2F32(ValueId),
    /// Fase 19: desempaqueta un `f16x2` almacenado en un `u32` (`UnpackHalf2x16` de
    /// GLSL.std.450, ID 62): `hi=false` devuelve el medio inferior (`.x`, R) y `hi=true`
    /// el superior (`.y`, G) como `F32`.
    UnpackHalf2x16 { src: ValueId, hi: bool },

    /// Fase 17: muestreo de textura 2D en `Set 0` binding 1 (`sampler2D[8]`, slot `0..7`),
    /// devolviendo el componente `0..3`.
    SampleTex2DComp { slot: u8, u: ValueId, v: ValueId, comp: u8 },
    /// Fase 24 (ABI v23): muestreo de textura 2D con LOD explicito (`OpImageSampleExplicitLod`)
    /// usado por `IMAGE_SAMPLE_L` (`0x24`) e `IMAGE_SAMPLE_LZ_O` (`0x37`).
    SampleTex2DLodComp { slot: u8, u: ValueId, v: ValueId, lod: ValueId, comp: u8 },
    /// Fase 18: carga directa de texel sin filtrar (`MimgOp::Load` -> `OpImageFetch`) con
    /// coordenadas enteras `ivec2(x, y)` y `Lod = 0` sobre `Set 0` binding 1 (`sampler2D[8]`).
    /// A diferencia de `SampleTex2DComp` (UV normalizadas [0,1] con sampler), `FetchTex2DComp`
    /// evita desescalado o wrapping cuando el shader RDNA2 indexa píxeles exactos.
    FetchTex2DComp { slot: u8, x: ValueId, y: ValueId, comp: u8 },
    /// Fase 18: consulta dimensiones de textura (`MimgOp::GetResInfo` -> `OpImageQuerySizeLod`)
    /// devolviendo ancho (`comp=0`) o alto (`comp=1`) en píxeles (`u32`) del LOD 0.
    QueryImageSizeComp { slot: u8, comp: u8 },
    /// Fase 19: `MimgOp::Gather4Lz` (`0x47`/`0x57` -> `OpImageGather` con LOD 0) sobre
    /// `sampler2D[slot]`. En RDNA2 el `dmask` selecciona el canal de textura (`channel` 0..3)
    /// y la instrucción escribe 4 VGPRs con los 4 texels del quad; `texel` (`0..3`) indica
    /// cuál de esos 4 valores se extrae del `vec4` devuelto por `OpImageGather`.
    GatherTex2DComp {
        slot: u8,
        u: ValueId,
        v: ValueId,
        channel: u8,
        texel: u8,
    },
    /// Fase 16/19: escritura UAV de texel RGBA8 en Set 0 binding 3 (`image2D[8]`, `OpImageWrite`).
    StoreImage2D {
        slot: u8,
        x: ValueId,
        y: ValueId,
        r: ValueId,
        g: ValueId,
        b: ValueId,
        a: ValueId,
        pred: Option<ValueId>,
    },
    /// Fase 19 (ABI v18): muestreo de textura 3D en `Set 0` binding 5 (`sampler3D[4]`).
    SampleTex3DComp {
        slot: u8,
        u: ValueId,
        v: ValueId,
        w: ValueId,
        comp: u8,
    },
    /// Fase 19 (ABI v18): `OpImageFetch` 3D (`ivec3(x, y, z)`, LOD 0) en `Set 0` binding 5.
    FetchTex3DComp {
        slot: u8,
        x: ValueId,
        y: ValueId,
        z: ValueId,
        comp: u8,
    },
    /// Fase 19 (ABI v18): `OpImageQuerySizeLod` 3D (`uvec3(w, h, d)`, LOD 0) en `Set 0` binding 5.
    QueryImage3DSizeComp { slot: u8, comp: u8 },
    /// Fase 19 (ABI v18): escritura UAV 3D (`RGBA16F`) en `Set 0` binding 6 (`image3D[4]`).
    StoreImage3D {
        slot: u8,
        x: ValueId,
        y: ValueId,
        z: ValueId,
        r: ValueId,
        g: ValueId,
        b: ValueId,
        a: ValueId,
        pred: Option<ValueId>,
    },
    /// Lectura de un dword `u32` desde el SSBO `V#` en Set 0 binding 0 (hasta 64 KiB).
    LoadSsboU32 { index: ValueId },
    /// Fase 16/19: escritura UAV de un dword `u32` en el SSBO RW `V#` en Set 0 binding 0 (hasta 64 KiB).
    StoreSsboU32 {
        index: ValueId,
        value: ValueId,
        pred: Option<ValueId>,
    },
    /// Fase 15: lectura de un dword `u32` desde el SSBO de constantes SMEM/SRT en Set 0 binding 2 (4 KiB).
    LoadSmemU32 { index: ValueId },
    /// Fase 19 (ABI v12): incremento atomico (`DS_APPEND`/`DS_CONSUME`, GDS=1) en SSBO GDS 64 KiB (`Set 0 binding 4`).
    GdsAtomicAddU32 {
        offset_bytes: ValueId,
        value: ValueId,
        pred: Option<ValueId>,
    },
    /// Fase 19: emulación LDS (`StorageClass::Workgroup`, 16 KiB = 4096 dwords) para Compute Shaders.
    LdsReadU32 {
        offset_bytes: ValueId,
    },
    LdsWriteU32 {
        offset_bytes: ValueId,
        value: ValueId,
        pred: Option<ValueId>,
    },
    LdsAtomicAddU32 {
        offset_bytes: ValueId,
        value: ValueId,
        pred: Option<ValueId>,
    },
    WorkgroupBarrier,

    AddI32(ValueId, ValueId),
    SubI32(ValueId, ValueId),
    MulI32(ValueId, ValueId),
    AddU32(ValueId, ValueId),
    SubU32(ValueId, ValueId),

    BitAnd(ValueId, ValueId),
    BitOr(ValueId, ValueId),
    BitXor(ValueId, ValueId),
    BitNot(ValueId),
    BitCount(ValueId),
    Shl(ValueId, ValueId),
    Lshr(ValueId, ValueId),
    Ashr(ValueId, ValueId),

    CvtF32I32(ValueId),
    CvtF32U32(ValueId),
    CvtI32F32(ValueId),
    CvtU32F32(ValueId),

    CmpF32 { op: CmpOp, lhs: ValueId, rhs: ValueId },
    CmpI32 { op: CmpOp, lhs: ValueId, rhs: ValueId },
    CmpU32 { op: CmpOp, lhs: ValueId, rhs: ValueId },
    Select {
        cond: ValueId,
        on_true: ValueId,
        on_false: ValueId,
    },
    /// Fase 19 (ABI v15): lectura/escritura de registros persistentes en `StorageClass::Function`
    /// usada exclusivamente por shaders con ramas (state-machine CFG `OpLoopMerge`/`OpSwitch`).
    LoadReg { slot: u16 },
    StoreReg { slot: u16, value: ValueId },
    StoreOutput {
        target: ExportTargetIr,
        c0: ValueId,
        c1: ValueId,
        c2: ValueId,
        c3: ValueId,
    },
}

/// Tipo de registro persistente en modo CFG estructurado (`ABI v15`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RegKind {
    Sgpr,
    Vgpr,
    Scc,
    Vcc,
    M0,
    Exec,
}

/// Ranura de registro persistente (`StorageClass::Function`) asignada al shader CFG.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RegSlot {
    pub kind: RegKind,
    pub index: u16,
    pub ty: ValueType,
}

/// Terminador de un bloque básico en modo CFG estructurado (`ABI v15`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IrTerminator {
    Fallthrough(u32),
    Branch(u32),
    CondBranch {
        cond: ValueId,
        target: u32,
        fallthrough: u32,
    },
    Return,
}

/// Bloque básico que referencia un rango contiguo `[start, end)` dentro de [`IrModule::insts`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IrBlock {
    pub start: usize,
    pub end: usize,
    pub term: IrTerminator,
}

/// Instrucción SSA emitida dentro de [`IrModule`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IrInst {
    pub id: ValueId,
    pub ty: ValueType,
    pub op: IrOp,
}

/// Registro de exportación emitida por `exp`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IrExport {
    pub target: ExportTargetIr,
    pub mask: u8,
    pub components: [Option<ValueId>; 4],
}

/// Métricas del análisis y lowering RDNA2 -> IR.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct IrStats {
    pub total_instructions: u32,
    pub decoded_instructions: u32,
    pub unknown_opcodes: u32,
    pub export_count: u32,
    pub ir_ops: u32,
    pub uses_push_constants: bool,
    /// Fase 16: verdadero si el Compute Shader emite al menos un `OpImageWrite` (`MimgOp::Store`).
    pub uses_storage_image: bool,
    /// Fase 17: número de slots `T#` únicos muestreados en `Set 0` binding 1 (`0..=8`).
    pub sampled_tex_slots: u8,
    /// Fase 18: offset exacto en dwords dentro de la SRT para cada slot `0..7` (`-1` si no
    /// proviene de una carga SMEM directa o el slot no se usa), permitiendo emparejar cada
    /// `sampler2D[slot]` con el descriptor `T#` exacto en `pm4.rs`.
    pub sampled_tex_srt_dwords: [i32; MAX_SAMPLED_TEXTURES],
    /// Fase 19 (ABI v10): número de slots UAV `storageImage` en `Set 0` binding 3 (`0..=8`).
    pub uav_image_slots: u8,
    /// Fase 19 (ABI v10): offset exacto en dwords dentro de la SRT para cada slot UAV `0..7` (`-1` si no aplica).
    pub uav_srt_dwords: [i32; MAX_UAV_IMAGES],
    /// Fase 19 (ABI v18): texturas 3D muestreadas (`Set 0` binding 5, `sampler3D[4]`).
    pub sampled_tex3d_slots: u8,
    pub sampled_tex3d_srt_dwords: [i32; MAX_SAMPLED_TEX3D],
    /// Fase 19 (ABI v18): imágenes UAV 3D (`Set 0` binding 6, `image3D[4]` RGBA16F).
    pub uses_storage_image_3d: bool,
    pub uav3d_image_slots: u8,
    pub uav3d_srt_dwords: [i32; MAX_UAV_3D_IMAGES],
    /// Fase 19 (ABI v14): primer `srsrc` SGPR de `Mubuf::Load*` en Vertex (`8/12/16/20`, `-1` si no aplica).
    pub vs_mubuf_srsrc: i8,
    /// Fase 19 (ABI v14): primer `sbase` SGPR de `Smem` en Vertex (`8/12/16/20`, `-1` si no aplica).
    pub vs_smem_sbase: i8,
    /// Fase 19 (ABI v16): slots `s_buffer_load*` indirectos en Fragment (`srt_dw`, `byte_offset`).
    pub ind_smem_srt_dwords: [i32; MAX_INDIRECT_SMEM_SLOTS],
    pub ind_smem_byte_offsets: [i32; MAX_INDIRECT_SMEM_SLOTS],
    /// Fase 22 (ABI v21): máscara de salidas de color MRT (`bit k` = `Location k` presente en PS).
    pub color_export_mask: u8,
    /// Fase 25 (ABI v24): `true` si el Fragment Shader emite `exp mrtz` (`BuiltIn FragDepth`).
    pub exports_depth: bool,
}

/// Módulo IR completo listo para ser emitido a SPIR-V 1.6.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IrModule {
    pub stage: ShaderStage,
    pub insts: Vec<IrInst>,
    pub exports: Vec<IrExport>,
    pub uses_push_constants: bool,
    pub uses_vertex_index: bool,
    pub uses_global_invocation_id: bool,
    /// Fase 17: indica si el Compute Shader lee `BuiltIn LocalInvocationId`.
    pub uses_local_invocation_id: bool,
    /// Fase 17: indica si el Compute Shader lee `BuiltIn WorkgroupId`.
    pub uses_workgroup_id: bool,
    /// Fase 17: tamaño real del workgroup (`OpExecutionMode LocalSize x y z`) para Compute.
    pub workgroup_size: [u32; 3],
    pub uses_sampled_image: bool,
    /// Fase 17: cantidad de slots `T#` distintos usados por el shader (`0..=8`).
    pub sampled_tex_slots: u8,
    /// Fase 18: offset en dwords SRT asociado a cada slot `0..7` (`-1` si no aplica).
    pub sampled_tex_srt_dwords: [i32; MAX_SAMPLED_TEXTURES],
    /// Fase 16: indica si el Compute Shader escribe en una imagen UAV (`Set 0` binding 3).
    pub uses_storage_image: bool,
    /// Fase 19 (ABI v10): cantidad de slots UAV distintos usados por el shader (`0..=8`).
    pub uav_image_slots: u8,
    /// Fase 19 (ABI v10): offset en dwords SRT asociado a cada slot UAV `0..7` (`-1` si no aplica).
    pub uav_srt_dwords: [i32; MAX_UAV_IMAGES],
    /// Fase 19 (ABI v18): texturas 3D muestreadas (`Set 0` binding 5, `sampler3D[4]`).
    pub uses_sampled_image_3d: bool,
    pub sampled_tex3d_slots: u8,
    pub sampled_tex3d_srt_dwords: [i32; MAX_SAMPLED_TEX3D],
    /// Fase 19 (ABI v18): imágenes UAV 3D (`Set 0` binding 6, `image3D[4]` RGBA16F).
    pub uses_storage_image_3d: bool,
    pub uav3d_image_slots: u8,
    pub uav3d_srt_dwords: [i32; MAX_UAV_3D_IMAGES],
    pub uses_ssbo: bool,
    /// Fase 16: indica si el Compute Shader escribe en el SSBO RW (`Set 0` binding 0, sin `NonWritable`).
    pub writes_ssbo: bool,
    /// Fase 15: indica si el shader lee constantes SMEM/SRT desde Set 0 binding 2.
    pub uses_smem_ssbo: bool,
    /// Fase 19 (ABI v12): indica si el shader usa memoria atomica GDS (`Set 0 binding 4`, 64 KiB).
    pub uses_gds_ssbo: bool,
    /// Fase 19: indica si el Compute Shader usa memoria LDS (`StorageClass::Workgroup`, 16 KiB).
    pub uses_lds: bool,
    /// Fase 19 (ABI v14): primer `srsrc`/`sbase` SGPR de `Mubuf::Load*`/`Smem` en Vertex (`-1` si no aplica).
    pub vs_mubuf_srsrc: i8,
    pub vs_smem_sbase: i8,
    /// Fase 19 (ABI v16): slots `s_buffer_load*` indirectos en Fragment.
    pub ind_smem_srt_dwords: [i32; MAX_INDIRECT_SMEM_SLOTS],
    pub ind_smem_byte_offsets: [i32; MAX_INDIRECT_SMEM_SLOTS],
    pub used_frag_params: Vec<u8>,
    /// Fase 19 (ABI v15): bloques básicos para CFG estructurado (`Vec::new()` en modo lineal sin ramas).
    pub blocks: Vec<IrBlock>,
    /// Fase 19 (ABI v15): ranuras `StorageClass::Function` persistentes usadas por el CFG.
    pub used_regs: Vec<RegSlot>,
    pub stats: IrStats,
}

struct LowerCtx {
    insts: Vec<IrInst>,
    exports: Vec<IrExport>,
    sgpr: [Option<ValueId>; 108],
    /// Fase 17: rastrea el origen SRT `(sbase, offset_bytes)` cargado en cada SGPR vía `SMEM`
    /// para asignar un índice multi-textura `0..7` coherente con el orden de la SRT.
    sgpr_tsharp_origin: [Option<(u8, i32)>; 108],
    /// Mapa ordenado de claves únicas `(sbase, offset_bytes, fallback_srsrc)` -> slot `0..7`.
    tsharp_slot_map: Vec<(u8, i32, u8)>,
    /// Fase 19 (ABI v10): mapa ordenado de claves UAV `(sbase, offset_bytes, fallback_srsrc)` -> slot `0..7`.
    uav_slot_map: Vec<(u8, i32, u8)>,
    /// Fase 19 (ABI v18): mapas ordenados para texturas y UAVs 3D (`dim == 2`, `SQ_RSRC_IMG_3D`).
    tsharp3d_slot_map: Vec<(u8, i32, u8)>,
    uav3d_slot_map: Vec<(u8, i32, u8)>,
    vgpr: [Option<ValueId>; 256],
    /// Rastrea pares `(lo_f32, hi_f32)` escritos por `v_cvt_pkrtz_f16_f32` para
    /// reconstruir los 4 canales RGBA al encontrar `exp mrt0 compr=true`.
    packed_f16: [Option<(ValueId, ValueId)>; 256],
    scc: Option<ValueId>,
    vcc: Option<ValueId>,
    /// Fase 19 (ABI v12): registro escalar M0 (`s124`) para offsets GDS (`DS_APPEND`/`DS_CONSUME`).
    m0: Option<ValueId>,
    /// Fase 19 (ABI v11): predicado booleano single-lane `EXEC` (`None` = siempre activo).
    exec: Option<ValueId>,
    /// Fase 19 (ABI v15): estado para lowering en bloques básicos con ramas.
    cfg_mode: bool,
    cfg_uses_exec: bool,
    used_regs: Vec<RegSlot>,
    sgpr_slot: [Option<u16>; 108],
    vgpr_slot: [Option<u16>; 256],
    scc_slot: Option<u16>,
    vcc_slot: Option<u16>,
    m0_slot: Option<u16>,
    exec_slot: Option<u16>,
    dirty_sgpr: [bool; 108],
    dirty_vgpr: [bool; 256],
    dirty_scc: bool,
    dirty_vcc: bool,
    dirty_m0: bool,
    dirty_exec: bool,
    uses_push_constants: bool,
    uses_vertex_index: bool,
    uses_global_invocation_id: bool,
    uses_local_invocation_id: bool,
    uses_workgroup_id: bool,
    workgroup_size: [u32; 3],
    uses_sampled_image: bool,
    sampled_tex_slots: u8,
    uses_storage_image: bool,
    uav_image_slots: u8,
    uses_sampled_image_3d: bool,
    sampled_tex3d_slots: u8,
    uses_storage_image_3d: bool,
    uav3d_image_slots: u8,
    uses_ssbo: bool,
    writes_ssbo: bool,
    uses_smem_ssbo: bool,
    uses_gds_ssbo: bool,
    uses_lds: bool,
    vs_mubuf_srsrc: i8,
    vs_smem_sbase: i8,
    ind_smem_slots: Vec<(i32, i32)>,
    used_frag_params: Vec<u8>,
}

impl LowerCtx {
    fn new(
        stage: ShaderStage,
        opts: LiftOptions,
        tsharp_slot_map: Vec<(u8, i32, u8)>,
        uav_slot_map: Vec<(u8, i32, u8)>,
        tsharp3d_slot_map: Vec<(u8, i32, u8)>,
        uav3d_slot_map: Vec<(u8, i32, u8)>,
    ) -> Self {
        let wg = opts.clamped_workgroup_size();
        let mut ctx = Self {
            insts: Vec::new(),
            exports: Vec::new(),
            sgpr: [None; 108],
            sgpr_tsharp_origin: [None; 108],
            tsharp_slot_map,
            uav_slot_map,
            tsharp3d_slot_map,
            uav3d_slot_map,
            vgpr: [None; 256],
            packed_f16: [None; 256],
            scc: None,
            vcc: None,
            m0: None,
            exec: None,
            cfg_mode: false,
            cfg_uses_exec: false,
            used_regs: Vec::new(),
            sgpr_slot: [None; 108],
            vgpr_slot: [None; 256],
            scc_slot: None,
            vcc_slot: None,
            m0_slot: None,
            exec_slot: None,
            dirty_sgpr: [false; 108],
            dirty_vgpr: [false; 256],
            dirty_scc: false,
            dirty_vcc: false,
            dirty_m0: false,
            dirty_exec: false,
            uses_push_constants: false,
            uses_vertex_index: false,
            uses_global_invocation_id: false,
            uses_local_invocation_id: false,
            uses_workgroup_id: false,
            workgroup_size: wg,
            uses_sampled_image: false,
            sampled_tex_slots: 0,
            uses_storage_image: false,
            uav_image_slots: 0,
            uses_sampled_image_3d: false,
            sampled_tex3d_slots: 0,
            uses_storage_image_3d: false,
            uav3d_image_slots: 0,
            uses_ssbo: false,
            writes_ssbo: false,
            uses_smem_ssbo: false,
            uses_gds_ssbo: false,
            uses_lds: false,
            vs_mubuf_srsrc: -1,
            vs_smem_sbase: -1,
            ind_smem_slots: Vec::new(),
            used_frag_params: Vec::new(),
        };

        // Inicialización de registros ABI por etapa de ejecución.
        match stage {
            ShaderStage::Vertex => {
                // En RDNA2 Vertex Shader, v0 porta el índice de vértice (SV_VertexID).
                let vid = ctx.emit(ValueType::U32, IrOp::LoadInput(InputSemantic::VertexIndex));
                ctx.vgpr[0] = Some(vid);
                ctx.uses_vertex_index = true;
            }
            ShaderStage::Fragment => {
                // En RDNA2 Pixel Shader, los parámetros interpolados (param0) llegan en v0..v3.
                for comp in 0..4u8 {
                    let v = ctx.emit(
                        ValueType::F32,
                        IrOp::LoadInput(InputSemantic::FragParam {
                            index: 0,
                            component: comp,
                        }),
                    );
                    ctx.vgpr[comp as usize] = Some(v);
                }
                ctx.used_frag_params.push(0);
            }
            ShaderStage::Compute => {
                // Fase 17: cuando `COMPUTE_PGM_RSRC2` especifica `user_sgpr` y `tgid_x/y/z_en`,
                // mapeamos `v0..v2` a `LocalInvocationId` y los SGPRs de grupo a `WorkgroupId`,
                // siguiendo la ABI real de GFX10.3/RDNA2. Si `rsrc2 == 0`, usamos `GlobalInvocationId`
                // en `v0..v2` para que cada hilo del workgroup cubra directamente sus coordenadas.
                let rsrc2 = opts.compute_pgm_rsrc2;
                let tgid_x_en = ((rsrc2 >> 7) & 1) != 0;
                let tgid_y_en = ((rsrc2 >> 8) & 1) != 0;
                let tgid_z_en = ((rsrc2 >> 9) & 1) != 0;
                if rsrc2 != 0 && (tgid_x_en || tgid_y_en || tgid_z_en) {
                    for comp in 0..3u8 {
                        let v = ctx.emit(
                            ValueType::U32,
                            IrOp::LoadInput(InputSemantic::LocalInvocationId { component: comp }),
                        );
                        ctx.vgpr[comp as usize] = Some(v);
                    }
                    ctx.uses_local_invocation_id = true;
                    let mut next_sgpr = ((rsrc2 >> 1) & 0x1F) as usize;
                    for (enabled, comp) in [(tgid_x_en, 0u8), (tgid_y_en, 1u8), (tgid_z_en, 2u8)] {
                        if enabled && next_sgpr < ctx.sgpr.len() {
                            let wg_id = ctx.emit(
                                ValueType::U32,
                                IrOp::LoadInput(InputSemantic::WorkgroupId { component: comp }),
                            );
                            ctx.sgpr[next_sgpr] = Some(wg_id);
                            ctx.uses_workgroup_id = true;
                            next_sgpr += 1;
                        }
                    }
                } else {
                    // v0..v2: GlobalInvocationID.xyz (incluye WorkgroupId * LocalSize + LocalInvocationId).
                    for comp in 0..3u8 {
                        let v = ctx.emit(
                            ValueType::U32,
                            IrOp::LoadInput(InputSemantic::GlobalInvocationId { component: comp }),
                        );
                        ctx.vgpr[comp as usize] = Some(v);
                    }
                    ctx.uses_global_invocation_id = true;
                }
            }
        }

        // Pre-carga simbólica opcional de PushConstants en s0..s3 bajo demanda:
        // solo marcamos `uses_push_constants` si el shader efectivamente los lee o usa SMEM.
        ctx
    }

    /// Resuelve el índice de slot multi-textura (`0..MAX_SAMPLED_TEXTURES-1`) para una
    /// instrucción `MIMG` según el origen SRT del registro `srsrc`.
    fn resolve_tex_slot(&mut self, srsrc: Sgpr) -> u8 {
        let key = if let Some((sb, off)) = self.sgpr_tsharp_origin.get(srsrc as usize).and_then(|x| *x) {
            (sb, off, 0u8)
        } else {
            (0xFFu8, i32::from(srsrc), srsrc)
        };
        let idx = self
            .tsharp_slot_map
            .iter()
            .position(|k| *k == key)
            .unwrap_or(0)
            .min(MAX_SAMPLED_TEXTURES - 1) as u8;
        let used_count = idx.saturating_add(1);
        if used_count > self.sampled_tex_slots {
            self.sampled_tex_slots = used_count;
        }
        idx
    }

    /// Fase 19 (ABI v10): resuelve el índice de slot UAV (`0..MAX_UAV_IMAGES-1`) para
    /// `MimgOp::Store` según el origen SRT del registro `srsrc`.
    fn resolve_uav_slot(&mut self, srsrc: Sgpr) -> u8 {
        let key = if let Some((sb, off)) = self.sgpr_tsharp_origin.get(srsrc as usize).and_then(|x| *x) {
            (sb, off, 0u8)
        } else {
            (0xFFu8, i32::from(srsrc), srsrc)
        };
        let idx = self
            .uav_slot_map
            .iter()
            .position(|k| *k == key)
            .unwrap_or(0)
            .min(MAX_UAV_IMAGES - 1) as u8;
        let used_count = idx.saturating_add(1);
        if used_count > self.uav_image_slots {
            self.uav_image_slots = used_count;
        }
        idx
    }

    /// Fase 19 (ABI v18): resuelve slot 3D muestreado (`0..MAX_SAMPLED_TEX3D-1`) en `Set 0` binding 5.
    fn resolve_tex3d_slot(&mut self, srsrc: Sgpr) -> u8 {
        let key = if let Some((sb, off)) = self.sgpr_tsharp_origin.get(srsrc as usize).and_then(|x| *x) {
            (sb, off, 0u8)
        } else {
            (0xFFu8, i32::from(srsrc), srsrc)
        };
        let idx = self
            .tsharp3d_slot_map
            .iter()
            .position(|k| *k == key)
            .unwrap_or(0)
            .min(MAX_SAMPLED_TEX3D - 1) as u8;
        let used_count = idx.saturating_add(1);
        if used_count > self.sampled_tex3d_slots {
            self.sampled_tex3d_slots = used_count;
        }
        idx
    }

    /// Fase 19 (ABI v18): resuelve slot UAV 3D (`0..MAX_UAV_3D_IMAGES-1`) en `Set 0` binding 6.
    fn resolve_uav3d_slot(&mut self, srsrc: Sgpr) -> u8 {
        let key = if let Some((sb, off)) = self.sgpr_tsharp_origin.get(srsrc as usize).and_then(|x| *x) {
            (sb, off, 0u8)
        } else {
            (0xFFu8, i32::from(srsrc), srsrc)
        };
        let idx = self
            .uav3d_slot_map
            .iter()
            .position(|k| *k == key)
            .unwrap_or(0)
            .min(MAX_UAV_3D_IMAGES - 1) as u8;
        let used_count = idx.saturating_add(1);
        if used_count > self.uav3d_image_slots {
            self.uav3d_image_slots = used_count;
        }
        idx
    }

    fn emit(&mut self, ty: ValueType, op: IrOp) -> ValueId {
        let id = ValueId(self.insts.len() as u32);
        self.insts.push(IrInst { id, ty, op });
        id
    }

    fn type_of(&self, id: ValueId) -> ValueType {
        self.insts[id.0 as usize].ty
    }

    fn op_of(&self, id: ValueId) -> &IrOp {
        &self.insts[id.0 as usize].op
    }

    /// Garantiza que `id` tenga exactamente el tipo `target_ty` requerido por SPIR-V.
    /// Si es una constante, emite directamente una constante del tipo objetivo con los
    /// mismos bits; si es un valor dinámico de otro tipo de 32 bits, inserta `Bitcast`.
    fn coerce(&mut self, id: ValueId, target_ty: ValueType) -> ValueId {
        let cur_ty = self.type_of(id);
        if cur_ty == target_ty {
            return id;
        }
        let bits = match *self.op_of(id) {
            IrOp::ConstF32(b) => Some(b),
            IrOp::ConstI32(v) => Some(v as u32),
            IrOp::ConstU32(v) => Some(v),
            _ => None,
        };
        if let Some(raw_bits) = bits {
            return match target_ty {
                ValueType::F32 => self.emit(ValueType::F32, IrOp::ConstF32(raw_bits)),
                ValueType::I32 => self.emit(ValueType::I32, IrOp::ConstI32(raw_bits as i32)),
                ValueType::U32 => self.emit(ValueType::U32, IrOp::ConstU32(raw_bits)),
                ValueType::Bool => self.emit(ValueType::Bool, IrOp::ConstBool(raw_bits != 0)),
            };
        }
        if target_ty == ValueType::Bool {
            let zero = self.coerce(id, ValueType::U32);
            let c0 = self.emit(ValueType::U32, IrOp::ConstU32(0));
            return self.emit(
                ValueType::Bool,
                IrOp::CmpU32 {
                    op: CmpOp::Ne,
                    lhs: zero,
                    rhs: c0,
                },
            );
        }
        if cur_ty == ValueType::Bool {
            let one = self.emit(ValueType::U32, IrOp::ConstU32(1));
            let zero = self.emit(ValueType::U32, IrOp::ConstU32(0));
            let sel = self.emit(
                ValueType::U32,
                IrOp::Select {
                    cond: id,
                    on_true: one,
                    on_false: zero,
                },
            );
            return self.coerce(sel, target_ty);
        }
        self.emit(target_ty, IrOp::Bitcast(target_ty, id))
    }

    fn ensure_reg_slot(&mut self, kind: RegKind, index: u16, ty: ValueType) -> u16 {
        let existing = match kind {
            RegKind::Sgpr => self.sgpr_slot[index as usize],
            RegKind::Vgpr => self.vgpr_slot[index as usize],
            RegKind::Scc => self.scc_slot,
            RegKind::Vcc => self.vcc_slot,
            RegKind::M0 => self.m0_slot,
            RegKind::Exec => self.exec_slot,
        };
        if let Some(s) = existing {
            return s;
        }
        let s = self.used_regs.len() as u16;
        self.used_regs.push(RegSlot { kind, index, ty });
        match kind {
            RegKind::Sgpr => self.sgpr_slot[index as usize] = Some(s),
            RegKind::Vgpr => self.vgpr_slot[index as usize] = Some(s),
            RegKind::Scc => self.scc_slot = Some(s),
            RegKind::Vcc => self.vcc_slot = Some(s),
            RegKind::M0 => self.m0_slot = Some(s),
            RegKind::Exec => self.exec_slot = Some(s),
        }
        s
    }

    fn load_reg_val(&mut self, kind: RegKind, index: u16, ty: ValueType) -> ValueId {
        let slot = self.ensure_reg_slot(kind, index, ty);
        self.emit(ty, IrOp::LoadReg { slot })
    }

    fn mark_initial_abi_dirty(&mut self) {
        if !self.cfg_mode {
            return;
        }
        for s in 0..self.sgpr.len() {
            if self.sgpr[s].is_some() {
                self.dirty_sgpr[s] = true;
            }
        }
        for v in 0..self.vgpr.len() {
            if self.vgpr[v].is_some() {
                self.dirty_vgpr[v] = true;
            }
        }
    }

    fn reset_block_cache(&mut self) {
        self.sgpr = [None; 108];
        self.vgpr = [None; 256];
        self.packed_f16 = [None; 256];
        self.scc = None;
        self.vcc = None;
        self.m0 = None;
        self.exec = None;
        self.dirty_sgpr = [false; 108];
        self.dirty_vgpr = [false; 256];
        self.dirty_scc = false;
        self.dirty_vcc = false;
        self.dirty_m0 = false;
        self.dirty_exec = false;
    }

    fn flush_dirty_regs(&mut self) {
        if !self.cfg_mode {
            return;
        }
        for s in 0..self.sgpr.len() {
            if self.dirty_sgpr[s] {
                if let Some(val) = self.sgpr[s] {
                    let uval = self.coerce(val, ValueType::U32);
                    let slot = self.ensure_reg_slot(RegKind::Sgpr, s as u16, ValueType::U32);
                    self.emit(ValueType::U32, IrOp::StoreReg { slot, value: uval });
                }
                self.dirty_sgpr[s] = false;
            }
        }
        for v in 0..self.vgpr.len() {
            if self.dirty_vgpr[v] {
                if let Some(val) = self.vgpr[v] {
                    let uval = self.coerce(val, ValueType::U32);
                    let slot = self.ensure_reg_slot(RegKind::Vgpr, v as u16, ValueType::U32);
                    self.emit(ValueType::U32, IrOp::StoreReg { slot, value: uval });
                }
                self.dirty_vgpr[v] = false;
            }
        }
        if self.dirty_scc {
            if let Some(val) = self.scc {
                let bval = self.coerce(val, ValueType::Bool);
                let slot = self.ensure_reg_slot(RegKind::Scc, 0, ValueType::Bool);
                self.emit(ValueType::Bool, IrOp::StoreReg { slot, value: bval });
            }
            self.dirty_scc = false;
        }
        if self.dirty_vcc {
            if let Some(val) = self.vcc {
                let bval = self.coerce(val, ValueType::Bool);
                let slot = self.ensure_reg_slot(RegKind::Vcc, 0, ValueType::Bool);
                self.emit(ValueType::Bool, IrOp::StoreReg { slot, value: bval });
            }
            self.dirty_vcc = false;
        }
        if self.dirty_m0 {
            if let Some(val) = self.m0 {
                let uval = self.coerce(val, ValueType::U32);
                let slot = self.ensure_reg_slot(RegKind::M0, 0, ValueType::U32);
                self.emit(ValueType::U32, IrOp::StoreReg { slot, value: uval });
            }
            self.dirty_m0 = false;
        }
        if self.dirty_exec {
            if let Some(val) = self.exec {
                let bval = self.coerce(val, ValueType::Bool);
                let slot = self.ensure_reg_slot(RegKind::Exec, 0, ValueType::Bool);
                self.emit(ValueType::Bool, IrOp::StoreReg { slot, value: bval });
            }
            self.dirty_exec = false;
        }
    }

    fn read_scc(&mut self) -> ValueId {
        if let Some(v) = self.scc {
            return self.coerce(v, ValueType::Bool);
        }
        if self.cfg_mode {
            let v = self.load_reg_val(RegKind::Scc, 0, ValueType::Bool);
            self.scc = Some(v);
            return v;
        }
        self.emit(ValueType::Bool, IrOp::ConstBool(false))
    }

    fn write_scc(&mut self, val: ValueId) {
        let b = self.coerce(val, ValueType::Bool);
        self.scc = Some(b);
        if self.cfg_mode {
            self.dirty_scc = true;
        }
    }

    fn read_vcc_bool(&mut self) -> ValueId {
        if let Some(v) = self.vcc {
            return self.coerce(v, ValueType::Bool);
        }
        if let Some(v) = self.sgpr[106] {
            return self.coerce(v, ValueType::Bool);
        }
        if self.cfg_mode {
            let v = self.load_reg_val(RegKind::Vcc, 0, ValueType::Bool);
            self.vcc = Some(v);
            return v;
        }
        self.emit(ValueType::Bool, IrOp::ConstBool(false))
    }

    fn write_vcc_bool(&mut self, val: ValueId) {
        let b = self.coerce(val, ValueType::Bool);
        self.vcc = Some(b);
        self.sgpr[106] = Some(b);
        if self.cfg_mode {
            self.dirty_vcc = true;
            self.dirty_sgpr[106] = true;
        }
    }

    fn read_m0(&mut self) -> ValueId {
        if let Some(v) = self.m0 {
            return self.coerce(v, ValueType::U32);
        }
        if self.cfg_mode {
            let v = self.load_reg_val(RegKind::M0, 0, ValueType::U32);
            self.m0 = Some(v);
            return v;
        }
        self.emit_zero(ValueType::U32)
    }

    fn read_exec_opt(&mut self) -> Option<ValueId> {
        if let Some(v) = self.exec {
            return Some(v);
        }
        if self.cfg_mode && self.cfg_uses_exec {
            let v = self.load_reg_val(RegKind::Exec, 0, ValueType::Bool);
            self.exec = Some(v);
            return Some(v);
        }
        None
    }

    fn read_sgpr(&mut self, s: Sgpr, expected: ValueType) -> ValueId {
        let idx = s as usize;
        if let Some(val) = self.sgpr.get(idx).and_then(|x| *x) {
            return self.coerce(val, expected);
        }
        if s == 124 {
            let m0 = self.read_m0();
            return self.coerce(m0, expected);
        }
        if self.cfg_mode && idx < self.sgpr.len() {
            let val = self.load_reg_val(RegKind::Sgpr, idx as u16, ValueType::U32);
            self.sgpr[idx] = Some(val);
            return self.coerce(val, expected);
        }
        // s0..s3 no inicializados se mapean al bloque PushConstant de 16 bytes.
        if s < 4 {
            self.uses_push_constants = true;
            let val = self.emit(
                ValueType::F32,
                IrOp::LoadInput(InputSemantic::PushConstF32 { dword_index: s }),
            );
            self.sgpr[idx] = Some(val);
            return self.coerce(val, expected);
        }
        self.emit_zero(expected)
    }

    fn read_vgpr(&mut self, v: Vgpr, expected: ValueType) -> ValueId {
        if let Some(val) = self.vgpr[v as usize] {
            return self.coerce(val, expected);
        }
        if self.cfg_mode {
            let val = self.load_reg_val(RegKind::Vgpr, v as u16, ValueType::U32);
            self.vgpr[v as usize] = Some(val);
            return self.coerce(val, expected);
        }
        self.emit_zero(expected)
    }

    fn emit_zero(&mut self, ty: ValueType) -> ValueId {
        match ty {
            ValueType::F32 => self.emit(ValueType::F32, IrOp::ConstF32(0)),
            ValueType::I32 => self.emit(ValueType::I32, IrOp::ConstI32(0)),
            ValueType::U32 => self.emit(ValueType::U32, IrOp::ConstU32(0)),
            ValueType::Bool => self.emit(ValueType::Bool, IrOp::ConstBool(false)),
        }
    }

    fn read_src(&mut self, src: SrcOperand, expected: ValueType) -> ValueId {
        let raw = match src {
            SrcOperand::Sgpr(s) => return self.read_sgpr(s, expected),
            SrcOperand::Vgpr(v) => return self.read_vgpr(v, expected),
            SrcOperand::InlineInt(i) => match expected {
                ValueType::F32 => {
                    // En RDNA2, la constante inline entera `0` equivale a `0.0f` (`0x00000000`).
                    if i == 0 {
                        self.emit(ValueType::F32, IrOp::ConstF32(0))
                    } else {
                        self.emit(ValueType::I32, IrOp::ConstI32(i))
                    }
                }
                ValueType::U32 => self.emit(ValueType::U32, IrOp::ConstU32(i as u32)),
                _ => self.emit(ValueType::I32, IrOp::ConstI32(i)),
            },
            SrcOperand::InlineFloatBits(bits) => {
                self.emit(ValueType::F32, IrOp::ConstF32(bits))
            }
            SrcOperand::Literal32(bits) => match expected {
                ValueType::F32 => self.emit(ValueType::F32, IrOp::ConstF32(bits)),
                ValueType::I32 => self.emit(ValueType::I32, IrOp::ConstI32(bits as i32)),
                ValueType::U32 | ValueType::Bool => {
                    self.emit(ValueType::U32, IrOp::ConstU32(bits))
                }
            },
            SrcOperand::VccLo => {
                // En RDNA2, s106 (VCC_LO) puede contener una mascara booleana de VOPC
                // o una constante escalar escrita via SOP1/SOP2 (p. ej. tonemap en PS=0x80003f9b00).
                if expected == ValueType::Bool {
                    self.read_vcc_bool()
                } else {
                    self.read_sgpr(106, expected)
                }
            }
            SrcOperand::VccHi => self.read_sgpr(107, expected),
            SrcOperand::M0 => self.read_m0(),
            SrcOperand::ExecLo | SrcOperand::ExecHi => self.current_exec(),
            SrcOperand::Execz => {
                let ex = self.current_exec();
                self.emit_bool_not(ex)
            }
            SrcOperand::Vccz => {
                let vb = self.read_vcc_bool();
                self.emit_bool_not(vb)
            }
            SrcOperand::Scc => self.read_scc(),
            _ => self.emit_zero(expected),
        };
        self.coerce(raw, expected)
    }

    fn apply_f32_mods(&mut self, mut val: ValueId, abs: bool, neg: bool) -> ValueId {
        if abs {
            val = self.emit(ValueType::F32, IrOp::AbsF32(val));
        }
        if neg {
            val = self.emit(ValueType::F32, IrOp::NegF32(val));
        }
        val
    }

    fn apply_f32_clamp(&mut self, val: ValueId, clamp: bool) -> ValueId {
        if !clamp {
            return val;
        }
        let zero = self.emit(ValueType::F32, IrOp::ConstF32(0.0f32.to_bits()));
        let one = self.emit(ValueType::F32, IrOp::ConstF32(1.0f32.to_bits()));
        let lo = self.emit(ValueType::F32, IrOp::MaxF32(val, zero));
        self.emit(ValueType::F32, IrOp::MinF32(lo, one))
    }

    fn emit_bool_not(&mut self, cond: ValueId) -> ValueId {
        let f = self.emit(ValueType::Bool, IrOp::ConstBool(false));
        let t = self.emit(ValueType::Bool, IrOp::ConstBool(true));
        self.emit(
            ValueType::Bool,
            IrOp::Select {
                cond,
                on_true: f,
                on_false: t,
            },
        )
    }

    fn emit_bool_and(&mut self, a: ValueId, b: ValueId) -> ValueId {
        let f = self.emit(ValueType::Bool, IrOp::ConstBool(false));
        self.emit(
            ValueType::Bool,
            IrOp::Select {
                cond: a,
                on_true: b,
                on_false: f,
            },
        )
    }

    fn emit_bool_or(&mut self, a: ValueId, b: ValueId) -> ValueId {
        let t = self.emit(ValueType::Bool, IrOp::ConstBool(true));
        self.emit(
            ValueType::Bool,
            IrOp::Select {
                cond: a,
                on_true: t,
                on_false: b,
            },
        )
    }

    fn emit_bool_xor(&mut self, a: ValueId, b: ValueId) -> ValueId {
        let not_b = self.emit_bool_not(b);
        self.emit(
            ValueType::Bool,
            IrOp::Select {
                cond: a,
                on_true: not_b,
                on_false: b,
            },
        )
    }

    fn current_exec(&mut self) -> ValueId {
        if let Some(ex) = self.read_exec_opt() {
            return ex;
        }
        self.emit(ValueType::Bool, IrOp::ConstBool(true))
    }

    fn set_exec(&mut self, val: ValueId) {
        let b = self.coerce(val, ValueType::Bool);
        if self.cfg_mode {
            self.exec = Some(b);
            if self.cfg_uses_exec {
                self.dirty_exec = true;
            }
        } else if matches!(*self.op_of(b), IrOp::ConstBool(true)) {
            self.exec = None;
        } else {
            self.exec = Some(b);
        }
    }

    fn src_is_bool_mask(&self, src: SrcOperand) -> bool {
        match src {
            SrcOperand::ExecLo | SrcOperand::ExecHi | SrcOperand::Execz | SrcOperand::Vccz | SrcOperand::Scc => true,
            SrcOperand::VccLo => self
                .vcc
                .or(self.sgpr[106])
                .is_some_and(|v| self.type_of(v) == ValueType::Bool),
            SrcOperand::Sgpr(s) => self
                .sgpr
                .get(s as usize)
                .and_then(|x| *x)
                .is_some_and(|v| self.type_of(v) == ValueType::Bool),
            _ => false,
        }
    }

    fn emit_f32_class(&mut self, x: ValueId, mask: ValueId) -> ValueId {
        // AMD RDNA2 v_cmp_class_f32 mask bits[9:0]:
        // 0:sNaN, 1:qNaN, 2:-inf, 3:-norm, 4:-sub, 5:-0, 6:+0, 7:+sub, 8:+norm, 9:+inf
        let u = self.coerce(x, ValueType::U32);
        let c0 = self.emit(ValueType::U32, IrOp::ConstU32(0));
        let c1 = self.emit(ValueType::U32, IrOp::ConstU32(1));
        let c23 = self.emit(ValueType::U32, IrOp::ConstU32(23));
        let c31 = self.emit(ValueType::U32, IrOp::ConstU32(31));
        let c_exp_mask = self.emit(ValueType::U32, IrOp::ConstU32(0xFF));
        let c_mant_mask = self.emit(ValueType::U32, IrOp::ConstU32(0x007F_FFFF));
        let c_qnan_bit = self.emit(ValueType::U32, IrOp::ConstU32(0x0040_0000));

        let sign_u = self.emit(ValueType::U32, IrOp::Lshr(u, c31));
        let is_neg = self.emit(
            ValueType::Bool,
            IrOp::CmpU32 {
                op: CmpOp::Ne,
                lhs: sign_u,
                rhs: c0,
            },
        );
        let exp_raw = self.emit(ValueType::U32, IrOp::Lshr(u, c23));
        let exp = self.emit(ValueType::U32, IrOp::BitAnd(exp_raw, c_exp_mask));
        let mant = self.emit(ValueType::U32, IrOp::BitAnd(u, c_mant_mask));

        let exp_zero = self.emit(
            ValueType::Bool,
            IrOp::CmpU32 {
                op: CmpOp::Eq,
                lhs: exp,
                rhs: c0,
            },
        );
        let exp_max = self.emit(
            ValueType::Bool,
            IrOp::CmpU32 {
                op: CmpOp::Eq,
                lhs: exp,
                rhs: c_exp_mask,
            },
        );
        let mant_zero = self.emit(
            ValueType::Bool,
            IrOp::CmpU32 {
                op: CmpOp::Eq,
                lhs: mant,
                rhs: c0,
            },
        );
        let qnan_and = self.emit(ValueType::U32, IrOp::BitAnd(mant, c_qnan_bit));
        let is_qnan_bit = self.emit(
            ValueType::Bool,
            IrOp::CmpU32 {
                op: CmpOp::Ne,
                lhs: qnan_and,
                rhs: c0,
            },
        );

        let b_snan = self.emit(ValueType::U32, IrOp::ConstU32(0));
        let b_qnan = self.emit(ValueType::U32, IrOp::ConstU32(1));
        let b_neg_inf = self.emit(ValueType::U32, IrOp::ConstU32(2));
        let b_neg_norm = self.emit(ValueType::U32, IrOp::ConstU32(3));
        let b_neg_sub = self.emit(ValueType::U32, IrOp::ConstU32(4));
        let b_neg_zero = self.emit(ValueType::U32, IrOp::ConstU32(5));
        let b_pos_zero = self.emit(ValueType::U32, IrOp::ConstU32(6));
        let b_pos_sub = self.emit(ValueType::U32, IrOp::ConstU32(7));
        let b_pos_norm = self.emit(ValueType::U32, IrOp::ConstU32(8));
        let b_pos_inf = self.emit(ValueType::U32, IrOp::ConstU32(9));

        let zero_idx = self.emit(
            ValueType::U32,
            IrOp::Select {
                cond: is_neg,
                on_true: b_neg_zero,
                on_false: b_pos_zero,
            },
        );
        let sub_idx = self.emit(
            ValueType::U32,
            IrOp::Select {
                cond: is_neg,
                on_true: b_neg_sub,
                on_false: b_pos_sub,
            },
        );
        let norm_idx = self.emit(
            ValueType::U32,
            IrOp::Select {
                cond: is_neg,
                on_true: b_neg_norm,
                on_false: b_pos_norm,
            },
        );
        let inf_idx = self.emit(
            ValueType::U32,
            IrOp::Select {
                cond: is_neg,
                on_true: b_neg_inf,
                on_false: b_pos_inf,
            },
        );
        let nan_idx = self.emit(
            ValueType::U32,
            IrOp::Select {
                cond: is_qnan_bit,
                on_true: b_qnan,
                on_false: b_snan,
            },
        );

        let zero_or_sub = self.emit(
            ValueType::U32,
            IrOp::Select {
                cond: mant_zero,
                on_true: zero_idx,
                on_false: sub_idx,
            },
        );
        let inf_or_nan = self.emit(
            ValueType::U32,
            IrOp::Select {
                cond: mant_zero,
                on_true: inf_idx,
                on_false: nan_idx,
            },
        );
        let non_zero_exp = self.emit(
            ValueType::U32,
            IrOp::Select {
                cond: exp_max,
                on_true: inf_or_nan,
                on_false: norm_idx,
            },
        );
        let class_bit = self.emit(
            ValueType::U32,
            IrOp::Select {
                cond: exp_zero,
                on_true: zero_or_sub,
                on_false: non_zero_exp,
            },
        );

        let shifted = self.emit(ValueType::U32, IrOp::Lshr(mask, class_bit));
        let masked = self.emit(ValueType::U32, IrOp::BitAnd(shifted, c1));
        self.emit(
            ValueType::Bool,
            IrOp::CmpU32 {
                op: CmpOp::Ne,
                lhs: masked,
                rhs: c0,
            },
        )
    }

    fn write_sgpr(&mut self, s: Sgpr, val: ValueId) {
        match s {
            106 => {
                // VCC_LO: mantener sincronizados `vcc` y `sgpr[106]`.
                self.sgpr[106] = Some(val);
                self.vcc = Some(self.coerce(val, ValueType::Bool));
                if self.cfg_mode {
                    self.dirty_sgpr[106] = true;
                    self.dirty_vcc = true;
                }
            }
            107 => {
                self.sgpr[107] = Some(val);
                if self.cfg_mode {
                    self.dirty_sgpr[107] = true;
                }
            }
            124 => {
                self.m0 = Some(val);
                if self.cfg_mode {
                    self.dirty_m0 = true;
                }
            }
            126 => {
                // EXEC_LO: actualizar predicado booleano single-lane.
                self.set_exec(val);
            }
            127 => {
                // EXEC_HI: ignorado en modelo booleano single-lane.
            }
            _ => {
                if (s as usize) < self.sgpr.len() {
                    self.sgpr[s as usize] = Some(val);
                    if self.cfg_mode {
                        self.dirty_sgpr[s as usize] = true;
                    }
                }
            }
        }
    }

    fn write_vgpr(&mut self, v: Vgpr, val: ValueId) {
        let final_val = if let Some(pred) = self.read_exec_opt() {
            let val_ty = self.type_of(val);
            let old = if self.cfg_mode {
                self.read_vgpr(v, val_ty)
            } else if let Some(prev) = self.vgpr[v as usize] {
                self.coerce(prev, val_ty)
            } else {
                self.emit_zero(val_ty)
            };
            self.emit(
                val_ty,
                IrOp::Select {
                    cond: pred,
                    on_true: val,
                    on_false: old,
                },
            )
        } else {
            val
        };
        self.vgpr[v as usize] = Some(final_val);
        self.packed_f16[v as usize] = None;
        if self.cfg_mode {
            self.dirty_vgpr[v as usize] = true;
        }
    }
}

/// Fase 17: pre-pasada determinista que descubre todos los descriptores `T#` muestreados
/// en el programa y los ordena por `(sbase, offset_bytes)` para que el slot `0..7` en
/// `Set 0` binding 1 coincida con el orden de extracción de la SRT en `pm4.rs`.
fn collect_sampled_tsharp_slots(decoded: &DecodedProgram, only_3d: bool, max_slots: usize) -> Vec<(u8, i32, u8)> {
    let mut sgpr_origin: [Option<(u8, i32)>; 108] = [None; 108];
    let mut keys: Vec<(u8, i32, u8)> = Vec::new();
    for inst in &decoded.instructions {
        match &inst.kind {
            DecodedKind::Sopp { op: SoppOp::EndPgm, .. } => break,
            DecodedKind::Smem { op, sdata, sbase, offset, .. } => {
                let count = op.dword_count() as usize;
                let base_idx = *sdata as usize;
                if count >= 4 && base_idx < sgpr_origin.len() {
                    // Registrar el origen SRT para el registro base (y cada bloque de 4 SGPRs).
                    for step in (0..count).step_by(4) {
                        if base_idx + step < sgpr_origin.len() {
                            sgpr_origin[base_idx + step] = Some((*sbase, *offset + (step as i32) * 4));
                        }
                    }
                }
            }
            DecodedKind::Mimg { op, dim, srsrc, .. } => {
                let is_3d = *dim == 2;
                let is_gather = matches!(op, MimgOp::Gather4Lz | MimgOp::Gather4CLz);
                let match_dim = if only_3d { is_3d && !is_gather } else { !is_3d || is_gather };
                if match_dim
                    && matches!(
                        op,
                        MimgOp::Sample
                            | MimgOp::SampleLz
                            | MimgOp::SampleL
                            | MimgOp::SampleLzO
                            | MimgOp::SampleExt(_)
                            | MimgOp::Gather4Lz
                            | MimgOp::Gather4CLz
                            | MimgOp::Load
                            | MimgOp::GetResInfo
                    )
                {
                    let key = if let Some((sb, off)) = sgpr_origin.get(*srsrc as usize).and_then(|x| *x) {
                        (sb, off, 0u8)
                    } else {
                        (0xFFu8, i32::from(*srsrc), *srsrc)
                    };
                    if !keys.contains(&key) {
                        keys.push(key);
                    }
                }
            }
            _ => {}
        }
    }
    // Ordenar por `(sbase, offset)` para alinear el slot SPIR-V con el orden creciente en la SRT.
    keys.sort_unstable();
    keys.truncate(max_slots);
    keys
}

/// Fase 19 (ABI v10/v18): pre-pasada determinista que descubre todos los descriptores UAV `T#`
/// escritos por `MimgOp::Store` (separando 2D en binding 3 y 3D en binding 6).
fn collect_uav_tsharp_slots(decoded: &DecodedProgram, only_3d: bool, max_slots: usize) -> Vec<(u8, i32, u8)> {
    let mut sgpr_origin: [Option<(u8, i32)>; 108] = [None; 108];
    let mut keys: Vec<(u8, i32, u8)> = Vec::new();
    for inst in &decoded.instructions {
        match &inst.kind {
            DecodedKind::Sopp { op: SoppOp::EndPgm, .. } => break,
            DecodedKind::Smem { op, sdata, sbase, offset, .. } => {
                let count = op.dword_count() as usize;
                let base_idx = *sdata as usize;
                if count >= 4 && base_idx < sgpr_origin.len() {
                    for step in (0..count).step_by(4) {
                        if base_idx + step < sgpr_origin.len() {
                            sgpr_origin[base_idx + step] = Some((*sbase, *offset + (step as i32) * 4));
                        }
                    }
                }
            }
            DecodedKind::Mimg { op, dim, srsrc, .. }
                if matches!(op, MimgOp::Store) && ((*dim == 2) == only_3d) =>
            {
                let key = if let Some((sb, off)) = sgpr_origin.get(*srsrc as usize).and_then(|x| *x) {
                    (sb, off, 0u8)
                } else {
                    (0xFFu8, i32::from(*srsrc), *srsrc)
                };
                if !keys.contains(&key) {
                    keys.push(key);
                }
            }
            _ => {}
        }
    }
    keys.sort_unstable();
    keys.truncate(max_slots);
    keys
}

/// Convierte un [`DecodedProgram`] RDNA2 a un módulo IR SSA tipado para la etapa dada.
pub fn lower_decoded_to_ir(
    stage: ShaderStage,
    decoded: &DecodedProgram,
) -> Result<IrModule, &'static str> {
    lower_decoded_to_ir_with_options(stage, decoded, LiftOptions::default())
}

fn is_sopp_branch(op: SoppOp) -> bool {
    matches!(
        op,
        SoppOp::Branch
            | SoppOp::CBranchScc0
            | SoppOp::CBranchScc1
            | SoppOp::CBranchVccz
            | SoppOp::CBranchVccnz
            | SoppOp::CBranchExecz
            | SoppOp::CBranchExecnz
    )
}

fn kind_writes_exec(kind: &DecodedKind) -> bool {
    match kind {
        DecodedKind::Sop1 { op, sdst, .. } => {
            *sdst == 126
                || matches!(
                    op,
                    Sop1Op::AndSaveexecB64
                        | Sop1Op::OrSaveexecB64
                        | Sop1Op::XorSaveexecB64
                        | Sop1Op::Andn2SaveexecB64
                        | Sop1Op::Orn2SaveexecB64
                        | Sop1Op::AndSaveexecB32
                        | Sop1Op::OrSaveexecB32
                        | Sop1Op::XorSaveexecB32
                        | Sop1Op::Andn2SaveexecB32
                )
        }
        DecodedKind::Sop2 { sdst, .. }
        | DecodedKind::Sopk { sdst, .. }
        | DecodedKind::Smem { sdata: sdst, .. } => *sdst == 126,
        DecodedKind::Vopc { sdst, .. } => *sdst == Some(126),
        DecodedKind::Vop3 { sdst, .. } => *sdst == 126,
        _ => false,
    }
}

/// Fase 17: convierte un [`DecodedProgram`] RDNA2 a IR SSA inyectando opciones PM4 reales
/// (`workgroup_size` y `compute_pgm_rsrc2`) para Compute Shaders.
pub fn lower_decoded_to_ir_with_options(
    stage: ShaderStage,
    decoded: &DecodedProgram,
    opts: LiftOptions,
) -> Result<IrModule, &'static str> {
    if decoded.instructions.is_empty() {
        return Err("empty decoded RDNA2 program");
    }

    let tsharp_slot_map = collect_sampled_tsharp_slots(decoded, false, MAX_SAMPLED_TEXTURES);
    let tsharp3d_slot_map = collect_sampled_tsharp_slots(decoded, true, MAX_SAMPLED_TEX3D);
    let uav_slot_map = if stage == ShaderStage::Compute {
        collect_uav_tsharp_slots(decoded, false, MAX_UAV_IMAGES)
    } else {
        Vec::new()
    };
    let uav3d_slot_map = if stage == ShaderStage::Compute {
        collect_uav_tsharp_slots(decoded, true, MAX_UAV_3D_IMAGES)
    } else {
        Vec::new()
    };
    let mut ctx = LowerCtx::new(
        stage,
        opts,
        tsharp_slot_map,
        uav_slot_map,
        tsharp3d_slot_map,
        uav3d_slot_map,
    );

    // Fase 19 (ABI v15): detectar ramas reales (`SoppOp::Branch`/`CBranch*`) con destino válido.
    // Si el shader no tiene ramas, se mantiene intacta la emisión lineal SSA.
    let mut offset_to_idx: std::collections::HashMap<isize, usize> =
        std::collections::HashMap::with_capacity(decoded.instructions.len());
    let mut first_endpgm: Option<usize> = None;
    for (idx, inst) in decoded.instructions.iter().enumerate() {
        offset_to_idx.insert(inst.offset as isize, idx);
        if first_endpgm.is_none()
            && matches!(inst.kind, DecodedKind::Sopp { op: SoppOp::EndPgm, .. })
        {
            first_endpgm = Some(idx);
        }
    }

    let mut has_cfg_branches = false;
    let mut max_target_idx = 0usize;
    let mut branch_targets: Vec<(usize, usize)> = Vec::new();
    let scan_limit = first_endpgm
        .map(|i| i + 1)
        .unwrap_or(decoded.instructions.len());
    for (idx, inst) in decoded.instructions[..scan_limit].iter().enumerate() {
        if let DecodedKind::Sopp { op, simm16 } = inst.kind {
            if is_sopp_branch(op) {
                let target_off = (inst.offset as isize) + 4 + (simm16 as isize) * 4;
                if let Some(&t_idx) = offset_to_idx.get(&target_off) {
                    has_cfg_branches = true;
                    if t_idx > max_target_idx {
                        max_target_idx = t_idx;
                    }
                    branch_targets.push((idx, t_idx));
                }
            }
        }
    }

    let cfg_limit = if has_cfg_branches {
        first_endpgm
            .map(|e| e.max(max_target_idx) + 1)
            .unwrap_or(decoded.instructions.len())
            .min(decoded.instructions.len())
    } else {
        decoded.instructions.len()
    };

    let mut block_spans: Vec<(usize, usize)> = Vec::new();
    let mut offset_to_block: std::collections::HashMap<isize, u32> =
        std::collections::HashMap::new();
    let mut blocks: Vec<IrBlock> = Vec::new();

    if has_cfg_branches {
        let mut leaders = std::collections::BTreeSet::new();
        leaders.insert(0usize);
        for &(src_idx, dst_idx) in &branch_targets {
            if dst_idx < cfg_limit {
                leaders.insert(dst_idx);
            }
            if src_idx + 1 < cfg_limit {
                leaders.insert(src_idx + 1);
            }
        }
        for (idx, inst) in decoded.instructions[..cfg_limit].iter().enumerate() {
            if matches!(inst.kind, DecodedKind::Sopp { op: SoppOp::EndPgm, .. })
                && idx + 1 < cfg_limit
            {
                leaders.insert(idx + 1);
            }
        }
        let leader_vec: Vec<usize> = leaders.into_iter().collect();
        for (b_idx, &start_i) in leader_vec.iter().enumerate() {
            let end_i = leader_vec.get(b_idx + 1).copied().unwrap_or(cfg_limit);
            if start_i < end_i {
                let block_id = (block_spans.len() + 1) as u32; // +1 por bloque prólogo 0
                offset_to_block.insert(decoded.instructions[start_i].offset as isize, block_id);
                block_spans.push((start_i, end_i));
            }
        }
        ctx.cfg_mode = true;
        ctx.cfg_uses_exec = decoded.instructions[..cfg_limit]
            .iter()
            .any(|di| kind_writes_exec(&di.kind));
        // Fase 20: precargar `PushConstF32` en el prólogo para SGPR de usuario `s0..s3`
        // que la ABI no haya asignado a `WorkgroupId`. Evita que `read_sgpr` en `cfg_mode`
        // lea `0` desde la variable `Function` (causa raíz de `m0 == 0` en GDS `cs_80003f7b00`/
        // `cs_80003a8a00`, donde `rsrc2=0x986` asigna `user_sgpr=3` y `tgid_x=s3`).
        let pc_limit = if stage == ShaderStage::Compute
            && opts.compute_pgm_rsrc2 != 0
            && ((opts.compute_pgm_rsrc2 >> 7) & 0x7) != 0
        {
            (((opts.compute_pgm_rsrc2 >> 1) & 0x1F) as usize).min(4)
        } else {
            4
        };
        for s in 0..pc_limit {
            if ctx.sgpr[s].is_none() {
                ctx.uses_push_constants = true;
                let pc_f32 = ctx.emit(
                    ValueType::F32,
                    IrOp::LoadInput(InputSemantic::PushConstF32 { dword_index: s as u8 }),
                );
                let pc_u32 = ctx.coerce(pc_f32, ValueType::U32);
                ctx.sgpr[s] = Some(pc_u32);
            }
        }
        if ctx.cfg_uses_exec {
            let t_init = ctx.emit(ValueType::Bool, IrOp::ConstBool(true));
            ctx.exec = Some(t_init);
            ctx.dirty_exec = true;
        }
        ctx.mark_initial_abi_dirty();
        ctx.flush_dirty_regs();
        blocks.push(IrBlock {
            start: 0,
            end: ctx.insts.len(),
            term: IrTerminator::Fallthrough(1),
        });
        ctx.reset_block_cache();
    } else {
        block_spans.push((0, decoded.instructions.len()));
    }

    for (b_idx, &(start_i, end_i)) in block_spans.iter().enumerate() {
        let block_inst_start = ctx.insts.len();
        let mut explicit_term: Option<IrTerminator> = None;
        for inst in &decoded.instructions[start_i..end_i] {
            match &inst.kind {
                DecodedKind::Sopp { op, simm16 } => match op {
                    SoppOp::EndPgm => {
                        if ctx.cfg_mode {
                            ctx.flush_dirty_regs();
                            explicit_term = Some(IrTerminator::Return);
                        }
                        break;
                    }
                    SoppOp::Branch if ctx.cfg_mode => {
                        let target_off = (inst.offset as isize) + 4 + (*simm16 as isize) * 4;
                        if let Some(&t_bid) = offset_to_block.get(&target_off) {
                            ctx.flush_dirty_regs();
                            explicit_term = Some(IrTerminator::Branch(t_bid));
                            break;
                        }
                    }
                    SoppOp::CBranchScc0
                    | SoppOp::CBranchScc1
                    | SoppOp::CBranchVccz
                    | SoppOp::CBranchVccnz
                    | SoppOp::CBranchExecz
                    | SoppOp::CBranchExecnz
                        if ctx.cfg_mode =>
                    {
                        let target_off = (inst.offset as isize) + 4 + (*simm16 as isize) * 4;
                        if let Some(&t_bid) = offset_to_block.get(&target_off) {
                            let cond = match op {
                                SoppOp::CBranchScc0 => {
                                    let v = ctx.read_scc();
                                    ctx.emit_bool_not(v)
                                }
                                SoppOp::CBranchScc1 => ctx.read_scc(),
                                SoppOp::CBranchVccz => {
                                    let v = ctx.read_vcc_bool();
                                    ctx.emit_bool_not(v)
                                }
                                SoppOp::CBranchVccnz => ctx.read_vcc_bool(),
                                SoppOp::CBranchExecz => {
                                    let v = ctx.current_exec();
                                    ctx.emit_bool_not(v)
                                }
                                SoppOp::CBranchExecnz => ctx.current_exec(),
                                _ => unreachable!(),
                            };
                            ctx.flush_dirty_regs();
                            let fallthrough = if b_idx + 1 < block_spans.len() {
                                (b_idx + 2) as u32
                            } else {
                                u32::MAX
                            };
                            explicit_term = Some(IrTerminator::CondBranch {
                                cond,
                                target: t_bid,
                                fallthrough,
                            });
                            break;
                        }
                    }
                    SoppOp::Barrier => {
                        if stage == ShaderStage::Compute {
                            ctx.emit(ValueType::U32, IrOp::WorkgroupBarrier);
                        }
                    }
                    SoppOp::Nop | SoppOp::WaitCnt => {}
                    _ => {}
                },

            DecodedKind::Sop1 { op, sdst, ssrc0 } => {
                match op {
                    Sop1Op::MovB32 => {
                        let v = ctx.read_src(*ssrc0, ValueType::U32);
                        ctx.write_sgpr(*sdst, v);
                    }
                    Sop1Op::MovB64 => {
                        if matches!(*sdst, 106 | 126) || ctx.src_is_bool_mask(*ssrc0) {
                            let mask = ctx.read_src(*ssrc0, ValueType::Bool);
                            ctx.write_sgpr(*sdst, mask);
                        } else {
                            let lo = ctx.read_src(*ssrc0, ValueType::U32);
                            ctx.write_sgpr(*sdst, lo);
                            if let SrcOperand::Sgpr(s) = *ssrc0 {
                                let hi = ctx.read_sgpr(s.saturating_add(1), ValueType::U32);
                                ctx.write_sgpr(sdst.saturating_add(1), hi);
                            }
                        }
                    }
                    Sop1Op::NotB32 => {
                        let a = ctx.read_src(*ssrc0, ValueType::U32);
                        let v = ctx.emit(ValueType::U32, IrOp::BitNot(a));
                        ctx.write_sgpr(*sdst, v);
                    }
                    Sop1Op::NotB64 => {
                        if matches!(*sdst, 106 | 126) || ctx.src_is_bool_mask(*ssrc0) {
                            let a = ctx.read_src(*ssrc0, ValueType::Bool);
                            let v = ctx.emit_bool_not(a);
                            ctx.write_sgpr(*sdst, v);
                        } else {
                            let lo = ctx.read_src(*ssrc0, ValueType::U32);
                            let v_lo = ctx.emit(ValueType::U32, IrOp::BitNot(lo));
                            ctx.write_sgpr(*sdst, v_lo);
                            if let SrcOperand::Sgpr(s) = *ssrc0 {
                                let hi = ctx.read_sgpr(s.saturating_add(1), ValueType::U32);
                                let v_hi = ctx.emit(ValueType::U32, IrOp::BitNot(hi));
                                ctx.write_sgpr(sdst.saturating_add(1), v_hi);
                            }
                        }
                    }
                    Sop1Op::WqmB64 => {
                        // En modelo single-lane SPIR-V (sin quads auxiliares), WQM copia la máscara.
                        let mask = ctx.read_src(*ssrc0, ValueType::Bool);
                        ctx.write_sgpr(*sdst, mask);
                    }
                    Sop1Op::AndSaveexecB64
                    | Sop1Op::OrSaveexecB64
                    | Sop1Op::XorSaveexecB64
                    | Sop1Op::Andn2SaveexecB64
                    | Sop1Op::Orn2SaveexecB64
                    | Sop1Op::AndSaveexecB32
                    | Sop1Op::OrSaveexecB32
                    | Sop1Op::XorSaveexecB32
                    | Sop1Op::Andn2SaveexecB32 => {
                        let old_exec = ctx.current_exec();
                        let rhs = ctx.read_src(*ssrc0, ValueType::Bool);
                        let new_exec = match op {
                            Sop1Op::AndSaveexecB64 | Sop1Op::AndSaveexecB32 => {
                                ctx.emit_bool_and(old_exec, rhs)
                            }
                            Sop1Op::OrSaveexecB64 | Sop1Op::OrSaveexecB32 => {
                                ctx.emit_bool_or(old_exec, rhs)
                            }
                            Sop1Op::XorSaveexecB64 | Sop1Op::XorSaveexecB32 => {
                                ctx.emit_bool_xor(old_exec, rhs)
                            }
                            Sop1Op::Orn2SaveexecB64 => {
                                // AMD ISA: D = EXEC; EXEC = S0 | ~EXEC
                                let not_old = ctx.emit_bool_not(old_exec);
                                ctx.emit_bool_or(rhs, not_old)
                            }
                            _ => {
                                // AMD ISA: D = EXEC; EXEC = S0 & ~EXEC
                                let not_old = ctx.emit_bool_not(old_exec);
                                ctx.emit_bool_and(rhs, not_old)
                            }
                        };
                        ctx.write_sgpr(*sdst, old_exec);
                        ctx.set_exec(new_exec);
                        ctx.write_scc(new_exec);
                    }
                    Sop1Op::Other(_) => {
                        let v = ctx.read_src(*ssrc0, ValueType::U32);
                        ctx.write_sgpr(*sdst, v);
                    }
                }
            }

            DecodedKind::Sop2 {
                op,
                sdst,
                ssrc0,
                ssrc1,
            } => {
                let is_mask_op = matches!(*sdst, 106 | 126)
                    || ctx.src_is_bool_mask(*ssrc0)
                    || ctx.src_is_bool_mask(*ssrc1);
                let out = match op {
                    Sop2Op::AddU32 => {
                        let a = ctx.read_src(*ssrc0, ValueType::U32);
                        let b = ctx.read_src(*ssrc1, ValueType::U32);
                        ctx.emit(ValueType::U32, IrOp::AddU32(a, b))
                    }
                    Sop2Op::SubU32 => {
                        let a = ctx.read_src(*ssrc0, ValueType::U32);
                        let b = ctx.read_src(*ssrc1, ValueType::U32);
                        ctx.emit(ValueType::U32, IrOp::SubU32(a, b))
                    }
                    Sop2Op::AddI32 => {
                        let a = ctx.read_src(*ssrc0, ValueType::I32);
                        let b = ctx.read_src(*ssrc1, ValueType::I32);
                        ctx.emit(ValueType::I32, IrOp::AddI32(a, b))
                    }
                    Sop2Op::SubI32 => {
                        let a = ctx.read_src(*ssrc0, ValueType::I32);
                        let b = ctx.read_src(*ssrc1, ValueType::I32);
                        ctx.emit(ValueType::I32, IrOp::SubI32(a, b))
                    }
                    Sop2Op::SubbU32 => {
                        let a = ctx.read_src(*ssrc0, ValueType::U32);
                        let b = ctx.read_src(*ssrc1, ValueType::U32);
                        let scc_in = ctx.read_scc();
                        let borrow_in = ctx.coerce(scc_in, ValueType::U32);
                        let t0 = ctx.emit(ValueType::U32, IrOp::SubU32(a, b));
                        let r = ctx.emit(ValueType::U32, IrOp::SubU32(t0, borrow_in));
                        let b0 = ctx.emit(
                            ValueType::Bool,
                            IrOp::CmpU32 {
                                op: CmpOp::Lt,
                                lhs: a,
                                rhs: b,
                            },
                        );
                        let b1 = ctx.emit(
                            ValueType::Bool,
                            IrOp::CmpU32 {
                                op: CmpOp::Lt,
                                lhs: t0,
                                rhs: borrow_in,
                            },
                        );
                        let borrow_out = ctx.emit_bool_or(b0, b1);
                        ctx.write_scc(borrow_out);
                        r
                    }
                    Sop2Op::MulI32 => {
                        let a = ctx.read_src(*ssrc0, ValueType::I32);
                        let b = ctx.read_src(*ssrc1, ValueType::I32);
                        ctx.emit(ValueType::I32, IrOp::MulI32(a, b))
                    }
                    Sop2Op::AndB32 => {
                        let a = ctx.read_src(*ssrc0, ValueType::U32);
                        let b = ctx.read_src(*ssrc1, ValueType::U32);
                        ctx.emit(ValueType::U32, IrOp::BitAnd(a, b))
                    }
                    Sop2Op::OrB32 => {
                        let a = ctx.read_src(*ssrc0, ValueType::U32);
                        let b = ctx.read_src(*ssrc1, ValueType::U32);
                        ctx.emit(ValueType::U32, IrOp::BitOr(a, b))
                    }
                    Sop2Op::XorB32 => {
                        let a = ctx.read_src(*ssrc0, ValueType::U32);
                        let b = ctx.read_src(*ssrc1, ValueType::U32);
                        ctx.emit(ValueType::U32, IrOp::BitXor(a, b))
                    }
                    Sop2Op::MinI32 => {
                        let a = ctx.read_src(*ssrc0, ValueType::I32);
                        let b = ctx.read_src(*ssrc1, ValueType::I32);
                        let cond = ctx.emit(ValueType::Bool, IrOp::CmpI32 { op: CmpOp::Lt, lhs: a, rhs: b });
                        ctx.emit(ValueType::I32, IrOp::Select { cond, on_true: a, on_false: b })
                    }
                    Sop2Op::MinU32 => {
                        let a = ctx.read_src(*ssrc0, ValueType::U32);
                        let b = ctx.read_src(*ssrc1, ValueType::U32);
                        let cond = ctx.emit(ValueType::Bool, IrOp::CmpU32 { op: CmpOp::Lt, lhs: a, rhs: b });
                        ctx.emit(ValueType::U32, IrOp::Select { cond, on_true: a, on_false: b })
                    }
                    Sop2Op::MaxI32 => {
                        let a = ctx.read_src(*ssrc0, ValueType::I32);
                        let b = ctx.read_src(*ssrc1, ValueType::I32);
                        let cond = ctx.emit(ValueType::Bool, IrOp::CmpI32 { op: CmpOp::Gt, lhs: a, rhs: b });
                        ctx.emit(ValueType::I32, IrOp::Select { cond, on_true: a, on_false: b })
                    }
                    Sop2Op::MaxU32 => {
                        let a = ctx.read_src(*ssrc0, ValueType::U32);
                        let b = ctx.read_src(*ssrc1, ValueType::U32);
                        let cond = ctx.emit(ValueType::Bool, IrOp::CmpU32 { op: CmpOp::Gt, lhs: a, rhs: b });
                        ctx.emit(ValueType::U32, IrOp::Select { cond, on_true: a, on_false: b })
                    }
                    Sop2Op::Andn2B32 => {
                        let a = ctx.read_src(*ssrc0, ValueType::U32);
                        let b = ctx.read_src(*ssrc1, ValueType::U32);
                        let not_b = ctx.emit(ValueType::U32, IrOp::BitNot(b));
                        ctx.emit(ValueType::U32, IrOp::BitAnd(a, not_b))
                    }
                    Sop2Op::Orn2B32 => {
                        let a = ctx.read_src(*ssrc0, ValueType::U32);
                        let b = ctx.read_src(*ssrc1, ValueType::U32);
                        let not_b = ctx.emit(ValueType::U32, IrOp::BitNot(b));
                        ctx.emit(ValueType::U32, IrOp::BitOr(a, not_b))
                    }
                    Sop2Op::NandB32 => {
                        let a = ctx.read_src(*ssrc0, ValueType::U32);
                        let b = ctx.read_src(*ssrc1, ValueType::U32);
                        let ab = ctx.emit(ValueType::U32, IrOp::BitAnd(a, b));
                        ctx.emit(ValueType::U32, IrOp::BitNot(ab))
                    }
                    Sop2Op::NorB32 => {
                        let a = ctx.read_src(*ssrc0, ValueType::U32);
                        let b = ctx.read_src(*ssrc1, ValueType::U32);
                        let ab = ctx.emit(ValueType::U32, IrOp::BitOr(a, b));
                        ctx.emit(ValueType::U32, IrOp::BitNot(ab))
                    }
                    Sop2Op::XnorB32 => {
                        let a = ctx.read_src(*ssrc0, ValueType::U32);
                        let b = ctx.read_src(*ssrc1, ValueType::U32);
                        let ab = ctx.emit(ValueType::U32, IrOp::BitXor(a, b));
                        ctx.emit(ValueType::U32, IrOp::BitNot(ab))
                    }
                    Sop2Op::AndB64
                    | Sop2Op::OrB64
                    | Sop2Op::XorB64
                    | Sop2Op::Andn2B64
                    | Sop2Op::Orn2B64
                    | Sop2Op::NandB64
                    | Sop2Op::NorB64
                    | Sop2Op::XnorB64 => {
                        if is_mask_op {
                            let a = ctx.read_src(*ssrc0, ValueType::Bool);
                            let b = ctx.read_src(*ssrc1, ValueType::Bool);
                            let r = match op {
                                Sop2Op::AndB64 => ctx.emit_bool_and(a, b),
                                Sop2Op::OrB64 => ctx.emit_bool_or(a, b),
                                Sop2Op::XorB64 => ctx.emit_bool_xor(a, b),
                                Sop2Op::Andn2B64 => {
                                    let not_b = ctx.emit_bool_not(b);
                                    ctx.emit_bool_and(a, not_b)
                                }
                                Sop2Op::Orn2B64 => {
                                    let not_b = ctx.emit_bool_not(b);
                                    ctx.emit_bool_or(a, not_b)
                                }
                                Sop2Op::NandB64 => {
                                    let ab = ctx.emit_bool_and(a, b);
                                    ctx.emit_bool_not(ab)
                                }
                                Sop2Op::XnorB64 => {
                                    let ab = ctx.emit_bool_xor(a, b);
                                    ctx.emit_bool_not(ab)
                                }
                                _ => {
                                    let ab = ctx.emit_bool_or(a, b);
                                    ctx.emit_bool_not(ab)
                                }
                            };
                            ctx.write_scc(r);
                            r
                        } else {
                            let a = ctx.read_src(*ssrc0, ValueType::U32);
                            let b = ctx.read_src(*ssrc1, ValueType::U32);
                            match op {
                                Sop2Op::AndB64 => ctx.emit(ValueType::U32, IrOp::BitAnd(a, b)),
                                Sop2Op::OrB64 => ctx.emit(ValueType::U32, IrOp::BitOr(a, b)),
                                Sop2Op::XorB64 => ctx.emit(ValueType::U32, IrOp::BitXor(a, b)),
                                Sop2Op::Andn2B64 => {
                                    let not_b = ctx.emit(ValueType::U32, IrOp::BitNot(b));
                                    ctx.emit(ValueType::U32, IrOp::BitAnd(a, not_b))
                                }
                                Sop2Op::Orn2B64 => {
                                    let not_b = ctx.emit(ValueType::U32, IrOp::BitNot(b));
                                    ctx.emit(ValueType::U32, IrOp::BitOr(a, not_b))
                                }
                                Sop2Op::NandB64 => {
                                    let ab = ctx.emit(ValueType::U32, IrOp::BitAnd(a, b));
                                    ctx.emit(ValueType::U32, IrOp::BitNot(ab))
                                }
                                Sop2Op::XnorB64 => {
                                    let ab = ctx.emit(ValueType::U32, IrOp::BitXor(a, b));
                                    ctx.emit(ValueType::U32, IrOp::BitNot(ab))
                                }
                                _ => {
                                    let ab = ctx.emit(ValueType::U32, IrOp::BitOr(a, b));
                                    ctx.emit(ValueType::U32, IrOp::BitNot(ab))
                                }
                            }
                        }
                    }
                    Sop2Op::LshlB32 => {
                        let a = ctx.read_src(*ssrc0, ValueType::U32);
                        let b = ctx.read_src(*ssrc1, ValueType::U32);
                        let m31 = ctx.emit(ValueType::U32, IrOp::ConstU32(31));
                        let sh = ctx.emit(ValueType::U32, IrOp::BitAnd(b, m31));
                        ctx.emit(ValueType::U32, IrOp::Shl(a, sh))
                    }
                    Sop2Op::LshrB32 => {
                        let a = ctx.read_src(*ssrc0, ValueType::U32);
                        let b = ctx.read_src(*ssrc1, ValueType::U32);
                        let m31 = ctx.emit(ValueType::U32, IrOp::ConstU32(31));
                        let sh = ctx.emit(ValueType::U32, IrOp::BitAnd(b, m31));
                        ctx.emit(ValueType::U32, IrOp::Lshr(a, sh))
                    }
                    Sop2Op::AshrI32 => {
                        let a = ctx.read_src(*ssrc0, ValueType::I32);
                        let b = ctx.read_src(*ssrc1, ValueType::U32);
                        let m31 = ctx.emit(ValueType::U32, IrOp::ConstU32(31));
                        let sh = ctx.emit(ValueType::U32, IrOp::BitAnd(b, m31));
                        ctx.emit(ValueType::I32, IrOp::Ashr(a, sh))
                    }
                    Sop2Op::BfmB32 => {
                        let width_raw = ctx.read_src(*ssrc0, ValueType::U32);
                        let off_raw = ctx.read_src(*ssrc1, ValueType::U32);
                        let m31 = ctx.emit(ValueType::U32, IrOp::ConstU32(31));
                        let c1 = ctx.emit(ValueType::U32, IrOp::ConstU32(1));
                        let width = ctx.emit(ValueType::U32, IrOp::BitAnd(width_raw, m31));
                        let off = ctx.emit(ValueType::U32, IrOp::BitAnd(off_raw, m31));
                        let p2 = ctx.emit(ValueType::U32, IrOp::Shl(c1, width));
                        let mask = ctx.emit(ValueType::U32, IrOp::SubU32(p2, c1));
                        ctx.emit(ValueType::U32, IrOp::Shl(mask, off))
                    }
                    Sop2Op::BfeU32 | Sop2Op::BfeI32 => {
                        let src = ctx.read_src(*ssrc0, ValueType::U32);
                        let ctl = ctx.read_src(*ssrc1, ValueType::U32);
                        let c0 = ctx.emit(ValueType::U32, IrOp::ConstU32(0));
                        let c1 = ctx.emit(ValueType::U32, IrOp::ConstU32(1));
                        let c16 = ctx.emit(ValueType::U32, IrOp::ConstU32(16));
                        let c31 = ctx.emit(ValueType::U32, IrOp::ConstU32(31));
                        let c32 = ctx.emit(ValueType::U32, IrOp::ConstU32(32));
                        let c7f = ctx.emit(ValueType::U32, IrOp::ConstU32(0x7F));
                        let off = ctx.emit(ValueType::U32, IrOp::BitAnd(ctl, c31));
                        let w_hi = ctx.emit(ValueType::U32, IrOp::Lshr(ctl, c16));
                        let w = ctx.emit(ValueType::U32, IrOp::BitAnd(w_hi, c7f));
                        let w_is_zero = ctx.emit(ValueType::Bool, IrOp::CmpU32 { op: CmpOp::Eq, lhs: w, rhs: c0 });
                        let w_ge_32 = ctx.emit(ValueType::Bool, IrOp::CmpU32 { op: CmpOp::Ge, lhs: w, rhs: c32 });
                        let w_m31 = ctx.emit(ValueType::U32, IrOp::BitAnd(w, c31));
                        if matches!(op, Sop2Op::BfeU32) {
                            let shifted = ctx.emit(ValueType::U32, IrOp::Lshr(src, off));
                            let p2 = ctx.emit(ValueType::U32, IrOp::Shl(c1, w_m31));
                            let mask = ctx.emit(ValueType::U32, IrOp::SubU32(p2, c1));
                            let normal = ctx.emit(ValueType::U32, IrOp::BitAnd(shifted, mask));
                            let non_zero = ctx.emit(ValueType::U32, IrOp::Select { cond: w_ge_32, on_true: shifted, on_false: normal });
                            ctx.emit(ValueType::U32, IrOp::Select { cond: w_is_zero, on_true: c0, on_false: non_zero })
                        } else {
                            let src_i = ctx.coerce(src, ValueType::I32);
                            let full = ctx.emit(ValueType::I32, IrOp::Ashr(src_i, off));
                            let full_u = ctx.coerce(full, ValueType::U32);
                            let shifted = ctx.emit(ValueType::U32, IrOp::Lshr(src, off));
                            let sh_l_raw = ctx.emit(ValueType::U32, IrOp::SubU32(c32, w_m31));
                            let sh_l = ctx.emit(ValueType::U32, IrOp::BitAnd(sh_l_raw, c31));
                            let up = ctx.emit(ValueType::U32, IrOp::Shl(shifted, sh_l));
                            let up_i = ctx.coerce(up, ValueType::I32);
                            let normal_i = ctx.emit(ValueType::I32, IrOp::Ashr(up_i, sh_l));
                            let normal = ctx.coerce(normal_i, ValueType::U32);
                            let non_zero = ctx.emit(ValueType::U32, IrOp::Select { cond: w_ge_32, on_true: full_u, on_false: normal });
                            ctx.emit(ValueType::U32, IrOp::Select { cond: w_is_zero, on_true: c0, on_false: non_zero })
                        }
                    }
                    Sop2Op::AbsdiffI32 => {
                        let a = ctx.read_src(*ssrc0, ValueType::I32);
                        let b = ctx.read_src(*ssrc1, ValueType::I32);
                        let cond = ctx.emit(ValueType::Bool, IrOp::CmpI32 { op: CmpOp::Gt, lhs: a, rhs: b });
                        let ab = ctx.emit(ValueType::I32, IrOp::SubI32(a, b));
                        let ba = ctx.emit(ValueType::I32, IrOp::SubI32(b, a));
                        ctx.emit(ValueType::I32, IrOp::Select { cond, on_true: ab, on_false: ba })
                    }
                    Sop2Op::Lshl1AddU32 | Sop2Op::Lshl2AddU32 | Sop2Op::Lshl3AddU32 | Sop2Op::Lshl4AddU32 => {
                        let a = ctx.read_src(*ssrc0, ValueType::U32);
                        let b = ctx.read_src(*ssrc1, ValueType::U32);
                        let k = match op {
                            Sop2Op::Lshl1AddU32 => 1,
                            Sop2Op::Lshl2AddU32 => 2,
                            Sop2Op::Lshl3AddU32 => 3,
                            _ => 4,
                        };
                        let sh = ctx.emit(ValueType::U32, IrOp::ConstU32(k));
                        let shifted = ctx.emit(ValueType::U32, IrOp::Shl(a, sh));
                        ctx.emit(ValueType::U32, IrOp::AddU32(shifted, b))
                    }
                    Sop2Op::PackLlB32B16 => {
                        let a = ctx.read_src(*ssrc0, ValueType::U32);
                        let b = ctx.read_src(*ssrc1, ValueType::U32);
                        let m16 = ctx.emit(ValueType::U32, IrOp::ConstU32(0xFFFF));
                        let c16 = ctx.emit(ValueType::U32, IrOp::ConstU32(16));
                        let lo = ctx.emit(ValueType::U32, IrOp::BitAnd(a, m16));
                        let hi = ctx.emit(ValueType::U32, IrOp::Shl(b, c16));
                        ctx.emit(ValueType::U32, IrOp::BitOr(lo, hi))
                    }
                    Sop2Op::PackLhB32B16 => {
                        let a = ctx.read_src(*ssrc0, ValueType::U32);
                        let b = ctx.read_src(*ssrc1, ValueType::U32);
                        let m_lo = ctx.emit(ValueType::U32, IrOp::ConstU32(0x0000_FFFF));
                        let m_hi = ctx.emit(ValueType::U32, IrOp::ConstU32(0xFFFF_0000));
                        let lo = ctx.emit(ValueType::U32, IrOp::BitAnd(a, m_lo));
                        let hi = ctx.emit(ValueType::U32, IrOp::BitAnd(b, m_hi));
                        ctx.emit(ValueType::U32, IrOp::BitOr(lo, hi))
                    }
                    Sop2Op::PackHhB32B16 => {
                        let a = ctx.read_src(*ssrc0, ValueType::U32);
                        let b = ctx.read_src(*ssrc1, ValueType::U32);
                        let c16 = ctx.emit(ValueType::U32, IrOp::ConstU32(16));
                        let m_hi = ctx.emit(ValueType::U32, IrOp::ConstU32(0xFFFF_0000));
                        let lo = ctx.emit(ValueType::U32, IrOp::Lshr(a, c16));
                        let hi = ctx.emit(ValueType::U32, IrOp::BitAnd(b, m_hi));
                        ctx.emit(ValueType::U32, IrOp::BitOr(lo, hi))
                    }
                    Sop2Op::CselectB32 => {
                        let a = ctx.read_src(*ssrc0, ValueType::U32);
                        let b = ctx.read_src(*ssrc1, ValueType::U32);
                        let cond = ctx.read_scc();
                        ctx.emit(
                            ValueType::U32,
                            IrOp::Select {
                                cond,
                                on_true: a,
                                on_false: b,
                            },
                        )
                    }
                    Sop2Op::CselectB64 => {
                        let cond = ctx.read_scc();
                        if is_mask_op {
                            let a = ctx.read_src(*ssrc0, ValueType::Bool);
                            let b = ctx.read_src(*ssrc1, ValueType::Bool);
                            ctx.emit(
                                ValueType::Bool,
                                IrOp::Select {
                                    cond,
                                    on_true: a,
                                    on_false: b,
                                },
                            )
                        } else {
                            let a = ctx.read_src(*ssrc0, ValueType::U32);
                            let b = ctx.read_src(*ssrc1, ValueType::U32);
                            let lo = ctx.emit(
                                ValueType::U32,
                                IrOp::Select {
                                    cond,
                                    on_true: a,
                                    on_false: b,
                                },
                            );
                            if let (SrcOperand::Sgpr(sa), SrcOperand::Sgpr(sb)) = (*ssrc0, *ssrc1) {
                                let ha = ctx.read_sgpr(sa.saturating_add(1), ValueType::U32);
                                let hb = ctx.read_sgpr(sb.saturating_add(1), ValueType::U32);
                                let hi = ctx.emit(
                                    ValueType::U32,
                                    IrOp::Select {
                                        cond,
                                        on_true: ha,
                                        on_false: hb,
                                    },
                                );
                                ctx.write_sgpr(sdst.saturating_add(1), hi);
                            }
                            lo
                        }
                    }
                    Sop2Op::Other(_) => ctx.read_src(*ssrc0, ValueType::U32),
                };
                ctx.write_sgpr(*sdst, out);
            }

            DecodedKind::Sopk { op, sdst, simm16 } => {
                let imm = *simm16 as i32;
                match op {
                    SopkOp::MovkI32 => {
                        let v = ctx.emit(ValueType::I32, IrOp::ConstI32(imm));
                        ctx.write_sgpr(*sdst, v);
                    }
                    SopkOp::AddkI32 => {
                        let cur = ctx.read_sgpr(*sdst, ValueType::I32);
                        let rhs = ctx.emit(ValueType::I32, IrOp::ConstI32(imm));
                        let v = ctx.emit(ValueType::I32, IrOp::AddI32(cur, rhs));
                        ctx.write_sgpr(*sdst, v);
                    }
                    SopkOp::MulkI32 => {
                        let cur = ctx.read_sgpr(*sdst, ValueType::I32);
                        let rhs = ctx.emit(ValueType::I32, IrOp::ConstI32(imm));
                        let v = ctx.emit(ValueType::I32, IrOp::MulI32(cur, rhs));
                        ctx.write_sgpr(*sdst, v);
                    }
                    SopkOp::CmpkEqI32 => {
                        let cur = ctx.read_sgpr(*sdst, ValueType::I32);
                        let rhs = ctx.emit(ValueType::I32, IrOp::ConstI32(imm));
                        let eq = ctx.emit(
                            ValueType::Bool,
                            IrOp::CmpI32 {
                                op: CmpOp::Eq,
                                lhs: cur,
                                rhs,
                            },
                        );
                        ctx.write_scc(eq);
                    }
                    SopkOp::Other(_) => {}
                }
            }

            DecodedKind::Sopc { op, ssrc0, ssrc1 } => {
                let scc_val = match op {
                    SopcOp::CmpEqI32 | SopcOp::CmpLgI32 | SopcOp::CmpGtI32 | SopcOp::CmpGeI32
                    | SopcOp::CmpLtI32 | SopcOp::CmpLeI32 => {
                        let a = ctx.read_src(*ssrc0, ValueType::I32);
                        let b = ctx.read_src(*ssrc1, ValueType::I32);
                        let cmp = match op {
                            SopcOp::CmpEqI32 => CmpOp::Eq,
                            SopcOp::CmpLgI32 => CmpOp::Ne,
                            SopcOp::CmpGtI32 => CmpOp::Gt,
                            SopcOp::CmpGeI32 => CmpOp::Ge,
                            SopcOp::CmpLtI32 => CmpOp::Lt,
                            _ => CmpOp::Le,
                        };
                        ctx.emit(ValueType::Bool, IrOp::CmpI32 { op: cmp, lhs: a, rhs: b })
                    }
                    SopcOp::CmpEqU32 | SopcOp::CmpLgU32 | SopcOp::CmpGtU32 | SopcOp::CmpGeU32
                    | SopcOp::CmpLtU32 | SopcOp::CmpLeU32 => {
                        let a = ctx.read_src(*ssrc0, ValueType::U32);
                        let b = ctx.read_src(*ssrc1, ValueType::U32);
                        let cmp = match op {
                            SopcOp::CmpEqU32 => CmpOp::Eq,
                            SopcOp::CmpLgU32 => CmpOp::Ne,
                            SopcOp::CmpGtU32 => CmpOp::Gt,
                            SopcOp::CmpGeU32 => CmpOp::Ge,
                            SopcOp::CmpLtU32 => CmpOp::Lt,
                            _ => CmpOp::Le,
                        };
                        ctx.emit(ValueType::Bool, IrOp::CmpU32 { op: cmp, lhs: a, rhs: b })
                    }
                    SopcOp::Bitcmp1B32 => {
                        let a = ctx.read_src(*ssrc0, ValueType::U32);
                        let b = ctx.read_src(*ssrc1, ValueType::U32);
                        let m31 = ctx.emit(ValueType::U32, IrOp::ConstU32(31));
                        let bit_idx = ctx.emit(ValueType::U32, IrOp::BitAnd(b, m31));
                        let one = ctx.emit(ValueType::U32, IrOp::ConstU32(1));
                        let zero = ctx.emit(ValueType::U32, IrOp::ConstU32(0));
                        let mask = ctx.emit(ValueType::U32, IrOp::Shl(one, bit_idx));
                        let masked = ctx.emit(ValueType::U32, IrOp::BitAnd(a, mask));
                        ctx.emit(
                            ValueType::Bool,
                            IrOp::CmpU32 {
                                op: CmpOp::Ne,
                                lhs: masked,
                                rhs: zero,
                            },
                        )
                    }
                    SopcOp::CmpLgU64 => {
                        let read_u64 = |ctx: &mut LowerCtx, src: SrcOperand| -> (ValueId, ValueId) {
                            let lo = ctx.read_src(src, ValueType::U32);
                            let hi = match src {
                                SrcOperand::Sgpr(s) => ctx.read_sgpr(s.saturating_add(1), ValueType::U32),
                                SrcOperand::VccLo => ctx.read_sgpr(107, ValueType::U32),
                                SrcOperand::InlineInt(i) if i < 0 => {
                                    ctx.emit(ValueType::U32, IrOp::ConstU32(u32::MAX))
                                }
                                _ => ctx.emit_zero(ValueType::U32),
                            };
                            (lo, hi)
                        };
                        let (lo0, hi0) = read_u64(&mut ctx, *ssrc0);
                        let (lo1, hi1) = read_u64(&mut ctx, *ssrc1);
                        let ne_lo = ctx.emit(
                            ValueType::Bool,
                            IrOp::CmpU32 {
                                op: CmpOp::Ne,
                                lhs: lo0,
                                rhs: lo1,
                            },
                        );
                        let ne_hi = ctx.emit(
                            ValueType::Bool,
                            IrOp::CmpU32 {
                                op: CmpOp::Ne,
                                lhs: hi0,
                                rhs: hi1,
                            },
                        );
                        ctx.emit_bool_or(ne_lo, ne_hi)
                    }
                    SopcOp::Other(_) => ctx.emit(ValueType::Bool, IrOp::ConstBool(false)),
                };
                ctx.write_scc(scc_val);
            }

            DecodedKind::Smem {
                op,
                sdata,
                sbase,
                offset,
                soffset,
            } => {
                // Fase 15: levantamiento completo de SMEM/SRT.
                // - Para compatibilidad con shaders de muestra sin Set 0 (sbase==0, offset 0..12, <=4 dwords),
                //   se mantiene la lectura desde PushConstants (16 B).
                // - Para cualquier carga SRT/constantes real del juego (offset >= 16, count > 4 o sbase != 0),
                //   se leen todos los dwords desde el SSBO SMEM/SRT en Set 0 binding 2 (4 KiB = 1024 dwords).
                let count = op.dword_count();
                // Fase 17: registrar el origen SRT `(sbase, offset)` para bloques de 4/8 SGPRs
                // de modo que `MIMG` identifique qué textura `T#` de la SRT referencia `srsrc`.
                let is_buffer_load = matches!(
                    op,
                    SmemOp::BufferLoadDword
                        | SmemOp::BufferLoadDwordx2
                        | SmemOp::BufferLoadDwordx4
                        | SmemOp::BufferLoadDwordx8
                        | SmemOp::BufferLoadDwordx16
                );
                let cs_unmapped_smem =
                    stage == ShaderStage::Compute && (*sbase != 0 || is_buffer_load);
                if count >= 4 && *sbase == 0 && *soffset == 125 && !is_buffer_load && !cs_unmapped_smem {
                    let base_idx = *sdata as usize;
                    for step in (0..(count as usize)).step_by(4) {
                        if base_idx + step < ctx.sgpr_tsharp_origin.len() {
                            ctx.sgpr_tsharp_origin[base_idx + step] =
                                Some((*sbase, *offset + (step as i32) * 4));
                        }
                    }
                } else {
                    let base_idx = *sdata as usize;
                    for step in 0..(count as usize) {
                        if base_idx + step < ctx.sgpr_tsharp_origin.len() {
                            ctx.sgpr_tsharp_origin[base_idx + step] = None;
                        }
                    }
                }
                if stage == ShaderStage::Fragment && is_buffer_load && *soffset == 125 {
                    if let Some((0, srt_off_bytes)) =
                        ctx.sgpr_tsharp_origin.get(*sbase as usize).and_then(|x| *x)
                    {
                        if srt_off_bytes >= 0 && (srt_off_bytes & 3) == 0 {
                            let srt_dw = srt_off_bytes / 4;
                            let byte_off = (*offset).max(0);
                            let slot_opt = if let Some(pos) = ctx
                                .ind_smem_slots
                                .iter()
                                .position(|&(dw, off)| dw == srt_dw && off == byte_off)
                            {
                                Some(pos)
                            } else if ctx.ind_smem_slots.len() < MAX_INDIRECT_SMEM_SLOTS {
                                let pos = ctx.ind_smem_slots.len();
                                ctx.ind_smem_slots.push((srt_dw, byte_off));
                                Some(pos)
                            } else {
                                None
                            };
                            if let Some(slot_idx) = slot_opt {
                                ctx.uses_smem_ssbo = true;
                                let base_slot_dw = INDIRECT_SMEM_BASE_DWORD
                                    + (slot_idx as u32) * INDIRECT_SMEM_SLOT_DWORDS;
                                for i in 0..count {
                                    let val = if (i as u32) < INDIRECT_SMEM_SLOT_DWORDS {
                                        let idx = ctx.emit(
                                            ValueType::U32,
                                            IrOp::ConstU32(base_slot_dw + i as u32),
                                        );
                                        let raw = ctx.emit(
                                            ValueType::U32,
                                            IrOp::LoadSmemU32 { index: idx },
                                        );
                                        ctx.coerce(raw, ValueType::F32)
                                    } else {
                                        ctx.emit_zero(ValueType::F32)
                                    };
                                    ctx.write_sgpr(sdata.saturating_add(i), val);
                                }
                                continue;
                            }
                        }
                    }
                }
                let base_dword = (*offset).max(0) / 4;
                if cs_unmapped_smem {
                    // En Compute solo `s[0:1]` (SRT) está enlazado en Set 0 binding 2.
                    // Leer `sbase != 0` o `s_buffer_load*` desde la SRT devuelve basura
                    // (handles/floats) que dispara bucles CFG hasta el tope anti-TDR.
                    for i in 0..count {
                        let z = ctx.emit_zero(ValueType::U32);
                        ctx.write_sgpr(sdata.saturating_add(i), z);
                    }
                    continue;
                }
                // Fase 19: en Compute real PS5, `s0..s1` es el puntero SRT y `s0..s3` se reservan
                // para `COMPUTE_USER_DATA_0..3` (p. ej. `M0` GDS base|size en `s2`). Por ello en
                // Compute cualquier carga SMEM desde `s[0:1]` lee de Set 0 binding 2 (`LoadSmemU32`).
                let has_dyn_soffset = *soffset != 125;
                let use_smem_ssbo = stage == ShaderStage::Compute
                    || *sbase != 0
                    || base_dword >= 4
                    || count > 4
                    || has_dyn_soffset;
                if use_smem_ssbo {
                    ctx.uses_smem_ssbo = true;
                    // Fase 19 (ABI v14): en Vertex, aislar las cargas SMEM/V# en la mitad superior
                    // de Set 0 binding 2 (dwords 512..1023 = 2048 B) para no colisionar con la SRT del PS.
                    let vs_off = if stage == ShaderStage::Vertex {
                        if ctx.vs_smem_sbase < 0 && *sbase >= 8 && *sbase <= 20 && (*sbase & 3) == 0 {
                            ctx.vs_smem_sbase = *sbase as i8;
                        }
                        512u32
                    } else {
                        0u32
                    };
                    let dyn_base_dw = if has_dyn_soffset {
                        let soff_u32 = match *soffset {
                            106 => ctx.read_sgpr(106, ValueType::U32),
                            107 => ctx.read_sgpr(107, ValueType::U32),
                            124 => ctx.read_m0(),
                            s if s <= 105 => ctx.read_sgpr(s, ValueType::U32),
                            _ => ctx.emit_zero(ValueType::U32),
                        };
                        let off_bytes = if *offset != 0 {
                            let oc = ctx.emit(ValueType::U32, IrOp::ConstU32(*offset as u32));
                            ctx.emit(ValueType::U32, IrOp::AddU32(soff_u32, oc))
                        } else {
                            soff_u32
                        };
                        let c2 = ctx.emit(ValueType::U32, IrOp::ConstU32(2));
                        let dw = ctx.emit(ValueType::U32, IrOp::Lshr(off_bytes, c2));
                        if vs_off != 0 {
                            let vso = ctx.emit(ValueType::U32, IrOp::ConstU32(vs_off));
                            Some(ctx.emit(ValueType::U32, IrOp::AddU32(dw, vso)))
                        } else {
                            Some(dw)
                        }
                    } else {
                        None
                    };
                    for i in 0..count {
                        let idx = if let Some(base_id) = dyn_base_dw {
                            if i == 0 {
                                base_id
                            } else {
                                let ci = ctx.emit(ValueType::U32, IrOp::ConstU32(i as u32));
                                ctx.emit(ValueType::U32, IrOp::AddU32(base_id, ci))
                            }
                        } else {
                            let dw = vs_off.saturating_add((base_dword + i as i32).max(0) as u32);
                            ctx.emit(ValueType::U32, IrOp::ConstU32(dw))
                        };
                        let raw = ctx.emit(ValueType::U32, IrOp::LoadSmemU32 { index: idx });
                        let as_f32 = ctx.coerce(raw, ValueType::F32);
                        ctx.write_sgpr(sdata.saturating_add(i), as_f32);
                    }
                } else {
                    ctx.uses_push_constants = true;
                    for i in 0..count {
                        let dw = base_dword + (i as i32);
                        let val = if (0..4).contains(&dw) {
                            ctx.emit(
                                ValueType::F32,
                                IrOp::LoadInput(InputSemantic::PushConstF32 {
                                    dword_index: dw as u8,
                                }),
                            )
                        } else {
                            ctx.emit(ValueType::F32, IrOp::ConstF32(0))
                        };
                        ctx.write_sgpr(sdata.saturating_add(i), val);
                    }
                }
            }

            DecodedKind::Vop1 {
                op,
                vdst,
                src0,
                neg,
                abs,
                clamp,
            } => match op {
                Vop1Op::Nop => {}
                Vop1Op::MovB32 | Vop1Op::MovrelsB32 => {
                    // Preserva el tipo F32 si el origen es literal float o F32, y si no U32.
                    let pref = match src0 {
                        SrcOperand::InlineFloatBits(_) => ValueType::F32,
                        SrcOperand::Sgpr(s) => ctx
                            .sgpr
                            .get(*s as usize)
                            .and_then(|x| *x)
                            .map(|id| ctx.type_of(id))
                            .unwrap_or(ValueType::F32),
                        SrcOperand::Vgpr(v) => ctx.vgpr[*v as usize]
                            .map(|id| ctx.type_of(id))
                            .unwrap_or(ValueType::U32),
                        _ => ValueType::U32,
                    };
                    let mut val = ctx.read_src(*src0, pref);
                    if pref == ValueType::F32 {
                        val = ctx.apply_f32_mods(val, *abs, *neg);
                        val = ctx.apply_f32_clamp(val, *clamp);
                    }
                    ctx.write_vgpr(*vdst, val);
                }
                Vop1Op::ReadfirstlaneB32 => {
                    // En RDNA2 `v_readfirstlane_b32 sdst, src0`: el campo `vdst` codifica el SGPR destino.
                    let pref = match src0 {
                        SrcOperand::Vgpr(v) => ctx.vgpr[*v as usize]
                            .map(|id| ctx.type_of(id))
                            .unwrap_or(ValueType::U32),
                        _ => ValueType::U32,
                    };
                    let val = ctx.read_src(*src0, pref);
                    ctx.write_sgpr(*vdst, val);
                }
                Vop1Op::CvtF32I32 => {
                    let a = ctx.read_src(*src0, ValueType::I32);
                    let v = ctx.emit(ValueType::F32, IrOp::CvtF32I32(a));
                    let v = ctx.apply_f32_clamp(v, *clamp);
                    ctx.write_vgpr(*vdst, v);
                }
                Vop1Op::CvtF32U32 => {
                    let a = ctx.read_src(*src0, ValueType::U32);
                    let v = ctx.emit(ValueType::F32, IrOp::CvtF32U32(a));
                    let v = ctx.apply_f32_clamp(v, *clamp);
                    ctx.write_vgpr(*vdst, v);
                }
                Vop1Op::CvtU32F32 => {
                    let a = ctx.read_src(*src0, ValueType::F32);
                    let a = ctx.apply_f32_mods(a, *abs, *neg);
                    let v = ctx.emit(ValueType::U32, IrOp::CvtU32F32(a));
                    ctx.write_vgpr(*vdst, v);
                }
                Vop1Op::CvtI32F32 => {
                    let a = ctx.read_src(*src0, ValueType::F32);
                    let a = ctx.apply_f32_mods(a, *abs, *neg);
                    let v = ctx.emit(ValueType::I32, IrOp::CvtI32F32(a));
                    ctx.write_vgpr(*vdst, v);
                }
                Vop1Op::CvtF32F16 => {
                    let base = if let SrcOperand::Vgpr(r) = *src0 {
                        ctx.packed_f16[r as usize].map(|(lo, _)| lo)
                    } else {
                        None
                    };
                    let v = match base {
                        Some(lo) => lo,
                        None => {
                            let raw = ctx.read_src(*src0, ValueType::U32);
                            ctx.emit(ValueType::F32, IrOp::UnpackHalf2x16 { src: raw, hi: false })
                        }
                    };
                    let v = ctx.apply_f32_mods(v, *abs, *neg);
                    let v = ctx.apply_f32_clamp(v, *clamp);
                    ctx.write_vgpr(*vdst, v);
                }
                Vop1Op::CvtFlrI32F32 => {
                    let a = ctx.read_src(*src0, ValueType::F32);
                    let a = ctx.apply_f32_mods(a, *abs, *neg);
                    let f = ctx.emit(ValueType::F32, IrOp::FloorF32(a));
                    let v = ctx.emit(ValueType::I32, IrOp::CvtI32F32(f));
                    ctx.write_vgpr(*vdst, v);
                }
                Vop1Op::FractF32 => {
                    let a = ctx.read_src(*src0, ValueType::F32);
                    let a = ctx.apply_f32_mods(a, *abs, *neg);
                    let v = ctx.emit(ValueType::F32, IrOp::FractF32(a));
                    let v = ctx.apply_f32_clamp(v, *clamp);
                    ctx.write_vgpr(*vdst, v);
                }
                Vop1Op::TruncF32 => {
                    let a = ctx.read_src(*src0, ValueType::F32);
                    let a = ctx.apply_f32_mods(a, *abs, *neg);
                    let v = ctx.emit(ValueType::F32, IrOp::TruncF32(a));
                    let v = ctx.apply_f32_clamp(v, *clamp);
                    ctx.write_vgpr(*vdst, v);
                }
                Vop1Op::CeilF32 => {
                    let a = ctx.read_src(*src0, ValueType::F32);
                    let a = ctx.apply_f32_mods(a, *abs, *neg);
                    let v = ctx.emit(ValueType::F32, IrOp::CeilF32(a));
                    let v = ctx.apply_f32_clamp(v, *clamp);
                    ctx.write_vgpr(*vdst, v);
                }
                Vop1Op::FloorF32 => {
                    let a = ctx.read_src(*src0, ValueType::F32);
                    let a = ctx.apply_f32_mods(a, *abs, *neg);
                    let v = ctx.emit(ValueType::F32, IrOp::FloorF32(a));
                    let v = ctx.apply_f32_clamp(v, *clamp);
                    ctx.write_vgpr(*vdst, v);
                }
                Vop1Op::ExpF32 => {
                    let a = ctx.read_src(*src0, ValueType::F32);
                    let a = ctx.apply_f32_mods(a, *abs, *neg);
                    let v = ctx.emit(ValueType::F32, IrOp::Exp2F32(a));
                    let v = ctx.apply_f32_clamp(v, *clamp);
                    ctx.write_vgpr(*vdst, v);
                }
                Vop1Op::LogF32 => {
                    let a = ctx.read_src(*src0, ValueType::F32);
                    let a = ctx.apply_f32_mods(a, *abs, *neg);
                    let v = ctx.emit(ValueType::F32, IrOp::Log2F32(a));
                    let v = ctx.apply_f32_clamp(v, *clamp);
                    ctx.write_vgpr(*vdst, v);
                }
                Vop1Op::RcpF32 => {
                    let a = ctx.read_src(*src0, ValueType::F32);
                    let a = ctx.apply_f32_mods(a, *abs, *neg);
                    let v = ctx.emit(ValueType::F32, IrOp::RcpF32(a));
                    let v = ctx.apply_f32_clamp(v, *clamp);
                    ctx.write_vgpr(*vdst, v);
                }
                Vop1Op::RsqF32 => {
                    let a = ctx.read_src(*src0, ValueType::F32);
                    let a = ctx.apply_f32_mods(a, *abs, *neg);
                    let v = ctx.emit(ValueType::F32, IrOp::RsqF32(a));
                    let v = ctx.apply_f32_clamp(v, *clamp);
                    ctx.write_vgpr(*vdst, v);
                }
                Vop1Op::SqrtF32 => {
                    let a = ctx.read_src(*src0, ValueType::F32);
                    let a = ctx.apply_f32_mods(a, *abs, *neg);
                    let v = ctx.emit(ValueType::F32, IrOp::SqrtF32(a));
                    let v = ctx.apply_f32_clamp(v, *clamp);
                    ctx.write_vgpr(*vdst, v);
                }
                Vop1Op::SinF32 => {
                    let a = ctx.read_src(*src0, ValueType::F32);
                    let a = ctx.apply_f32_mods(a, *abs, *neg);
                    let v = ctx.emit(ValueType::F32, IrOp::SinF32(a));
                    let v = ctx.apply_f32_clamp(v, *clamp);
                    ctx.write_vgpr(*vdst, v);
                }
                Vop1Op::CosF32 => {
                    let a = ctx.read_src(*src0, ValueType::F32);
                    let a = ctx.apply_f32_mods(a, *abs, *neg);
                    let v = ctx.emit(ValueType::F32, IrOp::CosF32(a));
                    let v = ctx.apply_f32_clamp(v, *clamp);
                    ctx.write_vgpr(*vdst, v);
                }
                Vop1Op::Other(_) => {}
            },

            DecodedKind::Vop2 {
                op,
                vdst,
                src0,
                src1,
                neg,
                abs,
                clamp,
                literal,
                sdwa_src1_word0_sext,
            } => {
                let mut read_f32_mod = |src: SrcOperand, idx: u8| {
                    let v = ctx.read_src(src, ValueType::F32);
                    ctx.apply_f32_mods(v, ((abs >> idx) & 1) != 0, ((neg >> idx) & 1) != 0)
                };
                let out = match op {
                    Vop2Op::CndmaskB32 => {
                        let target_ty = match src1 {
                            SrcOperand::InlineFloatBits(_) => ValueType::F32,
                            SrcOperand::Sgpr(s) => ctx
                                .sgpr
                                .get(*s as usize)
                                .and_then(|x| *x)
                                .map(|id| ctx.type_of(id))
                                .unwrap_or(ValueType::F32),
                            SrcOperand::Vgpr(v) => ctx.vgpr[*v as usize]
                                .map(|id| ctx.type_of(id))
                                .unwrap_or(ValueType::F32),
                            _ => ValueType::F32,
                        };
                        let mut on_false = ctx.read_src(*src0, target_ty);
                        let mut on_true = ctx.read_src(*src1, target_ty);
                        if target_ty == ValueType::F32 {
                            on_false = ctx.apply_f32_mods(
                                on_false,
                                (abs & 1) != 0,
                                (neg & 1) != 0,
                            );
                            on_true = ctx.apply_f32_mods(
                                on_true,
                                ((abs >> 1) & 1) != 0,
                                ((neg >> 1) & 1) != 0,
                            );
                        }
                        let cond = ctx.read_vcc_bool();
                        let sel = ctx.emit(
                            target_ty,
                            IrOp::Select {
                                cond,
                                on_true,
                                on_false,
                            },
                        );
                        if target_ty == ValueType::F32 {
                            ctx.apply_f32_clamp(sel, *clamp)
                        } else {
                            sel
                        }
                    }
                    Vop2Op::AddF32 => {
                        let a = read_f32_mod(*src0, 0);
                        let b = read_f32_mod(*src1, 1);
                        let v = ctx.emit(ValueType::F32, IrOp::AddF32(a, b));
                        ctx.apply_f32_clamp(v, *clamp)
                    }
                    Vop2Op::SubF32 => {
                        let a = read_f32_mod(*src0, 0);
                        let b = read_f32_mod(*src1, 1);
                        let v = ctx.emit(ValueType::F32, IrOp::SubF32(a, b));
                        ctx.apply_f32_clamp(v, *clamp)
                    }
                    Vop2Op::SubrevF32 => {
                        let a = read_f32_mod(*src0, 0);
                        let b = read_f32_mod(*src1, 1);
                        let v = ctx.emit(ValueType::F32, IrOp::SubF32(b, a));
                        ctx.apply_f32_clamp(v, *clamp)
                    }
                    Vop2Op::MulF32 => {
                        let a = read_f32_mod(*src0, 0);
                        let b = read_f32_mod(*src1, 1);
                        let v = ctx.emit(ValueType::F32, IrOp::MulF32(a, b));
                        ctx.apply_f32_clamp(v, *clamp)
                    }
                    Vop2Op::MulU32U24 => {
                        let a = ctx.read_src(*src0, ValueType::U32);
                        let b = ctx.read_src(*src1, ValueType::U32);
                        let mask24 = ctx.emit(ValueType::U32, IrOp::ConstU32(0x00FF_FFFF));
                        let a24 = ctx.emit(ValueType::U32, IrOp::BitAnd(a, mask24));
                        let b24 = ctx.emit(ValueType::U32, IrOp::BitAnd(b, mask24));
                        ctx.emit(ValueType::U32, IrOp::MulI32(a24, b24))
                    }
                    Vop2Op::MinF32 => {
                        let a = read_f32_mod(*src0, 0);
                        let b = read_f32_mod(*src1, 1);
                        let v = ctx.emit(ValueType::F32, IrOp::MinF32(a, b));
                        ctx.apply_f32_clamp(v, *clamp)
                    }
                    Vop2Op::MaxF32 => {
                        let a = read_f32_mod(*src0, 0);
                        let b = read_f32_mod(*src1, 1);
                        let v = ctx.emit(ValueType::F32, IrOp::MaxF32(a, b));
                        ctx.apply_f32_clamp(v, *clamp)
                    }
                    Vop2Op::MinI32 => {
                        let a = ctx.read_src(*src0, ValueType::I32);
                        let b = ctx.read_src(*src1, ValueType::I32);
                        ctx.emit(ValueType::I32, IrOp::MinI32(a, b))
                    }
                    Vop2Op::MaxI32 => {
                        let a = ctx.read_src(*src0, ValueType::I32);
                        let b = ctx.read_src(*src1, ValueType::I32);
                        ctx.emit(ValueType::I32, IrOp::MaxI32(a, b))
                    }
                    Vop2Op::MinU32 => {
                        let a = ctx.read_src(*src0, ValueType::U32);
                        let b = ctx.read_src(*src1, ValueType::U32);
                        let lt = ctx.emit(
                            ValueType::Bool,
                            IrOp::CmpU32 {
                                op: CmpOp::Lt,
                                lhs: a,
                                rhs: b,
                            },
                        );
                        ctx.emit(
                            ValueType::U32,
                            IrOp::Select {
                                cond: lt,
                                on_true: a,
                                on_false: b,
                            },
                        )
                    }
                    Vop2Op::MaxU32 => {
                        let a = ctx.read_src(*src0, ValueType::U32);
                        let b = ctx.read_src(*src1, ValueType::U32);
                        let gt = ctx.emit(
                            ValueType::Bool,
                            IrOp::CmpU32 {
                                op: CmpOp::Gt,
                                lhs: a,
                                rhs: b,
                            },
                        );
                        ctx.emit(
                            ValueType::U32,
                            IrOp::Select {
                                cond: gt,
                                on_true: a,
                                on_false: b,
                            },
                        )
                    }
                    Vop2Op::FmacF32 | Vop2Op::MacF32 => {
                        let a = read_f32_mod(*src0, 0);
                        let b = read_f32_mod(*src1, 1);
                        let acc = ctx.read_vgpr(*vdst, ValueType::F32);
                        let v = ctx.emit(ValueType::F32, IrOp::FmaF32(a, b, acc));
                        ctx.apply_f32_clamp(v, *clamp)
                    }
                    Vop2Op::FmamkF32 => {
                        // v_fmamk_f32 vdst, src0, K, src1 => src0 * K + src1
                        let a = read_f32_mod(*src0, 0);
                        let c = read_f32_mod(*src1, 1);
                        let k = ctx.emit(ValueType::F32, IrOp::ConstF32(literal.unwrap_or(0)));
                        let v = ctx.emit(ValueType::F32, IrOp::FmaF32(a, k, c));
                        ctx.apply_f32_clamp(v, *clamp)
                    }
                    Vop2Op::FmaakF32 => {
                        // v_fmaak_f32 vdst, src0, src1, K => src0 * src1 + K
                        let a = read_f32_mod(*src0, 0);
                        let b = read_f32_mod(*src1, 1);
                        let k = ctx.emit(ValueType::F32, IrOp::ConstF32(literal.unwrap_or(0)));
                        let v = ctx.emit(ValueType::F32, IrOp::FmaF32(a, b, k));
                        ctx.apply_f32_clamp(v, *clamp)
                    }
                    Vop2Op::CvtPkrtzF16F32 => {
                        let lo_raw = read_f32_mod(*src0, 0);
                        let hi_raw = read_f32_mod(*src1, 1);
                        let lo = ctx.apply_f32_clamp(lo_raw, *clamp);
                        let hi = ctx.apply_f32_clamp(hi_raw, *clamp);
                        ctx.write_vgpr(*vdst, lo);
                        ctx.packed_f16[*vdst as usize] = Some((lo, hi));
                        continue;
                    }
                    Vop2Op::LshrrevB32 => {
                        // En RDNA2 v_lshrrev_b32: vdst = src1 >> (src0 & 31)
                        let shift = ctx.read_src(*src0, ValueType::U32);
                        let val = ctx.read_src(*src1, ValueType::U32);
                        ctx.emit(ValueType::U32, IrOp::Lshr(val, shift))
                    }
                    Vop2Op::AshrrevI32 => {
                        // En RDNA2 v_ashrrev_i32: vdst = (i32)src1 >> (src0 & 31)
                        let shift = ctx.read_src(*src0, ValueType::U32);
                        let val = ctx.read_src(*src1, ValueType::I32);
                        ctx.emit(ValueType::I32, IrOp::Ashr(val, shift))
                    }
                    Vop2Op::LshlrevB32 => {
                        let shift = ctx.read_src(*src0, ValueType::U32);
                        let val = ctx.read_src(*src1, ValueType::U32);
                        ctx.emit(ValueType::U32, IrOp::Shl(val, shift))
                    }
                    Vop2Op::AndB32 => {
                        let a = ctx.read_src(*src0, ValueType::U32);
                        let b = ctx.read_src(*src1, ValueType::U32);
                        ctx.emit(ValueType::U32, IrOp::BitAnd(a, b))
                    }
                    Vop2Op::OrB32 => {
                        let a = ctx.read_src(*src0, ValueType::U32);
                        let b = ctx.read_src(*src1, ValueType::U32);
                        ctx.emit(ValueType::U32, IrOp::BitOr(a, b))
                    }
                    Vop2Op::XorB32 => {
                        let a = ctx.read_src(*src0, ValueType::U32);
                        let b = ctx.read_src(*src1, ValueType::U32);
                        ctx.emit(ValueType::U32, IrOp::BitXor(a, b))
                    }
                    Vop2Op::AddNcU32 => {
                        let a = ctx.read_src(*src0, ValueType::U32);
                        let b = ctx.read_src(*src1, ValueType::U32);
                        ctx.emit(ValueType::U32, IrOp::AddU32(a, b))
                    }
                    Vop2Op::SubNcU32 => {
                        let a = ctx.read_src(*src0, ValueType::U32);
                        let b = ctx.read_src(*src1, ValueType::U32);
                        ctx.emit(ValueType::U32, IrOp::SubU32(a, b))
                    }
                    Vop2Op::SubrevNcU32 => {
                        let a = ctx.read_src(*src0, ValueType::U32);
                        let b = ctx.read_src(*src1, ValueType::U32);
                        ctx.emit(ValueType::U32, IrOp::SubU32(b, a))
                    }
                    Vop2Op::AddCoCiU32 => {
                        let a = ctx.read_src(*src0, ValueType::U32);
                        let mut b = ctx.read_src(*src1, ValueType::U32);
                        if *sdwa_src1_word0_sext {
                            let c16 = ctx.emit(ValueType::U32, IrOp::ConstU32(16));
                            let shl = ctx.emit(ValueType::U32, IrOp::Shl(b, c16));
                            let shl_i = ctx.coerce(shl, ValueType::I32);
                            let sxt = ctx.emit(ValueType::I32, IrOp::Ashr(shl_i, c16));
                            b = ctx.coerce(sxt, ValueType::U32);
                        }
                        let vcc_in = ctx.read_vcc_bool();
                        let carry_in = ctx.coerce(vcc_in, ValueType::U32);
                        let sum0 = ctx.emit(ValueType::U32, IrOp::AddU32(a, b));
                        let sum1 = ctx.emit(ValueType::U32, IrOp::AddU32(sum0, carry_in));
                        let c0 = ctx.emit(
                            ValueType::Bool,
                            IrOp::CmpU32 {
                                op: CmpOp::Lt,
                                lhs: sum0,
                                rhs: a,
                            },
                        );
                        let c1 = ctx.emit(
                            ValueType::Bool,
                            IrOp::CmpU32 {
                                op: CmpOp::Lt,
                                lhs: sum1,
                                rhs: sum0,
                            },
                        );
                        let carry_out = ctx.emit_bool_or(c0, c1);
                        ctx.write_vcc_bool(carry_out);
                        sum1
                    }
                    Vop2Op::Other(_) => continue,
                };
                ctx.write_vgpr(*vdst, out);
            }

            DecodedKind::Vopc {
                op,
                src0,
                src1,
                neg,
                abs,
                sdst,
                exec_write,
            } => {
                let mut read_f32_mod = |src: SrcOperand, idx: u8| {
                    let v = ctx.read_src(src, ValueType::F32);
                    ctx.apply_f32_mods(v, ((abs >> idx) & 1) != 0, ((neg >> idx) & 1) != 0)
                };
                let cond = match op {
                    VopcOp::CmpFF32 => ctx.emit(ValueType::Bool, IrOp::ConstBool(false)),
                    VopcOp::CmpTF32 => ctx.emit(ValueType::Bool, IrOp::ConstBool(true)),
                    VopcOp::CmpLtF32
                    | VopcOp::CmpEqF32
                    | VopcOp::CmpLeF32
                    | VopcOp::CmpGtF32
                    | VopcOp::CmpNeqF32
                    | VopcOp::CmpGeF32 => {
                        let a = read_f32_mod(*src0, 0);
                        let b = read_f32_mod(*src1, 1);
                        let cmp = match op {
                            VopcOp::CmpLtF32 => CmpOp::Lt,
                            VopcOp::CmpEqF32 => CmpOp::Eq,
                            VopcOp::CmpLeF32 => CmpOp::Le,
                            VopcOp::CmpGtF32 => CmpOp::Gt,
                            VopcOp::CmpNeqF32 => CmpOp::Ne,
                            _ => CmpOp::Ge,
                        };
                        ctx.emit(ValueType::Bool, IrOp::CmpF32 { op: cmp, lhs: a, rhs: b })
                    }
                    VopcOp::CmpOF32 | VopcOp::CmpUF32 => {
                        let a = read_f32_mod(*src0, 0);
                        let b = read_f32_mod(*src1, 1);
                        let a_ord = ctx.emit(
                            ValueType::Bool,
                            IrOp::CmpF32 {
                                op: CmpOp::Eq,
                                lhs: a,
                                rhs: a,
                            },
                        );
                        let b_ord = ctx.emit(
                            ValueType::Bool,
                            IrOp::CmpF32 {
                                op: CmpOp::Eq,
                                lhs: b,
                                rhs: b,
                            },
                        );
                        let f = ctx.emit(ValueType::Bool, IrOp::ConstBool(false));
                        let ordered = ctx.emit(
                            ValueType::Bool,
                            IrOp::Select {
                                cond: a_ord,
                                on_true: b_ord,
                                on_false: f,
                            },
                        );
                        if matches!(op, VopcOp::CmpUF32) {
                            ctx.emit_bool_not(ordered)
                        } else {
                            ordered
                        }
                    }
                    VopcOp::CmpNgeF32
                    | VopcOp::CmpNlgF32
                    | VopcOp::CmpNgtF32
                    | VopcOp::CmpNleF32
                    | VopcOp::CmpNeqUnordF32
                    | VopcOp::CmpNltF32 => {
                        let a = read_f32_mod(*src0, 0);
                        let b = read_f32_mod(*src1, 1);
                        let cmp = match op {
                            VopcOp::CmpNgeF32 => CmpOp::Ge,
                            VopcOp::CmpNlgF32 => CmpOp::Ne,
                            VopcOp::CmpNgtF32 => CmpOp::Gt,
                            VopcOp::CmpNleF32 => CmpOp::Le,
                            VopcOp::CmpNeqUnordF32 => CmpOp::Eq,
                            _ => CmpOp::Lt,
                        };
                        let ord =
                            ctx.emit(ValueType::Bool, IrOp::CmpF32 { op: cmp, lhs: a, rhs: b });
                        ctx.emit_bool_not(ord)
                    }
                    VopcOp::CmpClassF32 => {
                        let a = read_f32_mod(*src0, 0);
                        let mask = ctx.read_src(*src1, ValueType::U32);
                        ctx.emit_f32_class(a, mask)
                    }
                    VopcOp::CmpLtI32
                    | VopcOp::CmpEqI32
                    | VopcOp::CmpLeI32
                    | VopcOp::CmpGtI32
                    | VopcOp::CmpNeI32
                    | VopcOp::CmpGeI32 => {
                        let a = ctx.read_src(*src0, ValueType::I32);
                        let b = ctx.read_src(*src1, ValueType::I32);
                        let cmp = match op {
                            VopcOp::CmpLtI32 => CmpOp::Lt,
                            VopcOp::CmpEqI32 => CmpOp::Eq,
                            VopcOp::CmpLeI32 => CmpOp::Le,
                            VopcOp::CmpGtI32 => CmpOp::Gt,
                            VopcOp::CmpNeI32 => CmpOp::Ne,
                            _ => CmpOp::Ge,
                        };
                        ctx.emit(ValueType::Bool, IrOp::CmpI32 { op: cmp, lhs: a, rhs: b })
                    }
                    VopcOp::CmpLtU32
                    | VopcOp::CmpEqU32
                    | VopcOp::CmpLeU32
                    | VopcOp::CmpGtU32
                    | VopcOp::CmpNeU32
                    | VopcOp::CmpGeU32 => {
                        let a = ctx.read_src(*src0, ValueType::U32);
                        let b = ctx.read_src(*src1, ValueType::U32);
                        let cmp = match op {
                            VopcOp::CmpLtU32 => CmpOp::Lt,
                            VopcOp::CmpEqU32 => CmpOp::Eq,
                            VopcOp::CmpLeU32 => CmpOp::Le,
                            VopcOp::CmpGtU32 => CmpOp::Gt,
                            VopcOp::CmpNeU32 => CmpOp::Ne,
                            _ => CmpOp::Ge,
                        };
                        ctx.emit(ValueType::Bool, IrOp::CmpU32 { op: cmp, lhs: a, rhs: b })
                    }
                    VopcOp::Other(_) => ctx.emit(ValueType::Bool, IrOp::ConstBool(false)),
                };
                if *exec_write {
                    // En lowering single-lane V_CMPX actualiza EXEC = EXEC && cond sin pisar VCC.
                    let cur = ctx.current_exec();
                    let next = ctx.emit_bool_and(cur, cond);
                    ctx.set_exec(next);
                } else if let Some(s) = *sdst {
                    ctx.write_sgpr(s, cond);
                } else {
                    ctx.write_vcc_bool(cond);
                }
            }

            DecodedKind::Vop3 {
                op,
                vdst,
                sdst,
                src0,
                src1,
                src2,
                neg,
                abs,
                clamp,
            } => {
                let mut read_f32_mod = |src: SrcOperand, idx: u8| {
                    let v = ctx.read_src(src, ValueType::F32);
                    ctx.apply_f32_mods(v, ((abs >> idx) & 1) != 0, ((neg >> idx) & 1) != 0)
                };
                let out = match op {
                    Vop3Op::FmaF32 => {
                        let a = read_f32_mod(*src0, 0);
                        let b = read_f32_mod(*src1, 1);
                        let c = read_f32_mod(*src2, 2);
                        let v = ctx.emit(ValueType::F32, IrOp::FmaF32(a, b, c));
                        ctx.apply_f32_clamp(v, *clamp)
                    }
                    Vop3Op::AddF32 => {
                        let a = read_f32_mod(*src0, 0);
                        let b = read_f32_mod(*src1, 1);
                        let v = ctx.emit(ValueType::F32, IrOp::AddF32(a, b));
                        ctx.apply_f32_clamp(v, *clamp)
                    }
                    Vop3Op::SubF32 => {
                        let a = read_f32_mod(*src0, 0);
                        let b = read_f32_mod(*src1, 1);
                        let v = ctx.emit(ValueType::F32, IrOp::SubF32(a, b));
                        ctx.apply_f32_clamp(v, *clamp)
                    }
                    Vop3Op::MulF32 => {
                        let a = read_f32_mod(*src0, 0);
                        let b = read_f32_mod(*src1, 1);
                        let v = ctx.emit(ValueType::F32, IrOp::MulF32(a, b));
                        ctx.apply_f32_clamp(v, *clamp)
                    }
                    Vop3Op::MinF32 => {
                        let a = read_f32_mod(*src0, 0);
                        let b = read_f32_mod(*src1, 1);
                        let v = ctx.emit(ValueType::F32, IrOp::MinF32(a, b));
                        ctx.apply_f32_clamp(v, *clamp)
                    }
                    Vop3Op::MaxF32 => {
                        let a = read_f32_mod(*src0, 0);
                        let b = read_f32_mod(*src1, 1);
                        let v = ctx.emit(ValueType::F32, IrOp::MaxF32(a, b));
                        ctx.apply_f32_clamp(v, *clamp)
                    }
                    Vop3Op::Min3F32 => {
                        let a = read_f32_mod(*src0, 0);
                        let b = read_f32_mod(*src1, 1);
                        let c = read_f32_mod(*src2, 2);
                        let ab = ctx.emit(ValueType::F32, IrOp::MinF32(a, b));
                        let v = ctx.emit(ValueType::F32, IrOp::MinF32(ab, c));
                        ctx.apply_f32_clamp(v, *clamp)
                    }
                    Vop3Op::Max3F32 => {
                        let a = read_f32_mod(*src0, 0);
                        let b = read_f32_mod(*src1, 1);
                        let c = read_f32_mod(*src2, 2);
                        let ab = ctx.emit(ValueType::F32, IrOp::MaxF32(a, b));
                        let v = ctx.emit(ValueType::F32, IrOp::MaxF32(ab, c));
                        ctx.apply_f32_clamp(v, *clamp)
                    }
                    Vop3Op::Med3F32 => {
                        let a = read_f32_mod(*src0, 0);
                        let b = read_f32_mod(*src1, 1);
                        let c = read_f32_mod(*src2, 2);
                        let lo = ctx.emit(ValueType::F32, IrOp::MinF32(a, b));
                        let hi = ctx.emit(ValueType::F32, IrOp::MaxF32(a, b));
                        let hi_c = ctx.emit(ValueType::F32, IrOp::MinF32(hi, c));
                        let v = ctx.emit(ValueType::F32, IrOp::MaxF32(lo, hi_c));
                        ctx.apply_f32_clamp(v, *clamp)
                    }
                    Vop3Op::Med3I32 => {
                        let a = ctx.read_src(*src0, ValueType::I32);
                        let b = ctx.read_src(*src1, ValueType::I32);
                        let c = ctx.read_src(*src2, ValueType::I32);
                        let lo = ctx.emit(ValueType::I32, IrOp::MinI32(a, b));
                        let hi = ctx.emit(ValueType::I32, IrOp::MaxI32(a, b));
                        let hi_c = ctx.emit(ValueType::I32, IrOp::MinI32(hi, c));
                        ctx.emit(ValueType::I32, IrOp::MaxI32(lo, hi_c))
                    }
                    Vop3Op::Med3U32 => {
                        let a = ctx.read_src(*src0, ValueType::U32);
                        let b = ctx.read_src(*src1, ValueType::U32);
                        let c = ctx.read_src(*src2, ValueType::U32);
                        let a_lt_b = ctx.emit(ValueType::Bool, IrOp::CmpU32 { op: CmpOp::Lt, lhs: a, rhs: b });
                        let lo = ctx.emit(ValueType::U32, IrOp::Select { cond: a_lt_b, on_true: a, on_false: b });
                        let hi = ctx.emit(ValueType::U32, IrOp::Select { cond: a_lt_b, on_true: b, on_false: a });
                        let hi_lt_c = ctx.emit(ValueType::Bool, IrOp::CmpU32 { op: CmpOp::Lt, lhs: hi, rhs: c });
                        let hi_c = ctx.emit(ValueType::U32, IrOp::Select { cond: hi_lt_c, on_true: hi, on_false: c });
                        let lo_gt_hic = ctx.emit(ValueType::Bool, IrOp::CmpU32 { op: CmpOp::Gt, lhs: lo, rhs: hi_c });
                        ctx.emit(ValueType::U32, IrOp::Select { cond: lo_gt_hic, on_true: lo, on_false: hi_c })
                    }
                    Vop3Op::CmpGtU64 => {
                        let read_u64 = |ctx: &mut LowerCtx, src: SrcOperand| -> (ValueId, ValueId) {
                            let lo = ctx.read_src(src, ValueType::U32);
                            let hi = match src {
                                SrcOperand::Sgpr(s) => ctx.read_sgpr(s.saturating_add(1), ValueType::U32),
                                SrcOperand::Vgpr(v) => ctx.read_vgpr(v.saturating_add(1), ValueType::U32),
                                SrcOperand::VccLo => ctx.read_sgpr(107, ValueType::U32),
                                SrcOperand::InlineInt(i) if i < 0 => {
                                    ctx.emit(ValueType::U32, IrOp::ConstU32(u32::MAX))
                                }
                                _ => ctx.emit_zero(ValueType::U32),
                            };
                            (lo, hi)
                        };
                        let (lo0, hi0) = read_u64(&mut ctx, *src0);
                        let (lo1, hi1) = read_u64(&mut ctx, *src1);
                        let hi_gt = ctx.emit(ValueType::Bool, IrOp::CmpU32 { op: CmpOp::Gt, lhs: hi0, rhs: hi1 });
                        let hi_eq = ctx.emit(ValueType::Bool, IrOp::CmpU32 { op: CmpOp::Eq, lhs: hi0, rhs: hi1 });
                        let lo_gt = ctx.emit(ValueType::Bool, IrOp::CmpU32 { op: CmpOp::Gt, lhs: lo0, rhs: lo1 });
                        let eq_and_gt = ctx.emit_bool_and(hi_eq, lo_gt);
                        let res = ctx.emit_bool_or(hi_gt, eq_and_gt);
                        ctx.write_sgpr(*sdst, res);
                        continue;
                    }
                    Vop3Op::AddCoU32 => {
                        let a = ctx.read_src(*src0, ValueType::U32);
                        let b = ctx.read_src(*src1, ValueType::U32);
                        let sum = ctx.emit(ValueType::U32, IrOp::AddU32(a, b));
                        let carry = ctx.emit(ValueType::Bool, IrOp::CmpU32 { op: CmpOp::Lt, lhs: sum, rhs: a });
                        ctx.write_sgpr(*sdst, carry);
                        sum
                    }
                    Vop3Op::AddCoCiU32 => {
                        let a = ctx.read_src(*src0, ValueType::U32);
                        let b = ctx.read_src(*src1, ValueType::U32);
                        let carry_b = ctx.read_src(*src2, ValueType::Bool);
                        let carry_in = ctx.coerce(carry_b, ValueType::U32);
                        let sum0 = ctx.emit(ValueType::U32, IrOp::AddU32(a, b));
                        let sum1 = ctx.emit(ValueType::U32, IrOp::AddU32(sum0, carry_in));
                        let c0 = ctx.emit(ValueType::Bool, IrOp::CmpU32 { op: CmpOp::Lt, lhs: sum0, rhs: a });
                        let c1 = ctx.emit(ValueType::Bool, IrOp::CmpU32 { op: CmpOp::Lt, lhs: sum1, rhs: sum0 });
                        let carry_out = ctx.emit_bool_or(c0, c1);
                        ctx.write_sgpr(*sdst, carry_out);
                        sum1
                    }
                    Vop3Op::MacF32 => {
                        let a = read_f32_mod(*src0, 0);
                        let b = read_f32_mod(*src1, 1);
                        let acc = ctx.read_vgpr(*vdst, ValueType::F32);
                        let v = ctx.emit(ValueType::F32, IrOp::FmaF32(a, b, acc));
                        ctx.apply_f32_clamp(v, *clamp)
                    }
                    Vop3Op::CndmaskB32 => {
                        let on_false = read_f32_mod(*src0, 0);
                        let on_true = read_f32_mod(*src1, 1);
                        let cond = ctx.read_src(*src2, ValueType::Bool);
                        let v = ctx.emit(
                            ValueType::F32,
                            IrOp::Select {
                                cond,
                                on_true,
                                on_false,
                            },
                        );
                        ctx.apply_f32_clamp(v, *clamp)
                    }
                    Vop3Op::MovB32 => {
                        let v = read_f32_mod(*src0, 0);
                        ctx.apply_f32_clamp(v, *clamp)
                    }
                    Vop3Op::CvtPkrtzF16F32 => {
                        let lo_raw = read_f32_mod(*src0, 0);
                        let hi_raw = read_f32_mod(*src1, 1);
                        let lo = ctx.apply_f32_clamp(lo_raw, *clamp);
                        let hi = ctx.apply_f32_clamp(hi_raw, *clamp);
                        ctx.write_vgpr(*vdst, lo);
                        ctx.packed_f16[*vdst as usize] = Some((lo, hi));
                        continue;
                    }
                    Vop3Op::MadU32U24 => {
                        let a = ctx.read_src(*src0, ValueType::U32);
                        let b = ctx.read_src(*src1, ValueType::U32);
                        let c = ctx.read_src(*src2, ValueType::U32);
                        let mask24 = ctx.emit(ValueType::U32, IrOp::ConstU32(0x00FF_FFFF));
                        let a24 = ctx.emit(ValueType::U32, IrOp::BitAnd(a, mask24));
                        let b24 = ctx.emit(ValueType::U32, IrOp::BitAnd(b, mask24));
                        let prod = ctx.emit(ValueType::U32, IrOp::MulI32(a24, b24));
                        ctx.emit(ValueType::U32, IrOp::AddU32(prod, c))
                    }
                    Vop3Op::BfeU32 => {
                        // v_bfe_u32: offset = src1[4:0], width = src2[4:0]; si width == 0 devuelve 0.
                        let val = ctx.read_src(*src0, ValueType::U32);
                        let off_raw = ctx.read_src(*src1, ValueType::U32);
                        let wid_raw = ctx.read_src(*src2, ValueType::U32);
                        let mask31 = ctx.emit(ValueType::U32, IrOp::ConstU32(31));
                        let zero = ctx.emit(ValueType::U32, IrOp::ConstU32(0));
                        let one = ctx.emit(ValueType::U32, IrOp::ConstU32(1));
                        let off = ctx.emit(ValueType::U32, IrOp::BitAnd(off_raw, mask31));
                        let wid = ctx.emit(ValueType::U32, IrOp::BitAnd(wid_raw, mask31));
                        let shifted = ctx.emit(ValueType::U32, IrOp::Lshr(val, off));
                        let pow2 = ctx.emit(ValueType::U32, IrOp::Shl(one, wid));
                        let wid_mask = ctx.emit(ValueType::U32, IrOp::SubU32(pow2, one));
                        let extracted = ctx.emit(ValueType::U32, IrOp::BitAnd(shifted, wid_mask));
                        let is_zero = ctx.emit(
                            ValueType::Bool,
                            IrOp::CmpU32 {
                                op: CmpOp::Eq,
                                lhs: wid,
                                rhs: zero,
                            },
                        );
                        ctx.emit(
                            ValueType::U32,
                            IrOp::Select {
                                cond: is_zero,
                                on_true: zero,
                                on_false: extracted,
                            },
                        )
                    }
                    Vop3Op::BfeI32 => {
                        // v_bfe_i32: offset = src1[4:0], width = src2[4:0]; si width == 0 devuelve 0.
                        let val = ctx.read_src(*src0, ValueType::U32);
                        let off_raw = ctx.read_src(*src1, ValueType::U32);
                        let wid_raw = ctx.read_src(*src2, ValueType::U32);
                        let mask31 = ctx.emit(ValueType::U32, IrOp::ConstU32(31));
                        let zero = ctx.emit(ValueType::U32, IrOp::ConstU32(0));
                        let c32 = ctx.emit(ValueType::U32, IrOp::ConstU32(32));
                        let off = ctx.emit(ValueType::U32, IrOp::BitAnd(off_raw, mask31));
                        let wid = ctx.emit(ValueType::U32, IrOp::BitAnd(wid_raw, mask31));
                        let is_zero = ctx.emit(
                            ValueType::Bool,
                            IrOp::CmpU32 {
                                op: CmpOp::Eq,
                                lhs: wid,
                                rhs: zero,
                            },
                        );
                        let end = ctx.emit(ValueType::U32, IrOp::AddU32(off, wid));
                        let fits = ctx.emit(
                            ValueType::Bool,
                            IrOp::CmpU32 {
                                op: CmpOp::Lt,
                                lhs: end,
                                rhs: c32,
                            },
                        );
                        let shl_amt = ctx.emit(ValueType::U32, IrOp::SubU32(c32, end));
                        let shr_amt = ctx.emit(ValueType::U32, IrOp::SubU32(c32, wid));
                        let shl_val = ctx.emit(ValueType::U32, IrOp::Shl(val, shl_amt));
                        let shl_i32 = ctx.coerce(shl_val, ValueType::I32);
                        let res_fits = ctx.emit(ValueType::I32, IrOp::Ashr(shl_i32, shr_amt));
                        let val_i32 = ctx.coerce(val, ValueType::I32);
                        let res_trunc = ctx.emit(ValueType::I32, IrOp::Ashr(val_i32, off));
                        let chosen = ctx.emit(
                            ValueType::I32,
                            IrOp::Select {
                                cond: fits,
                                on_true: res_fits,
                                on_false: res_trunc,
                            },
                        );
                        let chosen_u = ctx.coerce(chosen, ValueType::U32);
                        ctx.emit(
                            ValueType::U32,
                            IrOp::Select {
                                cond: is_zero,
                                on_true: zero,
                                on_false: chosen_u,
                            },
                        )
                    }
                    Vop3Op::BfiB32 => {
                        // v_bfi_b32: (src0 & src1) | (~src0 & src2)
                        let mask = ctx.read_src(*src0, ValueType::U32);
                        let a = ctx.read_src(*src1, ValueType::U32);
                        let b = ctx.read_src(*src2, ValueType::U32);
                        let inv = ctx.emit(ValueType::U32, IrOp::BitNot(mask));
                        let hi = ctx.emit(ValueType::U32, IrOp::BitAnd(mask, a));
                        let lo = ctx.emit(ValueType::U32, IrOp::BitAnd(inv, b));
                        ctx.emit(ValueType::U32, IrOp::BitOr(hi, lo))
                    }
                    Vop3Op::MulLoU32 => {
                        let a = ctx.read_src(*src0, ValueType::U32);
                        let b = ctx.read_src(*src1, ValueType::U32);
                        ctx.emit(ValueType::U32, IrOp::MulI32(a, b))
                    }
                    Vop3Op::XadU32 => {
                        let a = ctx.read_src(*src0, ValueType::U32);
                        let b = ctx.read_src(*src1, ValueType::U32);
                        let c = ctx.read_src(*src2, ValueType::U32);
                        let xored = ctx.emit(ValueType::U32, IrOp::BitXor(a, b));
                        ctx.emit(ValueType::U32, IrOp::AddU32(xored, c))
                    }
                    Vop3Op::LshlAddU32 => {
                        let a = ctx.read_src(*src0, ValueType::U32);
                        let sh = ctx.read_src(*src1, ValueType::U32);
                        let c = ctx.read_src(*src2, ValueType::U32);
                        let shifted = ctx.emit(ValueType::U32, IrOp::Shl(a, sh));
                        ctx.emit(ValueType::U32, IrOp::AddU32(shifted, c))
                    }
                    Vop3Op::AddLshlU32 => {
                        let a = ctx.read_src(*src0, ValueType::U32);
                        let b = ctx.read_src(*src1, ValueType::U32);
                        let sh = ctx.read_src(*src2, ValueType::U32);
                        let sum = ctx.emit(ValueType::U32, IrOp::AddU32(a, b));
                        ctx.emit(ValueType::U32, IrOp::Shl(sum, sh))
                    }
                    Vop3Op::MbcntLoU32B32 | Vop3Op::MbcntHiU32B32 => {
                        // En el modelo 1-invocacion-por-append cada hilo ya recibe su indice unico
                        // desde `OpAtomicIAdd` en GDS (`Set 0 binding 4`), por lo que la cuenta de
                        // bits activos previos en el lane local es 0 y propagamos `src2`.
                        ctx.read_src(*src2, ValueType::U32)
                    }
                    Vop3Op::Add3U32 => {
                        let a = ctx.read_src(*src0, ValueType::U32);
                        let b = ctx.read_src(*src1, ValueType::U32);
                        let c = ctx.read_src(*src2, ValueType::U32);
                        let ab = ctx.emit(ValueType::U32, IrOp::AddU32(a, b));
                        ctx.emit(ValueType::U32, IrOp::AddU32(ab, c))
                    }
                    Vop3Op::LshlOrB32 => {
                        let a = ctx.read_src(*src0, ValueType::U32);
                        let sh = ctx.read_src(*src1, ValueType::U32);
                        let c = ctx.read_src(*src2, ValueType::U32);
                        let shifted = ctx.emit(ValueType::U32, IrOp::Shl(a, sh));
                        ctx.emit(ValueType::U32, IrOp::BitOr(shifted, c))
                    }
                    Vop3Op::AndOrB32 => {
                        let a = ctx.read_src(*src0, ValueType::U32);
                        let b = ctx.read_src(*src1, ValueType::U32);
                        let c = ctx.read_src(*src2, ValueType::U32);
                        let anded = ctx.emit(ValueType::U32, IrOp::BitAnd(a, b));
                        ctx.emit(ValueType::U32, IrOp::BitOr(anded, c))
                    }
                    Vop3Op::Or3B32 => {
                        let a = ctx.read_src(*src0, ValueType::U32);
                        let b = ctx.read_src(*src1, ValueType::U32);
                        let c = ctx.read_src(*src2, ValueType::U32);
                        let ab = ctx.emit(ValueType::U32, IrOp::BitOr(a, b));
                        ctx.emit(ValueType::U32, IrOp::BitOr(ab, c))
                    }
                    Vop3Op::Xor3B32 => {
                        let a = ctx.read_src(*src0, ValueType::U32);
                        let b = ctx.read_src(*src1, ValueType::U32);
                        let c = ctx.read_src(*src2, ValueType::U32);
                        let ab = ctx.emit(ValueType::U32, IrOp::BitXor(a, b));
                        ctx.emit(ValueType::U32, IrOp::BitXor(ab, c))
                    }
                    Vop3Op::ReadlaneB32 => {
                        // En RDNA2 `v_readlane_b32 sdst, src0, src1`: `vdst` codifica SGPR destino.
                        let pref = match src0 {
                            SrcOperand::Vgpr(v) => ctx.vgpr[*v as usize]
                                .map(|id| ctx.type_of(id))
                                .unwrap_or(ValueType::U32),
                            _ => ValueType::U32,
                        };
                        let val = ctx.read_src(*src0, pref);
                        ctx.write_sgpr(*vdst, val);
                        continue;
                    }
                    Vop3Op::BcntU32B32 => {
                        let a = ctx.read_src(*src0, ValueType::U32);
                        let acc = ctx.read_src(*src1, ValueType::U32);
                        let cnt = ctx.emit(ValueType::U32, IrOp::BitCount(a));
                        ctx.emit(ValueType::U32, IrOp::AddU32(cnt, acc))
                    }
                    Vop3Op::Permlanex16B32 => {
                        // Modelo single-lane: sin intercambio entre lanes del wavefront.
                        ctx.read_src(*src0, ValueType::U32)
                    }
                    Vop3Op::Other(_) => continue,
                };
                ctx.write_vgpr(*vdst, out);
            }

            DecodedKind::Vintrp {
                op,
                vdst,
                attr,
                attr_chan,
                ..
            } => {
                // En Pixel Shader, `v_interp_p1/p2/mov_f32` interpola `Location(attr).attr_chan`.
                // Acotamos a Location 0..=3 para coincidir exactamente con las salidas garantizadas
                // del Vertex Shader y cumplir VUID-RuntimeSpirv-OpEntryPoint-08743.
                if stage == ShaderStage::Fragment {
                    let clamped_attr = (*attr).min(3);
                    if !ctx.used_frag_params.contains(&clamped_attr) {
                        ctx.used_frag_params.push(clamped_attr);
                    }
                    let val = ctx.emit(
                        ValueType::F32,
                        IrOp::LoadInput(InputSemantic::FragParam {
                            index: clamped_attr,
                            component: (*attr_chan).min(3),
                        }),
                    );
                    // `p1` prepara el interpolador y `p2`/`mov` completan el valor final.
                    match op {
                        VintrpOp::P1F32 | VintrpOp::P2F32 | VintrpOp::MovF32 => {
                            ctx.write_vgpr(*vdst, val);
                        }
                        VintrpOp::Other(_) => {}
                    }
                }
            }

            DecodedKind::Mimg {
                op,
                dim,
                dmask,
                vdata,
                vaddr,
                vaddr_y,
                vaddr_z,
                srsrc,
                ..
            } => {
                // Fase 18/19 (ABI v18): diferenciar `MimgOp::Load` (`OpImageFetch`), `Sample*`
                // (`OpImageSample*`), `GetResInfo` (`OpImageQuerySizeLod`) y `Store` (`OpImageWrite`),
                // despachando a `sampler3D[4]`/`image3D[4]` (`binding 5/6`) cuando `dim == 2`.
                let is_3d = *dim == 2;
                if matches!(op, MimgOp::Load) {
                    let mask = if *dmask == 0 { 0xFu8 } else { *dmask };
                    let mut dst_reg = *vdata;
                    if is_3d {
                        ctx.uses_sampled_image_3d = true;
                        let slot = ctx.resolve_tex3d_slot(*srsrc);
                        let x = ctx.read_vgpr(*vaddr, ValueType::I32);
                        let y = ctx.read_vgpr(*vaddr_y, ValueType::I32);
                        let z = ctx.read_vgpr(*vaddr_z, ValueType::I32);
                        for comp in 0..4u8 {
                            if ((mask >> comp) & 1) != 0 {
                                let fetched = ctx.emit(
                                    ValueType::F32,
                                    IrOp::FetchTex3DComp { slot, x, y, z, comp },
                                );
                                ctx.write_vgpr(dst_reg, fetched);
                                dst_reg = dst_reg.saturating_add(1);
                            }
                        }
                    } else {
                        ctx.uses_sampled_image = true;
                        let slot = ctx.resolve_tex_slot(*srsrc);
                        let x = ctx.read_vgpr(*vaddr, ValueType::I32);
                        let y = ctx.read_vgpr(*vaddr_y, ValueType::I32);
                        for comp in 0..4u8 {
                            if ((mask >> comp) & 1) != 0 {
                                let fetched = ctx.emit(
                                    ValueType::F32,
                                    IrOp::FetchTex2DComp { slot, x, y, comp },
                                );
                                ctx.write_vgpr(dst_reg, fetched);
                                dst_reg = dst_reg.saturating_add(1);
                            }
                        }
                    }
                } else if matches!(op, MimgOp::GetResInfo) {
                    let mask = if *dmask == 0 { 0xFu8 } else { *dmask };
                    let mut dst_reg = *vdata;
                    if is_3d {
                        ctx.uses_sampled_image_3d = true;
                        let slot = ctx.resolve_tex3d_slot(*srsrc);
                        for comp in 0..4u8 {
                            if ((mask >> comp) & 1) != 0 {
                                let dim_val = if comp < 3 {
                                    ctx.emit(
                                        ValueType::U32,
                                        IrOp::QueryImage3DSizeComp { slot, comp },
                                    )
                                } else {
                                    ctx.emit(ValueType::U32, IrOp::ConstU32(1))
                                };
                                ctx.write_vgpr(dst_reg, dim_val);
                                dst_reg = dst_reg.saturating_add(1);
                            }
                        }
                    } else {
                        ctx.uses_sampled_image = true;
                        let slot = ctx.resolve_tex_slot(*srsrc);
                        for comp in 0..4u8 {
                            if ((mask >> comp) & 1) != 0 {
                                let dim_val = if comp < 2 {
                                    ctx.emit(
                                        ValueType::U32,
                                        IrOp::QueryImageSizeComp { slot, comp },
                                    )
                                } else {
                                    // Profundidad (`comp=2`) y número de mips (`comp=3`) = 1 en textura 2D.
                                    ctx.emit(ValueType::U32, IrOp::ConstU32(1))
                                };
                                ctx.write_vgpr(dst_reg, dim_val);
                                dst_reg = dst_reg.saturating_add(1);
                            }
                        }
                    }
                } else if matches!(op, MimgOp::Gather4Lz | MimgOp::Gather4CLz) {
                    // Fase 19/24: `image_gather4_lz` (0x47/0x57) usa `(u, v) = (vaddr, vaddr_y)`.
                    // `image_gather4_c_lz` (0x4f) lleva `zcompare` en `vaddr[0]` y `(u, v) = (vaddr_y, vaddr_z)`.
                    // Como `sampler2D[16]` no es `sampler2DShadow`, se emite `OpImageGather` normal.
                    ctx.uses_sampled_image = true;
                    let slot = ctx.resolve_tex_slot(*srsrc);
                    let (u_reg, v_reg) = if matches!(op, MimgOp::Gather4CLz) {
                        (*vaddr_y, *vaddr_z)
                    } else {
                        (*vaddr, *vaddr_y)
                    };
                    let u = ctx.read_vgpr(u_reg, ValueType::F32);
                    let v = ctx.read_vgpr(v_reg, ValueType::F32);
                    let channel = (*dmask).trailing_zeros().min(3) as u8;
                    for texel in 0..4u8 {
                        let gathered = ctx.emit(
                            ValueType::F32,
                            IrOp::GatherTex2DComp {
                                slot,
                                u,
                                v,
                                channel,
                                texel,
                            },
                        );
                        ctx.write_vgpr(vdata.saturating_add(texel), gathered);
                    }
                } else if matches!(op, MimgOp::SampleLzO) {
                    // Fase 24 (ABI v23): `image_sample_lz_o` (0x37) lleva offsets int6 empaquetados
                    // en `vaddr[0]` (`x=[5:0]`, `y=[13:8]`, `z=[21:16]`) y `(u, v)` en `(vaddr_y, vaddr_z)`.
                    let mask = if *dmask == 0 { 0xFu8 } else { *dmask };
                    let mut dst_reg = *vdata;
                    if is_3d {
                        ctx.uses_sampled_image_3d = true;
                        let slot = ctx.resolve_tex3d_slot(*srsrc);
                        let u = ctx.read_vgpr(*vaddr_y, ValueType::F32);
                        let v = ctx.read_vgpr(*vaddr_z, ValueType::F32);
                        let w = ctx.read_vgpr(vaddr_z.saturating_add(1), ValueType::F32);
                        for comp in 0..4u8 {
                            if ((mask >> comp) & 1) != 0 {
                                let sampled = ctx.emit(
                                    ValueType::F32,
                                    IrOp::SampleTex3DComp { slot, u, v, w, comp },
                                );
                                ctx.write_vgpr(dst_reg, sampled);
                                dst_reg = dst_reg.saturating_add(1);
                            }
                        }
                    } else {
                        ctx.uses_sampled_image = true;
                        let slot = ctx.resolve_tex_slot(*srsrc);
                        let off_bits = ctx.read_vgpr(*vaddr, ValueType::U32);
                        let off_i32 = ctx.coerce(off_bits, ValueType::I32);
                        let c26 = ctx.emit(ValueType::U32, IrOp::ConstU32(26));
                        let c8 = ctx.emit(ValueType::U32, IrOp::ConstU32(8));
                        let dx_shl = ctx.emit(ValueType::I32, IrOp::Shl(off_i32, c26));
                        let dx_i32 = ctx.emit(ValueType::I32, IrOp::Ashr(dx_shl, c26));
                        let dx_f32 = ctx.emit(ValueType::F32, IrOp::CvtF32I32(dx_i32));
                        let dy_raw_u32 = ctx.emit(ValueType::U32, IrOp::Lshr(off_bits, c8));
                        let dy_raw_i32 = ctx.coerce(dy_raw_u32, ValueType::I32);
                        let dy_shl = ctx.emit(ValueType::I32, IrOp::Shl(dy_raw_i32, c26));
                        let dy_i32 = ctx.emit(ValueType::I32, IrOp::Ashr(dy_shl, c26));
                        let dy_f32 = ctx.emit(ValueType::F32, IrOp::CvtF32I32(dy_i32));
                        let w_u32 = ctx.emit(ValueType::U32, IrOp::QueryImageSizeComp { slot, comp: 0 });
                        let h_u32 = ctx.emit(ValueType::U32, IrOp::QueryImageSizeComp { slot, comp: 1 });
                        let w_f32 = ctx.emit(ValueType::F32, IrOp::CvtF32U32(w_u32));
                        let h_f32 = ctx.emit(ValueType::F32, IrOp::CvtF32U32(h_u32));
                        let inv_w = ctx.emit(ValueType::F32, IrOp::RcpF32(w_f32));
                        let inv_h = ctx.emit(ValueType::F32, IrOp::RcpF32(h_f32));
                        let du = ctx.emit(ValueType::F32, IrOp::MulF32(dx_f32, inv_w));
                        let dv = ctx.emit(ValueType::F32, IrOp::MulF32(dy_f32, inv_h));
                        let u_in = ctx.read_vgpr(*vaddr_y, ValueType::F32);
                        let v_in = ctx.read_vgpr(*vaddr_z, ValueType::F32);
                        let u = ctx.emit(ValueType::F32, IrOp::AddF32(u_in, du));
                        let v = ctx.emit(ValueType::F32, IrOp::AddF32(v_in, dv));
                        let lod = ctx.emit(ValueType::F32, IrOp::ConstF32(0.0f32.to_bits()));
                        for comp in 0..4u8 {
                            if ((mask >> comp) & 1) != 0 {
                                let sampled = ctx.emit(
                                    ValueType::F32,
                                    IrOp::SampleTex2DLodComp { slot, u, v, lod, comp },
                                );
                                ctx.write_vgpr(dst_reg, sampled);
                                dst_reg = dst_reg.saturating_add(1);
                            }
                        }
                    }
                } else if matches!(op, MimgOp::SampleL) {
                    // Fase 24 (ABI v23): `image_sample_l` (0x24) usa `(u, v, lod) = (vaddr, vaddr_y, vaddr_z)`.
                    let mask = if *dmask == 0 { 0xFu8 } else { *dmask };
                    let mut dst_reg = *vdata;
                    if is_3d {
                        ctx.uses_sampled_image_3d = true;
                        let slot = ctx.resolve_tex3d_slot(*srsrc);
                        let u = ctx.read_vgpr(*vaddr, ValueType::F32);
                        let v = ctx.read_vgpr(*vaddr_y, ValueType::F32);
                        let w = ctx.read_vgpr(*vaddr_z, ValueType::F32);
                        for comp in 0..4u8 {
                            if ((mask >> comp) & 1) != 0 {
                                let sampled = ctx.emit(
                                    ValueType::F32,
                                    IrOp::SampleTex3DComp { slot, u, v, w, comp },
                                );
                                ctx.write_vgpr(dst_reg, sampled);
                                dst_reg = dst_reg.saturating_add(1);
                            }
                        }
                    } else {
                        ctx.uses_sampled_image = true;
                        let slot = ctx.resolve_tex_slot(*srsrc);
                        let u = ctx.read_vgpr(*vaddr, ValueType::F32);
                        let v = ctx.read_vgpr(*vaddr_y, ValueType::F32);
                        let lod = ctx.read_vgpr(*vaddr_z, ValueType::F32);
                        for comp in 0..4u8 {
                            if ((mask >> comp) & 1) != 0 {
                                let sampled = ctx.emit(
                                    ValueType::F32,
                                    IrOp::SampleTex2DLodComp { slot, u, v, lod, comp },
                                );
                                ctx.write_vgpr(dst_reg, sampled);
                                dst_reg = dst_reg.saturating_add(1);
                            }
                        }
                    }
                } else if matches!(op, MimgOp::AtomicFmax) {
                    // Fase 24 (ABI v23): `image_atomic_fmax` (0x1f) reconocido explicitamente;
                    // no-op seguro mientras no se habilite `VK_EXT_shader_atomic_float`.
                } else if matches!(
                    op,
                    MimgOp::Sample | MimgOp::SampleLz | MimgOp::SampleExt(_)
                ) {
                    let mask = if *dmask == 0 { 0xFu8 } else { *dmask };
                    let mut dst_reg = *vdata;
                    if is_3d {
                        ctx.uses_sampled_image_3d = true;
                        let slot = ctx.resolve_tex3d_slot(*srsrc);
                        let u = ctx.read_vgpr(*vaddr, ValueType::F32);
                        let v = ctx.read_vgpr(*vaddr_y, ValueType::F32);
                        let w = ctx.read_vgpr(*vaddr_z, ValueType::F32);
                        for comp in 0..4u8 {
                            if ((mask >> comp) & 1) != 0 {
                                let sampled = ctx.emit(
                                    ValueType::F32,
                                    IrOp::SampleTex3DComp { slot, u, v, w, comp },
                                );
                                ctx.write_vgpr(dst_reg, sampled);
                                dst_reg = dst_reg.saturating_add(1);
                            }
                        }
                    } else {
                        ctx.uses_sampled_image = true;
                        let slot = ctx.resolve_tex_slot(*srsrc);
                        let u = ctx.read_vgpr(*vaddr, ValueType::F32);
                        let v = ctx.read_vgpr(*vaddr_y, ValueType::F32);
                        for comp in 0..4u8 {
                            if ((mask >> comp) & 1) != 0 {
                                let sampled = ctx.emit(
                                    ValueType::F32,
                                    IrOp::SampleTex2DComp { slot, u, v, comp },
                                );
                                ctx.write_vgpr(dst_reg, sampled);
                                dst_reg = dst_reg.saturating_add(1);
                            }
                        }
                    }
                } else if matches!(op, MimgOp::Store) && stage == ShaderStage::Compute {
                    let mask = if *dmask == 0 { 0xFu8 } else { *dmask };
                    let mut src_reg = *vdata;
                    let mut chans = [ValueId(0); 4];
                    for comp in 0..4u8 {
                        if ((mask >> comp) & 1) != 0 {
                            chans[comp as usize] = ctx.read_vgpr(src_reg, ValueType::F32);
                            src_reg = src_reg.saturating_add(1);
                        } else {
                            let def = if comp == 3 { 1.0f32 } else { 0.0f32 };
                            chans[comp as usize] =
                                ctx.emit(ValueType::F32, IrOp::ConstF32(def.to_bits()));
                        }
                    }
                    let pred = ctx.read_exec_opt();
                    if is_3d {
                        ctx.uses_storage_image_3d = true;
                        let slot = ctx.resolve_uav3d_slot(*srsrc);
                        let x = ctx.read_vgpr(*vaddr, ValueType::U32);
                        let y = ctx.read_vgpr(*vaddr_y, ValueType::U32);
                        let z = ctx.read_vgpr(*vaddr_z, ValueType::U32);
                        ctx.emit(
                            ValueType::U32,
                            IrOp::StoreImage3D {
                                slot,
                                x,
                                y,
                                z,
                                r: chans[0],
                                g: chans[1],
                                b: chans[2],
                                a: chans[3],
                                pred,
                            },
                        );
                    } else {
                        // Fase 16/19: escritura UAV (`image_store`) en Compute Shader hacia Set 0 binding 3
                        // (`image2D[8]` RGBA8 mediante `OpImageWrite`). Restringido a Compute para no
                        // requerir `fragmentStoresAndAtomics`/`vertexPipelineStoresAndAtomics`.
                        ctx.uses_storage_image = true;
                        let slot = ctx.resolve_uav_slot(*srsrc);
                        let x = ctx.read_vgpr(*vaddr, ValueType::U32);
                        let y = ctx.read_vgpr(*vaddr_y, ValueType::U32);
                        ctx.emit(
                            ValueType::U32,
                            IrOp::StoreImage2D {
                                slot,
                                x,
                                y,
                                r: chans[0],
                                g: chans[1],
                                b: chans[2],
                                a: chans[3],
                                pred,
                            },
                        );
                    }
                }
            }

            DecodedKind::Mubuf {
                op,
                vdata,
                vaddr,
                srsrc,
                offset,
                ..
            } => {
                // Lectura o escritura UAV de buffer `V#` en Set 0 binding 0 (SSBO u32[]).
                let load_dwords: u8 = match op {
                    MubufOp::LoadDword => 1,
                    MubufOp::LoadDwordx2 => 2,
                    MubufOp::LoadDwordx3 => 3,
                    MubufOp::LoadDwordx4 => 4,
                    _ => 0,
                };
                let store_dwords: u8 = if stage == ShaderStage::Compute {
                    match op {
                        MubufOp::StoreDword => 1,
                        MubufOp::StoreDwordx2 => 2,
                        MubufOp::StoreDwordx4 => 4,
                        _ => 0,
                    }
                } else {
                    0
                };
                if load_dwords > 0 {
                    ctx.uses_ssbo = true;
                    if stage == ShaderStage::Vertex
                        && ctx.vs_mubuf_srsrc < 0
                        && *srsrc >= 8
                        && *srsrc <= 20
                        && (*srsrc & 3) == 0
                    {
                        ctx.vs_mubuf_srsrc = *srsrc as i8;
                    }
                    // En shaders NGG/VS de PS5, `vaddr` en MUBUF (`idxen=1`) porta el indice de
                    // vertice/registro (stride=16 B = 4 dwords). Si `vaddr` no fue escrito aun
                    // (p. ej. `v5` en `0x8000416a00`), lo inicializamos con `VertexIndex` sin escalar
                    // para que sumas posteriores como `v_add_nc_u32 v4, 4, v5` sigan en unidades de
                    // registro, y multiplicamos por 4 dwords al indexar el SSBO.
                    let elem_idx = if stage == ShaderStage::Vertex {
                        if ctx.vgpr[*vaddr as usize].is_none() {
                            let vid = ctx.emit(
                                ValueType::U32,
                                IrOp::LoadInput(InputSemantic::VertexIndex),
                            );
                            ctx.uses_vertex_index = true;
                            ctx.write_vgpr(*vaddr, vid);
                            vid
                        } else {
                            ctx.read_vgpr(*vaddr, ValueType::U32)
                        }
                    } else {
                        ctx.read_vgpr(*vaddr, ValueType::U32)
                    };
                    let base_idx = if stage == ShaderStage::Vertex {
                        let stride_dw = ctx.emit(ValueType::U32, IrOp::ConstU32(4));
                        ctx.emit(ValueType::U32, IrOp::MulI32(elem_idx, stride_dw))
                    } else {
                        elem_idx
                    };
                    // Saltar la cabecera `Rdna2DescriptorMetadataBlock` (64 B = 16 dwords) del SSBO.
                    let off_dw = 16u32.saturating_add((*offset as u32) / 4);
                    for i in 0..load_dwords {
                        let add_k = ctx.emit(ValueType::U32, IrOp::ConstU32(off_dw + i as u32));
                        let idx = ctx.emit(ValueType::U32, IrOp::AddU32(base_idx, add_k));
                        let loaded = ctx.emit(ValueType::U32, IrOp::LoadSsboU32 { index: idx });
                        let as_f32 = ctx.coerce(loaded, ValueType::F32);
                        ctx.write_vgpr(vdata.saturating_add(i), as_f32);
                    }
                } else if store_dwords > 0 {
                    // Fase 16: escritura UAV (`buffer_store_dword*`) en Compute Shader sobre el
                    // SSBO RW de Set 0 binding 0 (omitiendo `NonWritable` en el emisor SPIR-V).
                    ctx.uses_ssbo = true;
                    ctx.writes_ssbo = true;
                    let base_idx = ctx.read_vgpr(*vaddr, ValueType::U32);
                    let off_dw = 16u32.saturating_add((*offset as u32) / 4);
                    for i in 0..store_dwords {
                        let add_k = ctx.emit(ValueType::U32, IrOp::ConstU32(off_dw + i as u32));
                        let idx = ctx.emit(ValueType::U32, IrOp::AddU32(base_idx, add_k));
                        let val_u32 = ctx.read_vgpr(vdata.saturating_add(i), ValueType::U32);
                        let pred = ctx.read_exec_opt();
                        ctx.emit(
                            ValueType::U32,
                            IrOp::StoreSsboU32 {
                                index: idx,
                                value: val_u32,
                                pred,
                            },
                        );
                    }
                }
            }

            DecodedKind::Exp {
                target,
                en_mask,
                compr,
                vsrcs,
                ..
            } => {
                let ir_target = match *target {
                    ExportTarget::Pos(0) => ExportTargetIr::Position,
                    ExportTarget::Param(idx) => ExportTargetIr::Param(idx),
                    ExportTarget::Mrt(idx) => ExportTargetIr::Color(idx),
                    ExportTarget::MrtZ => ExportTargetIr::Depth,
                    _ => continue,
                };
                let mut components = [None; 4];
                if *compr {
                    // Fase 19: en RDNA2 `exp compr=1`, vsrcs[0] porta (R,G) en f16x2 y vsrcs[1]
                    // porta (B,A) en f16x2. Solo se exportan las componentes activas en `en_mask`
                    // (bits apagados quedan en `None` -> el emisor usa 0.0 / alfa 1.0).
                    // Si el VGPR viene de `v_cvt_pkrtz_f16_f32` usamos los f32 ya convertidos;
                    // si no (p. ej. `v_mov_b32 v0, 0x3C003C00`), desempaquetamos el f16x2 real
                    // con `UnpackHalf2x16`: `.x` (lo) = primer canal, `.y` (hi) = segundo canal.
                    let unpack_pair = |ctx: &mut LowerCtx, reg: u8| -> (ValueId, ValueId) {
                        if let Some((lo, hi)) = ctx.packed_f16[reg as usize] {
                            (lo, hi)
                        } else {
                            let raw = ctx.read_vgpr(reg, ValueType::U32);
                            let lo = ctx.emit(
                                ValueType::F32,
                                IrOp::UnpackHalf2x16 { src: raw, hi: false },
                            );
                            let hi = ctx.emit(
                                ValueType::F32,
                                IrOp::UnpackHalf2x16 { src: raw, hi: true },
                            );
                            (lo, hi)
                        }
                    };
                    let (r, g) = unpack_pair(&mut ctx, vsrcs[0]);
                    let (b, a) = unpack_pair(&mut ctx, vsrcs[1]);
                    let pairs = [(r, 0u8), (g, 1u8), (b, 2u8), (a, 3u8)];
                    for (val, c) in pairs {
                        if ((*en_mask >> c) & 1) != 0 {
                            components[c as usize] = Some(val);
                        }
                    }
                } else {
                    for c in 0..4 {
                        if ((*en_mask >> c) & 1) != 0 {
                            // En `exp pos0`, si la componente W (`c == 3`) referencia un VGPR no escrito
                            // (p. ej. tras `buffer_load_dwordx3` en `v0..v2`), usar `1.0` para evitar
                            // descartar todos los triangulos por `gl_Position.w == 0.0`.
                            if ir_target == ExportTargetIr::Position
                                && c == 3
                                && ctx.vgpr[vsrcs[3] as usize].is_none()
                            {
                                components[3] = Some(ctx.emit(ValueType::F32, IrOp::ConstF32(1.0f32.to_bits())));
                            } else {
                                components[c] = Some(ctx.read_vgpr(vsrcs[c], ValueType::F32));
                            }
                        }
                    }
                }
                if ctx.cfg_mode {
                    let c0 = components[0]
                        .unwrap_or_else(|| ctx.emit(ValueType::F32, IrOp::ConstF32(0.0f32.to_bits())));
                    let c1 = components[1]
                        .unwrap_or_else(|| ctx.emit(ValueType::F32, IrOp::ConstF32(0.0f32.to_bits())));
                    let c2 = components[2]
                        .unwrap_or_else(|| ctx.emit(ValueType::F32, IrOp::ConstF32(0.0f32.to_bits())));
                    let c3 = components[3]
                        .unwrap_or_else(|| ctx.emit(ValueType::F32, IrOp::ConstF32(1.0f32.to_bits())));
                    ctx.emit(
                        ValueType::F32,
                        IrOp::StoreOutput {
                            target: ir_target,
                            c0,
                            c1,
                            c2,
                            c3,
                        },
                    );
                    ctx.exports.push(IrExport {
                        target: ir_target,
                        mask: *en_mask,
                        components: [None; 4],
                    });
                } else {
                    ctx.exports.push(IrExport {
                        target: ir_target,
                        mask: *en_mask,
                        components,
                    });
                }
            }

            DecodedKind::Vop3p { vdst, src0, .. } => {
                // Operacion empaquetada 16-bit: propagamos src0 como respaldo determinista.
                let v = ctx.read_src(*src0, ValueType::F32);
                ctx.write_vgpr(*vdst, v);
            }

            DecodedKind::Ds {
                raw_op,
                gds,
                vdst,
                addr,
                data0,
                data1,
                offset,
            } => {
                // Fase 19 (ABI v13): DS_APPEND (0x3E) / DS_CONSUME (0x3D) con GDS=1 en SSBO GDS 64 KiB
                // (`Set 0 binding 4`). En RDNA2/PS5 `M0` empaqueta `base = M0[31:16]` y `size = M0[15:0]`
                // (en bytes), de modo que el counter vive en `(M0 >> 16) + inst.offset` si `inst.offset < (M0 & 0xFFFF)`.
                if *gds && (*raw_op == 0x3E || *raw_op == 0x3D) {
                    ctx.uses_gds_ssbo = true;
                    let m0 = ctx.read_m0();
                    let c16 = ctx.emit(ValueType::U32, IrOp::ConstU32(16));
                    let mask16 = ctx.emit(ValueType::U32, IrOp::ConstU32(0xFFFF));
                    let m0_base = ctx.emit(ValueType::U32, IrOp::Lshr(m0, c16));
                    let m0_size = ctx.emit(ValueType::U32, IrOp::BitAnd(m0, mask16));
                    let off_c = ctx.emit(ValueType::U32, IrOp::ConstU32(*offset as u32));
                    let off_bytes = ctx.emit(ValueType::U32, IrOp::AddU32(m0_base, off_c));
                    let in_bounds = ctx.emit(
                        ValueType::Bool,
                        IrOp::CmpU32 {
                            op: CmpOp::Lt,
                            lhs: off_c,
                            rhs: m0_size,
                        },
                    );
                    let pred = match ctx.read_exec_opt() {
                        Some(exec) => Some(ctx.emit_bool_and(exec, in_bounds)),
                        None => Some(in_bounds),
                    };
                    let delta_bits = if *raw_op == 0x3E { 1u32 } else { u32::MAX };
                    let delta = ctx.emit(ValueType::U32, IrOp::ConstU32(delta_bits));
                    let old = ctx.emit(
                        ValueType::U32,
                        IrOp::GdsAtomicAddU32 {
                            offset_bytes: off_bytes,
                            value: delta,
                            pred,
                        },
                    );
                    ctx.write_vgpr(*vdst, old);
                } else if !*gds
                    && stage == ShaderStage::Compute
                    && matches!(
                        *raw_op,
                        0x00 | 0x0D | 0x0E | 0x0F | 0x36 | 0x37 | 0x38 | 0x40 | 0x4D | 0x76 | 0xDF
                    )
                {
                    // Fase 19/21/24: emulación LDS real en `StorageClass::Workgroup` (16 KiB = 4096 dwords).
                    // 0x00 DS_ADD_U32, 0x0D DS_WRITE_B32, 0x0E DS_WRITE2_B32, 0x0F DS_WRITE2ST64_B32,
                    // 0x36 DS_READ_B32, 0x37 DS_READ2_B32, 0x38 DS_READ2ST64_B32,
                    // 0x40 DS_ADD_U64, 0x4D DS_WRITE_B64, 0x76 DS_READ_B64, 0xDF DS_WRITE_B128.
                    // En `DS_*2_B32` (`0x0e`/`0x0f`/`0x37`/`0x38`), `offset` contiene `off0` (w0[7:0])
                    // y `off1` (w0[15:8]), ambos en dwords; `st64` usa stride 64 dwords (256 bytes).
                    ctx.uses_lds = true;
                    let addr_val = ctx.read_vgpr(*addr, ValueType::U32);
                    let is_ds2 = matches!(*raw_op, 0x0E | 0x0F | 0x37 | 0x38);
                    // Fase 21.1: conservar 16 bits completos en bytes para opcodes single-offset
                    // (`DS_*_B32/B64`), y usar empaquetado off0/off1 (8+8 bits en dwords) solo en
                    // `DS_*2_B32`.
                    let off0_bytes = if is_ds2 {
                        let off0_dw = (*offset & 0xFF) as u32;
                        let stride_dw: u32 = if matches!(*raw_op, 0x0F | 0x38) { 64 } else { 1 };
                        off0_dw.saturating_mul(stride_dw).saturating_mul(4)
                    } else {
                        *offset as u32
                    };
                    let off1_bytes = if is_ds2 {
                        let off1_dw = ((*offset >> 8) & 0xFF) as u32;
                        let stride_dw: u32 = if matches!(*raw_op, 0x0F | 0x38) { 64 } else { 1 };
                        off1_dw.saturating_mul(stride_dw).saturating_mul(4)
                    } else {
                        0
                    };
                    let off_lo = if off0_bytes == 0 {
                        addr_val
                    } else {
                        let off_c = ctx.emit(ValueType::U32, IrOp::ConstU32(off0_bytes));
                        ctx.emit(ValueType::U32, IrOp::AddU32(addr_val, off_c))
                    };
                    let off_second = if off1_bytes == 0 {
                        addr_val
                    } else {
                        let off_c = ctx.emit(ValueType::U32, IrOp::ConstU32(off1_bytes));
                        ctx.emit(ValueType::U32, IrOp::AddU32(addr_val, off_c))
                    };
                    let pred = ctx.read_exec_opt();
                    match *raw_op {
                        0x00 => {
                            let val = ctx.read_vgpr(*data0, ValueType::U32);
                            ctx.emit(
                                ValueType::U32,
                                IrOp::LdsAtomicAddU32 {
                                    offset_bytes: off_lo,
                                    value: val,
                                    pred,
                                },
                            );
                        }
                        0x0D => {
                            let val = ctx.read_vgpr(*data0, ValueType::U32);
                            ctx.emit(
                                ValueType::U32,
                                IrOp::LdsWriteU32 {
                                    offset_bytes: off_lo,
                                    value: val,
                                    pred,
                                },
                            );
                        }
                        0x0E | 0x0F => {
                            // DS_WRITE2_B32 / DS_WRITE2ST64_B32: dos dwords en `off0` y `off1`.
                            let val0 = ctx.read_vgpr(*data0, ValueType::U32);
                            let val1 = ctx.read_vgpr(*data1, ValueType::U32);
                            ctx.emit(
                                ValueType::U32,
                                IrOp::LdsWriteU32 {
                                    offset_bytes: off_lo,
                                    value: val0,
                                    pred,
                                },
                            );
                            ctx.emit(
                                ValueType::U32,
                                IrOp::LdsWriteU32 {
                                    offset_bytes: off_second,
                                    value: val1,
                                    pred,
                                },
                            );
                        }
                        0x36 => {
                            let v = ctx.emit(
                                ValueType::U32,
                                IrOp::LdsReadU32 {
                                    offset_bytes: off_lo,
                                },
                            );
                            ctx.write_vgpr(*vdst, v);
                        }
                        0x37 | 0x38 => {
                            // DS_READ2_B32 / DS_READ2ST64_B32: dos dwords leídos a `vdst` y `vdst+1`.
                            let lo = ctx.emit(
                                ValueType::U32,
                                IrOp::LdsReadU32 {
                                    offset_bytes: off_lo,
                                },
                            );
                            let hi = ctx.emit(
                                ValueType::U32,
                                IrOp::LdsReadU32 {
                                    offset_bytes: off_second,
                                },
                            );
                            ctx.write_vgpr(*vdst, lo);
                            ctx.write_vgpr(vdst.saturating_add(1), hi);
                        }
                        0x40 => {
                            // DS_ADD_U64 sin Int64Atomics: 2x OpAtomicIAdd u32 propagando carry.
                            let c4 = ctx.emit(ValueType::U32, IrOp::ConstU32(4));
                            let off_hi = ctx.emit(ValueType::U32, IrOp::AddU32(off_lo, c4));
                            let val_lo = ctx.read_vgpr(*data0, ValueType::U32);
                            let val_hi = ctx.read_vgpr(data0.saturating_add(1), ValueType::U32);
                            let old_lo = ctx.emit(
                                ValueType::U32,
                                IrOp::LdsAtomicAddU32 {
                                    offset_bytes: off_lo,
                                    value: val_lo,
                                    pred,
                                },
                            );
                            let sum_lo = ctx.emit(ValueType::U32, IrOp::AddU32(old_lo, val_lo));
                            let carry_b = ctx.emit(
                                ValueType::Bool,
                                IrOp::CmpU32 {
                                    op: CmpOp::Lt,
                                    lhs: sum_lo,
                                    rhs: old_lo,
                                },
                            );
                            let c1 = ctx.emit(ValueType::U32, IrOp::ConstU32(1));
                            let c0 = ctx.emit(ValueType::U32, IrOp::ConstU32(0));
                            let carry = ctx.emit(
                                ValueType::U32,
                                IrOp::Select {
                                    cond: carry_b,
                                    on_true: c1,
                                    on_false: c0,
                                },
                            );
                            let add_hi = ctx.emit(ValueType::U32, IrOp::AddU32(val_hi, carry));
                            ctx.emit(
                                ValueType::U32,
                                IrOp::LdsAtomicAddU32 {
                                    offset_bytes: off_hi,
                                    value: add_hi,
                                    pred,
                                },
                            );
                        }
                        0x4D => {
                            let c4 = ctx.emit(ValueType::U32, IrOp::ConstU32(4));
                            let off_hi = ctx.emit(ValueType::U32, IrOp::AddU32(off_lo, c4));
                            let val_lo = ctx.read_vgpr(*data0, ValueType::U32);
                            let val_hi = ctx.read_vgpr(data0.saturating_add(1), ValueType::U32);
                            ctx.emit(
                                ValueType::U32,
                                IrOp::LdsWriteU32 {
                                    offset_bytes: off_lo,
                                    value: val_lo,
                                    pred,
                                },
                            );
                            ctx.emit(
                                ValueType::U32,
                                IrOp::LdsWriteU32 {
                                    offset_bytes: off_hi,
                                    value: val_hi,
                                    pred,
                                },
                            );
                        }
                        0x76 => {
                            let c4 = ctx.emit(ValueType::U32, IrOp::ConstU32(4));
                            let off_hi = ctx.emit(ValueType::U32, IrOp::AddU32(off_lo, c4));
                            let lo = ctx.emit(
                                ValueType::U32,
                                IrOp::LdsReadU32 {
                                    offset_bytes: off_lo,
                                },
                            );
                            let hi = ctx.emit(
                                ValueType::U32,
                                IrOp::LdsReadU32 {
                                    offset_bytes: off_hi,
                                },
                            );
                            ctx.write_vgpr(*vdst, lo);
                            ctx.write_vgpr(vdst.saturating_add(1), hi);
                        }
                        0xDF => {
                            // Fase 24 (ABI v23): DS_WRITE_B128 escribe 4 dwords consecutivos (`data0..data0+3`).
                            for lane in 0..4u8 {
                                let off_lane = if lane == 0 {
                                    off_lo
                                } else {
                                    let c = ctx.emit(ValueType::U32, IrOp::ConstU32((lane as u32) * 4));
                                    ctx.emit(ValueType::U32, IrOp::AddU32(off_lo, c))
                                };
                                let val = ctx.read_vgpr(data0.saturating_add(lane), ValueType::U32);
                                ctx.emit(
                                    ValueType::U32,
                                    IrOp::LdsWriteU32 {
                                        offset_bytes: off_lane,
                                        value: val,
                                        pred,
                                    },
                                );
                            }
                        }
                        _ => unreachable!(),
                    }
                } else if !*gds {
                    // Evitar dejar el offset/dirección (`vaddr`, p. ej. `4 * tid`) en `vdst`
                    // tras una lectura LDS (`ds_read_*`), lo que disparaba bucles bit-scan
                    // falsos en shaders como `cs_8000375600` (`ds_read_b32 v0, v0`).
                    let read_dwords: u8 = match *raw_op {
                        0x36 | 0x39..=0x3C => 1, // b32, i8, u8, i16, u16
                        0x37 | 0x38 | 0x76 => 2, // read2_b32, read2st64_b32, b64
                        0xFE => 3,               // b96
                        0x77 | 0x78 | 0xFF => 4, // read2_b64, read2st64_b64, b128
                        _ => 0,
                    };
                    for i in 0..read_dwords {
                        let z = ctx.emit_zero(ValueType::U32);
                        ctx.write_vgpr(vdst.saturating_add(i), z);
                    }
                }
            }
            DecodedKind::Flat { .. } => {
                // Accesos FLAT decodificados estructuralmente; no-op seguro en modelo logico.
            }

            DecodedKind::Mtbuf {
                vdata,
                vaddr,
                offset,
                ..
            } => {
                // Lectura tipada de buffer `V#` desde Set 0 binding 0 (respaldo 1 dword).
                ctx.uses_ssbo = true;
                let base_idx = ctx.read_vgpr(*vaddr, ValueType::U32);
                let off_dw = 16u32.saturating_add((*offset as u32) / 4);
                let add_k = ctx.emit(ValueType::U32, IrOp::ConstU32(off_dw));
                let idx = ctx.emit(ValueType::U32, IrOp::AddU32(base_idx, add_k));
                let loaded = ctx.emit(ValueType::U32, IrOp::LoadSsboU32 { index: idx });
                let as_f32 = ctx.coerce(loaded, ValueType::F32);
                ctx.write_vgpr(*vdata, as_f32);
            }

            DecodedKind::Unknown { .. } => {}
        }
        }
        if ctx.cfg_mode {
            let term = if let Some(t) = explicit_term {
                t
            } else {
                ctx.flush_dirty_regs();
                if b_idx + 1 < block_spans.len() {
                    IrTerminator::Fallthrough((b_idx + 2) as u32)
                } else {
                    IrTerminator::Return
                }
            };
            blocks.push(IrBlock {
                start: block_inst_start,
                end: ctx.insts.len(),
                term,
            });
            ctx.reset_block_cache();
        }
    }

    // Fase 18: exportar el offset exacto en dwords dentro de la SRT para cada slot `0..7`
    // descubierto en `tsharp_slot_map`, de modo que `pm4.rs` y `cpp/main.cpp` vinculen el
    // `T#` exacto sin depender de un escaneo heurístico ni deduplicación por dirección base.
    let mut sampled_tex_srt_dwords = [-1i32; MAX_SAMPLED_TEXTURES];
    for (idx, &(sb, off_bytes, _)) in ctx.tsharp_slot_map.iter().take(MAX_SAMPLED_TEXTURES).enumerate() {
        if sb != 0xFF && off_bytes >= 0 && (off_bytes & 3) == 0 {
            sampled_tex_srt_dwords[idx] = off_bytes / 4;
        }
    }

    let mut uav_srt_dwords = [-1i32; MAX_UAV_IMAGES];
    for (idx, &(sb, off_bytes, _)) in ctx.uav_slot_map.iter().take(MAX_UAV_IMAGES).enumerate() {
        if sb != 0xFF && off_bytes >= 0 && (off_bytes & 3) == 0 {
            uav_srt_dwords[idx] = off_bytes / 4;
        }
    }

    let mut sampled_tex3d_srt_dwords = [-1i32; MAX_SAMPLED_TEX3D];
    for (idx, &(sb, off_bytes, _)) in ctx.tsharp3d_slot_map.iter().take(MAX_SAMPLED_TEX3D).enumerate() {
        if sb != 0xFF && off_bytes >= 0 && (off_bytes & 3) == 0 {
            sampled_tex3d_srt_dwords[idx] = off_bytes / 4;
        }
    }

    let mut uav3d_srt_dwords = [-1i32; MAX_UAV_3D_IMAGES];
    for (idx, &(sb, off_bytes, _)) in ctx.uav3d_slot_map.iter().take(MAX_UAV_3D_IMAGES).enumerate() {
        if sb != 0xFF && off_bytes >= 0 && (off_bytes & 3) == 0 {
            uav3d_srt_dwords[idx] = off_bytes / 4;
        }
    }

    let mut ind_smem_srt_dwords = [-1i32; MAX_INDIRECT_SMEM_SLOTS];
    let mut ind_smem_byte_offsets = [0i32; MAX_INDIRECT_SMEM_SLOTS];
    for (idx, &(srt_dw, byte_off)) in ctx
        .ind_smem_slots
        .iter()
        .take(MAX_INDIRECT_SMEM_SLOTS)
        .enumerate()
    {
        ind_smem_srt_dwords[idx] = srt_dw;
        ind_smem_byte_offsets[idx] = byte_off;
    }

    let mut color_export_mask = 0u8;
    let mut exports_depth = false;
    if stage == ShaderStage::Fragment {
        for exp in &ctx.exports {
            match exp.target {
                ExportTargetIr::Color(idx) if idx < 8 => {
                    color_export_mask |= 1u8 << idx;
                }
                ExportTargetIr::Depth => {
                    exports_depth = true;
                }
                _ => {}
            }
        }
        for inst in &ctx.insts {
            if let IrOp::StoreOutput { target, .. } = inst.op {
                match target {
                    ExportTargetIr::Color(idx) if idx < 8 => {
                        color_export_mask |= 1u8 << idx;
                    }
                    ExportTargetIr::Depth => {
                        exports_depth = true;
                    }
                    _ => {}
                }
            }
        }
    }

    let stats = IrStats {
        total_instructions: decoded.stats.total_instructions,
        decoded_instructions: decoded
            .stats
            .total_instructions
            .saturating_sub(decoded.stats.unknown_opcodes),
        unknown_opcodes: decoded.stats.unknown_opcodes,
        export_count: ctx.exports.len() as u32,
        ir_ops: ctx.insts.len() as u32,
        uses_push_constants: ctx.uses_push_constants,
        uses_storage_image: ctx.uses_storage_image,
        sampled_tex_slots: ctx.sampled_tex_slots,
        sampled_tex_srt_dwords,
        uav_image_slots: ctx.uav_image_slots,
        uav_srt_dwords,
        sampled_tex3d_slots: ctx.sampled_tex3d_slots,
        sampled_tex3d_srt_dwords,
        uses_storage_image_3d: ctx.uses_storage_image_3d,
        uav3d_image_slots: ctx.uav3d_image_slots,
        uav3d_srt_dwords,
        vs_mubuf_srsrc: ctx.vs_mubuf_srsrc,
        vs_smem_sbase: ctx.vs_smem_sbase,
        ind_smem_srt_dwords,
        ind_smem_byte_offsets,
        color_export_mask,
        exports_depth,
    };

    Ok(IrModule {
        stage,
        insts: ctx.insts,
        exports: ctx.exports,
        uses_push_constants: ctx.uses_push_constants,
        uses_vertex_index: ctx.uses_vertex_index,
        uses_global_invocation_id: ctx.uses_global_invocation_id,
        uses_local_invocation_id: ctx.uses_local_invocation_id,
        uses_workgroup_id: ctx.uses_workgroup_id,
        workgroup_size: ctx.workgroup_size,
        uses_sampled_image: ctx.uses_sampled_image,
        sampled_tex_slots: ctx.sampled_tex_slots,
        sampled_tex_srt_dwords,
        uses_storage_image: ctx.uses_storage_image,
        uav_image_slots: ctx.uav_image_slots,
        uav_srt_dwords,
        uses_sampled_image_3d: ctx.uses_sampled_image_3d,
        sampled_tex3d_slots: ctx.sampled_tex3d_slots,
        sampled_tex3d_srt_dwords,
        uses_storage_image_3d: ctx.uses_storage_image_3d,
        uav3d_image_slots: ctx.uav3d_image_slots,
        uav3d_srt_dwords,
        uses_ssbo: ctx.uses_ssbo,
        writes_ssbo: ctx.writes_ssbo,
        uses_smem_ssbo: ctx.uses_smem_ssbo,
        uses_gds_ssbo: ctx.uses_gds_ssbo,
        uses_lds: ctx.uses_lds,
        vs_mubuf_srsrc: ctx.vs_mubuf_srsrc,
        vs_smem_sbase: ctx.vs_smem_sbase,
        ind_smem_srt_dwords,
        ind_smem_byte_offsets,
        used_frag_params: ctx.used_frag_params,
        blocks,
        used_regs: ctx.used_regs,
        stats,
    })
}
