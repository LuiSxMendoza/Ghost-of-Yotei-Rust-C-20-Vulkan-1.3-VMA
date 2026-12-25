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

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::UNIX_EPOCH;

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
    /// Fase 8: lista unica en orden de apertura de rutas invitadas abiertas/resueltas
    /// (POSIX y APR) bajo `/app0/`, util para detectar shaders, UI, audio y video de intro.
    pub unique_opened_paths: Vec<String>,
}

/// Metadatos basicos de archivo/directorio para `SceKernelStat` (incluye `mtime`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VfsStatMeta {
    pub size: u64,
    pub is_dir: bool,
    pub mtime_sec: i64,
    pub mtime_nsec: i64,
}

const FALLBACK_MTIME_SEC: i64 = 1_700_000_000;

/// Extrae `timespec` `(tv_sec, tv_nsec)` de `fs::Metadata::modified()`, garantizando
/// un valor no nulo para evitar cortocircuitos de cache `mtime == 0` en el invitado.
fn meta_mtime_timespec(meta: &fs::Metadata) -> (i64, i64) {
    if let Ok(mtime) = meta.modified() {
        if let Ok(dur) = mtime.duration_since(UNIX_EPOCH) {
            let sec = dur.as_secs().min(i64::MAX as u64) as i64;
            let nsec = i64::from(dur.subsec_nanos());
            if sec != 0 || nsec != 0 {
                return (sec, nsec);
            }
        }
    }
    (FALLBACK_MTIME_SEC, 0)
}

#[derive(Debug)]
struct OpenFileHandle {
    file: File,
    pos: u64,
    eof: bool,
}

#[derive(Debug)]
struct OpenVfsFile {
    handle: Arc<Mutex<OpenFileHandle>>,
    size: u64,
    mtime_sec: i64,
    mtime_nsec: i64,
    guest_path: String,
}

const VFS_META_CACHE_MAX_ENTRIES: usize = 32768;

#[derive(Debug, Default)]
struct VfsPathTracker {
    unique_opened_paths: Vec<String>,
    unique_opened_paths_set: HashSet<String>,
    last_opened_guest_path: Option<String>,
}

/// Estado compartido del VFS para operaciones split-lock fuera de `Mutex<HleDispatcher>`.
#[derive(Debug, Default)]
pub struct VfsShared {
    meta_cache: Mutex<HashMap<String, Option<VfsStatMeta>>>,
    path_tracker: Mutex<VfsPathTracker>,
    opens_ok: AtomicU64,
    opens_not_found: AtomicU64,
    bytes_read: AtomicU64,
}

impl VfsShared {
    fn get_cached_meta(&self, normalized_guest_path: &str) -> Option<Option<VfsStatMeta>> {
        let cache = self.meta_cache.lock().unwrap_or_else(|e| e.into_inner());
        cache.get(normalized_guest_path).copied()
    }

    fn insert_cached_meta(&self, normalized_guest_path: String, meta: Option<VfsStatMeta>) {
        let mut cache = self.meta_cache.lock().unwrap_or_else(|e| e.into_inner());
        if cache.len() < VFS_META_CACHE_MAX_ENTRIES || cache.contains_key(&normalized_guest_path) {
            cache.insert(normalized_guest_path, meta);
        }
    }

    fn clear_meta_cache(&self) {
        let mut cache = self.meta_cache.lock().unwrap_or_else(|e| e.into_inner());
        cache.clear();
    }

    fn record_opened_path(&self, guest_path: &str) {
        let normalized = guest_path.trim().replace('\\', "/");
        let mut tracker = self.path_tracker.lock().unwrap_or_else(|e| e.into_inner());
        if !normalized.is_empty() && tracker.unique_opened_paths_set.insert(normalized.clone()) {
            tracker.unique_opened_paths.push(normalized.clone());
        }
        tracker.last_opened_guest_path = Some(normalized);
    }

    fn stat_meta_cached_or_fs(
        &self,
        normalized_guest_path: &str,
        host_path: &Path,
    ) -> Option<VfsStatMeta> {
        if let Some(cached) = self.get_cached_meta(normalized_guest_path) {
            return cached;
        }
        let fetched = fs::metadata(host_path).ok().map(|meta| {
            let (mtime_sec, mtime_nsec) = meta_mtime_timespec(&meta);
            VfsStatMeta {
                size: meta.len(),
                is_dir: meta.is_dir(),
                mtime_sec,
                mtime_nsec,
            }
        });
        self.insert_cached_meta(normalized_guest_path.to_owned(), fetched);
        fetched
    }
}

#[derive(Debug)]
struct AprRegistry {
    next_apr_id: u32,
    apr_files: BTreeMap<u32, AprFileEntry>,
    apr_path_to_id: BTreeMap<String, u32>,
}

impl Default for AprRegistry {
    fn default() -> Self {
        Self {
            next_apr_id: 1,
            apr_files: BTreeMap::new(),
            apr_path_to_id: BTreeMap::new(),
        }
    }
}

#[derive(Debug)]
pub struct VfsOpenJob {
    shared: Arc<VfsShared>,
    fds: Arc<Mutex<BTreeMap<i32, OpenVfsFile>>>,
    streams: Arc<Mutex<BTreeMap<u64, i32>>>,
    fd: i32,
    stream_id: Option<u64>,
    guest_path: String,
    normalized_path: String,
    host_path: PathBuf,
    is_posix: bool,
    errno_addr: u64,
}

impl VfsOpenJob {
    pub fn execute(self) -> u64 {
        let Some(meta) = self
            .shared
            .stat_meta_cached_or_fs(&self.normalized_path, &self.host_path)
        else {
            self.shared.opens_not_found.fetch_add(1, Ordering::Relaxed);
            return self.fail(ERRNO_ENOENT);
        };
        if meta.is_dir {
            self.shared.opens_not_found.fetch_add(1, Ordering::Relaxed);
            return self.fail(ERRNO_EACCES);
        }
        let Ok(file) = File::open(&self.host_path) else {
            self.shared.opens_not_found.fetch_add(1, Ordering::Relaxed);
            return self.fail(ERRNO_ENOENT);
        };
        let entry = OpenVfsFile {
            handle: Arc::new(Mutex::new(OpenFileHandle {
                file,
                pos: 0,
                eof: false,
            })),
            size: meta.size,
            mtime_sec: meta.mtime_sec,
            mtime_nsec: meta.mtime_nsec,
            guest_path: self.guest_path.clone(),
        };
        {
            let mut fds = self.fds.lock().unwrap_or_else(|e| e.into_inner());
            fds.insert(self.fd, entry);
        }
        if let Some(stream_id) = self.stream_id {
            let mut streams = self.streams.lock().unwrap_or_else(|e| e.into_inner());
            streams.insert(stream_id, self.fd);
        }
        self.shared.opens_ok.fetch_add(1, Ordering::Relaxed);
        self.shared.record_opened_path(&self.normalized_path);
        self.stream_id.unwrap_or(self.fd as u64)
    }

