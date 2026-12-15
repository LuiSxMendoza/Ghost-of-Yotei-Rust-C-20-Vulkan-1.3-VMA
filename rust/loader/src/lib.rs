//! `yotei-loader`: sondeo seguro y parseo de solo lectura de imagenes PS5.
//!
//! Fase 1: ademas del sondeo de la raiz (`probe_game_root`, conservado),
//! este crate parsea por completo en memoria (sin escribir nunca sobre el
//! juego) el contenedor SELF, el ELF64 embebido, `PT_SCE_PROC_PARAM`,
//! `PT_DYNAMIC` SCE con simbolos/NIDs, RELA y JMPREL.
//!
//! Submodulos (uno por capa del formato):
//! - `self_container`: cabecera SELF y tabla de entradas (solo inspeccion).
//! - `elf64`: cabecera ELF64, program headers y `PT_SCE_PROC_PARAM`.
//! - `sce_dynamic`: `PT_DYNAMIC` SCE, modulos, librerias y simbolos NID.
//! - `image_plan`: plano de memoria virtual desde los `PT_LOAD`.
//! - `memory_map`: mapeo virtual real en Windows (VirtualAlloc/VirtualProtect),
//!   copia de segmentos SELF, relocalizacion RELA/JMPREL y enlace HLE por NID.

pub mod elf64;
pub mod image_plan;
pub mod memory_map;
pub mod sce_dynamic;
pub mod self_container;

use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

use elf64::{Elf64Header, SceProcParam};
use sce_dynamic::DynamicInfo;
use self_container::SelfHeader;

/// Formato detectado por los primeros 4 bytes de una imagen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageFormat {
    /// `\x7FELF` (ELF64 little-endian sin cifrar).
    Elf64,
    /// `0x4F 0x15 0x3D 0x1D` (contenedor SELF de PS4/PS5 antiguo).
    SelfPs4,
    /// `0x54 0x14 0xF5 0xEE` (contenedor SELF de PS5).
    SelfPs5,
    /// Cualquier otra firma.
    Unknown,
}

impl ImageFormat {
    pub fn as_str(&self) -> &'static str {
        match self {
            ImageFormat::Elf64 => "ELF64",
            ImageFormat::SelfPs4 => "SELF(0x4F153D1D)",
            ImageFormat::SelfPs5 => "SELF(0x5414F5EE)",
            ImageFormat::Unknown => "UNKNOWN",
        }
    }
}

/// Metadatos de una imagen (eboot.bin, .prx, .sprx) leidos en solo lectura.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedImageInfo {
    /// Ruta absoluta del archivo.
    pub path: PathBuf,
    /// Ruta relativa a la raiz de datos (separador `/`).
    pub relative_path: String,
    /// Tamano en bytes.
    pub size_bytes: u64,
    /// Formato detectado por magic bytes.
    pub format: ImageFormat,
}

/// Resumen del arbol de datos del juego obtenido por `probe_game_root`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameRootSummary {
    /// Raiz sondeada.
    pub root: PathBuf,
    /// `true` si la ruta existe y es un directorio legible.
    pub root_exists: bool,
    /// `eboot.bin` localizado en la raiz o en subcarpetas directas.
    pub eboot: Option<LoadedImageInfo>,
    /// Tamano de `eboot.bin` (0 si no se encontro).
    pub eboot_size_bytes: u64,
    /// Modulos `.prx` / `.sprx` encontrados (raiz + subcarpetas directas).
    pub prx_modules: Vec<LoadedImageInfo>,
    /// Numero de modulos `.prx` / `.sprx`.
    pub prx_count: u32,
}

fn detect_format(magic: &[u8]) -> ImageFormat {
    if magic.len() < 4 {
        return ImageFormat::Unknown;
    }
    match [magic[0], magic[1], magic[2], magic[3]] {
        [0x7F, b'E', b'L', b'F'] => ImageFormat::Elf64,
        [0x4F, 0x15, 0x3D, 0x1D] => ImageFormat::SelfPs4,
        [0x54, 0x14, 0xF5, 0xEE] => ImageFormat::SelfPs5,
        _ => ImageFormat::Unknown,
    }
}

