//! Sistema de archivos virtual (VFS) estrictamente de SOLO LECTURA para `yotei-vk`.
//!
//! Mapea las rutas invitadas de PS5 bajo `/app0/...` hacia la carpeta real de datos
//! del juego (`game_root_dir`, p. ej. `H:\PC Ports Rooms\PS5\Ghost of Yotei\Data\`)
//! garantizando en todo momento la barandilla de integridad del juego:
//! - Ninguna llamada puede crear, modificar, truncar, renombrar ni borrar nada.
//! - Cualquier intento de apertura con flags de escritura (`O_WRONLY`, `O_RDWR`,
//!   `O_CREAT`, `O_TRUNC`, `O_APPEND` o modos `fopen` con `w`, `a`, `+`) o llamada
//!   de escritura (`write`/`mkdir`/`unlink`/`rename`) se rechaza de inmediato con
//!   `EROFS` (30) / `SCE_KERNEL_ERROR_EROFS` (`0x8002001E`).
//! - Se sanitizan componentes `..` y prefijos para impedir salir de `game_root_dir`.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};

/// Codigos errno POSIX/FreeBSD relevantes para el VFS.
pub const ERRNO_ENOENT: i32 = 2;
pub const ERRNO_EBADF: i32 = 9;
pub const ERRNO_EACCES: i32 = 13;
pub const ERRNO_EINVAL: i32 = 22;
pub const ERRNO_EROFS: i32 = 30;

/// Codigos de error SCE (`libkernel`) equivalentes.
pub const SCE_KERNEL_ERROR_ENOENT: u64 = 0x8002_0002;
pub const SCE_KERNEL_ERROR_EBADF: u64 = 0x8002_0009;
pub const SCE_KERNEL_ERROR_EACCES: u64 = 0x8002_000D;
pub const SCE_KERNEL_ERROR_EINVAL: u64 = 0x8002_0016;
pub const SCE_KERNEL_ERROR_EROFS: u64 = 0x8002_001E;

/// Flags `open()` de FreeBSD / PS5 (Orbis/Prospero).
const O_ACCMODE: u32 = 0x0003;
const O_RDONLY: u32 = 0x0000;
const O_WRONLY: u32 = 0x0001;
const O_RDWR: u32 = 0x0002;
const O_APPEND: u32 = 0x0008;
const O_CREAT: u32 = 0x0200;
const O_TRUNC: u32 = 0x0400;

/// `whence` POSIX para `lseek`/`fseek`.
pub const SEEK_SET: i32 = 0;
pub const SEEK_CUR: i32 = 1;
pub const SEEK_END: i32 = 2;

/// Estadisticas de actividad del VFS para telemetria forense.
#[derive(Debug, Clone, Default)]
pub struct VfsStats {
    pub opens_ok: u64,
    pub opens_not_found: u64,
    pub writes_rejected: u64,
    pub bytes_read: u64,
    pub last_opened_guest_path: Option<String>,
}

#[derive(Debug)]
struct OpenVfsFile {
    file: File,
    size: u64,
    pos: u64,
    eof: bool,
    guest_path: String,
}

/// Tabla de archivos abiertos y mapeo solo lectura `/app0/` -> `game_root_dir`.
#[derive(Debug)]
pub struct ReadOnlyVfs {
    root_dir: Option<PathBuf>,
    next_fd: i32,
    fds: BTreeMap<i32, OpenVfsFile>,
    /// Streams `FILE*` gestionados por `libc` HLE (identificados por handle >= 0x10000).
    next_stream_id: u64,
    streams: BTreeMap<u64, i32>,
    pub stats: VfsStats,
}

impl Default for ReadOnlyVfs {
    fn default() -> Self {
        Self {
            root_dir: None,
            next_fd: 100,
            fds: BTreeMap::new(),
            next_stream_id: 0x0001_0000,
            streams: BTreeMap::new(),
            stats: VfsStats::default(),
        }
    }
}

impl ReadOnlyVfs {
    pub fn set_root_dir(&mut self, root: PathBuf) {
        self.root_dir = Some(root);
    }

    pub fn root_dir(&self) -> Option<&Path> {
        self.root_dir.as_deref()
    }

    /// Comprueba si los flags POSIX/PS5 de `open()` solicitan acceso de escritura.
    pub fn flags_request_write(flags: u32) -> bool {
        let acc = flags & O_ACCMODE;
        acc == O_WRONLY
            || acc == O_RDWR
            || (flags & (O_CREAT | O_TRUNC | O_APPEND)) != 0
            || acc != O_RDONLY
    }

    /// Comprueba si una cadena de modo `fopen()` solicita escritura o modificacion.
    pub fn mode_requests_write(mode: &str) -> bool {
        mode.bytes()
            .any(|b| matches!(b, b'w' | b'W' | b'a' | b'A' | b'+'))
    }