    fn fail(&self, errno: i32) -> u64 {
        if self.stream_id.is_some() {
            write_errno(self.errno_addr, errno);
            0
        } else if self.is_posix {
            write_errno(self.errno_addr, errno);
            u64::MAX
        } else {
            errno_to_sce(errno)
        }
    }
}

#[derive(Debug)]
pub struct VfsReadJob {
    shared: Arc<VfsShared>,
    handle: Arc<Mutex<OpenFileHandle>>,
    file_size: u64,
    dst_addr: u64,
    total_bytes: usize,
    elem_size: usize,
    is_fread: bool,
    is_posix: bool,
    errno_addr: u64,
}

impl VfsReadJob {
    pub fn execute(self) -> u64 {
        if self.total_bytes == 0 {
            return 0;
        }
        if self.dst_addr == 0
            || !crate::guest_heap::ensure_guest_range_writable(self.dst_addr, self.total_bytes)
        {
            return self.fail(if self.is_fread {
                ERRNO_EBADF
            } else {
                ERRNO_EINVAL
            });
        }
        let dst = unsafe {
            std::slice::from_raw_parts_mut(self.dst_addr as usize as *mut u8, self.total_bytes)
        };
        let mut guard = self.handle.lock().unwrap_or_else(|e| e.into_inner());
        if self.is_fread {
            let mut read_total = 0usize;
            while read_total < self.total_bytes {
                match guard.file.read(&mut dst[read_total..]) {
                    Ok(0) => {
                        guard.eof = true;
                        break;
                    }
                    Ok(n) => {
                        read_total += n;
                        guard.pos = guard.pos.saturating_add(n as u64);
                    }
                    Err(_) => {
                        write_errno(self.errno_addr, ERRNO_EINVAL);
                        break;
                    }
                }
            }
            if read_total > 0 {
                self.shared
                    .bytes_read
                    .fetch_add(read_total as u64, Ordering::Relaxed);
            }
            (read_total / self.elem_size.max(1)) as u64
        } else {
            match guard.file.read(dst) {
                Ok(n) => {
                    guard.pos = guard.pos.saturating_add(n as u64);
                    if n == 0 && guard.pos >= self.file_size {
                        guard.eof = true;
                    }
                    if n > 0 {
                        self.shared
                            .bytes_read
                            .fetch_add(n as u64, Ordering::Relaxed);
                    }
                    n as u64
                }
                Err(_) => self.fail(ERRNO_EINVAL),
            }
        }
    }

    fn fail(&self, errno: i32) -> u64 {
        if self.is_fread {
            write_errno(self.errno_addr, errno);
            0
        } else if self.is_posix {
            write_errno(self.errno_addr, errno);
            u64::MAX
        } else {
            errno_to_sce(errno)
        }
    }
}

#[derive(Debug)]
pub struct VfsStatJob {
    shared: Arc<VfsShared>,
    normalized_path: String,
    host_path: PathBuf,
    sb_addr: u64,
}

impl VfsStatJob {
    pub fn execute(self) -> u64 {
        let Some(meta) = self
            .shared
            .stat_meta_cached_or_fs(&self.normalized_path, &self.host_path)
        else {
            return errno_to_sce(ERRNO_ENOENT);
        };
        unsafe {
            write_orbis_stat(
                self.sb_addr,
                meta.size,
                meta.is_dir,
                meta.mtime_sec,
                meta.mtime_nsec,
            );
        }
        0
    }
}

#[derive(Debug)]
pub struct AprResolveItem {
    pub index: usize,
    pub normalized_path: String,
    pub host_path: PathBuf,
}

#[derive(Debug)]
pub struct AprResolveJob {
    shared: Arc<VfsShared>,
    apr_registry: Arc<Mutex<AprRegistry>>,
    items: Vec<AprResolveItem>,
    ids_ptr: u64,
    sizes_ptr: u64,
    error_num_ptr: u64,
    initial_errors: u32,
}

impl AprResolveJob {
    pub fn execute(self) -> u64 {
        let mut errors = self.initial_errors;
        for item in self.items {
            let cached_id_size = {
                let reg = self.apr_registry.lock().unwrap_or_else(|e| e.into_inner());
                reg.apr_path_to_id
                    .get(&item.normalized_path)
                    .and_then(|&id| reg.apr_files.get(&id).map(|e| (id, e.size)))
            };
            let resolved = if let Some(pair) = cached_id_size {
                Ok(pair)
            } else if let Some(meta) = self
                .shared
                .stat_meta_cached_or_fs(&item.normalized_path, &item.host_path)
            {
                let mut reg = self.apr_registry.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(&existing_id) = reg.apr_path_to_id.get(&item.normalized_path) {
                    Ok((existing_id, meta.size))
                } else {
                    let id = reg.next_apr_id;
                    reg.next_apr_id = reg.next_apr_id.saturating_add(1);
                    reg.apr_files.insert(
                        id,
                        AprFileEntry {
                            guest_path: item.normalized_path.clone(),
                            host_path: item.host_path,
                            size: meta.size,
                            is_dir: meta.is_dir,
                            mtime_sec: meta.mtime_sec,
                            mtime_nsec: meta.mtime_nsec,
                        },
                    );
                    reg.apr_path_to_id.insert(item.normalized_path.clone(), id);
                    Ok((id, meta.size))
                }
            } else {
                Err(ERRNO_ENOENT)
            };

            match resolved {
                Ok((id, size)) => {
                    self.shared.opens_ok.fetch_add(1, Ordering::Relaxed);
                    self.shared.record_opened_path(&item.normalized_path);
                    unsafe {
                        std::ptr::write_unaligned(
                            (self.ids_ptr as usize as *mut u32).add(item.index),
                            id,
                        );
                        if self.sizes_ptr != 0 {
                            std::ptr::write_unaligned(
                                (self.sizes_ptr as usize as *mut u64).add(item.index),
                                size,
                            );
                        }
                    }
                }
                Err(_) => {
                    self.shared.opens_not_found.fetch_add(1, Ordering::Relaxed);
                    errors = errors.saturating_add(1);
                    unsafe {
                        std::ptr::write_unaligned(
                            (self.ids_ptr as usize as *mut u32).add(item.index),
                            u32::MAX,
                        );
                        if self.sizes_ptr != 0 {
                            std::ptr::write_unaligned(
                                (self.sizes_ptr as usize as *mut u64).add(item.index),
                                0u64,
                            );
                        }
                    }
                }
            }
        }
        if self.error_num_ptr != 0 {
            unsafe {
                std::ptr::write_unaligned(self.error_num_ptr as usize as *mut u32, errors);
            }
        }
        if errors == 0 {
            0
        } else {
            SCE_KERNEL_ERROR_ENOENT
        }
    }
}

