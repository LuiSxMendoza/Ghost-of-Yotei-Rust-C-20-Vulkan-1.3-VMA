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
pub use ir::{IrModule, IrStats, LiftOptions, ShaderStage, MAX_SAMPLED_TEXTURES};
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
    lift_rdna2_stage_with_options(stage, isa_bytes, LiftOptions::default())
}

/// Fase 17: traduce ISA RDNA2 a SPIR-V 1.6 inyectando opciones PM4 reales
/// (`workgroup_size` para `LocalSize` y `compute_pgm_rsrc2` para `WorkgroupId`).
pub fn lift_rdna2_stage_with_options(
    stage: ShaderStage,
    isa_bytes: &[u8],
    opts: LiftOptions,
) -> Result<LiftedShader, &'static str> {
    if isa_bytes.is_empty() {
        return Err("empty RDNA2 ISA input");
    }

    let decoded = rdna2_decode::decode_rdna2(isa_bytes);
    let ir_mod = ir::lower_decoded_to_ir_with_options(stage, &decoded, opts)?;
    let spirv_words = spirv_emit::emit_spirv_from_ir(&ir_mod)?;
    let shader_key = cache_key::hash_shader_key_with_options(stage, isa_bytes, opts);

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

    #[test]
    fn fase14_real_menu_vs_and_ps_lift_and_validate() {
        // Bytecode RDNA2 real capturado del menu post-splash:
        // VS/NGG `0x8000416a00` (MUBUF LoadDwordx3/x2 + Exp Pos(0) + Exp Param(0))
        let vs_bytes: [u8; 112] = [
            0x01, 0x00, 0xa0, 0xbf, 0x03, 0xff, 0xeb, 0x93, 0x08, 0x00, 0x08, 0x00, 0x03, 0xff,
            0x00, 0x87, 0xff, 0x00, 0x00, 0x00, 0x6b, 0x8c, 0x6a, 0x8f, 0x00, 0x6a, 0x7c, 0x88,
            0x00, 0x00, 0x80, 0xbf, 0x09, 0x00, 0x90, 0xbf, 0xc0, 0x6b, 0xea, 0x81, 0xc1, 0x6a,
            0xfe, 0x90, 0x41, 0x09, 0x00, 0xf8, 0x00, 0x00, 0x00, 0x00, 0xc0, 0x00, 0xea, 0x81,
            0x0f, 0xff, 0x8c, 0xbf, 0xc1, 0x6a, 0xfe, 0x90, 0x00, 0x20, 0x38, 0xe0, 0x05, 0x00,
            0x02, 0x80, 0x84, 0x0a, 0x08, 0x4a, 0x00, 0x20, 0x34, 0xe0, 0x04, 0x04, 0x02, 0x80,
            0x71, 0x3f, 0x8c, 0xbf, 0xcf, 0x08, 0x00, 0xf8, 0x00, 0x01, 0x02, 0x03, 0x70, 0x3f,
            0x8c, 0xbf, 0x03, 0x02, 0x00, 0xf8, 0x04, 0x05, 0x00, 0x00, 0x00, 0x00, 0x81, 0xbf,
        ];
        let vs = lift_rdna2_stage(ShaderStage::Vertex, &vs_bytes).expect("lift real VS");
        assert!(vs.spirv_words.len() > 20);
        assert_eq!(vs.spirv_words[0], SPIRV_MAGIC);
        assert!(vs.stats.unknown_opcodes == 0);

        // PS real `0x80003f9b00` (SMEM + VINTRP + MIMG Sample/SampleLz + CvtPkrtzF16 + Exp Mrt0 compr)
        let ps_hex = concat!(
            "0300a0bf0a03fcbe0204a4be0404a6be000310f4000000fa00070cf4400000fa",
            "ff03eabe0c92163eff03ebbed4f2bb40060484be080486beff0389be1c2e4d3b",
            "000200f4600000fa7e0480be7e0afebe00000cc8000110c801000dc8010111c8",
            "7fc08cbf050041d51c067a00080780f003002301060041d51d087a0008019cf0",
            "05032500713f8cbf6a000e4202bca4bf6a02104202bca4bf6a040c4202bca4bf",
            "6b000842c1bc813e6b020a42c1bc813e07010e42e280cb4008031042e280cb40",
            "06051242e280cb406b040c42c1bc813e040108423c99a03d070041d5000fca03",
            "080041d50111ca03090041d50213ca0305030a423c99a03d06050c423c99a03d",
            "07550e7e0855107e0955127e703f8cbf030041d5033f8000000f001001110210",
            "02130e1000090010010b0410070d0210f94e0a7e00062600f94e0c7e02062600",
            "f94e087e01062600f9000c7c0982860621000010220a0a10220c0c1022080810",
            "f9040c7c0984860621040410054b0a7e064b0c7e044b087eff020c7c1c2e4d3b",
            "21020210050041d505472000060041d506472000040041d504472000000001d5",
            "05010a00020001d506051200040302020007000602070406010702060005005e",
            "01002fd501e501000004febe0f1c00f800010000000081bf"
        );
        let ps_bytes: Vec<u8> = (0..ps_hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&ps_hex[i..i + 2], 16).unwrap())
            .collect();
        let ps = lift_rdna2_stage(ShaderStage::Fragment, &ps_bytes).expect("lift real PS");
        assert!(ps.spirv_words.len() > 20);
        assert_eq!(ps.spirv_words[0], SPIRV_MAGIC);
        assert!(ps.stats.unknown_opcodes == 0);

        // Validar formalmente ambos modulos SPIR-V 1.6 con spirv-val.exe si el SDK esta presente.
        if let Ok(sdk) = std::env::var("VULKAN_SDK") {
            let val_path = std::path::PathBuf::from(sdk).join("Bin").join("spirv-val.exe");
            if val_path.exists() {
                let tmp_dir = std::env::temp_dir();
                for (tag, words) in [("vs_real", &vs.spirv_words), ("ps_real", &ps.spirv_words)] {
                    let spv_path = tmp_dir.join(format!("yotei_p14_{tag}.spv"));
                    let raw: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
                    std::fs::write(&spv_path, &raw).expect("write temp spv");
                    let out = std::process::Command::new(&val_path)
                        .args(["--target-env", "vulkan1.3"])
                        .arg(&spv_path)
                        .output()
                        .expect("run spirv-val");
                    let _ = std::fs::remove_file(&spv_path);
                    assert!(
                        out.status.success(),
                        "spirv-val fallo para {tag}: {}",
                        String::from_utf8_lossy(&out.stderr)
                    );
                }
            }
        }
    }

    #[test]
    fn fase15_smem_ssbo_sample_ext_and_vertex_mubuf_validate() {
        assert!(LIFTER_ABI_VERSION >= 4);

        // 1) Verificar que VS real 0x8000416a00 activa SSBO V# y VertexIndex para multi-MUBUF.
        let vs_bytes: [u8; 112] = [
            0x01, 0x00, 0xa0, 0xbf, 0x03, 0xff, 0xeb, 0x93, 0x08, 0x00, 0x08, 0x00, 0x03, 0xff,
            0x00, 0x87, 0xff, 0x00, 0x00, 0x00, 0x6b, 0x8c, 0x6a, 0x8f, 0x00, 0x6a, 0x7c, 0x88,
            0x00, 0x00, 0x80, 0xbf, 0x09, 0x00, 0x90, 0xbf, 0xc0, 0x6b, 0xea, 0x81, 0xc1, 0x6a,
            0xfe, 0x90, 0x41, 0x09, 0x00, 0xf8, 0x00, 0x00, 0x00, 0x00, 0xc0, 0x00, 0xea, 0x81,
            0x0f, 0xff, 0x8c, 0xbf, 0xc1, 0x6a, 0xfe, 0x90, 0x00, 0x20, 0x38, 0xe0, 0x05, 0x00,
            0x02, 0x80, 0x84, 0x0a, 0x08, 0x4a, 0x00, 0x20, 0x34, 0xe0, 0x04, 0x04, 0x02, 0x80,
            0x71, 0x3f, 0x8c, 0xbf, 0xcf, 0x08, 0x00, 0xf8, 0x00, 0x01, 0x02, 0x03, 0x70, 0x3f,
            0x8c, 0xbf, 0x03, 0x02, 0x00, 0xf8, 0x04, 0x05, 0x00, 0x00, 0x00, 0x00, 0x81, 0xbf,
        ];
        let vs_dec = decode_rdna2(&vs_bytes);
        let vs_ir = ir::lower_decoded_to_ir(ShaderStage::Vertex, &vs_dec).expect("lower VS");
        assert!(vs_ir.uses_ssbo);
        assert!(vs_ir.uses_vertex_index);
        let vs_spv = spirv_emit::emit_spirv_from_ir(&vs_ir).expect("emit VS spv");
        assert_valid_spirv_header(&vs_spv);

        // 2) Shader PS sintetico con SMEM offset=64 (Set 0 binding 2) + MIMG SampleExt (op=55) + EXP MRT0.
        let mut ps_words: Vec<u32> = Vec::new();
        // s_load_dwordx4 s[4:7], s[0:1], 0x40 (SMEM op=2, sdata=4, sbase=0, offset=64)
        ps_words.push(0xF408_0100);
        ps_words.push(0xFA00_0040);
        // image_sample_ext (MIMG op=55, dmask=0xF, vdata=v0, vaddr=v0, srsrc=s[4:11], ssamp=s[12:15])
        ps_words.push(0xF0DC_0F00);
        ps_words.push(0x0061_0000);
        // exp mrt0 v0, v1, v2, v3 done (en=0xF, target=0, done=1)
        ps_words.push(0xF800_080F);
        ps_words.push(0x0302_0100);
        // s_endpgm
        ps_words.push(0xBF81_0000);
        let ps_bytes: Vec<u8> = ps_words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let ps_dec = decode_rdna2(&ps_bytes);
        assert_eq!(ps_dec.stats.unknown_opcodes, 0);
        let ps_ir = ir::lower_decoded_to_ir(ShaderStage::Fragment, &ps_dec).expect("lower PS");
        assert!(ps_ir.uses_smem_ssbo);
        assert!(ps_ir.uses_sampled_image);
        let ps_spv = spirv_emit::emit_spirv_from_ir(&ps_ir).expect("emit PS spv");
        assert_valid_spirv_header(&ps_spv);

        if let Ok(sdk) = std::env::var("VULKAN_SDK") {
            let val_path = std::path::PathBuf::from(sdk).join("Bin").join("spirv-val.exe");
            if val_path.exists() {
                let tmp_dir = std::env::temp_dir();
                for (tag, words) in [("p15_vs", &vs_spv), (("p15_ps_smem_ext"), &ps_spv)] {
                    let spv_path = tmp_dir.join(format!("yotei_{tag}.spv"));
                    let raw: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
                    std::fs::write(&spv_path, &raw).expect("write temp spv");
                    let out = std::process::Command::new(&val_path)
                        .args(["--target-env", "vulkan1.3"])
                        .arg(&spv_path)
                        .output()
                        .expect("run spirv-val");
                    let _ = std::fs::remove_file(&spv_path);
                    assert!(
                        out.status.success(),
                        "spirv-val fallo para {tag}: {}",
                        String::from_utf8_lossy(&out.stderr)
                    );
                }
            }
        }
    }

    #[test]
    fn fase16_compute_uav_storage_image_and_rw_ssbo_validate() {
        assert!(LIFTER_ABI_VERSION >= 5);

        // 1) Compute Shader con MIMG Store (image_store, raw_op=8, dmask=0xF) + MUBUF StoreDwordx4
        //    (raw_op=30, off=16) para validar Set 0 binding 3 (storageImage) y binding 0 (SSBO RW).
        let cs_words: [u32; 5] = [
            0xF020_0F00, // image_store v[4:7], v[0:1], s[4:11] dmask:0xf
            0x0001_0400,
            0xE078_0010, // buffer_store_dwordx4 v[4:7], v0, s[4:7], 0 offset:16
            0x0001_0400,
            0xBF81_0000, // s_endpgm
        ];
        let cs_bytes: Vec<u8> = cs_words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let cs_dec = decode_rdna2(&cs_bytes);
        assert_eq!(cs_dec.stats.unknown_opcodes, 0);
        let cs_ir = ir::lower_decoded_to_ir(ShaderStage::Compute, &cs_dec).expect("lower CS UAV");
        assert!(cs_ir.uses_storage_image, "debe activar storageImage en Set 0 binding 3");
        assert!(cs_ir.uses_ssbo, "debe activar SSBO en Set 0 binding 0");
        assert!(cs_ir.writes_ssbo, "debe marcar escritura RW en SSBO");
        let cs_spv = spirv_emit::emit_spirv_from_ir(&cs_ir).expect("emit CS UAV spv");
        assert_valid_spirv_header(&cs_spv);

        // 2) En Fragment Shader, MIMG Store y MUBUF Store no deben emitir escrituras UAV.
        let fs_ir = ir::lower_decoded_to_ir(ShaderStage::Fragment, &cs_dec).expect("lower FS");
        assert!(!fs_ir.uses_storage_image);
        assert!(!fs_ir.writes_ssbo);
        let fs_spv = spirv_emit::emit_spirv_from_ir(&fs_ir).expect("emit FS spv");
        assert_valid_spirv_header(&fs_spv);

        if let Ok(sdk) = std::env::var("VULKAN_SDK") {
            let val_path = std::path::PathBuf::from(sdk).join("Bin").join("spirv-val.exe");
            if val_path.exists() {
                let tmp_dir = std::env::temp_dir();
                for (tag, words) in [("p16_cs_uav", &cs_spv), ("p16_fs_guard", &fs_spv)] {
                    let spv_path = tmp_dir.join(format!("yotei_{tag}.spv"));
                    let raw: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
                    std::fs::write(&spv_path, &raw).expect("write temp spv");
                    let out = std::process::Command::new(&val_path)
                        .args(["--target-env", "vulkan1.3"])
                        .arg(&spv_path)
                        .output()
                        .expect("run spirv-val");
                    let _ = std::fs::remove_file(&spv_path);
                    assert!(
                        out.status.success(),
                        "spirv-val fallo para {tag}: {}",
                        String::from_utf8_lossy(&out.stderr)
                    );
                }
            }
        }
    }

    #[test]
    fn fase17_multitex_sampler_array_and_dynamic_localsize_validate() {
        assert!(LIFTER_ABI_VERSION >= 6);

        // 1) PS real `0x80003f9b00`: debe detectar al menos 2 slots T# distintos en `sampler2D[8]`.
        let ps_hex = concat!(
            "0300a0bf0a03fcbe0204a4be0404a6be000310f4000000fa00070cf4400000fa",
            "ff03eabe0c92163eff03ebbed4f2bb40060484be080486beff0389be1c2e4d3b",
            "000200f4600000fa7e0480be7e0afebe00000cc8000110c801000dc8010111c8",
            "7fc08cbf050041d51c067a00080780f003002301060041d51d087a0008019cf0",
            "05032500713f8cbf6a000e4202bca4bf6a02104202bca4bf6a040c4202bca4bf",
            "6b000842c1bc813e6b020a42c1bc813e07010e42e280cb4008031042e280cb40",
            "06051242e280cb406b040c42c1bc813e040108423c99a03d070041d5000fca03",
            "080041d50111ca03090041d50213ca0305030a423c99a03d06050c423c99a03d",
            "07550e7e0855107e0955127e703f8cbf030041d5033f8000000f001001110210",
            "02130e1000090010010b0410070d0210f94e0a7e00062600f94e0c7e02062600",
            "f94e087e01062600f9000c7c0982860621000010220a0a10220c0c1022080810",
            "f9040c7c0984860621040410054b0a7e064b0c7e044b087eff020c7c1c2e4d3b",
            "21020210050041d505472000060041d506472000040041d504472000000001d5",
            "05010a00020001d506051200040302020007000602070406010702060005005e",
            "01002fd501e501000004febe0f1c00f800010000000081bf"
        );
        let ps_bytes: Vec<u8> = (0..ps_hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&ps_hex[i..i + 2], 16).unwrap())
            .collect();
        let ps = lift_rdna2_stage(ShaderStage::Fragment, &ps_bytes).expect("lift PS ABI v6");
        assert_valid_spirv_header(&ps.spirv_words);
        assert!(
            ps.stats.sampled_tex_slots >= 2,
            "PS 0x80003f9b00 debe muestrear >=2 slots T#, obtenido {}",
            ps.stats.sampled_tex_slots
        );

        // 2) Compute Shader con LocalSize dinamico (8, 8, 1) y COMPUTE_PGM_RSRC2
        //    (user_sgpr=2, tgid_x_en=1, tgid_y_en=1) escribiendo a storageImage UAV.
        let cs_words: [u32; 3] = [
            0xF020_0F00, // image_store v[4:7], v[0:1], s[4:11] dmask:0xf
            0x0001_0400,
            0xBF81_0000, // s_endpgm
        ];
        let cs_bytes: Vec<u8> = cs_words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let opts = LiftOptions {
            workgroup_size: [8, 8, 1],
            compute_pgm_rsrc2: (2u32 << 1) | (1u32 << 7) | (1u32 << 8),
        };
        let cs_dec = decode_rdna2(&cs_bytes);
        let cs_ir = ir::lower_decoded_to_ir_with_options(ShaderStage::Compute, &cs_dec, opts)
            .expect("lower CS Fase 17");
        assert_eq!(cs_ir.workgroup_size, [8, 8, 1]);
        assert!(cs_ir.uses_local_invocation_id);
        assert!(cs_ir.uses_workgroup_id);
        let cs = lift_rdna2_stage_with_options(ShaderStage::Compute, &cs_bytes, opts)
            .expect("lift CS ABI v6");
        assert_valid_spirv_header(&cs.spirv_words);
        // Las claves de cache deben diferenciar distintos LocalSize / RSRC2.
        let k_a = cache_key::hash_shader_key_with_options(ShaderStage::Compute, &cs_bytes, opts);
        let k_b = cache_key::hash_shader_key_with_options(
            ShaderStage::Compute,
            &cs_bytes,
            LiftOptions { workgroup_size: [16, 4, 1], ..opts },
        );
        assert_ne!(k_a, k_b);

        if let Ok(sdk) = std::env::var("VULKAN_SDK") {
            let val_path = std::path::PathBuf::from(sdk).join("Bin").join("spirv-val.exe");
            if val_path.exists() {
                let tmp_dir = std::env::temp_dir();
                for (tag, words) in [("p17_ps_multitex", &ps.spirv_words), ("p17_cs_localsize", &cs.spirv_words)] {
                    let spv_path = tmp_dir.join(format!("yotei_{tag}.spv"));
                    let raw: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
                    std::fs::write(&spv_path, &raw).expect("write temp spv");
                    let out = std::process::Command::new(&val_path)
                        .args(["--target-env", "vulkan1.3"])
                        .arg(&spv_path)
                        .output()
                        .expect("run spirv-val");
                    let _ = std::fs::remove_file(&spv_path);
                    assert!(
                        out.status.success(),
                        "spirv-val fallo para {tag}: {}",
                        String::from_utf8_lossy(&out.stderr)
                    );
                }
            }
        }
    }

    #[test]
    fn fase18_image_fetch_get_resinfo_nsa_and_srt_offsets_validate() {
        assert_eq!(LIFTER_ABI_VERSION, 7);

        // PS sintetico RDNA2: carga 2 T# en s[8:15] (SRT+0x40 = dword 16) y s[16:23] (SRT+0x338 = dword 206),
        // ejecuta image_get_resinfo (op=0x0E), image_load (op=0x00, dmask=0xF) con NSA y exporta mrt0.
        // s_load_dwordx8 s[8:15], s[0:1], 0x40  -> SMEM op=0x03: w0=0xF40C_0200, w1=0x0000_0040
        // s_load_dwordx8 s[16:23], s[0:1], 0x338 -> SMEM op=0x03: w0=0xF40C_0400, w1=0x0000_0338
        // image_get_resinfo v[0:3], v0, s[8:15] dmask:0xf dim:SQ_RSRC_IMG_2D -> MIMG op=0x0E
        // image_load v[4:7], v[0:1], s[16:23] dmask:0xf dim:SQ_RSRC_IMG_2D -> MIMG op=0x00
        // exp mrt0 v4, v5, v6, v7 done compr:0
        // s_endpgm
        let words: [u32; 11] = [
            0xF40C_0200,
            0x0000_0040,
            0xF40C_0400,
            0x0000_0338,
            0xF038_0F00, // MIMG op=0x0E (0x0E<<18 = 0x38_0000), dmask=0xF
            0x0002_0000, // srsrc = s8 (2*4), vdata=v0, vaddr=v0
            0xF000_0F00, // MIMG op=0x00 (Load), dmask=0xF
            0x0004_0400, // srsrc = s16 (4*4), vdata=v4, vaddr=v0
            0xF800_1C0F, // exp mrt0 done
            0x0706_0504, // v4, v5, v6, v7
            0xBF81_0000, // s_endpgm
        ];
        let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let dec = decode_rdna2(&bytes);
        assert!(dec.instructions.iter().any(|i| matches!(
            i.kind,
            rdna2_decode::DecodedKind::Mimg { op: rdna2_decode::MimgOp::GetResInfo, .. }
        )));
        assert!(dec.instructions.iter().any(|i| matches!(
            i.kind,
            rdna2_decode::DecodedKind::Mimg { op: rdna2_decode::MimgOp::Load, .. }
        )));

        let ir_mod = ir::lower_decoded_to_ir(ShaderStage::Fragment, &dec).expect("lower Fase 18");
        assert!(ir_mod.insts.iter().any(|i| matches!(i.op, ir::IrOp::QueryImageSizeComp { .. })));
        assert!(ir_mod.insts.iter().any(|i| matches!(i.op, ir::IrOp::FetchTex2DComp { .. })));
        assert_eq!(ir_mod.sampled_tex_slots, 2);
        assert_eq!(ir_mod.sampled_tex_srt_dwords[0], 16);
        assert_eq!(ir_mod.sampled_tex_srt_dwords[1], 206);

        let lifted = lift_rdna2_stage(ShaderStage::Fragment, &bytes).expect("lift Fase 18");
        assert_valid_spirv_header(&lifted.spirv_words);
        assert_eq!(lifted.stats.sampled_tex_slots, 2);
        assert_eq!(lifted.stats.sampled_tex_srt_dwords[0], 16);
        assert_eq!(lifted.stats.sampled_tex_srt_dwords[1], 206);

        if let Ok(sdk) = std::env::var("VULKAN_SDK") {
            let val_path = std::path::PathBuf::from(sdk).join("Bin").join("spirv-val.exe");
            if val_path.exists() {
                let spv_path = std::env::temp_dir().join("yotei_p18_fetch_resinfo.spv");
                let raw: Vec<u8> = lifted.spirv_words.iter().flat_map(|w| w.to_le_bytes()).collect();
                std::fs::write(&spv_path, &raw).expect("write temp spv");
                let out = std::process::Command::new(&val_path)
                    .args(["--target-env", "vulkan1.3"])
                    .arg(&spv_path)
                    .output()
                    .expect("run spirv-val");
                let _ = std::fs::remove_file(&spv_path);
                assert!(
                    out.status.success(),
                    "spirv-val fallo para p18_fetch_resinfo: {}",
                    String::from_utf8_lossy(&out.stderr)
                );
            }
        }
    }
}
