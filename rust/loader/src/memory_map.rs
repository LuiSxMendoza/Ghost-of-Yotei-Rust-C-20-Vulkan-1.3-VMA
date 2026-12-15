//! Mapeo virtual en Windows (`VirtualAlloc`/`VirtualProtect`) y relocalizacion
//! de imagenes ELF64/SELF de PS5 (`eboot.bin`).
//!
//! Flujo de Fase 2 (sin saltar nunca a `e_entry`):
//! 1. Calcula el span virtual continuo de los segmentos `PT_LOAD` alineado a
//!    la granularidad de asignacion de Windows (64 KiB = `0x10000`).
//! 2. Reserva y compromete la region con `VirtualAlloc` (`PAGE_READWRITE`).
//! 3. Copia el contenido de cada `PT_LOAD` desde su entrada de datos SELF
//!    (`flags & 0x800`) y garantiza que la region `.bss` (`filesz..memsz`)
//!    quede inicializada a cero.
//! 4. Parchea las entradas `DT_RELA` (`R_X86_64_RELATIVE`, `R_X86_64_64` y
//!    `R_X86_64_GLOB_DAT`) y enlaza cada entrada `DT_JMPREL` (`R_X86_64_JUMP_SLOT`)
//!    a un trampolin HLE seguro consultando `(modulo, nid)`.
//! 5. Aplica permisos finales por segmento con `VirtualProtect`
//!    (`PAGE_EXECUTE_READ`, `PAGE_READONLY`, `PAGE_READWRITE`).
//! 6. Libera automaticamente la region mediante `VirtualFree(..., MEM_RELEASE)`
//!    al soltar [`MappedImage`].

use std::ffi::c_void;
use std::fs;
use std::path::Path;
use std::ptr;

use crate::elf64::{elf_offset_to_file_offset, ProgramHeader};
use crate::sce_dynamic::module_for_symbol;
use crate::self_container::SelfEntry;
use crate::{analyze_image_bytes, AnalyzeError, ImageAnalysis};

/// Granularidad de reserva de memoria virtual en Windows (64 KiB).
pub const WINDOWS_ALLOC_GRANULARITY: u64 = 0x1_0000;

const MEM_COMMIT: u32 = 0x0000_1000;
const MEM_RESERVE: u32 = 0x0000_2000;
const MEM_RELEASE: u32 = 0x0000_8000;

const PAGE_READONLY: u32 = 0x02;
const PAGE_READWRITE: u32 = 0x04;
const PAGE_EXECUTE_READ: u32 = 0x20;
const PAGE_EXECUTE_READWRITE: u32 = 0x40;

const R_X86_64_64: u32 = 1;
const R_X86_64_GLOB_DAT: u32 = 6;
const R_X86_64_JUMP_SLOT: u32 = 7;
const R_X86_64_RELATIVE: u32 = 8;

/// Tipo de simbolo ELF `STT_OBJECT` (datos globales como `__stack_chk_guard`).
const STT_OBJECT: u8 = 1;

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn VirtualAlloc(
        lp_address: *mut c_void,
        dw_size: usize,
        fl_allocation_type: u32,
        fl_protect: u32,
    ) -> *mut c_void;

    fn VirtualProtect(
        lp_address: *mut c_void,
        dw_size: usize,
        fl_new_protect: u32,
        lpfl_old_protect: *mut u32,
    ) -> i32;

    fn VirtualFree(lp_address: *mut c_void, dw_size: usize, dw_free_type: u32) -> i32;
}

/// Trampolin HLE seguro para slots `R_X86_64_JUMP_SLOT` y funciones importadas.
/// Devuelve `0` (`SCE_OK`) si llegara a invocarse antes de instalar el puente JIT/trampolin.
extern "C" fn hle_unimplemented_trampoline() -> u64 {
    0
}

/// Errores tipados del mapeo virtual y relocalizacion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MemoryMapError {
    Analyze(AnalyzeError),
    InvalidSpan,
    VirtualAllocFailed,
    SegmentOutOfBounds { load_index: usize },
    SegmentDataMissing { load_index: usize, offset: u64, filesz: u64 },
    RelocationOutOfBounds { offset: u64, rel_type: u32 },
    UnsupportedRelocation { rel_type: u32, offset: u64 },
    VirtualProtectFailed { load_index: usize, vaddr: u64, size: u64 },
}

impl std::fmt::Display for MemoryMapError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MemoryMapError::Analyze(e) => write!(f, "analisis de imagen fallido: {e}"),
            MemoryMapError::InvalidSpan => write!(f, "span virtual vacio o desbordado"),
            MemoryMapError::VirtualAllocFailed => {
                write!(f, "VirtualAlloc(MEM_RESERVE | MEM_COMMIT) fallo")
            }
            MemoryMapError::SegmentOutOfBounds { load_index } => {
                write!(f, "segmento PT_LOAD[{load_index}] fuera del span reservado")
            }
            MemoryMapError::SegmentDataMissing {
                load_index,
                offset,
                filesz,
            } => write!(
                f,
                "datos SELF ausentes/truncados para PT_LOAD[{load_index}] (offset=0x{offset:x}, filesz=0x{filesz:x})"
            ),
            MemoryMapError::RelocationOutOfBounds { offset, rel_type } => {
                write!(f, "relocalizacion tipo {rel_type} fuera de rango en vaddr 0x{offset:x}")
            }
            MemoryMapError::UnsupportedRelocation { rel_type, offset } => {
                write!(f, "tipo de relocalizacion no soportado: {rel_type} en vaddr 0x{offset:x}")
            }
            MemoryMapError::VirtualProtectFailed {
                load_index,
                vaddr,
                size,
            } => write!(
                f,
                "VirtualProtect fallo en PT_LOAD[{load_index}] (vaddr=0x{vaddr:x}, size=0x{size:x})"
            ),
        }
    }
}