#[derive(Debug)]
pub struct VfsAioReadItem {
    handle: Option<Arc<Mutex<OpenFileHandle>>>,
    pub offset: i64,
    pub nbyte: usize,
    pub buf_ptr: u64,
    pub result_ptr: u64,
    pub pre_error: Option<i64>,
}

#[derive(Debug)]
pub struct VfsAioReadJob {
    shared: Arc<VfsShared>,
    items: Vec<VfsAioReadItem>,
}

impl VfsAioReadJob {
    pub fn execute(self) -> u64 {
        const AIO_STATE_COMPLETED: u32 = 3;
        const SCE_KERNEL_ERROR_EFAULT_I64: i64 = 0x8002_000E_u32 as i32 as i64;
        for item in self.items {
            let ret: i64 = if let Some(err) = item.pre_error {
                err
            } else if item.nbyte == 0 {
                0
            } else if item.buf_ptr == 0
                || item.offset < 0
                || !crate::guest_heap::ensure_guest_range_writable(item.buf_ptr, item.nbyte)
            {
                SCE_KERNEL_ERROR_EFAULT_I64
            } else if let Some(handle) = item.handle {
                let dst = unsafe {
                    std::slice::from_raw_parts_mut(item.buf_ptr as usize as *mut u8, item.nbyte)
                };
                let mut guard = handle.lock().unwrap_or_else(|e| e.into_inner());
                let saved = guard.pos;
                let res = guard
                    .file
                    .seek(SeekFrom::Start(item.offset as u64))
                    .and_then(|_| guard.file.read(dst));
                let _ = guard.file.seek(SeekFrom::Start(saved));
                match res {
                    Ok(n) => {
                        if n > 0 {
                            self.shared
                                .bytes_read
                                .fetch_add(n as u64, Ordering::Relaxed);
                        }
                        n as i64
                    }
                    Err(_) => errno_to_sce(ERRNO_EINVAL) as u32 as i32 as i64,
                }
            } else {
                errno_to_sce(ERRNO_EBADF) as u32 as i32 as i64
            };
            unsafe {
                let result = item.result_ptr as usize as *mut u8;
                std::ptr::write_unaligned(result as *mut i64, ret);
                std::ptr::write_unaligned(result.add(8) as *mut u32, AIO_STATE_COMPLETED);
            }
        }
        0
    }
}

#[inline]
fn write_errno(errno_addr: u64, errno: i32) {
    if errno_addr != 0 {
        unsafe {
            std::ptr::write_unaligned(errno_addr as usize as *mut i32, errno);
        }
    }
}

/// Entrada registrada para la API SSD nativa de PS5 (`sceKernelApr*`), solo lectura.
#[derive(Debug, Clone)]
pub struct AprFileEntry {
    pub guest_path: String,
    pub host_path: PathBuf,
    pub size: u64,
    pub is_dir: bool,
    pub mtime_sec: i64,
    pub mtime_nsec: i64,
}

/// Comando de lectura solo lectura encolado en un `SceAmprAprCommandBuffer`.
#[derive(Debug, Clone)]
pub struct AprReadCmd {
    pub file_id: u32,
    pub dst_addr: u64,
    pub len: usize,
    pub file_offset: u64,
}

/// Comando ordenado dentro de un `SceAmprAprCommandBuffer` (lecturas de archivo y
/// escrituras de marcador de finalizacion en memoria invitada).
#[derive(Debug, Clone)]
pub enum AprCmd {
    Read(AprReadCmd),
    WriteU64 { dst_addr: u64, value: u64 },
}

/// Estado asociado a un buffer de comandos `libSceAmpr` identificado por su direccion invitada.
#[derive(Debug, Clone, Default)]
pub struct AprCommandBufferState {
    pub buffer_addr: u64,
    pub buffer_size: usize,
    pub cmds: Vec<AprCmd>,
}

/// Tabla de archivos abiertos y mapeo solo lectura `/app0/` -> `game_root_dir`.
#[derive(Debug)]
pub struct ReadOnlyVfs {
    root_dir: Option<PathBuf>,
    next_fd: i32,
    fds: Arc<Mutex<BTreeMap<i32, OpenVfsFile>>>,
    /// Streams `FILE*` gestionados por `libc` HLE (identificados por handle >= 0x10000).
    next_stream_id: u64,
    streams: Arc<Mutex<BTreeMap<u64, i32>>>,
    /// Identificadores `SceAprFileId` (PS5 APR) mapeados en modo solo lectura.
    apr_registry: Arc<Mutex<AprRegistry>>,
    /// Colas de comandos `libSceAmpr` pendientes por direccion del objeto invitado.
    apr_cmd_buffers: BTreeMap<u64, AprCommandBufferState>,
    /// Fase 20: bytes leidos desde trabajos APR ejecutados fuera de `Mutex<HleDispatcher>`.
    apr_bytes_read: Arc<AtomicU64>,
    /// Fase 25: cache de metadatos solo lectura, rutas unicas O(1) y contadores atomicos.
    shared: Arc<VfsShared>,
    pub stats: VfsStats,
}

