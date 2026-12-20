//! Claves deterministas de caché y versionado ABI del shader lifter.
//!
//! Cada cambio incompatible en el decodificador, la IR o el emisor SPIR-V 1.6
//! debe incrementar [`LIFTER_ABI_VERSION`] o la firma de capacidades para que
//! `PipelineCacheManager` (`cache/pipelines.vkcache`, cabecera `"YVKC"`)
//! invalide automáticamente pipelines cacheados de versiones previas.

use crate::ir::ShaderStage;

/// Versión numérica explícita de la ABI del shader lifter.
pub const LIFTER_ABI_VERSION: u32 = 5;

const ABI_SIGNATURE: &[u8] =
    b"yotei-shader-lifter:rdna2-gfx10.3->spirv1.6:abi=5:pushc=16B:smem-ssbo=4KB:vsharp-rw=64KB:uav-img=b3:vs-out4:ps-rt0:mubuf-idx:logical-glsl450";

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