impl std::error::Error for MemoryMapError {}

impl From<AnalyzeError> for MemoryMapError {
    fn from(e: AnalyzeError) -> Self {
        MemoryMapError::Analyze(e)
    }
}

/// Descripcion de un slot `DT_JMPREL` (`R_X86_64_JUMP_SLOT`) de una imagen mapeada.
/// Permite a C++ enlazar el indice de slot al thunk ejecutable del `AbiTrampolinePool`
/// y escribir su direccion en la GOT correspondiente (`got_vaddr`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JmprelSlotInfo {
    /// Indice secuencial dentro de la tabla `DT_JMPREL` (0..N-1).
    pub slot_index: u32,
    /// Direccion virtual de la entrada GOT a parchear (relocalizacion `r_offset`).
    pub got_vaddr: u64,
    /// Modulo importado resuelto via sufijo NID (`export_libs`), si se pudo resolver.
    pub module: String,
    /// NID normalizado de 11 caracteres base64 (`<hash>#X#Y` sin sufijo).
    pub nid: String,
    /// Nombre completo del simbolo/NID tal cual en STRTAB (ej. `bzQExy189ZI#2#x`).
    pub symbol: String,
}

/// Estadisticas del mapeo y relocalizacion de una imagen en memoria virtual.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MemoryMapStats {
    /// Direccion base real devuelta por `VirtualAlloc`.
    pub mapped_base: u64,
    /// Bytes reservados y comprometidos (alineados a 64 KiB).
    pub reserved_bytes: u64,
    /// Numero de segmentos `PT_LOAD` copiados.
    pub pt_load_copied: u32,
    /// Entradas `R_X86_64_RELATIVE` (tipo 8) aplicadas.
    pub rela_relative_applied: u32,
    /// Entradas `R_X86_64_64` (tipo 1) aplicadas.
    pub rela_64_applied: u32,
    /// Entradas `R_X86_64_GLOB_DAT` (tipo 6) aplicadas.
    pub rela_glob_dat_applied: u32,
    /// Entradas `R_X86_64_JUMP_SLOT` (`JMPREL`, tipo 7) enlazadas.
    pub jmprel_bound: u32,
    /// Entradas `JMPREL` cuyo `(modulo, nid)` coincide con el despachador HLE.
    pub jmprel_known_nids: u32,
    /// Segmentos protegidos con `VirtualProtect`.
    pub protected_segments: u32,
}

/// Imagen ELF64/SELF mapeada en memoria virtual Windows con limpieza RAII.
#[derive(Debug)]
pub struct MappedImage {
    base_ptr: *mut u8,
    base_vaddr: u64,
    reserved_bytes: usize,
    /// Bloque estable de datos sinteticos para simbolos `STT_OBJECT` externos
    /// (como `__stack_chk_guard`) referenciados por `R_X86_64_GLOB_DAT` o `R_X86_64_64`.
    #[allow(dead_code)]
    synthetic_globals: Box<[u64; 16]>,
    /// Punto de entrada ELF (`e_entry`).
    entry_point: u64,
    /// Plantilla `PT_TLS` leida de solo lectura en el archivo fuente (`.tdata`).
    tls_init_data: Vec<u8>,
    /// Tamano TLS en memoria (`PT_TLS.memsz`).
    tls_memsz: u64,
    /// Alineacion TLS (`PT_TLS.align`).
    tls_align: u64,
    /// Tabla de slots `JMPREL` en el mismo orden en que se enlazaron (indice = slot_index).
    jmprel_slots: Vec<JmprelSlotInfo>,
    /// Segmentos `PT_LOAD` mapeados (vaddr, memsz, flags) para diagnostico forense.
    load_segments: Vec<LoadSegmentInfo>,
    pub stats: MemoryMapStats,
}

/// Segmento `PT_LOAD` mapeado en memoria virtual.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoadSegmentInfo {
    /// Indice del segmento en la tabla de program headers.
    pub index: u32,
    /// Permisos ELF (R=4, W=2, X=1).
    pub flags: u32,
    /// Direccion virtual del segmento dentro del ELF.
    pub vaddr: u64,
    /// Tamano en memoria (`p_memsz`).
    pub memsz: u64,
    /// Tamano presente en el archivo (`p_filesz`).
    pub filesz: u64,
}

impl MappedImage {
    /// Direccion base asignada por `VirtualAlloc`.
    pub fn base_addr(&self) -> u64 {
        self.base_ptr as usize as u64
    }

    /// Direccion virtual minima del ELF (`base_vaddr`).
    pub fn elf_base_vaddr(&self) -> u64 {
        self.base_vaddr
    }

    /// Bytes totales reservados y comprometidos en Windows.
    pub fn reserved_bytes(&self) -> usize {
        self.reserved_bytes
    }

    /// Punto de entrada ELF (`e_entry`).
    pub fn entry_point(&self) -> u64 {
        self.entry_point
    }

    /// Datos iniciales de `PT_TLS` (`.tdata`) copiados del archivo fuente.
    pub fn tls_init_data(&self) -> &[u8] {
        &self.tls_init_data
    }

    /// Tamano TLS en memoria (`PT_TLS.memsz`).
    pub fn tls_memsz(&self) -> u64 {
        self.tls_memsz
    }

    /// Alineacion TLS (`PT_TLS.align`).
    pub fn tls_align(&self) -> u64 {
        self.tls_align
    }

