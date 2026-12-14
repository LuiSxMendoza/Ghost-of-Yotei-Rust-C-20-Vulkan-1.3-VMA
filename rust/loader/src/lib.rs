//! `yotei-loader`: sondeo seguro y de solo lectura del arbol de datos del juego.
//!
//! En Fase 0 este crate solo inspecciona metadatos (existencia, tamano, magic
//! bytes) sin abrir en escritura ni modificar nada dentro de la carpeta del
//! juego.

use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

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
///
/// - Verifica que la ruta exista, sea directorio y sea legible.
/// - Busca `eboot.bin` en la raiz y, si no esta, en las subcarpetas directas.
/// - Cuenta modulos `.prx` / `.sprx` en la raiz y subcarpetas directas.
///
/// No sigue enlaces simbolicos ni desciende a subcarpetas de segundo nivel
/// (evita recorrer los ~95k assets de `cache_ps5`, `sounds` o `movies`).
/// Si la ruta no existe devuelve `Ok` con `root_exists = false`.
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

    // Comprueba legibilidad real del directorio raiz.
    let root_entries = fs::read_dir(path)
        .map_err(|e| format!("read_dir {}: {e}", path.display()))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("read_dir {}: {e}", path.display()))?;
    summary.root_exists = true;

    let mut direct_subdirs: Vec<PathBuf> = Vec::new();
    let mut candidates: Vec<PathBuf> = Vec::new();

    for entry in &root_entries {
        let entry_path = entry.path();
        // `DirEntry::file_type` no sigue enlaces simbolicos.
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

    // Subcarpetas directas: solo un nivel, sin seguir symlinks.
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

    // Prioriza `eboot.bin` en la raiz; si no, la primera subcarpeta directa.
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
}
