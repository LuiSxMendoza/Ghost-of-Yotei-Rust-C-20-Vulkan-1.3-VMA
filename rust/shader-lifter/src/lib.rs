//! `yotei-shader-lifter`: traducción RDNA2 / GFX10.3 (PS5) -> IR SSA -> SPIR-V 1.6.
//!
//! Arquitectura en tres etapas:
//! 1. [`rdna2_decode`]: decodificación binaria segura (32/64 bits, literales 0xFF, `EXP`, `SMEM`).
//! 2. [`ir`]: lowering hacia una representación intermedia SSA tipada (`F32`/`I32`/`U32`/`Bool`).
//! 3. [`spirv_emit`]: emisión de módulos SPIR-V 1.6 conformes para Vulkan 1.3 (`vkCreateShaderModule`).
//!
//! Además incluye [`rdna2_asm`] (mini-ensamblador y programas de muestra) y [`cache_key`]
//! (versionado ABI determinista para invalidación segura de `pipelines.vkcache`).

pub mod cache_key;
pub mod ir;
pub mod rdna2_asm;
pub mod rdna2_decode;
pub mod spirv_emit;

pub use cache_key::{hash_shader_key, LIFTER_ABI_HASH, LIFTER_ABI_VERSION};
pub use ir::{IrModule, IrStats, ShaderStage};
pub use rdna2_decode::{decode_rdna2, DecodedProgram};

/// Magic estandar de un modulo SPIR-V (`0x07230203` en little-endian).
pub const SPIRV_MAGIC: u32 = 0x0723_0203;

/// Version SPIR-V 1.6 codificada como `(major << 16) | (minor << 8)`.
pub const SPIRV_VERSION_1_6: u32 = 0x0001_0600;

/// Numero de palabras de la cabecera fisica de SPIR-V.
pub const SPIRV_HEADER_WORDS: usize = 5;

/// Instruccion `s_endpgm` de RDNA2 en little-endian (`00 00 81 BF`).
pub const S_ENDPGM_BYTES: [u8; 4] = [0x00, 0x00, 0x81, 0xBF];

/// Resultado completo del pipeline de traducción RDNA2 -> SPIR-V 1.6.
#[derive(Debug, Clone)]
pub struct LiftedShader {
    pub spirv_words: Vec<u32>,
    pub stats: IrStats,
    pub shader_key: u64,
}

/// Traduce un flujo de bytes de ISA RDNA2 a un módulo SPIR-V 1.6 para la etapa dada.
pub fn lift_rdna2_stage(stage: ShaderStage, isa_bytes: &[u8]) -> Result<LiftedShader, &'static str> {
    if isa_bytes.is_empty() {
        return Err("empty RDNA2 ISA input");
    }

    let decoded = rdna2_decode::decode_rdna2(isa_bytes);
    let ir_mod = ir::lower_decoded_to_ir(stage, &decoded)?;
    let spirv_words = spirv_emit::emit_spirv_from_ir(&ir_mod)?;
    let shader_key = cache_key::hash_shader_key(stage, isa_bytes);

    Ok(LiftedShader {
        spirv_words,
        stats: ir_mod.stats,
        shader_key,
    })
}