    /// Tabla de slots `JMPREL` en orden de indice de slot.
    pub fn jmprel_slots(&self) -> &[JmprelSlotInfo] {
        &self.jmprel_slots
    }

    /// Segmentos `PT_LOAD` mapeados (vaddr, memsz, flags) para diagnostico forense.
    pub fn load_segments(&self) -> &[LoadSegmentInfo] {
        &self.load_segments
    }

    /// Direccion virtual absoluta del punto de entrada (`base_addr + e_entry`).
    pub fn entry_point_absolute(&self) -> u64 {
        self.base_addr().wrapping_add(self.entry_point)
    }

    /// Escribe un `u64` en una direccion virtual del ejecutable mapeado.
    /// Cambia temporalmente la pagina a `PAGE_READWRITE` y restaura la proteccion
    /// anterior; necesario para parchear en vivo GOT `JMPREL` tras `VirtualProtect`.
    pub fn write_u64_at_vaddr(&self, vaddr: u64, value: u64) -> bool {
        let Some(rel) = vaddr.checked_sub(self.base_vaddr) else {
            return false;
        };
        let rel = rel as usize;
        if rel.checked_add(8).map_or(true, |end| end > self.reserved_bytes) {
            return false;
        }
        // Safety: el rango esta dentro de la asignacion comprometida por VirtualAlloc.
        unsafe {
            let page = (self.base_ptr as usize + rel) & !0xFFFusize;
            let page_addr = page as *mut c_void;
            let mut old_protect: u32 = 0;
            #[cfg(windows)]
            let ok = VirtualProtect(page_addr, 0x1000, PAGE_READWRITE, &mut old_protect);
            #[cfg(not(windows))]
            let ok = 0i32;
            if ok == 0 {
                return false;
            }
            ptr::write_unaligned(self.base_ptr.add(rel).cast::<u64>(), value);
            let mut restored: u32 = 0;
            #[cfg(windows)]
            let _ = VirtualProtect(page_addr, 0x1000, old_protect, &mut restored);
            true
        }
    }

    /// Lee un `u64` little-endian desde una direccion virtual del ejecutable mapeado.
    pub fn read_u64_at_vaddr(&self, vaddr: u64) -> Option<u64> {
        let rel = vaddr.checked_sub(self.base_vaddr)? as usize;
        if rel.checked_add(8)? > self.reserved_bytes {
            return None;
        }
        // Safety: `rel + 8 <= self.reserved_bytes` dentro de la region comprometida por VirtualAlloc.
        unsafe {
            let ptr = self.base_ptr.add(rel) as *const u64;
            Some(ptr::read_unaligned(ptr))
        }
    }

    /// Lee una porcion de bytes desde una direccion virtual del ejecutable mapeado.
    pub fn read_bytes_at_vaddr(&self, vaddr: u64, len: usize) -> Option<&[u8]> {
        let rel = vaddr.checked_sub(self.base_vaddr)? as usize;
        if rel.checked_add(len)? > self.reserved_bytes {
            return None;
        }
        // Safety: rango validado dentro de la asignacion comprometida.
        unsafe { Some(std::slice::from_raw_parts(self.base_ptr.add(rel), len)) }
    }
}

impl Drop for MappedImage {
    fn drop(&mut self) {
        if !self.base_ptr.is_null() {
            #[cfg(windows)]
            unsafe {
                let _ = VirtualFree(self.base_ptr.cast::<c_void>(), 0, MEM_RELEASE);
            }
            self.base_ptr = ptr::null_mut();
        }
    }
}

fn align_up_u64(value: u64, alignment: u64) -> Option<u64> {
    if alignment == 0 {
        return Some(value);
    }
    value
        .checked_add(alignment - 1)
        .map(|v| v & !(alignment - 1))
}

/// Convierte los flags ELF de un `PT_LOAD` (`R=4, W=2, X=1`) a proteccion Win32.
/// Para segmentos SCE auxiliares con `flags == 0` (como `PT_LOAD[8]` de metadatos
/// dinamicos), se usa `PAGE_READONLY` para conservar lectura diagnostica.
fn elf_flags_to_win32_protect(flags: u32) -> u32 {
    let r = (flags & 4) != 0;
    let w = (flags & 2) != 0;
    let x = (flags & 1) != 0;
    match (r, w, x) {
        (_, true, true) => PAGE_EXECUTE_READWRITE,
        (_, false, true) => PAGE_EXECUTE_READ,
        (_, true, false) => PAGE_READWRITE,
        (true, false, false) => PAGE_READONLY,
        (false, false, false) => PAGE_READONLY,
    }
}

/// Localiza los bytes fuente de un segmento `PT_LOAD` dentro del archivo SELF o ELF plano.
fn slice_segment_bytes<'a>(
    bytes: &'a [u8],
    analysis: &ImageAnalysis,
    self_entries: &[SelfEntry],
    load: &ProgramHeader,
) -> Option<&'a [u8]> {
    if load.filesz == 0 {
        return Some(&[]);
    }
    let file_off = elf_offset_to_file_offset(&analysis.elf, self_entries, load.offset, load.filesz)?;
    let end = file_off.checked_add(load.filesz as usize)?;
    bytes.get(file_off..end)
}

/// Mapea en memoria virtual Windows una imagen SELF/ELF64 desde ruta en disco
/// (solo lectura sobre el archivo fuente) y aplica sus relocalizaciones.
pub fn map_and_relocate_image_path<F>(
    path: &Path,
    is_known_nid: F,
) -> Result<MappedImage, MemoryMapError>
where
    F: FnMut(&str, &str) -> bool,
{
    let bytes = fs::read(path).map_err(|e| AnalyzeError::Io(format!("{}: {e}", path.display())))?;
    map_and_relocate_image_bytes(&bytes, is_known_nid)
}

