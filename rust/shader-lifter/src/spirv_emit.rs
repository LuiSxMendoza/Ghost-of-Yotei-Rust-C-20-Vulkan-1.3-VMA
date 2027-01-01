//! Emisor binario de módulos SPIR-V 1.6 válidos para Vulkan 1.3.
//!
//! Etapa 3 del shader lifter: convierte un [`IrModule`] SSA tipado en un vector
//! `Vec<u32>` con diseño lógico estricto según la especificación SPIR-V 1.6:
//! 1. Cabecera física (`0x07230203`, versión `0x00010600`, id bound exacto).
//! 2. `OpCapability Shader`, `OpExtInstImport "GLSL.std.450"`, `OpMemoryModel Logical GLSL450`.
//! 3. `OpEntryPoint` (listando TODAS las variables globales usadas, incluida `PushConstant`)
//!    y `OpExecutionMode` (`OriginUpperLeft` en Fragment, `LocalSize 1 1 1` en Compute).
//! 4. Decoraciones (`BuiltIn VertexIndex`, `BuiltIn Position`, `Location`, `Block`/`Offset`).
//! 5. Tipos, constantes deduplicadas y variables globales (`Input`, `Output`, `PushConstant`).
//! 6. Cuerpo SSA de `main`, construcción de vectores de salida (`OpCompositeConstruct`) y `OpStore`.

use std::collections::{BTreeMap, HashMap};

use crate::ir::{
    CmpOp, ExportTargetIr, InputSemantic, IrModule, IrOp, ShaderStage, SsboAtomicOp, ValueId,
    ValueType, MAX_SAMPLED_TEXTURES, MAX_SSBO_SLOTS, SMEM_SSBO_MAX_DWORDS,
};
use crate::{SPIRV_MAGIC, SPIRV_VERSION_1_6};

// Opcodes SPIR-V 1.6 verificados contra <spirv/unified1/spirv.h>.
mod spv {
    pub const OP_EXT_INST_IMPORT: u16 = 11;
    pub const OP_EXT_INST: u16 = 12;
    pub const OP_MEMORY_MODEL: u16 = 14;
    pub const OP_ENTRY_POINT: u16 = 15;
    pub const OP_EXECUTION_MODE: u16 = 16;
    pub const OP_CAPABILITY: u16 = 17;

    pub const OP_TYPE_VOID: u16 = 19;
    pub const OP_TYPE_BOOL: u16 = 20;
    pub const OP_TYPE_INT: u16 = 21;
    pub const OP_TYPE_FLOAT: u16 = 22;
    pub const OP_TYPE_VECTOR: u16 = 23;
    pub const OP_TYPE_IMAGE: u16 = 25;
    pub const OP_TYPE_SAMPLED_IMAGE: u16 = 27;
    pub const OP_TYPE_ARRAY: u16 = 28;
    pub const OP_TYPE_RUNTIME_ARRAY: u16 = 29;
    pub const OP_TYPE_STRUCT: u16 = 30;
    pub const OP_TYPE_POINTER: u16 = 32;
    pub const OP_TYPE_FUNCTION: u16 = 33;

    pub const OP_CONSTANT_TRUE: u16 = 41;
    pub const OP_CONSTANT_FALSE: u16 = 42;
    pub const OP_CONSTANT: u16 = 43;

    pub const OP_FUNCTION: u16 = 54;
    pub const OP_FUNCTION_END: u16 = 56;
    pub const OP_VARIABLE: u16 = 59;
    pub const OP_LOAD: u16 = 61;
    pub const OP_STORE: u16 = 62;
    pub const OP_ACCESS_CHAIN: u16 = 65;
    pub const OP_ARRAY_LENGTH: u16 = 68;

    pub const OP_DECORATE: u16 = 71;
    pub const OP_MEMBER_DECORATE: u16 = 72;

    pub const OP_COMPOSITE_CONSTRUCT: u16 = 80;
    pub const OP_COMPOSITE_EXTRACT: u16 = 81;
    pub const OP_IMAGE_SAMPLE_IMPLICIT_LOD: u16 = 87;
    pub const OP_IMAGE_SAMPLE_EXPLICIT_LOD: u16 = 88;
    pub const OP_IMAGE_FETCH: u16 = 95;
    pub const OP_IMAGE_GATHER: u16 = 96;
    pub const OP_IMAGE_WRITE: u16 = 99;
    pub const OP_IMAGE: u16 = 100;
    pub const OP_IMAGE_QUERY_SIZE_LOD: u16 = 103;

    pub const OP_CONVERT_F_TO_U: u16 = 109;
    pub const OP_CONVERT_F_TO_S: u16 = 110;
    pub const OP_CONVERT_S_TO_F: u16 = 111;
    pub const OP_CONVERT_U_TO_F: u16 = 112;
    pub const OP_BITCAST: u16 = 124;

    pub const OP_F_NEGATE: u16 = 127;
    pub const OP_I_ADD: u16 = 128;
    pub const OP_F_ADD: u16 = 129;
    pub const OP_I_SUB: u16 = 130;
    pub const OP_F_SUB: u16 = 131;
    pub const OP_I_MUL: u16 = 132;
    pub const OP_F_MUL: u16 = 133;
    pub const OP_F_DIV: u16 = 136;

    pub const OP_LOGICAL_OR: u16 = 166;
    pub const OP_LOGICAL_AND: u16 = 167;
    pub const OP_SELECT: u16 = 169;
    pub const OP_I_EQUAL: u16 = 170;
    pub const OP_I_NOT_EQUAL: u16 = 171;
    pub const OP_U_GREATER_THAN: u16 = 172;
    pub const OP_S_GREATER_THAN: u16 = 173;
    pub const OP_U_GREATER_THAN_EQUAL: u16 = 174;
    pub const OP_S_GREATER_THAN_EQUAL: u16 = 175;
    pub const OP_U_LESS_THAN: u16 = 176;
    pub const OP_S_LESS_THAN: u16 = 177;
    pub const OP_U_LESS_THAN_EQUAL: u16 = 178;
    pub const OP_S_LESS_THAN_EQUAL: u16 = 179;

    pub const OP_F_ORD_EQUAL: u16 = 180;
    pub const OP_F_ORD_NOT_EQUAL: u16 = 182;
    pub const OP_F_ORD_LESS_THAN: u16 = 184;
    pub const OP_F_ORD_GREATER_THAN: u16 = 186;
    pub const OP_F_ORD_LESS_THAN_EQUAL: u16 = 188;
    pub const OP_F_ORD_GREATER_THAN_EQUAL: u16 = 190;

    pub const OP_SHIFT_RIGHT_LOGICAL: u16 = 194;
    pub const OP_SHIFT_RIGHT_ARITHMETIC: u16 = 195;
    pub const OP_SHIFT_LEFT_LOGICAL: u16 = 196;
    pub const OP_BITWISE_OR: u16 = 197;
    pub const OP_BITWISE_XOR: u16 = 198;
    pub const OP_BITWISE_AND: u16 = 199;
    pub const OP_NOT: u16 = 200;
    pub const OP_BIT_COUNT: u16 = 205;
    pub const OP_DPDX: u16 = 207;
    pub const OP_DPDY: u16 = 208;

    pub const OP_CONTROL_BARRIER: u16 = 224;
    pub const OP_ATOMIC_LOAD: u16 = 227;
    pub const OP_ATOMIC_EXCHANGE: u16 = 229;
    pub const OP_ATOMIC_COMPARE_EXCHANGE: u16 = 230;
    pub const OP_ATOMIC_I_ADD: u16 = 234;
    pub const OP_ATOMIC_I_SUB: u16 = 235;
    pub const OP_ATOMIC_S_MIN: u16 = 236;
    pub const OP_ATOMIC_U_MIN: u16 = 237;
    pub const OP_ATOMIC_S_MAX: u16 = 238;
    pub const OP_ATOMIC_U_MAX: u16 = 239;
    pub const OP_ATOMIC_AND: u16 = 240;
    pub const OP_ATOMIC_OR: u16 = 241;
    pub const OP_ATOMIC_XOR: u16 = 242;
    pub const OP_PHI: u16 = 245;
    pub const OP_LOOP_MERGE: u16 = 246;
    pub const OP_SELECTION_MERGE: u16 = 247;
    pub const OP_LABEL: u16 = 248;
    pub const OP_BRANCH: u16 = 249;
    pub const OP_BRANCH_CONDITIONAL: u16 = 250;
    pub const OP_SWITCH: u16 = 251;
    pub const OP_RETURN: u16 = 253;

    pub const CAPABILITY_SHADER: u32 = 1;
    pub const CAPABILITY_IMAGE_QUERY: u32 = 50;
    pub const CAPABILITY_STORAGE_IMAGE_WRITE_WITHOUT_FORMAT: u32 = 56;
    pub const ADDRESSING_LOGICAL: u32 = 0;
    pub const MEMORY_MODEL_GLSL450: u32 = 1;

    pub const EXEC_MODEL_VERTEX: u32 = 0;
    pub const EXEC_MODEL_FRAGMENT: u32 = 4;
    pub const EXEC_MODEL_GL_COMPUTE: u32 = 5;

    pub const EXEC_MODE_ORIGIN_UPPER_LEFT: u32 = 7;
    pub const EXEC_MODE_DEPTH_REPLACING: u32 = 12;
    pub const EXEC_MODE_LOCAL_SIZE: u32 = 17;

    pub const SCOPE_DEVICE: u32 = 1;
    pub const SCOPE_WORKGROUP: u32 = 2;
    pub const SEMANTICS_RELAXED: u32 = 0;
    pub const SEMANTICS_ACQUIRE_RELEASE: u32 = 0x8;
    pub const SEMANTICS_WORKGROUP_MEMORY: u32 = 0x100;

    pub const STORAGE_UNIFORM_CONSTANT: u32 = 0;
    pub const STORAGE_INPUT: u32 = 1;
    pub const STORAGE_OUTPUT: u32 = 3;
    pub const STORAGE_WORKGROUP: u32 = 4;
    pub const STORAGE_FUNCTION: u32 = 7;
    pub const STORAGE_PUSH_CONSTANT: u32 = 9;
    pub const STORAGE_STORAGE_BUFFER: u32 = 12;

    pub const DEC_BLOCK: u32 = 2;
    pub const DEC_ARRAY_STRIDE: u32 = 6;
    pub const DEC_BUILT_IN: u32 = 11;
    pub const DEC_NON_WRITABLE: u32 = 24;
    pub const DEC_LOCATION: u32 = 30;
    pub const DEC_BINDING: u32 = 33;
    pub const DEC_DESCRIPTOR_SET: u32 = 34;
    pub const DEC_OFFSET: u32 = 35;

    pub const BUILTIN_POSITION: u32 = 0;
    pub const BUILTIN_FRAG_DEPTH: u32 = 22;
    pub const BUILTIN_WORKGROUP_ID: u32 = 26;
    pub const BUILTIN_LOCAL_INVOCATION_ID: u32 = 27;
    pub const BUILTIN_GLOBAL_INVOCATION_ID: u32 = 28;
    pub const BUILTIN_VERTEX_INDEX: u32 = 42;
    pub const BUILTIN_INSTANCE_INDEX: u32 = 43;

    // GLSL.std.450 extended instruction IDs
    pub const GLSL_ROUND_EVEN: u32 = 2;
    pub const GLSL_TRUNC: u32 = 3;
    pub const GLSL_FABS: u32 = 4;
    pub const GLSL_FLOOR: u32 = 8;
    pub const GLSL_CEIL: u32 = 9;
    pub const GLSL_FRACT: u32 = 10;
    pub const GLSL_SIN: u32 = 13;
    pub const GLSL_COS: u32 = 14;
    pub const GLSL_EXP2: u32 = 29;
    pub const GLSL_LOG2: u32 = 30;
    pub const GLSL_SQRT: u32 = 31;
    pub const GLSL_INVERSE_SQRT: u32 = 32;
    pub const GLSL_FMIN: u32 = 37;
    pub const GLSL_SMIN: u32 = 39;
    pub const GLSL_FMAX: u32 = 40;
    pub const GLSL_SMAX: u32 = 42;
    pub const GLSL_FMA: u32 = 50;
    // GLSLstd450PackHalf2x16 = 58: (vec2<f32>) -> u32 con .x = mitad baja (f16) y .y = alta.
    pub const GLSL_PACK_HALF2X16: u32 = 58;
    // GLSLstd450UnpackHalf2x16 = 62: (u32) -> vec2<f32> con .x = mitad baja (f16) y .y = alta.
    pub const GLSL_UNPACK_HALF2X16: u32 = 62;

    pub const DIM_2D: u32 = 1;
    pub const DIM_3D: u32 = 2;
    pub const IMAGE_FORMAT_UNKNOWN: u32 = 0;
    pub const IMAGE_FORMAT_RGBA16F: u32 = 2;
    pub const IMAGE_OPERAND_LOD: u32 = 0x2;
}

fn push_inst(buf: &mut Vec<u32>, opcode: u16, operands: &[u32]) {
    let word_count = (1 + operands.len()) as u32;
    buf.push((word_count << 16) | (opcode as u32));
    buf.extend_from_slice(operands);
}

fn encode_string_words(s: &str) -> Vec<u32> {
    let bytes = s.as_bytes();
    let total = bytes.len() + 1; // incluye NUL obligatorio
    let word_len = (total + 3) / 4;
    let mut words = vec![0u32; word_len];
    for (i, &b) in bytes.iter().enumerate() {
        words[i / 4] |= (b as u32) << ((i % 4) * 8);
    }
    words
}

struct SpirvEmitter {
    next_id: u32,

    capabilities: Vec<u32>,
    ext_imports: Vec<u32>,
    memory_model: Vec<u32>,
    entry_points: Vec<u32>,
    exec_modes: Vec<u32>,
    annotations: Vec<u32>,
    types_consts_vars: Vec<u32>,
    functions: Vec<u32>,

    // IDs fundamentales pre-asignados
    glsl_ext_id: u32,
    ty_void: u32,
    ty_bool: u32,
    ty_u32: u32,
    ty_i32: u32,
    ty_f32: u32,
    ty_vec4f32: u32,
    ty_vec3u32: u32,
    ty_fn_void: u32,

    ptr_in_u32: Option<u32>,
    ptr_in_vec3u32: Option<u32>,
    ptr_in_vec4f32: Option<u32>,
    ptr_out_vec4f32: Option<u32>,
    ptr_out_f32: Option<u32>,
    ptr_push_struct: Option<u32>,
    ptr_push_f32: Option<u32>,

    const_cache: HashMap<(ValueType, u32), u32>,
    bool_consts: [Option<u32>; 2],
}

impl SpirvEmitter {
    fn new() -> Self {
        let mut e = Self {
            next_id: 1,
            capabilities: Vec::new(),
            ext_imports: Vec::new(),
            memory_model: Vec::new(),
            entry_points: Vec::new(),
            exec_modes: Vec::new(),
            annotations: Vec::new(),
            types_consts_vars: Vec::new(),
            functions: Vec::new(),
            glsl_ext_id: 0,
            ty_void: 0,
            ty_bool: 0,
            ty_u32: 0,
            ty_i32: 0,
            ty_f32: 0,
            ty_vec4f32: 0,
            ty_vec3u32: 0,
            ty_fn_void: 0,
            ptr_in_u32: None,
            ptr_in_vec3u32: None,
            ptr_in_vec4f32: None,
            ptr_out_vec4f32: None,
            ptr_out_f32: None,
            ptr_push_struct: None,
            ptr_push_f32: None,
            const_cache: HashMap::new(),
            bool_consts: [None; 2],
        };

        push_inst(&mut e.capabilities, spv::OP_CAPABILITY, &[spv::CAPABILITY_SHADER]);

        e.glsl_ext_id = e.alloc_id();
        let mut ext_ops = vec![e.glsl_ext_id];
        ext_ops.extend(encode_string_words("GLSL.std.450"));
        push_inst(&mut e.ext_imports, spv::OP_EXT_INST_IMPORT, &ext_ops);

        push_inst(
            &mut e.memory_model,
            spv::OP_MEMORY_MODEL,
            &[spv::ADDRESSING_LOGICAL, spv::MEMORY_MODEL_GLSL450],
        );

        // Tipos escalares y compuestos base en orden estricto.
        e.ty_void = e.alloc_id();
        push_inst(&mut e.types_consts_vars, spv::OP_TYPE_VOID, &[e.ty_void]);

        e.ty_bool = e.alloc_id();
        push_inst(&mut e.types_consts_vars, spv::OP_TYPE_BOOL, &[e.ty_bool]);

        e.ty_u32 = e.alloc_id();
        push_inst(&mut e.types_consts_vars, spv::OP_TYPE_INT, &[e.ty_u32, 32, 0]);

        e.ty_i32 = e.alloc_id();
        push_inst(&mut e.types_consts_vars, spv::OP_TYPE_INT, &[e.ty_i32, 32, 1]);

        e.ty_f32 = e.alloc_id();
        push_inst(&mut e.types_consts_vars, spv::OP_TYPE_FLOAT, &[e.ty_f32, 32]);

        e.ty_vec4f32 = e.alloc_id();
        push_inst(
            &mut e.types_consts_vars,
            spv::OP_TYPE_VECTOR,
            &[e.ty_vec4f32, e.ty_f32, 4],
        );

        e.ty_vec3u32 = e.alloc_id();
        push_inst(
            &mut e.types_consts_vars,
            spv::OP_TYPE_VECTOR,
            &[e.ty_vec3u32, e.ty_u32, 3],
        );

        e.ty_fn_void = e.alloc_id();
        push_inst(
            &mut e.types_consts_vars,
            spv::OP_TYPE_FUNCTION,
            &[e.ty_fn_void, e.ty_void],
        );

        e
    }

    fn alloc_id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    fn ty_id(&self, ty: ValueType) -> u32 {
        match ty {
            ValueType::F32 => self.ty_f32,
            ValueType::I32 => self.ty_i32,
            ValueType::U32 => self.ty_u32,
            ValueType::Bool => self.ty_bool,
        }
    }

