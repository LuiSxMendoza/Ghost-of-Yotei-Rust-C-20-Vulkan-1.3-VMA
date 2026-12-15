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
    DecodedKind, DecodedProgram, ExportTarget, Sgpr, Sop1Op, Sop2Op, SopcOp, SopkOp, SoppOp,
    SrcOperand, Vgpr, Vop1Op, Vop2Op, Vop3Op, VopcOp,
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
    NegF32(ValueId),
    AbsF32(ValueId),
    RcpF32(ValueId),
    SqrtF32(ValueId),
    SinF32(ValueId),
    CosF32(ValueId),

    AddI32(ValueId, ValueId),
    SubI32(ValueId, ValueId),
    MulI32(ValueId, ValueId),
    AddU32(ValueId, ValueId),
    SubU32(ValueId, ValueId),

    BitAnd(ValueId, ValueId),
    BitOr(ValueId, ValueId),
    BitXor(ValueId, ValueId),
    BitNot(ValueId),
    Shl(ValueId, ValueId),
    Lshr(ValueId, ValueId),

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
    pub used_frag_params: Vec<u8>,
    pub stats: IrStats,
}

struct LowerCtx {
    insts: Vec<IrInst>,
    exports: Vec<IrExport>,
    sgpr: [Option<ValueId>; 106],
    vgpr: [Option<ValueId>; 256],
    scc: Option<ValueId>,
    vcc: Option<ValueId>,
    uses_push_constants: bool,
    uses_vertex_index: bool,
    uses_global_invocation_id: bool,
    used_frag_params: Vec<u8>,
}