/// Traduce un flujo de bytes RDNA2 como shader `Compute` a SPIR-V 1.6 válido.
///
/// Conserva la firma histórica usada por `yotei_lift_shader`, emitiendo ahora un
/// módulo SPIR-V 1.6 completo válido para `vkCreateShaderModule` (e.g. con `s_endpgm`).
pub fn lift_rdna2_to_spirv(isa_bytes: &[u8]) -> Result<Vec<u32>, &'static str> {
    Ok(lift_rdna2_stage(ShaderStage::Compute, isa_bytes)?.spirv_words)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rdna2_asm::{
        sample_compute_rdna2, sample_triangle_fragment_rdna2, sample_triangle_vertex_rdna2,
        AsmSrc, Rdna2Asm,
    };
    use crate::rdna2_decode::{DecodedKind, ExportTarget, InstFamily, SoppOp, SrcOperand};

    fn assert_valid_spirv_header(words: &[u32]) {
        assert!(words.len() > SPIRV_HEADER_WORDS);
        assert_eq!(words[0], SPIRV_MAGIC);
        assert_eq!(words[1], SPIRV_VERSION_1_6);
        assert!(words[3] > 1, "el bound SPIR-V debe ser > 1");
        assert_eq!(words[4], 0);
    }

    #[test]
    fn empty_input_is_rejected() {
        assert!(lift_rdna2_to_spirv(&[]).is_err());
        assert!(lift_rdna2_stage(ShaderStage::Vertex, &[]).is_err());
    }

    #[test]
    fn endpgm_lifts_to_valid_spirv_1_6_header() {
        let words = lift_rdna2_to_spirv(&S_ENDPGM_BYTES).expect("SPIR-V valido para s_endpgm");
        assert_valid_spirv_header(&words);
    }

    #[test]
    fn decode_handles_32_and_64_bit_with_literals_and_exp() {
        let mut asm = Rdna2Asm::new();
        asm.s_mov_b32(0, AsmSrc::u32(0x1234_5678)) // 32b + literal 32b = 8B
            .v_mov_b32(1, AsmSrc::f32(0.125)) // 32b + literal 32b = 8B
            .v_fma_f32(2, AsmSrc::Vgpr(1), AsmSrc::f32(2.0), AsmSrc::f32(1.0)) // VOP3 = 8B
            .exp(ExportTarget::Pos(0), 0xF, true, false, [1, 2, 1, 2]) // EXP = 8B
            .s_endpgm(); // 4B

        let bytes = asm.into_bytes();
        let prog = decode_rdna2(&bytes);
        assert_eq!(prog.stats.unknown_opcodes, 0);
        assert_eq!(prog.stats.truncated_tail_bytes, 0);
        assert_eq!(prog.instructions.len(), 5);

        match &prog.instructions[0].kind {
            DecodedKind::Sop1 { sdst, ssrc0, .. } => {
                assert_eq!(*sdst, 0);
                assert_eq!(*ssrc0, SrcOperand::Literal32(0x1234_5678));
                assert_eq!(prog.instructions[0].byte_len, 8);
            }
            other => panic!("esperaba SOP1, obtuvo {other:?}"),
        }

        assert!(matches!(
            prog.instructions[3].kind,
            DecodedKind::Exp {
                target: ExportTarget::Pos(0),
                en_mask: 0xF,
                done: true,
                ..
            }
        ));
        assert!(matches!(
            prog.instructions[4].kind,
            DecodedKind::Sopp {
                op: SoppOp::EndPgm,
                ..
            }
        ));
    }

    #[test]
    fn decode_never_panics_on_unknown_or_truncated_bytes() {
        // 3 bytes desalineados
        let p1 = decode_rdna2(&[0xAA, 0xBB, 0xCC]);
        assert_eq!(p1.stats.unknown_opcodes, 1);
        assert_eq!(p1.stats.truncated_tail_bytes, 3);

        // Instrucción EXP (64 bits) truncada a 4 bytes
        let p2 = decode_rdna2(&[0x0F, 0x08, 0x00, 0xF8]);
        assert_eq!(p2.stats.unknown_opcodes, 1);
        assert!(matches!(
            p2.instructions[0].kind,
            DecodedKind::Unknown {
                family: InstFamily::Exp,
                word1: None,
                ..
            }
        ));

        // Basura aleatoria de longitudes varias
        let p3 = decode_rdna2(&[0xFF; 19]);
        assert!(!p3.instructions.is_empty());
    }

    #[test]
    fn vertex_fragment_compute_samples_lift_cleanly() {
        let vs_isa = sample_triangle_vertex_rdna2();
        let fs_isa = sample_triangle_fragment_rdna2();
        let cs_isa = sample_compute_rdna2();

        let vs = lift_rdna2_stage(ShaderStage::Vertex, &vs_isa).expect("VS RDNA2 -> SPIR-V");
        let fs = lift_rdna2_stage(ShaderStage::Fragment, &fs_isa).expect("FS RDNA2 -> SPIR-V");
        let cs = lift_rdna2_stage(ShaderStage::Compute, &cs_isa).expect("CS RDNA2 -> SPIR-V");

        assert_valid_spirv_header(&vs.spirv_words);
        assert_valid_spirv_header(&fs.spirv_words);
        assert_valid_spirv_header(&cs.spirv_words);

        assert_eq!(vs.stats.unknown_opcodes, 0);
        assert_eq!(fs.stats.unknown_opcodes, 0);
        assert_eq!(cs.stats.unknown_opcodes, 0);
        assert!(vs.stats.export_count >= 2);
        assert!(fs.stats.export_count >= 1);
        assert!(vs.stats.uses_push_constants);
        assert!(fs.stats.uses_push_constants);
    }

    #[test]
    fn cache_keys_differ_across_stages_and_inputs() {
        let vs = sample_triangle_vertex_rdna2();
        let fs = sample_triangle_fragment_rdna2();
        let k_vs = hash_shader_key(ShaderStage::Vertex, &vs);
        let k_vs_as_fs = hash_shader_key(ShaderStage::Fragment, &vs);
        let k_fs = hash_shader_key(ShaderStage::Fragment, &fs);

        assert_ne!(LIFTER_ABI_HASH, 0);
        assert_ne!(k_vs, k_vs_as_fs);
        assert_ne!(k_vs, k_fs);
        assert_eq!(k_vs, hash_shader_key(ShaderStage::Vertex, &vs));
    }

    #[test]
    fn ir_covers_scalar_alu_and_transcendentals() {
        let mut asm = Rdna2Asm::new();
        asm.s_mov_b32(4, AsmSrc::InlineInt(10))
            .s_add_u32(4, AsmSrc::Sgpr(4), AsmSrc::InlineInt(5))
            .s_mul_i32(5, AsmSrc::Sgpr(4), AsmSrc::InlineInt(2))
            .v_cvt_f32_i32(1, AsmSrc::Sgpr(5))
            .v_rcp_f32(2, AsmSrc::Vgpr(1))
            .v_sin_f32(3, AsmSrc::Vgpr(2))
            .v_cos_f32(4, AsmSrc::Vgpr(2))
            .v_sub_f32(3, AsmSrc::Vgpr(3), 4)
            .v_and_b32(5, AsmSrc::InlineInt(3), 0)
            .exp(ExportTarget::Mrt(0), 0xF, true, true, [1, 2, 3, 4])
            .s_endpgm();

        let lifted = lift_rdna2_stage(ShaderStage::Fragment, &asm.into_bytes())
            .expect("Fragment con ALU escalar y trascendentales");
        assert_valid_spirv_header(&lifted.spirv_words);
        assert_eq!(lifted.stats.unknown_opcodes, 0);
        assert!(lifted.stats.ir_ops >= 8);
    }

    #[test]
    fn spirv_passes_external_spirv_val_if_present() {
        // Si el Vulkan SDK local provee spirv-val.exe, validamos formalmente cada módulo SPIR-V 1.6.
        let Ok(sdk) = std::env::var("VULKAN_SDK") else {
            return;
        };
        let val_path = std::path::PathBuf::from(sdk).join("Bin").join("spirv-val.exe");
        if !val_path.exists() {
            return;
        }

        let cases = [
            (ShaderStage::Vertex, sample_triangle_vertex_rdna2()),
            (ShaderStage::Fragment, sample_triangle_fragment_rdna2()),
            (ShaderStage::Compute, sample_compute_rdna2()),
            (ShaderStage::Compute, S_ENDPGM_BYTES.to_vec()),
        ];

        let tmp_dir = std::env::temp_dir();
        for (idx, (stage, isa)) in cases.iter().enumerate() {
            let lifted = lift_rdna2_stage(*stage, isa).expect("lift");
            let spv_path = tmp_dir.join(format!("yotei_test_{idx}.spv"));
            let bytes: Vec<u8> = lifted
                .spirv_words
                .iter()
                .flat_map(|w| w.to_le_bytes())
                .collect();
            std::fs::write(&spv_path, &bytes).expect("write temp spv");

            let out = std::process::Command::new(&val_path)
                .args(["--target-env", "vulkan1.3"])
                .arg(&spv_path)
                .output()
                .expect("run spirv-val");
            let _ = std::fs::remove_file(&spv_path);

            assert!(
                out.status.success(),
                "spirv-val fallo para {stage:?}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }
}