impl Default for ReadOnlyVfs {
    fn default() -> Self {
        Self {
            root_dir: None,
            next_fd: 100,
            fds: Arc::new(Mutex::new(BTreeMap::new())),
            next_stream_id: 0x0001_0000,
            streams: Arc::new(Mutex::new(BTreeMap::new())),
            apr_registry: Arc::new(Mutex::new(AprRegistry::default())),
            apr_cmd_buffers: BTreeMap::new(),
            apr_bytes_read: Arc::new(AtomicU64::new(0)),
            shared: Arc::new(VfsShared::default()),
            stats: VfsStats::default(),
        }
    }
}

/// Comando APR ya resuelto bajo `Mutex<HleDispatcher>` para ejecutarse sin locks.
#[derive(Debug, Clone)]
pub enum ResolvedAprCmd {
    Read {
        host_path: Option<PathBuf>,
        dst_addr: u64,
        len: usize,
        file_offset: u64,
    },
    WriteU64 {
        dst_addr: u64,
        value: u64,
    },
}

/// Trabajo diferido de `sceKernelAprSubmitCommandBuffer*` ejecutado fuera de `Mutex<HleDispatcher>`
/// (evita contencion de 50-600 ms entre hilos de E/S y render mientras se leen archivos y se copia memoria).
#[derive(Debug)]
pub struct AprExecuteJob {
    pub cmds: Vec<ResolvedAprCmd>,
    pub apr_bytes_read: Arc<AtomicU64>,
    pub out_res: u64,
    pub out_id: u64,
    pub submit_id: u32,
}

impl AprExecuteJob {
    /// Ejecuta lecturas APR estrictamente de solo lectura y escrituras de marcador en orden.
    /// Reutiliza el descriptor de archivo entre lecturas consecutivas del mismo `host_path`.
    pub fn execute(self) -> u64 {
        self.execute_with_bytes().0
    }

    /// Igual que `execute`, devolviendo además los bytes leídos en el lote
    /// para que el wrapper `apr_cmdbuf_execute` preserve su contrato `Result<usize, i32>`.
    pub fn execute_with_bytes(self) -> (u64, u64) {
        let mut last_file: Option<(PathBuf, File)> = None;
        let mut bytes_read_batch: u64 = 0;
        let mut exec_res: Result<usize, i32> = Ok(0);

        for item in self.cmds {
            match item {
                ResolvedAprCmd::Read {
                    host_path,
                    dst_addr,
                    len,
                    file_offset,
                } => {
                    if len == 0 {
                        continue;
                    }
                    // Barandilla anti-AV fuera de lock: validamos/comprometemos el destino antes de leer.
                    if len > 64 * 1024 * 1024
                        || !crate::guest_heap::ensure_guest_range_writable(dst_addr, len)
                    {
                        exec_res = Err(ERRNO_EINVAL);
                        break;
                    }
                    let Some(path) = host_path else {
                        exec_res = Err(ERRNO_ENOENT);
                        break;
                    };
                    let reuse = last_file
                        .as_ref()
                        .map(|(p, _)| p == &path)
                        .unwrap_or(false);
                    if !reuse {
                        match File::open(&path) {
                            Ok(f) => last_file = Some((path, f)),
                            Err(_) => {
                                exec_res = Err(ERRNO_ENOENT);
                                break;
                            }
                        }
                    }
                    let (_, file) = last_file.as_mut().expect("archivo APR recien abierto");
                    if file.seek(SeekFrom::Start(file_offset)).is_err() {
                        exec_res = Err(ERRNO_EINVAL);
                        break;
                    }
                    let dst_slice = unsafe {
                        std::slice::from_raw_parts_mut(dst_addr as usize as *mut u8, len)
                    };
                    let mut total = 0usize;
                    let mut read_err = false;
                    while total < len {
                        match file.read(&mut dst_slice[total..]) {
                            Ok(0) => break,
                            Ok(n) => total += n,
                            Err(_) => {
                                read_err = true;
                                break;
                            }
                        }
                    }
                    if read_err {
                        exec_res = Err(ERRNO_EINVAL);
                        break;
                    }
                    if total < len {
                        dst_slice[total..].fill(0);
                    }
                    bytes_read_batch = bytes_read_batch.saturating_add(total as u64);
                    if let Ok(acc) = exec_res.as_mut() {
                        *acc = acc.saturating_add(total);
                    }
                }
                ResolvedAprCmd::WriteU64 { dst_addr, value } => {
                    if !crate::guest_heap::ensure_guest_range_writable(dst_addr, 8) {
                        exec_res = Err(ERRNO_EINVAL);
                        break;
                    }
                    unsafe {
                        if (dst_addr & 7) == 0 {
                            let atomic = &*(dst_addr as usize as *const AtomicU64);
                            atomic.store(value, Ordering::Release);
                        } else {
                            std::ptr::write_unaligned(dst_addr as usize as *mut u64, value);
                        }
                    }
                }
            }
        }

        if bytes_read_batch > 0 {
            self.apr_bytes_read
                .fetch_add(bytes_read_batch, Ordering::Relaxed);
        }

        let sce_rc = match exec_res {
            Ok(_) => 0u64,
            Err(errno) => errno_to_sce(errno),
        };
        if self.out_res != 0 {
            unsafe {
                let p = self.out_res as usize as *mut u32;
                std::ptr::write_unaligned(p.add(0), sce_rc as i32 as u32);
                std::ptr::write_unaligned(p.add(1), 0u32);
                std::ptr::write_unaligned(p.add(2), 0u32);
            }
        }
        if self.out_id != 0 {
            unsafe {
                std::ptr::write_unaligned(self.out_id as usize as *mut u32, self.submit_id);
            }
        }
        (sce_rc, bytes_read_batch)
    }
}

impl ReadOnlyVfs {
    pub fn set_root_dir(&mut self, root: PathBuf) {
        self.root_dir = Some(root);
        self.shared.clear_meta_cache();
    }

    pub fn root_dir(&self) -> Option<&Path> {
        self.root_dir.as_deref()
    }

    /// Registra una ruta invitada abierta/resuelta con exito en el historial unico (O(1)).
    fn record_opened_path(&self, guest_path: &str) {
        self.shared.record_opened_path(guest_path);
    }

    pub fn opens_ok(&self) -> u64 {
        self.stats
            .opens_ok
            .saturating_add(self.shared.opens_ok.load(Ordering::Relaxed))
    }

    pub fn opens_not_found(&self) -> u64 {
        self.stats
            .opens_not_found
            .saturating_add(self.shared.opens_not_found.load(Ordering::Relaxed))
    }