    /// Mapea una ruta invitada (`/app0/...`) a una ruta fisica segura dentro de `root_dir`.
    /// Rechaza intentos de escape (`..`) o rutas fuera del punto de montaje `/app0`.
    pub fn resolve_guest_path(&self, guest_path: &str) -> Option<PathBuf> {
        let root = self.root_dir.as_ref()?;
        let normalized = guest_path.trim().replace('\\', "/");
        let rel_str = if let Some(rest) = normalized.strip_prefix("/app0/") {
            rest
        } else if normalized == "/app0" || normalized == "/app0/" {
            ""
        } else if let Some(rest) = normalized.strip_prefix("app0/") {
            rest
        } else if let Some(rest) = normalized.strip_prefix("/hostapp/") {
            rest
        } else {
            // Solo permitimos acceso de solo lectura bajo /app0 (y alias /hostapp).
            return None;
        };

        let mut out = root.clone();
        for comp in Path::new(rel_str).components() {
            match comp {
                Component::Normal(part) => out.push(part),
                Component::CurDir => {}
                // Prohibido salir del directorio raiz del juego.
                Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
            }
        }
        Some(out)
    }

    /// Abre un archivo en modo estrictamente solo lectura. Devuelve `Ok(fd)` o `Err(errno)`.
    pub fn open_readonly(&mut self, guest_path: &str, flags: u32) -> Result<i32, i32> {
        if Self::flags_request_write(flags) {
            self.stats.writes_rejected = self.stats.writes_rejected.saturating_add(1);
            return Err(ERRNO_EROFS);
        }
        let Some(host_path) = self.resolve_guest_path(guest_path) else {
            self.stats.opens_not_found = self.stats.opens_not_found.saturating_add(1);
            return Err(ERRNO_ENOENT);
        };
        let meta = match fs::metadata(&host_path) {
            Ok(m) => m,
            Err(_) => {
                self.stats.opens_not_found = self.stats.opens_not_found.saturating_add(1);
                return Err(ERRNO_ENOENT);
            }
        };
        if meta.is_dir() {
            self.stats.opens_not_found = self.stats.opens_not_found.saturating_add(1);
            return Err(ERRNO_EACCES);
        }
        let file = match File::open(&host_path) {
            Ok(f) => f,
            Err(_) => {
                self.stats.opens_not_found = self.stats.opens_not_found.saturating_add(1);
                return Err(ERRNO_ENOENT);
            }
        };
        let fd = self.next_fd;
        self.next_fd = self.next_fd.saturating_add(1);
        self.fds.insert(
            fd,
            OpenVfsFile {
                file,
                size: meta.len(),
                pos: 0,
                eof: false,
                guest_path: guest_path.to_owned(),
            },
        );
        self.stats.opens_ok = self.stats.opens_ok.saturating_add(1);
        self.stats.last_opened_guest_path = Some(guest_path.to_owned());
        Ok(fd)
    }

    /// Cierra un descriptor abierto en el VFS.
    pub fn close(&mut self, fd: i32) -> Result<(), i32> {
        if self.fds.remove(&fd).is_some() {
            Ok(())
        } else {
            Err(ERRNO_EBADF)
        }
    }

    /// Lee hasta `buf.len()` bytes desde la posicion actual del descriptor.
    pub fn read(&mut self, fd: i32, buf: &mut [u8]) -> Result<usize, i32> {
        let entry = self.fds.get_mut(&fd).ok_or(ERRNO_EBADF)?;
        if buf.is_empty() {
            return Ok(0);
        }
        let n = entry.file.read(buf).map_err(|_| ERRNO_EINVAL)?;
        entry.pos = entry.pos.saturating_add(n as u64);
        if n == 0 && entry.pos >= entry.size {
            entry.eof = true;
        }
        self.stats.bytes_read = self.stats.bytes_read.saturating_add(n as u64);
        Ok(n)
    }

    /// Lee desde un desplazamiento absoluto sin alterar la posicion del descriptor (`pread`).
    pub fn pread(&mut self, fd: i32, buf: &mut [u8], offset: u64) -> Result<usize, i32> {
        let entry = self.fds.get_mut(&fd).ok_or(ERRNO_EBADF)?;
        let saved = entry.pos;
        entry
            .file
            .seek(SeekFrom::Start(offset))
            .map_err(|_| ERRNO_EINVAL)?;
        let n = entry.file.read(buf).map_err(|_| ERRNO_EINVAL)?;
        let _ = entry.file.seek(SeekFrom::Start(saved));
        self.stats.bytes_read = self.stats.bytes_read.saturating_add(n as u64);
        Ok(n)
    }