/// Mapea en memoria virtual Windows una imagen SELF/ELF64 desde un buffer en memoria,
/// aplica `DT_RELA` + `DT_JMPREL` y establece los permisos finales con `VirtualProtect`.
pub fn map_and_relocate_image_bytes<F>(
    bytes: &[u8],
    mut is_known_nid: F,
) -> Result<MappedImage, MemoryMapError>
where
    F: FnMut(&str, &str) -> bool,
{
    let analysis = analyze_image_bytes(bytes)?;
    if analysis.plan.total_span_bytes == 0 {
        return Err(MemoryMapError::InvalidSpan);
    }

    let reserved_u64 = align_up_u64(analysis.plan.total_span_bytes, WINDOWS_ALLOC_GRANULARITY)
        .ok_or(MemoryMapError::InvalidSpan)?;
    let reserved_bytes = usize::try_from(reserved_u64).map_err(|_| MemoryMapError::InvalidSpan)?;

    #[cfg(windows)]
    let base_ptr = unsafe {
        VirtualAlloc(
            ptr::null_mut(),
            reserved_bytes,
            MEM_COMMIT | MEM_RESERVE,
            PAGE_READWRITE,
        )
        .cast::<u8>()
    };

    #[cfg(not(windows))]
    let base_ptr: *mut u8 = ptr::null_mut();

    if base_ptr.is_null() {
        return Err(MemoryMapError::VirtualAllocFailed);
    }

    let mut synthetic_globals = Box::new([0u64; 16]);
    // Canary de stack inicial no nulo para simbolos `__stack_chk_guard` (`f7uOxY9mM1U`).
    synthetic_globals[0] = 0x594F_5445_495F_474F;
    let synthetic_global_addr = synthetic_globals.as_ptr() as usize as u64;

    let mut mapped = MappedImage {
        base_ptr,
        base_vaddr: analysis.plan.base_vaddr,
        reserved_bytes,
        synthetic_globals,
        entry_point: analysis.elf.entry,
        tls_init_data: Vec::new(),
        tls_memsz: 0,
        tls_align: 0,
        jmprel_slots: Vec::new(),
        load_segments: Vec::new(),
        stats: MemoryMapStats {
            mapped_base: base_ptr as usize as u64,
            reserved_bytes: reserved_u64,
            ..MemoryMapStats::default()
        },
    };

    let self_entries: &[SelfEntry] = analysis
        .self_header
        .as_ref()
        .map(|h| h.entries.as_slice())
        .unwrap_or(&[]);

    // Leer la plantilla PT_TLS (.tdata) en solo lectura desde el buffer fuente para
    // inicializar el TlsContext de PS5 (Variante II) sin tocar el archivo del juego.
    if let Some(tls_ph) = analysis.elf.tls() {
        mapped.tls_memsz = tls_ph.memsz;
        mapped.tls_align = tls_ph.align;
        if tls_ph.filesz > 0 {
            if let Some(src) = slice_segment_bytes(bytes, &analysis, self_entries, tls_ph) {
                mapped.tls_init_data = src.to_vec();
            }
        }
    }

    // 1) Copiar cada segmento PT_LOAD y dejar a cero la cola BSS (`filesz..memsz`).
    for (idx, ph) in analysis.elf.phdrs.iter().enumerate() {
        if !ph.is_load() {
            continue;
        }
        let rel_start = ph
            .vaddr
            .checked_sub(mapped.base_vaddr)
            .ok_or(MemoryMapError::SegmentOutOfBounds { load_index: idx })?;
        let rel_end = rel_start
            .checked_add(ph.memsz)
            .ok_or(MemoryMapError::SegmentOutOfBounds { load_index: idx })?;
        if (rel_end as usize) > mapped.reserved_bytes || ph.filesz > ph.memsz {
            return Err(MemoryMapError::SegmentOutOfBounds { load_index: idx });
        }

        let src = slice_segment_bytes(bytes, &analysis, self_entries, ph).ok_or(
            MemoryMapError::SegmentDataMissing {
                load_index: idx,
                offset: ph.offset,
                filesz: ph.filesz,
            },
        )?;

        // Safety: `rel_start + ph.memsz <= mapped.reserved_bytes` dentro de VirtualAlloc.
        unsafe {
            let dst = mapped.base_ptr.add(rel_start as usize);
            if !src.is_empty() {
                ptr::copy_nonoverlapping(src.as_ptr(), dst, src.len());
            }
            let bss_len = (ph.memsz - ph.filesz) as usize;
            if bss_len > 0 {
                ptr::write_bytes(dst.add(src.len()), 0, bss_len);
            }
        }
        mapped.stats.pt_load_copied += 1;
    }

    let mapped_base = mapped.base_addr();
    let trampoline_addr = hle_unimplemented_trampoline as *const () as usize as u64;

    // Helper local para escribir un u64 en `vaddr` verificando limites del span.
    let write_u64 = |vaddr: u64, rel_type: u32, value: u64| -> Result<(), MemoryMapError> {
        let rel = vaddr
            .checked_sub(mapped.base_vaddr)
            .ok_or(MemoryMapError::RelocationOutOfBounds { offset: vaddr, rel_type })? as usize;
        if rel.checked_add(8).map_or(true, |end| end > mapped.reserved_bytes) {
            return Err(MemoryMapError::RelocationOutOfBounds { offset: vaddr, rel_type });
        }
        // Safety: `rel + 8 <= mapped.reserved_bytes` y todas las paginas siguen PAGE_READWRITE.
        unsafe {
            ptr::write_unaligned(mapped.base_ptr.add(rel).cast::<u64>(), value);
        }
        Ok(())
    };

    // 2) Aplicar relocalizaciones de datos `DT_RELA`.
    for rela in &analysis.dynamic.rela {
        match rela.rel_type {
            R_X86_64_RELATIVE => {
                let patched = mapped_base.wrapping_add_signed(rela.addend);
                write_u64(rela.offset, rela.rel_type, patched)?;
                mapped.stats.rela_relative_applied += 1;
            }
            R_X86_64_64 => {
                let sym = analysis.dynamic.symbols.get(rela.sym_index as usize);
                let target_base = match sym {
                    Some(s) if s.is_defined() => mapped_base.wrapping_add(s.value),
                    Some(s) if (s.info & 0x0F) == STT_OBJECT => synthetic_global_addr,
                    _ => trampoline_addr,
                };
                let patched = target_base.wrapping_add_signed(rela.addend);
                write_u64(rela.offset, rela.rel_type, patched)?;
                mapped.stats.rela_64_applied += 1;
            }
            R_X86_64_GLOB_DAT => {
                let sym = analysis.dynamic.symbols.get(rela.sym_index as usize);
                let target_base = match sym {
                    Some(s) if s.is_defined() => mapped_base.wrapping_add(s.value),
                    Some(s) if (s.info & 0x0F) == STT_OBJECT => synthetic_global_addr,
                    _ => trampoline_addr,
                };
                let patched = target_base.wrapping_add_signed(rela.addend);
                write_u64(rela.offset, rela.rel_type, patched)?;
                mapped.stats.rela_glob_dat_applied += 1;
            }
            other => {
                return Err(MemoryMapError::UnsupportedRelocation {
                    rel_type: other,
                    offset: rela.offset,
                });
            }
        }
    }

    // 3) Enlazar tabla PLT `DT_JMPREL` (`R_X86_64_JUMP_SLOT`) al trampolin HLE.
    //    Ademas registramos cada slot (indice, GOT vaddr, modulo, NID, simbolo) para
    //    que C++ pueda parchear la GOT con el thunk ejecutable del AbiTrampolinePool.
    let mut jmprel_slots = Vec::with_capacity(analysis.dynamic.jmprel.len());
    for (slot_index, jmp) in analysis.dynamic.jmprel.iter().enumerate() {
        if jmp.rel_type != R_X86_64_JUMP_SLOT {
            return Err(MemoryMapError::UnsupportedRelocation {
                rel_type: jmp.rel_type,
                offset: jmp.offset,
            });
        }
        let mut module_name = String::new();
        let mut nid = String::new();
        let mut symbol = String::new();
        if let Some(sym) = analysis.dynamic.symbols.get(jmp.sym_index as usize) {
            nid = sym.nid_hash().to_owned();
            symbol = sym.name.clone();
            if let Some(m) = module_for_symbol(&analysis.dynamic, sym) {
                if is_known_nid(&m, sym.nid_hash()) {
                    mapped.stats.jmprel_known_nids += 1;
                }
                module_name = m;
            }
        }
        jmprel_slots.push(JmprelSlotInfo {
            slot_index: slot_index as u32,
            got_vaddr: jmp.offset,
            module: module_name,
            nid,
            symbol,
        });
        let patched = trampoline_addr.wrapping_add_signed(jmp.addend);
        write_u64(jmp.offset, jmp.rel_type, patched)?;
        mapped.stats.jmprel_bound += 1;
    }
    mapped.jmprel_slots = jmprel_slots;

    // 4) Aplicar permisos reales por pagina combinando la union de flags de
    //    todos los `PT_LOAD` que comparten pagina. Windows aplica proteccion a
    //    granularidad de pagina: si dos segmentos comparten pagina (p.ej.
    //    PT_LOAD[7] RW y PT_LOAD[8] metadatos con flags 0 en 0x6fc8000), el
    //    ultimo `VirtualProtect` degradaba la pagina y rompia al primero.
    const PAGE_SIZE: u64 = 0x1000;
    let page_count = ((mapped.reserved_bytes as u64) / PAGE_SIZE) as usize;
    let mut page_flags: Vec<Option<u32>> = vec![None; page_count];
    for ph in analysis.elf.phdrs.iter() {
        if !ph.is_load() || ph.memsz == 0 {
            continue;
        }
        let rel_start = ph.vaddr - mapped.base_vaddr;
        let rel_end = rel_start + ph.memsz;
        let first_page = (rel_start / PAGE_SIZE) as usize;
        let last_page = (((rel_end + PAGE_SIZE - 1) / PAGE_SIZE) as usize).min(page_count);
        for slot in page_flags
            .iter_mut()
            .take(last_page)
            .skip(first_page)
        {
            *slot = Some(match *slot {
                Some(existing) => existing | ph.flags,
                None => ph.flags,
            });
        }
    }
    let mut idx_page = 0usize;
    while idx_page < page_count {
        let Some(flags) = page_flags[idx_page] else {
            idx_page += 1;
            continue;
        };
        let mut run_end = idx_page + 1;
        while run_end < page_count && page_flags[run_end] == Some(flags) {
            run_end += 1;
        }
        let protect = elf_flags_to_win32_protect(flags);
        #[cfg(windows)]
        unsafe {
            let mut old_protect: u32 = 0;
            let ok = VirtualProtect(
                mapped
                    .base_ptr
                    .add(idx_page * PAGE_SIZE as usize)
                    .cast::<c_void>(),
                (run_end - idx_page) * PAGE_SIZE as usize,
                protect,
                &mut old_protect,
            );
            if ok == 0 {
                return Err(MemoryMapError::VirtualProtectFailed {
                    load_index: idx_page,
                    vaddr: mapped.base_vaddr + idx_page as u64 * PAGE_SIZE,
                    size: (run_end - idx_page) as u64 * PAGE_SIZE,
                });
            }
        }
        idx_page = run_end;
    }
    for (idx, ph) in analysis.elf.phdrs.iter().enumerate() {
        if !ph.is_load() || ph.memsz == 0 {
            continue;
        }
        mapped.stats.protected_segments += 1;
        mapped.load_segments.push(LoadSegmentInfo {
            index: idx as u32,
            flags: ph.flags,
            vaddr: ph.vaddr,
            memsz: ph.memsz,
            filesz: ph.filesz,
        });
    }

    Ok(mapped)
}