fn relative_string(path: &Path, root: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

fn inspect_image(path: &Path, root: &Path) -> Result<LoadedImageInfo, String> {
    let meta = fs::metadata(path).map_err(|e| format!("metadata {}: {e}", path.display()))?;
    if !meta.is_file() {
        return Err(format!("no es un archivo regular: {}", path.display()));
    }
    let file = File::open(path).map_err(|e| format!("open {}: {e}", path.display()))?;
    let mut magic = Vec::with_capacity(4);
    file.take(4)
        .read_to_end(&mut magic)
        .map_err(|e| format!("read {}: {e}", path.display()))?;
    Ok(LoadedImageInfo {
        path: path.to_path_buf(),
        relative_path: relative_string(path, root),
        size_bytes: meta.len(),
        format: detect_format(&magic),
    })
}

fn is_module_extension(path: &Path) -> bool {
    match path.extension().and_then(|e| e.to_str()) {
        Some(ext) => ext.eq_ignore_ascii_case("prx") || ext.eq_ignore_ascii_case("sprx"),
        None => false,
    }
}

fn is_eboot_name(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .map(|n| n.eq_ignore_ascii_case("eboot.bin"))
        .unwrap_or(false)
}

/// Sondea `path` en modo estrictamente de solo lectura:
/// verifica que exista, busca `eboot.bin` en raiz/subcarpetas directas y
/// cuenta modulos `.prx`/`.sprx` sin seguir symlinks ni descender a 2º nivel.
pub fn probe_game_root(path: &Path) -> Result<GameRootSummary, String> {
    let mut summary = GameRootSummary {
        root: path.to_path_buf(),
        root_exists: false,
        eboot: None,
        eboot_size_bytes: 0,
        prx_modules: Vec::new(),
        prx_count: 0,
    };

    let root_meta = match fs::metadata(path) {
        Ok(meta) => meta,
        Err(_) => return Ok(summary),
    };
    if !root_meta.is_dir() {
        return Ok(summary);
    }

    let root_entries = fs::read_dir(path)
        .map_err(|e| format!("read_dir {}: {e}", path.display()))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("read_dir {}: {e}", path.display()))?;
    summary.root_exists = true;

    let mut direct_subdirs: Vec<PathBuf> = Vec::new();
    let mut candidates: Vec<PathBuf> = Vec::new();

    for entry in &root_entries {
        let entry_path = entry.path();
        let ft = match entry.file_type() {
            Ok(ft) => ft,
            Err(_) => continue,
        };
        if ft.is_dir() {
            direct_subdirs.push(entry_path.clone());
        } else if ft.is_file() {
            candidates.push(entry_path);
        }
    }

    for dir in &direct_subdirs {
        let Ok(iter) = fs::read_dir(dir) else { continue };
        for entry in iter.flatten() {
            let Ok(ft) = entry.file_type() else { continue };
            if ft.is_file() {
                candidates.push(entry.path());
            }
        }
    }

    candidates.sort();

    let mut eboot_candidates: Vec<PathBuf> = Vec::new();
    for candidate in candidates {
        if is_eboot_name(&candidate) {
            eboot_candidates.push(candidate.clone());
        }
        if is_module_extension(&candidate) {
            if let Ok(info) = inspect_image(&candidate, path) {
                summary.prx_modules.push(info);
            }
        }
    }

    eboot_candidates.sort_by_key(|p| p.parent() != Some(path));
    if let Some(eboot_path) = eboot_candidates.first() {
        let info = inspect_image(eboot_path, path)?;
        summary.eboot_size_bytes = info.size_bytes;
        summary.eboot = Some(info);
    }

    summary.prx_modules.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    summary.prx_count = summary.prx_modules.len() as u32;
    Ok(summary)
}

// ---------------------------------------------------------------------------
// Fase 1: analisis completo de una imagen (SELF/ELF/SCE) en solo lectura.
// ---------------------------------------------------------------------------

/// Error de analisis de imagen (agrega errores de cada capa).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AnalyzeError {
    /// Fallo al leer el archivo (ruta inexistente, permisos, etc.).
    Io(String),
    /// El buffer no es SELF ni ELF64 reconocible.
    UnknownFormat,
    /// Fallo del parser SELF.
    SelfError(self_container::SelfError),
    /// Fallo del parser ELF64.
    ElfError(elf64::ElfError),
    /// Fallo del parser dinamico SCE.
    DynamicError(sce_dynamic::DynamicError),
    /// No hay PT_LOAD del que construir el plano de memoria.
    NoLoadSegments,
}