impl LowerCtx {
    fn new(stage: ShaderStage) -> Self {
        let mut ctx = Self {
            insts: Vec::new(),
            exports: Vec::new(),
            sgpr: [None; 106],
            vgpr: [None; 256],
            scc: None,
            vcc: None,
            uses_push_constants: false,
            uses_vertex_index: false,
            uses_global_invocation_id: false,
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
                // v0..v2: GlobalInvocationID.xyz.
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

        // Pre-carga simbólica opcional de PushConstants en s0..s3 bajo demanda:
        // solo marcamos `uses_push_constants` si el shader efectivamente los lee o usa SMEM.
        ctx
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

    fn read_sgpr(&mut self, s: Sgpr, expected: ValueType) -> ValueId {
        let idx = s as usize;
        if let Some(val) = self.sgpr.get(idx).and_then(|x| *x) {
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
            SrcOperand::VccLo => self
                .vcc
                .unwrap_or_else(|| self.emit(ValueType::Bool, IrOp::ConstBool(false))),
            SrcOperand::Scc => self
                .scc
                .unwrap_or_else(|| self.emit(ValueType::Bool, IrOp::ConstBool(false))),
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

    fn write_sgpr(&mut self, s: Sgpr, val: ValueId) {
        if (s as usize) < self.sgpr.len() {
            self.sgpr[s as usize] = Some(val);
        }
    }

    fn write_vgpr(&mut self, v: Vgpr, val: ValueId) {
        self.vgpr[v as usize] = Some(val);
    }
}

/// Convierte un [`DecodedProgram`] RDNA2 a un módulo IR SSA tipado para la etapa dada.
pub fn lower_decoded_to_ir(
    stage: ShaderStage,
    decoded: &DecodedProgram,
) -> Result<IrModule, &'static str> {
    if decoded.instructions.is_empty() {
        return Err("empty decoded RDNA2 program");
    }

    let mut ctx = LowerCtx::new(stage);

    for inst in &decoded.instructions {
        match &inst.kind {
            DecodedKind::Sopp { op, .. } => match op {
                SoppOp::EndPgm => break,
                SoppOp::Nop | SoppOp::WaitCnt => {}
                _ => {}
            },

            DecodedKind::Sop1 { op, sdst, ssrc0 } => {
                let v = match op {
                    Sop1Op::MovB32 => ctx.read_src(*ssrc0, ValueType::U32),
                    Sop1Op::NotB32 => {
                        let a = ctx.read_src(*ssrc0, ValueType::U32);
                        ctx.emit(ValueType::U32, IrOp::BitNot(a))
                    }
                    Sop1Op::Other(_) => ctx.read_src(*ssrc0, ValueType::U32),
                };
                ctx.write_sgpr(*sdst, v);
            }

            DecodedKind::Sop2 {
                op,
                sdst,
                ssrc0,
                ssrc1,
            } => {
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
                    Sop2Op::LshlB32 => {
                        let a = ctx.read_src(*ssrc0, ValueType::U32);
                        let b = ctx.read_src(*ssrc1, ValueType::U32);
                        ctx.emit(ValueType::U32, IrOp::Shl(a, b))
                    }
                    Sop2Op::LshrB32 => {
                        let a = ctx.read_src(*ssrc0, ValueType::U32);
                        let b = ctx.read_src(*ssrc1, ValueType::U32);
                        ctx.emit(ValueType::U32, IrOp::Lshr(a, b))
                    }
                    Sop2Op::CselectB32 => {
                        let a = ctx.read_src(*ssrc0, ValueType::U32);
                        let b = ctx.read_src(*ssrc1, ValueType::U32);
                        let cond = ctx
                            .scc
                            .unwrap_or_else(|| ctx.emit(ValueType::Bool, IrOp::ConstBool(false)));
                        ctx.emit(
                            ValueType::U32,
                            IrOp::Select {
                                cond,
                                on_true: a,
                                on_false: b,
                            },
                        )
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
                        ctx.scc = Some(ctx.emit(
                            ValueType::Bool,
                            IrOp::CmpI32 {
                                op: CmpOp::Eq,
                                lhs: cur,
                                rhs,
                            },
                        ));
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
                    SopcOp::Other(_) => ctx.emit(ValueType::Bool, IrOp::ConstBool(false)),
                };
                ctx.scc = Some(scc_val);
            }

            DecodedKind::Smem {
                op, sdata, offset, ..
            } => {
                // Mapea s_load_dword* desde la raíz del descriptor/push-constant (offset >= 0)
                // hacia los 4 dwords (16 bytes) de PushConstants del pipeline Vulkan.
                let count = op.dword_count();
                let base_dword = (*offset).max(0) / 4;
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

            DecodedKind::Vop1 { op, vdst, src0 } => match op {
                Vop1Op::Nop => {}
                Vop1Op::MovB32 => {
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
                    let val = ctx.read_src(*src0, pref);
                    ctx.write_vgpr(*vdst, val);
                }
                Vop1Op::CvtF32I32 => {
                    let a = ctx.read_src(*src0, ValueType::I32);
                    let v = ctx.emit(ValueType::F32, IrOp::CvtF32I32(a));
                    ctx.write_vgpr(*vdst, v);
                }
                Vop1Op::CvtF32U32 => {
                    let a = ctx.read_src(*src0, ValueType::U32);
                    let v = ctx.emit(ValueType::F32, IrOp::CvtF32U32(a));
                    ctx.write_vgpr(*vdst, v);
                }
                Vop1Op::CvtU32F32 => {
                    let a = ctx.read_src(*src0, ValueType::F32);
                    let v = ctx.emit(ValueType::U32, IrOp::CvtU32F32(a));
                    ctx.write_vgpr(*vdst, v);
                }
                Vop1Op::CvtI32F32 => {
                    let a = ctx.read_src(*src0, ValueType::F32);
                    let v = ctx.emit(ValueType::I32, IrOp::CvtI32F32(a));
                    ctx.write_vgpr(*vdst, v);
                }
                Vop1Op::RcpF32 => {
                    let a = ctx.read_src(*src0, ValueType::F32);
                    let v = ctx.emit(ValueType::F32, IrOp::RcpF32(a));
                    ctx.write_vgpr(*vdst, v);
                }
                Vop1Op::SqrtF32 => {
                    let a = ctx.read_src(*src0, ValueType::F32);
                    let v = ctx.emit(ValueType::F32, IrOp::SqrtF32(a));
                    ctx.write_vgpr(*vdst, v);
                }
                Vop1Op::SinF32 => {
                    let a = ctx.read_src(*src0, ValueType::F32);
                    let v = ctx.emit(ValueType::F32, IrOp::SinF32(a));
                    ctx.write_vgpr(*vdst, v);
                }
                Vop1Op::CosF32 => {
                    let a = ctx.read_src(*src0, ValueType::F32);
                    let v = ctx.emit(ValueType::F32, IrOp::CosF32(a));
                    ctx.write_vgpr(*vdst, v);
                }
                Vop1Op::Other(_) => {}
            },

            DecodedKind::Vop2 {
                op,
                vdst,
                src0,
                vsrc1,
            } => {
                let out = match op {
                    Vop2Op::CndmaskB32 => {
                        let target_ty = ctx.vgpr[*vsrc1 as usize]
                            .map(|id| ctx.type_of(id))
                            .unwrap_or(ValueType::F32);
                        let on_false = ctx.read_src(*src0, target_ty);
                        let on_true = ctx.read_vgpr(*vsrc1, target_ty);
                        let cond = ctx
                            .vcc
                            .unwrap_or_else(|| ctx.emit(ValueType::Bool, IrOp::ConstBool(false)));
                        ctx.emit(
                            target_ty,
                            IrOp::Select {
                                cond,
                                on_true,
                                on_false,
                            },
                        )
                    }
                    Vop2Op::AddF32 => {
                        let a = ctx.read_src(*src0, ValueType::F32);
                        let b = ctx.read_vgpr(*vsrc1, ValueType::F32);
                        ctx.emit(ValueType::F32, IrOp::AddF32(a, b))
                    }
                    Vop2Op::SubF32 => {
                        let a = ctx.read_src(*src0, ValueType::F32);
                        let b = ctx.read_vgpr(*vsrc1, ValueType::F32);
                        ctx.emit(ValueType::F32, IrOp::SubF32(a, b))
                    }
                    Vop2Op::SubrevF32 => {
                        let a = ctx.read_src(*src0, ValueType::F32);
                        let b = ctx.read_vgpr(*vsrc1, ValueType::F32);
                        ctx.emit(ValueType::F32, IrOp::SubF32(b, a))
                    }
                    Vop2Op::MulF32 => {
                        let a = ctx.read_src(*src0, ValueType::F32);
                        let b = ctx.read_vgpr(*vsrc1, ValueType::F32);
                        ctx.emit(ValueType::F32, IrOp::MulF32(a, b))
                    }
                    Vop2Op::MinF32 => {
                        let a = ctx.read_src(*src0, ValueType::F32);
                        let b = ctx.read_vgpr(*vsrc1, ValueType::F32);
                        ctx.emit(ValueType::F32, IrOp::MinF32(a, b))
                    }
                    Vop2Op::MaxF32 => {
                        let a = ctx.read_src(*src0, ValueType::F32);
                        let b = ctx.read_vgpr(*vsrc1, ValueType::F32);
                        ctx.emit(ValueType::F32, IrOp::MaxF32(a, b))
                    }
                    Vop2Op::FmacF32 => {
                        let a = ctx.read_src(*src0, ValueType::F32);
                        let b = ctx.read_vgpr(*vsrc1, ValueType::F32);
                        let acc = ctx.read_vgpr(*vdst, ValueType::F32);
                        ctx.emit(ValueType::F32, IrOp::FmaF32(a, b, acc))
                    }
                    Vop2Op::LshrrevB32 => {
                        // En RDNA2 v_lshrrev_b32: vdst = vsrc1 >> (src0 & 31)
                        let shift = ctx.read_src(*src0, ValueType::U32);
                        let val = ctx.read_vgpr(*vsrc1, ValueType::U32);
                        ctx.emit(ValueType::U32, IrOp::Lshr(val, shift))
                    }
                    Vop2Op::LshlrevB32 => {
                        let shift = ctx.read_src(*src0, ValueType::U32);
                        let val = ctx.read_vgpr(*vsrc1, ValueType::U32);
                        ctx.emit(ValueType::U32, IrOp::Shl(val, shift))
                    }
                    Vop2Op::AndB32 => {
                        let a = ctx.read_src(*src0, ValueType::U32);
                        let b = ctx.read_vgpr(*vsrc1, ValueType::U32);
                        ctx.emit(ValueType::U32, IrOp::BitAnd(a, b))
                    }
                    Vop2Op::OrB32 => {
                        let a = ctx.read_src(*src0, ValueType::U32);
                        let b = ctx.read_vgpr(*vsrc1, ValueType::U32);
                        ctx.emit(ValueType::U32, IrOp::BitOr(a, b))
                    }
                    Vop2Op::XorB32 => {
                        let a = ctx.read_src(*src0, ValueType::U32);
                        let b = ctx.read_vgpr(*vsrc1, ValueType::U32);
                        ctx.emit(ValueType::U32, IrOp::BitXor(a, b))
                    }
                    Vop2Op::AddNcU32 => {
                        let a = ctx.read_src(*src0, ValueType::U32);
                        let b = ctx.read_vgpr(*vsrc1, ValueType::U32);
                        ctx.emit(ValueType::U32, IrOp::AddU32(a, b))
                    }
                    Vop2Op::SubNcU32 => {
                        let a = ctx.read_src(*src0, ValueType::U32);
                        let b = ctx.read_vgpr(*vsrc1, ValueType::U32);
                        ctx.emit(ValueType::U32, IrOp::SubU32(a, b))
                    }
                    Vop2Op::Other(_) => continue,
                };
                ctx.write_vgpr(*vdst, out);
            }

            DecodedKind::Vopc { op, src0, vsrc1 } => {
                let cond = match op {
                    VopcOp::CmpLtF32
                    | VopcOp::CmpEqF32
                    | VopcOp::CmpLeF32
                    | VopcOp::CmpGtF32
                    | VopcOp::CmpNeqF32
                    | VopcOp::CmpGeF32 => {
                        let a = ctx.read_src(*src0, ValueType::F32);
                        let b = ctx.read_vgpr(*vsrc1, ValueType::F32);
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
                    VopcOp::CmpLtI32
                    | VopcOp::CmpEqI32
                    | VopcOp::CmpLeI32
                    | VopcOp::CmpGtI32
                    | VopcOp::CmpNeI32
                    | VopcOp::CmpGeI32 => {
                        let a = ctx.read_src(*src0, ValueType::I32);
                        let b = ctx.read_vgpr(*vsrc1, ValueType::I32);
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
                        let b = ctx.read_vgpr(*vsrc1, ValueType::U32);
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
                ctx.vcc = Some(cond);
            }

            DecodedKind::Vop3 {
                op,
                vdst,
                src0,
                src1,
                src2,
                neg,
                abs,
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
                        ctx.emit(ValueType::F32, IrOp::FmaF32(a, b, c))
                    }
                    Vop3Op::AddF32 => {
                        let a = read_f32_mod(*src0, 0);
                        let b = read_f32_mod(*src1, 1);
                        ctx.emit(ValueType::F32, IrOp::AddF32(a, b))
                    }
                    Vop3Op::SubF32 => {
                        let a = read_f32_mod(*src0, 0);
                        let b = read_f32_mod(*src1, 1);
                        ctx.emit(ValueType::F32, IrOp::SubF32(a, b))
                    }
                    Vop3Op::MulF32 => {
                        let a = read_f32_mod(*src0, 0);
                        let b = read_f32_mod(*src1, 1);
                        ctx.emit(ValueType::F32, IrOp::MulF32(a, b))
                    }
                    Vop3Op::MinF32 => {
                        let a = read_f32_mod(*src0, 0);
                        let b = read_f32_mod(*src1, 1);
                        ctx.emit(ValueType::F32, IrOp::MinF32(a, b))
                    }
                    Vop3Op::MaxF32 => {
                        let a = read_f32_mod(*src0, 0);
                        let b = read_f32_mod(*src1, 1);
                        ctx.emit(ValueType::F32, IrOp::MaxF32(a, b))
                    }
                    Vop3Op::CndmaskB32 => {
                        let on_false = ctx.read_src(*src0, ValueType::F32);
                        let on_true = ctx.read_src(*src1, ValueType::F32);
                        let cond = ctx.read_src(*src2, ValueType::Bool);
                        ctx.emit(
                            ValueType::F32,
                            IrOp::Select {
                                cond,
                                on_true,
                                on_false,
                            },
                        )
                    }
                    Vop3Op::MovB32 => read_f32_mod(*src0, 0),
                    Vop3Op::Other(_) => continue,
                };
                ctx.write_vgpr(*vdst, out);
            }

            DecodedKind::Exp {
                target,
                en_mask,
                vsrcs,
                ..
            } => {
                let ir_target = match *target {
                    ExportTarget::Pos(0) => ExportTargetIr::Position,
                    ExportTarget::Param(idx) => ExportTargetIr::Param(idx),
                    ExportTarget::Mrt(idx) => ExportTargetIr::Color(idx),
                    _ => continue,
                };
                let mut components = [None; 4];
                for c in 0..4 {
                    if ((*en_mask >> c) & 1) != 0 {
                        components[c] = Some(ctx.read_vgpr(vsrcs[c], ValueType::F32));
                    }
                }
                ctx.exports.push(IrExport {
                    target: ir_target,
                    mask: *en_mask,
                    components,
                });
            }

            DecodedKind::Unknown { .. } => {}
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
    };

    Ok(IrModule {
        stage,
        insts: ctx.insts,
        exports: ctx.exports,
        uses_push_constants: ctx.uses_push_constants,
        uses_vertex_index: ctx.uses_vertex_index,
        uses_global_invocation_id: ctx.uses_global_invocation_id,
        used_frag_params: ctx.used_frag_params,
        stats,
    })
}
