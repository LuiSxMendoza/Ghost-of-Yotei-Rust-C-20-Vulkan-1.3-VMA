//! Claves deterministas de caché y versionado ABI del shader lifter.
//!
//! Cada cambio incompatible en el decodificador, la IR o el emisor SPIR-V 1.6
//! debe incrementar [`LIFTER_ABI_VERSION`] o la firma de capacidades para que
//! `PipelineCacheManager` (`cache/pipelines.vkcache`, cabecera `"YVKC"`)
//! invalide automáticamente pipelines cacheados de versiones previas.

use crate::ir::{LiftOptions, ShaderStage};

/// Versión numérica explícita de la ABI del shader lifter (Fase 33 ABI v35: snapshot/restore de orígenes SGPR por bloque CFG, 32 slots SSBO con partición VS `0..19` / FS `20..31`, preservación de slots VGPR en fronteras CFG, modificadores F32 en `v_mov_b32`/`v_cndmask_b32` y opcodes NGG VS).
pub const LIFTER_ABI_VERSION: u32 = 35;

const ABI_SIGNATURE: &[u8] =
    b"yotei-shader-lifter:rdna2-gfx10.3->spirv1.6:abi=35:pushc=16B:smem-ssbo=8KB:vsharp-rw=16KB:ssbo-slots=32:b7-raw-arrlen:multitex=16:img-fetch:resinfo:nsa:srt-offsets:multi-uav=8:uav-img=b3:tex3d=4:uav3d=4:localsize-dyn:vs-out4:ps-mrt8:mubuf-idx:logical-glsl450:gather4lz:exp-compr-f16x2:vop3-gfx10-fix:exec-pred:sop2-gfx10-fix:gds-b4:mbcnt:vs-smem-hi:vs-srsrc:smem-soffset:cfg-switch:cfg-pc-preload:cs-smem-base0:smem-oob-zero:ds-read2-lds:ps-ind-vsharp=16:vop3-cndmask-mod:vop3-clamp:uav2d-fmt-unk:mimg-lzo-l-g4c-afmax:ds-w128:ps-fragdepth:mubuf-fmt-atom-glc-carry:mimg-sd123-sclz:ds-addtid-3d:mubuf-atomics-full-cas-incdec:vs-fetch-table:vs-multi-cbv=4:vs-vcc-fetch-inline-ud:vcc-ptr-vs-cbv-b7-ud0:vs-v5-vid-v8-iid:mubuf-x3x4-fix:mulhi-u32:cvt-ubyte:getpc-table:sdwa-omod:dpp-dpdx:vop3-sad-u32:vop3p-mix-pkf16:cs-ind-smem:ps-b7-20-31:cs-b7-ud-subsrt:gfx-ssbo-ro:cfg-vgpr-slot-fix:mov-cndmask-f32-mod:ngg-opcodes-v34:cfg-sgpr-origins-v35";

/// Hash determinista FNV-1a de 64 bits de la ABI actual del lifter.
pub const LIFTER_ABI_HASH: u64 = fnv1a_64_const(ABI_SIGNATURE);

/// Calcula el hash FNV-1a de 64 bits en tiempo de compilación o ejecución.
pub const fn fnv1a_64_const(bytes: &[u8]) -> u64 {
    const OFFSET_BASIS: u64 = 0xCBF2_9CE4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01B3;
    let mut hash = OFFSET_BASIS;
    let mut i = 0;
    while i < bytes.len() {
        hash ^= bytes[i] as u64;
        hash = hash.wrapping_mul(PRIME);
        i += 1;
    }
    hash
}

/// Genera una clave única de 64 bits para un shader RDNA2 concreto en una etapa.
///
/// Mezcla [`LIFTER_ABI_HASH`], la etapa (`Vertex`/`Fragment`/`Compute`), la
/// longitud y todos los bytes de la ISA para evitar colisiones entre etapas o
/// entre versiones incompatibles del traductor.
pub fn hash_shader_key(stage: ShaderStage, isa_bytes: &[u8]) -> u64 {
    const PRIME: u64 = 0x0000_0100_0000_01B3;
    let mut h = LIFTER_ABI_HASH;
    h ^= stage.as_u8() as u64;
    h = h.wrapping_mul(PRIME);

    let len_bytes = (isa_bytes.len() as u64).to_le_bytes();
    for b in len_bytes {
        h ^= b as u64;
        h = h.wrapping_mul(PRIME);
    }
    for &b in isa_bytes {
        h ^= b as u64;
        h = h.wrapping_mul(PRIME);
    }
    h
}

/// Fase 17: genera una clave de 64 bits mezclando además las opciones PM4 reales
/// (`workgroup_size` acotado y `compute_pgm_rsrc2`) cuando difieren del valor por defecto.
pub fn hash_shader_key_with_options(stage: ShaderStage, isa_bytes: &[u8], opts: LiftOptions) -> u64 {
    const PRIME: u64 = 0x0000_0100_0000_01B3;
    let mut h = hash_shader_key(stage, isa_bytes);
    if opts == LiftOptions::default() {
        return h;
    }
    let wg = opts.clamped_workgroup_size();
    for w in [wg[0], wg[1], wg[2], opts.compute_pgm_rsrc2] {
        for b in w.to_le_bytes() {
            h ^= b as u64;
            h = h.wrapping_mul(PRIME);
        }
    }
    h
}

/// Fase 22 (Bloque 2): igual que `hash_shader_key_with_options`, mezclando además
/// `active_mrt_mask` cuando difiere de `0xFF` para evitar colisiones entre variantes SPIR-V.
pub fn hash_shader_key_with_options_and_mrt(
    stage: ShaderStage,
    isa_bytes: &[u8],
    opts: LiftOptions,
    active_mrt_mask: u8,
) -> u64 {
    const PRIME: u64 = 0x0000_0100_0000_01B3;
    let mut h = hash_shader_key_with_options(stage, isa_bytes, opts);
    if active_mrt_mask != 0xFF {
        h ^= active_mrt_mask as u64;
        h = h.wrapping_mul(PRIME);
    }
    h
}