impl std::fmt::Display for AnalyzeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AnalyzeError::Io(e) => write!(f, "error de lectura: {e}"),
            AnalyzeError::UnknownFormat => write!(f, "formato de imagen desconocido"),
            AnalyzeError::SelfError(e) => write!(f, "SELF: {e}"),
            AnalyzeError::ElfError(e) => write!(f, "ELF64: {e}"),
            AnalyzeError::DynamicError(e) => write!(f, "dinamico SCE: {e}"),
            AnalyzeError::NoLoadSegments => write!(f, "sin segmentos PT_LOAD"),
        }
    }
}
impl std::error::Error for AnalyzeError {}

impl From<self_container::SelfError> for AnalyzeError {
    fn from(e: self_container::SelfError) -> Self { AnalyzeError::SelfError(e) }
}
impl From<elf64::ElfError> for AnalyzeError {
    fn from(e: elf64::ElfError) -> Self { AnalyzeError::ElfError(e) }
}
impl From<sce_dynamic::DynamicError> for AnalyzeError {
    fn from(e: sce_dynamic::DynamicError) -> Self { AnalyzeError::DynamicError(e) }
}

/// Analisis completo de una imagen PS5 (SELF + ELF64 + SCE dinamico).
#[derive(Debug, Clone)]
pub struct ImageAnalysis {
    /// `true` si la imagen venia envuelta en contenedor SELF.
    pub is_self: bool,
    /// Cabecera SELF si aplica.
    pub self_header: Option<SelfHeader>,
    /// Cabecera ELF64 parseada.
    pub elf: Elf64Header,
    /// `PT_SCE_PROC_PARAM` decodificado en plano, si es accesible.
    pub proc_param: Option<SceProcParam>,
    /// Analisis dinamico SCE/Get completo.
    pub dynamic: DynamicInfo,
    /// Plano de memoria virtual derivado de los `PT_LOAD`.
    pub plan: image_plan::ImagePlan,
}

/// Lee un u64 LE de forma segura (devuelve None si falta).
fn u64le_opt(b: &[u8], off: usize) -> Option<u64> {
    b.get(off..off + 8).map(|s| {
        let mut a = [0u8; 8];
        a.copy_from_slice(s);
        u64::from_le_bytes(a)
    })
}

/// Resuelve un rango virtual (vaddr + tamano) a bytes del buffer via PT_LOAD.
/// Devuelve una copia de los bytes (vacios si no se puede mapear).
fn slice_by_vaddr(bytes: &[u8], elf: &Elf64Header, self_entries: &[self_container::SelfEntry], vaddr: u64, size: u64) -> Vec<u8> {
    match elf64::vaddr_to_file_offset(elf, self_entries, vaddr, size.max(1)) {
        Some(off) => {
            let end = off.saturating_add(size as usize);
            if end <= bytes.len() {
                bytes[off..end].to_vec()
            } else {
                Vec::new()
            }
        }
        None => Vec::new(),
    }
}