    /// Reposiciona el cursor del descriptor (`lseek`/`fseek`).
    pub fn seek(&mut self, fd: i32, offset: i64, whence: i32) -> Result<u64, i32> {
        let entry = self.fds.get_mut(&fd).ok_or(ERRNO_EBADF)?;
        let from = match whence {
            SEEK_SET => {
                if offset < 0 {
                    return Err(ERRNO_EINVAL);
                }
                SeekFrom::Start(offset as u64)
            }
            SEEK_CUR => SeekFrom::Current(offset),
            SEEK_END => SeekFrom::End(offset),
            _ => return Err(ERRNO_EINVAL),
        };
        let new_pos = entry.file.seek(from).map_err(|_| ERRNO_EINVAL)?;
        entry.pos = new_pos;
        entry.eof = false;
        Ok(new_pos)
    }

    pub fn tell(&self, fd: i32) -> Result<u64, i32> {
        self.fds.get(&fd).map(|e| e.pos).ok_or(ERRNO_EBADF)
    }

    pub fn is_eof(&self, fd: i32) -> bool {
        self.fds.get(&fd).map(|e| e.eof).unwrap_or(true)
    }

    /// Obtiene `(size, is_dir)` para `stat` por ruta invitada.
    pub fn stat_path(&self, guest_path: &str) -> Result<(u64, bool), i32> {
        let host_path = self.resolve_guest_path(guest_path).ok_or(ERRNO_ENOENT)?;
        let meta = fs::metadata(&host_path).map_err(|_| ERRNO_ENOENT)?;
        Ok((meta.len(), meta.is_dir()))
    }

    /// Obtiene `(size, is_dir)` para `fstat` por descriptor abierto.
    pub fn fstat_fd(&self, fd: i32) -> Result<(u64, bool), i32> {
        let entry = self.fds.get(&fd).ok_or(ERRNO_EBADF)?;
        let _ = &entry.guest_path;
        Ok((entry.size, false))
    }

    /// Registra un intento de escritura rechazado y devuelve `EROFS`.
    pub fn reject_write(&mut self) -> i32 {
        self.stats.writes_rejected = self.stats.writes_rejected.saturating_add(1);
        ERRNO_EROFS
    }

    // --- API de streams `FILE*` para `libc` HLE ---

    pub fn fopen_readonly(&mut self, guest_path: &str, mode: &str) -> Result<u64, i32> {
        if Self::mode_requests_write(mode) {
            self.stats.writes_rejected = self.stats.writes_rejected.saturating_add(1);
            return Err(ERRNO_EROFS);
        }
        let fd = self.open_readonly(guest_path, O_RDONLY)?;
        let stream_id = self.next_stream_id;
        self.next_stream_id = self.next_stream_id.saturating_add(8);
        self.streams.insert(stream_id, fd);
        Ok(stream_id)
    }

    pub fn stream_fd(&self, stream_id: u64) -> Option<i32> {
        self.streams.get(&stream_id).copied()
    }

    pub fn fclose(&mut self, stream_id: u64) -> Result<(), i32> {
        if let Some(fd) = self.streams.remove(&stream_id) {
            self.close(fd)
        } else {
            Err(ERRNO_EBADF)
        }
    }
}

/// Escribe un `struct stat` (FreeBSD / PS5 Orbis `SceKernelStat`, 120 bytes) en memoria invitada.
///
/// # Safety
/// `out_ptr` debe ser no nulo y apuntar a al menos 120 bytes escribibles.
pub unsafe fn write_orbis_stat(out_ptr: u64, size: u64, is_dir: bool) {
    if out_ptr == 0 {
        return;
    }
    let base = out_ptr as usize as *mut u8;
    std::ptr::write_bytes(base, 0, 120);
    // st_mode en +0x08: S_IFDIR | 0555 o S_IFREG | 0444 (estrictamente solo lectura).
    let mode: u16 = if is_dir { 0o040555 } else { 0o100444 };
    std::ptr::write_unaligned(base.add(0x08) as *mut u16, mode);
    // st_nlink en +0x0A
    std::ptr::write_unaligned(base.add(0x0A) as *mut u16, 1u16);
    // st_size en +0x48
    std::ptr::write_unaligned(base.add(0x48) as *mut i64, size as i64);
    // st_blocks en +0x50
    std::ptr::write_unaligned(base.add(0x50) as *mut i64, ((size + 511) / 512) as i64);
    // st_blksize en +0x58
    std::ptr::write_unaligned(base.add(0x58) as *mut u32, 4096u32);
}

/// Convierte un `errno` POSIX en su codigo negativo SCE (`0x8002_0000 | errno`).
pub fn errno_to_sce(errno: i32) -> u64 {
    match errno {
        ERRNO_ENOENT => SCE_KERNEL_ERROR_ENOENT,
        ERRNO_EBADF => SCE_KERNEL_ERROR_EBADF,
        ERRNO_EACCES => SCE_KERNEL_ERROR_EACCES,
        ERRNO_EINVAL => SCE_KERNEL_ERROR_EINVAL,
        ERRNO_EROFS => SCE_KERNEL_ERROR_EROFS,
        other => 0x8002_0000u64 | (other as u64 & 0xFFFF),
    }
}
