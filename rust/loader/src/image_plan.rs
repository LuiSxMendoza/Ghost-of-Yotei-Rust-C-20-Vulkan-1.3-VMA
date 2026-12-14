//! Plano de memoria virtual a partir de los `PT_LOAD` del ELF64.
//!
//! En Fase 2 habra que reservar memoria con VirtualAlloc y copiar cada
//! `PT_LOAD`. Este modulo calcula, sin tocar memoria real:
//! - direccion base minima y fin maximo del rango virtual total,
//! - rango alineado a pagina de 4 KiB y de 16 KiB (paginas grandes de PS5),
//! - mapa de permisos por rango (para aplicar VirtualProtect por zona),
//! - validacion de traslapes ilegales entre segmentos.

use crate::elf64::ProgramHeader;

/// Pagina estandar de Windows (4 KiB).
pub const PAGE_4K: u64 = 0x1000;
/// Pagina grande estilo PS5 (16 KiB).
pub const PAGE_16K: u64 = 0x4000;

/// Error del plano de memoria.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImagePlanError {
    /// No hay ningun `PT_LOAD` del que derivar un plano.
    NoLoadSegments,
    /// Dos `PT_LOAD` se solapan en memoria (ilegal para VirtualAlloc).
    OverlappingSegments { first: usize, second: usize },
}

impl std::fmt::Display for ImagePlanError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ImagePlanError::NoLoadSegments => write!(f, "sin segmentos PT_LOAD"),
            ImagePlanError::OverlappingSegments { first, second } => {
                write!(f, "PT_LOAD {first} y {second} se solapan en memoria")
            }
        }
    }
}
impl std::error::Error for ImagePlanError {}

/// Un rango virtual mapeable derivado de un `PT_LOAD`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VirtualRange {
    /// Indice del `PT_LOAD` en la tabla de program headers.
    pub load_index: usize,
    /// Direccion virtual de inicio.
    pub vaddr_start: u64,
    /// Direccion virtual de fin (exclusivo, usando memsz).
    pub vaddr_end: u64,
    /// Tamano en memoria.
    pub memsz: u64,
    /// Tamano presente en archivo.
    pub filesz: u64,
    /// Permisos ELF crudos (R=4, W=2, X=1).
    pub flags: u32,
}

impl VirtualRange {
    pub fn is_readable(&self) -> bool { self.flags & 4 != 0 }
    pub fn is_writable(&self) -> bool { self.flags & 2 != 0 }
    pub fn is_executable(&self) -> bool { self.flags & 1 != 0 }
}

/// Plano completo de memoria virtual del ejecutable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImagePlan {
    /// Direccion base minima (minimo vaddr de los PT_LOAD).
    pub base_vaddr: u64,
    /// Fin maximo exclusivo del rango total.
    pub end_vaddr: u64,
    /// Tamano total sin alinear (end - base).
    pub total_span_bytes: u64,
    /// Tamano alineado a pagina de 4 KiB.
    pub span_page_4k: u64,
    /// Tamano alineado a pagina de 16 KiB.
    pub span_page_16k: u64,
    /// Rangos individuales en orden de tabla.
    pub ranges: Vec<VirtualRange>,
    /// `true` si ningun par de rangos se solapa (ya validado al construir).
    pub has_no_overlaps: bool,
}

/// Alinea `value` hacia arriba al multiplo de `alignment` (potencia de dos).
fn align_up(value: u64, alignment: u64) -> u64 {
    if alignment == 0 {
        return value;
    }
    value.saturating_add(alignment - 1) & !(alignment - 1)
}

/// Construye el plano de memoria desde los program headers.
/// Devuelve error si no hay `PT_LOAD` o si dos se solapan.
pub fn build_image_plan(phdrs: &[ProgramHeader]) -> Result<ImagePlan, ImagePlanError> {
    let mut ranges: Vec<VirtualRange> = Vec::new();
    for (idx, ph) in phdrs.iter().enumerate() {
        if ph.is_load() {
            ranges.push(VirtualRange {
                load_index: idx,
                vaddr_start: ph.vaddr,
                vaddr_end: ph.vaddr.saturating_add(ph.memsz),
                memsz: ph.memsz,
                filesz: ph.filesz,
                flags: ph.flags,
            });
        }
    }
    if ranges.is_empty() {
        return Err(ImagePlanError::NoLoadSegments);
    }
    // Validacion de traslapes ilegales (comparacion O(n^2), n pequeno).
    for i in 0..ranges.len() {
        for j in (i + 1)..ranges.len() {
            let a = &ranges[i];
            let b = &ranges[j];
            if a.vaddr_start < b.vaddr_end && b.vaddr_start < a.vaddr_end {
                return Err(ImagePlanError::OverlappingSegments {
                    first: a.load_index,
                    second: b.load_index,
                });
            }
        }
    }
    let base_vaddr = ranges.iter().map(|r| r.vaddr_start).min().unwrap_or(0);
    let end_vaddr = ranges.iter().map(|r| r.vaddr_end).max().unwrap_or(0);
    let total_span_bytes = end_vaddr.saturating_sub(base_vaddr);
    Ok(ImagePlan {
        base_vaddr,
        end_vaddr,
        total_span_bytes,
        span_page_4k: align_up(total_span_bytes, PAGE_4K),
        span_page_16k: align_up(total_span_bytes, PAGE_16K),
        ranges,
        has_no_overlaps: true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elf64::{ProgramHeader, PT_LOAD, PT_TLS};

    fn ph(p_type: u32, flags: u32, vaddr: u64, filesz: u64, memsz: u64) -> ProgramHeader {
        ProgramHeader { p_type, flags, offset: 0, vaddr, paddr: vaddr, filesz, memsz, align: 0x4000 }
    }

    #[test]
    fn plano_calcula_base_rango_y_alineaciones() {
        let phdrs = vec![
            ph(PT_LOAD, 5, 0x0, 0x1000, 0x1000),
            ph(PT_TLS, 4, 0x1000, 0x5C, 0x188),
            ph(PT_LOAD, 6, 0x2000, 0x800, 0x1800),
        ];
        let plan = build_image_plan(&phdrs).expect("plano valido");
        assert_eq!(plan.base_vaddr, 0);
        assert_eq!(plan.end_vaddr, 0x3800);
        assert_eq!(plan.total_span_bytes, 0x3800);
        assert_eq!(plan.span_page_4k, 0x4000);
        assert_eq!(plan.span_page_16k, 0x4000);
        assert_eq!(plan.ranges.len(), 2);
        assert!(plan.ranges[0].is_executable());
        assert!(plan.ranges[1].is_writable());
        assert!(plan.has_no_overlaps);
    }

    #[test]
    fn plano_rechaza_traslapes_y_sin_loads() {
        let overlap = vec![ph(PT_LOAD, 5, 0x0, 0x2000, 0x2000), ph(PT_LOAD, 6, 0x1000, 0x1000, 0x1000)];
        assert!(matches!(
            build_image_plan(&overlap),
            Err(ImagePlanError::OverlappingSegments { .. })
        ));
        let none = vec![ph(PT_TLS, 4, 0x0, 0x5C, 0x188)];
        assert_eq!(build_image_plan(&none), Err(ImagePlanError::NoLoadSegments));
    }
}