    pub fn last_opened_guest_path(&self) -> Option<String> {
        let tracker = self
            .shared
            .path_tracker
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        tracker.last_opened_guest_path.clone()
    }

    pub fn unique_opened_paths_len(&self) -> usize {
        let tracker = self
            .shared
            .path_tracker
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        tracker.unique_opened_paths.len()
    }

    pub fn unique_opened_path_at(&self, index: usize) -> Option<String> {
        let tracker = self
            .shared
            .path_tracker
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        tracker.unique_opened_paths.get(index).cloned()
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
        let normalized = guest_path.trim().replace('\\', "/");
        let Some(host_path) = self.resolve_guest_path(&normalized) else {
            self.stats.opens_not_found = self.stats.opens_not_found.saturating_add(1);
            return Err(ERRNO_ENOENT);
        };
        let Some(meta) = self.shared.stat_meta_cached_or_fs(&normalized, &host_path) else {
            self.stats.opens_not_found = self.stats.opens_not_found.saturating_add(1);
            return Err(ERRNO_ENOENT);
        };
        if meta.is_dir {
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
        {
            let mut fds = self.fds.lock().unwrap_or_else(|e| e.into_inner());
            fds.insert(
                fd,
                OpenVfsFile {
                    handle: Arc::new(Mutex::new(OpenFileHandle {
                        file,
                        pos: 0,
                        eof: false,
                    })),
                    size: meta.size,
                    mtime_sec: meta.mtime_sec,
                    mtime_nsec: meta.mtime_nsec,
                    guest_path: guest_path.to_owned(),
                },
            );
        }
        self.stats.opens_ok = self.stats.opens_ok.saturating_add(1);
        self.record_opened_path(&normalized);
        Ok(fd)
    }

    /// Prepara un trabajo `VfsOpenJob` para abrir un archivo solo lectura fuera de `Mutex<HleDispatcher>`.
    pub fn prepare_open_job(
        &mut self,
        guest_path: &str,
        flags: u32,
        is_posix: bool,
        is_fopen: bool,
        errno_addr: u64,
    ) -> Result<VfsOpenJob, i32> {
        if Self::flags_request_write(flags) {
            self.stats.writes_rejected = self.stats.writes_rejected.saturating_add(1);
            return Err(ERRNO_EROFS);
        }
        let normalized = guest_path.trim().replace('\\', "/");
        let Some(host_path) = self.resolve_guest_path(&normalized) else {
            self.stats.opens_not_found = self.stats.opens_not_found.saturating_add(1);
            return Err(ERRNO_ENOENT);
        };
        if let Some(cached) = self.shared.get_cached_meta(&normalized) {
            match cached {
                None => {
                    self.stats.opens_not_found = self.stats.opens_not_found.saturating_add(1);
                    return Err(ERRNO_ENOENT);
                }
                Some(m) if m.is_dir => {
                    self.stats.opens_not_found = self.stats.opens_not_found.saturating_add(1);
                    return Err(ERRNO_EACCES);
                }
                Some(_) => {}
            }
        }
        let fd = self.next_fd;
        self.next_fd = self.next_fd.saturating_add(1);
        let stream_id = if is_fopen {
            let sid = self.next_stream_id;
            self.next_stream_id = self.next_stream_id.saturating_add(8);
            Some(sid)
        } else {
            None
        };
        Ok(VfsOpenJob {
            shared: Arc::clone(&self.shared),
            fds: Arc::clone(&self.fds),
            streams: Arc::clone(&self.streams),
            fd,
            stream_id,
            guest_path: guest_path.to_owned(),
            normalized_path: normalized,
            host_path,
            is_posix,
            errno_addr,
        })
    }

    /// Prepara un trabajo `VfsReadJob` para leer fuera de `Mutex<HleDispatcher>`.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare_read_job(
        &self,
        fd: i32,
        dst_addr: u64,
        total_bytes: usize,
        elem_size: usize,
        is_fread: bool,
        is_posix: bool,
        errno_addr: u64,
    ) -> Result<VfsReadJob, i32> {
        let (handle, file_size) = {
            let fds = self.fds.lock().unwrap_or_else(|e| e.into_inner());
            let entry = fds.get(&fd).ok_or(ERRNO_EBADF)?;
            (Arc::clone(&entry.handle), entry.size)
        };
        Ok(VfsReadJob {
            shared: Arc::clone(&self.shared),
            handle,
            file_size,
            dst_addr,
            total_bytes,
            elem_size,
            is_fread,
            is_posix,
            errno_addr,
        })
    }

    /// Consulta cache de metadatos bajo lock; si hay miss prepara `VfsStatJob`.
    pub fn stat_meta_cached_or_job(
        &self,
        guest_path: &str,
        sb_addr: u64,
    ) -> Result<Option<VfsStatMeta>, VfsStatJob> {
        let normalized = guest_path.trim().replace('\\', "/");
        let Some(host_path) = self.resolve_guest_path(&normalized) else {
            return Ok(None);
        };
        if let Some(cached) = self.shared.get_cached_meta(&normalized) {
            return Ok(cached);
        }
        Err(VfsStatJob {
            shared: Arc::clone(&self.shared),
            normalized_path: normalized,
            host_path,
            sb_addr,
        })
    }

    /// Construye un `VfsAioReadJob` con handles clonados para ejecutar `pread` fuera del lock global.
    pub fn prepare_aio_read_job(
        &self,
        raw_items: Vec<(i32, i64, usize, u64, u64, Option<i64>)>,
    ) -> VfsAioReadJob {
        let fds = self.fds.lock().unwrap_or_else(|e| e.into_inner());
        let items = raw_items
            .into_iter()
            .map(|(fd, offset, nbyte, buf_ptr, result_ptr, pre_error)| {
                let handle = if pre_error.is_none() && nbyte > 0 {
                    fds.get(&fd).map(|e| Arc::clone(&e.handle))
                } else {
                    None
                };
                VfsAioReadItem {
                    handle,
                    offset,
                    nbyte,
                    buf_ptr,
                    result_ptr,
                    pre_error,
                }
            })
            .collect();
        VfsAioReadJob {
            shared: Arc::clone(&self.shared),
            items,
        }
    }

    /// Cierra un descriptor abierto en el VFS.
    pub fn close(&mut self, fd: i32) -> Result<(), i32> {
        let mut fds = self.fds.lock().unwrap_or_else(|e| e.into_inner());
        if fds.remove(&fd).is_some() {
            Ok(())
        } else {
            Err(ERRNO_EBADF)
        }
    }

