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

use std::collections::HashMap;

use crate::ir::{
    CmpOp, ExportTargetIr, InputSemantic, IrModule, IrOp, ShaderStage, ValueId, ValueType,
    MAX_SAMPLED_TEXTURES,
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

    pub const OP_DECORATE: u16 = 71;
    pub const OP_MEMBER_DECORATE: u16 = 72;

    pub const OP_COMPOSITE_CONSTRUCT: u16 = 80;
    pub const OP_COMPOSITE_EXTRACT: u16 = 81;
    pub const OP_IMAGE_SAMPLE_IMPLICIT_LOD: u16 = 87;
    pub const OP_IMAGE_SAMPLE_EXPLICIT_LOD: u16 = 88;
    pub const OP_IMAGE_FETCH: u16 = 95;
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
    pub const OP_SHIFT_LEFT_LOGICAL: u16 = 196;
    pub const OP_BITWISE_OR: u16 = 197;
    pub const OP_BITWISE_XOR: u16 = 198;
    pub const OP_BITWISE_AND: u16 = 199;
    pub const OP_NOT: u16 = 200;

    pub const OP_LABEL: u16 = 248;
    pub const OP_RETURN: u16 = 253;

    pub const CAPABILITY_SHADER: u32 = 1;
    pub const CAPABILITY_IMAGE_QUERY: u32 = 50;
    pub const ADDRESSING_LOGICAL: u32 = 0;
    pub const MEMORY_MODEL_GLSL450: u32 = 1;

    pub const EXEC_MODEL_VERTEX: u32 = 0;
    pub const EXEC_MODEL_FRAGMENT: u32 = 4;
    pub const EXEC_MODEL_GL_COMPUTE: u32 = 5;

    pub const EXEC_MODE_ORIGIN_UPPER_LEFT: u32 = 7;
    pub const EXEC_MODE_LOCAL_SIZE: u32 = 17;

    pub const STORAGE_UNIFORM_CONSTANT: u32 = 0;
    pub const STORAGE_INPUT: u32 = 1;
    pub const STORAGE_OUTPUT: u32 = 3;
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
    pub const BUILTIN_WORKGROUP_ID: u32 = 26;
    pub const BUILTIN_LOCAL_INVOCATION_ID: u32 = 27;
    pub const BUILTIN_GLOBAL_INVOCATION_ID: u32 = 28;
    pub const BUILTIN_VERTEX_INDEX: u32 = 42;

    // GLSL.std.450 extended instruction IDs
    pub const GLSL_FABS: u32 = 4;
    pub const GLSL_SIN: u32 = 13;
    pub const GLSL_COS: u32 = 14;
    pub const GLSL_EXP2: u32 = 29;
    pub const GLSL_LOG2: u32 = 30;
    pub const GLSL_SQRT: u32 = 31;
    pub const GLSL_FMIN: u32 = 37;
    pub const GLSL_FMAX: u32 = 40;
    pub const GLSL_FMA: u32 = 50;

    pub const DIM_2D: u32 = 1;
    pub const IMAGE_FORMAT_UNKNOWN: u32 = 0;
    pub const IMAGE_FORMAT_RGBA8: u32 = 4;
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
    let mut e = SpirvEmitter::new();
    let main_fn_id = e.alloc_id();

    let mut interface_vars: Vec<u32> = Vec::new();

    // 1) Declaración de variables globales de entrada/salida/PushConstants.
    // Nota: declaramos primero tipos puntero y constantes índice antes de OpVariable.
    let mut var_vertex_index: Option<u32> = None;
    let mut var_global_id: Option<u32> = None;
    let mut var_local_id: Option<u32> = None;
    let mut var_workgroup_id: Option<u32> = None;
    let mut frag_in_vars: HashMap<u8, u32> = HashMap::new();
    let mut var_push: Option<u32> = None;
    let mut ptr_push_f32_id: Option<u32> = None;
    let mut push_u32_zero: Option<u32> = None;
    let mut var_ssbo: Option<u32> = None;
    let mut var_smem_ssbo: Option<u32> = None;
    let mut ptr_ssbo_u32_id: Option<u32> = None;
    let mut ssbo_u32_zero: Option<u32> = None;
    let mut var_sampled_image: Option<u32> = None;
    let mut ty_image_2d_id: Option<u32> = None;
    let mut ty_sampled_image_id: Option<u32> = None;
    let mut ptr_sampled_image_elem_id: Option<u32> = None;
    let mut ty_vec2f32_id: Option<u32> = None;
    let mut ty_vec2i32_id: Option<u32> = None;
    let mut var_storage_image: Option<u32> = None;
    let mut ty_storage_image_id: Option<u32> = None;
    let mut ty_vec2u32_id: Option<u32> = None;

    let uses_image_fetch = ir
        .insts
        .iter()
        .any(|i| matches!(i.op, IrOp::FetchTex2DComp { .. }));
    let uses_image_query = ir
        .insts
        .iter()
        .any(|i| matches!(i.op, IrOp::QueryImageSizeComp { .. }));
    if uses_image_query {
        push_inst(&mut e.capabilities, spv::OP_CAPABILITY, &[spv::CAPABILITY_IMAGE_QUERY]);
    }

    // Fase 15/16: declaracion compartida del tipo SSBO u32[] para Set 0 binding 0 (V# RW, 64 KiB)
    // y Set 0 binding 2 (constantes SMEM/SRT, 4 KiB) sin duplicar tipos SPIR-V.
    if ir.uses_ssbo || ir.uses_smem_ssbo {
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
            // Fase 16: omitir NonWritable cuando el Compute Shader emite escrituras MUBUF UAV.
            if !ir.writes_ssbo {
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
    }

    // Fase 17 (ABI v6): arreglo fijo de 8 combinedImageSamplers (`sampler2D[8]`) en
    // `Set 0` binding 1 para separar multiples texturas `T#` de la SRT (p. ej. escena/UI vs blue-noise).
    if ir.uses_sampled_image {
        let vec2_id = e.alloc_id();
        push_inst(&mut e.types_consts_vars, spv::OP_TYPE_VECTOR, &[vec2_id, e.ty_f32, 2]);
        ty_vec2f32_id = Some(vec2_id);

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

    // Fase 16: declaracion de imagen de almacenamiento UAV (Set 0 binding 3, RGBA8, Sampled=2)
    // para soportar `MimgOp::Store` (`OpImageWrite`) sin requerir `StorageImageWriteWithoutFormat`.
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
            &[simg_ty, e.ty_f32, spv::DIM_2D, 0, 0, 0, 2, spv::IMAGE_FORMAT_RGBA8],
        );
        ty_storage_image_id = Some(simg_ty);

        let ptr_simg = e.alloc_id();
        push_inst(
            &mut e.types_consts_vars,
            spv::OP_TYPE_POINTER,
            &[ptr_simg, spv::STORAGE_UNIFORM_CONSTANT, simg_ty],
        );
        let uv = e.declare_global_var(ptr_simg, spv::STORAGE_UNIFORM_CONSTANT);
        push_inst(&mut e.annotations, spv::OP_DECORATE, &[uv, spv::DEC_DESCRIPTOR_SET, 0]);
        push_inst(&mut e.annotations, spv::OP_DECORATE, &[uv, spv::DEC_BINDING, 3]);
        var_storage_image = Some(uv);
        interface_vars.push(uv);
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
        ShaderStage::Vertex if ir.uses_vertex_index => {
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
        _ => {}
    }

    // Salidas por etapa (Vertex siempre declara Position; Fragment siempre declara Color(0)).
    let mut var_out_pos: Option<u32> = None;
    let mut out_param_vars: HashMap<u8, u32> = HashMap::new();
    let mut out_color_vars: HashMap<u8, u32> = HashMap::new();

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
        // El pase Dynamic Rendering sobre CB0 es single-RT (colorAttachmentCount=1); declarar
        // unicamente Location 0 evita warnings de validacion por escrituras MRT1+ sin attachment.
        let ptr = e.ptr_out_vec4f32();
        let cv = e.declare_global_var(ptr, spv::STORAGE_OUTPUT);
        push_inst(
            &mut e.annotations,
            spv::OP_DECORATE,
            &[cv, spv::DEC_LOCATION, 0],
        );
        out_color_vars.insert(0, cv);
        interface_vars.push(cv);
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
    let label_id = e.alloc_id();
    push_inst(
        &mut e.functions,
        spv::OP_FUNCTION,
        &[e.ty_void, main_fn_id, 0, e.ty_fn_void],
    );
    push_inst(&mut e.functions, spv::OP_LABEL, &[label_id]);

    // Cargas únicas de variables compuestas de entrada (param0, Global/Local/Workgroup IDs).
    let mut loaded_frag_vecs: HashMap<u8, u32> = HashMap::new();
    let mut loaded_gid_vec: Option<u32> = None;
    let mut loaded_lid_vec: Option<u32> = None;
    let mut loaded_wgid_vec: Option<u32> = None;

    for inst in &ir.insts {
        if spv_ids[inst.id.0 as usize] != 0 {
            continue;
        }

        // Fase 16: operaciones UAV con efecto lateral (`OpImageWrite` / `OpStore`) que no
        // producen valor SSA; se emiten antes de reservar `res_id`.
        match inst.op {
            IrOp::StoreImage2D { x, y, r, g, b, a } => {
                let (Some(uv), Some(simg_ty), Some(vec2u_ty)) =
                    (var_storage_image, ty_storage_image_id, ty_vec2u32_id)
                else {
                    return Err("missing storage image declaration");
                };
                let img_val = e.alloc_id();
                push_inst(&mut e.functions, spv::OP_LOAD, &[simg_ty, img_val, uv]);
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
                continue;
            }
            IrOp::StoreSsboU32 { index, value } => {
                let (Some(sv), Some(ptr_u32), Some(z_u32)) =
                    (var_ssbo, ptr_ssbo_u32_id, ssbo_u32_zero)
                else {
                    return Err("missing RW SSBO declaration");
                };
                let mask_id = e.get_const_32(ValueType::U32, 0x3FFF);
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
            | IrOp::StoreSsboU32 { .. } => {}

            IrOp::LoadInput(sem) => match sem {
                InputSemantic::VertexIndex => {
                    let var = var_vertex_index.ok_or("missing VertexIndex variable")?;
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
            IrOp::SqrtF32(a) => {
                push_inst(
                    &mut e.functions,
                    spv::OP_EXT_INST,
                    &[res_ty, res_id, e.glsl_ext_id, spv::GLSL_SQRT, id_of(a)],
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
            IrOp::LoadSsboU32 { index } => {
                let (Some(sv), Some(ptr_u32), Some(z_u32)) =
                    (var_ssbo, ptr_ssbo_u32_id, ssbo_u32_zero)
                else {
                    return Err("missing SSBO declaration");
                };
                // Fase 15: acotamos el indice al SSBO V# de 64 KiB (16384 dwords, mascara 0x3FFF)
                // para soportar buffers de vertices/constantes completos sin accesos fuera de rango.
                let mask_id = e.get_const_32(ValueType::U32, 0x3FFF);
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
            IrOp::LoadSmemU32 { index } => {
                let (Some(sv), Some(ptr_u32), Some(z_u32)) =
                    (var_smem_ssbo, ptr_ssbo_u32_id, ssbo_u32_zero)
                else {
                    return Err("missing SMEM SSBO declaration");
                };
                // Fase 15: SSBO de constantes SMEM/SRT en Set 0 binding 2 (4096 B = 1024 dwords).
                let mask_id = e.get_const_32(ValueType::U32, 0x3FF);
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
        }
    }

    // 4) Emisión de exports hacia las variables Output.
    let mut wrote_pos = false;
    let mut wrote_color0 = false;
    let mut wrote_params: [bool; 4] = [false; 4];

    for exp in &ir.exports {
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
    } else if ir.stage == ShaderStage::Fragment && !wrote_color0 {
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

    push_inst(&mut e.functions, spv::OP_RETURN, &[]);
    push_inst(&mut e.functions, spv::OP_FUNCTION_END, &[]);

    Ok(e.finish())
}
