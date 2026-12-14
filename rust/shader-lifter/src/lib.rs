//! `yotei-shader-lifter`: traduccion RDNA2 (PS5) -> SPIR-V 1.6.
//!
//! Fase 0: stub valido para el smoke test FFI. El lifter real (decodificacion
//! de instrucciones RDNA2, control flow, recursos y emision SPIR-V) llega en
//! fases posteriores.

/// Magic estandar de un modulo SPIR-V (`0x07230203` en little-endian).
pub const SPIRV_MAGIC: u32 = 0x0723_0203;

/// Version SPIR-V 1.6 codificada como `(major << 16) | (minor << 8)`.
pub const SPIRV_VERSION_1_6: u32 = 0x0001_0600;

/// Numero de palabras de la cabecera fisica de SPIR-V.
pub const SPIRV_HEADER_WORDS: usize = 5;

/// Instruccion `s_endpgm` de RDNA2 en little-endian (`00 00 81 BF`).
pub const S_ENDPGM_BYTES: [u8; 4] = [0x00, 0x00, 0x81, 0xBF];

/// Traduce un flujo de bytes de ISA RDNA2 a un modulo SPIR-V.
///
/// Contrato del stub:
/// - Rechaza un slice vacio con `Err`.
/// - Para cualquier entrada no vacia devuelve una cabecera SPIR-V 1.6 valida
///   (5 palabras: magic, version, generator, bound, schema).
pub fn lift_rdna2_to_spirv(isa_bytes: &[u8]) -> Result<Vec<u32>, &'static str> {
    if isa_bytes.is_empty() {
        return Err("empty RDNA2 ISA input");
    }

    // TODO(fase-1): decodificar el flujo RDNA2 (s_endpgm, valu, scalar, etc.)
    // y emitir un modulo SPIR-V real con OpCapability/OpMemoryModel/OpEntryPoint.
    let mut words = Vec::with_capacity(SPIRV_HEADER_WORDS);
    words.push(SPIRV_MAGIC);
    words.push(SPIRV_VERSION_1_6);
    words.push(0); // generator: sin herramienta asignada
    words.push(1); // bound: id maximo + 1
    words.push(0); // schema: reservado
    Ok(words)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_input_is_rejected() {
        assert!(lift_rdna2_to_spirv(&[]).is_err());
    }

    #[test]
    fn endpgm_lifts_to_valid_spirv_1_6_header() {
        let words = lift_rdna2_to_spirv(&S_ENDPGM_BYTES).expect("stub SPIR-V");
        assert_eq!(words.len(), SPIRV_HEADER_WORDS);
        assert_eq!(words[0], SPIRV_MAGIC);
        assert_eq!(words[1], SPIRV_VERSION_1_6);
        assert_eq!(words[2], 0);
        assert_eq!(words[3], 1);
        assert_eq!(words[4], 0);
    }
}