    /// Lee hasta `buf.len()` bytes desde la posicion actual del descriptor.
    pub fn read(&mut self, fd: i32, buf: &mut [u8]) -> Result<usize, i32> {
        let (handle, file_size) = {
            let fds = self.fds.lock().unwrap_or_else(|e| e.into_inner());
            let entry = fds.get(&fd).ok_or(ERRNO_EBADF)?;
            (Arc::clone(&entry.handle), entry.size)
        };
        if buf.is_empty() {
            return Ok(0);
        }
        let mut guard = handle.lock().unwrap_or_else(|e| e.into_inner());
        let n = guard.file.read(buf).map_err(|_| ERRNO_EINVAL)?;
        guard.pos = guard.pos.saturating_add(n as u64);
        if n == 0 && guard.pos >= file_size {
            guard.eof = true;
        }
        self.shared.bytes_read.fetch_add(n as u64, Ordering::Relaxed);
        Ok(n)
    }

    /// Lee desde un desplazamiento absoluto sin alterar la posicion del descriptor (`pread`).
    pub fn pread(&mut self, fd: i32, buf: &mut [u8], offset: u64) -> Result<usize, i32> {
        let handle = {
            let fds = self.fds.lock().unwrap_or_else(|e| e.into_inner());
            Arc::clone(&fds.get(&fd).ok_or(ERRNO_EBADF)?.handle)
        };
        let mut guard = handle.lock().unwrap_or_else(|e| e.into_inner());
        let saved = guard.pos;
        guard
            .file
            .seek(SeekFrom::Start(offset))
            .map_err(|_| ERRNO_EINVAL)?;
        let n = guard.file.read(buf).map_err(|_| ERRNO_EINVAL)?;
        let _ = guard.file.seek(SeekFrom::Start(saved));
        self.shared.bytes_read.fetch_add(n as u64, Ordering::Relaxed);
        Ok(n)
    }

    /// Reposiciona el cursor del descriptor (`lseek`/`fseek`).
    pub fn seek(&mut self, fd: i32, offset: i64, whence: i32) -> Result<u64, i32> {
        let handle = {
            let fds = self.fds.lock().unwrap_or_else(|e| e.into_inner());
            Arc::clone(&fds.get(&fd).ok_or(ERRNO_EBADF)?.handle)
        };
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
        let mut guard = handle.lock().unwrap_or_else(|e| e.into_inner());
        let new_pos = guard.file.seek(from).map_err(|_| ERRNO_EINVAL)?;
        guard.pos = new_pos;
        guard.eof = false;
        Ok(new_pos)
    }

    pub fn tell(&self, fd: i32) -> Result<u64, i32> {
        let handle = {
            let fds = self.fds.lock().unwrap_or_else(|e| e.into_inner());
            Arc::clone(&fds.get(&fd).ok_or(ERRNO_EBADF)?.handle)
        };
        let guard = handle.lock().unwrap_or_else(|e| e.into_inner());
        Ok(guard.pos)
    }

    pub fn is_eof(&self, fd: i32) -> bool {
        let handle = {
            let fds = self.fds.lock().unwrap_or_else(|e| e.into_inner());
            fds.get(&fd).map(|e| Arc::clone(&e.handle))
        };
        match handle {
            Some(h) => h.lock().unwrap_or_else(|e| e.into_inner()).eof,
            None => true,
        }
    }

    /// Obtiene `VfsStatMeta` (incluye `mtime`) para `stat` por ruta invitada.
    pub fn stat_path_meta(&self, guest_path: &str) -> Result<VfsStatMeta, i32> {
        let normalized = guest_path.trim().replace('\\', "/");
        let host_path = self.resolve_guest_path(&normalized).ok_or(ERRNO_ENOENT)?;
        self.shared
            .stat_meta_cached_or_fs(&normalized, &host_path)
            .ok_or(ERRNO_ENOENT)
    }

    /// Obtiene `(size, is_dir)` para `stat` por ruta invitada.
    pub fn stat_path(&self, guest_path: &str) -> Result<(u64, bool), i32> {
        let meta = self.stat_path_meta(guest_path)?;
        Ok((meta.size, meta.is_dir))
    }

    /// Obtiene `VfsStatMeta` (incluye `mtime`) para `fstat` por descriptor abierto.
    pub fn fstat_fd_meta(&self, fd: i32) -> Result<VfsStatMeta, i32> {
        let fds = self.fds.lock().unwrap_or_else(|e| e.into_inner());
        let entry = fds.get(&fd).ok_or(ERRNO_EBADF)?;
        let _ = &entry.guest_path;
        Ok(VfsStatMeta {
            size: entry.size,
            is_dir: false,
            mtime_sec: entry.mtime_sec,
            mtime_nsec: entry.mtime_nsec,
        })
    }

    /// Obtiene `(size, is_dir)` para `fstat` por descriptor abierto.
    pub fn fstat_fd(&self, fd: i32) -> Result<(u64, bool), i32> {
        let meta = self.fstat_fd_meta(fd)?;
        Ok((meta.size, meta.is_dir))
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
        let mut streams = self.streams.lock().unwrap_or_else(|e| e.into_inner());
        streams.insert(stream_id, fd);
        Ok(stream_id)
    }

    pub fn prepare_fopen_job(
        &mut self,
        guest_path: &str,
        mode: &str,
        errno_addr: u64,
    ) -> Result<VfsOpenJob, i32> {
        if Self::mode_requests_write(mode) {
            self.stats.writes_rejected = self.stats.writes_rejected.saturating_add(1);
            return Err(ERRNO_EROFS);
        }
        self.prepare_open_job(guest_path, O_RDONLY, true, true, errno_addr)
    }

    pub fn stream_fd(&self, stream_id: u64) -> Option<i32> {
        let streams = self.streams.lock().unwrap_or_else(|e| e.into_inner());
        streams.get(&stream_id).copied()
    }

    pub fn fclose(&mut self, stream_id: u64) -> Result<(), i32> {
        let fd = {
            let mut streams = self.streams.lock().unwrap_or_else(|e| e.into_inner());
            streams.remove(&stream_id)
        };
        if let Some(fd) = fd {
            self.close(fd)
        } else {
            Err(ERRNO_EBADF)
        }
    }