    fn get_const_32(&mut self, ty: ValueType, bits: u32) -> u32 {
        if ty == ValueType::Bool {
            return self.get_const_bool(bits != 0);
        }
        if let Some(&id) = self.const_cache.get(&(ty, bits)) {
            return id;
        }
        let id = self.alloc_id();
        let ty_id = self.ty_id(ty);
        push_inst(&mut self.types_consts_vars, spv::OP_CONSTANT, &[ty_id, id, bits]);
        self.const_cache.insert((ty, bits), id);
        id
    }

    fn get_const_bool(&mut self, val: bool) -> u32 {
        let idx = usize::from(val);
        if let Some(id) = self.bool_consts[idx] {
            return id;
        }
        let id = self.alloc_id();
        let op = if val {
            spv::OP_CONSTANT_TRUE
        } else {
            spv::OP_CONSTANT_FALSE
        };
        push_inst(&mut self.types_consts_vars, op, &[self.ty_bool, id]);
        self.bool_consts[idx] = Some(id);
        id
    }

    fn ptr_in_u32(&mut self) -> u32 {
        if let Some(id) = self.ptr_in_u32 {
            return id;
        }
        let id = self.alloc_id();
        push_inst(
            &mut self.types_consts_vars,
            spv::OP_TYPE_POINTER,
            &[id, spv::STORAGE_INPUT, self.ty_u32],
        );
        self.ptr_in_u32 = Some(id);
        id
    }

    fn ptr_in_vec3u32(&mut self) -> u32 {
        if let Some(id) = self.ptr_in_vec3u32 {
            return id;
        }
        let id = self.alloc_id();
        push_inst(
            &mut self.types_consts_vars,
            spv::OP_TYPE_POINTER,
            &[id, spv::STORAGE_INPUT, self.ty_vec3u32],
        );
        self.ptr_in_vec3u32 = Some(id);
        id
    }

    fn ptr_in_vec4f32(&mut self) -> u32 {
        if let Some(id) = self.ptr_in_vec4f32 {
            return id;
        }
        let id = self.alloc_id();
        push_inst(
            &mut self.types_consts_vars,
            spv::OP_TYPE_POINTER,
            &[id, spv::STORAGE_INPUT, self.ty_vec4f32],
        );
        self.ptr_in_vec4f32 = Some(id);
        id
    }

    fn ptr_out_vec4f32(&mut self) -> u32 {
        if let Some(id) = self.ptr_out_vec4f32 {
            return id;
        }
        let id = self.alloc_id();
        push_inst(
            &mut self.types_consts_vars,
            spv::OP_TYPE_POINTER,
            &[id, spv::STORAGE_OUTPUT, self.ty_vec4f32],
        );
        self.ptr_out_vec4f32 = Some(id);
        id
    }

    fn ptr_out_f32(&mut self) -> u32 {
        if let Some(id) = self.ptr_out_f32 {
            return id;
        }
        let id = self.alloc_id();
        push_inst(
            &mut self.types_consts_vars,
            spv::OP_TYPE_POINTER,
            &[id, spv::STORAGE_OUTPUT, self.ty_f32],
        );
        self.ptr_out_f32 = Some(id);
        id
    }

    fn declare_global_var(&mut self, ptr_ty: u32, storage_class: u32) -> u32 {
        let id = self.alloc_id();
        push_inst(
            &mut self.types_consts_vars,
            spv::OP_VARIABLE,
            &[ptr_ty, id, storage_class],
        );
        id
    }

    fn finish(self) -> Vec<u32> {
        let mut out = Vec::with_capacity(
            5 + self.capabilities.len()
                + self.ext_imports.len()
                + self.memory_model.len()
                + self.entry_points.len()
                + self.exec_modes.len()
                + self.annotations.len()
                + self.types_consts_vars.len()
                + self.functions.len(),
        );
        out.push(SPIRV_MAGIC);
        out.push(SPIRV_VERSION_1_6);
        out.push(0); // generator
        out.push(self.next_id); // bound exacto (id máximo + 1)
        out.push(0); // schema

        out.extend_from_slice(&self.capabilities);
        out.extend_from_slice(&self.ext_imports);
        out.extend_from_slice(&self.memory_model);
        out.extend_from_slice(&self.entry_points);
        out.extend_from_slice(&self.exec_modes);
        out.extend_from_slice(&self.annotations);
        out.extend_from_slice(&self.types_consts_vars);
        out.extend_from_slice(&self.functions);
        out
    }
}

/// Emite un módulo SPIR-V 1.6 válido a partir de un [`IrModule`] SSA.
pub fn emit_spirv_from_ir(ir: &IrModule) -> Result<Vec<u32>, &'static str> {
    emit_spirv_from_ir_with_mrt(ir, 0xFF)
}