/// Analiza bytes de una imagen (SELF o ELF plano) en memoria, solo lectura.
/// Nunca hace panic: entradas corruptas devuelven `Err` tipado.
pub fn analyze_image_bytes(bytes: &[u8]) -> Result<ImageAnalysis, AnalyzeError> {
    let (is_self, self_header, elf_base) = if self_container::is_self_magic(bytes) {
        let h = self_container::parse_self_header(bytes)?;
        let base = h.elf_offset();
        (true, Some(h), base)
    } else if bytes.len() >= 4 && bytes[..4] == [0x7F, b'E', b'L', b'F'] {
        (false, None, 0usize)
    } else {
        return Err(AnalyzeError::UnknownFormat);
    };
    let elf = elf64::parse_elf64(bytes, elf_base)?;
    let self_entries: Vec<self_container::SelfEntry> = self_header
        .as_ref()
        .map(|h| h.entries.clone())
        .unwrap_or_default();

    // PT_SCE_PROC_PARAM en plano: se busca por offset logico del ELF.
    let proc_param = elf.proc_param_phdr().and_then(|ph| {
        let off = elf64::elf_offset_to_file_offset(&elf, &self_entries, ph.offset, ph.filesz)?;
        let s = off;
        let e = s.saturating_add(ph.filesz as usize);
        if e <= bytes.len() {
            elf64::parse_proc_param(&bytes[s..e])
        } else {
            None
        }
    });

    // PT_DYNAMIC SCE completo.
    let dynamic = match elf.dynamic() {
        Some(dyn_ph) => {
            let dyn_raw = {
                let off = elf64::elf_offset_to_file_offset(&elf, &self_entries, dyn_ph.offset, dyn_ph.filesz).unwrap_or(0);
                let end = off.saturating_add(dyn_ph.filesz as usize);
                if end <= bytes.len() { bytes[off..end].to_vec() } else { Vec::new() }
            };
            let entries = sce_dynamic::parse_dyn_entries(&dyn_raw)?;
            let tag = |t: u64, entries: &[sce_dynamic::DynEntry]| -> Option<u64> {
                entries.iter().find(|e| e.tag == t).map(|e| e.value)
            };
            let strtab_va = tag(5, &entries).unwrap_or(0);
            let strsz = tag(0x0A, &entries).unwrap_or(0);
            let symtab_va = tag(6, &entries).unwrap_or(0);
            let hash_va = tag(4, &entries).unwrap_or(0);
            let syment = tag(0x0B, &entries).unwrap_or(24);
            let rela_va = tag(7, &entries).unwrap_or(0);
            let relasz = tag(8, &entries).unwrap_or(0);
            let jmprel_va = tag(0x17, &entries).unwrap_or(0);
            let pltrelsz = tag(2, &entries).unwrap_or(0);
            let strtab = slice_by_vaddr(bytes, &elf, &self_entries, strtab_va, strsz);
            let hash_raw = slice_by_vaddr(bytes, &elf, &self_entries, hash_va, 8);
            let symbol_count = sce_dynamic::symbol_count_from_hash(&hash_raw)
                .ok_or(AnalyzeError::DynamicError(sce_dynamic::DynamicError::MissingHash))?;
            let _ = syment;
            let symtab_raw = slice_by_vaddr(bytes, &elf, &self_entries, symtab_va, symbol_count.saturating_mul(24));
            let rela_raw = if relasz > 0 { slice_by_vaddr(bytes, &elf, &self_entries, rela_va, relasz) } else { Vec::new() };
            let jmprel_raw = if pltrelsz > 0 && jmprel_va != 0 { slice_by_vaddr(bytes, &elf, &self_entries, jmprel_va, pltrelsz) } else { Vec::new() };
            if strtab.is_empty() || symtab_raw.is_empty() {
                return Err(AnalyzeError::DynamicError(sce_dynamic::DynamicError::MissingTables));
            }
            // Nota: si DT_HASH/DT_STRTAB no mapean, build_dynamic_info degrada
            // a vacio en vez de panic (lo validamos arriba con Err tipado).
            let _ = u64le_opt(&strtab, 0);
            sce_dynamic::build_dynamic_info(entries, &strtab, &symtab_raw, symbol_count, &rela_raw, &jmprel_raw)
        }
        None => DynamicInfo::default(),
    };

    let plan = image_plan::build_image_plan(&elf.phdrs).map_err(|_| AnalyzeError::NoLoadSegments)?;
    Ok(ImageAnalysis { is_self, self_header, elf, proc_param, dynamic, plan })
}

/// Analiza una imagen por ruta leyendo el archivo en solo lectura.
pub fn analyze_image_path(path: &Path) -> Result<ImageAnalysis, AnalyzeError> {
    let bytes = fs::read(path).map_err(|e| AnalyzeError::Io(format!("{}: {e}", path.display())))?;
    analyze_image_bytes(&bytes)
}

/// Resumen plano (POD) apto para cruzar la frontera FFI hacia C++.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ImageSummaryFlat {
    /// `true` si venia envuelta en SELF.
    pub is_self: bool,
    /// Numero de entradas SELF (0 en ELF plano).
    pub self_entry_count: u32,
    /// Numero de segmentos PT_LOAD.
    pub pt_load_count: u32,
    /// Tamano total del rango virtual (sin alinear).
    pub total_virtual_span_bytes: u64,
    /// Punto de entrada ELF.
    pub entry_point: u64,
    /// Tamano TLS en memoria (0 si no hay PT_TLS).
    pub tls_memsz: u64,
    /// Numero de entradas PT_DYNAMIC.
    pub dynamic_entry_count: u32,
    /// Numero de modulos requeridos (DT_NEEDED).
    pub needed_module_count: u32,
    /// Numero de librerias importadas (DT_SCE_IMPORT_LIB).
    pub import_lib_count: u32,
    /// Simbolos indefinidos (imports reales).
    pub undefined_symbol_count: u32,
    /// Entradas RELA.
    pub rela_count: u32,
    /// Entradas JMPREL (PLT).
    pub jmprel_count: u32,
    /// Numero de entradas declaradas en PT_SCE_PROC_PARAM (`+0x0C`).
    pub proc_param_entry_count: u32,
    /// Version de SDK de PT_SCE_PROC_PARAM (`+0x10`; 0 si no accesible).
    pub sdk_version: u32,
}