    // --- API PS5 APR (`sceKernelApr*`, estrictamente solo lectura) ---

    /// Busca un `SceAprFileId` ya resuelto en cache sin tocar disco.
    pub fn apr_lookup_cached(&self, normalized_guest_path: &str) -> Option<(u32, u64)> {
        let reg = self.apr_registry.lock().unwrap_or_else(|e| e.into_inner());
        reg.apr_path_to_id
            .get(normalized_guest_path)
            .and_then(|&id| reg.apr_files.get(&id).map(|e| (id, e.size)))
    }

    /// Registra un hit APR resuelto desde cache.
    pub fn apr_record_cached_hit(&self, normalized_guest_path: &str) {
        self.shared.opens_ok.fetch_add(1, Ordering::Relaxed);
        self.shared.record_opened_path(normalized_guest_path);
    }

    /// Registra un fallo APR resuelto sin tocar disco.
    pub fn apr_record_not_found(&self) {
        self.shared.opens_not_found.fetch_add(1, Ordering::Relaxed);
    }

    /// Construye un `AprResolveJob` para resolver rutas no cacheadas fuera de `Mutex<HleDispatcher>`.
    pub fn prepare_apr_resolve_job(
        &self,
        items: Vec<AprResolveItem>,
        ids_ptr: u64,
        sizes_ptr: u64,
        error_num_ptr: u64,
        initial_errors: u32,
    ) -> AprResolveJob {
        AprResolveJob {
            shared: Arc::clone(&self.shared),
            apr_registry: Arc::clone(&self.apr_registry),
            items,
            ids_ptr,
            sizes_ptr,
            error_num_ptr,
            initial_errors,
        }
    }

    /// Resuelve una ruta invitada (`/app0/...`) a un `SceAprFileId` estable y su tamano.
    /// Nunca crea ni modifica archivos; devuelve `Err(ERRNO_ENOENT)` si no existe.
    pub fn apr_resolve_path(&mut self, guest_path: &str) -> Result<(u32, u64), i32> {
        let normalized = guest_path.trim().replace('\\', "/");
        if let Some((existing_id, size)) = self.apr_lookup_cached(&normalized) {
            self.shared.opens_ok.fetch_add(1, Ordering::Relaxed);
            self.record_opened_path(&normalized);
            return Ok((existing_id, size));
        }
        let Some(host_path) = self.resolve_guest_path(&normalized) else {
            self.shared.opens_not_found.fetch_add(1, Ordering::Relaxed);
            return Err(ERRNO_ENOENT);
        };
        let Some(meta) = self.shared.stat_meta_cached_or_fs(&normalized, &host_path) else {
            self.shared.opens_not_found.fetch_add(1, Ordering::Relaxed);
            return Err(ERRNO_ENOENT);
        };
        let id = {
            let mut reg = self.apr_registry.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(&existing_id) = reg.apr_path_to_id.get(&normalized) {
                existing_id
            } else {
                let id = reg.next_apr_id;
                reg.next_apr_id = reg.next_apr_id.saturating_add(1);
                reg.apr_files.insert(
                    id,
                    AprFileEntry {
                        guest_path: normalized.clone(),
                        host_path,
                        size: meta.size,
                        is_dir: meta.is_dir,
                        mtime_sec: meta.mtime_sec,
                        mtime_nsec: meta.mtime_nsec,
                    },
                );
                reg.apr_path_to_id.insert(normalized.clone(), id);
                id
            }
        };
        self.shared.opens_ok.fetch_add(1, Ordering::Relaxed);
        self.record_opened_path(&normalized);
        Ok((id, meta.size))
    }

    /// Consulta `VfsStatMeta` (incluye `mtime`) de un `SceAprFileId` resuelto.
    pub fn apr_stat_meta(&self, id: u32) -> Result<VfsStatMeta, i32> {
        let reg = self.apr_registry.lock().unwrap_or_else(|e| e.into_inner());
        let entry = reg.apr_files.get(&id).ok_or(ERRNO_ENOENT)?;
        Ok(VfsStatMeta {
            size: entry.size,
            is_dir: entry.is_dir,
            mtime_sec: entry.mtime_sec,
            mtime_nsec: entry.mtime_nsec,
        })
    }

    /// Consulta metadatos `(size, is_dir)` de un `SceAprFileId` resuelto.
    pub fn apr_stat(&self, id: u32) -> Result<(u64, bool), i32> {
        let meta = self.apr_stat_meta(id)?;
        Ok((meta.size, meta.is_dir))
    }

    /// Lee `buf.len()` bytes desde `offset` en un archivo APR (solo lectura).
    pub fn apr_read_at(&mut self, id: u32, offset: u64, buf: &mut [u8]) -> Result<usize, i32> {
        let host_path = {
            let reg = self.apr_registry.lock().unwrap_or_else(|e| e.into_inner());
            reg.apr_files
                .get(&id)
                .ok_or(ERRNO_ENOENT)?
                .host_path
                .clone()
        };
        let mut file = File::open(&host_path).map_err(|_| ERRNO_ENOENT)?;
        file.seek(SeekFrom::Start(offset)).map_err(|_| ERRNO_EINVAL)?;
        let mut total = 0usize;
        while total < buf.len() {
            let n = file.read(&mut buf[total..]).map_err(|_| ERRNO_EINVAL)?;
            if n == 0 {
                break;
            }
            total += n;
        }
        self.shared
            .bytes_read
            .fetch_add(total as u64, Ordering::Relaxed);
        Ok(total)
    }

    /// Inicializa o reinicia un `AprCommandBuffer` invitado.
    pub fn apr_cmdbuf_reset(&mut self, cmd_buf_addr: u64) {
        if cmd_buf_addr == 0 {
            return;
        }
        let entry = self.apr_cmd_buffers.entry(cmd_buf_addr).or_default();
        entry.cmds.clear();
    }

    /// Destruye el estado interno asociado a un `AprCommandBuffer` invitado.
    pub fn apr_cmdbuf_destroy(&mut self, cmd_buf_addr: u64) {
        self.apr_cmd_buffers.remove(&cmd_buf_addr);
    }

    /// Configura el buffer de respaldo del `AprCommandBuffer` (`sceAmprCommandBufferSetBuffer`).
    pub fn apr_cmdbuf_set_buffer(&mut self, cmd_buf_addr: u64, buffer_addr: u64, size: usize) {
        if cmd_buf_addr == 0 {
            return;
        }
        let entry = self.apr_cmd_buffers.entry(cmd_buf_addr).or_default();
        entry.buffer_addr = buffer_addr;
        entry.buffer_size = size;
        entry.cmds.clear();
    }