/// Emite un módulo SPIR-V 1.6 válido filtrando las salidas de color de fragmento
/// según `active_mrt_mask` (evita emitir escrituras muertas hacia attachments no enlazados).
pub fn emit_spirv_from_ir_with_mrt(
    ir: &IrModule,
    active_mrt_mask: u8,
) -> Result<Vec<u32>, &'static str> {
    let mut e = SpirvEmitter::new();
    let main_fn_id = e.alloc_id();

    let mut interface_vars: Vec<u32> = Vec::new();

    // 1) Declaración de variables globales de entrada/salida/PushConstants.
    // Nota: declaramos primero tipos puntero y constantes índice antes de OpVariable.
    let mut var_vertex_index: Option<u32> = None;
    let mut var_instance_index: Option<u32> = None;
    let mut var_global_id: Option<u32> = None;
    let mut var_local_id: Option<u32> = None;
    let mut var_workgroup_id: Option<u32> = None;
    let mut frag_in_vars: HashMap<u8, u32> = HashMap::new();
    let mut var_push: Option<u32> = None;
    let mut ptr_push_f32_id: Option<u32> = None;
    let mut push_u32_zero: Option<u32> = None;
    let mut var_ssbo: Option<u32> = None;
    let mut var_smem_ssbo: Option<u32> = None;
    let mut var_gds_ssbo: Option<u32> = None;
    let mut var_ssbo_slots: Option<u32> = None;
    let mut ptr_ssbo_struct_id: Option<u32> = None;
    let mut ptr_ssbo_u32_id: Option<u32> = None;
    let mut ssbo_u32_zero: Option<u32> = None;
    let mut var_lds: Option<u32> = None;
    let mut ptr_lds_u32_id: Option<u32> = None;
    let mut var_sampled_image: Option<u32> = None;
    let mut ty_image_2d_id: Option<u32> = None;
    let mut ty_sampled_image_id: Option<u32> = None;
    let mut ptr_sampled_image_elem_id: Option<u32> = None;
    let mut ty_vec2f32_id: Option<u32> = None;
    let mut ty_vec2i32_id: Option<u32> = None;
    let mut var_storage_image: Option<u32> = None;
    let mut ty_storage_image_id: Option<u32> = None;
    let mut ptr_storage_image_elem_id: Option<u32> = None;
    let mut ty_vec2u32_id: Option<u32> = None;
    // Fase 19 (ABI v18): recursos 3D (`binding 5: sampler3D[4]`, `binding 6: image3D[4]` RGBA16F).
    let mut var_sampled_image_3d: Option<u32> = None;
    let mut ty_image_3d_id: Option<u32> = None;
    let mut ty_sampled_image_3d_id: Option<u32> = None;
    let mut ptr_sampled_image_3d_elem_id: Option<u32> = None;
    let mut var_storage_image_3d: Option<u32> = None;
    let mut ty_storage_image_3d_id: Option<u32> = None;
    let mut ptr_storage_image_3d_elem_id: Option<u32> = None;
    let mut ty_vec3f32_id: Option<u32> = None;
    let mut ty_vec3i32_id: Option<u32> = None;

    let uses_image_fetch = ir
        .insts
        .iter()
        .any(|i| matches!(i.op, IrOp::FetchTex2DComp { .. }));
    let uses_image_fetch_3d = ir
        .insts
        .iter()
        .any(|i| matches!(i.op, IrOp::FetchTex3DComp { .. }));
    let uses_image_query = ir
        .insts
        .iter()
        .any(|i| matches!(i.op, IrOp::QueryImageSizeComp { .. }));
    let uses_image_query_3d = ir
        .insts
        .iter()
        .any(|i| matches!(i.op, IrOp::QueryImage3DSizeComp { .. }));
    if uses_image_query || uses_image_query_3d {
        push_inst(&mut e.capabilities, spv::OP_CAPABILITY, &[spv::CAPABILITY_IMAGE_QUERY]);
    }
    if ir.uses_storage_image {
        push_inst(
            &mut e.capabilities,
            spv::OP_CAPABILITY,
            &[spv::CAPABILITY_STORAGE_IMAGE_WRITE_WITHOUT_FORMAT],
        );
    }
    // Fase 19: `UnpackHalf2x16` devuelve un `vec2<f32>` aunque el shader no use texturas
    // (p. ej. PS `0x8000418200` con `exp compr` sin MIMG); declaramos `vec2f32` de forma
    // perezosa para no depender de `ir.uses_sampled_image`.
    let uses_half2x16 = ir
        .insts
        .iter()
        .any(|i| matches!(i.op, IrOp::UnpackHalf2x16 { .. } | IrOp::PackHalf2x16 { .. }));
    if uses_half2x16 && ty_vec2f32_id.is_none() {
        let vec2_id = e.alloc_id();
        push_inst(&mut e.types_consts_vars, spv::OP_TYPE_VECTOR, &[vec2_id, e.ty_f32, 2]);
        ty_vec2f32_id = Some(vec2_id);
    }

    // Fase 15/16/19/26: declaracion compartida del tipo SSBO u32[] para Set 0 binding 0 (V# RW legacy, 16 KiB),
    // Set 0 binding 2 (constantes SMEM/SRT, 8 KiB), Set 0 binding 4 (GDS atomico RW, 64 KiB)
    // y Set 0 binding 7[0..7] (slots SSBO RAW multi-V# sin cabecera 64 B).
    if ir.uses_ssbo || ir.uses_smem_ssbo || ir.uses_gds_ssbo || ir.ssbo_slot_count > 0 {
        let arr_u32 = e.alloc_id();
        push_inst(&mut e.types_consts_vars, spv::OP_TYPE_RUNTIME_ARRAY, &[arr_u32, e.ty_u32]);
        push_inst(&mut e.annotations, spv::OP_DECORATE, &[arr_u32, spv::DEC_ARRAY_STRIDE, 4]);

        let st_id = e.alloc_id();
        push_inst(&mut e.types_consts_vars, spv::OP_TYPE_STRUCT, &[st_id, arr_u32]);
        push_inst(&mut e.annotations, spv::OP_DECORATE, &[st_id, spv::DEC_BLOCK]);
        push_inst(&mut e.annotations, spv::OP_MEMBER_DECORATE, &[st_id, 0, spv::DEC_OFFSET, 0]);

        let ptr_st = e.alloc_id();
        push_inst(
            &mut e.types_consts_vars,
            spv::OP_TYPE_POINTER,
            &[ptr_st, spv::STORAGE_STORAGE_BUFFER, st_id],
        );
        ptr_ssbo_struct_id = Some(ptr_st);
        let ptr_u32 = e.alloc_id();
        push_inst(
            &mut e.types_consts_vars,
            spv::OP_TYPE_POINTER,
            &[ptr_u32, spv::STORAGE_STORAGE_BUFFER, e.ty_u32],
        );
        ptr_ssbo_u32_id = Some(ptr_u32);
        ssbo_u32_zero = Some(e.get_const_32(ValueType::U32, 0));

        if ir.uses_ssbo {
            let sv = e.declare_global_var(ptr_st, spv::STORAGE_STORAGE_BUFFER);
            push_inst(&mut e.annotations, spv::OP_DECORATE, &[sv, spv::DEC_DESCRIPTOR_SET, 0]);
            push_inst(&mut e.annotations, spv::OP_DECORATE, &[sv, spv::DEC_BINDING, 0]);
            // Fase 16/31: omitir NonWritable solo cuando Compute emite escrituras MUBUF UAV;
            // Vertex/Fragment siempre declaran binding 0 como NonWritable.
            if !ir.writes_ssbo || ir.stage != ShaderStage::Compute {
                push_inst(&mut e.annotations, spv::OP_DECORATE, &[sv, spv::DEC_NON_WRITABLE]);
            }
            var_ssbo = Some(sv);
            interface_vars.push(sv);
        }
        if ir.uses_smem_ssbo {
            let smem_v = e.declare_global_var(ptr_st, spv::STORAGE_STORAGE_BUFFER);
            push_inst(&mut e.annotations, spv::OP_DECORATE, &[smem_v, spv::DEC_DESCRIPTOR_SET, 0]);
            push_inst(&mut e.annotations, spv::OP_DECORATE, &[smem_v, spv::DEC_BINDING, 2]);
            push_inst(&mut e.annotations, spv::OP_DECORATE, &[smem_v, spv::DEC_NON_WRITABLE]);
            var_smem_ssbo = Some(smem_v);
            interface_vars.push(smem_v);
        }
        if ir.uses_gds_ssbo {
            let gds_v = e.declare_global_var(ptr_st, spv::STORAGE_STORAGE_BUFFER);
            push_inst(&mut e.annotations, spv::OP_DECORATE, &[gds_v, spv::DEC_DESCRIPTOR_SET, 0]);
            push_inst(&mut e.annotations, spv::OP_DECORATE, &[gds_v, spv::DEC_BINDING, 4]);
            var_gds_ssbo = Some(gds_v);
            interface_vars.push(gds_v);
        }
        if ir.ssbo_slot_count > 0 {
            let len_slots_id = e.get_const_32(ValueType::U32, MAX_SSBO_SLOTS as u32);
            let arr_slots_ty = e.alloc_id();
            push_inst(
                &mut e.types_consts_vars,
                spv::OP_TYPE_ARRAY,
                &[arr_slots_ty, st_id, len_slots_id],
            );
            let ptr_arr_slots = e.alloc_id();
            push_inst(
                &mut e.types_consts_vars,
                spv::OP_TYPE_POINTER,
                &[ptr_arr_slots, spv::STORAGE_STORAGE_BUFFER, arr_slots_ty],
            );
            let slots_v = e.declare_global_var(ptr_arr_slots, spv::STORAGE_STORAGE_BUFFER);
            push_inst(&mut e.annotations, spv::OP_DECORATE, &[slots_v, spv::DEC_DESCRIPTOR_SET, 0]);
            push_inst(&mut e.annotations, spv::OP_DECORATE, &[slots_v, spv::DEC_BINDING, 7]);
            if ir.ssbo_write_mask == 0 || ir.stage != ShaderStage::Compute {
                push_inst(&mut e.annotations, spv::OP_DECORATE, &[slots_v, spv::DEC_NON_WRITABLE]);
            }
            var_ssbo_slots = Some(slots_v);
            interface_vars.push(slots_v);
        }
    }

    // Fase 19: memoria LDS en `StorageClass::Workgroup` (16 KiB = 4096 dwords `u32`, mínimo garantizado Vulkan).
    if ir.stage == ShaderStage::Compute && ir.uses_lds {
        let len_id = e.get_const_32(ValueType::U32, 4096);
        let arr_lds_ty = e.alloc_id();
        push_inst(&mut e.types_consts_vars, spv::OP_TYPE_ARRAY, &[arr_lds_ty, e.ty_u32, len_id]);
        let ptr_lds_arr = e.alloc_id();
        push_inst(
            &mut e.types_consts_vars,
            spv::OP_TYPE_POINTER,
            &[ptr_lds_arr, spv::STORAGE_WORKGROUP, arr_lds_ty],
        );
        let ptr_lds_u32 = e.alloc_id();
        push_inst(
            &mut e.types_consts_vars,
            spv::OP_TYPE_POINTER,
            &[ptr_lds_u32, spv::STORAGE_WORKGROUP, e.ty_u32],
        );
        let lds_v = e.declare_global_var(ptr_lds_arr, spv::STORAGE_WORKGROUP);
        var_lds = Some(lds_v);
        ptr_lds_u32_id = Some(ptr_lds_u32);
        interface_vars.push(lds_v);
    }

    // Fase 17 (ABI v6): arreglo fijo de 8 combinedImageSamplers (`sampler2D[8]`) en
    // `Set 0` binding 1 para separar multiples texturas `T#` de la SRT (p. ej. escena/UI vs blue-noise).
    if ir.uses_sampled_image {
        if ty_vec2f32_id.is_none() {
            let vec2_id = e.alloc_id();
            push_inst(&mut e.types_consts_vars, spv::OP_TYPE_VECTOR, &[vec2_id, e.ty_f32, 2]);
            ty_vec2f32_id = Some(vec2_id);
        }

        if uses_image_fetch {
            let vec2i_id = e.alloc_id();
            push_inst(&mut e.types_consts_vars, spv::OP_TYPE_VECTOR, &[vec2i_id, e.ty_i32, 2]);
            ty_vec2i32_id = Some(vec2i_id);
        }
        if uses_image_query && ty_vec2u32_id.is_none() {
            let vec2u_id = e.alloc_id();
            push_inst(&mut e.types_consts_vars, spv::OP_TYPE_VECTOR, &[vec2u_id, e.ty_u32, 2]);
            ty_vec2u32_id = Some(vec2u_id);
        }

        let img_ty = e.alloc_id();
        push_inst(
            &mut e.types_consts_vars,
            spv::OP_TYPE_IMAGE,
            &[img_ty, e.ty_f32, spv::DIM_2D, 0, 0, 0, 1, spv::IMAGE_FORMAT_UNKNOWN],
        );
        ty_image_2d_id = Some(img_ty);
        let si_ty = e.alloc_id();
        push_inst(&mut e.types_consts_vars, spv::OP_TYPE_SAMPLED_IMAGE, &[si_ty, img_ty]);
        ty_sampled_image_id = Some(si_ty);

        let arr_len_id = e.get_const_32(ValueType::U32, MAX_SAMPLED_TEXTURES as u32);
        let arr_si_ty = e.alloc_id();
        push_inst(
            &mut e.types_consts_vars,
            spv::OP_TYPE_ARRAY,
            &[arr_si_ty, si_ty, arr_len_id],
        );

        let ptr_arr_si = e.alloc_id();
        push_inst(
            &mut e.types_consts_vars,
            spv::OP_TYPE_POINTER,
            &[ptr_arr_si, spv::STORAGE_UNIFORM_CONSTANT, arr_si_ty],
        );
        let ptr_si_elem = e.alloc_id();
        push_inst(
            &mut e.types_consts_vars,
            spv::OP_TYPE_POINTER,
            &[ptr_si_elem, spv::STORAGE_UNIFORM_CONSTANT, si_ty],
        );
        ptr_sampled_image_elem_id = Some(ptr_si_elem);

        let tv = e.declare_global_var(ptr_arr_si, spv::STORAGE_UNIFORM_CONSTANT);
        push_inst(&mut e.annotations, spv::OP_DECORATE, &[tv, spv::DEC_DESCRIPTOR_SET, 0]);
        push_inst(&mut e.annotations, spv::OP_DECORATE, &[tv, spv::DEC_BINDING, 1]);
        var_sampled_image = Some(tv);
        interface_vars.push(tv);
    }

    // Fase 19 (ABI v18): arreglo fijo de 4 combinedImageSamplers 3D (`sampler3D[4]`) en `Set 0` binding 5.
    if ir.uses_sampled_image_3d {
        if ty_vec3f32_id.is_none() {
            let v3f = e.alloc_id();
            push_inst(&mut e.types_consts_vars, spv::OP_TYPE_VECTOR, &[v3f, e.ty_f32, 3]);
            ty_vec3f32_id = Some(v3f);
        }
        if uses_image_fetch_3d && ty_vec3i32_id.is_none() {
            let v3i = e.alloc_id();
            push_inst(&mut e.types_consts_vars, spv::OP_TYPE_VECTOR, &[v3i, e.ty_i32, 3]);
            ty_vec3i32_id = Some(v3i);
        }

        let img3d_ty = e.alloc_id();
        push_inst(
            &mut e.types_consts_vars,
            spv::OP_TYPE_IMAGE,
            &[img3d_ty, e.ty_f32, spv::DIM_3D, 0, 0, 0, 1, spv::IMAGE_FORMAT_UNKNOWN],
        );
        ty_image_3d_id = Some(img3d_ty);
        let si3d_ty = e.alloc_id();
        push_inst(&mut e.types_consts_vars, spv::OP_TYPE_SAMPLED_IMAGE, &[si3d_ty, img3d_ty]);
        ty_sampled_image_3d_id = Some(si3d_ty);

        let arr_len_id = e.get_const_32(ValueType::U32, crate::ir::MAX_SAMPLED_TEX3D as u32);
        let arr_si3d_ty = e.alloc_id();
        push_inst(
            &mut e.types_consts_vars,
            spv::OP_TYPE_ARRAY,
            &[arr_si3d_ty, si3d_ty, arr_len_id],
        );
        let ptr_arr_si3d = e.alloc_id();
        push_inst(
            &mut e.types_consts_vars,
            spv::OP_TYPE_POINTER,
            &[ptr_arr_si3d, spv::STORAGE_UNIFORM_CONSTANT, arr_si3d_ty],
        );
        let ptr_si3d_elem = e.alloc_id();
        push_inst(
            &mut e.types_consts_vars,
            spv::OP_TYPE_POINTER,
            &[ptr_si3d_elem, spv::STORAGE_UNIFORM_CONSTANT, si3d_ty],
        );
        ptr_sampled_image_3d_elem_id = Some(ptr_si3d_elem);

        let tv3 = e.declare_global_var(ptr_arr_si3d, spv::STORAGE_UNIFORM_CONSTANT);
        push_inst(&mut e.annotations, spv::OP_DECORATE, &[tv3, spv::DEC_DESCRIPTOR_SET, 0]);
        push_inst(&mut e.annotations, spv::OP_DECORATE, &[tv3, spv::DEC_BINDING, 5]);
        var_sampled_image_3d = Some(tv3);
        interface_vars.push(tv3);
    }

    // Fase 16/19/23 (ABI v22): arreglo de 8 imagenes UAV 2D (Set 0 binding 3, Unknown, Sampled=2)
    // para soportar `MimgOp::Store` multi-UAV sobre superficies con formato real (R8/R16/B10G11R11/RGBA8/RGBA16F)
    // mediante `StorageImageWriteWithoutFormat` sin errores VUID-07027.
    if ir.uses_storage_image {
        if ty_vec2u32_id.is_none() {
            let vec2u_id = e.alloc_id();
            push_inst(&mut e.types_consts_vars, spv::OP_TYPE_VECTOR, &[vec2u_id, e.ty_u32, 2]);
            ty_vec2u32_id = Some(vec2u_id);
        }

        let simg_ty = e.alloc_id();
        push_inst(
            &mut e.types_consts_vars,
            spv::OP_TYPE_IMAGE,
            &[simg_ty, e.ty_f32, spv::DIM_2D, 0, 0, 0, 2, spv::IMAGE_FORMAT_UNKNOWN],
        );
        ty_storage_image_id = Some(simg_ty);

        let arr_len_id = e.get_const_32(ValueType::U32, crate::ir::MAX_UAV_IMAGES as u32);
        let arr_simg_ty = e.alloc_id();
        push_inst(
            &mut e.types_consts_vars,
            spv::OP_TYPE_ARRAY,
            &[arr_simg_ty, simg_ty, arr_len_id],
        );

        let ptr_arr_simg = e.alloc_id();
        push_inst(
            &mut e.types_consts_vars,
            spv::OP_TYPE_POINTER,
            &[ptr_arr_simg, spv::STORAGE_UNIFORM_CONSTANT, arr_simg_ty],
        );
        let ptr_simg_elem = e.alloc_id();
        push_inst(
            &mut e.types_consts_vars,
            spv::OP_TYPE_POINTER,
            &[ptr_simg_elem, spv::STORAGE_UNIFORM_CONSTANT, simg_ty],
        );
        ptr_storage_image_elem_id = Some(ptr_simg_elem);

        let uv = e.declare_global_var(ptr_arr_simg, spv::STORAGE_UNIFORM_CONSTANT);
        push_inst(&mut e.annotations, spv::OP_DECORATE, &[uv, spv::DEC_DESCRIPTOR_SET, 0]);
        push_inst(&mut e.annotations, spv::OP_DECORATE, &[uv, spv::DEC_BINDING, 3]);
        var_storage_image = Some(uv);
        interface_vars.push(uv);
    }

    // Fase 19 (ABI v18): arreglo fijo de 4 imagenes UAV 3D (Set 0 binding 6, RGBA16F, Sampled=2).
    if ir.uses_storage_image_3d {
        let simg3d_ty = e.alloc_id();
        push_inst(
            &mut e.types_consts_vars,
            spv::OP_TYPE_IMAGE,
            &[simg3d_ty, e.ty_f32, spv::DIM_3D, 0, 0, 0, 2, spv::IMAGE_FORMAT_RGBA16F],
        );
        ty_storage_image_3d_id = Some(simg3d_ty);

        let arr_len_id = e.get_const_32(ValueType::U32, crate::ir::MAX_UAV_3D_IMAGES as u32);
        let arr_simg3d_ty = e.alloc_id();
        push_inst(
            &mut e.types_consts_vars,
            spv::OP_TYPE_ARRAY,
            &[arr_simg3d_ty, simg3d_ty, arr_len_id],
        );
        let ptr_arr_simg3d = e.alloc_id();
        push_inst(
            &mut e.types_consts_vars,
            spv::OP_TYPE_POINTER,
            &[ptr_arr_simg3d, spv::STORAGE_UNIFORM_CONSTANT, arr_simg3d_ty],
        );
        let ptr_simg3d_elem = e.alloc_id();
        push_inst(
            &mut e.types_consts_vars,
            spv::OP_TYPE_POINTER,
            &[ptr_simg3d_elem, spv::STORAGE_UNIFORM_CONSTANT, simg3d_ty],
        );
        ptr_storage_image_3d_elem_id = Some(ptr_simg3d_elem);

        let uv3 = e.declare_global_var(ptr_arr_simg3d, spv::STORAGE_UNIFORM_CONSTANT);
        push_inst(&mut e.annotations, spv::OP_DECORATE, &[uv3, spv::DEC_DESCRIPTOR_SET, 0]);
        push_inst(&mut e.annotations, spv::OP_DECORATE, &[uv3, spv::DEC_BINDING, 6]);
        var_storage_image_3d = Some(uv3);
        interface_vars.push(uv3);
    }

    if ir.uses_push_constants {
        let st_id = e.alloc_id();
        push_inst(&mut e.types_consts_vars, spv::OP_TYPE_STRUCT, &[st_id, e.ty_vec4f32]);
        push_inst(&mut e.annotations, spv::OP_DECORATE, &[st_id, spv::DEC_BLOCK]);
        push_inst(
            &mut e.annotations,
            spv::OP_MEMBER_DECORATE,
            &[st_id, 0, spv::DEC_OFFSET, 0],
        );

        let ptr_st = e.alloc_id();
        push_inst(
            &mut e.types_consts_vars,
            spv::OP_TYPE_POINTER,
            &[ptr_st, spv::STORAGE_PUSH_CONSTANT, st_id],
        );
        e.ptr_push_struct = Some(ptr_st);

        let ptr_f = e.alloc_id();
        push_inst(
            &mut e.types_consts_vars,
            spv::OP_TYPE_POINTER,
            &[ptr_f, spv::STORAGE_PUSH_CONSTANT, e.ty_f32],
        );
        e.ptr_push_f32 = Some(ptr_f);
        ptr_push_f32_id = Some(ptr_f);

        push_u32_zero = Some(e.get_const_32(ValueType::U32, 0));
        // Pre-creamos índices constantes 0..3 para OpAccessChain sobre PushConstants.
        for idx in 1..4u32 {
            e.get_const_32(ValueType::U32, idx);
        }

        let pv = e.declare_global_var(ptr_st, spv::STORAGE_PUSH_CONSTANT);
        var_push = Some(pv);
        interface_vars.push(pv);
    }

    // Entradas específicas por etapa.
    match ir.stage {
        ShaderStage::Vertex => {
            if ir.uses_vertex_index {
                let ptr = e.ptr_in_u32();
                let v = e.declare_global_var(ptr, spv::STORAGE_INPUT);
                push_inst(
                    &mut e.annotations,
                    spv::OP_DECORATE,
                    &[v, spv::DEC_BUILT_IN, spv::BUILTIN_VERTEX_INDEX],
                );
                var_vertex_index = Some(v);
                interface_vars.push(v);
            }
            if ir.uses_instance_index {
                let ptr = e.ptr_in_u32();
                let v = e.declare_global_var(ptr, spv::STORAGE_INPUT);
                push_inst(
                    &mut e.annotations,
                    spv::OP_DECORATE,
                    &[v, spv::DEC_BUILT_IN, spv::BUILTIN_INSTANCE_INDEX],
                );
                var_instance_index = Some(v);
                interface_vars.push(v);
            }
        }
        ShaderStage::Fragment => {
            for &loc in &ir.used_frag_params {
                let ptr = e.ptr_in_vec4f32();
                let v = e.declare_global_var(ptr, spv::STORAGE_INPUT);
                push_inst(
                    &mut e.annotations,
                    spv::OP_DECORATE,
                    &[v, spv::DEC_LOCATION, loc as u32],
                );
                frag_in_vars.insert(loc, v);
                interface_vars.push(v);
            }
        }
        ShaderStage::Compute => {
            if ir.uses_global_invocation_id {
                let ptr = e.ptr_in_vec3u32();
                let v = e.declare_global_var(ptr, spv::STORAGE_INPUT);
                push_inst(
                    &mut e.annotations,
                    spv::OP_DECORATE,
                    &[v, spv::DEC_BUILT_IN, spv::BUILTIN_GLOBAL_INVOCATION_ID],
                );
                var_global_id = Some(v);
                interface_vars.push(v);
            }
            if ir.uses_local_invocation_id {
                let ptr = e.ptr_in_vec3u32();
                let v = e.declare_global_var(ptr, spv::STORAGE_INPUT);
                push_inst(
                    &mut e.annotations,
                    spv::OP_DECORATE,
                    &[v, spv::DEC_BUILT_IN, spv::BUILTIN_LOCAL_INVOCATION_ID],
                );
                var_local_id = Some(v);
                interface_vars.push(v);
            }
            if ir.uses_workgroup_id {
                let ptr = e.ptr_in_vec3u32();
                let v = e.declare_global_var(ptr, spv::STORAGE_INPUT);
                push_inst(
                    &mut e.annotations,
                    spv::OP_DECORATE,
                    &[v, spv::DEC_BUILT_IN, spv::BUILTIN_WORKGROUP_ID],
                );
                var_workgroup_id = Some(v);
                interface_vars.push(v);
            }
        }
    }

    // Salidas por etapa (Vertex siempre declara Position; Fragment declara Color y opcionalmente FragDepth).
    let mut var_out_pos: Option<u32> = None;
    let mut var_out_depth: Option<u32> = None;
    let mut out_param_vars: BTreeMap<u8, u32> = BTreeMap::new();
    let mut out_color_vars: BTreeMap<u8, u32> = BTreeMap::new();

    if ir.stage == ShaderStage::Vertex {
        let ptr = e.ptr_out_vec4f32();
        let v = e.declare_global_var(ptr, spv::STORAGE_OUTPUT);
        push_inst(
            &mut e.annotations,
            spv::OP_DECORATE,
            &[v, spv::DEC_BUILT_IN, spv::BUILTIN_POSITION],
        );
        var_out_pos = Some(v);
        interface_vars.push(v);

        // Garantizar siempre Output Location 0..=3 en Vertex para evitar desajustes de interfaz
        // SPIR-V (VUID-RuntimeSpirv-OpEntryPoint-08743) con cualquier Fragment Shader emparejado.
        for idx in 0u8..4u8 {
            let pv = e.declare_global_var(ptr, spv::STORAGE_OUTPUT);
            push_inst(
                &mut e.annotations,
                spv::OP_DECORATE,
                &[pv, spv::DEC_LOCATION, idx as u32],
            );
            out_param_vars.insert(idx, pv);
            interface_vars.push(pv);
        }
        for exp in &ir.exports {
            if let ExportTargetIr::Param(idx) = exp.target {
                if !out_param_vars.contains_key(&idx) {
                    let pv = e.declare_global_var(ptr, spv::STORAGE_OUTPUT);
                    push_inst(
                        &mut e.annotations,
                        spv::OP_DECORATE,
                        &[pv, spv::DEC_LOCATION, idx as u32],
                    );
                    out_param_vars.insert(idx, pv);
                    interface_vars.push(pv);
                }
            }
        }
    } else if ir.stage == ShaderStage::Fragment {
        // Fase 22 (ABI v21): declarar Location 0 siempre y Location k para cada
        // ExportTargetIr::Color(k) presente en `ir.exports` o `StoreOutput` (0..=7).
        // Fase 25 (ABI v24): si el PS emite `exp mrtz`, declarar `BuiltIn FragDepth` (`f32`).
        let mut color_mask: u8 = 0x01;
        let mut has_depth_export = false;
        for exp in &ir.exports {
            match exp.target {
                ExportTargetIr::Color(idx) if idx < 8 => {
                    color_mask |= 1u8 << idx;
                }
                ExportTargetIr::Depth => {
                    has_depth_export = true;
                }
                _ => {}
            }
        }
        for inst in &ir.insts {
            if let IrOp::StoreOutput { target, .. } = inst.op {
                match target {
                    ExportTargetIr::Color(idx) if idx < 8 => {
                        color_mask |= 1u8 << idx;
                    }
                    ExportTargetIr::Depth => {
                        has_depth_export = true;
                    }
                    _ => {}
                }
            }
        }
        color_mask &= active_mrt_mask;
        let ptr = e.ptr_out_vec4f32();
        for idx in 0u8..8u8 {
            if (color_mask & (1u8 << idx)) != 0 {
                let cv = e.declare_global_var(ptr, spv::STORAGE_OUTPUT);
                push_inst(
                    &mut e.annotations,
                    spv::OP_DECORATE,
                    &[cv, spv::DEC_LOCATION, u32::from(idx)],
                );
                out_color_vars.insert(idx, cv);
                interface_vars.push(cv);
            }
        }
        if has_depth_export {
            let ptr_z = e.ptr_out_f32();
            let zv = e.declare_global_var(ptr_z, spv::STORAGE_OUTPUT);
            push_inst(
                &mut e.annotations,
                spv::OP_DECORATE,
                &[zv, spv::DEC_BUILT_IN, spv::BUILTIN_FRAG_DEPTH],
            );
            var_out_depth = Some(zv);
            interface_vars.push(zv);
        }
    }

    // Constantes por defecto por si algún export enmascara componentes.
    let c_f32_zero = e.get_const_32(ValueType::F32, 0.0f32.to_bits());
    let c_f32_one = e.get_const_32(ValueType::F32, 1.0f32.to_bits());

    // Pre-materializar todas las constantes usadas en la IR en la sección global.
    let mut spv_ids: Vec<u32> = vec![0; ir.insts.len()];
    for inst in &ir.insts {
        let id = match inst.op {
            IrOp::ConstF32(b) => Some(e.get_const_32(ValueType::F32, b)),
            IrOp::ConstI32(v) => Some(e.get_const_32(ValueType::I32, v as u32)),
            IrOp::ConstU32(v) => Some(e.get_const_32(ValueType::U32, v)),
            IrOp::ConstBool(b) => Some(e.get_const_bool(b)),
            _ => None,
        };
        if let Some(cid) = id {
            spv_ids[inst.id.0 as usize] = cid;
        }
    }

    // 2) OpEntryPoint y OpExecutionMode.
    let exec_model = match ir.stage {
        ShaderStage::Vertex => spv::EXEC_MODEL_VERTEX,
        ShaderStage::Fragment => spv::EXEC_MODEL_FRAGMENT,
        ShaderStage::Compute => spv::EXEC_MODEL_GL_COMPUTE,
    };
    let mut ep_ops = vec![exec_model, main_fn_id];
    ep_ops.extend(encode_string_words("main"));
    ep_ops.extend_from_slice(&interface_vars);
    push_inst(&mut e.entry_points, spv::OP_ENTRY_POINT, &ep_ops);

    match ir.stage {
        ShaderStage::Fragment => {
            push_inst(
                &mut e.exec_modes,
                spv::OP_EXECUTION_MODE,
                &[main_fn_id, spv::EXEC_MODE_ORIGIN_UPPER_LEFT],
            );
            if var_out_depth.is_some() {
                push_inst(
                    &mut e.exec_modes,
                    spv::OP_EXECUTION_MODE,
                    &[main_fn_id, spv::EXEC_MODE_DEPTH_REPLACING],
                );
            }
        }
        ShaderStage::Compute => {
            // Fase 17: emitir el tamaño de workgroup real (acotado a limites Vulkan 1.3).
            let [lx, ly, lz] = ir.workgroup_size;
            push_inst(
                &mut e.exec_modes,
                spv::OP_EXECUTION_MODE,
                &[main_fn_id, spv::EXEC_MODE_LOCAL_SIZE, lx.max(1), ly.max(1), lz.max(1)],
            );
        }
        ShaderStage::Vertex => {}
    }

    // 3) Cuerpo de `main()`.
    let is_cfg = !ir.blocks.is_empty();
    let ptr_fn_u32_id = if is_cfg {
        let pid = e.alloc_id();
        push_inst(
            &mut e.types_consts_vars,
            spv::OP_TYPE_POINTER,
            &[pid, spv::STORAGE_FUNCTION, e.ty_u32],
        );
        Some(pid)
    } else {
        None
    };
    let ptr_fn_bool_id = if is_cfg {
        let pid = e.alloc_id();
        push_inst(
            &mut e.types_consts_vars,
            spv::OP_TYPE_POINTER,
            &[pid, spv::STORAGE_FUNCTION, e.ty_bool],
        );
        Some(pid)
    } else {
        None
    };
    let c_u32_zero = if is_cfg {
        Some(e.get_const_32(ValueType::U32, 0))
    } else {
        None
    };
    let c_u32_one = if is_cfg {
        Some(e.get_const_32(ValueType::U32, 1))
    } else {
        None
    };
    let c_u32_done = if is_cfg {
        Some(e.get_const_32(ValueType::U32, u32::MAX))
    } else {
        None
    };
    let c_u32_max_steps = if is_cfg {
        Some(e.get_const_32(ValueType::U32, 1024))
    } else {
        None
    };
    let c_bool_false = if is_cfg {
        Some(e.get_const_bool(false))
    } else {
        None
    };
    let c_bool_true = if is_cfg {
        Some(e.get_const_bool(true))
    } else {
        None
    };

    let label_id = e.alloc_id();
    push_inst(
        &mut e.functions,
        spv::OP_FUNCTION,
        &[e.ty_void, main_fn_id, 0, e.ty_fn_void],
    );
    push_inst(&mut e.functions, spv::OP_LABEL, &[label_id]);
    let mut current_lbl = label_id;

    let mut cfg_state_var = 0u32;
    let mut cfg_step_var = 0u32;
    let mut cfg_reg_vars: Vec<u32> = Vec::new();
    let mut cfg_loop_hdr = 0u32;
    let mut cfg_loop_cont = 0u32;
    let mut cfg_loop_merge = 0u32;
    let mut cfg_switch_merge = 0u32;
    let mut cfg_case_labels: Vec<u32> = Vec::new();
    let mut cfg_default_lbl = 0u32;

    if is_cfg {
        let p_u32 = ptr_fn_u32_id.unwrap();
        let p_bool = ptr_fn_bool_id.unwrap();
        let z_u32 = c_u32_zero.unwrap();
        let b_false = c_bool_false.unwrap();
        let b_true = c_bool_true.unwrap();

        cfg_state_var = e.alloc_id();
        push_inst(
            &mut e.functions,
            spv::OP_VARIABLE,
            &[p_u32, cfg_state_var, spv::STORAGE_FUNCTION],
        );
        cfg_step_var = e.alloc_id();
        push_inst(
            &mut e.functions,
            spv::OP_VARIABLE,
            &[p_u32, cfg_step_var, spv::STORAGE_FUNCTION],
        );
        cfg_reg_vars.reserve(ir.used_regs.len());
        for slot in &ir.used_regs {
            let vid = e.alloc_id();
            let p_ty = if slot.ty == ValueType::Bool { p_bool } else { p_u32 };
            push_inst(
                &mut e.functions,
                spv::OP_VARIABLE,
                &[p_ty, vid, spv::STORAGE_FUNCTION],
            );
            cfg_reg_vars.push(vid);
        }

        // Inicialización determinista de variables Function (sin reads indefinidos).
        push_inst(&mut e.functions, spv::OP_STORE, &[cfg_state_var, z_u32]);
        push_inst(&mut e.functions, spv::OP_STORE, &[cfg_step_var, z_u32]);
        for (idx, slot) in ir.used_regs.iter().enumerate() {
            let init = if slot.ty == ValueType::Bool {
                if slot.kind == crate::ir::RegKind::Exec {
                    b_true
                } else {
                    b_false
                }
            } else {
                z_u32
            };
            push_inst(&mut e.functions, spv::OP_STORE, &[cfg_reg_vars[idx], init]);
        }

        // En modo CFG inicializar outputs a (0,0,0,1) para que cualquier rama temprana tenga valor válido.
        if ir.stage == ShaderStage::Vertex {
            if let Some(pos_var) = var_out_pos {
                let vec_id = e.alloc_id();
                push_inst(
                    &mut e.functions,
                    spv::OP_COMPOSITE_CONSTRUCT,
                    &[e.ty_vec4f32, vec_id, c_f32_zero, c_f32_zero, c_f32_zero, c_f32_one],
                );
                push_inst(&mut e.functions, spv::OP_STORE, &[pos_var, vec_id]);
            }
            for &pv in out_param_vars.values() {
                let vec_id = e.alloc_id();
                push_inst(
                    &mut e.functions,
                    spv::OP_COMPOSITE_CONSTRUCT,
                    &[e.ty_vec4f32, vec_id, c_f32_zero, c_f32_zero, c_f32_zero, c_f32_one],
                );
                push_inst(&mut e.functions, spv::OP_STORE, &[pv, vec_id]);
            }
        } else if ir.stage == ShaderStage::Fragment {
            for &col_var in out_color_vars.values() {
                let vec_id = e.alloc_id();
                push_inst(
                    &mut e.functions,
                    spv::OP_COMPOSITE_CONSTRUCT,
                    &[e.ty_vec4f32, vec_id, c_f32_zero, c_f32_zero, c_f32_zero, c_f32_one],
                );
                push_inst(&mut e.functions, spv::OP_STORE, &[col_var, vec_id]);
            }
            if let Some(depth_var) = var_out_depth {
                push_inst(&mut e.functions, spv::OP_STORE, &[depth_var, c_f32_zero]);
            }
        }

        cfg_loop_hdr = e.alloc_id();
        let cfg_loop_body = e.alloc_id();
        cfg_loop_cont = e.alloc_id();
        cfg_loop_merge = e.alloc_id();
        cfg_switch_merge = e.alloc_id();
        cfg_default_lbl = e.alloc_id();
        cfg_case_labels = (0..ir.blocks.len()).map(|_| e.alloc_id()).collect();

        push_inst(&mut e.functions, spv::OP_BRANCH, &[cfg_loop_hdr]);
        push_inst(&mut e.functions, spv::OP_LABEL, &[cfg_loop_hdr]);
        let cur_step = e.alloc_id();
        push_inst(
            &mut e.functions,
            spv::OP_LOAD,
            &[e.ty_u32, cur_step, cfg_step_var],
        );
        let done_step = e.alloc_id();
        push_inst(
            &mut e.functions,
            spv::OP_U_GREATER_THAN_EQUAL,
            &[e.ty_bool, done_step, cur_step, c_u32_max_steps.unwrap()],
        );
        push_inst(
            &mut e.functions,
            spv::OP_LOOP_MERGE,
            &[cfg_loop_merge, cfg_loop_cont, 0],
        );
        push_inst(
            &mut e.functions,
            spv::OP_BRANCH_CONDITIONAL,
            &[done_step, cfg_loop_merge, cfg_loop_body],
        );

        push_inst(&mut e.functions, spv::OP_LABEL, &[cfg_loop_body]);
        let cur_state = e.alloc_id();
        push_inst(
            &mut e.functions,
            spv::OP_LOAD,
            &[e.ty_u32, cur_state, cfg_state_var],
        );
        push_inst(
            &mut e.functions,
            spv::OP_SELECTION_MERGE,
            &[cfg_switch_merge, 0],
        );
        let mut sw_ops = Vec::with_capacity(2 + ir.blocks.len() * 2);
        sw_ops.push(cur_state);
        sw_ops.push(cfg_default_lbl);
        for (b_idx, &clbl) in cfg_case_labels.iter().enumerate() {
            sw_ops.push(b_idx as u32);
            sw_ops.push(clbl);
        }
        push_inst(&mut e.functions, spv::OP_SWITCH, &sw_ops);
    }

    // Cargas únicas de variables compuestas de entrada (param0, Global/Local/Workgroup IDs).
    let mut loaded_frag_vecs: HashMap<u8, u32> = HashMap::new();
    let mut loaded_gid_vec: Option<u32> = None;
    let mut loaded_lid_vec: Option<u32> = None;
    let mut loaded_wgid_vec: Option<u32> = None;

    let num_passes = if is_cfg { ir.blocks.len() } else { 1 };
    for pass_idx in 0..num_passes {
        let inst_slice = if is_cfg {
            loaded_frag_vecs.clear();
            loaded_gid_vec = None;
            loaded_lid_vec = None;
            loaded_wgid_vec = None;
            let blk = ir.blocks[pass_idx];
            current_lbl = cfg_case_labels[pass_idx];
            push_inst(&mut e.functions, spv::OP_LABEL, &[current_lbl]);
            &ir.insts[blk.start..blk.end]
        } else {
            &ir.insts[..]
        };

    for inst in inst_slice {
        if spv_ids[inst.id.0 as usize] != 0 {
            continue;
        }

        // Fase 16: operaciones UAV con efecto lateral (`OpImageWrite` / `OpStore`) que no
        // producen valor SSA; se emiten antes de reservar `res_id`.
        match inst.op {
            IrOp::StoreImage2D { slot, x, y, r, g, b, a, pred } => {
                let (Some(uv), Some(simg_ty), Some(ptr_simg_elem), Some(vec2u_ty)) = (
                    var_storage_image,
                    ty_storage_image_id,
                    ptr_storage_image_elem_id,
                    ty_vec2u32_id,
                ) else {
                    return Err("missing storage image declaration");
                };
                let merge_lbl = if let Some(pred_val) = pred {
                    let then_lbl = e.alloc_id();
                    let merge_lbl = e.alloc_id();
                    push_inst(&mut e.functions, spv::OP_SELECTION_MERGE, &[merge_lbl, 0]);
                    push_inst(
                        &mut e.functions,
                        spv::OP_BRANCH_CONDITIONAL,
                        &[spv_ids[pred_val.0 as usize], then_lbl, merge_lbl],
                    );
                    push_inst(&mut e.functions, spv::OP_LABEL, &[then_lbl]);
                    Some(merge_lbl)
                } else {
                    None
                };
                let slot_idx_id = e.get_const_32(
                    ValueType::U32,
                    (slot as usize).min(crate::ir::MAX_UAV_IMAGES - 1) as u32,
                );
                let elem_ptr = e.alloc_id();
                push_inst(
                    &mut e.functions,
                    spv::OP_ACCESS_CHAIN,
                    &[ptr_simg_elem, elem_ptr, uv, slot_idx_id],
                );
                let img_val = e.alloc_id();
                push_inst(&mut e.functions, spv::OP_LOAD, &[simg_ty, img_val, elem_ptr]);
                let coord_id = e.alloc_id();
                push_inst(
                    &mut e.functions,
                    spv::OP_COMPOSITE_CONSTRUCT,
                    &[vec2u_ty, coord_id, spv_ids[x.0 as usize], spv_ids[y.0 as usize]],
                );
                let texel_id = e.alloc_id();
                push_inst(
                    &mut e.functions,
                    spv::OP_COMPOSITE_CONSTRUCT,
                    &[
                        e.ty_vec4f32,
                        texel_id,
                        spv_ids[r.0 as usize],
                        spv_ids[g.0 as usize],
                        spv_ids[b.0 as usize],
                        spv_ids[a.0 as usize],
                    ],
                );
                push_inst(
                    &mut e.functions,
                    spv::OP_IMAGE_WRITE,
                    &[img_val, coord_id, texel_id],
                );
                if let Some(merge_lbl) = merge_lbl {
                    push_inst(&mut e.functions, spv::OP_BRANCH, &[merge_lbl]);
                    push_inst(&mut e.functions, spv::OP_LABEL, &[merge_lbl]);
                    current_lbl = merge_lbl;
                }
                continue;
            }
            IrOp::StoreImage3D { slot, x, y, z, r, g, b, a, pred } => {
                let (Some(uv3), Some(simg3d_ty), Some(ptr_simg3d_elem)) = (
                    var_storage_image_3d,
                    ty_storage_image_3d_id,
                    ptr_storage_image_3d_elem_id,
                ) else {
                    return Err("missing storage image 3D declaration");
                };
                let vec3u_ty = e.ty_vec3u32;
                let merge_lbl = if let Some(pred_val) = pred {
                    let then_lbl = e.alloc_id();
                    let merge_lbl = e.alloc_id();
                    push_inst(&mut e.functions, spv::OP_SELECTION_MERGE, &[merge_lbl, 0]);
                    push_inst(
                        &mut e.functions,
                        spv::OP_BRANCH_CONDITIONAL,
                        &[spv_ids[pred_val.0 as usize], then_lbl, merge_lbl],
                    );
                    push_inst(&mut e.functions, spv::OP_LABEL, &[then_lbl]);
                    Some(merge_lbl)
                } else {
                    None
                };
                let slot_idx_id = e.get_const_32(
                    ValueType::U32,
                    (slot as usize).min(crate::ir::MAX_UAV_3D_IMAGES - 1) as u32,
                );
                let elem_ptr = e.alloc_id();
                push_inst(
                    &mut e.functions,
                    spv::OP_ACCESS_CHAIN,
                    &[ptr_simg3d_elem, elem_ptr, uv3, slot_idx_id],
                );
                let img_val = e.alloc_id();
                push_inst(&mut e.functions, spv::OP_LOAD, &[simg3d_ty, img_val, elem_ptr]);
                let coord_id = e.alloc_id();
                push_inst(
                    &mut e.functions,
                    spv::OP_COMPOSITE_CONSTRUCT,
                    &[
                        vec3u_ty,
                        coord_id,
                        spv_ids[x.0 as usize],
                        spv_ids[y.0 as usize],
                        spv_ids[z.0 as usize],
                    ],
                );
                let texel_id = e.alloc_id();
                push_inst(
                    &mut e.functions,
                    spv::OP_COMPOSITE_CONSTRUCT,
                    &[
                        e.ty_vec4f32,
                        texel_id,
                        spv_ids[r.0 as usize],
                        spv_ids[g.0 as usize],
                        spv_ids[b.0 as usize],
                        spv_ids[a.0 as usize],
                    ],
                );
                push_inst(
                    &mut e.functions,
                    spv::OP_IMAGE_WRITE,
                    &[img_val, coord_id, texel_id],
                );
                if let Some(merge_lbl) = merge_lbl {
                    push_inst(&mut e.functions, spv::OP_BRANCH, &[merge_lbl]);
                    push_inst(&mut e.functions, spv::OP_LABEL, &[merge_lbl]);
                    current_lbl = merge_lbl;
                }
                continue;
            }
            IrOp::StoreSsboU32 { index, value, pred } => {
                let (Some(sv), Some(ptr_u32), Some(z_u32)) =
                    (var_ssbo, ptr_ssbo_u32_id, ssbo_u32_zero)
                else {
                    return Err("missing RW SSBO declaration");
                };
                let merge_lbl = if let Some(pred_val) = pred {
                    let then_lbl = e.alloc_id();
                    let merge_lbl = e.alloc_id();
                    push_inst(&mut e.functions, spv::OP_SELECTION_MERGE, &[merge_lbl, 0]);
                    push_inst(
                        &mut e.functions,
                        spv::OP_BRANCH_CONDITIONAL,
                        &[spv_ids[pred_val.0 as usize], then_lbl, merge_lbl],
                    );
                    push_inst(&mut e.functions, spv::OP_LABEL, &[then_lbl]);
                    Some(merge_lbl)
                } else {
                    None
                };
                let mask_id = e.get_const_32(ValueType::U32, 0xFFF);
                let safe_idx = e.alloc_id();
                push_inst(
                    &mut e.functions,
                    spv::OP_BITWISE_AND,
                    &[e.ty_u32, safe_idx, spv_ids[index.0 as usize], mask_id],
                );
                let elem_ptr = e.alloc_id();
                push_inst(
                    &mut e.functions,
                    spv::OP_ACCESS_CHAIN,
                    &[ptr_u32, elem_ptr, sv, z_u32, safe_idx],
                );
                push_inst(
                    &mut e.functions,
                    spv::OP_STORE,
                    &[elem_ptr, spv_ids[value.0 as usize]],
                );
                if let Some(merge_lbl) = merge_lbl {
                    push_inst(&mut e.functions, spv::OP_BRANCH, &[merge_lbl]);
                    push_inst(&mut e.functions, spv::OP_LABEL, &[merge_lbl]);
                    current_lbl = merge_lbl;
                }
                continue;
            }
            IrOp::StoreSsboSlotU32 {
                slot,
                index,
                value,
                pred,
            } => {
                let (Some(slots_v), Some(ptr_st), Some(ptr_u32), Some(z_u32)) = (
                    var_ssbo_slots,
                    ptr_ssbo_struct_id,
                    ptr_ssbo_u32_id,
                    ssbo_u32_zero,
                ) else {
                    return Err("missing binding 7 SSBO slots declaration");
                };
                let slot_c = e.get_const_32(ValueType::U32, (slot as u32).min((MAX_SSBO_SLOTS - 1) as u32));
                let st_ptr = e.alloc_id();
                push_inst(
                    &mut e.functions,
                    spv::OP_ACCESS_CHAIN,
                    &[ptr_st, st_ptr, slots_v, slot_c],
                );
                let arr_len = e.alloc_id();
                push_inst(
                    &mut e.functions,
                    spv::OP_ARRAY_LENGTH,
                    &[e.ty_u32, arr_len, st_ptr, 0],
                );
                let in_bounds = e.alloc_id();
                push_inst(
                    &mut e.functions,
                    spv::OP_U_LESS_THAN,
                    &[e.ty_bool, in_bounds, spv_ids[index.0 as usize], arr_len],
                );
                let cond_id = if let Some(pred_val) = pred {
                    let both = e.alloc_id();
                    push_inst(
                        &mut e.functions,
                        spv::OP_LOGICAL_AND,
                        &[e.ty_bool, both, spv_ids[pred_val.0 as usize], in_bounds],
                    );
                    both
                } else {
                    in_bounds
                };
                let then_lbl = e.alloc_id();
                let merge_lbl = e.alloc_id();
                push_inst(&mut e.functions, spv::OP_SELECTION_MERGE, &[merge_lbl, 0]);
                push_inst(
                    &mut e.functions,
                    spv::OP_BRANCH_CONDITIONAL,
                    &[cond_id, then_lbl, merge_lbl],
                );
                push_inst(&mut e.functions, spv::OP_LABEL, &[then_lbl]);
                let elem_ptr = e.alloc_id();
                push_inst(
                    &mut e.functions,
                    spv::OP_ACCESS_CHAIN,
                    &[ptr_u32, elem_ptr, st_ptr, z_u32, spv_ids[index.0 as usize]],
                );
                push_inst(
                    &mut e.functions,
                    spv::OP_STORE,
                    &[elem_ptr, spv_ids[value.0 as usize]],
                );
                push_inst(&mut e.functions, spv::OP_BRANCH, &[merge_lbl]);
                push_inst(&mut e.functions, spv::OP_LABEL, &[merge_lbl]);
                current_lbl = merge_lbl;
                continue;
            }
            IrOp::SsboSlotAtomicU32 {
                slot,
                op,
                index,
                value,
                cmp,
                pred,
            } => {
                let (Some(slots_v), Some(ptr_st), Some(ptr_u32), Some(z_u32)) = (
                    var_ssbo_slots,
                    ptr_ssbo_struct_id,
                    ptr_ssbo_u32_id,
                    ssbo_u32_zero,
                ) else {
                    return Err("missing binding 7 SSBO slots declaration");
                };
                let res_id = e.alloc_id();
                spv_ids[inst.id.0 as usize] = res_id;
                let slot_c = e.get_const_32(ValueType::U32, (slot as u32).min((MAX_SSBO_SLOTS - 1) as u32));
                let st_ptr = e.alloc_id();
                push_inst(
                    &mut e.functions,
                    spv::OP_ACCESS_CHAIN,
                    &[ptr_st, st_ptr, slots_v, slot_c],
                );
                let arr_len = e.alloc_id();
                push_inst(
                    &mut e.functions,
                    spv::OP_ARRAY_LENGTH,
                    &[e.ty_u32, arr_len, st_ptr, 0],
                );
                let in_bounds = e.alloc_id();
                push_inst(
                    &mut e.functions,
                    spv::OP_U_LESS_THAN,
                    &[e.ty_bool, in_bounds, spv_ids[index.0 as usize], arr_len],
                );
                let cond_id = if let Some(pred_val) = pred {
                    let both = e.alloc_id();
                    push_inst(
                        &mut e.functions,
                        spv::OP_LOGICAL_AND,
                        &[e.ty_bool, both, spv_ids[pred_val.0 as usize], in_bounds],
                    );
                    both
                } else {
                    in_bounds
                };
                let scope_id = e.get_const_32(ValueType::U32, spv::SCOPE_DEVICE);
                let sem_id = e.get_const_32(ValueType::U32, spv::SEMANTICS_RELAXED);
                let pre_lbl = current_lbl;
                let then_lbl = e.alloc_id();
                let merge_lbl = e.alloc_id();
                push_inst(&mut e.functions, spv::OP_SELECTION_MERGE, &[merge_lbl, 0]);
                push_inst(
                    &mut e.functions,
                    spv::OP_BRANCH_CONDITIONAL,
                    &[cond_id, then_lbl, merge_lbl],
                );
                push_inst(&mut e.functions, spv::OP_LABEL, &[then_lbl]);
                let elem_ptr = e.alloc_id();
                push_inst(
                    &mut e.functions,
                    spv::OP_ACCESS_CHAIN,
                    &[ptr_u32, elem_ptr, st_ptr, z_u32, spv_ids[index.0 as usize]],
                );
                let old_id = e.alloc_id();
                let val_id = spv_ids[value.0 as usize];
                match op {
                    SsboAtomicOp::Swap => push_inst(
                        &mut e.functions,
                        spv::OP_ATOMIC_EXCHANGE,
                        &[e.ty_u32, old_id, elem_ptr, scope_id, sem_id, val_id],
                    ),
                    SsboAtomicOp::CmpSwap => {
                        let cmp_id = cmp.map(|c| spv_ids[c.0 as usize]).unwrap_or(z_u32);
                        push_inst(
                            &mut e.functions,
                            spv::OP_ATOMIC_COMPARE_EXCHANGE,
                            &[e.ty_u32, old_id, elem_ptr, scope_id, sem_id, sem_id, val_id, cmp_id],
                        );
                    }
                    SsboAtomicOp::Add => push_inst(
                        &mut e.functions,
                        spv::OP_ATOMIC_I_ADD,
                        &[e.ty_u32, old_id, elem_ptr, scope_id, sem_id, val_id],
                    ),
                    SsboAtomicOp::Sub => push_inst(
                        &mut e.functions,
                        spv::OP_ATOMIC_I_SUB,
                        &[e.ty_u32, old_id, elem_ptr, scope_id, sem_id, val_id],
                    ),
                    SsboAtomicOp::SMin => push_inst(
                        &mut e.functions,
                        spv::OP_ATOMIC_S_MIN,
                        &[e.ty_u32, old_id, elem_ptr, scope_id, sem_id, val_id],
                    ),
                    SsboAtomicOp::UMin => push_inst(
                        &mut e.functions,
                        spv::OP_ATOMIC_U_MIN,
                        &[e.ty_u32, old_id, elem_ptr, scope_id, sem_id, val_id],
                    ),
                    SsboAtomicOp::SMax => push_inst(
                        &mut e.functions,
                        spv::OP_ATOMIC_S_MAX,
                        &[e.ty_u32, old_id, elem_ptr, scope_id, sem_id, val_id],
                    ),
                    SsboAtomicOp::UMax => push_inst(
                        &mut e.functions,
                        spv::OP_ATOMIC_U_MAX,
                        &[e.ty_u32, old_id, elem_ptr, scope_id, sem_id, val_id],
                    ),
                    SsboAtomicOp::And => push_inst(
                        &mut e.functions,
                        spv::OP_ATOMIC_AND,
                        &[e.ty_u32, old_id, elem_ptr, scope_id, sem_id, val_id],
                    ),
                    SsboAtomicOp::Or => push_inst(
                        &mut e.functions,
                        spv::OP_ATOMIC_OR,
                        &[e.ty_u32, old_id, elem_ptr, scope_id, sem_id, val_id],
                    ),
                    SsboAtomicOp::Xor => push_inst(
                        &mut e.functions,
                        spv::OP_ATOMIC_XOR,
                        &[e.ty_u32, old_id, elem_ptr, scope_id, sem_id, val_id],
                    ),
                    SsboAtomicOp::Inc | SsboAtomicOp::Dec => {
                        // RDNA2 BUFFER_ATOMIC_INC/DEC envuelve respecto al limite `val_id`:
                        // Inc: (cur >= val) ? 0 : cur + 1; Dec: (cur == 0 || cur > val) ? val : cur - 1.
                        // Bucle CAS acotado a 64 iteraciones para evitar contencion infinita en GPU.
                        let init_cur = e.alloc_id();
                        push_inst(
                            &mut e.functions,
                            spv::OP_ATOMIC_LOAD,
                            &[e.ty_u32, init_cur, elem_ptr, scope_id, sem_id],
                        );
                        let c1_u32 = e.get_const_32(ValueType::U32, 1);
                        let c64_u32 = e.get_const_32(ValueType::U32, 64);
                        let loop_hdr = e.alloc_id();
                        let loop_body = e.alloc_id();
                        let loop_cont = e.alloc_id();
                        let loop_exit = e.alloc_id();
                        push_inst(&mut e.functions, spv::OP_BRANCH, &[loop_hdr]);
                        push_inst(&mut e.functions, spv::OP_LABEL, &[loop_hdr]);
                        let cur_phi = e.alloc_id();
                        let iter_phi = e.alloc_id();
                        let next_cur_id = e.alloc_id();
                        let next_iter_id = e.alloc_id();
                        push_inst(
                            &mut e.functions,
                            spv::OP_PHI,
                            &[e.ty_u32, cur_phi, init_cur, then_lbl, next_cur_id, loop_cont],
                        );
                        push_inst(
                            &mut e.functions,
                            spv::OP_PHI,
                            &[e.ty_u32, iter_phi, z_u32, then_lbl, next_iter_id, loop_cont],
                        );
                        push_inst(
                            &mut e.functions,
                            spv::OP_LOOP_MERGE,
                            &[loop_exit, loop_cont, 0],
                        );
                        push_inst(&mut e.functions, spv::OP_BRANCH, &[loop_body]);
                        push_inst(&mut e.functions, spv::OP_LABEL, &[loop_body]);
                        let desired_id = if matches!(op, SsboAtomicOp::Inc) {
                            let ge_id = e.alloc_id();
                            push_inst(
                                &mut e.functions,
                                spv::OP_U_GREATER_THAN_EQUAL,
                                &[e.ty_bool, ge_id, cur_phi, val_id],
                            );
                            let inc_id = e.alloc_id();
                            push_inst(&mut e.functions, spv::OP_I_ADD, &[e.ty_u32, inc_id, cur_phi, c1_u32]);
                            let sel_id = e.alloc_id();
                            push_inst(
                                &mut e.functions,
                                spv::OP_SELECT,
                                &[e.ty_u32, sel_id, ge_id, z_u32, inc_id],
                            );
                            sel_id
                        } else {
                            let eq0_id = e.alloc_id();
                            push_inst(&mut e.functions, spv::OP_I_EQUAL, &[e.ty_bool, eq0_id, cur_phi, z_u32]);
                            let gt_id = e.alloc_id();
                            push_inst(
                                &mut e.functions,
                                spv::OP_U_GREATER_THAN,
                                &[e.ty_bool, gt_id, cur_phi, val_id],
                            );
                            let wrap_id = e.alloc_id();
                            push_inst(
                                &mut e.functions,
                                spv::OP_LOGICAL_OR,
                                &[e.ty_bool, wrap_id, eq0_id, gt_id],
                            );
                            let dec_id = e.alloc_id();
                            push_inst(&mut e.functions, spv::OP_I_SUB, &[e.ty_u32, dec_id, cur_phi, c1_u32]);
                            let sel_id = e.alloc_id();
                            push_inst(
                                &mut e.functions,
                                spv::OP_SELECT,
                                &[e.ty_u32, sel_id, wrap_id, val_id, dec_id],
                            );
                            sel_id
                        };
                        push_inst(
                            &mut e.functions,
                            spv::OP_ATOMIC_COMPARE_EXCHANGE,
                            &[e.ty_u32, next_cur_id, elem_ptr, scope_id, sem_id, sem_id, desired_id, cur_phi],
                        );
                        push_inst(&mut e.functions, spv::OP_I_ADD, &[e.ty_u32, next_iter_id, iter_phi, c1_u32]);
                        let ok_cas = e.alloc_id();
                        push_inst(
                            &mut e.functions,
                            spv::OP_I_EQUAL,
                            &[e.ty_bool, ok_cas, next_cur_id, cur_phi],
                        );
                        let limit_hit = e.alloc_id();
                        push_inst(
                            &mut e.functions,
                            spv::OP_U_GREATER_THAN_EQUAL,
                            &[e.ty_bool, limit_hit, next_iter_id, c64_u32],
                        );
                        let done_loop = e.alloc_id();
                        push_inst(
                            &mut e.functions,
                            spv::OP_LOGICAL_OR,
                            &[e.ty_bool, done_loop, ok_cas, limit_hit],
                        );
                        push_inst(
                            &mut e.functions,
                            spv::OP_BRANCH_CONDITIONAL,
                            &[done_loop, loop_exit, loop_cont],
                        );
                        push_inst(&mut e.functions, spv::OP_LABEL, &[loop_cont]);
                        push_inst(&mut e.functions, spv::OP_BRANCH, &[loop_hdr]);
                        push_inst(&mut e.functions, spv::OP_LABEL, &[loop_exit]);
                        push_inst(&mut e.functions, spv::OP_BRANCH, &[merge_lbl]);
                        push_inst(&mut e.functions, spv::OP_LABEL, &[merge_lbl]);
                        push_inst(
                            &mut e.functions,
                            spv::OP_PHI,
                            &[e.ty_u32, res_id, next_cur_id, loop_exit, z_u32, pre_lbl],
                        );
                        current_lbl = merge_lbl;
                        continue;
                    }
                }
                push_inst(&mut e.functions, spv::OP_BRANCH, &[merge_lbl]);
                push_inst(&mut e.functions, spv::OP_LABEL, &[merge_lbl]);
                push_inst(
                    &mut e.functions,
                    spv::OP_PHI,
                    &[e.ty_u32, res_id, old_id, then_lbl, z_u32, pre_lbl],
                );
                current_lbl = merge_lbl;
                continue;
            }
            IrOp::SsboAtomicAddU32 { index, value, pred } => {
                let (Some(sv), Some(ptr_u32), Some(z_u32)) =
                    (var_ssbo, ptr_ssbo_u32_id, ssbo_u32_zero)
                else {
                    return Err("missing RW SSBO declaration");
                };
                let res_id = e.alloc_id();
                spv_ids[inst.id.0 as usize] = res_id;
                let mask_id = e.get_const_32(ValueType::U32, 0xFFF);
                let scope_id = e.get_const_32(ValueType::U32, spv::SCOPE_DEVICE);
                let sem_id = e.get_const_32(ValueType::U32, spv::SEMANTICS_RELAXED);
                let emit_atomic = |e: &mut SpirvEmitter, out_id: u32| {
                    let safe_idx = e.alloc_id();
                    push_inst(
                        &mut e.functions,
                        spv::OP_BITWISE_AND,
                        &[e.ty_u32, safe_idx, spv_ids[index.0 as usize], mask_id],
                    );
                    let elem_ptr = e.alloc_id();
                    push_inst(
                        &mut e.functions,
                        spv::OP_ACCESS_CHAIN,
                        &[ptr_u32, elem_ptr, sv, z_u32, safe_idx],
                    );
                    push_inst(
                        &mut e.functions,
                        spv::OP_ATOMIC_I_ADD,
                        &[e.ty_u32, out_id, elem_ptr, scope_id, sem_id, spv_ids[value.0 as usize]],
                    );
                };
                if let Some(pred_val) = pred {
                    let pre_lbl = current_lbl;
                    let then_lbl = e.alloc_id();
                    let merge_lbl = e.alloc_id();
                    push_inst(&mut e.functions, spv::OP_SELECTION_MERGE, &[merge_lbl, 0]);
                    push_inst(
                        &mut e.functions,
                        spv::OP_BRANCH_CONDITIONAL,
                        &[spv_ids[pred_val.0 as usize], then_lbl, merge_lbl],
                    );
                    push_inst(&mut e.functions, spv::OP_LABEL, &[then_lbl]);
                    let old_id = e.alloc_id();
                    emit_atomic(&mut e, old_id);
                    push_inst(&mut e.functions, spv::OP_BRANCH, &[merge_lbl]);
                    push_inst(&mut e.functions, spv::OP_LABEL, &[merge_lbl]);
                    push_inst(
                        &mut e.functions,
                        spv::OP_PHI,
                        &[e.ty_u32, res_id, old_id, then_lbl, z_u32, pre_lbl],
                    );
                    current_lbl = merge_lbl;
                } else {
                    emit_atomic(&mut e, res_id);
                }
                continue;
            }
            IrOp::GdsAtomicAddU32 { offset_bytes, value, pred } => {
                let (Some(gv), Some(ptr_u32), Some(z_u32)) =
                    (var_gds_ssbo, ptr_ssbo_u32_id, ssbo_u32_zero)
                else {
                    return Err("missing GDS SSBO declaration");
                };
                let res_id = e.alloc_id();
                spv_ids[inst.id.0 as usize] = res_id;
                let shift2 = e.get_const_32(ValueType::U32, 2);
                let mask_id = e.get_const_32(ValueType::U32, 0x3FFF);
                let scope_id = e.get_const_32(ValueType::U32, spv::SCOPE_DEVICE);
                let sem_id = e.get_const_32(ValueType::U32, spv::SEMANTICS_RELAXED);
                let emit_atomic = |e: &mut SpirvEmitter, out_id: u32| {
                    let dw_idx = e.alloc_id();
                    push_inst(
                        &mut e.functions,
                        spv::OP_SHIFT_RIGHT_LOGICAL,
                        &[e.ty_u32, dw_idx, spv_ids[offset_bytes.0 as usize], shift2],
                    );
                    let safe_idx = e.alloc_id();
                    push_inst(
                        &mut e.functions,
                        spv::OP_BITWISE_AND,
                        &[e.ty_u32, safe_idx, dw_idx, mask_id],
                    );
                    let elem_ptr = e.alloc_id();
                    push_inst(
                        &mut e.functions,
                        spv::OP_ACCESS_CHAIN,
                        &[ptr_u32, elem_ptr, gv, z_u32, safe_idx],
                    );
                    push_inst(
                        &mut e.functions,
                        spv::OP_ATOMIC_I_ADD,
                        &[e.ty_u32, out_id, elem_ptr, scope_id, sem_id, spv_ids[value.0 as usize]],
                    );
                };
                if let Some(pred_val) = pred {
                    let pre_lbl = current_lbl;
                    let then_lbl = e.alloc_id();
                    let merge_lbl = e.alloc_id();
                    push_inst(&mut e.functions, spv::OP_SELECTION_MERGE, &[merge_lbl, 0]);
                    push_inst(
                        &mut e.functions,
                        spv::OP_BRANCH_CONDITIONAL,
                        &[spv_ids[pred_val.0 as usize], then_lbl, merge_lbl],
                    );
                    push_inst(&mut e.functions, spv::OP_LABEL, &[then_lbl]);
                    let old_id = e.alloc_id();
                    emit_atomic(&mut e, old_id);
                    push_inst(&mut e.functions, spv::OP_BRANCH, &[merge_lbl]);
                    push_inst(&mut e.functions, spv::OP_LABEL, &[merge_lbl]);
                    push_inst(
                        &mut e.functions,
                        spv::OP_PHI,
                        &[e.ty_u32, res_id, old_id, then_lbl, z_u32, pre_lbl],
                    );
                    current_lbl = merge_lbl;
                } else {
                    emit_atomic(&mut e, res_id);
                }
                continue;
            }
            IrOp::LdsWriteU32 { offset_bytes, value, pred } => {
                let (Some(lv), Some(ptr_u32)) = (var_lds, ptr_lds_u32_id) else {
                    return Err("missing LDS Workgroup declaration");
                };
                let merge_lbl = if let Some(pred_val) = pred {
                    let then_lbl = e.alloc_id();
                    let merge_lbl = e.alloc_id();
                    push_inst(&mut e.functions, spv::OP_SELECTION_MERGE, &[merge_lbl, 0]);
                    push_inst(
                        &mut e.functions,
                        spv::OP_BRANCH_CONDITIONAL,
                        &[spv_ids[pred_val.0 as usize], then_lbl, merge_lbl],
                    );
                    push_inst(&mut e.functions, spv::OP_LABEL, &[then_lbl]);
                    Some(merge_lbl)
                } else {
                    None
                };
                let shift2 = e.get_const_32(ValueType::U32, 2);
                let mask_id = e.get_const_32(ValueType::U32, 0xFFF);
                let dw_idx = e.alloc_id();
                push_inst(
                    &mut e.functions,
                    spv::OP_SHIFT_RIGHT_LOGICAL,
                    &[e.ty_u32, dw_idx, spv_ids[offset_bytes.0 as usize], shift2],
                );
                let safe_idx = e.alloc_id();
                push_inst(
                    &mut e.functions,
                    spv::OP_BITWISE_AND,
                    &[e.ty_u32, safe_idx, dw_idx, mask_id],
                );
                let elem_ptr = e.alloc_id();
                push_inst(
                    &mut e.functions,
                    spv::OP_ACCESS_CHAIN,
                    &[ptr_u32, elem_ptr, lv, safe_idx],
                );
                push_inst(
                    &mut e.functions,
                    spv::OP_STORE,
                    &[elem_ptr, spv_ids[value.0 as usize]],
                );
                if let Some(merge_lbl) = merge_lbl {
                    push_inst(&mut e.functions, spv::OP_BRANCH, &[merge_lbl]);
                    push_inst(&mut e.functions, spv::OP_LABEL, &[merge_lbl]);
                    current_lbl = merge_lbl;
                }
                continue;
            }
            IrOp::LdsAtomicAddU32 { offset_bytes, value, pred } => {
                let (Some(lv), Some(ptr_u32)) = (var_lds, ptr_lds_u32_id) else {
                    return Err("missing LDS Workgroup declaration");
                };
                let res_id = e.alloc_id();
                spv_ids[inst.id.0 as usize] = res_id;
                let shift2 = e.get_const_32(ValueType::U32, 2);
                let mask_id = e.get_const_32(ValueType::U32, 0xFFF);
                let z_u32 = e.get_const_32(ValueType::U32, 0);
                let scope_id = e.get_const_32(ValueType::U32, spv::SCOPE_WORKGROUP);
                let sem_id = e.get_const_32(ValueType::U32, spv::SEMANTICS_RELAXED);
                let emit_atomic = |e: &mut SpirvEmitter, out_id: u32| {
                    let dw_idx = e.alloc_id();
                    push_inst(
                        &mut e.functions,
                        spv::OP_SHIFT_RIGHT_LOGICAL,
                        &[e.ty_u32, dw_idx, spv_ids[offset_bytes.0 as usize], shift2],
                    );
                    let safe_idx = e.alloc_id();
                    push_inst(
                        &mut e.functions,
                        spv::OP_BITWISE_AND,
                        &[e.ty_u32, safe_idx, dw_idx, mask_id],
                    );
                    let elem_ptr = e.alloc_id();
                    push_inst(
                        &mut e.functions,
                        spv::OP_ACCESS_CHAIN,
                        &[ptr_u32, elem_ptr, lv, safe_idx],
                    );
                    push_inst(
                        &mut e.functions,
                        spv::OP_ATOMIC_I_ADD,
                        &[e.ty_u32, out_id, elem_ptr, scope_id, sem_id, spv_ids[value.0 as usize]],
                    );
                };
                if let Some(pred_val) = pred {
                    let pre_lbl = current_lbl;
                    let then_lbl = e.alloc_id();
                    let merge_lbl = e.alloc_id();
                    push_inst(&mut e.functions, spv::OP_SELECTION_MERGE, &[merge_lbl, 0]);
                    push_inst(
                        &mut e.functions,
                        spv::OP_BRANCH_CONDITIONAL,
                        &[spv_ids[pred_val.0 as usize], then_lbl, merge_lbl],
                    );
                    push_inst(&mut e.functions, spv::OP_LABEL, &[then_lbl]);
                    let old_id = e.alloc_id();
                    emit_atomic(&mut e, old_id);
                    push_inst(&mut e.functions, spv::OP_BRANCH, &[merge_lbl]);
                    push_inst(&mut e.functions, spv::OP_LABEL, &[merge_lbl]);
                    push_inst(
                        &mut e.functions,
                        spv::OP_PHI,
                        &[e.ty_u32, res_id, old_id, then_lbl, z_u32, pre_lbl],
                    );
                    current_lbl = merge_lbl;
                } else {
                    emit_atomic(&mut e, res_id);
                }
                continue;
            }
            IrOp::WorkgroupBarrier => {
                if ir.stage == ShaderStage::Compute {
                    let scope_id = e.get_const_32(ValueType::U32, spv::SCOPE_WORKGROUP);
                    let sem_id = e.get_const_32(
                        ValueType::U32,
                        spv::SEMANTICS_ACQUIRE_RELEASE | spv::SEMANTICS_WORKGROUP_MEMORY,
                    );
                    push_inst(
                        &mut e.functions,
                        spv::OP_CONTROL_BARRIER,
                        &[scope_id, scope_id, sem_id],
                    );
                }
                continue;
            }
            IrOp::StoreReg { slot, value } => {
                if let Some(&var_id) = cfg_reg_vars.get(slot as usize) {
                    push_inst(
                        &mut e.functions,
                        spv::OP_STORE,
                        &[var_id, spv_ids[value.0 as usize]],
                    );
                }
                continue;
            }
            IrOp::StoreOutput { target, c0, c1, c2, c3 } => {
                if target == ExportTargetIr::Depth {
                    if let Some(depth_var) = var_out_depth {
                        push_inst(
                            &mut e.functions,
                            spv::OP_STORE,
                            &[depth_var, spv_ids[c0.0 as usize]],
                        );
                    }
                    continue;
                }
                let target_var = match target {
                    ExportTargetIr::Position => var_out_pos,
                    ExportTargetIr::Param(idx) => out_param_vars.get(&idx).copied(),
                    ExportTargetIr::Color(idx) => out_color_vars.get(&idx).copied(),
                    ExportTargetIr::Depth => None,
                };
                if let Some(out_var) = target_var {
                    let vec_id = e.alloc_id();
                    push_inst(
                        &mut e.functions,
                        spv::OP_COMPOSITE_CONSTRUCT,
                        &[
                            e.ty_vec4f32,
                            vec_id,
                            spv_ids[c0.0 as usize],
                            spv_ids[c1.0 as usize],
                            spv_ids[c2.0 as usize],
                            spv_ids[c3.0 as usize],
                        ],
                    );
                    push_inst(&mut e.functions, spv::OP_STORE, &[out_var, vec_id]);
                }
                continue;
            }
            _ => {}
        }

        let res_ty = e.ty_id(inst.ty);
        let res_id = e.alloc_id();
        spv_ids[inst.id.0 as usize] = res_id;

        let id_of = |v: ValueId| -> u32 { spv_ids[v.0 as usize] };

        match inst.op {
            IrOp::ConstF32(_)
            | IrOp::ConstI32(_)
            | IrOp::ConstU32(_)
            | IrOp::ConstBool(_)
            | IrOp::StoreImage2D { .. }
            | IrOp::StoreImage3D { .. }
            | IrOp::StoreSsboU32 { .. }
            | IrOp::StoreSsboSlotU32 { .. }
            | IrOp::SsboAtomicAddU32 { .. }
            | IrOp::SsboSlotAtomicU32 { .. }
            | IrOp::GdsAtomicAddU32 { .. }
            | IrOp::LdsWriteU32 { .. }
            | IrOp::LdsAtomicAddU32 { .. }
            | IrOp::WorkgroupBarrier
            | IrOp::StoreReg { .. }
            | IrOp::StoreOutput { .. } => {}

            IrOp::LoadInput(sem) => match sem {
                InputSemantic::VertexIndex => {
                    let var = var_vertex_index.ok_or("missing VertexIndex variable")?;
                    push_inst(&mut e.functions, spv::OP_LOAD, &[res_ty, res_id, var]);
                }
                InputSemantic::InstanceIndex => {
                    let var = var_instance_index.ok_or("missing InstanceIndex variable")?;
                    push_inst(&mut e.functions, spv::OP_LOAD, &[res_ty, res_id, var]);
                }
                InputSemantic::FragParam { index, component } => {
                    let vec_id = if let Some(&v) = loaded_frag_vecs.get(&index) {
                        v
                    } else {
                        let var = *frag_in_vars
                            .get(&index)
                            .ok_or("missing Fragment param variable")?;
                        let lid = e.alloc_id();
                        push_inst(&mut e.functions, spv::OP_LOAD, &[e.ty_vec4f32, lid, var]);
                        loaded_frag_vecs.insert(index, lid);
                        lid
                    };
                    push_inst(
                        &mut e.functions,
                        spv::OP_COMPOSITE_EXTRACT,
                        &[res_ty, res_id, vec_id, component as u32],
                    );
                }
                InputSemantic::GlobalInvocationId { component } => {
                    let vec_id = if let Some(v) = loaded_gid_vec {
                        v
                    } else {
                        let var = var_global_id.ok_or("missing GlobalInvocationId variable")?;
                        let lid = e.alloc_id();
                        push_inst(&mut e.functions, spv::OP_LOAD, &[e.ty_vec3u32, lid, var]);
                        loaded_gid_vec = Some(lid);
                        lid
                    };
                    push_inst(
                        &mut e.functions,
                        spv::OP_COMPOSITE_EXTRACT,
                        &[res_ty, res_id, vec_id, component as u32],
                    );
                }
                InputSemantic::LocalInvocationId { component } => {
                    let vec_id = if let Some(v) = loaded_lid_vec {
                        v
                    } else {
                        let var = var_local_id.ok_or("missing LocalInvocationId variable")?;
                        let lid = e.alloc_id();
                        push_inst(&mut e.functions, spv::OP_LOAD, &[e.ty_vec3u32, lid, var]);
                        loaded_lid_vec = Some(lid);
                        lid
                    };
                    push_inst(
                        &mut e.functions,
                        spv::OP_COMPOSITE_EXTRACT,
                        &[res_ty, res_id, vec_id, component as u32],
                    );
                }
                InputSemantic::WorkgroupId { component } => {
                    let vec_id = if let Some(v) = loaded_wgid_vec {
                        v
                    } else {
                        let var = var_workgroup_id.ok_or("missing WorkgroupId variable")?;
                        let lid = e.alloc_id();
                        push_inst(&mut e.functions, spv::OP_LOAD, &[e.ty_vec3u32, lid, var]);
                        loaded_wgid_vec = Some(lid);
                        lid
                    };
                    push_inst(
                        &mut e.functions,
                        spv::OP_COMPOSITE_EXTRACT,
                        &[res_ty, res_id, vec_id, component as u32],
                    );
                }
                InputSemantic::PushConstF32 { dword_index } => {
                    let pv = var_push.ok_or("missing PushConstant variable")?;
                    let ptr_f = ptr_push_f32_id.ok_or("missing PushConstant pointer type")?;
                    let idx0 = push_u32_zero.ok_or("missing index 0")?;
                    let idx_comp = e.get_const_32(ValueType::U32, dword_index as u32);
                    let ac_id = e.alloc_id();
                    push_inst(
                        &mut e.functions,
                        spv::OP_ACCESS_CHAIN,
                        &[ptr_f, ac_id, pv, idx0, idx_comp],
                    );
                    push_inst(&mut e.functions, spv::OP_LOAD, &[res_ty, res_id, ac_id]);
                }
            },

            IrOp::Bitcast(_, src) => {
                push_inst(&mut e.functions, spv::OP_BITCAST, &[res_ty, res_id, id_of(src)]);
            }

            IrOp::AddF32(a, b) => {
                push_inst(&mut e.functions, spv::OP_F_ADD, &[res_ty, res_id, id_of(a), id_of(b)]);
            }
            IrOp::SubF32(a, b) => {
                push_inst(&mut e.functions, spv::OP_F_SUB, &[res_ty, res_id, id_of(a), id_of(b)]);
            }
            IrOp::MulF32(a, b) => {
                push_inst(&mut e.functions, spv::OP_F_MUL, &[res_ty, res_id, id_of(a), id_of(b)]);
            }
            IrOp::FmaF32(a, b, c) => {
                push_inst(
                    &mut e.functions,
                    spv::OP_EXT_INST,
                    &[res_ty, res_id, e.glsl_ext_id, spv::GLSL_FMA, id_of(a), id_of(b), id_of(c)],
                );
            }
            IrOp::MinF32(a, b) => {
                push_inst(
                    &mut e.functions,
                    spv::OP_EXT_INST,
                    &[res_ty, res_id, e.glsl_ext_id, spv::GLSL_FMIN, id_of(a), id_of(b)],
                );
            }
            IrOp::MaxF32(a, b) => {
                push_inst(
                    &mut e.functions,
                    spv::OP_EXT_INST,
                    &[res_ty, res_id, e.glsl_ext_id, spv::GLSL_FMAX, id_of(a), id_of(b)],
                );
            }
            IrOp::MinI32(a, b) => {
                push_inst(
                    &mut e.functions,
                    spv::OP_EXT_INST,
                    &[res_ty, res_id, e.glsl_ext_id, spv::GLSL_SMIN, id_of(a), id_of(b)],
                );
            }
            IrOp::MaxI32(a, b) => {
                push_inst(
                    &mut e.functions,
                    spv::OP_EXT_INST,
                    &[res_ty, res_id, e.glsl_ext_id, spv::GLSL_SMAX, id_of(a), id_of(b)],
                );
            }
            IrOp::NegF32(a) => {
                push_inst(&mut e.functions, spv::OP_F_NEGATE, &[res_ty, res_id, id_of(a)]);
            }
            IrOp::AbsF32(a) => {
                push_inst(
                    &mut e.functions,
                    spv::OP_EXT_INST,
                    &[res_ty, res_id, e.glsl_ext_id, spv::GLSL_FABS, id_of(a)],
                );
            }
            IrOp::RcpF32(a) => {
                push_inst(&mut e.functions, spv::OP_F_DIV, &[res_ty, res_id, c_f32_one, id_of(a)]);
            }
            IrOp::RsqF32(a) => {
                push_inst(
                    &mut e.functions,
                    spv::OP_EXT_INST,
                    &[res_ty, res_id, e.glsl_ext_id, spv::GLSL_INVERSE_SQRT, id_of(a)],
                );
            }
            IrOp::SqrtF32(a) => {
                push_inst(
                    &mut e.functions,
                    spv::OP_EXT_INST,
                    &[res_ty, res_id, e.glsl_ext_id, spv::GLSL_SQRT, id_of(a)],
                );
            }
            IrOp::FractF32(a) => {
                push_inst(
                    &mut e.functions,
                    spv::OP_EXT_INST,
                    &[res_ty, res_id, e.glsl_ext_id, spv::GLSL_FRACT, id_of(a)],
                );
            }
            IrOp::TruncF32(a) => {
                push_inst(
                    &mut e.functions,
                    spv::OP_EXT_INST,
                    &[res_ty, res_id, e.glsl_ext_id, spv::GLSL_TRUNC, id_of(a)],
                );
            }
            IrOp::CeilF32(a) => {
                push_inst(
                    &mut e.functions,
                    spv::OP_EXT_INST,
                    &[res_ty, res_id, e.glsl_ext_id, spv::GLSL_CEIL, id_of(a)],
                );
            }
            IrOp::RndneF32(a) => {
                push_inst(
                    &mut e.functions,
                    spv::OP_EXT_INST,
                    &[res_ty, res_id, e.glsl_ext_id, spv::GLSL_ROUND_EVEN, id_of(a)],
                );
            }
            IrOp::FloorF32(a) => {
                push_inst(
                    &mut e.functions,
                    spv::OP_EXT_INST,
                    &[res_ty, res_id, e.glsl_ext_id, spv::GLSL_FLOOR, id_of(a)],
                );
            }
            IrOp::SinF32(a) => {
                push_inst(
                    &mut e.functions,
                    spv::OP_EXT_INST,
                    &[res_ty, res_id, e.glsl_ext_id, spv::GLSL_SIN, id_of(a)],
                );
            }
            IrOp::CosF32(a) => {
                push_inst(
                    &mut e.functions,
                    spv::OP_EXT_INST,
                    &[res_ty, res_id, e.glsl_ext_id, spv::GLSL_COS, id_of(a)],
                );
            }
            IrOp::Exp2F32(a) => {
                push_inst(
                    &mut e.functions,
                    spv::OP_EXT_INST,
                    &[res_ty, res_id, e.glsl_ext_id, spv::GLSL_EXP2, id_of(a)],
                );
            }
            IrOp::Log2F32(a) => {
                push_inst(
                    &mut e.functions,
                    spv::OP_EXT_INST,
                    &[res_ty, res_id, e.glsl_ext_id, spv::GLSL_LOG2, id_of(a)],
                );
            }
            IrOp::DPdxF32(a) => {
                push_inst(&mut e.functions, spv::OP_DPDX, &[res_ty, res_id, id_of(a)]);
            }
            IrOp::DPdyF32(a) => {
                push_inst(&mut e.functions, spv::OP_DPDY, &[res_ty, res_id, id_of(a)]);
            }
            IrOp::UnpackHalf2x16 { src, hi } => {
                // Fase 19: `OpExtInst UnpackHalf2x16` sobre `vec2f32` + extraccion `.x`/`.y`.
                // `spirv_val` exige que el operando sea entero de 32 bits sin signo (u32).
                let Some(vec2_ty) = ty_vec2f32_id else {
                    return Err("missing vec2f32 declaration for UnpackHalf2x16");
                };
                let pair_id = e.alloc_id();
                push_inst(
                    &mut e.functions,
                    spv::OP_EXT_INST,
                    &[vec2_ty, pair_id, e.glsl_ext_id, spv::GLSL_UNPACK_HALF2X16, id_of(src)],
                );
                push_inst(
                    &mut e.functions,
                    spv::OP_COMPOSITE_EXTRACT,
                    &[res_ty, res_id, pair_id, if hi { 1 } else { 0 }],
                );
            }
            IrOp::PackHalf2x16 { lo, hi } => {
                let Some(vec2_ty) = ty_vec2f32_id else {
                    return Err("missing vec2f32 declaration for PackHalf2x16");
                };
                let vec_id = e.alloc_id();
                push_inst(
                    &mut e.functions,
                    spv::OP_COMPOSITE_CONSTRUCT,
                    &[vec2_ty, vec_id, id_of(lo), id_of(hi)],
                );
                push_inst(
                    &mut e.functions,
                    spv::OP_EXT_INST,
                    &[res_ty, res_id, e.glsl_ext_id, spv::GLSL_PACK_HALF2X16, vec_id],
                );
            }
            IrOp::GatherTex2DComp { slot, u, v, channel, texel } => {
                // Fase 19: `MimgOp::Gather4Lz` -> `OpImageGather` (LOD 0) sobre `sampler2D[slot]`,
                // con `component = channel` y extraccion del texel `0..3` del `vec4` resultado.
                let (Some(tv), Some(si_ty), Some(ptr_si_elem), Some(vec2_ty)) = (
                    var_sampled_image,
                    ty_sampled_image_id,
                    ptr_sampled_image_elem_id,
                    ty_vec2f32_id,
                ) else {
                    return Err("missing sampled image declaration for OpImageGather");
                };
                let slot_idx_id = e.get_const_32(
                    ValueType::U32,
                    (slot as usize).min(MAX_SAMPLED_TEXTURES - 1) as u32,
                );
                let elem_ptr = e.alloc_id();
                push_inst(
                    &mut e.functions,
                    spv::OP_ACCESS_CHAIN,
                    &[ptr_si_elem, elem_ptr, tv, slot_idx_id],
                );
                let si_val = e.alloc_id();
                push_inst(&mut e.functions, spv::OP_LOAD, &[si_ty, si_val, elem_ptr]);
                let uv_id = e.alloc_id();
                push_inst(
                    &mut e.functions,
                    spv::OP_COMPOSITE_CONSTRUCT,
                    &[vec2_ty, uv_id, id_of(u), id_of(v)],
                );
                let comp_id = e.get_const_32(ValueType::U32, u32::from(channel.min(3)));
                let texel_id = e.alloc_id();
                // Fase 19: `OpImageGather` NO admite el operando `Lod` (spirv-val: solo
                // ExplicitLod/OpImageFetch); el comportamiento `_LZ` (nivel 0) lo da el
                // muestreo implicito sin bias sobre el sampler (min/mag linear, LOD 0).
                push_inst(
                    &mut e.functions,
                    spv::OP_IMAGE_GATHER,
                    &[e.ty_vec4f32, texel_id, si_val, uv_id, comp_id],
                );
                push_inst(
                    &mut e.functions,
                    spv::OP_COMPOSITE_EXTRACT,
                    &[res_ty, res_id, texel_id, u32::from(texel.min(3))],
                );
            }
            IrOp::SampleTex2DComp { slot, u, v, comp } => {
                let (Some(tv), Some(si_ty), Some(ptr_si_elem), Some(vec2_ty)) = (
                    var_sampled_image,
                    ty_sampled_image_id,
                    ptr_sampled_image_elem_id,
                    ty_vec2f32_id,
                )
                else {
                    return Err("missing sampled image declaration");
                };
                // Fase 17: indexar el slot `0..7` dentro del arreglo `sampler2D[8]` en binding 1.
                let slot_idx_id = e.get_const_32(ValueType::U32, (slot as usize).min(MAX_SAMPLED_TEXTURES - 1) as u32);
                let elem_ptr = e.alloc_id();
                push_inst(
                    &mut e.functions,
                    spv::OP_ACCESS_CHAIN,
                    &[ptr_si_elem, elem_ptr, tv, slot_idx_id],
                );
                let si_val = e.alloc_id();
                push_inst(&mut e.functions, spv::OP_LOAD, &[si_ty, si_val, elem_ptr]);
                let uv_id = e.alloc_id();
                push_inst(
                    &mut e.functions,
                    spv::OP_COMPOSITE_CONSTRUCT,
                    &[vec2_ty, uv_id, id_of(u), id_of(v)],
                );
                let texel_id = e.alloc_id();
                if ir.stage == ShaderStage::Fragment {
                    push_inst(
                        &mut e.functions,
                        spv::OP_IMAGE_SAMPLE_IMPLICIT_LOD,
                        &[e.ty_vec4f32, texel_id, si_val, uv_id],
                    );
                } else {
                    push_inst(
                        &mut e.functions,
                        spv::OP_IMAGE_SAMPLE_EXPLICIT_LOD,
                        &[e.ty_vec4f32, texel_id, si_val, uv_id, spv::IMAGE_OPERAND_LOD, c_f32_zero],
                    );
                }
                push_inst(
                    &mut e.functions,
                    spv::OP_COMPOSITE_EXTRACT,
                    &[res_ty, res_id, texel_id, (comp.min(3)) as u32],
                );
            }
            IrOp::SampleTex2DLodComp { slot, u, v, lod, comp } => {
                // Fase 24 (ABI v23): muestreo con LOD explicito para `IMAGE_SAMPLE_L` (0x24) e `IMAGE_SAMPLE_LZ_O` (0x37).
                let (Some(tv), Some(si_ty), Some(ptr_si_elem), Some(vec2_ty)) = (
                    var_sampled_image,
                    ty_sampled_image_id,
                    ptr_sampled_image_elem_id,
                    ty_vec2f32_id,
                )
                else {
                    return Err("missing sampled image declaration");
                };
                let slot_idx_id = e.get_const_32(ValueType::U32, (slot as usize).min(MAX_SAMPLED_TEXTURES - 1) as u32);
                let elem_ptr = e.alloc_id();
                push_inst(
                    &mut e.functions,
                    spv::OP_ACCESS_CHAIN,
                    &[ptr_si_elem, elem_ptr, tv, slot_idx_id],
                );
                let si_val = e.alloc_id();
                push_inst(&mut e.functions, spv::OP_LOAD, &[si_ty, si_val, elem_ptr]);
                let uv_id = e.alloc_id();
                push_inst(
                    &mut e.functions,
                    spv::OP_COMPOSITE_CONSTRUCT,
                    &[vec2_ty, uv_id, id_of(u), id_of(v)],
                );
                let texel_id = e.alloc_id();
                push_inst(
                    &mut e.functions,
                    spv::OP_IMAGE_SAMPLE_EXPLICIT_LOD,
                    &[e.ty_vec4f32, texel_id, si_val, uv_id, spv::IMAGE_OPERAND_LOD, id_of(lod)],
                );
                push_inst(
                    &mut e.functions,
                    spv::OP_COMPOSITE_EXTRACT,
                    &[res_ty, res_id, texel_id, (comp.min(3)) as u32],
                );
            }
            IrOp::FetchTex2DComp { slot, x, y, comp } => {
                // Fase 18: emisión de `OpImageFetch` con coordenadas enteras `ivec2(x, y)` y
                // `Lod = 0` extrayendo `OpTypeImage` del `sampler2D[slot]` mediante `OpImage`.
                let (Some(tv), Some(si_ty), Some(img_ty), Some(ptr_si_elem), Some(vec2i_ty)) = (
                    var_sampled_image,
                    ty_sampled_image_id,
                    ty_image_2d_id,
                    ptr_sampled_image_elem_id,
                    ty_vec2i32_id,
                )
                else {
                    return Err("missing sampled image declaration for OpImageFetch");
                };
                let slot_idx_id = e.get_const_32(
                    ValueType::U32,
                    (slot as usize).min(MAX_SAMPLED_TEXTURES - 1) as u32,
                );
                let elem_ptr = e.alloc_id();
                push_inst(
                    &mut e.functions,
                    spv::OP_ACCESS_CHAIN,
                    &[ptr_si_elem, elem_ptr, tv, slot_idx_id],
                );
                let si_val = e.alloc_id();
                push_inst(&mut e.functions, spv::OP_LOAD, &[si_ty, si_val, elem_ptr]);
                let img_val = e.alloc_id();
                push_inst(&mut e.functions, spv::OP_IMAGE, &[img_ty, img_val, si_val]);
                let coord_id = e.alloc_id();
                push_inst(
                    &mut e.functions,
                    spv::OP_COMPOSITE_CONSTRUCT,
                    &[vec2i_ty, coord_id, id_of(x), id_of(y)],
                );
                let c_i32_zero = e.get_const_32(ValueType::I32, 0);
                let texel_id = e.alloc_id();
                push_inst(
                    &mut e.functions,
                    spv::OP_IMAGE_FETCH,
                    &[
                        e.ty_vec4f32,
                        texel_id,
                        img_val,
                        coord_id,
                        spv::IMAGE_OPERAND_LOD,
                        c_i32_zero,
                    ],
                );
                push_inst(
                    &mut e.functions,
                    spv::OP_COMPOSITE_EXTRACT,
                    &[res_ty, res_id, texel_id, (comp.min(3)) as u32],
                );
            }
            IrOp::QueryImageSizeComp { slot, comp } => {
                // Fase 18: emisión de `OpImageQuerySizeLod` sobre `OpImage(sampler2D[slot])` en LOD 0.
                let (Some(tv), Some(si_ty), Some(img_ty), Some(ptr_si_elem), Some(vec2u_ty)) = (
                    var_sampled_image,
                    ty_sampled_image_id,
                    ty_image_2d_id,
                    ptr_sampled_image_elem_id,
                    ty_vec2u32_id,
                )
                else {
                    return Err("missing sampled image declaration for OpImageQuerySizeLod");
                };
                let slot_idx_id = e.get_const_32(
                    ValueType::U32,
                    (slot as usize).min(MAX_SAMPLED_TEXTURES - 1) as u32,
                );
                let elem_ptr = e.alloc_id();
                push_inst(
                    &mut e.functions,
                    spv::OP_ACCESS_CHAIN,
                    &[ptr_si_elem, elem_ptr, tv, slot_idx_id],
                );
                let si_val = e.alloc_id();
                push_inst(&mut e.functions, spv::OP_LOAD, &[si_ty, si_val, elem_ptr]);
                let img_val = e.alloc_id();
                push_inst(&mut e.functions, spv::OP_IMAGE, &[img_ty, img_val, si_val]);
                let c_i32_zero = e.get_const_32(ValueType::I32, 0);
                let size_id = e.alloc_id();
                push_inst(
                    &mut e.functions,
                    spv::OP_IMAGE_QUERY_SIZE_LOD,
                    &[vec2u_ty, size_id, img_val, c_i32_zero],
                );
                push_inst(
                    &mut e.functions,
                    spv::OP_COMPOSITE_EXTRACT,
                    &[res_ty, res_id, size_id, (comp.min(1)) as u32],
                );
            }
            IrOp::SampleTex3DComp { slot, u, v, w, comp } => {
                let (Some(tv3), Some(si3d_ty), Some(ptr_si3d_elem), Some(vec3f_ty)) = (
                    var_sampled_image_3d,
                    ty_sampled_image_3d_id,
                    ptr_sampled_image_3d_elem_id,
                    ty_vec3f32_id,
                ) else {
                    return Err("missing sampled image 3D declaration");
                };
                let slot_idx_id = e.get_const_32(
                    ValueType::U32,
                    (slot as usize).min(crate::ir::MAX_SAMPLED_TEX3D - 1) as u32,
                );
                let elem_ptr = e.alloc_id();
                push_inst(
                    &mut e.functions,
                    spv::OP_ACCESS_CHAIN,
                    &[ptr_si3d_elem, elem_ptr, tv3, slot_idx_id],
                );
                let si_val = e.alloc_id();
                push_inst(&mut e.functions, spv::OP_LOAD, &[si3d_ty, si_val, elem_ptr]);
                let uvw_id = e.alloc_id();
                push_inst(
                    &mut e.functions,
                    spv::OP_COMPOSITE_CONSTRUCT,
                    &[vec3f_ty, uvw_id, id_of(u), id_of(v), id_of(w)],
                );
                let texel_id = e.alloc_id();
                if ir.stage == ShaderStage::Fragment {
                    push_inst(
                        &mut e.functions,
                        spv::OP_IMAGE_SAMPLE_IMPLICIT_LOD,
                        &[e.ty_vec4f32, texel_id, si_val, uvw_id],
                    );
                } else {
                    push_inst(
                        &mut e.functions,
                        spv::OP_IMAGE_SAMPLE_EXPLICIT_LOD,
                        &[e.ty_vec4f32, texel_id, si_val, uvw_id, spv::IMAGE_OPERAND_LOD, c_f32_zero],
                    );
                }
                push_inst(
                    &mut e.functions,
                    spv::OP_COMPOSITE_EXTRACT,
                    &[res_ty, res_id, texel_id, (comp.min(3)) as u32],
                );
            }
            IrOp::FetchTex3DComp { slot, x, y, z, comp } => {
                let (Some(tv3), Some(si3d_ty), Some(img3d_ty), Some(ptr_si3d_elem), Some(vec3i_ty)) = (
                    var_sampled_image_3d,
                    ty_sampled_image_3d_id,
                    ty_image_3d_id,
                    ptr_sampled_image_3d_elem_id,
                    ty_vec3i32_id,
                ) else {
                    return Err("missing sampled image 3D declaration for OpImageFetch");
                };
                let slot_idx_id = e.get_const_32(
                    ValueType::U32,
                    (slot as usize).min(crate::ir::MAX_SAMPLED_TEX3D - 1) as u32,
                );
                let elem_ptr = e.alloc_id();
                push_inst(
                    &mut e.functions,
                    spv::OP_ACCESS_CHAIN,
                    &[ptr_si3d_elem, elem_ptr, tv3, slot_idx_id],
                );
                let si_val = e.alloc_id();
                push_inst(&mut e.functions, spv::OP_LOAD, &[si3d_ty, si_val, elem_ptr]);
                let img_val = e.alloc_id();
                push_inst(&mut e.functions, spv::OP_IMAGE, &[img3d_ty, img_val, si_val]);
                let coord_id = e.alloc_id();
                push_inst(
                    &mut e.functions,
                    spv::OP_COMPOSITE_CONSTRUCT,
                    &[vec3i_ty, coord_id, id_of(x), id_of(y), id_of(z)],
                );
                let c_i32_zero = e.get_const_32(ValueType::I32, 0);
                let texel_id = e.alloc_id();
                push_inst(
                    &mut e.functions,
                    spv::OP_IMAGE_FETCH,
                    &[
                        e.ty_vec4f32,
                        texel_id,
                        img_val,
                        coord_id,
                        spv::IMAGE_OPERAND_LOD,
                        c_i32_zero,
                    ],
                );
                push_inst(
                    &mut e.functions,
                    spv::OP_COMPOSITE_EXTRACT,
                    &[res_ty, res_id, texel_id, (comp.min(3)) as u32],
                );
            }
            IrOp::QueryImage3DSizeComp { slot, comp } => {
                let (Some(tv3), Some(si3d_ty), Some(img3d_ty), Some(ptr_si3d_elem)) = (
                    var_sampled_image_3d,
                    ty_sampled_image_3d_id,
                    ty_image_3d_id,
                    ptr_sampled_image_3d_elem_id,
                ) else {
                    return Err("missing sampled image 3D declaration for OpImageQuerySizeLod");
                };
                let vec3u_ty = e.ty_vec3u32;
                let slot_idx_id = e.get_const_32(
                    ValueType::U32,
                    (slot as usize).min(crate::ir::MAX_SAMPLED_TEX3D - 1) as u32,
                );
                let elem_ptr = e.alloc_id();
                push_inst(
                    &mut e.functions,
                    spv::OP_ACCESS_CHAIN,
                    &[ptr_si3d_elem, elem_ptr, tv3, slot_idx_id],
                );
                let si_val = e.alloc_id();
                push_inst(&mut e.functions, spv::OP_LOAD, &[si3d_ty, si_val, elem_ptr]);
                let img_val = e.alloc_id();
                push_inst(&mut e.functions, spv::OP_IMAGE, &[img3d_ty, img_val, si_val]);
                let c_i32_zero = e.get_const_32(ValueType::I32, 0);
                let size_id = e.alloc_id();
                push_inst(
                    &mut e.functions,
                    spv::OP_IMAGE_QUERY_SIZE_LOD,
                    &[vec3u_ty, size_id, img_val, c_i32_zero],
                );
                push_inst(
                    &mut e.functions,
                    spv::OP_COMPOSITE_EXTRACT,
                    &[res_ty, res_id, size_id, (comp.min(2)) as u32],
                );
            }
            IrOp::LoadSsboU32 { index } => {
                let (Some(sv), Some(ptr_u32), Some(z_u32)) =
                    (var_ssbo, ptr_ssbo_u32_id, ssbo_u32_zero)
                else {
                    return Err("missing SSBO declaration");
                };
                // Fase 26 Bloque 2: fallback legacy binding 0 reducido a 16 KiB (4096 dwords, mascara 0xFFF).
                let mask_id = e.get_const_32(ValueType::U32, 0xFFF);
                let safe_idx = e.alloc_id();
                push_inst(
                    &mut e.functions,
                    spv::OP_BITWISE_AND,
                    &[e.ty_u32, safe_idx, id_of(index), mask_id],
                );
                let elem_ptr = e.alloc_id();
                push_inst(
                    &mut e.functions,
                    spv::OP_ACCESS_CHAIN,
                    &[ptr_u32, elem_ptr, sv, z_u32, safe_idx],
                );
                push_inst(&mut e.functions, spv::OP_LOAD, &[res_ty, res_id, elem_ptr]);
            }
            IrOp::LoadSsboSlotU32 { slot, index } => {
                let (Some(slots_v), Some(ptr_st), Some(ptr_u32), Some(z_u32)) = (
                    var_ssbo_slots,
                    ptr_ssbo_struct_id,
                    ptr_ssbo_u32_id,
                    ssbo_u32_zero,
                ) else {
                    return Err("missing binding 7 SSBO slots declaration");
                };
                let slot_c = e.get_const_32(ValueType::U32, (slot as u32).min((MAX_SSBO_SLOTS - 1) as u32));
                let st_ptr = e.alloc_id();
                push_inst(
                    &mut e.functions,
                    spv::OP_ACCESS_CHAIN,
                    &[ptr_st, st_ptr, slots_v, slot_c],
                );
                let arr_len = e.alloc_id();
                push_inst(
                    &mut e.functions,
                    spv::OP_ARRAY_LENGTH,
                    &[e.ty_u32, arr_len, st_ptr, 0],
                );
                let idx_id = id_of(index);
                let in_bounds = e.alloc_id();
                push_inst(
                    &mut e.functions,
                    spv::OP_U_LESS_THAN,
                    &[e.ty_bool, in_bounds, idx_id, arr_len],
                );
                let safe_idx = e.alloc_id();
                push_inst(
                    &mut e.functions,
                    spv::OP_SELECT,
                    &[e.ty_u32, safe_idx, in_bounds, idx_id, z_u32],
                );
                let elem_ptr = e.alloc_id();
                push_inst(
                    &mut e.functions,
                    spv::OP_ACCESS_CHAIN,
                    &[ptr_u32, elem_ptr, st_ptr, z_u32, safe_idx],
                );
                let raw_val = e.alloc_id();
                push_inst(&mut e.functions, spv::OP_LOAD, &[res_ty, raw_val, elem_ptr]);
                push_inst(
                    &mut e.functions,
                    spv::OP_SELECT,
                    &[res_ty, res_id, in_bounds, raw_val, z_u32],
                );
            }
            IrOp::LdsReadU32 { offset_bytes } => {
                let (Some(lv), Some(ptr_u32)) = (var_lds, ptr_lds_u32_id) else {
                    return Err("missing LDS Workgroup declaration");
                };
                let shift2 = e.get_const_32(ValueType::U32, 2);
                let mask_id = e.get_const_32(ValueType::U32, 0xFFF);
                let dw_idx = e.alloc_id();
                push_inst(
                    &mut e.functions,
                    spv::OP_SHIFT_RIGHT_LOGICAL,
                    &[e.ty_u32, dw_idx, id_of(offset_bytes), shift2],
                );
                let safe_idx = e.alloc_id();
                push_inst(
                    &mut e.functions,
                    spv::OP_BITWISE_AND,
                    &[e.ty_u32, safe_idx, dw_idx, mask_id],
                );
                let elem_ptr = e.alloc_id();
                push_inst(
                    &mut e.functions,
                    spv::OP_ACCESS_CHAIN,
                    &[ptr_u32, elem_ptr, lv, safe_idx],
                );
                push_inst(&mut e.functions, spv::OP_LOAD, &[res_ty, res_id, elem_ptr]);
            }
            IrOp::LoadSmemU32 { index } => {
                let (Some(sv), Some(ptr_u32), Some(z_u32)) =
                    (var_smem_ssbo, ptr_ssbo_u32_id, ssbo_u32_zero)
                else {
                    return Err("missing SMEM SSBO declaration");
                };
                // Fase 15/19/26: SSBO de constantes SMEM/SRT en Set 0 binding 2 (8192 B = 2048 dwords).
                // Fuera de rango devuelve 0 en lugar de envolver.
                let limit_id = e.get_const_32(ValueType::U32, SMEM_SSBO_MAX_DWORDS);
                let in_bounds = e.alloc_id();
                push_inst(
                    &mut e.functions,
                    spv::OP_U_LESS_THAN,
                    &[e.ty_bool, in_bounds, id_of(index), limit_id],
                );
                let safe_idx = e.alloc_id();
                push_inst(
                    &mut e.functions,
                    spv::OP_SELECT,
                    &[e.ty_u32, safe_idx, in_bounds, id_of(index), z_u32],
                );
                let elem_ptr = e.alloc_id();
                push_inst(
                    &mut e.functions,
                    spv::OP_ACCESS_CHAIN,
                    &[ptr_u32, elem_ptr, sv, z_u32, safe_idx],
                );
                let raw_val = e.alloc_id();
                push_inst(&mut e.functions, spv::OP_LOAD, &[res_ty, raw_val, elem_ptr]);
                push_inst(
                    &mut e.functions,
                    spv::OP_SELECT,
                    &[res_ty, res_id, in_bounds, raw_val, z_u32],
                );
            }

            IrOp::AddI32(a, b) | IrOp::AddU32(a, b) => {
                push_inst(&mut e.functions, spv::OP_I_ADD, &[res_ty, res_id, id_of(a), id_of(b)]);
            }
            IrOp::SubI32(a, b) | IrOp::SubU32(a, b) => {
                push_inst(&mut e.functions, spv::OP_I_SUB, &[res_ty, res_id, id_of(a), id_of(b)]);
            }
            IrOp::MulI32(a, b) => {
                push_inst(&mut e.functions, spv::OP_I_MUL, &[res_ty, res_id, id_of(a), id_of(b)]);
            }

            IrOp::BitAnd(a, b) => {
                push_inst(
                    &mut e.functions,
                    spv::OP_BITWISE_AND,
                    &[res_ty, res_id, id_of(a), id_of(b)],
                );
            }
            IrOp::BitOr(a, b) => {
                push_inst(
                    &mut e.functions,
                    spv::OP_BITWISE_OR,
                    &[res_ty, res_id, id_of(a), id_of(b)],
                );
            }
            IrOp::BitXor(a, b) => {
                push_inst(
                    &mut e.functions,
                    spv::OP_BITWISE_XOR,
                    &[res_ty, res_id, id_of(a), id_of(b)],
                );
            }
            IrOp::BitNot(a) => {
                push_inst(&mut e.functions, spv::OP_NOT, &[res_ty, res_id, id_of(a)]);
            }
            IrOp::BitCount(a) => {
                push_inst(&mut e.functions, spv::OP_BIT_COUNT, &[res_ty, res_id, id_of(a)]);
            }
            IrOp::Shl(a, b) => {
                push_inst(
                    &mut e.functions,
                    spv::OP_SHIFT_LEFT_LOGICAL,
                    &[res_ty, res_id, id_of(a), id_of(b)],
                );
            }
            IrOp::Lshr(a, b) => {
                push_inst(
                    &mut e.functions,
                    spv::OP_SHIFT_RIGHT_LOGICAL,
                    &[res_ty, res_id, id_of(a), id_of(b)],
                );
            }
            IrOp::Ashr(a, b) => {
                push_inst(
                    &mut e.functions,
                    spv::OP_SHIFT_RIGHT_ARITHMETIC,
                    &[res_ty, res_id, id_of(a), id_of(b)],
                );
            }

            IrOp::CvtF32I32(a) => {
                push_inst(&mut e.functions, spv::OP_CONVERT_S_TO_F, &[res_ty, res_id, id_of(a)]);
            }
            IrOp::CvtF32U32(a) => {
                push_inst(&mut e.functions, spv::OP_CONVERT_U_TO_F, &[res_ty, res_id, id_of(a)]);
            }
            IrOp::CvtI32F32(a) => {
                push_inst(&mut e.functions, spv::OP_CONVERT_F_TO_S, &[res_ty, res_id, id_of(a)]);
            }
            IrOp::CvtU32F32(a) => {
                push_inst(&mut e.functions, spv::OP_CONVERT_F_TO_U, &[res_ty, res_id, id_of(a)]);
            }

            IrOp::CmpF32 { op, lhs, rhs } => {
                let spv_op = match op {
                    CmpOp::Eq => spv::OP_F_ORD_EQUAL,
                    CmpOp::Ne => spv::OP_F_ORD_NOT_EQUAL,
                    CmpOp::Lt => spv::OP_F_ORD_LESS_THAN,
                    CmpOp::Le => spv::OP_F_ORD_LESS_THAN_EQUAL,
                    CmpOp::Gt => spv::OP_F_ORD_GREATER_THAN,
                    CmpOp::Ge => spv::OP_F_ORD_GREATER_THAN_EQUAL,
                };
                push_inst(&mut e.functions, spv_op, &[res_ty, res_id, id_of(lhs), id_of(rhs)]);
            }
            IrOp::CmpI32 { op, lhs, rhs } => {
                let spv_op = match op {
                    CmpOp::Eq => spv::OP_I_EQUAL,
                    CmpOp::Ne => spv::OP_I_NOT_EQUAL,
                    CmpOp::Lt => spv::OP_S_LESS_THAN,
                    CmpOp::Le => spv::OP_S_LESS_THAN_EQUAL,
                    CmpOp::Gt => spv::OP_S_GREATER_THAN,
                    CmpOp::Ge => spv::OP_S_GREATER_THAN_EQUAL,
                };
                push_inst(&mut e.functions, spv_op, &[res_ty, res_id, id_of(lhs), id_of(rhs)]);
            }
            IrOp::CmpU32 { op, lhs, rhs } => {
                let spv_op = match op {
                    CmpOp::Eq => spv::OP_I_EQUAL,
                    CmpOp::Ne => spv::OP_I_NOT_EQUAL,
                    CmpOp::Lt => spv::OP_U_LESS_THAN,
                    CmpOp::Le => spv::OP_U_LESS_THAN_EQUAL,
                    CmpOp::Gt => spv::OP_U_GREATER_THAN,
                    CmpOp::Ge => spv::OP_U_GREATER_THAN_EQUAL,
                };
                push_inst(&mut e.functions, spv_op, &[res_ty, res_id, id_of(lhs), id_of(rhs)]);
            }
            IrOp::Select {
                cond,
                on_true,
                on_false,
            } => {
                push_inst(
                    &mut e.functions,
                    spv::OP_SELECT,
                    &[res_ty, res_id, id_of(cond), id_of(on_true), id_of(on_false)],
                );
            }
            IrOp::LoadReg { slot } => {
                let Some(&var_id) = cfg_reg_vars.get(slot as usize) else {
                    return Err("invalid CFG register slot");
                };
                push_inst(&mut e.functions, spv::OP_LOAD, &[res_ty, res_id, var_id]);
            }
        }
    }

        if is_cfg {
            let term = ir.blocks[pass_idx].term;
            let next_id = match term {
                crate::ir::IrTerminator::Fallthrough(dst)
                | crate::ir::IrTerminator::Branch(dst) => e.get_const_32(ValueType::U32, dst),
                crate::ir::IrTerminator::CondBranch {
                    cond,
                    target,
                    fallthrough,
                } => {
                    let t_c = e.get_const_32(ValueType::U32, target);
                    let f_c = e.get_const_32(ValueType::U32, fallthrough);
                    let sel = e.alloc_id();
                    push_inst(
                        &mut e.functions,
                        spv::OP_SELECT,
                        &[e.ty_u32, sel, spv_ids[cond.0 as usize], t_c, f_c],
                    );
                    sel
                }
                crate::ir::IrTerminator::Return => c_u32_done.unwrap(),
            };
            push_inst(&mut e.functions, spv::OP_STORE, &[cfg_state_var, next_id]);
            push_inst(&mut e.functions, spv::OP_BRANCH, &[cfg_switch_merge]);
        }
    }

    if is_cfg {
        let done_c = c_u32_done.unwrap();
        let one_c = c_u32_one.unwrap();

        push_inst(&mut e.functions, spv::OP_LABEL, &[cfg_default_lbl]);
        push_inst(&mut e.functions, spv::OP_STORE, &[cfg_state_var, done_c]);
        push_inst(&mut e.functions, spv::OP_BRANCH, &[cfg_switch_merge]);

        push_inst(&mut e.functions, spv::OP_LABEL, &[cfg_switch_merge]);
        push_inst(&mut e.functions, spv::OP_BRANCH, &[cfg_loop_cont]);

        push_inst(&mut e.functions, spv::OP_LABEL, &[cfg_loop_cont]);
        let next_step = e.alloc_id();
        let prev_step = e.alloc_id();
        push_inst(
            &mut e.functions,
            spv::OP_LOAD,
            &[e.ty_u32, prev_step, cfg_step_var],
        );
        push_inst(
            &mut e.functions,
            spv::OP_I_ADD,
            &[e.ty_u32, next_step, prev_step, one_c],
        );
        push_inst(&mut e.functions, spv::OP_STORE, &[cfg_step_var, next_step]);
        let st2 = e.alloc_id();
        push_inst(&mut e.functions, spv::OP_LOAD, &[e.ty_u32, st2, cfg_state_var]);
        let is_done = e.alloc_id();
        push_inst(
            &mut e.functions,
            spv::OP_I_EQUAL,
            &[e.ty_bool, is_done, st2, done_c],
        );
        push_inst(
            &mut e.functions,
            spv::OP_BRANCH_CONDITIONAL,
            &[is_done, cfg_loop_merge, cfg_loop_hdr],
        );

        push_inst(&mut e.functions, spv::OP_LABEL, &[cfg_loop_merge]);
        push_inst(&mut e.functions, spv::OP_RETURN, &[]);
        push_inst(&mut e.functions, spv::OP_FUNCTION_END, &[]);
        return Ok(e.finish());
    }

    // 4) Emisión de exports hacia las variables Output.
    let mut wrote_pos = false;
    let mut wrote_color0 = false;
    let mut wrote_params: [bool; 4] = [false; 4];
    let mut wrote_depth = false;

    for exp in &ir.exports {
        if exp.target == ExportTargetIr::Depth {
            if let Some(depth_var) = var_out_depth {
                let c0 = exp.components[0].map(|v| spv_ids[v.0 as usize]).unwrap_or(c_f32_zero);
                push_inst(&mut e.functions, spv::OP_STORE, &[depth_var, c0]);
                wrote_depth = true;
            }
            continue;
        }
        let target_var = match exp.target {
            ExportTargetIr::Position => {
                wrote_pos = true;
                var_out_pos
            }
            ExportTargetIr::Param(idx) => {
                if (idx as usize) < wrote_params.len() {
                    wrote_params[idx as usize] = true;
                }
                out_param_vars.get(&idx).copied()
            }
            ExportTargetIr::Color(idx) => {
                if idx == 0 {
                    wrote_color0 = true;
                }
                out_color_vars.get(&idx).copied()
            }
            ExportTargetIr::Depth => None,
        };
        let Some(out_var) = target_var else {
            continue;
        };

        let c0 = exp.components[0].map(|v| spv_ids[v.0 as usize]).unwrap_or(c_f32_zero);
        let c1 = exp.components[1].map(|v| spv_ids[v.0 as usize]).unwrap_or(c_f32_zero);
        let c2 = exp.components[2].map(|v| spv_ids[v.0 as usize]).unwrap_or(c_f32_zero);
        let c3 = exp.components[3].map(|v| spv_ids[v.0 as usize]).unwrap_or(c_f32_one);

        let vec_id = e.alloc_id();
        push_inst(
            &mut e.functions,
            spv::OP_COMPOSITE_CONSTRUCT,
            &[e.ty_vec4f32, vec_id, c0, c1, c2, c3],
        );
        push_inst(&mut e.functions, spv::OP_STORE, &[out_var, vec_id]);
    }

    // Valores por defecto seguros si el flujo RDNA2 no exportó explícitamente.
    if ir.stage == ShaderStage::Vertex {
        if !wrote_pos {
            if let Some(pos_var) = var_out_pos {
                let vec_id = e.alloc_id();
                push_inst(
                    &mut e.functions,
                    spv::OP_COMPOSITE_CONSTRUCT,
                    &[e.ty_vec4f32, vec_id, c_f32_zero, c_f32_zero, c_f32_zero, c_f32_one],
                );
                push_inst(&mut e.functions, spv::OP_STORE, &[pos_var, vec_id]);
            }
        }
        for (idx, &was_written) in wrote_params.iter().enumerate() {
            if !was_written {
                if let Some(&pv) = out_param_vars.get(&(idx as u8)) {
                    let vec_id = e.alloc_id();
                    push_inst(
                        &mut e.functions,
                        spv::OP_COMPOSITE_CONSTRUCT,
                        &[e.ty_vec4f32, vec_id, c_f32_zero, c_f32_zero, c_f32_zero, c_f32_one],
                    );
                    push_inst(&mut e.functions, spv::OP_STORE, &[pv, vec_id]);
                }
            }
        }
    } else if ir.stage == ShaderStage::Fragment {
        if !wrote_color0 {
            if let Some(&col0_var) = out_color_vars.get(&0) {
                let vec_id = e.alloc_id();
                push_inst(
                    &mut e.functions,
                    spv::OP_COMPOSITE_CONSTRUCT,
                    &[e.ty_vec4f32, vec_id, c_f32_zero, c_f32_zero, c_f32_zero, c_f32_one],
                );
                push_inst(&mut e.functions, spv::OP_STORE, &[col0_var, vec_id]);
            }
        }
        if !wrote_depth {
            if let Some(depth_var) = var_out_depth {
                push_inst(&mut e.functions, spv::OP_STORE, &[depth_var, c_f32_zero]);
            }
        }
    }

    push_inst(&mut e.functions, spv::OP_RETURN, &[]);
    push_inst(&mut e.functions, spv::OP_FUNCTION_END, &[]);

    Ok(e.finish())
}