/// Diagnostico LLE de un modulo PS5 (PRX/SPRX o `eboot.bin`) en solo lectura:
/// cuenta relocalizaciones por tipo, `PT_TLS`, simbolos definidos/indefinidos y
/// cobertura de imports frente a las tablas HLE (`conocido` vs `implementado`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LleModuleDiagnostic {
    /// `true` si la imagen venia envuelta en contenedor SELF.
    pub is_self: bool,
    /// Numero de segmentos `PT_LOAD`.
    pub pt_load_count: u32,
    /// Punto de entrada ELF (`e_entry`; 0 en bibliotecas PRX).
    pub entry_point: u64,
    /// `PT_TLS.filesz` (`.tdata` presente en archivo).
    pub tls_filesz: u64,
    /// `PT_TLS.memsz` (`.tdata + .tbss`).
    pub tls_memsz: u64,
    /// `PT_TLS.align`.
    pub tls_align: u64,
    /// Total de entradas `DT_RELA`.
    pub rela_count: u32,
    /// Entradas `R_X86_64_RELATIVE` (tipo 8).
    pub rela_relative: u32,
    /// Entradas `R_X86_64_64` (tipo 1).
    pub rela_64: u32,
    /// Entradas `R_X86_64_GLOB_DAT` (tipo 6).
    pub rela_glob_dat: u32,
    /// Entradas `R_X86_64_DTPMOD64` (tipo 16, relocalizacion TLS dinamica).
    pub rela_tls_dtpmod: u32,
    /// Entradas `DT_RELA` de otro tipo no soportado.
    pub rela_other: u32,
    /// Entradas `DT_JMPREL` (`R_X86_64_JUMP_SLOT`).
    pub jmprel_count: u32,
    /// Simbolos definidos (exports del modulo).
    pub defined_symbols: u32,
    /// Simbolos indefinidos (imports reales).
    pub undefined_symbols: u32,
    /// Librerias importadas (`DT_SCE_IMPORT_LIB`).
    pub import_libs: u32,
    /// Librerias exportadas (`DT_SCE_EXPORT_LIB`).
    pub export_libs: u32,
    /// Imports cuyo `(modulo, nid)` existe en la tabla HLE.
    pub imports_known_nids: u32,
    /// Imports cuyo `(modulo, nid)` tiene handler HLE especifico (`implemented`).
    pub imports_implemented_nids: u32,
    /// Imports cuyo `(modulo, nid)` no existe en la tabla HLE.
    pub imports_missing_nids: u32,
}

