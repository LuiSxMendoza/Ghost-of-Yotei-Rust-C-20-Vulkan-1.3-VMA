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
pub use ir::{
    IrModule, IrStats, LiftOptions, ShaderStage, INDIRECT_SMEM_BASE_DWORD,
    INDIRECT_SMEM_SLOT_DWORDS, MAX_INDIRECT_SMEM_SLOTS, MAX_SAMPLED_TEX3D, MAX_SAMPLED_TEXTURES,
    MAX_SSBO_SLOTS, MAX_UAV_3D_IMAGES, MAX_VS_CBV_SLOTS, MAX_VS_SRT_SLOTS, SMEM_SSBO_MAX_DWORDS,
    SSBO_META_BASE_DWORD, SSBO_META_STRIDE_DWORDS, SSBO_SLOT_KIND_INLINE_UD, SSBO_SLOT_KIND_NONE,
    SSBO_SLOT_KIND_SRT_DWORD, SSBO_SLOT_KIND_VS_FETCH_TABLE, SSBO_SLOT_KIND_VS_SUB_SRT,
    VS_CBV_BASE_DWORD, VS_CBV_STRIDE_DWORDS, VS_SRT_BASE_DWORD, VS_SRT_STRIDE_DWORDS,
};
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
    lift_rdna2_stage_with_mrt_mask(stage, isa_bytes, opts, 0xFF)
}