impl ImageSummaryFlat {
    pub fn from_analysis(a: &ImageAnalysis) -> Self {
        Self {
            is_self: a.is_self,
            self_entry_count: a.self_header.as_ref().map(|h| h.entries.len() as u32).unwrap_or(0),
            pt_load_count: a.plan.ranges.len() as u32,
            total_virtual_span_bytes: a.plan.total_span_bytes,
            entry_point: a.elf.entry,
            tls_memsz: a.elf.tls().map(|t| t.memsz).unwrap_or(0),
            dynamic_entry_count: a.dynamic.entries.len() as u32,
            needed_module_count: a.dynamic.needed_modules.len() as u32,
            import_lib_count: a.dynamic.import_libs.len() as u32,
            undefined_symbol_count: sce_dynamic::undefined_count(&a.dynamic) as u32,
            rela_count: a.dynamic.rela.len() as u32,
            jmprel_count: a.dynamic.jmprel.len() as u32,
            proc_param_entry_count: a.proc_param.map(|p| p.entry_count).unwrap_or(0),
            sdk_version: a.proc_param.map(|p| p.sdk_version).unwrap_or(0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detecta_magic_elf_y_self() {
        assert_eq!(detect_format(b"\x7FELF"), ImageFormat::Elf64);
        assert_eq!(detect_format(&[0x4F, 0x15, 0x3D, 0x1D]), ImageFormat::SelfPs4);
        assert_eq!(detect_format(&[0x54, 0x14, 0xF5, 0xEE]), ImageFormat::SelfPs5);
        assert_eq!(detect_format(b"ABCD"), ImageFormat::Unknown);
    }

    #[test]
    fn ruta_inexistente_devuelve_root_exists_false() {
        let summary = probe_game_root(Path::new("Z:/ruta/que/no/existe/yotei")).expect("ok");
        assert!(!summary.root_exists);
        assert!(summary.eboot.is_none());
        assert_eq!(summary.prx_count, 0);
    }

    #[test]
    fn analyzing_garbage_no_panic() {
        assert!(analyze_image_bytes(&[]).is_err());
        assert!(analyze_image_bytes(&[0xDE, 0xAD, 0xBE, 0xEF]).is_err());
        assert!(analyze_image_bytes(b"\x7FELF").is_err());
    }

    /// Test de integracion condicional: solo si existe la copia local del
    /// juego en la ruta canonica. En otras PC se omite limpiamente (pasa).
    /// Solo lectura estricta: nunca escribe dentro de la ruta del juego.
    #[test]
    fn integracion_condicional_eboot_real() {
        let data_dir = Path::new(r"H:\PC Ports Rooms\PS5\Ghost of Yotei\Data");
        let eboot = data_dir.join("eboot.bin");
        if !eboot.exists() {
            return; // sin el juego en esta maquina: omitido limpio
        }
        let analysis = analyze_image_path(&eboot).expect("eboot.bin real analizable");
        assert!(analysis.is_self);
        assert_eq!(analysis.elf.phdrs.len(), 14);
        assert_eq!(analysis.plan.ranges.len(), 5);
        assert_eq!(analysis.dynamic.entries.len(), 239);
        assert_eq!(analysis.dynamic.needed_modules.len(), 50);
        assert_eq!(sce_dynamic::undefined_count(&analysis.dynamic), 721);
        assert_eq!(analysis.dynamic.rela.len(), 209790);
        assert_eq!(analysis.dynamic.jmprel.len(), 715);
        let pp = analysis.proc_param.expect("PT_SCE_PROC_PARAM accesible");
        assert_eq!(pp.entry_count, 5);
        assert_eq!(pp.sdk_version, 0x0904_0001);
        // Los 4 modulos locales tambien deben analizarse sin error.
        for rel in ["sce_module/libc.prx", "fakelib/libSceAgc.sprx", "fakelib/libSceAgcDriver.sprx", "fakelib/libScePsml.sprx"] {
            let p = data_dir.join(rel);
            if p.exists() {
                let a = analyze_image_path(&p).expect("modulo local analizable");
                assert_eq!(a.elf.phdrs.len(), 14, "{rel}");
            }
        }
    }
}