    /// Consulta el tamano configurado del `AprCommandBuffer`.
    pub fn apr_cmdbuf_size(&self, cmd_buf_addr: u64) -> usize {
        self.apr_cmd_buffers
            .get(&cmd_buf_addr)
            .map(|e| e.buffer_size)
            .unwrap_or(0)
    }

    /// Numero de comandos actualmente encolados en el `AprCommandBuffer`.
    pub fn apr_cmdbuf_num_commands(&self, cmd_buf_addr: u64) -> usize {
        self.apr_cmd_buffers
            .get(&cmd_buf_addr)
            .map(|e| e.cmds.len())
            .unwrap_or(0)
    }

    /// Encola una operacion de lectura solo lectura desde `SceAprFileId`.
    pub fn apr_cmdbuf_push_read(&mut self, cmd_buf_addr: u64, cmd: AprReadCmd) {
        if cmd_buf_addr == 0 {
            return;
        }
        let entry = self.apr_cmd_buffers.entry(cmd_buf_addr).or_default();
        entry.cmds.push(AprCmd::Read(cmd));
    }

    /// Encola una escritura de 64 bits en memoria invitada (`sceAmprCommandBufferWriteAddress*`).
    /// Se ejecuta en orden al enviar el command buffer para senalar lecturas completadas.
    pub fn apr_cmdbuf_push_write_u64(&mut self, cmd_buf_addr: u64, dst_addr: u64, value: u64) {
        if cmd_buf_addr == 0 || dst_addr == 0 {
            return;
        }
        let entry = self.apr_cmd_buffers.entry(cmd_buf_addr).or_default();
        entry.cmds.push(AprCmd::WriteU64 { dst_addr, value });
    }

    /// Devuelve el total de bytes leidos combinando POSIX sincrono y trabajos APR split-lock.
    pub fn total_bytes_read(&self) -> u64 {
        self.stats
            .bytes_read
            .saturating_add(self.shared.bytes_read.load(Ordering::Relaxed))
            .saturating_add(self.apr_bytes_read.load(Ordering::Relaxed))
    }

    /// Extrae y resuelve `SceAprFileId -> host_path` bajo lock para ejecutar la E/S fuera de
    /// `Mutex<HleDispatcher>` mediante `AprExecuteJob`.
    pub fn apr_cmdbuf_take_job(
        &mut self,
        cmd_buf_addr: u64,
        out_res: u64,
        out_id: u64,
        submit_id: u32,
    ) -> Option<AprExecuteJob> {
        let cmds: Vec<AprCmd> = self
            .apr_cmd_buffers
            .get_mut(&cmd_buf_addr)
            .map(|st| std::mem::take(&mut st.cmds))
            .unwrap_or_default();
        if cmds.is_empty() {
            return None;
        }
        let reg = self.apr_registry.lock().unwrap_or_else(|e| e.into_inner());
        let resolved = cmds
            .into_iter()
            .map(|item| match item {
                AprCmd::Read(cmd) => ResolvedAprCmd::Read {
                    host_path: reg.apr_files.get(&cmd.file_id).map(|e| e.host_path.clone()),
                    dst_addr: cmd.dst_addr,
                    len: cmd.len,
                    file_offset: cmd.file_offset,
                },
                AprCmd::WriteU64 { dst_addr, value } => {
                    ResolvedAprCmd::WriteU64 { dst_addr, value }
                }
            })
            .collect();
        drop(reg);
        Some(AprExecuteJob {
            cmds: resolved,
            apr_bytes_read: Arc::clone(&self.apr_bytes_read),
            out_res,
            out_id,
            submit_id,
        })
    }

    /// Extrae y ejecuta en orden los comandos pendientes de un `AprCommandBuffer`:
    /// lecturas estrictamente solo lectura y escrituras de marcador en memoria invitada.
    ///
    /// # Safety
    /// Los `dst_addr` registrados en los comandos deben ser buffers escribibles del invitado.
    pub unsafe fn apr_cmdbuf_execute(&mut self, cmd_buf_addr: u64) -> Result<usize, i32> {
        let Some(job) = self.apr_cmdbuf_take_job(cmd_buf_addr, 0, 0, 0) else {
            return Ok(0);
        };
        let (sce_rc, bytes_read) = job.execute_with_bytes();
        if sce_rc == 0 {
            Ok(bytes_read as usize)
        } else {
            Err((sce_rc & 0xFFFF) as i32)
        }
    }
}

/// Escribe un `struct stat` (FreeBSD / PS5 Orbis `SceKernelStat`, 120 bytes) en memoria invitada.
///
/// # Safety
/// `out_ptr` debe ser no nulo y apuntar a al menos 120 bytes escribibles.
pub unsafe fn write_orbis_stat(
    out_ptr: u64,
    size: u64,
    is_dir: bool,
    mtime_sec: i64,
    mtime_nsec: i64,
) {
    if out_ptr == 0 || !crate::guest_heap::ensure_guest_range_writable(out_ptr, 120) {
        return;
    }
    let (sec, nsec) = if mtime_sec == 0 && mtime_nsec == 0 {
        (FALLBACK_MTIME_SEC, 0)
    } else {
        (mtime_sec, mtime_nsec)
    };
    let base = out_ptr as usize as *mut u8;
    std::ptr::write_bytes(base, 0, 120);
    // st_mode en +0x08: S_IFDIR | 0555 o S_IFREG | 0444 (estrictamente solo lectura).
    let mode: u16 = if is_dir { 0o040555 } else { 0o100444 };
    std::ptr::write_unaligned(base.add(0x08) as *mut u16, mode);
    // st_nlink en +0x0A
    std::ptr::write_unaligned(base.add(0x0A) as *mut u16, 1u16);
    // st_atim (+0x18/+0x20), st_mtim (+0x28/+0x30), st_ctim (+0x38/+0x40), st_birthtim (+0x68/+0x70)
    for off in [0x18usize, 0x28, 0x38, 0x68] {
        std::ptr::write_unaligned(base.add(off) as *mut i64, sec);
        std::ptr::write_unaligned(base.add(off + 8) as *mut i64, nsec);
    }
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