/// Fase 22 (Bloque 2): traduce ISA RDNA2 a SPIR-V 1.6 filtrando salidas de color
/// de Fragment por `active_mrt_mask` (los bits a 0 omiten `Location k` no enlazados).
pub fn lift_rdna2_stage_with_mrt_mask(
    stage: ShaderStage,
    isa_bytes: &[u8],
    opts: LiftOptions,
    active_mrt_mask: u8,
) -> Result<LiftedShader, &'static str> {
    if isa_bytes.is_empty() {
        return Err("empty RDNA2 ISA input");
    }

    let decoded = rdna2_decode::decode_rdna2(isa_bytes);
    let ir_mod = ir::lower_decoded_to_ir_with_options(stage, &decoded, opts)?;
    let spirv_words = spirv_emit::emit_spirv_from_ir_with_mrt(&ir_mod, active_mrt_mask)?;
    let shader_key = cache_key::hash_shader_key_with_options_and_mrt(
        stage,
        isa_bytes,
        opts,
        active_mrt_mask,
    );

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
        // VS/NGG `0x8000416a00` (MUBUF LoadDwordx4/x2 + Exp Pos(0) + Exp Param(0))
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
        assert!(vs_ir.uses_ssbo || vs_ir.ssbo_slot_count > 0);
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
        assert!(
            cs_ir.uses_ssbo || cs_ir.ssbo_slot_count > 0,
            "debe activar SSBO en Set 0 binding 0 o binding 7"
        );
        assert!(
            cs_ir.writes_ssbo || cs_ir.ssbo_write_mask != 0,
            "debe marcar escritura RW en SSBO"
        );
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
    fn fase19_exp_compr_f16x2_and_gather4_lz_validate() {
        // 1) EXP compr f16x2: `v_mov_b32 v0, 0x3C003C00` (dos mitades f16 = 1.0) + `exp mrt0`
        //    con compr=true y en_mask=0x3 (solo R,G activos; B/A deben quedar None).
        let mut asm = Rdna2Asm::new();
        asm.v_mov_b32(0, AsmSrc::u32(0x3C00_3C00))
            .exp_with_compr(ExportTarget::Mrt(0), 0x3, true, true, true, [0, 0, 0, 0])
            .s_endpgm();
        let exp_bytes = asm.into_bytes();
        let exp_dec = decode_rdna2(&exp_bytes);
        assert!(exp_dec.instructions.iter().any(|i| matches!(
            i.kind,
            DecodedKind::Exp { compr: true, en_mask: 0x3, .. }
        )));
        let exp_ir = ir::lower_decoded_to_ir(ShaderStage::Fragment, &exp_dec).expect("lower exp compr");
        assert!(exp_ir
            .insts
            .iter()
            .any(|i| matches!(i.op, ir::IrOp::UnpackHalf2x16 { .. })));
        let mrt0 = exp_ir
            .exports
            .iter()
            .find(|e| e.target == ir::ExportTargetIr::Color(0))
            .expect("export mrt0");
        assert_eq!(mrt0.mask, 0x3);
        assert!(mrt0.components[0].is_some() && mrt0.components[1].is_some());
        assert!(mrt0.components[2].is_none() && mrt0.components[3].is_none());
        let exp_lifted = lift_rdna2_stage(ShaderStage::Fragment, &exp_bytes).expect("lift exp compr");
        assert_valid_spirv_header(&exp_lifted.spirv_words);

        // 2) MIMG 0x47 = IMAGE_GATHER4_LZ: carga T# en s[8:11] (SRT+0x40 = dword 16),
        //    gather4_lz dmask=1 (canal R) vdata=v4, vaddr=v0/v1 y exporta mrt0 v4..v7.
        let words: [u32; 7] = [
            0xF40C_0200, // s_load_dwordx4 s[8:11], s[0:1], 0x40
            0x0000_0040,
            0xF11C_0100, // MIMG op=0x47 (Gather4Lz), dmask=0x1
            0x0002_0400, // srsrc=s8 (2*4), vdata=v4, vaddr=v0, vaddr_y=v1
            0xF800_180F, // exp mrt0 done vm (compr=0)
            0x0706_0504, // v4, v5, v6, v7
            0xBF81_0000, // s_endpgm
        ];
        let gather_bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let gather_dec = decode_rdna2(&gather_bytes);
        assert!(gather_dec.instructions.iter().any(|i| matches!(
            i.kind,
            DecodedKind::Mimg { op: rdna2_decode::MimgOp::Gather4Lz, dmask: 1, .. }
        )));
        let gather_ir =
            ir::lower_decoded_to_ir(ShaderStage::Fragment, &gather_dec).expect("lower gather4_lz");
        assert_eq!(
            gather_ir
                .insts
                .iter()
                .filter(|i| matches!(i.op, ir::IrOp::GatherTex2DComp { .. }))
                .count(),
            4
        );
        assert_eq!(gather_ir.sampled_tex_slots, 1);
        assert_eq!(gather_ir.sampled_tex_srt_dwords[0], 16);
        let gather_lifted =
            lift_rdna2_stage(ShaderStage::Fragment, &gather_bytes).expect("lift gather4_lz");
        assert_valid_spirv_header(&gather_lifted.spirv_words);

        if let Ok(sdk) = std::env::var("VULKAN_SDK") {
            let val_path = std::path::PathBuf::from(sdk).join("Bin").join("spirv-val.exe");
            if val_path.exists() {
                for (tag, lifted) in [("exp_compr", &exp_lifted), ("gather4_lz", &gather_lifted)] {
                    let spv_path = std::env::temp_dir().join(format!("yotei_p19_{tag}.spv"));
                    let raw: Vec<u8> =
                        lifted.spirv_words.iter().flat_map(|w| w.to_le_bytes()).collect();
                    std::fs::write(&spv_path, &raw).expect("write temp spv");
                    let out = std::process::Command::new(&val_path)
                        .args(["--target-env", "vulkan1.3"])
                        .arg(&spv_path)
                        .output()
                        .expect("run spirv-val");
                    let _ = std::fs::remove_file(&spv_path);
                    assert!(
                        out.status.success(),
                        "spirv-val fallo para p19_{tag}: {}",
                        String::from_utf8_lossy(&out.stderr)
                    );
                }
            }
        }
    }

    #[test]
    fn fase18_image_fetch_get_resinfo_nsa_and_srt_offsets_validate() {
        assert_eq!(LIFTER_ABI_VERSION, 35);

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
            0xFA00_0040, // soffset=125 (NULL en GFX10.3)
            0xF40C_0400,
            0xFA00_0338, // soffset=125 (NULL en GFX10.3)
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

    #[test]
    fn fase19_sdwa_vopc_and_gfx10_vop_ops_validate() {
        // Codificación VOP1: 0b0111_111 << 25 | vdst << 17 | raw_op << 9 | src0
        let vop1 = |vdst: u32, op: u32, src0: u32| (0b0111_111 << 25) | (vdst << 17) | (op << 9) | src0;
        // Codificación VOP2: op << 25 | vdst << 17 | vsrc1 << 9 | src0
        let vop2 = |op: u32, vdst: u32, vsrc1: u32, src0: u32| (op << 25) | (vdst << 17) | (vsrc1 << 9) | src0;
        // Codificación VOPC: 0b0111_110 << 25 | op << 17 | vsrc1 << 9 | src0
        let vopc = |op: u32, vsrc1: u32, src0: u32| (0b0111_110 << 25) | (op << 17) | (vsrc1 << 9) | src0;
        // Codificación VOP3: w0 = 0b1101_01 << 26 | op << 16 | vdst, w1 = src2 << 18 | src1 << 9 | src0
        let vop3 = |op: u32, vdst: u32, s0: u32, s1: u32, s2: u32| -> [u32; 2] {
            [
                (0b1101_01 << 26) | (op << 16) | vdst,
                (s2 << 18) | (s1 << 9) | s0,
            ]
        };

        let mut words: Vec<u32> = Vec::new();
        // v_log_f32_sdwa v1, |v0| (src0=249 -> SDWA; w1: abs=bit21, src0=v0)
        words.push(vop1(1, 39, 249));
        words.push(1 << 21);
        // v_cmp_ge_f32_sdwa s2, s9, v0 (op=0x06, sd=bit15, sdst=2, s0=bit23, sdwa_src0=9)
        words.push(vopc(0x06, 0, 249));
        words.push((1 << 23) | (1 << 15) | (2 << 8) | 9);
        // VOP1 GFX10: cvt_flr_i32_f32 (0x0d), fract (0x20), trunc (0x21), ceil (0x22), floor (0x24), rsq (0x2e)
        words.push(vop1(2, 0x0D, 256)); // src0 = v0
        words.push(vop1(3, 0x20, 256));
        words.push(vop1(4, 0x21, 256));
        words.push(vop1(5, 0x22, 256));
        words.push(vop1(6, 0x24, 256));
        words.push(vop1(7, 0x2E, 256));
        // VOP2 GFX10: ashrrev_i32 (0x18), mac_f32 (0x1f)
        words.push(vop2(0x18, 8, 2, 129)); // v8 = (i32)v2 >> (1 & 31)
        words.push(vop2(0x1F, 3, 4, 256 + 5)); // v3 += v5 * v4
        // VOP3 GFX10: mac_f32 (0x11f), med3_f32 (0x157), med3_i32 (0x158)
        words.extend_from_slice(&vop3(0x11F, 3, 256 + 1, 256 + 4, 0));
        words.extend_from_slice(&vop3(0x157, 9, 256 + 3, 256 + 4, 256 + 5));
        words.extend_from_slice(&vop3(0x158, 10, 256 + 2, 256 + 8, 129));
        // v_cndmask_b32_e64 v0, v0, v9, s2
        words.extend_from_slice(&vop3(0x101, 0, 256, 256 + 9, 2));
        // exp mrt0 v0, v6, v7, v9 done
        words.push(0xF800_080F);
        words.push(0x0907_0600);
        // s_endpgm
        words.push(0xBF81_0000);

        let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let dec = decode_rdna2(&bytes);
        assert_eq!(dec.stats.unknown_opcodes, 0);
        for inst in &dec.instructions {
            assert!(!matches!(
                inst.kind,
                DecodedKind::Vop1 { op: rdna2_decode::Vop1Op::Other(_), .. }
                    | DecodedKind::Vop2 { op: rdna2_decode::Vop2Op::Other(_), .. }
                    | DecodedKind::Vop3 { op: rdna2_decode::Vop3Op::Other(_), .. }
                    | DecodedKind::Vopc { op: rdna2_decode::VopcOp::Other(_), .. }
            ));
        }

        let ir_mod = ir::lower_decoded_to_ir(ShaderStage::Fragment, &dec).expect("lower p19 vops");
        assert!(ir_mod.insts.iter().any(|i| matches!(i.op, ir::IrOp::Ashr(_, _))));
        assert!(ir_mod.insts.iter().any(|i| matches!(i.op, ir::IrOp::FractF32(_))));
        assert!(ir_mod.insts.iter().any(|i| matches!(i.op, ir::IrOp::TruncF32(_))));
        assert!(ir_mod.insts.iter().any(|i| matches!(i.op, ir::IrOp::CeilF32(_))));
        assert!(ir_mod.insts.iter().any(|i| matches!(i.op, ir::IrOp::FloorF32(_))));
        assert!(ir_mod.insts.iter().any(|i| matches!(i.op, ir::IrOp::RsqF32(_))));
        assert!(ir_mod.insts.iter().any(|i| matches!(i.op, ir::IrOp::MinI32(_, _))));
        assert!(ir_mod.insts.iter().any(|i| matches!(i.op, ir::IrOp::MaxI32(_, _))));

        let lifted = lift_rdna2_stage(ShaderStage::Fragment, &bytes).expect("lift p19 vops");
        assert_valid_spirv_header(&lifted.spirv_words);

        if let Ok(sdk) = std::env::var("VULKAN_SDK") {
            let val_path = std::path::PathBuf::from(sdk).join("Bin").join("spirv-val.exe");
            if val_path.exists() {
                let spv_path = std::env::temp_dir().join("yotei_p19_sdwa_vops.spv");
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
                    "spirv-val fallo para p19_sdwa_vops: {}",
                    String::from_utf8_lossy(&out.stderr)
                );
            }
        }
    }

    #[test]
    fn fase19_gfx10_vop3_integer_opcodes_match_isa_and_validate() {
        let vop3 = |op: u32, vdst: u32, s0: u32, s1: u32, s2: u32| -> [u32; 2] {
            [
                (0b1101_01 << 26) | (op << 16) | vdst,
                (s2 << 18) | (s1 << 9) | s0,
            ]
        };

        let mut words: Vec<u32> = Vec::new();
        // Bits reales de cs_8000407f00: v_lshl_add_u32 v7, s2, 3, v0 (0x346) -> (wgid.x << 3) + lid.x
        words.push(0xD746_0007);
        words.push(0x0401_0602);
        // v_add_lshl_u32 v8, v0, v1, 2 (0x347)
        words.extend_from_slice(&vop3(0x347, 8, 256, 257, 130));
        // v_xad_u32 v9, v7, v8, 5 (0x345)
        words.extend_from_slice(&vop3(0x345, 9, 256 + 7, 256 + 8, 133));
        // v_add3_u32 v10, v7, v8, v9 (0x36d)
        words.extend_from_slice(&vop3(0x36D, 10, 256 + 7, 256 + 8, 256 + 9));
        // v_lshl_or_b32 v11, v7, 4, v8 (0x36f)
        words.extend_from_slice(&vop3(0x36F, 11, 256 + 7, 132, 256 + 8));
        // v_bfe_u32 v12, v11, 2, 6 (0x148)
        words.extend_from_slice(&vop3(0x148, 12, 256 + 11, 130, 134));
        // v_mul_lo_u32 v13, v12, v9 (0x169)
        words.extend_from_slice(&vop3(0x169, 13, 256 + 12, 256 + 9, 0));
        // s_endpgm
        words.push(0xBF81_0000);

        let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let dec = decode_rdna2(&bytes);
        assert_eq!(dec.stats.unknown_opcodes, 0);

        let expected = [
            rdna2_decode::Vop3Op::LshlAddU32,
            rdna2_decode::Vop3Op::AddLshlU32,
            rdna2_decode::Vop3Op::XadU32,
            rdna2_decode::Vop3Op::Add3U32,
            rdna2_decode::Vop3Op::LshlOrB32,
            rdna2_decode::Vop3Op::BfeU32,
            rdna2_decode::Vop3Op::MulLoU32,
        ];
        let actual: Vec<_> = dec
            .instructions
            .iter()
            .filter_map(|i| match i.kind {
                DecodedKind::Vop3 { op, .. } => Some(op),
                _ => None,
            })
            .collect();
        assert_eq!(actual, expected);

        let ir_mod = ir::lower_decoded_to_ir(ShaderStage::Compute, &dec).expect("lower vop3 int");
        // Verifica el orden exacto de v_lshl_add_u32: primero Shl(s2, 3), luego AddU32(shifted, v0).
        let shl_idx = ir_mod
            .insts
            .iter()
            .position(|i| matches!(i.op, ir::IrOp::Shl(_, _)))
            .expect("Shl emitted for 0x346");
        let shl_id = ir_mod.insts[shl_idx].id;
        assert!(
            ir_mod
                .insts
                .iter()
                .skip(shl_idx + 1)
                .any(|i| matches!(i.op, ir::IrOp::AddU32(a, _) if a == shl_id)),
            "0x346 must lower to (src0 << src1) + src2"
        );
        assert!(ir_mod.insts.iter().any(|i| matches!(i.op, ir::IrOp::BitXor(_, _))));
        assert!(ir_mod.insts.iter().any(|i| matches!(i.op, ir::IrOp::Lshr(_, _))));
        assert!(ir_mod.insts.iter().any(|i| matches!(i.op, ir::IrOp::SubU32(_, _))));
        assert!(ir_mod.insts.iter().any(|i| matches!(i.op, ir::IrOp::MulI32(_, _))));

        let lifted = lift_rdna2_stage(ShaderStage::Compute, &bytes).expect("lift vop3 int");
        assert_valid_spirv_header(&lifted.spirv_words);

        if let Ok(sdk) = std::env::var("VULKAN_SDK") {
            let val_path = std::path::PathBuf::from(sdk).join("Bin").join("spirv-val.exe");
            if val_path.exists() {
                let spv_path = std::env::temp_dir().join("yotei_p19_vop3_int.spv");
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
                    "spirv-val fallo para p19_vop3_int: {}",
                    String::from_utf8_lossy(&out.stderr)
                );
            }
        }
    }

    #[test]
    fn phase19_exec_predication_and_selection_merge_spirv_valid() {
        // Secuencia real de control de flujo CS (GFX10.3, equivalente a cs_800036ed00):
        //   v_cmp_lt_u32_e32 vcc_lo, v0, 16       (0x7D8A_2000 | (128+16)) -> 0x7D8A_0090? src0=144(0x90), vsrc1=v0(0)
        //   s_wqm_b64 vcc_lo, vcc_lo              (0xBEEA_0A6A)
        //   s_and_saveexec_b64 s16, vcc_lo        (0xBE90_246A)
        //   s_cbranch_execz +4                    (0xBF88_0004)
        //   v_mov_b32_e32 v4, 1.0                 (0x7E08_02F2)
        //   image_store v4, v0..v1, s[4:7]        (MIMG 0x08, dmask=1, unorm/r128=0)
        //   s_andn2_b64 exec_lo, s16, exec_lo     (0x8AFE_7E10)
        //   s_cbranch_execz +3                    (0xBF88_0003)
        //   v_mov_b32_e32 v4, 0.5                 (0x7E08_02F0)
        //   s_mov_b64 exec_lo, s16                (0xBEFE_0410)
        //   image_store v4, v0..v1, s[4:7]        (store NO predicado tras restaurar EXEC)
        //   s_endpgm                              (0xBF81_0000)
        let mut words: Vec<u32> = Vec::new();
        // VOPC v_cmp_gt_u32_e32 vcc_lo, 16, v0 (op=0xC4? No, VOPC 0xC4=gt_u32: bits[24:17]=0xC4 -> (0xC4<<17)=0x01880000 | 0x7C000000 = 0x7D880000)
        words.push(0x7D88_0000 | (0 << 9) | 144);
        // s_wqm_b64 vcc_lo, vcc_lo
        words.push(0xBEEA_0A6A);
        // s_and_saveexec_b64 s16, vcc_lo (GFX10.3 op=0x24)
        words.push(0xBE90_246A);
        // s_cbranch_execz +4
        words.push(0xBF88_0004);
        // v_mov_b32 v4, 1.0
        words.push(0x7E08_02F2);
        // image_store dmask=1 (op=8 en bits[24:18] -> 0xF020_0100, w1=0x0001_0400 -> vdata=4, srsrc=4, vaddr=0)
        words.push(0xF020_0100);
        words.push(0x0001_0400);
        // s_andn2_b64 exec_lo, s16, exec_lo
        words.push(0x8AFE_7E10);
        // s_cbranch_execz +2
        words.push(0xBF88_0002);
        // v_mov_b32 v4, 0.5
        words.push(0x7E08_02F0);
        // s_mov_b64 exec_lo, s16
        words.push(0xBEFE_0410);
        // image_store dmask=1 tras restaurar EXEC (debe salir con pred=None)
        words.push(0xF020_0100);
        words.push(0x0001_0400);
        // s_endpgm
        words.push(0xBF81_0000);

        let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let dec = decode_rdna2(&bytes);
        assert!(
            dec.instructions.iter().any(|i| matches!(
                i.kind,
                DecodedKind::Sop1 { op: rdna2_decode::Sop1Op::AndSaveexecB64, .. }
            )),
            "s_and_saveexec_b64 (0x24) must decode"
        );
        assert!(
            dec.instructions.iter().any(|i| matches!(
                i.kind,
                DecodedKind::Sop2 { op: rdna2_decode::Sop2Op::Andn2B64, .. }
            )),
            "s_andn2_b64 (0x15) must decode"
        );
        assert!(
            dec.instructions.iter().any(|i| matches!(
                i.kind,
                DecodedKind::Sopp { op: rdna2_decode::SoppOp::CBranchExecz, .. }
            )),
            "s_cbranch_execz (0x08) must decode"
        );

        let ir_mod = ir::lower_decoded_to_ir(ShaderStage::Compute, &dec).expect("lower exec pred");
        let stores: Vec<_> = ir_mod
            .insts
            .iter()
            .filter_map(|i| match i.op {
                ir::IrOp::StoreImage2D { pred, .. } => Some(pred),
                _ => None,
            })
            .collect();
        assert_eq!(stores.len(), 2, "esperaban 2 StoreImage2D");
        assert!(stores[0].is_some(), "primer store debe ir predicado por EXEC");
        assert!(
            stores[1].is_some() && !ir_mod.blocks.is_empty(),
            "en modo CFG (ABI v15) s_cbranch_execz salta s_mov_b64 exec_lo,s16, por lo que el segundo store sigue predicado por EXEC"
        );

        let lifted = lift_rdna2_stage(ShaderStage::Compute, &bytes).expect("lift exec pred");
        assert_valid_spirv_header(&lifted.spirv_words);
        // Verificar que SPIR-V contiene OpSelectionMerge (247) y OpBranchConditional (250).
        let has_sel_merge = lifted.spirv_words.iter().skip(5).any(|w| (w & 0xFFFF) == 247);
        let has_br_cond = lifted.spirv_words.iter().skip(5).any(|w| (w & 0xFFFF) == 250);
        assert!(has_sel_merge && has_br_cond, "SPIR-V debe emitir diamante OpSelectionMerge/OpBranchConditional");

        if let Ok(sdk) = std::env::var("VULKAN_SDK") {
            let val_path = std::path::PathBuf::from(sdk).join("Bin").join("spirv-val.exe");
            if val_path.exists() {
                let spv_path = std::env::temp_dir().join("yotei_p19_exec_pred.spv");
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
                    "spirv-val fallo para p19_exec_pred: {}",
                    String::from_utf8_lossy(&out.stderr)
                );
            }
        }
    }

    #[test]
    fn phase19_sop2_gfx10_m0_ds_append_gds_and_mbcnt_validate() {
        // Compute shader sintetico GFX10.3:
        // - s_lshl_b32 s3, s2, 1       (SOP2 0x1E)
        // - s_lshl3_add_u32 s4, s2, s3 (SOP2 0x30)
        // - s_lshl4_add_u32 s5, s2, s4 (SOP2 0x31)
        // - s_mul_i32 s6, s2, 3        (SOP2 0x26)
        // - s_bfe_u32 s7, s6, 0x0004_0001 (SOP2 0x27 + lit)
        // - s_mov_b32 m0, s4           (SOP1 0x03, sdst=124)
        // - ds_append v0 offset:4 gds  (0xD8FA_0004, 0x0000_0000)
        // - v_mbcnt_lo_u32_b32 v1, -1, v0 (VOP3 0x365)
        // - v_mbcnt_hi_u32_b32 v2, -1, v1 (VOP3 0x366)
        // - s_endpgm
        let sop2 = |op: u32, sdst: u32, s0: u32, s1: u32| -> u32 {
            (0b10u32 << 30) | (op << 23) | (sdst << 16) | (s1 << 8) | s0
        };
        let vop3_3src = |op: u32, vdst: u32, s0: u32, s1: u32, s2: u32| -> [u32; 2] {
            let w0 = (0b1101_01u32 << 26) | (op << 16) | vdst;
            let w1 = s0 | (s1 << 9) | (s2 << 18);
            [w0, w1]
        };
        let mb_lo = vop3_3src(0x365, 1, 129, 129, 256); // s0=1, s1=1, s2=v0
        let mb_hi = vop3_3src(0x366, 2, 129, 129, 257); // s2=v1
        let words: [u32; 14] = [
            sop2(0x1E, 3, 2, 129),
            sop2(0x30, 4, 2, 3),
            sop2(0x31, 5, 2, 4),
            sop2(0x26, 6, 2, 131),
            sop2(0x27, 7, 6, 255),
            0x0004_0001,
            0xBEFC_0304, // s_mov_b32 m0, s4
            0xD8FA_0004, // ds_append gds=1 offset=4
            0x0000_0000, // vdst=v0
            mb_lo[0],
            mb_lo[1],
            mb_hi[0],
            mb_hi[1],
            0xBF81_0000, // s_endpgm
        ];
        let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let dec = rdna2_decode::decode_rdna2(&bytes);
        assert!(dec.instructions.iter().any(|i| matches!(
            i.kind,
            DecodedKind::Sop2 { op: rdna2_decode::Sop2Op::LshlB32, .. }
        )));
        assert!(dec.instructions.iter().any(|i| matches!(
            i.kind,
            DecodedKind::Sop2 { op: rdna2_decode::Sop2Op::Lshl3AddU32, .. }
        )));
        assert!(dec.instructions.iter().any(|i| matches!(
            i.kind,
            DecodedKind::Sop2 { op: rdna2_decode::Sop2Op::Lshl4AddU32, .. }
        )));
        assert!(dec.instructions.iter().any(|i| matches!(
            i.kind,
            DecodedKind::Sop2 { op: rdna2_decode::Sop2Op::MulI32, .. }
        )));
        assert!(dec.instructions.iter().any(|i| matches!(
            i.kind,
            DecodedKind::Sop2 { op: rdna2_decode::Sop2Op::BfeU32, .. }
        )));
        assert!(dec.instructions.iter().any(|i| matches!(
            i.kind,
            DecodedKind::Ds { raw_op: 0x3E, gds: true, offset: 4, .. }
        )));
        assert!(dec.instructions.iter().any(|i| matches!(
            i.kind,
            DecodedKind::Vop3 { op: rdna2_decode::Vop3Op::MbcntLoU32B32, .. }
        )));
        assert!(dec.instructions.iter().any(|i| matches!(
            i.kind,
            DecodedKind::Vop3 { op: rdna2_decode::Vop3Op::MbcntHiU32B32, .. }
        )));

        let ir_mod = ir::lower_decoded_to_ir(ShaderStage::Compute, &dec).expect("lower gds+sop2");
        assert!(ir_mod.uses_gds_ssbo, "el modulo IR debe marcar uses_gds_ssbo=true");
        assert!(
            ir_mod.insts.iter().any(|i| matches!(i.op, ir::IrOp::GdsAtomicAddU32 { .. })),
            "debe emitir GdsAtomicAddU32"
        );
        assert!(
            ir_mod.insts.iter().any(|i| matches!(i.op, ir::IrOp::Lshr(_, _))),
            "debe extraer base GDS desde M0[31:16]"
        );

        let lifted = lift_rdna2_stage(ShaderStage::Compute, &bytes).expect("lift gds+sop2");
        assert_valid_spirv_header(&lifted.spirv_words);
        // OpAtomicIAdd = 234
        let has_atomic_iadd = lifted.spirv_words.iter().skip(5).any(|w| (w & 0xFFFF) == 234);
        assert!(has_atomic_iadd, "SPIR-V debe emitir OpAtomicIAdd para DS_APPEND GDS=1");

        if let Ok(sdk) = std::env::var("VULKAN_SDK") {
            let val_path = std::path::PathBuf::from(sdk).join("Bin").join("spirv-val.exe");
            if val_path.exists() {
                let spv_path = std::env::temp_dir().join("yotei_p19_gds_sop2.spv");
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
                    "spirv-val fallo para p19_gds_sop2: {}",
                    String::from_utf8_lossy(&out.stderr)
                );
            }
        }
    }

    fn push_words_le(out: &mut Vec<u8>, words: &[u32]) {
        for w in words {
            out.extend_from_slice(&w.to_le_bytes());
        }
    }

    fn validate_with_spirv_val(tag: &str, spirv_words: &[u32]) {
        if let Ok(sdk) = std::env::var("VULKAN_SDK") {
            let val_path = std::path::PathBuf::from(sdk).join("Bin").join("spirv-val.exe");
            if val_path.exists() {
                let spv_path = std::env::temp_dir().join(format!("yotei_test_{tag}.spv"));
                let raw: Vec<u8> = spirv_words.iter().flat_map(|w| w.to_le_bytes()).collect();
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

    fn enc_vop3(raw_op: u16, clamp: bool, sdst: u8, vdst: u8, src0: u16, src1: u16, src2: u16) -> [u32; 2] {
        let w0 = 0xD400_0000u32
            | ((raw_op as u32 & 0x3FF) << 16)
            | ((clamp as u32) << 15)
            | ((sdst as u32 & 0x7F) << 8)
            | (vdst as u32);
        let w1 = (src0 as u32 & 0x1FF)
            | ((src1 as u32 & 0x1FF) << 9)
            | ((src2 as u32 & 0x1FF) << 18);
        [w0, w1]
    }

    #[test]
    fn vop3_clamp_applies_to_f32_and_not_vop3b() {
        // Caso 1: VOP3B (0x0E4 CmpGtU64, 0x128 AddCoCiU32, 0x30F AddCoU32) con bit clamp=1.
        // Ninguno debe emitir MaxF32/MinF32.
        let mut bytes_vop3b = Vec::new();
        push_words_le(&mut bytes_vop3b, &enc_vop3(0x0E4, true, 12, 0, 256 + 0, 256 + 2, 0));
        push_words_le(&mut bytes_vop3b, &enc_vop3(0x30F, true, 14, 5, 256 + 0, 256 + 1, 0));
        push_words_le(&mut bytes_vop3b, &enc_vop3(0x128, true, 16, 6, 256 + 0, 256 + 1, 12));
        push_words_le(&mut bytes_vop3b, &[0xBF81_0000]); // s_endpgm

        let dec_b = rdna2_decode::decode_rdna2(&bytes_vop3b);
        assert!(dec_b.instructions.iter().any(|i| matches!(
            i.kind,
            DecodedKind::Vop3 { op: rdna2_decode::Vop3Op::CmpGtU64, clamp: true, sdst: 12, .. }
        )));
        assert!(dec_b.instructions.iter().any(|i| matches!(
            i.kind,
            DecodedKind::Vop3 { op: rdna2_decode::Vop3Op::AddCoU32, clamp: true, sdst: 14, vdst: 5, .. }
        )));
        assert!(dec_b.instructions.iter().any(|i| matches!(
            i.kind,
            DecodedKind::Vop3 { op: rdna2_decode::Vop3Op::AddCoCiU32, clamp: true, sdst: 16, vdst: 6, .. }
        )));

        let ir_b = ir::lower_decoded_to_ir(ShaderStage::Compute, &dec_b).expect("lower vop3b");
        assert!(
            !ir_b.insts.iter().any(|i| matches!(i.op, ir::IrOp::MaxF32(_, _) | ir::IrOp::MinF32(_, _))),
            "VOP3B (0x0E4/0x128/0x30F) no debe aplicar clamp f32"
        );
        let spv_b = lift_rdna2_stage(ShaderStage::Compute, &bytes_vop3b).expect("lift vop3b");
        assert_valid_spirv_header(&spv_b.spirv_words);
        validate_with_spirv_val("p19_vop3b_noclamp", &spv_b.spirv_words);

        // Caso 2: VOP3 f32 (0x103 AddF32) con bit clamp=1 -> debe emitir MaxF32 + MinF32 (0.0..1.0).
        let mut bytes_f32 = Vec::new();
        push_words_le(&mut bytes_f32, &enc_vop3(0x103, true, 0, 2, 256 + 0, 256 + 1, 0));
        push_words_le(&mut bytes_f32, &[0xBF81_0000]); // s_endpgm

        let dec_f = rdna2_decode::decode_rdna2(&bytes_f32);
        let ir_f = ir::lower_decoded_to_ir(ShaderStage::Compute, &dec_f).expect("lower vop3 f32 clamp");
        assert!(
            ir_f.insts.iter().any(|i| matches!(i.op, ir::IrOp::MaxF32(_, _))),
            "AddF32 clamp=true debe emitir MaxF32(0.0)"
        );
        assert!(
            ir_f.insts.iter().any(|i| matches!(i.op, ir::IrOp::MinF32(_, _))),
            "AddF32 clamp=true debe emitir MinF32(1.0)"
        );
        let spv_f = lift_rdna2_stage(ShaderStage::Compute, &bytes_f32).expect("lift vop3 f32 clamp");
        assert_valid_spirv_header(&spv_f.spirv_words);
        validate_with_spirv_val("p19_vop3_f32_clamp", &spv_f.spirv_words);
    }

    #[test]
    fn mimg_3d_load_resinfo_sample_store_lift_to_valid_spirv() {
        let enc_mimg = |raw_op: u8, dmask: u8, dim: u8, vaddr: u8, vdata: u8, srsrc_base: u8, ssamp_base: u8| -> [u32; 2] {
            let w0 = 0xF000_0000u32
                | ((raw_op as u32) << 18)
                | ((dmask as u32 & 0x0F) << 8)
                | ((dim as u32 & 0x07) << 3);
            let w1 = (vaddr as u32)
                | ((vdata as u32) << 8)
                | (((srsrc_base / 4) as u32 & 0x1F) << 16)
                | (((ssamp_base / 4) as u32 & 0x1F) << 21);
            [w0, w1]
        };

        let mut bytes = Vec::new();
        // MIMG dim=2 (SQ_RSRC_IMG_3D): GetResInfo (14), Load (0), SampleLz (39), Store (8).
        push_words_le(&mut bytes, &enc_mimg(14, 0x7, 2, 0, 4, 4, 0));
        push_words_le(&mut bytes, &enc_mimg(0, 0xF, 2, 0, 8, 4, 0));
        push_words_le(&mut bytes, &enc_mimg(39, 0xF, 2, 0, 12, 4, 16));
        push_words_le(&mut bytes, &enc_mimg(8, 0xF, 2, 0, 12, 20, 0));
        push_words_le(&mut bytes, &[0xBF81_0000]); // s_endpgm

        let dec = rdna2_decode::decode_rdna2(&bytes);
        let ir_mod = ir::lower_decoded_to_ir(ShaderStage::Compute, &dec).expect("lower mimg 3d");
        assert!(ir_mod.uses_sampled_image_3d, "debe activar uses_sampled_image_3d");
        assert!(ir_mod.uses_storage_image_3d, "debe activar uses_storage_image_3d");
        assert!(ir_mod.insts.iter().any(|i| matches!(i.op, ir::IrOp::QueryImage3DSizeComp { .. })));
        assert!(ir_mod.insts.iter().any(|i| matches!(i.op, ir::IrOp::FetchTex3DComp { .. })));
        assert!(ir_mod.insts.iter().any(|i| matches!(i.op, ir::IrOp::SampleTex3DComp { .. })));
        assert!(ir_mod.insts.iter().any(|i| matches!(i.op, ir::IrOp::StoreImage3D { .. })));

        let lifted = lift_rdna2_stage(ShaderStage::Compute, &bytes).expect("lift mimg 3d");
        assert_valid_spirv_header(&lifted.spirv_words);
        // OpImageQuerySizeLod=103, OpImageSampleExplicitLod=88, OpImageWrite=99
        assert!(lifted.spirv_words.iter().skip(5).any(|w| (w & 0xFFFF) == 103));
        assert!(lifted.spirv_words.iter().skip(5).any(|w| (w & 0xFFFF) == 88));
        assert!(lifted.spirv_words.iter().skip(5).any(|w| (w & 0xFFFF) == 99));
        validate_with_spirv_val("p19_mimg_3d", &lifted.spirv_words);
    }

    #[test]
    fn gfx103_ten_opcodes_decode_lower_and_validate() {
        let enc_vop1 = |raw_op: u8, vdst: u8, src0: u16| -> u32 {
            0x7E00_0000u32 | ((vdst as u32) << 17) | ((raw_op as u32) << 9) | (src0 as u32 & 0x1FF)
        };
        let enc_vop2 = |raw_op: u8, vdst: u8, vsrc1: u8, src0: u16| -> u32 {
            ((raw_op as u32 & 0x3F) << 25)
                | ((vdst as u32) << 17)
                | ((vsrc1 as u32) << 9)
                | (src0 as u32 & 0x1FF)
        };

        let mut bytes = Vec::new();
        // 1. Vop1Op::CvtF32F16 (11)
        push_words_le(&mut bytes, &[enc_vop1(11, 4, 256 + 0)]);
        // 2. Vop2Op::MulU32U24 (11)
        push_words_le(&mut bytes, &[enc_vop2(11, 5, 1, 256 + 0)]);
        // 3..6. Vop2Op::MinI32 (17), MaxI32 (18), MinU32 (19), MaxU32 (20)
        push_words_le(&mut bytes, &[enc_vop2(17, 6, 1, 256 + 0)]);
        push_words_le(&mut bytes, &[enc_vop2(18, 7, 1, 256 + 0)]);
        push_words_le(&mut bytes, &[enc_vop2(19, 8, 1, 256 + 0)]);
        push_words_le(&mut bytes, &[enc_vop2(20, 9, 1, 256 + 0)]);
        // 7. Vop2Op::SubrevNcU32 (39)
        push_words_le(&mut bytes, &[enc_vop2(39, 10, 1, 256 + 0)]);
        // 8..10. Vop3Op::MadU32U24 (0x143), BfeI32 (0x149), BfiB32 (0x14A)
        push_words_le(&mut bytes, &enc_vop3(0x143, false, 0, 11, 256 + 0, 256 + 1, 256 + 2));
        push_words_le(&mut bytes, &enc_vop3(0x149, false, 0, 12, 256 + 0, 256 + 1, 256 + 2));
        push_words_le(&mut bytes, &enc_vop3(0x14A, false, 0, 13, 256 + 0, 256 + 1, 256 + 2));
        push_words_le(&mut bytes, &[0xBF81_0000]); // s_endpgm

        let dec = rdna2_decode::decode_rdna2(&bytes);
        assert!(dec.instructions.iter().any(|i| matches!(i.kind, DecodedKind::Vop1 { op: rdna2_decode::Vop1Op::CvtF32F16, .. })));
        assert!(dec.instructions.iter().any(|i| matches!(i.kind, DecodedKind::Vop2 { op: rdna2_decode::Vop2Op::MulU32U24, .. })));
        assert!(dec.instructions.iter().any(|i| matches!(i.kind, DecodedKind::Vop2 { op: rdna2_decode::Vop2Op::MinI32, .. })));
        assert!(dec.instructions.iter().any(|i| matches!(i.kind, DecodedKind::Vop2 { op: rdna2_decode::Vop2Op::MaxI32, .. })));
        assert!(dec.instructions.iter().any(|i| matches!(i.kind, DecodedKind::Vop2 { op: rdna2_decode::Vop2Op::MinU32, .. })));
        assert!(dec.instructions.iter().any(|i| matches!(i.kind, DecodedKind::Vop2 { op: rdna2_decode::Vop2Op::MaxU32, .. })));
        assert!(dec.instructions.iter().any(|i| matches!(i.kind, DecodedKind::Vop2 { op: rdna2_decode::Vop2Op::SubrevNcU32, .. })));
        assert!(dec.instructions.iter().any(|i| matches!(i.kind, DecodedKind::Vop3 { op: rdna2_decode::Vop3Op::MadU32U24, .. })));
        assert!(dec.instructions.iter().any(|i| matches!(i.kind, DecodedKind::Vop3 { op: rdna2_decode::Vop3Op::BfeI32, .. })));
        assert!(dec.instructions.iter().any(|i| matches!(i.kind, DecodedKind::Vop3 { op: rdna2_decode::Vop3Op::BfiB32, .. })));
        assert!(!dec.instructions.iter().any(|i| matches!(i.kind, DecodedKind::Unknown { .. })));

        let ir_mod = ir::lower_decoded_to_ir(ShaderStage::Compute, &dec).expect("lower 10 gfx10.3 opcodes");
        assert!(ir_mod.insts.iter().any(|i| matches!(i.op, ir::IrOp::UnpackHalf2x16 { hi: false, .. })));
        assert!(ir_mod.insts.iter().any(|i| matches!(i.op, ir::IrOp::Ashr(_, _))));

        let lifted = lift_rdna2_stage(ShaderStage::Compute, &bytes).expect("lift 10 gfx10.3 opcodes");
        assert_valid_spirv_header(&lifted.spirv_words);
        validate_with_spirv_val("p19_gfx103_10ops", &lifted.spirv_words);
    }

    #[test]
    fn lds_workgroup_ops_and_barrier_lift_to_valid_spirv() {
        let enc_ds_lds = |raw_op: u8, off: u16, addr: u8, data0: u8, vdst: u8| -> [u32; 2] {
            let w0 = 0xD800_0000u32 | ((raw_op as u32) << 18) | (off as u32);
            let w1 = (addr as u32) | ((data0 as u32) << 8) | ((vdst as u32) << 24);
            [w0, w1]
        };

        let mut bytes = Vec::new();
        push_words_le(&mut bytes, &enc_ds_lds(0x0D, 0, 0, 1, 0));   // DS_WRITE_B32
        push_words_le(&mut bytes, &enc_ds_lds(0x4D, 8, 0, 2, 0));   // DS_WRITE_B64
        push_words_le(&mut bytes, &enc_ds_lds(0x00, 0, 0, 1, 0));   // DS_ADD_U32
        push_words_le(&mut bytes, &enc_ds_lds(0x40, 8, 0, 2, 0));   // DS_ADD_U64
        push_words_le(&mut bytes, &[0xBF8A_0000]);                  // s_barrier (SoppOp::Barrier = 10)
        push_words_le(&mut bytes, &enc_ds_lds(0x36, 0, 0, 0, 4));   // DS_READ_B32
        push_words_le(&mut bytes, &enc_ds_lds(0x76, 8, 0, 0, 6));   // DS_READ_B64
        push_words_le(&mut bytes, &[0xBF81_0000]);                  // s_endpgm

        let dec = rdna2_decode::decode_rdna2(&bytes);
        assert!(dec.instructions.iter().any(|i| matches!(
            i.kind,
            DecodedKind::Sopp { op: SoppOp::Barrier, .. }
        )));

        let ir_mod = ir::lower_decoded_to_ir(ShaderStage::Compute, &dec).expect("lower lds");
        assert!(ir_mod.uses_lds, "debe activar uses_lds");
        assert!(ir_mod.insts.iter().any(|i| matches!(i.op, ir::IrOp::LdsWriteU32 { .. })));
        assert!(ir_mod.insts.iter().any(|i| matches!(i.op, ir::IrOp::LdsReadU32 { .. })));
        assert!(ir_mod.insts.iter().any(|i| matches!(i.op, ir::IrOp::LdsAtomicAddU32 { .. })));
        assert!(ir_mod.insts.iter().any(|i| matches!(i.op, ir::IrOp::WorkgroupBarrier)));

        let lifted = lift_rdna2_stage(ShaderStage::Compute, &bytes).expect("lift lds");
        assert_valid_spirv_header(&lifted.spirv_words);
        // OpControlBarrier = 224, OpAtomicIAdd = 234
        assert!(lifted.spirv_words.iter().skip(5).any(|w| (w & 0xFFFF) == 224));
        assert!(lifted.spirv_words.iter().skip(5).any(|w| (w & 0xFFFF) == 234));
        validate_with_spirv_val("p19_lds_barrier", &lifted.spirv_words);
    }

    #[test]
    fn fase21_ds_write2_read2_b32_and_st64_lift_to_valid_spirv() {
        // Codificación DS (GFX10.3): w0 = 0xD800_0000 | raw_op<<18 | gds<<17 | off1<<8 | off0.
        // w1 = addr | data0<<8 | data1<<16 | vdst<<24.
        let enc_ds = |raw_op: u8, off0: u8, off1: u8, addr: u8, data0: u8, data1: u8, vdst: u8| -> [u32; 2] {
            let w0 = 0xD800_0000u32
                | ((raw_op as u32) << 18)
                | ((off1 as u32) << 8)
                | (off0 as u32);
            let w1 = (addr as u32)
                | ((data0 as u32) << 8)
                | ((data1 as u32) << 16)
                | ((vdst as u32) << 24);
            [w0, w1]
        };

        let mut bytes = Vec::new();
        push_words_le(&mut bytes, &enc_ds(0x0E, 2, 66, 5, 11, 15, 0)); // DS_WRITE2_B32 off0=2 off1=66
        push_words_le(&mut bytes, &enc_ds(0x0F, 2, 4, 2, 3, 3, 0));    // DS_WRITE2ST64_B32
        push_words_le(&mut bytes, &enc_ds(0x37, 3, 4, 14, 0, 0, 5));   // DS_READ2_B32 vdst=v5
        push_words_le(&mut bytes, &enc_ds(0x38, 2, 4, 2, 0, 0, 6));    // DS_READ2ST64_B32 vdst=v6
        push_words_le(&mut bytes, &[0xBF81_0000]);                     // s_endpgm

        let dec = rdna2_decode::decode_rdna2(&bytes);
        assert!(dec.instructions.iter().any(|i| matches!(
            i.kind,
            DecodedKind::Ds { raw_op: 0x0E, data0: 11, data1: 15, offset: 0x4202, .. }
        )));
        assert!(dec.instructions.iter().any(|i| matches!(
            i.kind,
            DecodedKind::Ds { raw_op: 0x37, vdst: 5, offset: 0x0403, .. }
        )));

        let ir_mod = ir::lower_decoded_to_ir(ShaderStage::Compute, &dec).expect("lower ds2");
        assert!(ir_mod.uses_lds, "DS_*2 debe activar uses_lds");
        let writes = ir_mod
            .insts
            .iter()
            .filter(|i| matches!(i.op, ir::IrOp::LdsWriteU32 { .. }))
            .count();
        let reads = ir_mod
            .insts
            .iter()
            .filter(|i| matches!(i.op, ir::IrOp::LdsReadU32 { .. }))
            .count();
        // 2 writes por DS_WRITE2 + 2 por DS_WRITE2ST64 = 4; 2 reads por DS_READ2 + 2 por DS_READ2ST64 = 4.
        assert_eq!(writes, 4, "DS_WRITE2_B32/ST64 deben emitir 4 escrituras LDS");
        assert_eq!(reads, 4, "DS_READ2_B32/ST64 deben emitir 4 lecturas LDS");

        let lifted = lift_rdna2_stage(ShaderStage::Compute, &bytes).expect("lift ds2");
        assert_valid_spirv_header(&lifted.spirv_words);
        validate_with_spirv_val("p21_ds2_lds", &lifted.spirv_words);
    }

    #[test]
    fn fase21_ds_single_offset_16bit_is_not_truncated() {
        // DS_WRITE_B32 con offset de 16 bits en bytes (> 0xFF): debe conservarse completo.
        let enc_ds_lds = |raw_op: u8, off: u16, addr: u8, data0: u8, vdst: u8| -> [u32; 2] {
            let w0 = 0xD800_0000u32 | ((raw_op as u32) << 18) | (off as u32);
            let w1 = (addr as u32) | ((data0 as u32) << 8) | ((vdst as u32) << 24);
            [w0, w1]
        };

        let mut bytes = Vec::new();
        push_words_le(&mut bytes, &enc_ds_lds(0x0D, 0x0104, 0, 1, 0)); // DS_WRITE_B32 off=0x104
        push_words_le(&mut bytes, &enc_ds_lds(0x36, 0x0104, 0, 0, 4)); // DS_READ_B32  off=0x104
        push_words_le(&mut bytes, &[0xBF81_0000]); // s_endpgm

        let dec = rdna2_decode::decode_rdna2(&bytes);
        let ir_mod = ir::lower_decoded_to_ir(ShaderStage::Compute, &dec).expect("lower ds single offset");

        let has_0x104 = ir_mod.insts.iter().any(|i| matches!(i.op, ir::IrOp::ConstU32(0x104)));
        let has_0x04 = ir_mod.insts.iter().any(|i| matches!(i.op, ir::IrOp::ConstU32(0x04)));
        assert!(has_0x104, "offset LDS single-offset debe conservar 16 bits completos (0x104)");
        assert!(!has_0x04, "offset LDS single-offset no debe truncarse a 8 bits (0x04)");

        let lifted = lift_rdna2_stage(ShaderStage::Compute, &bytes).expect("lift ds single offset");
        assert_valid_spirv_header(&lifted.spirv_words);
        validate_with_spirv_val("p21_ds_single_off16", &lifted.spirv_words);
    }

    #[test]
    fn fase20_cfg_mode_gds_preloads_user_sgpr_s2_from_push_constants() {
        // Compute shader con ramas (`cfg_mode=true`) y `COMPUTE_PGM_RSRC2=0x986`
        // (`user_sgpr=3`, `tgid_x=s3`, `tgid_y=s4`), equivalente a `cs_80003f7b00`/`cs_80003a8a00`:
        // - s_cmp_eq_u32 s0, 0
        // - s_cbranch_scc1 +3  (crea rama -> activa cfg_mode)
        // - s_mov_b32 m0, s2   (debe leer PushConstF32[2], nunca 0)
        // - ds_append v0 gds   (OpAtomicIAdd sobre Set 0 b4)
        // - s_endpgm
        let words: [u32; 6] = [
            0xBF00_8000, // s_cmp_eq_u32 s0, 0
            0xBF85_0003, // s_cbranch_scc1 +3
            0xBEFC_0302, // s_mov_b32 m0, s2
            0xD8FA_0000, // ds_append gds=1 offset=0
            0x0000_0000, // vdst=v0
            0xBF81_0000, // s_endpgm
        ];
        let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let dec = rdna2_decode::decode_rdna2(&bytes);
        let opts = ir::LiftOptions {
            workgroup_size: [8, 8, 1],
            compute_pgm_rsrc2: 0x986,
        };
        let ir_mod =
            ir::lower_decoded_to_ir_with_options(ShaderStage::Compute, &dec, opts)
                .expect("lower cfg+gds");
        assert!(ir_mod.uses_push_constants, "debe activar uses_push_constants");
        assert!(ir_mod.uses_gds_ssbo, "debe activar uses_gds_ssbo");
        assert!(ir_mod.uses_workgroup_id, "debe preservar WorkgroupId en s3/s4");
        assert!(
            ir_mod.insts.iter().any(|i| matches!(
                i.op,
                ir::IrOp::LoadInput(ir::InputSemantic::PushConstF32 { dword_index: 2 })
            )),
            "s2 debe precargarse desde PushConstF32[2] en el prologo cfg_mode"
        );
        assert!(
            !ir_mod.insts.iter().any(|i| matches!(
                i.op,
                ir::IrOp::LoadInput(ir::InputSemantic::PushConstF32 { dword_index: 3 })
            )),
            "s3 es WorkgroupId.x con rsrc2=0x986 y no debe pisarse con PushConstF32[3]"
        );
        assert!(
            ir_mod
                .insts
                .iter()
                .any(|i| matches!(i.op, ir::IrOp::GdsAtomicAddU32 { .. })),
            "debe emitir GdsAtomicAddU32"
        );

        let lifted =
            lift_rdna2_stage_with_options(ShaderStage::Compute, &bytes, opts)
                .expect("lift cfg+gds");
        assert_valid_spirv_header(&lifted.spirv_words);
        // OpAccessChain = 65 (sobre PushConstant), OpAtomicIAdd = 234 (GDS b4).
        assert!(lifted.spirv_words.iter().skip(5).any(|w| (w & 0xFFFF) == 65));
        assert!(lifted.spirv_words.iter().skip(5).any(|w| (w & 0xFFFF) == 234));
        validate_with_spirv_val("p20_cfg_gds_pc_s2", &lifted.spirv_words);
    }

    #[test]
    fn fase22_ps_mrt4_declares_locations_0_to_3_and_validates() {
        // PS sintetico RDNA2: exporta mrt0, mrt1, mrt2 y mrt3 + s_endpgm.
        let words: [u32; 9] = [
            0xF800_000F, 0x0000_0000, // exp mrt0 v0, v0, v0, v0
            0xF800_001F, 0x0000_0000, // exp mrt1 v0, v0, v0, v0
            0xF800_002F, 0x0000_0000, // exp mrt2 v0, v0, v0, v0
            0xF800_003F, 0x0000_0000, // exp mrt3 v0, v0, v0, v0
            0xBF81_0000,              // s_endpgm
        ];
        let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let lifted = lift_rdna2_stage(ShaderStage::Fragment, &bytes).expect("lift ps mrt4");
        assert_eq!(lifted.stats.color_export_mask & 0x0F, 0x0F);
        assert_valid_spirv_header(&lifted.spirv_words);
        validate_with_spirv_val("p22_ps_mrt4", &lifted.spirv_words);

        // Con active_mrt_mask=0x01 solo debe emitirse Output Location 0 manteniendo color_export_mask estatico.
        let lifted_m0 = lift_rdna2_stage_with_mrt_mask(
            ShaderStage::Fragment,
            &bytes,
            LiftOptions::default(),
            0x01,
        )
        .expect("lift ps mrt4 masked");
        assert_eq!(lifted_m0.stats.color_export_mask & 0x0F, 0x0F);
        assert_valid_spirv_header(&lifted_m0.spirv_words);
        let mut out_vars = std::collections::HashSet::new();
        let mut out_locs = Vec::new();
        let mut pc = SPIRV_HEADER_WORDS;
        while pc < lifted_m0.spirv_words.len() {
            let wc = (lifted_m0.spirv_words[pc] >> 16) as usize;
            let op = lifted_m0.spirv_words[pc] & 0xFFFF;
            if wc == 0 || pc + wc > lifted_m0.spirv_words.len() {
                break;
            }
            // OpVariable = 59, StorageClass Output = 3
            if op == 59 && wc >= 4 && lifted_m0.spirv_words[pc + 3] == 3 {
                out_vars.insert(lifted_m0.spirv_words[pc + 2]);
            }
            pc += wc;
        }
        pc = SPIRV_HEADER_WORDS;
        while pc < lifted_m0.spirv_words.len() {
            let wc = (lifted_m0.spirv_words[pc] >> 16) as usize;
            let op = lifted_m0.spirv_words[pc] & 0xFFFF;
            if wc == 0 || pc + wc > lifted_m0.spirv_words.len() {
                break;
            }
            // OpDecorate = 71, Decoration Location = 30
            if op == 71
                && wc >= 4
                && lifted_m0.spirv_words[pc + 2] == 30
                && out_vars.contains(&lifted_m0.spirv_words[pc + 1])
            {
                out_locs.push(lifted_m0.spirv_words[pc + 3]);
            }
            pc += wc;
        }
        assert_eq!(out_locs, vec![0], "active_mrt_mask=0x01 debe declarar solo Output Location 0");
        validate_with_spirv_val("p22_ps_mrt4_m0", &lifted_m0.spirv_words);
    }

    #[test]
    fn fase23_uav2d_emits_unknown_format_and_write_without_format_capability() {
        let cs_words: [u32; 3] = [
            0xF020_0F00, // image_store v[4:7], v[0:1], s[4:11] dmask:0xf
            0x0001_0400,
            0xBF81_0000, // s_endpgm
        ];
        let cs_bytes: Vec<u8> = cs_words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let lifted = lift_rdna2_stage(ShaderStage::Compute, &cs_bytes).expect("lift cs uav2d");
        assert_valid_spirv_header(&lifted.spirv_words);

        let mut has_cap_write_wo_fmt = false;
        let mut saw_uav2d_unknown = false;
        let mut saw_uav2d_rgba8 = false;
        let mut pc = SPIRV_HEADER_WORDS;
        while pc < lifted.spirv_words.len() {
            let wc = (lifted.spirv_words[pc] >> 16) as usize;
            let op = lifted.spirv_words[pc] & 0xFFFF;
            if wc == 0 || pc + wc > lifted.spirv_words.len() {
                break;
            }
            // OpCapability = 17, StorageImageWriteWithoutFormat = 56
            if op == 17 && wc >= 2 && lifted.spirv_words[pc + 1] == 56 {
                has_cap_write_wo_fmt = true;
            }
            // OpTypeImage = 25: [id, sampled_ty, dim(1=2D), depth, arrayed, ms, sampled(2=storage), fmt]
            if op == 25
                && wc >= 9
                && lifted.spirv_words[pc + 3] == 1
                && lifted.spirv_words[pc + 7] == 2
            {
                if lifted.spirv_words[pc + 8] == 0 {
                    saw_uav2d_unknown = true;
                } else if lifted.spirv_words[pc + 8] == 4 {
                    saw_uav2d_rgba8 = true;
                }
            }
            pc += wc;
        }
        assert!(has_cap_write_wo_fmt, "debe emitir OpCapability StorageImageWriteWithoutFormat");
        assert!(saw_uav2d_unknown, "binding 3 UAV2D debe usar ImageFormat Unknown (0)");
        assert!(!saw_uav2d_rgba8, "binding 3 UAV2D no debe fijar ImageFormat Rgba8 (4)");
        validate_with_spirv_val("p23_cs_uav2d_unk", &lifted.spirv_words);
    }

    #[test]
    fn fase24_mimg_lzo_sample_l_gather4c_and_atomic_fmax() {
        // PS: `image_sample_lz_o` (0x37, nsa=1, dmask=0xf, vaddr=v2, w2=0x00001514 -> u=v20, v=v21).
        let mut ps_bytes = Vec::new();
        push_words_le(
            &mut ps_bytes,
            &[
                0xF0DC_0F0A,
                0x0061_0402,
                0x0000_1514, // PS_3df400: op=0x37 dim=1 nsa=1 dmask=0xf srsrc=s4 ssamp=s12
                0xF800_000F,
                0x0706_0504, // exp mrt0 v4, v5, v6, v7
                0xBF81_0000, // s_endpgm
            ],
        );
        let ps_dec = rdna2_decode::decode_rdna2(&ps_bytes);
        assert!(ps_dec.instructions.iter().any(|i| matches!(
            i.kind,
            rdna2_decode::DecodedKind::Mimg {
                op: rdna2_decode::MimgOp::SampleLzO,
                vaddr: 2,
                vaddr_y: 20,
                vaddr_z: 21,
                ..
            }
        )));
        let ps_ir = ir::lower_decoded_to_ir(ShaderStage::Fragment, &ps_dec).expect("lower ps 0x37");
        assert!(
            ps_ir.insts.iter().any(|i| matches!(i.op, ir::IrOp::QueryImageSizeComp { .. })),
            "0x37 debe consultar dimensiones para escalar offset int6"
        );
        let ps_lod_samples = ps_ir
            .insts
            .iter()
            .filter(|i| matches!(i.op, ir::IrOp::SampleTex2DLodComp { .. }))
            .count();
        assert_eq!(ps_lod_samples, 4, "0x37 con dmask=0xf debe emitir 4 SampleTex2DLodComp");
        let ps_lifted = lift_rdna2_stage(ShaderStage::Fragment, &ps_bytes).expect("lift ps 0x37");
        assert_valid_spirv_header(&ps_lifted.spirv_words);
        // OpImageSampleExplicitLod = 88
        assert!(ps_lifted.spirv_words.iter().skip(5).any(|w| (w & 0xFFFF) == 88));
        validate_with_spirv_val("p24_ps_sample_lz_o", &ps_lifted.spirv_words);

        // CS: `image_sample_l` (0x24, nsa=1), `image_gather4_c_lz` (0x4f, nsa=1) e `image_atomic_fmax` (0x1f, nsa=0).
        let mut cs_bytes = Vec::new();
        push_words_le(
            &mut cs_bytes,
            &[
                0xF090_010A,
                0x0061_0603,
                0x0000_0A09, // CS_3f5300: op=0x24 dim=1 nsa=1 dmask=0x1 vaddr=v3 (u), w2=(v9,v10) (v,lod)
                0xF13C_010A,
                0x00C3_0006,
                0x0000_0504, // CS_3d0000: op=0x4f dim=1 nsa=1 dmask=0x1 vaddr=v6 (zcmp), w2=(v4,v5) (u,v)
                0xF07C_0108,
                0x0001_0508, // CS_3ed300: op=0x1f dim=1 nsa=0 dmask=0x1 vaddr=v8 vdata=v5 srsrc=s4
                0xBF81_0000, // s_endpgm
            ],
        );
        let cs_dec = rdna2_decode::decode_rdna2(&cs_bytes);
        assert!(cs_dec.instructions.iter().any(|i| matches!(
            i.kind,
            rdna2_decode::DecodedKind::Mimg {
                op: rdna2_decode::MimgOp::SampleL,
                vaddr: 3,
                vaddr_y: 9,
                vaddr_z: 10,
                ..
            }
        )));
        assert!(cs_dec.instructions.iter().any(|i| matches!(
            i.kind,
            rdna2_decode::DecodedKind::Mimg {
                op: rdna2_decode::MimgOp::Gather4CLz,
                vaddr: 6,
                vaddr_y: 4,
                vaddr_z: 5,
                ..
            }
        )));
        assert!(cs_dec.instructions.iter().any(|i| matches!(
            i.kind,
            rdna2_decode::DecodedKind::Mimg {
                op: rdna2_decode::MimgOp::AtomicFmax,
                ..
            }
        )));
        let cs_ir = ir::lower_decoded_to_ir(ShaderStage::Compute, &cs_dec).expect("lower cs mimg");
        assert!(
            cs_ir.insts.iter().any(|i| matches!(i.op, ir::IrOp::SampleTex2DLodComp { .. })),
            "0x24 debe emitir SampleTex2DLodComp"
        );
        let gather_count = cs_ir
            .insts
            .iter()
            .filter(|i| matches!(i.op, ir::IrOp::GatherTex2DComp { .. }))
            .count();
        assert_eq!(gather_count, 4, "0x4f debe emitir 4 GatherTex2DComp");
        let cs_lifted = lift_rdna2_stage(ShaderStage::Compute, &cs_bytes).expect("lift cs mimg");
        assert_valid_spirv_header(&cs_lifted.spirv_words);
        // OpImageSampleExplicitLod = 88, OpImageGather = 96
        assert!(cs_lifted.spirv_words.iter().skip(5).any(|w| (w & 0xFFFF) == 88));
        assert!(cs_lifted.spirv_words.iter().skip(5).any(|w| (w & 0xFFFF) == 96));
        validate_with_spirv_val("p24_cs_mimg_l_g4c_afmax", &cs_lifted.spirv_words);
    }

    #[test]
    fn fase24_ds_write_b128_emits_four_lds_writes_and_validates() {
        // DS_WRITE_B128 (0xdf, gds=0, off=0x0010, addr=v13, data0=v4..v7).
        let w0 = 0xD800_0000u32 | (0xDFu32 << 18) | 0x0010u32;
        let w1 = 13u32 | (4u32 << 8);
        let mut bytes = Vec::new();
        push_words_le(&mut bytes, &[w0, w1, 0xBF81_0000]);

        let dec = rdna2_decode::decode_rdna2(&bytes);
        assert!(dec.instructions.iter().any(|i| matches!(
            i.kind,
            rdna2_decode::DecodedKind::Ds {
                raw_op: 0xDF,
                gds: false,
                offset: 0x0010,
                addr: 13,
                data0: 4,
                ..
            }
        )));
        let ir_mod = ir::lower_decoded_to_ir(ShaderStage::Compute, &dec).expect("lower ds 0xdf");
        assert!(ir_mod.uses_lds, "DS_WRITE_B128 debe activar uses_lds");
        let writes = ir_mod
            .insts
            .iter()
            .filter(|i| matches!(i.op, ir::IrOp::LdsWriteU32 { .. }))
            .count();
        assert_eq!(writes, 4, "DS_WRITE_B128 debe emitir 4 escrituras LDS de 32 bits");
        let lifted = lift_rdna2_stage(ShaderStage::Compute, &bytes).expect("lift ds 0xdf");
        assert_valid_spirv_header(&lifted.spirv_words);
        validate_with_spirv_val("p24_ds_write_b128", &lifted.spirv_words);
    }

    #[test]
    fn fase25_exp_mrtz_emits_frag_depth_and_validates() {
        // v_mov_b32 v0, 0x3f000000 (0.5) ; exp mrtz v0, v0, v0, v0 en=1 done ; s_endpgm
        // EXP encoding RDNA2: 0xF800_0000 | (done<<11) | (target<<4) | en_mask
        // target=8 (MrtZ) -> 0x80, done=1 -> 0x800, en_mask=1 -> 0xF800_0881
        let words: [u32; 5] = [
            0x7E00_02FF,
            0x3F00_0000,
            0xF800_0881,
            0x0000_0000,
            0xBF81_0000,
        ];
        let mut bytes = Vec::new();
        push_words_le(&mut bytes, &words);

        let dec = rdna2_decode::decode_rdna2(&bytes);
        assert!(dec.instructions.iter().any(|i| matches!(
            i.kind,
            rdna2_decode::DecodedKind::Exp {
                target: rdna2_decode::ExportTarget::MrtZ,
                ..
            }
        )));
        let lifted = lift_rdna2_stage_with_mrt_mask(
            ShaderStage::Fragment,
            &bytes,
            LiftOptions::default(),
            0x00,
        )
        .expect("lift ps mrtz");
        assert!(lifted.stats.exports_depth, "exp mrtz debe activar exports_depth");
        assert_eq!(lifted.stats.color_export_mask, 0, "depth-only no debe exportar color");
        // OpExecutionMode (16) DepthReplacing (12) y OpDecorate (71) BuiltIn (11) FragDepth (22)
        let mut has_depth_replacing = false;
        let mut has_frag_depth_builtin = false;
        let mut pc = SPIRV_HEADER_WORDS;
        while pc < lifted.spirv_words.len() {
            let wc = (lifted.spirv_words[pc] >> 16) as usize;
            let op = lifted.spirv_words[pc] & 0xFFFF;
            if wc == 0 || pc + wc > lifted.spirv_words.len() {
                break;
            }
            if op == 16 && wc >= 3 && lifted.spirv_words[pc + 2] == 12 {
                has_depth_replacing = true;
            }
            if op == 71 && wc >= 4 && lifted.spirv_words[pc + 2] == 11 && lifted.spirv_words[pc + 3] == 22 {
                has_frag_depth_builtin = true;
            }
            pc += wc;
        }
        assert!(has_depth_replacing, "debe emitir ExecutionMode DepthReplacing");
        assert!(has_frag_depth_builtin, "debe decorar BuiltIn FragDepth");
        assert_valid_spirv_header(&lifted.spirv_words);
        validate_with_spirv_val("p25_ps_mrtz", &lifted.spirv_words);
    }

    #[test]
    fn p26_mubuf_fmt_atomic_mimg_sd_sclz_ds_addtid_validate() {
        // Compute sintetico con encodings reales GFX10.3:
        // - MUBUF 0x0a offen=1 idxen=1 (`cs_1dfb00 @114c`): LoadUshort
        // - MUBUF 0x32 (`cs_383f00 @d20`): AtomicAdd
        // - MUBUF 0x03 (`LoadFormatXyzw`) y 0x07 (`StoreFormatXyzw`)
        // - MIMG 0x22 nsa=2 dim=1 (`cs_35c900 @708`): SampleD
        // - MIMG 0x2f nsa=1 dim=1 (`cs_36ed00 @4fc`): SampleCLz
        // - DS 0xb0/0xb1 (`cs_3b2200 @220 / @490`): ds_write_addtid_b32 / ds_read_addtid_b32
        let words: [u32; 19] = [
            0xE00C_0000, 0x8000_0400, // MUBUF 0x03 LoadFormatXyzw v4, v0, s0
            0xE028_3000, 0x8014_2423, // MUBUF 0x0a LoadUshort offen=1 idxen=1 v36, v35, s80
            0xE0C8_4000, 0x8002_1100, // MUBUF 0x32 AtomicAdd v17, v0, s8
            0xE01C_0000, 0x8000_0400, // MUBUF 0x07 StoreFormatXyzw v4, v0, s0
            0xF088_8F0C, 0x00A6_0C26, 0x2328_2729, 0x0000_0024, // MIMG 0x22 SampleD nsa=2
            0xF0BC_010A, 0x0061_1906, 0x0000_2524, // MIMG 0x2f SampleCLz nsa=1
            0xDAC0_0200, 0x0000_0100, // DS 0xb0 ds_write_addtid_b32 off=0x200 data0=v1
            0xDAC4_0100, 0x0000_0000, // DS 0xb1 ds_read_addtid_b32 off=0x100 vdst=v0
            // s_endpgm se anade abajo
        ];
        let mut bytes = Vec::with_capacity((words.len() + 1) * 4);
        for w in words {
            bytes.extend_from_slice(&w.to_le_bytes());
        }
        bytes.extend_from_slice(&0xBF81_0000u32.to_le_bytes());

        let dec = decode_rdna2(&bytes);
        assert!(dec.instructions.iter().any(|i| matches!(
            i.kind,
            rdna2_decode::DecodedKind::Mubuf {
                op: rdna2_decode::MubufOp::LoadUshort,
                offen: true,
                idxen: true,
                soffset: 128,
                ..
            }
        )));
        assert!(dec.instructions.iter().any(|i| matches!(
            i.kind,
            rdna2_decode::DecodedKind::Mubuf {
                op: rdna2_decode::MubufOp::AtomicAdd,
                ..
            }
        )));
        assert!(dec.instructions.iter().any(|i| matches!(
            i.kind,
            rdna2_decode::DecodedKind::Mimg {
                op: rdna2_decode::MimgOp::SampleD,
                vaddr: 35,
                vaddr_y: 36,
                ..
            }
        )));
        assert!(dec.instructions.iter().any(|i| matches!(
            i.kind,
            rdna2_decode::DecodedKind::Mimg {
                op: rdna2_decode::MimgOp::SampleCLz,
                vaddr: 6,
                vaddr_y: 36,
                vaddr_z: 37,
                ..
            }
        )));

        let cs_ir = ir::lower_decoded_to_ir(ShaderStage::Compute, &dec).expect("lower p26 cs");
        assert!(cs_ir.uses_ssbo && cs_ir.writes_ssbo);
        assert!(cs_ir.uses_lds && cs_ir.uses_local_invocation_id);
        assert!(cs_ir.insts.iter().any(|i| matches!(
            i.op,
            ir::IrOp::SsboAtomicAddU32 { .. }
                | ir::IrOp::SsboSlotAtomicU32 { op: ir::SsboAtomicOp::Add, .. }
        )));
        assert!(cs_ir.insts.iter().any(|i| matches!(i.op, ir::IrOp::LdsWriteU32 { .. })));
        assert!(cs_ir.insts.iter().any(|i| matches!(i.op, ir::IrOp::LdsReadU32 { .. })));

        let lifted = lift_rdna2_stage(ShaderStage::Compute, &bytes).expect("lift p26 cs");
        assert_valid_spirv_header(&lifted.spirv_words);
        // OpAtomicIAdd = 234
        assert!(lifted.spirv_words.iter().skip(5).any(|w| (w & 0xFFFF) == 234));
        validate_with_spirv_val("p26_cs_mubuf_mimg_ds", &lifted.spirv_words);

        // Verificar glc=0 vs glc=1 en AtomicAdd, acarreo byte->dword en sub_load y LoadFormatXyz en Vertex.
        let glc0_words: [u32; 3] = [
            0xE0C8_0000, 0x8002_1100, // MUBUF 0x32 AtomicAdd glc=0 (no sobrescribe v17)
            0xBF81_0000,
        ];
        let glc0_bytes: Vec<u8> = glc0_words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let dec_g0 = decode_rdna2(&glc0_bytes);
        assert!(dec_g0.instructions.iter().any(|i| matches!(
            i.kind,
            rdna2_decode::DecodedKind::Mubuf {
                op: rdna2_decode::MubufOp::AtomicAdd,
                glc: false,
                ..
            }
        )));

        let vs_words: [u32; 5] = [
            0xE008_2000, 0x6B02_0000, // MUBUF 0x02 LoadFormatXyz v[0:2], v0, s[8:11], s107 (UI VS real)
            0xF800_08CF, 0x0002_0100, // EXP pos0 v0, v1, v2, v0
            0xBF81_0000,
        ];
        let vs_bytes: Vec<u8> = vs_words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let vs_dec = decode_rdna2(&vs_bytes);
        let vs_ir = ir::lower_decoded_to_ir(ShaderStage::Vertex, &vs_dec).expect("lower p26 vs");
        let ssbo_loads = vs_ir
            .insts
            .iter()
            .filter(|i| matches!(i.op, ir::IrOp::LoadSsboU32 { .. } | ir::IrOp::LoadSsboSlotU32 { .. }))
            .count();
        assert_eq!(ssbo_loads, 3, "LoadFormatXyz en Vertex debe cargar 3 dwords");
        let vs_lifted = lift_rdna2_stage(ShaderStage::Vertex, &vs_bytes).expect("lift p26 vs");
        validate_with_spirv_val("p26_vs_load_format_xyz", &vs_lifted.spirv_words);
    }

    #[test]
    fn p26_b2_abi_v26_binding7_atomics_fetch_table_and_ps_inline_validate() {
        assert_eq!(LIFTER_ABI_VERSION, 35);

        // 1) Compute multi-V# en Set 0 binding 7[0..7]: s_load_dwordx4 desde s0+0x14, s0+0x24, s0+0x70,
        //    seguidos de MUBUF 0x32 AtomicAdd, 0x1e StoreDwordx4 y 0x3a AtomicOr.
        let cs_words: [u32; 17] = [
            0xF408_0200, 0xFA00_0014, // s_load_dwordx4 s[8:11], s[0:1], 0x14
            0xF408_0300, 0xFA00_0024, // s_load_dwordx4 s[12:15], s[0:1], 0x24
            0xF408_0400, 0xFA00_0070, // s_load_dwordx4 s[16:19], s[0:1], 0x70
            0xE0C8_4000, 0x8002_0100, // buffer_atomic_add v1, v0, s[8:11], 0 glc
            0xE0F0_4000, 0x8002_0100, // buffer_atomic_inc v1, v0, s[8:11], 0 glc
            0xE0F4_4000, 0x8002_0100, // buffer_atomic_dec v1, v0, s[8:11], 0 glc
            0xE078_1000, 0x8003_0400, // buffer_store_dwordx4 v[4:7], v0, s[12:15], 0 offen
            0xE0E8_1000, 0x8004_0200, // buffer_atomic_or v2, v0, s[16:19], 0 offen
            0xBF81_0000,              // s_endpgm
        ];
        let cs_bytes: Vec<u8> = cs_words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let cs_lifted = lift_rdna2_stage(ShaderStage::Compute, &cs_bytes).expect("lift cs b2");
        assert_eq!(cs_lifted.stats.ssbo_slot_count, 3);
        assert_eq!(cs_lifted.stats.ssbo_write_mask, 0b111);
        assert_eq!(cs_lifted.stats.ssbo_slot_kind[0], SSBO_SLOT_KIND_SRT_DWORD);
        assert_eq!(cs_lifted.stats.ssbo_slot_arg0[0], 5);
        assert_eq!(cs_lifted.stats.ssbo_slot_arg0[1], 9);
        assert_eq!(cs_lifted.stats.ssbo_slot_arg0[2], 28);
        // Verificar OpArrayLength (68) y OpAtomicOr (241)
        assert!(cs_lifted.spirv_words.iter().skip(5).any(|w| (w & 0xFFFF) == 68));
        assert!(cs_lifted.spirv_words.iter().skip(5).any(|w| (w & 0xFFFF) == 241));
        validate_with_spirv_val("p26_b2_cs_binding7_atomics", &cs_lifted.spirv_words);

        // 2) Vertex fetch-table + multi-CBV + SubSrt (patron UI 0x8001a4ae00 / 3D 0x8021f58d00).
        let vs_words: [u32; 20] = [
            0xF404_0A0B, 0xFA00_0000, // s_load_dwordx2 s[40:41], s[22:23], 0x0 (fetch-table)
            0xF428_0004, 0xFA00_00F0, // s_buffer_load_dwordx4 s[0:3], s[8:11], 0xf0 (CBV s8)
            0xF420_0A88, 0xFA00_002C, // s_buffer_load_dword s42, s[16:19], 0x2c (CBV s16)
            0x8F6B_8428,              // s_lshl_b32 s107, s40, 4
            0xF408_020A, 0xD600_0000, // s_load_dwordx4 s[8:11], s[20:21], s107 (V# fetch slot 0)
            0xE008_2000, 0x6B02_0000, // buffer_load_format_xyz v[0:2], v0, s[8:11], s107 idxen
            0xF404_0807, 0xFA00_0060, // s_load_dwordx2 s[32:33], s[14:15], 0x60 (sub-SRT ptr)
            0xF408_0710, 0xFA00_0030, // s_load_dwordx4 s[28:31], s[32:33], 0x30 (sub-SRT V#)
            0xE038_2000, 0x8007_0400, // buffer_load_dwordx4 v[4:7], v0, s[28:31], 0 idxen
            0xF800_08CF, 0x0302_0100, // exp pos0 v0, v1, v2, v3
            0xBF81_0000,              // s_endpgm
        ];
        let vs_bytes: Vec<u8> = vs_words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let vs_lifted = lift_rdna2_stage(ShaderStage::Vertex, &vs_bytes).expect("lift vs b2");
        assert_eq!(vs_lifted.stats.ssbo_slot_count, 2);
        assert_eq!(vs_lifted.stats.ssbo_slot_kind[0], SSBO_SLOT_KIND_VS_FETCH_TABLE);
        assert_eq!(vs_lifted.stats.ssbo_slot_arg0[0], (20 << 16) | 22);
        assert_eq!(vs_lifted.stats.ssbo_slot_arg1[0], 0);
        assert_eq!(vs_lifted.stats.ssbo_slot_kind[1], SSBO_SLOT_KIND_VS_SUB_SRT);
        assert_eq!(vs_lifted.stats.ssbo_slot_arg0[1], (14 << 16) | 0x60);
        assert_eq!(vs_lifted.stats.ssbo_slot_arg1[1], 0x30);
        assert_eq!(vs_lifted.stats.vs_cbv_sbases[0], 8);
        assert_eq!(vs_lifted.stats.vs_cbv_sbases[1], 16);
        validate_with_spirv_val("p26_b2_vs_fetch_sub_srt", &vs_lifted.spirv_words);

        // 2b) Vertex con fetch-table encadenada via VccHi (s107) + s_mov_b32 + V# inline UD (s12)
        // + s_load_dwordx4 con sbase != 0 (s20).
        let vs_vcc_words: [u32; 18] = [
            0xF404_0A0B, 0xFA00_0000, // s_load_dwordx2 s[40:41], s[22:23], 0x0 (fetch-table)
            0x8F6B_8428,              // s_lshl_b32 s107, s40, 4
            0x806B_846B,              // s_add_u32 s107, s107, 4 (encadenado desde VccHi)
            0xBEAB_036B,              // s_mov_b32 s43, s107 (copia origen desde VccHi)
            0xF408_020A, 0x5600_0000, // s_load_dwordx4 s[8:11], s[20:21], s43 (V# fetch slot)
            0xE008_2000, 0x6B02_0000, // buffer_load_format_xyz v[0:2], v0, s[8:11], s107 idxen
            0xE030_2000, 0x8003_0400, // buffer_load_dword v4, v0, s[12:15], 0 idxen (inline UD s12)
            0xF408_070A, 0xFA00_0020, // s_load_dwordx4 s[28:31], s[20:21], 0x20 (SRT sbase!=0)
            0xE030_2000, 0x8007_0500, // buffer_load_dword v5, v0, s[28:31], 0 idxen
            0xF800_08CF, 0x0302_0100, // exp pos0 v0, v1, v2, v3
            0xBF81_0000,              // s_endpgm
        ];
        let vs_vcc_bytes: Vec<u8> = vs_vcc_words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let vs_vcc_lifted =
            lift_rdna2_stage(ShaderStage::Vertex, &vs_vcc_bytes).expect("lift vs vcc");
        assert_eq!(vs_vcc_lifted.stats.ssbo_slot_count, 3);
        assert_eq!(vs_vcc_lifted.stats.ssbo_slot_kind[0], SSBO_SLOT_KIND_VS_FETCH_TABLE);
        assert_eq!(vs_vcc_lifted.stats.ssbo_slot_arg0[0], (20 << 16) | 22);
        assert_eq!(vs_vcc_lifted.stats.ssbo_slot_arg1[0], 0);
        assert_eq!(vs_vcc_lifted.stats.ssbo_slot_kind[1], SSBO_SLOT_KIND_INLINE_UD);
        assert_eq!(vs_vcc_lifted.stats.ssbo_slot_arg0[1], 12);
        assert_eq!(vs_vcc_lifted.stats.ssbo_slot_kind[2], SSBO_SLOT_KIND_SRT_DWORD);
        assert_eq!(vs_vcc_lifted.stats.ssbo_slot_arg0[2], (20 << 16) | 8);
        validate_with_spirv_val("p26_b3_vs_vcc_inline_ud", &vs_vcc_lifted.spirv_words);

        // 3) Fragment con inline CBVs (s12/s16) + sub-puntero s28->s40 (patron UI 0x8001a4dd00 / 0x8001a49a00).
        let ps_words: [u32; 11] = [
            0xF420_1AC6, 0xFA00_00CC, // s_buffer_load_dword s107, s[12:15], 0xcc
            0xF420_1A88, 0xFA00_00C4, // s_buffer_load_dword s106, s[16:19], 0xc4
            0xF408_0A0E, 0xFA00_0010, // s_load_dwordx4 s[40:43], s[28:29], 0x10
            0xF428_0614, 0xFA00_0020, // s_buffer_load_dwordx4 s[24:27], s[40:43], 0x20
            0xF800_080F, 0x0302_0100, // exp mrt0 v0, v1, v2, v3
            0xBF81_0000,              // s_endpgm
        ];
        let ps_bytes: Vec<u8> = ps_words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let ps_lifted = lift_rdna2_stage(ShaderStage::Fragment, &ps_bytes).expect("lift ps b2");
        assert_eq!(ps_lifted.stats.ind_smem_srt_dwords[0], -13);
        assert_eq!(ps_lifted.stats.ind_smem_byte_offsets[0], 0xCC);
        assert_eq!(ps_lifted.stats.ind_smem_srt_dwords[1], -17);
        assert_eq!(ps_lifted.stats.ind_smem_byte_offsets[1], 0xC4);
        assert_eq!(ps_lifted.stats.ind_smem_srt_dwords[2], (28 << 16) | 4);
        assert_eq!(ps_lifted.stats.ind_smem_byte_offsets[2], 0x20);
        validate_with_spirv_val("p26_b2_ps_inline_cbv", &ps_lifted.spirv_words);
    }

    #[test]
    fn p26_b3_abi_v29_vcc_ptr_and_vs_indirect_cbv_binding7_validate() {
        assert_eq!(LIFTER_ABI_VERSION, 35);
        // s_load_dwordx4 s[16:19], s[0:1], 0x40 (V# origin = (0, 0x40))
        // s_mov_b64 s[106:107], s[16:17] (no-bool -> debe preservar tsharp_origin en s106)
        // s_buffer_load_dwordx4 s[20:23], s[106:109], 0x10 (VS indirecto -> binding 7 slot 0 + LoadSsboSlotU32)
        // s_endpgm
        // Codificacion SOP1: 0xBE80_0000 | (sdst << 16) | (op << 8) | ssrc0
        // MovB64 = 0x04, sdst = 106 (0x6A), ssrc0 = 16 (0x10) => 0xBEEA_0410
        let words: [u32; 8] = [
            0xF408_0400, 0xFA00_0040, // s_load_dwordx4 s[16:19], s[0:1], 0x40
            0xBEEA_0410,              // s_mov_b64 s[106:107], s[16:17]
            0xF428_0535, 0xFA00_0010, // s_buffer_load_dwordx4 s[20:23], s[106:109], 0x10 (sbase=106>>1=0x35)
            0xF800_180F, 0x0302_0100, // exp pos0 v0, v1, v2, v3
            0xBF81_0000,              // s_endpgm
        ];
        let vs_bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let lifted = lift_rdna2_stage(ShaderStage::Vertex, &vs_bytes).expect("lift vs v29");
        assert_eq!(lifted.stats.ssbo_slot_count, 1);
        assert_eq!(lifted.stats.ssbo_slot_kind[0], SSBO_SLOT_KIND_SRT_DWORD);
        assert_eq!(lifted.stats.ssbo_slot_arg0[0], 16); // 0x40 / 4
        validate_with_spirv_val("p26_b3_abi_v29_vs_vcc_cbv_b7", &lifted.spirv_words);
    }

    #[test]
    fn p26_b3_abi_v30_vs_v5_vertex_index_and_ps_inline_s2_validate() {
        assert_eq!(LIFTER_ABI_VERSION, 35);
        // 1) VS NGG patron 0x8001a4ae00: v_cndmask_b32 v0, v8, v5, s14 seguido de exp pos0.
        // v5 debe iniciar con VertexIndex (no cero) para evitar colapso al vertice 0.
        let vs_words: [u32; 6] = [
            0xD501_0000, 0x003A_0B08, // v_cndmask_b32_e64 v0, v8, v5, s14 (src0=0x108, src1=0x105, src2=14)
            0xF800_08CF, 0x0302_0100, // exp pos0 v0, v1, v2, v3
            0xBF81_0000,              // s_endpgm
            0xBF81_0000,
        ];
        let vs_bytes: Vec<u8> = vs_words[..5].iter().flat_map(|w| w.to_le_bytes()).collect();
        let vs_dec = decode_rdna2(&vs_bytes);
        let vs_ir = ir::lower_decoded_to_ir(ShaderStage::Vertex, &vs_dec).expect("ir vs v30");
        // ABI v32: v5 inicia con VertexIndex y v8 con InstanceIndex.
        let vid_id = vs_ir
            .insts
            .iter()
            .find(|inst| matches!(inst.op, ir::IrOp::LoadInput(ir::InputSemantic::VertexIndex)))
            .expect("LoadInput(VertexIndex)")
            .id;
        let iid_id = vs_ir
            .insts
            .iter()
            .find(|inst| matches!(inst.op, ir::IrOp::LoadInput(ir::InputSemantic::InstanceIndex)))
            .expect("LoadInput(InstanceIndex)")
            .id;
        let traces_to = |id: ir::ValueId, target: ir::ValueId| -> bool {
            if id == target {
                return true;
            }
            vs_ir.insts.iter().any(|inst| {
                inst.id == id && matches!(inst.op, ir::IrOp::Bitcast(_, src) if src == target)
            })
        };
        let has_vid_iid_select = vs_ir.insts.iter().any(|inst| {
            matches!(inst.op, ir::IrOp::Select { on_true, on_false, .. } if traces_to(on_true, vid_id) && traces_to(on_false, iid_id))
        });
        assert!(has_vid_iid_select, "v5 debe iniciar con VertexIndex y v8 con InstanceIndex");
        let vs_lifted = lift_rdna2_stage(ShaderStage::Vertex, &vs_bytes).expect("lift vs v30");
        validate_with_spirv_val("p26_b3_abi_v30_vs_v5_vid", &vs_lifted.spirv_words);

        // 2) Fragment s_buffer_load_dword con V# inline en s[2:5] (inline_ud = 2 -> srt_dw = -3).
        let ps_words: [u32; 5] = [
            0xF420_0201, 0xFA00_0010, // s_buffer_load_dword s8, s[2:5], 0x10 (sbase=2>>1=1)
            0xF800_080F, 0x0302_0100, // exp mrt0 v0, v1, v2, v3
            0xBF81_0000,              // s_endpgm
        ];
        let ps_bytes: Vec<u8> = ps_words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let ps_lifted = lift_rdna2_stage(ShaderStage::Fragment, &ps_bytes).expect("lift ps v30");
        assert_eq!(ps_lifted.stats.ind_smem_srt_dwords[0], -3);
        assert_eq!(ps_lifted.stats.ind_smem_byte_offsets[0], 0x10);
        validate_with_spirv_val("p26_b3_abi_v30_ps_inline_s2", &ps_lifted.spirv_words);
    }

    #[test]
    fn p26_b3_abi_v31_ui_text_mubuf_x3x4_getpc_mulhi_ubyte_omod_dpp_validate() {
        assert_eq!(LIFTER_ABI_VERSION, 35);

        // 1) Patron real de `vs=0x80003f9700`: v_mul_hi_u32 + s_getpc_b64 + s_add_u32 + s_addc_u32 +
        //    MUBUF PC-relativo sobre tabla [0,1,2,0,2,3] + LoadDwordx4 (0x0E) + LoadDwordx3 (0x0F) +
        //    v_cvt_f32_ubyte0..3.
        let vs_words: [u32; 30] = [
            0xD56C_0000, 0x0002_0AFF, 0x2AAA_AAAB, // 0x00: v_mul_hi_u32 v0, 0x2aaaaaab, v5
            0xBE82_0398,                            // 0x0C: s_mov_b32 s2, 24
            0xBE80_1F00,                            // 0x10: s_getpc_b64 s[0:1] (PC=0x14)
            0x8000_00FF, 0x0000_004C,               // 0x14: s_add_u32 s0, 0x4c, s0 (0x60)
            0x8201_0180,                            // 0x1C: s_addc_u32 s1, 0, s1
            0xF408_0104, 0xFA00_0150,               // 0x20: s_load_dwordx4 s[4:7], s[8:9], 0x150
            0xE030_1000, 0x8000_0101,               // 0x28: buffer_load_dword v1, v1, s[0:3], 0 offen (tabla PC)
            0xE038_2000, 0x8001_0004,               // 0x30: buffer_load_dwordx4 v[0:3], v4, s[4:7], 0 idxen
            0xE03C_2010, 0x8001_0404,               // 0x38: buffer_load_dwordx3 v[4:6], v4, s[4:7], 0 idxen offset:16
            0x7E10_2306,                            // 0x40: v_cvt_f32_ubyte0 v8, v6
            0x7E12_2506,                            // 0x44: v_cvt_f32_ubyte1 v9, v6
            0x7E14_2706,                            // 0x48: v_cvt_f32_ubyte2 v10, v6
            0x7E16_2906,                            // 0x4C: v_cvt_f32_ubyte3 v11, v6
            0xF800_08CF, 0x0302_0100,               // 0x50: exp pos0 v0, v1, v2, v3
            0xBF81_0000,                            // 0x58: s_endpgm
            0x0000_0000,                            // 0x5C: padding
            // Tabla constante embebida en 0x60 (24 bytes = 6 dwords)
            0, 1, 2, 0, 2, 3,
        ];
        let vs_bytes: Vec<u8> = vs_words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let vs_dec = decode_rdna2(&vs_bytes);
        assert!(vs_dec.instructions.iter().any(|i| matches!(
            i.kind,
            DecodedKind::Mubuf { op: rdna2_decode::MubufOp::LoadDwordx4, offset: 0, .. }
        )));
        assert!(vs_dec.instructions.iter().any(|i| matches!(
            i.kind,
            DecodedKind::Mubuf { op: rdna2_decode::MubufOp::LoadDwordx3, offset: 16, .. }
        )));
        assert!(vs_dec.instructions.iter().any(|i| matches!(
            i.kind,
            DecodedKind::Sop1 { op: rdna2_decode::Sop1Op::GetpcB64, .. }
        )));
        assert!(vs_dec.instructions.iter().any(|i| matches!(
            i.kind,
            DecodedKind::Vop3 { op: rdna2_decode::Vop3Op::MulHiU32, .. }
        )));
        let vs_ir = ir::lower_decoded_to_ir(ShaderStage::Vertex, &vs_dec).expect("ir vs v31");
        // La tabla PC-relativa no debe consumir un slot SSBO extra: solo el V# real en s[4:7] (SRT s8+0x150).
        assert_eq!(vs_ir.stats.ssbo_slot_count, 1);
        assert_eq!(vs_ir.stats.ssbo_slot_kind[0], SSBO_SLOT_KIND_SRT_DWORD);
        assert_eq!(vs_ir.stats.ssbo_slot_arg0[0], (8 << 16) | 84);
        // LoadDwordx4 (4) + LoadDwordx3 (3) = 7 cargas sobre binding 7 slot 0.
        let slot0_loads = vs_ir
            .insts
            .iter()
            .filter(|inst| matches!(inst.op, ir::IrOp::LoadSsboSlotU32 { slot: 0, .. }))
            .count();
        assert_eq!(slot0_loads, 7, "LoadDwordx4 + LoadDwordx3 deben emitir 7 cargas");
        let vs_lifted = lift_rdna2_stage(ShaderStage::Vertex, &vs_bytes).expect("lift vs v31");
        validate_with_spirv_val("p26_b3_abi_v31_vs_ui_text", &vs_lifted.spirv_words);

        // 2) Patron real de `ps=0x80003e2700`: DPP quad_perm:[0,0,0,0] + v_sub_f32_dpp quad_perm:[1,1,1,1]
        //    (OpDPdx=207) y v_rcp_f32_sdwa con omod=3 (* 0.5).
        let ps_words: [u32; 11] = [
            0xC80C_0000,              // v_interp_p1_f32 v6, v0, attr0.x
            0x7E12_02FA, 0xFF08_0006, // v_mov_b32_dpp v9, v6 quad_perm:[0,0,0,0]
            0x0812_12FA, 0xFF08_5506, // v_sub_f32_dpp v9, v6, v9 quad_perm:[1,1,1,1] -> OpDPdx(v6)
            0x7E08_54F9, 0x0006_C604, // v_rcp_f32_sdwa v4, v4 omod=3 (*0.5)
            0xF800_080F, 0x0409_0909, // exp mrt0 v9, v9, v9, v4
            0xBF81_0000,              // s_endpgm
            0x0000_0000,
        ];
        let ps_bytes: Vec<u8> = ps_words[..10].iter().flat_map(|w| w.to_le_bytes()).collect();
        let ps_dec = decode_rdna2(&ps_bytes);
        let ps_ir = ir::lower_decoded_to_ir(ShaderStage::Fragment, &ps_dec).expect("ir ps v31");
        assert!(
            ps_ir.insts.iter().any(|inst| matches!(inst.op, ir::IrOp::DPdxF32(_))),
            "DPP quad_perm 0x00 + 0x55 en Fragment debe emitir IrOp::DPdxF32"
        );
        assert!(
            ps_ir.insts.iter().any(|inst| matches!(inst.op, ir::IrOp::ConstF32(b) if b == 0.5f32.to_bits())),
            "v_rcp_f32_sdwa con omod=3 debe multiplicar por 0.5"
        );
        let ps_lifted = lift_rdna2_stage(ShaderStage::Fragment, &ps_bytes).expect("lift ps v31");
        // Verificar emision de OpDPdx (opcode 207) en SPIR-V.
        assert!(ps_lifted.spirv_words.iter().skip(5).any(|w| (w & 0xFFFF) == 207));
        validate_with_spirv_val("p26_b3_abi_v31_ps_sdf_dpp_omod", &ps_lifted.spirv_words);
    }

    #[test]
    fn p29_abi_v32_instance_index_24_ssbo_sad_vop3p_cs_ind_smem_validate() {
        assert_eq!(LIFTER_ABI_VERSION, 35);
        assert_eq!(ir::MAX_SSBO_SLOTS, 32);
        assert_eq!(ir::SSBO_META_BASE_DWORD, 1920);

        // 1) VS: v8 usa InstanceIndex (BuiltIn 43), v_sad_u32 (VOP3 0x15D) y >8 slots SSBO (10 slots).
        let mut vs_words: Vec<u32> = Vec::new();
        // Cargar 10 V# distintos desde SRT s[0:1] y hacer 10 buffer_load_dword sobre s[4..44].
        for i in 0u32..10u32 {
            let sdata = 4 + i * 4;
            let srt_off = i * 16;
            vs_words.push(0xF408_0000 | ((sdata & 0x7F) << 6)); // s_load_dwordx4 s[sdata:+4], s[0:1], srt_off
            vs_words.push(0xFA00_0000 | srt_off);
            vs_words.push(0xE030_2000); // buffer_load_dword v0, v8, s[sdata:+4], 0 idxen
            vs_words.push(0x8000_0008 | (((sdata / 4) & 0x1F) << 16));
        }
        // v_sad_u32 v1, v0, v8, v5 (VOP3 op=0x15D: w0 = 0xD55D_0001, src0=0x100, src1=0x108, src2=0x105)
        vs_words.push(0xD55D_0001);
        vs_words.push(0x0416_1100);
        vs_words.push(0xF800_08CF); // exp pos0 v0, v1, v2, v3
        vs_words.push(0x0302_0100);
        vs_words.push(0xBF81_0000); // s_endpgm
        let vs_bytes: Vec<u8> = vs_words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let vs_dec = decode_rdna2(&vs_bytes);
        assert!(vs_dec.instructions.iter().any(|i| matches!(
            i.kind,
            rdna2_decode::DecodedKind::Vop3 { op: rdna2_decode::Vop3Op::SadU32, .. }
        )));
        let vs_lifted = lift_rdna2_stage(ShaderStage::Vertex, &vs_bytes).expect("lift vs v32");
        assert_eq!(vs_lifted.stats.ssbo_slot_count, 10);
        validate_with_spirv_val("p29_v32_vs_10ssbo_sad_iid", &vs_lifted.spirv_words);

        // 2) PS: VOP3P v_fma_mix_f32 (0x20) con op_sel_hi=0b011 (src0/src1 f16, src2 f32)
        //    + v_pk_mul_lo_u16 (0x01) + v_pk_fma_f16 (0x0E).
        let ps_words: [u32; 9] = [
            // v_fma_mix_f32 v0, v0, v1, v2 (raw_op=0x20, op_sel=0b010, op_sel_hi01=0b11, neg_lo=0, neg_hi=0)
            0xCC20_1000, 0x1C0A_0300,
            // v_pk_mul_lo_u16 v1, v0, v1 (raw_op=0x01, op_sel=0, op_sel_hi=0b011)
            0xCC01_0001, 0x1800_0300,
            // v_pk_fma_f16 v2, v0, v1, v2 (raw_op=0x0E, op_sel=0, op_sel_hi=0b111)
            0xCC0E_4002, 0x1C0A_0300,
            0xF800_080F, 0x0302_0100, // exp mrt0 v0, v1, v2, v3
            0xBF81_0000,              // s_endpgm
        ];
        let ps_bytes: Vec<u8> = ps_words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let ps_ir = ir::lower_decoded_to_ir(ShaderStage::Fragment, &decode_rdna2(&ps_bytes))
            .expect("ir ps v32");
        assert!(ps_ir.insts.iter().any(|i| matches!(i.op, ir::IrOp::PackHalf2x16 { .. })));
        assert!(ps_ir.insts.iter().any(|i| matches!(i.op, ir::IrOp::FmaF32(_, _, _))));
        let ps_lifted = lift_rdna2_stage(ShaderStage::Fragment, &ps_bytes).expect("lift ps v32");
        validate_with_spirv_val("p29_v32_ps_vop3p", &ps_lifted.spirv_words);

        // 3) Compute: SMEM indirecto desde puntero 64-bit cargado de SRT `s[0:1]` (+0x180 -> s[2:3], luego s[2:3]+0x10).
        let cs_words: [u32; 5] = [
            0xF404_0080, 0xFA00_0180, // s_load_dwordx2 s[2:3], s[0:1], 0x180
            0xF408_0101, 0xFA00_0010, // s_load_dwordx4 s[4:7], s[2:3], 0x10 (sbase=2>>1=1)
            0xBF81_0000,              // s_endpgm
        ];
        let cs_bytes: Vec<u8> = cs_words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let cs_lifted = lift_rdna2_stage(ShaderStage::Compute, &cs_bytes).expect("lift cs v32");
        assert_eq!(cs_lifted.stats.ind_smem_srt_dwords[0], 96);
        assert_eq!(cs_lifted.stats.ind_smem_byte_offsets[0], 0x10);
        validate_with_spirv_val("p29_v32_cs_ind_smem", &cs_lifted.spirv_words);
    }

    #[test]
    fn p29_spirv_emission_is_bit_deterministic_with_cfg_mrt() {
        // Shader Fragment con salto CFG (2 bloques) y 4 MRTs (`mrt0..mrt3`) para ejercitar
        // el bucle de inicializacion de `out_color_vars` en CFG y verificar determinismo exacto.
        let ps_words: [u32; 12] = [
            0xBF84_0001,              // s_cbranch_scc0 +1 (fuerza CFG con multiples bloques)
            0xBF80_0000,              // s_nop 0
            0xF800_000F, 0x0302_0100, // exp mrt0 v0, v1, v2, v3
            0xF800_001F, 0x0302_0100, // exp mrt1 v0, v1, v2, v3
            0xF800_002F, 0x0302_0100, // exp mrt2 v0, v1, v2, v3
            0xF800_083F, 0x0302_0100, // exp mrt3 v0, v1, v2, v3 done
            0xBF81_0000,              // s_endpgm
            0xBF80_0000,              // pad
        ];
        let ps_bytes: Vec<u8> = ps_words[..11].iter().flat_map(|w| w.to_le_bytes()).collect();
        let first = lift_rdna2_stage(ShaderStage::Fragment, &ps_bytes).expect("lift ps cfg 0");
        for i in 1..8 {
            let next = lift_rdna2_stage(ShaderStage::Fragment, &ps_bytes).expect("lift ps cfg n");
            assert_eq!(
                first.spirv_words, next.spirv_words,
                "emision SPIR-V no determinista en iteracion {i}"
            );
        }
        validate_with_spirv_val("p29_ps_cfg_mrt_deterministic", &first.spirv_words);
    }

    #[test]
    fn p31_abi_v33_fragment_ssbo_disjoint_nonwritable_cs_subsrt_and_determinism() {
        assert_eq!(LIFTER_ABI_VERSION, 35);
        assert_eq!(ir::MAX_SSBO_SLOTS, 32);
        assert_eq!(ir::MAX_VS_SSBO_SLOTS, 20);
        assert_eq!(ir::FS_SSBO_SLOT_BASE, 20);
        assert_eq!(ir::MAX_FS_SSBO_SLOTS, 12);

        // 1) Fragment Shader: carga V# desde SRT s[0:1]+0x40 (kind=1), sub-SRT *(s[0:1]+0x80)+0x10 (kind=4),
        //    inline UD s[4:7] (kind=2), hace buffer_load_dword en los 3 y un buffer_store_dword que debe ser no-op.
        let ps_words: [u32; 21] = [
            0xF408_0200, 0xFA00_0040, // s_load_dwordx4 s[8:11], s[0:1], 0x40 (kind=1)
            0xF404_0300, 0xFA00_0080, // s_load_dwordx2 s[12:13], s[0:1], 0x80 (sub-srt ptr)
            0xF408_0406, 0xFA00_0010, // s_load_dwordx4 s[16:19], s[12:13], 0x10 (kind=4, sbase=12>>1=6)
            0xE030_0000, 0x8002_0000, // buffer_load_dword v0, v0, s[8:11], 0 -> slot 12
            0xE030_0000, 0x8004_0100, // buffer_load_dword v1, v0, s[16:19], 0 -> slot 13
            0xE030_0000, 0x8001_0200, // buffer_load_dword v2, v0, s[4:7], 0 -> slot 14 (inline UD s4)
            0xE070_0000, 0x8002_0000, // buffer_store_dword v0, v0, s[8:11], 0 -> no-op en Fragment
            0xF800_080F, 0x0302_0100, // exp mrt0 v0, v1, v2, v3 done
            0xBF81_0000,              // s_endpgm
            0xBF80_0000, 0xBF80_0000, 0xBF80_0000, 0xBF80_0000,
        ];
        let ps_bytes: Vec<u8> = ps_words[..17].iter().flat_map(|w| w.to_le_bytes()).collect();
        let ps_lifted = lift_rdna2_stage(ShaderStage::Fragment, &ps_bytes).expect("lift ps v33");
        assert_eq!(ps_lifted.stats.ssbo_slot_count, 23, "FS usa slots fisicos 20, 21, 22");
        assert_eq!(ps_lifted.stats.ssbo_write_mask, 0, "FS nunca debe marcar escrituras SSBO");
        for k in 0..20 {
            assert_eq!(ps_lifted.stats.ssbo_slot_kind[k], ir::SSBO_SLOT_KIND_NONE);
        }
        assert_eq!(ps_lifted.stats.ssbo_slot_kind[20], ir::SSBO_SLOT_KIND_SRT_DWORD);
        assert_eq!(ps_lifted.stats.ssbo_slot_arg0[20], 16);
        assert_eq!(ps_lifted.stats.ssbo_slot_kind[21], ir::SSBO_SLOT_KIND_VS_SUB_SRT);
        assert_eq!(ps_lifted.stats.ssbo_slot_arg0[21], 0x80);
        assert_eq!(ps_lifted.stats.ssbo_slot_arg1[21], 0x10);
        assert_eq!(ps_lifted.stats.ssbo_slot_kind[22], ir::SSBO_SLOT_KIND_INLINE_UD);
        assert_eq!(ps_lifted.stats.ssbo_slot_arg0[22], 4);
        // Verificar decoracion OpDecorate NonWritable (24) en el SPIR-V Fragment.
        let mut has_non_writable = false;
        let mut wi = 5usize;
        while wi < ps_lifted.spirv_words.len() {
            let w0 = ps_lifted.spirv_words[wi];
            let wc = ((w0 >> 16) & 0xFFFF) as usize;
            let op = w0 & 0xFFFF;
            if wc == 0 || wi + wc > ps_lifted.spirv_words.len() {
                break;
            }
            if op == 71 && wc >= 3 && ps_lifted.spirv_words[wi + 2] == 24 {
                has_non_writable = true;
            }
            wi += wc;
        }
        assert!(has_non_writable, "Fragment SSBO binding 7 debe llevar OpDecorate NonWritable");
        validate_with_spirv_val("p31_v33_ps_ssbo_disjoint", &ps_lifted.spirv_words);

        // Determinismo bit-a-bit en 4 pasadas consecutivas.
        for i in 0..4 {
            let again = lift_rdna2_stage(ShaderStage::Fragment, &ps_bytes).expect("lift ps v33 det");
            assert_eq!(
                ps_lifted.spirv_words, again.spirv_words,
                "SPIR-V v33 no determinista en pasada {i}"
            );
        }

        // 2) Vertex Shader: acotado a slots fisicos 0..19 sin invadir 20..31.
        let mut vs_words: Vec<u32> = Vec::new();
        for i in 0u32..22u32 {
            let sdata = 4 + (i % 14) * 4;
            let srt_off = i * 16;
            vs_words.push(0xF408_0000 | ((sdata & 0x7F) << 6));
            vs_words.push(0xFA00_0000 | srt_off);
            vs_words.push(0xE030_2000);
            vs_words.push(0x8000_0008 | (((sdata / 4) & 0x1F) << 16));
        }
        vs_words.push(0xF800_08CF);
        vs_words.push(0x0302_0100);
        vs_words.push(0xBF81_0000);
        let vs_bytes: Vec<u8> = vs_words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let vs_lifted = lift_rdna2_stage(ShaderStage::Vertex, &vs_bytes).expect("lift vs v35 cap20");
        assert_eq!(vs_lifted.stats.ssbo_slot_count, 20, "VS acotado a 20 slots (0..19)");
        for k in 20..32 {
            assert_eq!(vs_lifted.stats.ssbo_slot_kind[k], ir::SSBO_SLOT_KIND_NONE);
        }
        validate_with_spirv_val("p31_v35_vs_cap20", &vs_lifted.spirv_words);

        // 3) Compute Shader: sub-SRT kind=4 + inline UD kind=2 (s[4:7]) -> slots 0 y 1.
        let cs_words: [u32; 9] = [
            0xF404_0300, 0xFA00_0020, // s_load_dwordx2 s[12:13], s[0:1], 0x20
            0xF408_0406, 0xFA00_0010, // s_load_dwordx4 s[16:19], s[12:13], 0x10 (sub-SRT kind=4)
            0xE030_0000, 0x8004_0000, // buffer_load_dword v0, v0, s[16:19], 0 -> slot 0 (kind=4)
            0xE030_0000, 0x8001_0100, // buffer_load_dword v1, v0, s[4:7], 0 -> slot 1 (kind=2, s4)
            0xBF81_0000,              // s_endpgm
        ];
        let cs_bytes: Vec<u8> = cs_words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let cs_lifted = lift_rdna2_stage(ShaderStage::Compute, &cs_bytes).expect("lift cs v33");
        assert_eq!(cs_lifted.stats.ssbo_slot_count, 2);
        assert_eq!(cs_lifted.stats.ssbo_slot_kind[0], ir::SSBO_SLOT_KIND_VS_SUB_SRT);
        assert_eq!(cs_lifted.stats.ssbo_slot_arg0[0], 0x20);
        assert_eq!(cs_lifted.stats.ssbo_slot_arg1[0], 0x10);
        assert_eq!(cs_lifted.stats.ssbo_slot_kind[1], ir::SSBO_SLOT_KIND_INLINE_UD);
        assert_eq!(cs_lifted.stats.ssbo_slot_arg0[1], 4);
        validate_with_spirv_val("p31_v33_cs_kind2_kind4", &cs_lifted.spirv_words);
    }

    #[test]
    fn fase32_sub_srt_tsharp_metadata_is_abi_v33_neutral() {
        assert_eq!(LIFTER_ABI_VERSION, 35);
        // Fragment shader con T# directo desde s[0:1]+0x20 y T# desde sub-SRT *(s[0:1]+0x40)+0x60
        // mas un T# desde user_data s[4:5]+0x80.
        let ps_words: [u32; 16] = [
            0xF40C_0200, 0xFA00_0020, // s_load_dwordx8 s[8:15], s[0:1], 0x20 (SRT raiz)
            0xF404_0400, 0xFA00_0040, // s_load_dwordx2 s[16:17], s[0:1], 0x40 (sub-SRT ptr)
            0xF40C_0608, 0xFA00_0060, // s_load_dwordx8 s[24:31], s[16:17], 0x60 (T# en sub-SRT, sbase=16>>1=8)
            0xF40C_0802, 0xFA00_0080, // s_load_dwordx8 s[32:39], s[4:5], 0x80 (T# desde UD s4, sbase=4>>1=2)
            0xF080_0F08, 0x0002_0000, // image_sample v[0:3], v[0:1], s[8:15], s[0:3]
            0xF080_0F08, 0x0006_0400, // image_sample v[4:7], v[0:1], s[24:31], s[0:3]
            0xF080_0F08, 0x0008_0800, // image_sample v[8:11], v[0:1], s[32:39], s[0:3]
            0xF800_080F, 0x0302_0100, // exp mrt0 v0, v1, v2, v3 done
        ];
        let mut ps_bytes: Vec<u8> = ps_words.iter().flat_map(|w| w.to_le_bytes()).collect();
        ps_bytes.extend_from_slice(&0xBF81_0000u32.to_le_bytes()); // s_endpgm
        let lifted = lift_rdna2_stage(ShaderStage::Fragment, &ps_bytes).expect("lift sub-srt t#");
        // Orden por (sbase, off): (0, 0x20), (4, 0x80), (16, 0x60).
        assert_eq!(lifted.stats.sampled_tex_srt_dwords[0], 8);
        assert_eq!(lifted.stats.sampled_tex_parent_srt_dwords[0], -1);
        assert_eq!(lifted.stats.sampled_tex_parent_is_ud[0], 0);
        assert_eq!(lifted.stats.sampled_tex_srt_dwords[1], 32);
        assert_eq!(lifted.stats.sampled_tex_parent_srt_dwords[1], 4);
        assert_eq!(lifted.stats.sampled_tex_parent_is_ud[1], 1);
        assert_eq!(lifted.stats.sampled_tex_srt_dwords[2], 24);
        assert_eq!(lifted.stats.sampled_tex_parent_srt_dwords[2], 16);
        assert_eq!(lifted.stats.sampled_tex_parent_is_ud[2], 0);
        // Igualdad bit-a-bit en repeticion + validacion spirv-val.
        let lifted2 = lift_rdna2_stage(ShaderStage::Fragment, &ps_bytes).expect("lift sub-srt t# 2");
        assert_eq!(lifted.spirv_words, lifted2.spirv_words);
        validate_with_spirv_val("p32_sub_srt_tsharp", &lifted.spirv_words);
    }

    #[test]
    fn fase33_v34_cfg_vgpr_preserve_mov_f32_mods_and_ngg_opcodes() {
        assert_eq!(LIFTER_ABI_VERSION, 35);
        // Vertex shader NGG con rama CFG (`cfg_mode = true`), `s_sendmsg`, `s_lshr_b64 exec, -1, vcc_lo`,
        // `s_bfe_u64`, `s_cmp_eq_u64`, `v_rndne_f32`, `v_mov_b32_sdwa -v3` tras borde de bloque,
        // `buffer_load_dword` con indice en `v4` escrito en bloque 1, `exp prim` y `exp pos0` con `v3` escrito en bloque 1.
        let vs_words: &[u32] = &[
            0xBF90_0009,              // s_sendmsg MSG_GS_ALLOC_REQ (SoppOp::SendMsg = 16)
            0x90FE_6AC1,              // s_lshr_b64 exec, -1, vcc_lo (NGG prologue -> ConstBool(true))
            0x9490_6B0C,              // s_bfe_u64 s[16:17], s[12:13], vcc_hi
            0xBF12_8016,              // s_cmp_eq_u64 s[22:23], 0
            0x7E06_02F2,              // v_mov_b32 v3, 1.0f (escrito en bloque 1; InlineFloat 1.0 = 0xF2)
            0x7E08_0282,              // v_mov_b32 v4, 2    (escrito en bloque 1; InlineInt 2 = 0x82)
            0xBF84_0001,              // s_cbranch_scc0 +1  (activa cfg_mode)
            0xBF80_0000,              // s_nop 0 (bloque 2)
            // Bloque 3 (merge): `ctx.vgpr` vacio tras `reset_block_cache()`, pero `vgpr_slot[3/4]` existe.
            0x7E00_4700,              // v_rndne_f32 v0, v0
            0x7E0A_02F9, 0x0010_0003, // v_mov_b32_sdwa v5, -v3 (neg=bit20, src0=v3)
            0xD501_0006, 0x21AA_0103, // v_cndmask_b32_e64 v6, -v3, v0, vcc_lo (neg src0)
            0xE030_2000, 0x8002_0104, // buffer_load_dword v1, v4, s[8:11], 0 idxen
            0xF800_0141, 0x0000_0000, // exp prim v0 (ExportTarget::Prim = 20 -> no-op)
            0xF800_08CF, 0x0305_0106, // exp pos0 v6, v1, v5, v3 done (en=0xF, target=12, done=bit11)
            0xBF81_0000,              // s_endpgm
        ];
        let vs_bytes: Vec<u8> = vs_words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let decoded = rdna2_decode::decode_rdna2(&vs_bytes);
        assert!(decoded.instructions.iter().any(|i| matches!(
            i.kind,
            rdna2_decode::DecodedKind::Sopp { op: rdna2_decode::SoppOp::SendMsg, .. }
        )));
        assert!(decoded.instructions.iter().any(|i| matches!(
            i.kind,
            rdna2_decode::DecodedKind::Sop2 { op: rdna2_decode::Sop2Op::LshrB64, .. }
        )));
        assert!(decoded.instructions.iter().any(|i| matches!(
            i.kind,
            rdna2_decode::DecodedKind::Sop2 { op: rdna2_decode::Sop2Op::BfeU64, .. }
        )));
        assert!(decoded.instructions.iter().any(|i| matches!(
            i.kind,
            rdna2_decode::DecodedKind::Sopc { op: rdna2_decode::SopcOp::CmpEqU64, .. }
        )));
        assert!(decoded.instructions.iter().any(|i| matches!(
            i.kind,
            rdna2_decode::DecodedKind::Vop1 { op: rdna2_decode::Vop1Op::RndneF32, .. }
        )));
        assert!(decoded.instructions.iter().any(|i| matches!(
            i.kind,
            rdna2_decode::DecodedKind::Exp { target: rdna2_decode::ExportTarget::Prim, .. }
        )));

        let ir_mod = ir::lower_decoded_to_ir(ShaderStage::Vertex, &decoded).expect("lower v34 vs");
        assert!(!ir_mod.blocks.is_empty(), "debe bajar en cfg_mode");
        assert!(
            ir_mod.insts.iter().any(|i| matches!(i.op, ir::IrOp::RndneF32(_))),
            "debe emitir IrOp::RndneF32"
        );
        let neg_count = ir_mod
            .insts
            .iter()
            .filter(|i| matches!(i.op, ir::IrOp::NegF32(_)))
            .count();
        assert!(
            neg_count >= 2,
            "v_mov_b32_sdwa -v3 y v_cndmask_b32_e64 -v3 deben preservar NegF32 (got {neg_count})"
        );
        // Verificar que `exp pos0` lee `v3` desde su slot CFG (NO lo sustituye por ConstF32(1.0) falso)
        // y que `buffer_load_dword v1, v4` no inyecta un segundo LoadInput(VertexIndex) para v4.
        let vid_loads = ir_mod
            .insts
            .iter()
            .filter(|i| matches!(i.op, ir::IrOp::LoadInput(ir::InputSemantic::VertexIndex)))
            .count();
        assert_eq!(vid_loads, 1, "v4 ya escrito en bloque 1 no debe sobreescribirse con VertexIndex");
        let pos_w = ir_mod
            .insts
            .iter()
            .find_map(|i| match i.op {
                ir::IrOp::StoreOutput {
                    target: ir::ExportTargetIr::Position,
                    c3,
                    ..
                } => Some(c3),
                _ => None,
            })
            .expect("StoreOutput Position.w");
        assert!(
            !matches!(ir_mod.insts[pos_w.0 as usize].op, ir::IrOp::ConstF32(_)),
            "exp pos0.w debe venir del registro CFG v3, no de ConstF32 fallback"
        );

        let lifted = lift_rdna2_stage(ShaderStage::Vertex, &vs_bytes).expect("lift v34 vs");
        let lifted2 = lift_rdna2_stage(ShaderStage::Vertex, &vs_bytes).expect("lift v34 vs 2");
        assert_eq!(lifted.spirv_words, lifted2.spirv_words, "determinismo bit-a-bit v34");
        validate_with_spirv_val("p33_v34_cfg_ngg_vs", &lifted.spirv_words);
    }

    #[test]
    fn fase33_v35_cfg_sgpr_origin_preserve_fetch_table_and_merge_block() {
        assert_eq!(LIFTER_ABI_VERSION, 35);
        // Patron real de VS NGG 3D (`0x80322ea600`): Bloque 0 salta con CBranchScc0 a Bloque 2
        // o cae a Bloque 1; Bloque 1 sobreescribe `s[20:23]` (clobber) y salta con Branch a Bloque 3;
        // Bloque 2 lee la fetch-table en `s[20:21]` (sbase=10) + `s_load_dwordx4 s[24:27], s[18:19], soff=s22`
        // + `buffer_load_format_xyzw` -> debe emitir slot `kind:3` (VS_FETCH_TABLE) sin caer a `uses_ssbo`;
        // Bloque 3 (merge) conserva `s[8:9]` intacto desde Bloque 0 y carga sub-SRT `kind:4`.
        let vs_words: &[u32] = &[
            // Bloque 0 (offset 0x00): s_load_dwordx2 s[12:13], s[8:9], 0x60; s_cbranch_scc0 +3 -> 0x18 (Bloque 2)
            0xF404_0304, 0xFA00_0060, // 0x00..0x08: s_load_dwordx2 s[12:13], s[8:9], 0x60 (sub-SRT ptr)
            0xBF84_0003,              // 0x08..0x0C: s_cbranch_scc0 +3 -> 0x0C + 12 = 0x18
            // Bloque 1 (offset 0x0C): sobreescribe s[20:23] y salta a 0x30 (Bloque 3)
            0xF408_0504, 0xFA00_0010, // 0x0C..0x14: s_load_dwordx4 s[20:23], s[8:9], 0x10 (clobber s20!)
            0xBF82_0006,              // 0x14..0x18: s_branch +6 -> 0x18 + 24 = 0x30
            // Bloque 2 (offset 0x18): lee fetch-table desde s[20:21] (sbase=10) -> s22
            0xF400_058A, 0xFA00_0000, // 0x18..0x20: s_load_dword s22, s[20:21], 0x0 (sdata=22, sbase=20>>1=10)
            0xF408_0609, 0x2C00_0000, // 0x20..0x28: s_load_dwordx4 s[24:27], s[18:19], s22 (soffset=22<<25=0x2C00_0000)
            0xE00C_2000, 0x8006_0000, // 0x28..0x30: buffer_load_format_xyzw v[0:3], v0, s[24:27], 0 idxen
            // Bloque 3 (offset 0x30, merge): carga V# desde sub-SRT s[12:13]+0x20 -> slot kind:4
            0xF408_0706, 0xFA00_0020, // 0x30..0x38: s_load_dwordx4 s[28:31], s[12:13], 0x20 (sbase=12>>1=6)
            0xE030_0000, 0x8007_0400, // 0x38..0x40: buffer_load_dword v4, v0, s[28:31], 0
            0xF800_08CF, 0x0302_0100, // 0x40..0x48: exp pos0 v0, v1, v2, v3 done
            0xBF81_0000,              // 0x48..0x4C: s_endpgm
        ];
        let vs_bytes: Vec<u8> = vs_words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let decoded = rdna2_decode::decode_rdna2(&vs_bytes);
        let ir_mod = ir::lower_decoded_to_ir(ShaderStage::Vertex, &decoded).expect("lower v35 cfg sgpr");
        assert!(!ir_mod.uses_ssbo, "VS con kind:3 preservado no debe caer al SSBO legacy binding 0");
        let lifted = lift_rdna2_stage(ShaderStage::Vertex, &vs_bytes).expect("lift v35 cfg sgpr");
        assert_eq!(lifted.stats.ssbo_slot_count, 2, "debe asignar 1 slot kind:3 y 1 slot kind:4");
        assert_eq!(lifted.stats.ssbo_slot_kind[0], ir::SSBO_SLOT_KIND_VS_FETCH_TABLE);
        assert_eq!(lifted.stats.ssbo_slot_kind[1], ir::SSBO_SLOT_KIND_VS_SUB_SRT);
        assert_eq!(lifted.stats.ssbo_slot_arg1[1], 0x20);
        let lifted2 = lift_rdna2_stage(ShaderStage::Vertex, &vs_bytes).expect("lift v35 cfg sgpr 2");
        assert_eq!(lifted.spirv_words, lifted2.spirv_words, "determinismo bit-a-bit v35");
        validate_with_spirv_val("p33_v35_cfg_sgpr_origins", &lifted.spirv_words);
    }
}