/// Analiza un modulo PS5 en solo lectura y devuelve su diagnostico LLE frente a
/// los predicados HLE `is_known_nid(module, nid)` e `is_implemented_nid(module, nid)`.
pub fn diagnose_lle_module_path<F, G>(
    path: &Path,
    mut is_known_nid: F,
    mut is_implemented_nid: G,
) -> Result<LleModuleDiagnostic, AnalyzeError>
where
    F: FnMut(&str, &str) -> bool,
    G: FnMut(&str, &str) -> bool,
{
    let bytes = fs::read(path).map_err(|e| AnalyzeError::Io(format!("{}: {e}", path.display())))?;
    let analysis = analyze_image_bytes(&bytes)?;

    let mut diag = LleModuleDiagnostic {
        is_self: analysis.is_self,
        pt_load_count: analysis.plan.ranges.len() as u32,
        entry_point: analysis.elf.entry,
        tls_filesz: analysis.elf.tls().map(|t| t.filesz).unwrap_or(0),
        tls_memsz: analysis.elf.tls().map(|t| t.memsz).unwrap_or(0),
        tls_align: analysis.elf.tls().map(|t| t.align).unwrap_or(0),
        rela_count: analysis.dynamic.rela.len() as u32,
        jmprel_count: analysis.dynamic.jmprel.len() as u32,
        import_libs: analysis.dynamic.import_libs.len() as u32,
        export_libs: analysis.dynamic.export_libs.len() as u32,
        ..LleModuleDiagnostic::default()
    };

    for rela in &analysis.dynamic.rela {
        match rela.rel_type {
            R_X86_64_RELATIVE => diag.rela_relative += 1,
            R_X86_64_64 => diag.rela_64 += 1,
            R_X86_64_GLOB_DAT => diag.rela_glob_dat += 1,
            16 => diag.rela_tls_dtpmod += 1, // R_X86_64_DTPMOD64
            _ => diag.rela_other += 1,
        }
    }

    for sym in &analysis.dynamic.symbols {
        if sym.is_defined() {
            diag.defined_symbols += 1;
        } else if sym.is_undefined() {
            diag.undefined_symbols += 1;
            let module = module_for_symbol(&analysis.dynamic, sym).unwrap_or_default();
            let nid = sym.nid_hash();
            if is_known_nid(&module, nid) {
                diag.imports_known_nids += 1;
                if is_implemented_nid(&module, nid) {
                    diag.imports_implemented_nids += 1;
                }
            } else {
                diag.imports_missing_nids += 1;
            }
        }
    }

    Ok(diag)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elf64::{EM_X86_64, ET_SCE_EXEC, PT_DYNAMIC, PT_LOAD};
    use crate::sce_dynamic::{DT_SCE_EXPORT_LIB, DT_SCE_IMPORT_LIB};

    fn build_synthetic_relocatable_elf() -> Vec<u8> {
        // ELF64 sintetico con 2 PT_LOAD:
        // - PT_LOAD[0] (R+X, vaddr 0x0, filesz=0x400, memsz=0x400)
        // - PT_LOAD[1] (R+W, vaddr 0x1000, filesz=0x400, memsz=0x800 -> 0x400 BSS)
        let mut buf = vec![0u8; 0x2000];
        buf[0..4].copy_from_slice(b"\x7FELF");
        buf[4] = 2; // 64-bit
        buf[5] = 1; // LE
        buf[16..18].copy_from_slice(&ET_SCE_EXEC.to_le_bytes());
        buf[18..20].copy_from_slice(&EM_X86_64.to_le_bytes());
        buf[24..32].copy_from_slice(&0x100u64.to_le_bytes()); // e_entry
        buf[32..40].copy_from_slice(&64u64.to_le_bytes()); // e_phoff
        buf[52..54].copy_from_slice(&64u16.to_le_bytes()); // e_ehsize
        buf[54..56].copy_from_slice(&56u16.to_le_bytes()); // e_phentsize
        buf[56..58].copy_from_slice(&3u16.to_le_bytes()); // e_phnum

        let write_phdr = |b: &mut [u8], idx: usize, p_type: u32, flags: u32, off: u64, va: u64, fsz: u64, msz: u64| {
            let o = 64 + idx * 56;
            b[o..o + 4].copy_from_slice(&p_type.to_le_bytes());
            b[o + 4..o + 8].copy_from_slice(&flags.to_le_bytes());
            b[o + 8..o + 16].copy_from_slice(&off.to_le_bytes());
            b[o + 16..o + 24].copy_from_slice(&va.to_le_bytes());
            b[o + 24..o + 32].copy_from_slice(&va.to_le_bytes());
            b[o + 32..o + 40].copy_from_slice(&fsz.to_le_bytes());
            b[o + 40..o + 48].copy_from_slice(&msz.to_le_bytes());
            b[o + 48..o + 56].copy_from_slice(&0x1000u64.to_le_bytes());
        };

        // Segmento 0: codigo en vaddr 0x0, file offset 0x0
        write_phdr(&mut buf, 0, PT_LOAD, 5, 0x0, 0x0, 0x400, 0x400);
        // Segmento 1: datos + BSS en vaddr 0x1000, file offset 0x1000
        write_phdr(&mut buf, 1, PT_LOAD, 6, 0x1000, 0x1000, 0x400, 0x800);
        // PT_DYNAMIC dentro del segmento 1 (vaddr 0x1020, size 0x100)
        write_phdr(&mut buf, 2, PT_DYNAMIC, 6, 0x1020, 0x1020, 0x100, 0x100);

        // Codigo dummy en 0x100
        buf[0x100..0x104].copy_from_slice(&[0x90, 0x90, 0x90, 0xC3]);

        // STRTAB en vaddr 0x1120 (file 0x1120)
        let strtab_off = 0x1120usize;
        buf[strtab_off] = 0;
        let mod_off = 1usize;
        buf[strtab_off + mod_off..strtab_off + mod_off + 11].copy_from_slice(b"libkernel\0\0");
        let nid_off = 12usize;
        buf[strtab_off + nid_off..strtab_off + nid_off + 16].copy_from_slice(b"pO96TwzOm5E#A#B\0");

        // HASH en vaddr 0x1160: nbucket=1, nchain=2
        let hash_off = 0x1160usize;
        buf[hash_off..hash_off + 4].copy_from_slice(&1u32.to_le_bytes());
        buf[hash_off + 4..hash_off + 8].copy_from_slice(&2u32.to_le_bytes());

        // SYMTAB en vaddr 0x1180: sym[0] null, sym[1] import NID
        let sym_off = 0x1180usize;
        let s1 = sym_off + 24;
        buf[s1..s1 + 4].copy_from_slice(&(nid_off as u32).to_le_bytes());
        buf[s1 + 4] = 0x12; // STB_GLOBAL | STT_FUNC

        // RELA en vaddr 0x11C0: 1 entrada R_X86_64_RELATIVE apuntando a vaddr 0x1000 con addend 0x100
        let rela_off = 0x11C0usize;
        buf[rela_off..rela_off + 8].copy_from_slice(&0x1000u64.to_le_bytes());
        buf[rela_off + 8..rela_off + 16].copy_from_slice(&(R_X86_64_RELATIVE as u64).to_le_bytes());
        buf[rela_off + 16..rela_off + 24].copy_from_slice(&0x100i64.to_le_bytes());

        // JMPREL en vaddr 0x11E0: 1 entrada R_X86_64_JUMP_SLOT para sym[1] en vaddr 0x1008
        let jmprel_off = 0x11E0usize;
        buf[jmprel_off..jmprel_off + 8].copy_from_slice(&0x1008u64.to_le_bytes());
        buf[jmprel_off + 8..jmprel_off + 16]
            .copy_from_slice(&((1u64 << 32) | (R_X86_64_JUMP_SLOT as u64)).to_le_bytes());
        buf[jmprel_off + 16..jmprel_off + 24].copy_from_slice(&0i64.to_le_bytes());

        // PT_DYNAMIC en 0x1020
        let mut d = 0x1020usize;
        let mut push_dyn = |tag: u64, val: u64| {
            buf[d..d + 8].copy_from_slice(&tag.to_le_bytes());
            buf[d + 8..d + 16].copy_from_slice(&val.to_le_bytes());
            d += 16;
        };
        push_dyn(5, 0x1120); // DT_STRTAB
        push_dyn(0x0A, 0x40); // DT_STRSZ
        push_dyn(4, 0x1160); // DT_HASH
        push_dyn(6, 0x1180); // DT_SYMTAB
        push_dyn(7, 0x11C0); // DT_RELA
        push_dyn(8, 24); // DT_RELASZ
        push_dyn(0x17, 0x11E0); // DT_JMPREL
        push_dyn(2, 24); // DT_PLTRELSZ
        push_dyn(DT_SCE_IMPORT_LIB, mod_off as u64);
        push_dyn(DT_SCE_EXPORT_LIB, mod_off as u64);
        push_dyn(0, 0);

        buf
    }

    #[test]
    fn mapea_y_relocaliza_elf_sintetico_en_memoria_virtual() {
        let elf_bytes = build_synthetic_relocatable_elf();
        let mapped = map_and_relocate_image_bytes(&elf_bytes, |m, nid| {
            m == "libkernel" && nid == "pO96TwzOm5E"
        })
        .expect("mapeo sintetico exitoso");

        assert_eq!(mapped.stats.pt_load_copied, 2);
        assert_eq!(mapped.stats.rela_relative_applied, 1);
        assert_eq!(mapped.stats.jmprel_bound, 1);
        assert_eq!(mapped.stats.jmprel_known_nids, 1);
        assert_eq!(mapped.stats.protected_segments, 2);
        assert_eq!(mapped.reserved_bytes(), WINDOWS_ALLOC_GRANULARITY as usize);

        // Verifica que R_X86_64_RELATIVE haya escrito `mapped_base + 0x100` en 0x1000.
        let patched_rel = mapped.read_u64_at_vaddr(0x1000).expect("lectura 0x1000");
        assert_eq!(patched_rel, mapped.base_addr() + 0x100);

        // Verifica que JMPREL haya enlazado el slot 0x1008 al trampolin HLE.
        let patched_jmp = mapped.read_u64_at_vaddr(0x1008).expect("lectura 0x1008");
        assert_eq!(patched_jmp, hle_unimplemented_trampoline as *const () as usize as u64);

        // Verifica que la cola BSS (0x1400..0x1800) este a cero.
        let bss = mapped.read_bytes_at_vaddr(0x1400, 32).expect("lectura BSS");
        assert!(bss.iter().all(|&b| b == 0));

        // Verifica la tabla de slots JMPREL y el parcheo en vivo de la GOT.
        let slots = mapped.jmprel_slots();
        assert_eq!(slots.len(), 1);
        assert_eq!(slots[0].slot_index, 0);
        assert_eq!(slots[0].got_vaddr, 0x1008);
        assert_eq!(slots[0].module, "libkernel");
        assert_eq!(slots[0].nid, "pO96TwzOm5E");
        assert_eq!(slots[0].symbol, "pO96TwzOm5E#A#B");
        assert!(mapped.write_u64_at_vaddr(0x1008, 0x1234_5678_9ABC_DEF0));
        assert_eq!(mapped.read_u64_at_vaddr(0x1008), Some(0x1234_5678_9ABC_DEF0));
    }

    #[test]
    fn diagnostico_lle_libc_prx_real() {
        let libc = Path::new(r"H:\PC Ports Rooms\PS5\Ghost of Yotei\Data\sce_module\libc.prx");
        if !libc.exists() {
            return;
        }
        let diag = diagnose_lle_module_path(libc, |_, _| true, |_, _| false)
            .expect("diagnostico LLE de libc.prx");
        assert_eq!(diag.pt_load_count, 5);
        assert_eq!(diag.entry_point, 0);
        assert_eq!(diag.tls_filesz, 384);
        assert_eq!(diag.tls_memsz, 1128);
        assert_eq!(diag.tls_align, 16);
        assert_eq!(diag.rela_relative, 2882);
        assert_eq!(diag.rela_64, 0);
        assert_eq!(diag.rela_glob_dat, 3);
        assert_eq!(diag.rela_tls_dtpmod, 3);
        assert_eq!(diag.rela_other, 0);
        assert_eq!(diag.import_libs, 3);
        assert_eq!(diag.export_libs, 3);
        assert_eq!(diag.undefined_symbols, 116);
        assert_eq!(diag.imports_known_nids, 116);
        assert_eq!(diag.imports_implemented_nids, 0);
        assert_eq!(diag.imports_missing_nids, 0);
    }

    #[test]
    fn integracion_condicional_mapeo_eboot_real() {
        let eboot = Path::new(r"H:\PC Ports Rooms\PS5\Ghost of Yotei\Data\eboot.bin");
        if !eboot.exists() {
            return;
        }
        let mapped = map_and_relocate_image_path(eboot, |_, _| true)
            .expect("mapeo virtual real de eboot.bin");
        assert_eq!(mapped.stats.pt_load_copied, 5);
        assert_eq!(mapped.stats.rela_relative_applied, 209_666);
        assert_eq!(mapped.stats.rela_64_applied, 121);
        assert_eq!(mapped.stats.rela_glob_dat_applied, 3);
        assert_eq!(mapped.stats.jmprel_bound, 715);
        assert_eq!(mapped.stats.protected_segments, 5);
        assert_eq!(mapped.reserved_bytes(), 0x74B_0000);
    }
}
