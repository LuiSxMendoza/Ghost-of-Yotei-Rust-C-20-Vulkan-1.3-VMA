//! Cobertura HLE para `libkernel` (109 NIDs de `eboot.bin` + 63 NIDs adicionales
//! importados por `sce_module/libc.prx` + variantes POSIX/PS5 de Fase 5).
//!
//! Resolucion de NIDs SHA-1:
//! Cada NID de PS5 se deriva tomando los primeros 8 bytes little-endian de
//! `SHA-1(nombre_simbolo || 518D64A635DED8C1E6B039B1C3E55230)`, desplazando
//! 2 bits a la izquierda y codificando 11 caracteres en base64 URL (`+-`).
//!
//! Handlers reales implementados en Fase 5:
//! - Memoria virtual/directa/flexible respaldada por `GuestAllocator`.
//! - Sincronizacion real (`scePthreadMutex*`, `pthread_mutex_*`, `rwlock`,
//!   `cond`, `once`, `key_create/delete/getspecific/setspecific`, `self`, `getname`).
//! - Reloj monotono y temporizacion (`sceKernelGetProcessTime`, `clock_gettime`,
//!   `gettimeofday`, `sceKernelGetTscFrequency`, `usleep`, `nanosleep`).
//! - TLS dinamico (`__tls_get_addr` -> `dtv[module_id] + offset`), `__error`
//!   y `sceKernelGetProcParam`.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::dispatcher::{HleDispatcher, HleRuntimeState, HleStubEntry, stub_return_zero};
use crate::guest_heap::{ensure_guest_range_readable, ensure_guest_range_writable};
use crate::sync::{
    MutexKind, PendingBlockingOp, SCE_KERNEL_ERROR_EINVAL, SCE_KERNEL_ERROR_ESRCH, SCE_OK,
    resolve_sync_object_key,
};
use crate::vfs::{
    ERRNO_EINVAL, SCE_KERNEL_ERROR_ENOENT, SCE_KERNEL_ERROR_EROFS, errno_to_sce, write_orbis_stat,
};

const MODULE: &str = "libkernel";

/// Frecuencia TSC simulada para PS5 (3.5 GHz nominal, 3.5e9 ticks/s).
const PS5_TSC_FREQ_HZ: u64 = 3_500_000_000;

// ---------------------------------------------------------------------------
// Memoria directa, flexible y mmap respaldados por GuestAllocator
// ---------------------------------------------------------------------------

fn hle_get_direct_memory_size(state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    state.direct_memory_total_bytes
}

/// `sceKernelAllocateDirectMemory(searchStart, searchEnd, len, alignment, memType, physAddrOut)`
fn hle_allocate_direct_memory(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let len = args.get(2).copied().unwrap_or(0x1_0000);
    let align = args.get(3).copied().unwrap_or(0x1_0000);
    let phys_out = args.get(5).copied().unwrap_or(0);
    let offset = state.guest_heap.alloc_direct_phys_offset(len, align);
    if phys_out != 0 {
        unsafe {
            std::ptr::write_unaligned(phys_out as usize as *mut u64, offset);
        }
    }
    0
}

/// `sceKernelMapNamedDirectMemory(addrInOut, len, prot, flags, directStart, maxPageSize, name)`
fn hle_map_direct_memory(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let addr_in_out = args.first().copied().unwrap_or(0);
    let len = args.get(1).copied().unwrap_or(0x1_0000) as usize;
    // Respetar `maxPageSize` cuando el invitado solicita alineacion de pagina grande (ej. 2 MiB en NCA/audio).
    let req_page_size = args.get(5).copied().unwrap_or(0) as usize;
    let align = if req_page_size.is_power_of_two() && (0x1_0000..=0x20_0000).contains(&req_page_size) {
        req_page_size
    } else {
        0x1_0000
    };
    let mapped = state.guest_heap.map_region(len, align);
    if mapped == 0 {
        return 0x8002_000Cu64; // SCE_KERNEL_ERROR_ENOMEM
    }
    if addr_in_out != 0 {
        unsafe {
            std::ptr::write_unaligned(addr_in_out as usize as *mut u64, mapped);
        }
    }
    0
}

/// `sceKernelMapFlexibleMemory(addrInOut, len, prot, flags)` y
/// `sceKernelMapNamedFlexibleMemory(addrInOut, len, prot, flags, name)`.
fn hle_map_flexible_memory(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let addr_in_out = args.first().copied().unwrap_or(0);
    let len = args.get(1).copied().unwrap_or(0x1000) as usize;
    let mapped = state.guest_heap.map_region(len, 0x4000);
    if mapped == 0 {
        return 0x8002_000Cu64;
    }
    if addr_in_out != 0 {
        unsafe {
            std::ptr::write_unaligned(addr_in_out as usize as *mut u64, mapped);
        }
    }
    0
}

/// POSIX `mmap(addr, len, prot, flags, fd, offset) -> void*`.
fn hle_mmap(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let len = args.get(1).copied().unwrap_or(0x1000) as usize;
    let mapped = state.guest_heap.map_region(len, 0x1000);
    if mapped == 0 {
        u64::MAX // MAP_FAILED
    } else {
        mapped
    }
}

/// `sceKernelConfiguredFlexibleMemorySize(size_t* sizeOut)`.
fn hle_configured_flexible_memory_size(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let size_out = args.first().copied().unwrap_or(0);
    if size_out != 0 {
        let flexible_bytes: u64 = 512 * 1024 * 1024;
        unsafe {
            std::ptr::write_unaligned(size_out as usize as *mut u64, flexible_bytes);
        }
    }
    0
}

/// `sceKernelBatchMap(const SceKernelBatchMapEntry* entries, int numEntries, int* numEntriesOut)`
/// y `sceKernelBatchMap2(...)`.
///
/// Cada `SceKernelBatchMapEntry` en PS4/PS5 ocupa 32 bytes:
///   +0x00: void* start
///   +0x08: off_t offset (en DirectMemory)
///   +0x10: size_t length
///   +0x18: uint8_t protection, +0x19: uint8_t type, +0x1C: uint32_t operation
/// Operacion 0 = MAP_DIRECT, 3 = MAP_FLEXIBLE, 1 = UNMAP.
fn hle_batch_map(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let entries_ptr = args.first().copied().unwrap_or(0);
    let raw_count = args.get(1).copied().unwrap_or(0) as i32;
    let count = if raw_count > 0 {
        (raw_count as usize).min(65_536)
    } else {
        0
    };
    let count_out_ptr = args.get(2).copied().unwrap_or(0);
    let mut processed: i32 = 0;
    let mut rc: u64 = 0;

    if entries_ptr != 0 && count > 0 {
        for i in 0..count {
            let entry_addr = entries_ptr.wrapping_add((i as u64) * 32);
            if !crate::guest_heap::ensure_guest_range_readable(entry_addr, 32) {
                rc = 0x8002_000Eu64; // SCE_KERNEL_ERROR_EFAULT
                break;
            }
            let (start, length, op) = unsafe {
                let p = entry_addr as usize as *const u8;
                let start = std::ptr::read_unaligned(p.add(0x00).cast::<u64>());
                let length = std::ptr::read_unaligned(p.add(0x10).cast::<u64>());
                let op = std::ptr::read_unaligned(p.add(0x1C).cast::<u32>());
                (start, length, op)
            };
            if (op == 0 || op == 3) && length > 0 {
                // Mapea en la direccion fija solicitada (p. ej. 0x10_0000_0000 o 0x90_0000_0000).
                if state.guest_heap.map_fixed_region(start, length as usize) == 0 {
                    rc = 0x8002_000Cu64; // SCE_KERNEL_ERROR_ENOMEM
                    break;
                }
            } else if op == 1 && start != 0 {
                let _ = state.guest_heap.unmap_range(start, length as usize);
            }
            processed += 1;
        }
    }
    if count_out_ptr != 0 && crate::guest_heap::ensure_guest_range_writable(count_out_ptr, 4) {
        unsafe {
            std::ptr::write_unaligned(count_out_ptr as usize as *mut i32, processed);
        }
    }
    rc
}

/// `munmap(addr, len)` / `sceKernelMunmap(addr, len)`.
fn hle_munmap(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let addr = args.first().copied().unwrap_or(0);
    let len = args.get(1).copied().unwrap_or(0) as usize;
    let _ = state.guest_heap.unmap_range(addr, len);
    0
}

// ---------------------------------------------------------------------------
// Handles, proc param, errno y TLS dinamico (`__tls_get_addr`)
// ---------------------------------------------------------------------------

fn hle_error(state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    state.current_errno_addr()
}

fn hle_get_proc_param(state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    state.guest_heap.proc_param_addr()
}

/// `__tls_get_addr(const TlsIndex* ti)`: resuelve `dtv[ti->module_id] + ti->offset`.
/// El struct `TlsIndex` en x86-64 SysV ocupa 16 bytes: `{ u64 module_id, u64 offset }`.
fn hle_tls_get_addr(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let ti_ptr = args.first().copied().unwrap_or(0);
    if ti_ptr == 0 {
        return state.resolve_tls_addr(1, 0);
    }
    let (module_id, offset) = unsafe {
        let p = ti_ptr as usize as *const u64;
        (std::ptr::read_unaligned(p), std::ptr::read_unaligned(p.add(1)))
    };
    state.resolve_tls_addr(module_id, offset)
}

// ---------------------------------------------------------------------------
// Relojes, TSC y temporizacion
// ---------------------------------------------------------------------------

fn hle_get_process_time(state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    state.elapsed_micros()
}

fn hle_get_tsc_frequency(_state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    PS5_TSC_FREQ_HZ
}

/// `sceKernelReadTsc()`: contador monotono en ticks (~3.5 GHz).
fn hle_read_tsc(state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    state.elapsed_micros().saturating_mul(3_500)
}

// ---------------------------------------------------------------------------
// VFS estrictamente solo lectura (`/app0/` -> `game_root_dir`) en `libkernel`
// ---------------------------------------------------------------------------

const MAX_PATH_LEN: usize = 4096;

unsafe fn read_guest_cstr(ptr: u64) -> String {
    if ptr == 0 {
        return String::new();
    }
    let mut buf = Vec::new();
    let p = ptr as usize as *const u8;
    for i in 0..MAX_PATH_LEN {
        let b = *p.add(i);
        if b == 0 {
            break;
        }
        buf.push(b);
    }
    String::from_utf8_lossy(&buf).into_owned()
}

/// `sceKernelOpen(path, flags, mode)`: abre en solo lectura bajo `/app0/`.
/// Cualquier flag de escritura se rechaza con `SCE_KERNEL_ERROR_EROFS`.
fn hle_kernel_open(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let path_ptr = args.first().copied().unwrap_or(0);
    let flags = args.get(1).copied().unwrap_or(0) as u32;
    if path_ptr == 0 {
        return SCE_KERNEL_ERROR_EINVAL;
    }
    let path = unsafe { read_guest_cstr(path_ptr) };
    match state.vfs.prepare_open_job(&path, flags, false, false, 0) {
        Ok(job) => {
            state.pending_blocking_op = Some(PendingBlockingOp::VfsOpen(job));
            0
        }
        Err(errno) => errno_to_sce(errno),
    }
}

/// `_open(path, flags, mode)` (POSIX usado por `libc.prx` LLE): devuelve `fd` o `-1` con `errno`.
fn hle_posix_open(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let path_ptr = args.first().copied().unwrap_or(0);
    let flags = args.get(1).copied().unwrap_or(0) as u32;
    if path_ptr == 0 {
        state.set_errno(ERRNO_EINVAL);
        return u64::MAX;
    }
    let path = unsafe { read_guest_cstr(path_ptr) };
    let errno_addr = state.current_errno_addr();
    match state
        .vfs
        .prepare_open_job(&path, flags, true, false, errno_addr)
    {
        Ok(job) => {
            state.pending_blocking_op = Some(PendingBlockingOp::VfsOpen(job));
            0
        }
        Err(errno) => {
            state.set_errno(errno);
            u64::MAX
        }
    }
}

fn hle_kernel_close(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let fd = args.first().copied().unwrap_or(0) as i32;
    match state.vfs.close(fd) {
        Ok(()) => 0,
        Err(errno) => errno_to_sce(errno),
    }
}

fn hle_posix_close(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let fd = args.first().copied().unwrap_or(0) as i32;
    match state.vfs.close(fd) {
        Ok(()) => 0,
        Err(errno) => {
            state.set_errno(errno);
            u64::MAX
        }
    }
}

fn hle_kernel_read(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let fd = args.first().copied().unwrap_or(0) as i32;
    let buf = args.get(1).copied().unwrap_or(0);
    let nbytes = args.get(2).copied().unwrap_or(0) as usize;
    if buf == 0 {
        return SCE_KERNEL_ERROR_EINVAL;
    }
    match state
        .vfs
        .prepare_read_job(fd, buf, nbytes, 1, false, false, 0)
    {
        Ok(job) => {
            if nbytes == 0 {
                return 0;
            }
            state.pending_blocking_op = Some(PendingBlockingOp::VfsRead(job));
            0
        }
        Err(errno) => errno_to_sce(errno),
    }
}

fn hle_posix_read(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let fd = args.first().copied().unwrap_or(0) as i32;
    let buf = args.get(1).copied().unwrap_or(0);
    let nbytes = args.get(2).copied().unwrap_or(0) as usize;
    if buf == 0 {
        state.set_errno(ERRNO_EINVAL);
        return u64::MAX;
    }
    let errno_addr = state.current_errno_addr();
    match state
        .vfs
        .prepare_read_job(fd, buf, nbytes, 1, false, true, errno_addr)
    {
        Ok(job) => {
            if nbytes == 0 {
                return 0;
            }
            state.pending_blocking_op = Some(PendingBlockingOp::VfsRead(job));
            0
        }
        Err(errno) => {
            state.set_errno(errno);
            u64::MAX
        }
    }
}

/// `sceKernelWrite`: permite descartar `stdout`/`stderr` (`fd` 1 y 2) pero rechaza
/// toda escritura a archivos con `SCE_KERNEL_ERROR_EROFS`.
fn hle_kernel_write(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let fd = args.first().copied().unwrap_or(0) as i32;
    let nbytes = args.get(2).copied().unwrap_or(0);
    if fd == 1 || fd == 2 {
        return nbytes;
    }
    let _ = state.vfs.reject_write();
    SCE_KERNEL_ERROR_EROFS
}

fn hle_posix_write(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let fd = args.first().copied().unwrap_or(0) as i32;
    let nbytes = args.get(2).copied().unwrap_or(0);
    if fd == 1 || fd == 2 {
        return nbytes;
    }
    let err = state.vfs.reject_write();
    state.set_errno(err);
    u64::MAX
}

fn hle_kernel_lseek(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let fd = args.first().copied().unwrap_or(0) as i32;
    let offset = args.get(1).copied().unwrap_or(0) as i64;
    let whence = args.get(2).copied().unwrap_or(0) as i32;
    match state.vfs.seek(fd, offset, whence) {
        Ok(pos) => pos,
        Err(errno) => errno_to_sce(errno),
    }
}

fn hle_posix_lseek(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let fd = args.first().copied().unwrap_or(0) as i32;
    let offset = args.get(1).copied().unwrap_or(0) as i64;
    let whence = args.get(2).copied().unwrap_or(0) as i32;
    match state.vfs.seek(fd, offset, whence) {
        Ok(pos) => pos,
        Err(errno) => {
            state.set_errno(errno);
            u64::MAX
        }
    }
}

fn hle_kernel_stat(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let path_ptr = args.first().copied().unwrap_or(0);
    let sb = args.get(1).copied().unwrap_or(0);
    if path_ptr == 0 || sb == 0 {
        return SCE_KERNEL_ERROR_EINVAL;
    }
    let path = unsafe { read_guest_cstr(path_ptr) };
    match state.vfs.stat_meta_cached_or_job(&path, sb) {
        Ok(Some(meta)) => {
            unsafe {
                write_orbis_stat(sb, meta.size, meta.is_dir, meta.mtime_sec, meta.mtime_nsec)
            };
            0
        }
        Ok(None) => SCE_KERNEL_ERROR_ENOENT,
        Err(job) => {
            state.pending_blocking_op = Some(PendingBlockingOp::VfsStat(job));
            0
        }
    }
}

fn hle_kernel_fstat(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let fd = args.first().copied().unwrap_or(0) as i32;
    let sb = args.get(1).copied().unwrap_or(0);
    if sb == 0 {
        return SCE_KERNEL_ERROR_EINVAL;
    }
    match state.vfs.fstat_fd_meta(fd) {
        Ok(meta) => {
            unsafe {
                write_orbis_stat(sb, meta.size, meta.is_dir, meta.mtime_sec, meta.mtime_nsec)
            };
            0
        }
        Err(errno) => errno_to_sce(errno),
    }
}

/// Rechaza operaciones mutadoras sobre el sistema de archivos con `SCE_KERNEL_ERROR_EROFS`.
fn hle_kernel_reject_write(state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    let _ = state.vfs.reject_write();
    SCE_KERNEL_ERROR_EROFS
}

// --- API PS5 APR (`sceKernelApr*`, solo lectura estricta sobre `/app0/`) ---

const SCE_APR_INVALID_FILE_ID: u32 = u32::MAX;

fn join_apr_prefix_path(prefix: Option<&str>, path: &str) -> String {
    match prefix {
        Some(pfx) if !pfx.is_empty() => {
            if path.starts_with('/') {
                path.to_owned()
            } else {
                format!("{}/{}", pfx.trim_end_matches('/'), path.trim_start_matches('/'))
            }
        }
        _ => path.to_owned(),
    }
}

fn hle_apr_resolve_common(
    state: &mut HleRuntimeState,
    paths_ptr: u64,
    num: u32,
    prefix_ptr: u64,
    ids_ptr: u64,
    sizes_ptr: u64,
    error_num_ptr: u64,
) -> u64 {
    if paths_ptr == 0 || ids_ptr == 0 {
        return SCE_KERNEL_ERROR_EINVAL;
    }
    let prefix = if prefix_ptr != 0 {
        Some(unsafe { read_guest_cstr(prefix_ptr) })
    } else {
        None
    };
    let mut errors: u32 = 0;
    let mut uncached: Vec<crate::vfs::AprResolveItem> = Vec::new();
    let count = (num as usize).min(4096);
    for i in 0..count {
        let cstr_ptr = unsafe {
            std::ptr::read_unaligned((paths_ptr as usize as *const u64).add(i))
        };
        let raw_path = if cstr_ptr != 0 {
            unsafe { read_guest_cstr(cstr_ptr) }
        } else {
            String::new()
        };
        let full_path = join_apr_prefix_path(prefix.as_deref(), &raw_path);
        let normalized = full_path.trim().replace('\\', "/");
        if let Some((id, size)) = state.vfs.apr_lookup_cached(&normalized) {
            state.vfs.apr_record_cached_hit(&normalized);
            unsafe {
                std::ptr::write_unaligned((ids_ptr as usize as *mut u32).add(i), id);
                if sizes_ptr != 0 {
                    std::ptr::write_unaligned((sizes_ptr as usize as *mut u64).add(i), size);
                }
            }
        } else if let Some(host_path) = state.vfs.resolve_guest_path(&normalized) {
            uncached.push(crate::vfs::AprResolveItem {
                index: i,
                normalized_path: normalized,
                host_path,
            });
        } else {
            state.vfs.apr_record_not_found();
            errors = errors.saturating_add(1);
            unsafe {
                std::ptr::write_unaligned(
                    (ids_ptr as usize as *mut u32).add(i),
                    SCE_APR_INVALID_FILE_ID,
                );
                if sizes_ptr != 0 {
                    std::ptr::write_unaligned((sizes_ptr as usize as *mut u64).add(i), 0u64);
                }
            }
        }
    }
    if !uncached.is_empty() {
        let job = state
            .vfs
            .prepare_apr_resolve_job(uncached, ids_ptr, sizes_ptr, error_num_ptr, errors);
        state.pending_blocking_op = Some(PendingBlockingOp::AprResolve(job));
        return SCE_OK;
    }
    if error_num_ptr != 0 {
        unsafe {
            std::ptr::write_unaligned(error_num_ptr as usize as *mut u32, errors);
        }
    }
    if errors == 0 {
        SCE_OK
    } else {
        SCE_KERNEL_ERROR_ENOENT
    }
}

fn hle_apr_resolve_filepaths_to_ids(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    hle_apr_resolve_common(
        state,
        args.first().copied().unwrap_or(0),
        args.get(1).copied().unwrap_or(0) as u32,
        0,
        args.get(2).copied().unwrap_or(0),
        0,
        args.get(3).copied().unwrap_or(0),
    )
}

fn hle_apr_resolve_filepaths_to_ids_and_sizes(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    hle_apr_resolve_common(
        state,
        args.first().copied().unwrap_or(0),
        args.get(1).copied().unwrap_or(0) as u32,
        0,
        args.get(2).copied().unwrap_or(0),
        args.get(3).copied().unwrap_or(0),
        args.get(4).copied().unwrap_or(0),
    )
}

fn hle_apr_resolve_filepaths_with_prefix_to_ids(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    hle_apr_resolve_common(
        state,
        args.first().copied().unwrap_or(0),
        args.get(1).copied().unwrap_or(0) as u32,
        args.get(2).copied().unwrap_or(0),
        args.get(3).copied().unwrap_or(0),
        0,
        args.get(4).copied().unwrap_or(0),
    )
}

fn hle_apr_resolve_filepaths_with_prefix_to_ids_and_sizes(
    state: &mut HleRuntimeState,
    args: &[u64],
) -> u64 {
    hle_apr_resolve_common(
        state,
        args.first().copied().unwrap_or(0),
        args.get(1).copied().unwrap_or(0) as u32,
        args.get(2).copied().unwrap_or(0),
        args.get(3).copied().unwrap_or(0),
        args.get(4).copied().unwrap_or(0),
        args.get(5).copied().unwrap_or(0),
    )
}

fn hle_apr_get_file_stat(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let id = args.first().copied().unwrap_or(u64::from(SCE_APR_INVALID_FILE_ID)) as u32;
    let sb = args.get(1).copied().unwrap_or(0);
    if sb == 0 {
        return SCE_KERNEL_ERROR_EINVAL;
    }
    match state.vfs.apr_stat_meta(id) {
        Ok(meta) => {
            unsafe {
                write_orbis_stat(sb, meta.size, meta.is_dir, meta.mtime_sec, meta.mtime_nsec)
            };
            SCE_OK
        }
        Err(errno) => errno_to_sce(errno),
    }
}

fn hle_apr_get_file_size(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let id = args.first().copied().unwrap_or(u64::from(SCE_APR_INVALID_FILE_ID)) as u32;
    let out_size = args.get(1).copied().unwrap_or(0);
    if out_size == 0 {
        return SCE_KERNEL_ERROR_EINVAL;
    }
    match state.vfs.apr_stat(id) {
        Ok((size, _)) => {
            unsafe {
                std::ptr::write_unaligned(out_size as usize as *mut u64, size);
            }
            SCE_OK
        }
        Err(errno) => errno_to_sce(errno),
    }
}

fn hle_apr_submit_common(
    state: &mut HleRuntimeState,
    cmd_buf: u64,
    out_res: u64,
    out_id: u64,
) -> u64 {
    // Fase 20 (split-lock APR): reservamos `submit_id` y resolvemos rutas bajo lock,
    // y delegamos validacion de memoria + E/S de disco + copia/escrituras a
    // `PendingBlockingOp::AprExecute` fuera de `Mutex<HleDispatcher>`.
    let valid_res = out_res != 0 && crate::guest_heap::ensure_guest_range_writable(out_res, 12);
    let valid_id = out_id != 0 && crate::guest_heap::ensure_guest_range_writable(out_id, 4);
    let dst_res = if valid_res { out_res } else { 0 };
    let dst_id = if valid_id { out_id } else { 0 };
    let submit_id = if valid_id {
        state.alloc_handle() as u32
    } else {
        0
    };
    if let Some(job) = state.vfs.apr_cmdbuf_take_job(cmd_buf, dst_res, dst_id, submit_id) {
        state.pending_blocking_op = Some(PendingBlockingOp::AprExecute(job));
        return SCE_OK;
    }
    // Camino rapido sin doble lock cuando el command buffer no tiene comandos pendientes.
    if dst_res != 0 {
        unsafe {
            let p = dst_res as usize as *mut u32;
            std::ptr::write_unaligned(p.add(0), 0u32);
            std::ptr::write_unaligned(p.add(1), 0u32);
            std::ptr::write_unaligned(p.add(2), 0u32);
        }
    }
    if dst_id != 0 {
        unsafe {
            std::ptr::write_unaligned(dst_id as usize as *mut u32, submit_id);
        }
    }
    SCE_OK
}

fn hle_apr_submit_command_buffer(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let cmd_buf = args.first().copied().unwrap_or(0);
    hle_apr_submit_common(state, cmd_buf, 0, 0)
}

fn hle_apr_submit_command_buffer_and_get_id(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    // Firma PS5: `sceKernelAprSubmitCommandBufferAndGetId(const SceAprCommandBuffer* buf, SceAprSubmitPriority prio, SceAprSubmitId* out_id)`.
    let cmd_buf = args.first().copied().unwrap_or(0);
    let out_id = args.get(2).copied().unwrap_or(0);
    hle_apr_submit_common(state, cmd_buf, 0, out_id)
}

fn hle_apr_submit_command_buffer_and_get_result(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    // Firma PS5: `sceKernelAprSubmitCommandBufferAndGetResult(const SceAprCommandBuffer* buf, SceAprSubmitPriority prio, SceAprResultBuffer* out_res, SceAprSubmitId* out_id)`.
    let cmd_buf = args.first().copied().unwrap_or(0);
    let out_res = args.get(2).copied().unwrap_or(0);
    let out_id = args.get(3).copied().unwrap_or(0);
    hle_apr_submit_common(state, cmd_buf, out_res, out_id)
}

fn hle_apr_wait_command_buffer(_state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    // En PS5 `sceKernelAprWaitCommandBuffer(SceAprSubmitId id)` recibe un unico argumento
    // entero (el ID de envio). No se debe desreferenciar `args[1]` (RSI contiene basura).
    SCE_OK
}

fn hle_posix_reject_write(state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    let err = state.vfs.reject_write();
    state.set_errno(err);
    u64::MAX
}

/// `scePthreadCreate(thread_out, attr, entry, arg, name)`:
/// Asigna un `guest_tid` unico, registra el nombre y, si los hilos reales estan
/// habilitados (`--threads`), lanza un hilo Win32 real a traves de `GuestThreadManager`
/// con su propia pila invitada, `TlsContext`/DTV clonado y estado `VehGuard` `thread_local`.
fn hle_pthread_create(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    state.spawned_thread_requests = state.spawned_thread_requests.saturating_add(1);
    let out_ptr = args.first().copied().unwrap_or(0);
    let attr_ptr = args.get(1).copied().unwrap_or(0);
    let entry_rip = args.get(2).copied().unwrap_or(0);
    let thread_arg = args.get(3).copied().unwrap_or(0);
    let name_ptr = args.get(4).copied().unwrap_or(0);

    let tid = state.sync.alloc_guest_tid();
    let name = if name_ptr != 0 {
        unsafe { read_guest_cstr(name_ptr) }
    } else {
        format!("yotei_worker_{}", state.spawned_thread_requests)
    };
    state.sync.register_thread_name(tid, name.clone());

    // Escribimos `*thread_out = tid` ANTES de arrancar el hilo Win32 para evitar
    // carreras si el hilo hijo inspecciona la variable compartida de su handle.
    if out_ptr != 0 {
        unsafe {
            std::ptr::write_unaligned(out_ptr as usize as *mut u64, tid);
        }
    }

    if state.sync.threads_enabled() && entry_rip != 0 {
        let hooks = state.sync.host_hooks();
        if let Some(spawn_fn) = hooks.spawn_fn {
            let attr_key = resolve_sync_object_key(attr_ptr);
            let stack_size = state.sync.get_attr_stack_size(attr_key) as u64;
            let c_name = std::ffi::CString::new(name).ok();
            let c_name_ptr = c_name
                .as_ref()
                .map(|s| s.as_ptr())
                .unwrap_or(std::ptr::null());
            // Convencion C de `GuestThreadManager::ffi_spawn_callback`: `0` = exito, `< 0` = error.
            let rc = unsafe {
                spawn_fn(
                    tid,
                    entry_rip,
                    thread_arg,
                    stack_size,
                    c_name_ptr,
                    hooks.user_ctx,
                )
            };
            if rc == 0 {
                state
                    .sync
                    .real_threads_spawned
                    .fetch_add(1, Ordering::Relaxed);
            }
        }
    }
    if out_ptr != 0 { SCE_OK } else { tid }
}

fn hle_clock_gettime(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let clock_id = args.first().copied().unwrap_or(0);
    let tp_ptr = args.get(1).copied().unwrap_or(0);
    if tp_ptr != 0 {
        let (sec, nsec) = if clock_id == 0 {
            // CLOCK_REALTIME
            match SystemTime::now().duration_since(UNIX_EPOCH) {
                Ok(d) => (d.as_secs() as i64, d.subsec_nanos() as i64),
                Err(_) => (0, 0),
            }
        } else {
            // CLOCK_MONOTONIC / CLOCK_PROCTIME
            let ns = state.elapsed_nanos();
            ((ns / 1_000_000_000) as i64, (ns % 1_000_000_000) as i64)
        };
        unsafe {
            let p = tp_ptr as usize as *mut i64;
            std::ptr::write_unaligned(p, sec);
            std::ptr::write_unaligned(p.add(1), nsec);
        }
    }
    0
}

fn hle_gettimeofday(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let tv_ptr = args.first().copied().unwrap_or(0);
    if tv_ptr != 0 {
        let (sec, usec) = match SystemTime::now().duration_since(UNIX_EPOCH) {
            Ok(d) => (d.as_secs() as i64, d.subsec_micros() as i64),
            Err(_) => (0, 0),
        };
        unsafe {
            let p = tv_ptr as usize as *mut i64;
            std::ptr::write_unaligned(p, sec);
            std::ptr::write_unaligned(p.add(1), usec);
        }
    }
    0
}

// ---------------------------------------------------------------------------
// Hilos y primitivas reales de sincronizacion (Fase 7: respaldados por SyncEngine)
// ---------------------------------------------------------------------------

fn hle_pthread_self(state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    state.current_guest_tid()
}

fn hle_pthread_getthreadid(state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    // `scePthreadGetthreadid` devuelve un `int` positivo unico por hilo.
    let tid = state.current_guest_tid();
    let low = (tid & 0x7FFF_FFFF) as u32;
    u64::from(if low == 0 { 1 } else { low })
}

fn hle_pthread_equal(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    if args.len() >= 2 {
        u64::from(args[0] == args[1])
    } else {
        0
    }
}

fn hle_pthread_getname(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let tid_arg = args.first().copied().unwrap_or(0);
    let dst = args.get(1).copied().unwrap_or(0);
    if dst != 0 {
        let tid = if tid_arg != 0 {
            tid_arg
        } else {
            state.current_guest_tid()
        };
        let mut name = state.sync.get_thread_name(tid).into_bytes();
        if name.len() > 31 {
            name.truncate(31);
        }
        name.push(0);
        unsafe {
            std::ptr::copy_nonoverlapping(name.as_ptr(), dst as usize as *mut u8, name.len());
        }
    }
    SCE_OK
}

fn hle_pthread_attr_setstacksize(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let attr_ptr = args.first().copied().unwrap_or(0);
    let stack_size = args.get(1).copied().unwrap_or(0) as usize;
    let key = resolve_sync_object_key(attr_ptr);
    if key != 0 && stack_size > 0 {
        state.sync.set_attr_stack_size(key, stack_size);
    }
    SCE_OK
}

fn hle_pthread_join(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let target_tid = args.first().copied().unwrap_or(0);
    let out_retval_ptr = args.get(1).copied().unwrap_or(0);
    if target_tid == 0 {
        return SCE_KERNEL_ERROR_EINVAL;
    }
    // Se difiere fuera de `Mutex<HleDispatcher>` para no bloquear otros hilos invitados.
    state.pending_blocking_op = Some(PendingBlockingOp::ThreadJoin {
        engine: Arc::clone(&state.sync),
        target_tid,
        out_retval_ptr,
    });
    SCE_OK
}

fn hle_pthread_detach(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let target_tid = args.first().copied().unwrap_or(0);
    if target_tid != 0 {
        let hooks = state.sync.host_hooks();
        if let Some(detach_fn) = hooks.detach_fn {
            let _ = unsafe { detach_fn(target_tid, hooks.user_ctx) };
        }
    }
    SCE_OK
}

fn hle_pthread_exit(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let retval = args.first().copied().unwrap_or(0);
    // La salida limpia via `VehGuard::request_thread_exit` debe ejecutarse tras
    // soltar `Mutex<HleDispatcher>` para no dejar ningun mutex de Rust envenenado.
    state.pending_blocking_op = Some(PendingBlockingOp::ThreadExit {
        engine: Arc::clone(&state.sync),
        retval,
    });
    retval
}

fn hle_pthread_yield(state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    state.pending_blocking_op = Some(PendingBlockingOp::Yield);
    SCE_OK
}

fn hle_pthread_once(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    // En FreeBSD/Orbis `pthread_once_t` almacena el estado en el primer u32
    // (`PTHREAD_DONE_INIT = 2`). Lo actualizamos atomicamente para thread-safety.
    let once_ctrl = args.first().copied().unwrap_or(0);
    if once_ctrl != 0 {
        let atom = unsafe { &*(once_ctrl as usize as *const AtomicU32) };
        atom.store(2, Ordering::Release);
    }
    SCE_OK
}

/// Reserva un objeto opaco de sincronizacion de 128 bytes en `GuestAllocator`
/// (en FreeBSD/PS5 `ScePthreadMutex`, `ScePthreadRwlock`, `ScePthreadCond` y
/// sus `*attr` son punteros a structs en memoria; `libc.prx` LLE accede a campos
/// internos como `[mutex + 0x20]`).
fn hle_alloc_opaque_sync_obj(state: &mut HleRuntimeState, out_ptr: u64) -> u64 {
    let obj_ptr = state.guest_heap.alloc(128, 16);
    let val = if obj_ptr != 0 { obj_ptr } else { state.alloc_handle() };
    if out_ptr != 0 {
        unsafe {
            std::ptr::write_unaligned(out_ptr as usize as *mut u64, val);
        }
    }
    val
}

fn hle_sync_attr_init(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let out = args.first().copied().unwrap_or(0);
    let _ = hle_alloc_opaque_sync_obj(state, out);
    SCE_OK
}

fn hle_sync_attr_destroy(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let ptr_addr = args.first().copied().unwrap_or(0);
    if ptr_addr != 0 {
        let key = resolve_sync_object_key(ptr_addr);
        state.sync.remove_mutex_attr(key);
        state.sync.remove_attr_stack_size(key);
        let obj = unsafe { std::ptr::read_unaligned(ptr_addr as usize as *const u64) };
        if obj > 0x10000 {
            let _ = state.guest_heap.free(obj);
        }
    }
    SCE_OK
}

fn hle_mutex_attr_settype(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let attr_ptr = args.first().copied().unwrap_or(0);
    let raw_type = args.get(1).copied().unwrap_or(3) as u32;
    let key = resolve_sync_object_key(attr_ptr);
    if key != 0 {
        state
            .sync
            .set_mutex_attr_type(key, MutexKind::from_raw(raw_type));
    }
    SCE_OK
}

fn hle_mutex_init(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let out = args.first().copied().unwrap_or(0);
    let attr_ptr = args.get(1).copied().unwrap_or(0);
    let attr_key = resolve_sync_object_key(attr_ptr);
    let kind = state.sync.get_mutex_attr_type(attr_key);
    let obj_key = hle_alloc_opaque_sync_obj(state, out);
    if obj_key != 0 {
        let _ = state.sync.create_mutex(obj_key, kind);
        state.mutex_locks.insert(obj_key, 0);
    }
    SCE_OK
}

fn hle_mutex_destroy(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let ptr_addr = args.first().copied().unwrap_or(0);
    if ptr_addr != 0 {
        let key = resolve_sync_object_key(ptr_addr);
        state.sync.destroy_mutex(key);
        state.mutex_locks.remove(&key);
        let obj = unsafe { std::ptr::read_unaligned(ptr_addr as usize as *const u64) };
        if obj > 0x10000 {
            let _ = state.guest_heap.free(obj);
        }
    }
    SCE_OK
}

fn hle_mutex_lock(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let key = resolve_sync_object_key(args.first().copied().unwrap_or(0));
    if key == 0 {
        return SCE_KERNEL_ERROR_EINVAL;
    }
    let tid = state.current_guest_tid();
    let mutex = state.sync.get_or_create_mutex(key);
    // Camino rapido no contendido sin necesidad de esperar fuera del lock.
    if mutex.try_lock(tid) == SCE_OK {
        state.sync.mutex_locks_total.fetch_add(1, Ordering::Relaxed);
        return SCE_OK;
    }
    // Contendido: diferimos el bloqueo real en el SO para ejecutarse FUERA de `Mutex<HleDispatcher>`.
    state.pending_blocking_op = Some(PendingBlockingOp::MutexLock {
        engine: Arc::clone(&state.sync),
        mutex,
        tid,
        deadline: None,
    });
    SCE_OK
}

fn hle_mutex_trylock(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let key = resolve_sync_object_key(args.first().copied().unwrap_or(0));
    if key == 0 {
        return SCE_KERNEL_ERROR_EINVAL;
    }
    let tid = state.current_guest_tid();
    let mutex = state.sync.get_or_create_mutex(key);
    let rc = mutex.try_lock(tid);
    if rc == SCE_OK {
        state.sync.mutex_locks_total.fetch_add(1, Ordering::Relaxed);
    }
    rc
}

fn hle_mutex_timedlock(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let key = resolve_sync_object_key(args.first().copied().unwrap_or(0));
    if key == 0 {
        return SCE_KERNEL_ERROR_EINVAL;
    }
    let usec = args.get(1).copied().unwrap_or(0) as u32;
    let tid = state.current_guest_tid();
    let mutex = state.sync.get_or_create_mutex(key);
    if mutex.try_lock(tid) == SCE_OK {
        state.sync.mutex_locks_total.fetch_add(1, Ordering::Relaxed);
        return SCE_OK;
    }
    let deadline = Some(Instant::now() + Duration::from_micros(u64::from(usec)));
    state.pending_blocking_op = Some(PendingBlockingOp::MutexLock {
        engine: Arc::clone(&state.sync),
        mutex,
        tid,
        deadline,
    });
    SCE_OK
}

fn hle_mutex_unlock(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let key = resolve_sync_object_key(args.first().copied().unwrap_or(0));
    if key == 0 {
        return SCE_KERNEL_ERROR_EINVAL;
    }
    let tid = state.current_guest_tid();
    let mutex = state.sync.get_or_create_mutex(key);
    mutex.unlock(tid)
}

fn hle_rwlock_init(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let out = args.first().copied().unwrap_or(0);
    let obj_key = hle_alloc_opaque_sync_obj(state, out);
    if obj_key != 0 {
        let _ = state.sync.create_rwlock(obj_key);
        state.rwlock_states.insert(obj_key, 0);
    }
    SCE_OK
}

fn hle_rwlock_destroy(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let ptr_addr = args.first().copied().unwrap_or(0);
    if ptr_addr != 0 {
        let key = resolve_sync_object_key(ptr_addr);
        state.sync.destroy_rwlock(key);
        state.rwlock_states.remove(&key);
        let obj = unsafe { std::ptr::read_unaligned(ptr_addr as usize as *const u64) };
        if obj > 0x10000 {
            let _ = state.guest_heap.free(obj);
        }
    }
    SCE_OK
}

fn hle_rwlock_rdlock(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let key = resolve_sync_object_key(args.first().copied().unwrap_or(0));
    if key == 0 {
        return SCE_KERNEL_ERROR_EINVAL;
    }
    let tid = state.current_guest_tid();
    let rw = state.sync.get_or_create_rwlock(key);
    if rw.try_rdlock(tid) == SCE_OK {
        return SCE_OK;
    }
    state.pending_blocking_op = Some(PendingBlockingOp::RwLockRdlock {
        engine: Arc::clone(&state.sync),
        rwlock: rw,
        tid,
        deadline: None,
    });
    SCE_OK
}

fn hle_rwlock_tryrdlock(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let key = resolve_sync_object_key(args.first().copied().unwrap_or(0));
    if key == 0 {
        return SCE_KERNEL_ERROR_EINVAL;
    }
    let tid = state.current_guest_tid();
    state.sync.get_or_create_rwlock(key).try_rdlock(tid)
}

fn hle_rwlock_timedrdlock(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let key = resolve_sync_object_key(args.first().copied().unwrap_or(0));
    if key == 0 {
        return SCE_KERNEL_ERROR_EINVAL;
    }
    let usec = args.get(1).copied().unwrap_or(0) as u32;
    let tid = state.current_guest_tid();
    let rw = state.sync.get_or_create_rwlock(key);
    if rw.try_rdlock(tid) == SCE_OK {
        return SCE_OK;
    }
    state.pending_blocking_op = Some(PendingBlockingOp::RwLockRdlock {
        engine: Arc::clone(&state.sync),
        rwlock: rw,
        tid,
        deadline: Some(Instant::now() + Duration::from_micros(u64::from(usec))),
    });
    SCE_OK
}

fn hle_rwlock_wrlock(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let key = resolve_sync_object_key(args.first().copied().unwrap_or(0));
    if key == 0 {
        return SCE_KERNEL_ERROR_EINVAL;
    }
    let tid = state.current_guest_tid();
    let rw = state.sync.get_or_create_rwlock(key);
    if rw.try_wrlock(tid) == SCE_OK {
        return SCE_OK;
    }
    state.pending_blocking_op = Some(PendingBlockingOp::RwLockWrlock {
        engine: Arc::clone(&state.sync),
        rwlock: rw,
        tid,
        deadline: None,
    });
    SCE_OK
}

fn hle_rwlock_trywrlock(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let key = resolve_sync_object_key(args.first().copied().unwrap_or(0));
    if key == 0 {
        return SCE_KERNEL_ERROR_EINVAL;
    }
    let tid = state.current_guest_tid();
    state.sync.get_or_create_rwlock(key).try_wrlock(tid)
}

fn hle_rwlock_timedwrlock(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let key = resolve_sync_object_key(args.first().copied().unwrap_or(0));
    if key == 0 {
        return SCE_KERNEL_ERROR_EINVAL;
    }
    let usec = args.get(1).copied().unwrap_or(0) as u32;
    let tid = state.current_guest_tid();
    let rw = state.sync.get_or_create_rwlock(key);
    if rw.try_wrlock(tid) == SCE_OK {
        return SCE_OK;
    }
    state.pending_blocking_op = Some(PendingBlockingOp::RwLockWrlock {
        engine: Arc::clone(&state.sync),
        rwlock: rw,
        tid,
        deadline: Some(Instant::now() + Duration::from_micros(u64::from(usec))),
    });
    SCE_OK
}

fn hle_rwlock_unlock(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let key = resolve_sync_object_key(args.first().copied().unwrap_or(0));
    if key == 0 {
        return SCE_KERNEL_ERROR_EINVAL;
    }
    let tid = state.current_guest_tid();
    state.sync.get_or_create_rwlock(key).unlock(tid)
}

fn hle_cond_init(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let out = args.first().copied().unwrap_or(0);
    let obj_key = hle_alloc_opaque_sync_obj(state, out);
    if obj_key != 0 {
        let _ = state.sync.create_cond(obj_key);
    }
    SCE_OK
}

fn hle_cond_destroy(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let ptr_addr = args.first().copied().unwrap_or(0);
    if ptr_addr != 0 {
        let key = resolve_sync_object_key(ptr_addr);
        state.sync.destroy_cond(key);
        let obj = unsafe { std::ptr::read_unaligned(ptr_addr as usize as *const u64) };
        if obj > 0x10000 {
            let _ = state.guest_heap.free(obj);
        }
    }
    SCE_OK
}

fn hle_cond_signal(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let key = resolve_sync_object_key(args.first().copied().unwrap_or(0));
    if key != 0 {
        state.sync.get_or_create_cond(key).signal();
    }
    SCE_OK
}

fn hle_cond_broadcast(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let key = resolve_sync_object_key(args.first().copied().unwrap_or(0));
    if key != 0 {
        state.sync.get_or_create_cond(key).broadcast();
    }
    SCE_OK
}

fn hle_cond_wait(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let cond_key = resolve_sync_object_key(args.first().copied().unwrap_or(0));
    let mutex_key = resolve_sync_object_key(args.get(1).copied().unwrap_or(0));
    if cond_key == 0 || mutex_key == 0 {
        return SCE_KERNEL_ERROR_EINVAL;
    }
    let tid = state.current_guest_tid();
    let cond = state.sync.get_or_create_cond(cond_key);
    let mutex = state.sync.get_or_create_mutex(mutex_key);
    state.pending_blocking_op = Some(PendingBlockingOp::CondWait {
        engine: Arc::clone(&state.sync),
        cond,
        mutex,
        tid,
        deadline: None,
    });
    SCE_OK
}

fn hle_cond_timedwait(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let cond_key = resolve_sync_object_key(args.first().copied().unwrap_or(0));
    let mutex_key = resolve_sync_object_key(args.get(1).copied().unwrap_or(0));
    if cond_key == 0 || mutex_key == 0 {
        return SCE_KERNEL_ERROR_EINVAL;
    }
    let usec = args.get(2).copied().unwrap_or(0) as u32;
    let tid = state.current_guest_tid();
    let cond = state.sync.get_or_create_cond(cond_key);
    let mutex = state.sync.get_or_create_mutex(mutex_key);
    state.pending_blocking_op = Some(PendingBlockingOp::CondWait {
        engine: Arc::clone(&state.sync),
        cond,
        mutex,
        tid,
        deadline: Some(Instant::now() + Duration::from_micros(u64::from(usec))),
    });
    SCE_OK
}

// --- EventFlag (sceKernel*Eflag / sceKernel*EventFlag) ---

fn hle_create_eflag(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    // sceKernelCreateEventFlag(SceKernelEventFlag *ef, const char *name, uint32_t attr, uint64_t initPattern, const void *param)
    let out_ptr = args.first().copied().unwrap_or(0);
    let init_pattern = args.get(3).copied().unwrap_or(0);
    let handle = state.sync.create_eflag(init_pattern);
    if out_ptr != 0 {
        unsafe {
            std::ptr::write_unaligned(out_ptr as usize as *mut u64, handle);
        }
        SCE_OK
    } else {
        handle
    }
}

fn hle_delete_eflag(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let handle = args.first().copied().unwrap_or(0);
    if handle != 0 {
        state.sync.destroy_eflag(handle);
    }
    SCE_OK
}

fn hle_set_eflag(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let handle = args.first().copied().unwrap_or(0);
    let bits = args.get(1).copied().unwrap_or(0);
    if let Some(ef) = state.sync.get_eflag(handle) {
        ef.set(bits)
    } else {
        SCE_KERNEL_ERROR_EINVAL
    }
}

fn hle_clear_eflag(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let handle = args.first().copied().unwrap_or(0);
    let bits = args.get(1).copied().unwrap_or(0);
    if let Some(ef) = state.sync.get_eflag(handle) {
        ef.clear(bits)
    } else {
        SCE_KERNEL_ERROR_EINVAL
    }
}

fn hle_poll_eflag(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let handle = args.first().copied().unwrap_or(0);
    let bit_pattern = args.get(1).copied().unwrap_or(0);
    let mode = args.get(2).copied().unwrap_or(0) as u32;
    let result_pat_ptr = args.get(3).copied().unwrap_or(0);
    let Some(ef) = state.sync.get_eflag(handle) else {
        return SCE_KERNEL_ERROR_EINVAL;
    };
    let (rc, pat) = ef.poll(bit_pattern, mode);
    if result_pat_ptr != 0 {
        unsafe {
            std::ptr::write_unaligned(result_pat_ptr as usize as *mut u64, pat);
        }
    }
    rc
}

fn hle_wait_eflag(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    // sceKernelWaitEventFlag(ef, bitPattern, waitMode, *resultPat, *timeoutUsec)
    let handle = args.first().copied().unwrap_or(0);
    let bit_pattern = args.get(1).copied().unwrap_or(0);
    let mode = args.get(2).copied().unwrap_or(0) as u32;
    let result_pat_ptr = args.get(3).copied().unwrap_or(0);
    let timeout_ptr = args.get(4).copied().unwrap_or(0);
    let Some(ef) = state.sync.get_eflag(handle) else {
        return SCE_KERNEL_ERROR_EINVAL;
    };
    let deadline = if timeout_ptr != 0 {
        let usec = unsafe { std::ptr::read_unaligned(timeout_ptr as usize as *const u32) };
        Some(Instant::now() + Duration::from_micros(u64::from(usec)))
    } else {
        None
    };
    state.pending_blocking_op = Some(PendingBlockingOp::EflagWait {
        engine: Arc::clone(&state.sync),
        eflag: ef,
        bit_pattern,
        mode,
        result_pat_ptr,
        deadline,
    });
    SCE_OK
}

fn hle_cancel_eflag(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let handle = args.first().copied().unwrap_or(0);
    let set_pattern = args.get(1).copied().unwrap_or(0);
    let num_wait_ptr = args.get(2).copied().unwrap_or(0);
    if num_wait_ptr != 0 {
        unsafe {
            std::ptr::write_unaligned(num_wait_ptr as usize as *mut i32, 0);
        }
    }
    if let Some(ef) = state.sync.get_eflag(handle) {
        ef.cancel(set_pattern)
    } else {
        SCE_KERNEL_ERROR_EINVAL
    }
}

// --- Semaforos (sceKernel*Sema) ---

fn hle_create_sema(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    // sceKernelCreateSema(SceKernelSema *sema, const char *name, uint32_t attr, int initCount, int maxCount, const void *param)
    let out_ptr = args.first().copied().unwrap_or(0);
    let init_count = args.get(3).copied().unwrap_or(0) as i32;
    let max_count = args.get(4).copied().unwrap_or(1) as i32;
    let handle = state.sync.create_sema(init_count, max_count.max(1));
    if out_ptr != 0 {
        unsafe {
            std::ptr::write_unaligned(out_ptr as usize as *mut u64, handle);
        }
        SCE_OK
    } else {
        handle
    }
}

fn hle_delete_sema(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let handle = args.first().copied().unwrap_or(0);
    if handle != 0 {
        state.sync.destroy_sema(handle);
    }
    SCE_OK
}

fn hle_signal_sema(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let handle = args.first().copied().unwrap_or(0);
    let count = args.get(1).copied().unwrap_or(1) as i32;
    if let Some(s) = state.sync.get_sema(handle) {
        s.signal(count)
    } else {
        SCE_KERNEL_ERROR_EINVAL
    }
}

fn hle_poll_sema(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let handle = args.first().copied().unwrap_or(0);
    let need = args.get(1).copied().unwrap_or(1) as i32;
    if let Some(s) = state.sync.get_sema(handle) {
        s.poll(need)
    } else {
        SCE_KERNEL_ERROR_EINVAL
    }
}

fn hle_wait_sema(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    // sceKernelWaitSema(sema, needCount, *timeoutUsec)
    let handle = args.first().copied().unwrap_or(0);
    let need = args.get(1).copied().unwrap_or(1) as i32;
    let timeout_ptr = args.get(2).copied().unwrap_or(0);
    let Some(s) = state.sync.get_sema(handle) else {
        return SCE_KERNEL_ERROR_EINVAL;
    };
    let deadline = if timeout_ptr != 0 {
        let usec = unsafe { std::ptr::read_unaligned(timeout_ptr as usize as *const u32) };
        Some(Instant::now() + Duration::from_micros(u64::from(usec)))
    } else {
        None
    };
    state.pending_blocking_op = Some(PendingBlockingOp::SemaWait {
        engine: Arc::clone(&state.sync),
        sema: s,
        need,
        deadline,
    });
    SCE_OK
}

fn hle_cancel_sema(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let handle = args.first().copied().unwrap_or(0);
    let set_count = args.get(1).copied().unwrap_or(0) as i32;
    let num_wait_ptr = args.get(2).copied().unwrap_or(0);
    if num_wait_ptr != 0 {
        unsafe {
            std::ptr::write_unaligned(num_wait_ptr as usize as *mut i32, 0);
        }
    }
    if let Some(s) = state.sync.get_sema(handle) {
        s.cancel(set_count)
    } else {
        SCE_KERNEL_ERROR_EINVAL
    }
}

// --- EventQueues reales (`sceKernel*Equeue` / `UserEvent`) ---

fn hle_create_equeue(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    // sceKernelCreateEqueue(SceKernelEqueue *eq, const char *name)
    let out_ptr = args.first().copied().unwrap_or(0);
    let handle = state.sync.create_equeue();
    if out_ptr != 0 {
        unsafe {
            std::ptr::write_unaligned(out_ptr as usize as *mut u64, handle);
        }
        SCE_OK
    } else {
        handle
    }
}

fn hle_add_user_event(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let handle = args.first().copied().unwrap_or(0);
    let id = args.get(1).copied().unwrap_or(0) as i32;
    if let Some(eq) = state.sync.get_equeue(handle) {
        eq.add_user_event(id)
    } else {
        SCE_KERNEL_ERROR_EINVAL
    }
}

fn hle_trigger_user_event(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let handle = args.first().copied().unwrap_or(0);
    let id = args.get(1).copied().unwrap_or(0) as i32;
    let udata = args.get(2).copied().unwrap_or(0);
    if let Some(eq) = state.sync.get_equeue(handle) {
        eq.trigger_user_event(id, udata)
    } else {
        SCE_KERNEL_ERROR_EINVAL
    }
}

fn hle_delete_user_event(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let handle = args.first().copied().unwrap_or(0);
    let id = args.get(1).copied().unwrap_or(0) as i32;
    if let Some(eq) = state.sync.get_equeue(handle) {
        eq.delete_user_event(id)
    } else {
        SCE_KERNEL_ERROR_EINVAL
    }
}

fn hle_wait_equeue(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    // sceKernelWaitEqueue(SceKernelEqueue eq, SceKernelEvent *ev, int num, int *out, SceKernelUseconds *timo)
    let handle = args.first().copied().unwrap_or(0);
    let events_ptr = args.get(1).copied().unwrap_or(0);
    let max_events = (args.get(2).copied().unwrap_or(1) as i32).max(1) as usize;
    let out_count_ptr = args.get(3).copied().unwrap_or(0);
    let timeout_ptr = args.get(4).copied().unwrap_or(0);
    let Some(eq) = state.sync.get_equeue(handle) else {
        return SCE_KERNEL_ERROR_EINVAL;
    };
    let deadline = if timeout_ptr != 0 {
        let usec = unsafe { std::ptr::read_unaligned(timeout_ptr as usize as *const u32) };
        Some(Instant::now() + Duration::from_micros(u64::from(usec)))
    } else {
        None
    };
    // Diferimos la espera real fuera de `Mutex<HleDispatcher>` para no bloquear otros hilos.
    state.pending_blocking_op = Some(PendingBlockingOp::EqueueWait {
        engine: Arc::clone(&state.sync),
        equeue: eq,
        events_ptr,
        max_events,
        out_count_ptr,
        deadline,
    });
    SCE_OK
}

// --- Sleeps reales cooperativos en rebanadas de 5 ms ---

fn hle_usleep(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let usec = args.first().copied().unwrap_or(0);
    // Cap razonable de seguridad (5 s) y ejecucion en rebanadas cooperativas de 5 ms
    // fuera de `Mutex<HleDispatcher>` para permitir que los hilos trabajadores progresen.
    let capped_us = usec.min(5_000_000);
    state.pending_blocking_op = Some(PendingBlockingOp::Sleep {
        engine: Arc::clone(&state.sync),
        duration: Duration::from_micros(capped_us),
    });
    SCE_OK
}

fn hle_nanosleep(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let req_ptr = args.first().copied().unwrap_or(0);
    let duration = if req_ptr != 0 {
        let (sec, nsec) = unsafe {
            let p = req_ptr as usize as *const i64;
            (std::ptr::read_unaligned(p), std::ptr::read_unaligned(p.add(1)))
        };
        let total_ns = (sec.max(0) as u64)
            .saturating_mul(1_000_000_000)
            .saturating_add(nsec.clamp(0, 999_999_999) as u64)
            .min(5_000_000_000);
        Duration::from_nanos(total_ns)
    } else {
        Duration::ZERO
    };
    state.pending_blocking_op = Some(PendingBlockingOp::Sleep {
        engine: Arc::clone(&state.sync),
        duration,
    });
    SCE_OK
}

// --- Claves TLS dinamicas `pthread_key_*` privadas por hilo ---

fn hle_pthread_key_create(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let key_out = args.first().copied().unwrap_or(0);
    let key = state.create_pthread_key();
    if key_out != 0 {
        unsafe {
            std::ptr::write_unaligned(key_out as usize as *mut u32, key);
        }
    }
    SCE_OK
}

fn hle_pthread_key_delete(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let key = args.first().copied().unwrap_or(0) as u32;
    state.sync.delete_pthread_key(key);
    state.pthread_specifics.remove(&key);
    SCE_OK
}

fn hle_pthread_setspecific(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let key = args.first().copied().unwrap_or(0) as u32;
    let val = args.get(1).copied().unwrap_or(0);
    let tid = state.current_guest_tid();
    state.sync.set_pthread_specific(tid, key, val);
    state.pthread_specifics.insert(key, val);
    SCE_OK
}

fn hle_pthread_getspecific(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let key = args.first().copied().unwrap_or(0) as u32;
    let tid = state.current_guest_tid();
    state.sync.get_pthread_specific(tid, key)
}

// ---------------------------------------------------------------------------
// AIO de `libkernel` (`sceKernelAio*`): lecturas posicionales completadas de
// forma sincrona sobre el VFS de solo lectura. El drenaje de audio SCREAM usa
// esta cola para completar los trabajos del anillo `s_in+8`.
// ---------------------------------------------------------------------------

const AIO_REQUEST_SIZE: usize = 0x28;
const AIO_RESULT_SIZE: usize = 0x10;
const AIO_STATE_COMPLETED: i32 = 3;
const AIO_STATE_ERROR: i32 = 4;
const SCE_KERNEL_ERROR_EFAULT: u64 = 0x8002_0014;

/// `sceKernelAioSubmitReadCommands(req, size, prio, id)`: valida las
/// peticiones, las completa contra `VFS::pread` y devuelve un identificador
/// positivo por `*id` para consultarlas luego con `sceKernelAioPollRequest`.
fn hle_aio_submit_read_commands(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let req_ptr = args.first().copied().unwrap_or(0);
    let size = args.get(1).copied().unwrap_or(0) as i32;
    let prio = args.get(2).copied().unwrap_or(0) as i32;
    let id_ptr = args.get(3).copied().unwrap_or(0);
    if req_ptr == 0 || id_ptr == 0 {
        return SCE_KERNEL_ERROR_EINVAL;
    }
    if size <= 0 || size > 128 || !(1..=3).contains(&prio) {
        return SCE_KERNEL_ERROR_EINVAL;
    }
    if !ensure_guest_range_readable(req_ptr, size as usize * AIO_REQUEST_SIZE)
        || !ensure_guest_range_writable(id_ptr, 4)
    {
        return SCE_KERNEL_ERROR_EFAULT;
    }
    let mut all_ok = true;
    let mut aio_items: Vec<(i32, i64, usize, u64, u64, Option<i64>)> = Vec::with_capacity(size as usize);
    for i in 0..size as u64 {
        let item_ptr = req_ptr + i * AIO_REQUEST_SIZE as u64;
        if !ensure_guest_range_readable(item_ptr, AIO_REQUEST_SIZE) {
            all_ok = false;
            continue;
        }
        let req = item_ptr as usize as *const u8;
        let offset = unsafe { std::ptr::read_unaligned(req as *const i64) };
        let nbyte = unsafe { std::ptr::read_unaligned(req.add(8) as *const u64) } as usize;
        let buf_ptr = unsafe { std::ptr::read_unaligned(req.add(0x10) as *const u64) };
        let result_ptr = unsafe { std::ptr::read_unaligned(req.add(0x18) as *const u64) };
        let fd = unsafe { std::ptr::read_unaligned(req.add(0x20) as *const i32) };
        if result_ptr == 0 || !ensure_guest_range_writable(result_ptr, AIO_RESULT_SIZE) {
            all_ok = false;
            continue;
        }
        aio_items.push((fd, offset, nbyte, buf_ptr, result_ptr, None));
    }
    if state.aio.next_id <= 0 {
        state.aio.next_id = 1;
    }
    let id = state.aio.next_id;
    state.aio.next_id = state.aio.next_id.saturating_add(1);
    state
        .aio
        .requests
        .insert(id, if all_ok { AIO_STATE_COMPLETED } else { AIO_STATE_ERROR });
    unsafe {
        std::ptr::write_unaligned(id_ptr as usize as *mut i32, id);
    }
    if !aio_items.is_empty() {
        let job = state.vfs.prepare_aio_read_job(aio_items);
        state.pending_blocking_op = Some(PendingBlockingOp::VfsAioRead(job));
    }
    0
}

/// `sceKernelAioPollRequest(id, state)`: escribe el estado de la solicitud
/// (`3` completada, `4` con error; `ESRCH` si el id no existe) y devuelve 0.
fn hle_aio_poll_request(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let id = args.first().copied().unwrap_or(0) as i32;
    let state_ptr = args.get(1).copied().unwrap_or(0);
    if state_ptr == 0 || !ensure_guest_range_writable(state_ptr, 4) {
        return SCE_KERNEL_ERROR_EFAULT;
    }
    let value = state
        .aio
        .requests
        .get(&id)
        .copied()
        .unwrap_or(SCE_KERNEL_ERROR_ESRCH as i32);
    unsafe {
        std::ptr::write_unaligned(state_ptr as usize as *mut i32, value);
    }
    0
}

/// `sceKernelAioDeleteRequest(id, ret)`: libera la solicitud y escribe en
/// `*ret` el resultado (`0` o `ESRCH` si el id no existia).
fn hle_aio_delete_request(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let id = args.first().copied().unwrap_or(0) as i32;
    let ret_ptr = args.get(1).copied().unwrap_or(0);
    if ret_ptr == 0 || !ensure_guest_range_writable(ret_ptr, 4) {
        return SCE_KERNEL_ERROR_EFAULT;
    }
    let removed = state.aio.requests.remove(&id);
    let result = if removed.is_some() {
        0
    } else {
        SCE_KERNEL_ERROR_ESRCH as i32
    };
    unsafe {
        std::ptr::write_unaligned(ret_ptr as usize as *mut i32, result);
    }
    0
}

const fn implemented_entry(
    nid: &'static str,
    symbol_name: &'static str,
    handler: fn(&mut HleRuntimeState, &[u64]) -> u64,
) -> HleStubEntry {
    HleStubEntry {
        module: MODULE,
        nid,
        symbol_name,
        implemented: true,
        handler,
    }
}

const fn stub_entry(nid: &'static str) -> HleStubEntry {
    HleStubEntry {
        module: MODULE,
        nid,
        symbol_name: "",
        implemented: false,
        handler: stub_return_zero,
    }
}

/// Todos los NIDs de `libkernel` importados por `eboot.bin` (109) + los 63
/// adicionales de `sce_module/libc.prx` + variantes POSIX/PS5 requeridas en Fase 5.
pub const KERNEL_ENTRIES: &[HleStubEntry] = &[
    // --- 109 NIDs importados por `eboot.bin` ---
    implemented_entry("F8bUHwAG284", "scePthreadMutexattrInit", hle_sync_attr_init),
    implemented_entry("iMp8QpE+XO4", "scePthreadMutexattrSettype", hle_mutex_attr_settype),
    implemented_entry("cmo1RIYva9o", "scePthreadMutexInit", hle_mutex_init),
    implemented_entry("smWEktiyyG0", "scePthreadMutexattrDestroy", hle_sync_attr_destroy),
    implemented_entry("6ULAa0fq4jA", "scePthreadRwlockInit", hle_rwlock_init),
    implemented_entry("BB+kb08Tl9A", "scePthreadRwlockDestroy", hle_rwlock_destroy),
    implemented_entry("mqdNorrB+gI", "scePthreadRwlockWrlock", hle_rwlock_wrlock),
    implemented_entry("+L98PIbGttk", "scePthreadRwlockUnlock", hle_rwlock_unlock),
    implemented_entry("Ox9i0c7L5w0", "scePthreadRwlockRdlock", hle_rwlock_rdlock),
    implemented_entry(
        "n1-v6FgU7MQ",
        "sceKernelConfiguredFlexibleMemorySize",
        hle_configured_flexible_memory_size,
    ),
    implemented_entry(
        "tU5e3f9gSiU",
        "sceKernelIsTrinityMode",
        stub_return_zero,
    ),
    implemented_entry("pO96TwzOm5E", "sceKernelGetDirectMemorySize", hle_get_direct_memory_size),
    implemented_entry("rTXw65xmLIA", "sceKernelAllocateDirectMemory", hle_allocate_direct_memory),
    stub_entry("NH6xARDOVv8"),
    implemented_entry("2Of0f+3mhhE", "scePthreadMutexDestroy", hle_mutex_destroy),
    implemented_entry("9UK1vLZQft4", "scePthreadMutexLock", hle_mutex_lock),
    implemented_entry("tn3VlD0hG60", "scePthreadMutexUnlock", hle_mutex_unlock),
    implemented_entry("1-LFLmRFxxM", "sceKernelMkdir", hle_kernel_reject_write),
    implemented_entry("naInUjYt3so", "sceKernelRmdir", hle_kernel_reject_write),
    implemented_entry("AUXVxWeJU-A", "sceKernelUnlink", hle_kernel_reject_write),
    implemented_entry("2Tb92quprl0", "scePthreadCondInit", hle_cond_init),
    implemented_entry("UK2Tl2DWUns", "sceKernelClose", hle_kernel_close),
    implemented_entry("kDh-NfxgMtE", "scePthreadCondSignal", hle_cond_signal),
    implemented_entry("JGgj7Uvrl+A", "scePthreadCondBroadcast", hle_cond_broadcast),
    implemented_entry("WKAXJ4XBPQ4", "scePthreadCondWait", hle_cond_wait),
    implemented_entry("g+PZd2hiacg", "scePthreadCondDestroy", hle_cond_destroy),
    implemented_entry("1G3lF1Gg1k8", "sceKernelOpen", hle_kernel_open),
    implemented_entry("kBwCPsYX-m4", "sceKernelFstat", hle_kernel_fstat),
    implemented_entry("j2AIqSqJP0w", "sceKernelGetdents", stub_return_zero),
    implemented_entry("oib76F-12fk", "sceKernelLseek", hle_kernel_lseek),
    implemented_entry("Cg4srZ6TKbU", "sceKernelRead", hle_kernel_read),
    implemented_entry("4wSze92BhLI", "sceKernelWrite", hle_kernel_write),
    implemented_entry("52NcYU9+lEo", "sceKernelRename", hle_kernel_reject_write),
    implemented_entry("eV9wAD2riIA", "sceKernelStat", hle_kernel_stat),
    implemented_entry("9BcDykPmo1I", "__error", hle_error),
    implemented_entry("B+vc2AO2Zrc", "sceKernelAllocateMainDirectMemory", hle_allocate_direct_memory),
    implemented_entry("1jfXLRVzisc", "sceKernelUsleep", hle_usleep),
    implemented_entry("4czppHBiriw", "sceKernelSignalSema", hle_signal_sema),
    implemented_entry("Zxa0VhQVTsk", "sceKernelWaitSema", hle_wait_sema),
    implemented_entry("188x57JYp0g", "sceKernelCreateSema", hle_create_sema),
    implemented_entry("2SKEx6bSq-4", "sceKernelBatchMap", hle_batch_map),
    implemented_entry("vSMAm3cxYTY", "sceKernelMprotect", stub_return_zero),
    implemented_entry("MBuItvba6z8", "sceKernelReleaseDirectMemory", stub_return_zero),
    implemented_entry("D0OdFMjp46I", "sceKernelCreateEqueue", hle_create_equeue),
    implemented_entry("fzyMKs9kim0", "sceKernelWaitEqueue", hle_wait_equeue),
    implemented_entry("4R6-OvI2cEA", "sceKernelAddUserEvent", hle_add_user_event),
    implemented_entry("F6e0kwo4cnk", "sceKernelTriggerUserEvent", hle_trigger_user_event),
    implemented_entry("LJDwdSNTnDg", "sceKernelDeleteUserEvent", hle_delete_user_event),
    implemented_entry("L-Q3LEjIbgA", "sceKernelMapDirectMemory", hle_map_direct_memory),
    implemented_entry("kBJzF8x4SyE", "sceKernelBatchMap2", hle_batch_map),
    implemented_entry("nsYoNRywwNg", "scePthreadAttrInit", hle_sync_attr_init),
    implemented_entry("x1X76arYMxU", "scePthreadAttrGet", stub_return_zero),
    implemented_entry("UTXzJbWhhTE", "scePthreadAttrSetstacksize", hle_pthread_attr_setstacksize),
    implemented_entry("62KCwEMmzcM", "scePthreadAttrDestroy", hle_sync_attr_destroy),
    implemented_entry("W0Hpm2X0uPE", "scePthreadSetprio", stub_return_zero),
    implemented_entry("1j3S3n-tTW4", "sceKernelGetTscFrequency", hle_get_tsc_frequency),
    implemented_entry("f7uOxY9mM1U", "__stack_chk_guard", stub_return_zero),
    implemented_entry("Ou3iL1abvng", "__stack_chk_fail", stub_return_zero),
    implemented_entry("onNY9Byn-W8", "scePthreadJoin", hle_pthread_join),
    implemented_entry("1FGvU0i9saQ", "scePthreadMutexattrSetprotocol", stub_return_zero),
    implemented_entry("m5-2bsNfv7s", "scePthreadCondattrInit", hle_sync_attr_init),
    implemented_entry("waPcxYiR3WA", "scePthreadCondattrDestroy", hle_sync_attr_destroy),
    implemented_entry("DzES9hQF4f4", "scePthreadAttrSetschedparam", stub_return_zero),
    implemented_entry("-Wreprtu0Qs", "scePthreadAttrSetdetachstate", stub_return_zero),
    implemented_entry("6UgtwV+0zb4", "scePthreadCreate", hle_pthread_create),
    implemented_entry("-2IRUCO--PM", "sceKernelReadTsc", hle_read_tsc),
    implemented_entry("WT-5NKy42fw", "sceKernelAprResolveFilepathsToIds", hle_apr_resolve_filepaths_to_ids),
    implemented_entry("gEpBkcwxUjw", "sceKernelAprResolveFilepathsToIdsAndFileSizes", hle_apr_resolve_filepaths_to_ids_and_sizes),
    implemented_entry("i3HWvW35jao", "sceKernelAprResolveFilepathsWithPrefixToIds", hle_apr_resolve_filepaths_with_prefix_to_ids),
    implemented_entry("w5fcCG+t31g", "sceKernelAprResolveFilepathsWithPrefixToIdsAndFileSizes", hle_apr_resolve_filepaths_with_prefix_to_ids_and_sizes),
    implemented_entry("eYAh2vlCY-U", "sceKernelAprResolveFilepathsToIdsForEach", hle_apr_resolve_filepaths_to_ids),
    implemented_entry("QzB4O+bJQyA", "sceKernelAprResolveFilepathsToIdsAndFileSizesForEach", hle_apr_resolve_filepaths_to_ids_and_sizes),
    implemented_entry("VB-BtuIW8Xc", "sceKernelAprResolveFilepathsWithPrefixToIdsForEach", hle_apr_resolve_filepaths_with_prefix_to_ids),
    implemented_entry("C+Khtbbx2g8", "sceKernelAprResolveFilepathsWithPrefixToIdsAndFileSizesForEach", hle_apr_resolve_filepaths_with_prefix_to_ids_and_sizes),
    implemented_entry("WvEu7yl3Ivg", "sceKernelAprGetFileSize", hle_apr_get_file_size),
    implemented_entry("ApkYaHb8Sek", "sceKernelAprGetFileStat", hle_apr_get_file_stat),
    implemented_entry("eE4Szl8sil8", "sceKernelAprSubmitCommandBuffer", hle_apr_submit_command_buffer),
    implemented_entry("qvMUCyyaCSI", "sceKernelAprSubmitCommandBufferAndGetId", hle_apr_submit_command_buffer_and_get_id),
    implemented_entry("ASoW5WE-UPo", "sceKernelAprSubmitCommandBufferAndGetResult", hle_apr_submit_command_buffer_and_get_result),
    implemented_entry("rqwFKI4PAiM", "sceKernelAprWaitCommandBuffer", hle_apr_wait_command_buffer),
    implemented_entry("4J2sUJmuHZQ", "sceKernelGetProcessTime", hle_get_process_time),
    implemented_entry("ejekcaNQNq0", "sceKernelGettimeofday", hle_gettimeofday),
    implemented_entry("QvsZxomvUHs", "sceKernelNanosleep", hle_nanosleep),
    implemented_entry("eXbUSpEaTsA", "scePthreadAttrSetinheritsched", stub_return_zero),
    implemented_entry("3qxgM4ezETA", "scePthreadAttrSetaffinity", stub_return_zero),
    implemented_entry("aI+OeCz8xrQ", "scePthreadSelf", hle_pthread_self),
    implemented_entry("3PtV6p3QNX4", "scePthreadEqual", hle_pthread_equal),
    implemented_entry("1tKyG7RlMJo", "scePthreadGetprio", stub_return_zero),
    implemented_entry("bt3CTBKmGyI", "scePthreadSetaffinity", stub_return_zero),
    implemented_entry("rcrVFJsQWRY", "scePthreadGetaffinity", stub_return_zero),
    implemented_entry("NcaWUxfMNIQ", "sceKernelMapNamedDirectMemory", hle_map_direct_memory),
    implemented_entry("rVjRvHJ0X6c", "sceKernelVirtualQuery", stub_return_zero),
    implemented_entry("cQke9UuBQOk", "sceKernelMunmap", hle_munmap),
    implemented_entry("EI-5-jlq2dE", "scePthreadGetthreadid", hle_pthread_getthreadid),
    implemented_entry("Ru36fiTtJzA", "scePthreadAttrGetstackaddr", stub_return_zero),
    implemented_entry("3kg7rT0NQIs", "scePthreadExit", hle_pthread_exit),
    implemented_entry("upoVrzMHFeE", "scePthreadMutexTrylock", hle_mutex_trylock),
    implemented_entry("R1Jvn8bSCW8", "sceKernelDeleteSema", hle_delete_sema),
    implemented_entry("HgX7+AORI58", "sceKernelAioSubmitReadCommands", hle_aio_submit_read_commands),
    implemented_entry("2pOuoWoCxdk", "sceKernelAioPollRequest", hle_aio_poll_request),
    implemented_entry("5TgME6AYty4", "sceKernelAioDeleteRequest", hle_aio_delete_request),
    implemented_entry("IafI2PxcPnQ", "scePthreadMutexTimedlock", hle_mutex_timedlock),
    implemented_entry("BmMjYxmew1w", "scePthreadCondTimedwait", hle_cond_timedwait),
    stub_entry("KOF-oJbQVvc"),
    implemented_entry("fTx66l5iWIA", "sceKernelFsync", stub_return_zero),
    stub_entry("nu4a0-arQis"),
    stub_entry("vYU8P9Td2Zo"),
    stub_entry("XQ8C8y+de+E"),
    implemented_entry("vNe1w4diLCs", "__tls_get_addr", hle_tls_get_addr),
    // --- 63 NIDs adicionales importados por `sce_module/libc.prx` ---
    implemented_entry("OMDRKKAZ8I4", "sceKernelDebugRaiseException", stub_return_zero),
    implemented_entry("zE-wXIZjLoM", "sceKernelDebugRaiseExceptionOnReleaseMode", stub_return_zero),
    implemented_entry("14bOACANTBo", "scePthreadOnce", hle_pthread_once),
    implemented_entry("VADc3MNQ3cM", "signal", stub_return_zero),
    implemented_entry("959qrazPIrg", "sceKernelGetProcParam", hle_get_proc_param),
    implemented_entry("JaRMy+QcpeU", "scePthreadAttrGetdetachstate", stub_return_zero),
    implemented_entry("4qGrR6eoP9Y", "scePthreadDetach", hle_pthread_detach),
    implemented_entry("yS8U2TGCe1A", "nanosleep", hle_nanosleep),
    implemented_entry("T72hz6ffq08", "scePthreadYield", hle_pthread_yield),
    implemented_entry("n88vx3C5nW8", "gettimeofday", hle_gettimeofday),
    implemented_entry("p5EcQeEeJAE", "_sceKernelRtldSetApplicationHeapAPI", stub_return_zero),
    implemented_entry("py6L8jiVAN8", "sceKernelGetSanitizerMallocReplaceExternal", stub_return_zero),
    implemented_entry("-YTW+qXc3CQ", "sceKernelInternalMemoryGetModuleSegmentInfo", stub_return_zero),
    implemented_entry("IWIBBdTHit4", "sceKernelMapFlexibleMemory", hle_map_flexible_memory),
    implemented_entry("3k6kx-zOOSQ", "sceKernelMlock", stub_return_zero),
    implemented_entry("jh+8XiK4LeE", "sceKernelIsAddressSanitizerEnabled", stub_return_zero),
    implemented_entry("DRuBt2pvICk", "_read", hle_posix_read),
    implemented_entry("FxVZqBAA7ks", "_write", hle_posix_write),
    implemented_entry("6c3rCVE-fTU", "_open", hle_posix_open),
    implemented_entry("NNtFaKJbPt0", "_close", hle_posix_close),
    implemented_entry("Oy6IpwgtYOk", "lseek", hle_posix_lseek),
    implemented_entry("c7ZnT7V1B98", "rmdir", hle_posix_reject_write),
    implemented_entry("VAzswvTOCzI", "unlink", hle_posix_reject_write),
    implemented_entry("FXPWHNk8Of0", "scePthreadAttrGetschedparam", stub_return_zero),
    implemented_entry("bnZxYgAFeA0", "sceKernelGetSanitizerNewReplaceExternal", stub_return_zero),
    stub_entry("cfwBSQyr5Ys"),
    implemented_entry("7H0iTOciTLo", "pthread_mutex_lock", hle_mutex_lock),
    implemented_entry("2Z+PpY6CaJg", "pthread_mutex_unlock", hle_mutex_unlock),
    implemented_entry("sIlRvQqsN2Y", "pthread_rwlock_wrlock", hle_rwlock_wrlock),
    implemented_entry("EgmLo6EWgso", "pthread_rwlock_unlock", hle_rwlock_unlock),
    implemented_entry("RpQJJVKTiFM", "sceKernelGetModuleInfoForUnwind", stub_return_zero),
    implemented_entry("iGjsr1WAtI0", "pthread_rwlock_rdlock", hle_rwlock_rdlock),
    implemented_entry("crb5j7mkk1c", "_is_signal_return", stub_return_zero),
    implemented_entry("f7KBOafysXo", "sceKernelGetModuleInfoFromAddr", stub_return_zero),
    stub_entry("Fjc4-n1+y2g"),
    implemented_entry("kbw4UHHSYy0", "__pthread_cxa_finalize", stub_return_zero),
    implemented_entry("NhpspxdjEKU", "_nanosleep", hle_nanosleep),
    implemented_entry("6Z83sYWFlA8", "_exit", stub_return_zero),
    implemented_entry("0NTHN1NKONI", "sceKernelConvertLocaltimeToUtc", stub_return_zero),
    implemented_entry("6xVpy0Fdq+I", "_sigprocmask", stub_return_zero),
    stub_entry("djxxOmW6-aw"),
    implemented_entry("hHlZQUnlxSM", "getrusage", stub_return_zero),
    implemented_entry("-o5uEDpN+oY", "sceKernelConvertUtcToLocaltime", stub_return_zero),
    implemented_entry("lLMT9vJAck0", "clock_gettime", hle_clock_gettime),
    implemented_entry("QBi7HCK03hw", "sceKernelClockGettime", hle_clock_gettime),
    implemented_entry("geDaqgH9lTg", "scePthreadKeyCreate", hle_pthread_key_create),
    implemented_entry("PrdHuuDekhY", "scePthreadKeyDelete", hle_pthread_key_delete),
    implemented_entry("+BzXYkqYeLE", "scePthreadSetspecific", hle_pthread_setspecific),
    implemented_entry("eoht7mQOCmo", "scePthreadGetspecific", hle_pthread_getspecific),
    implemented_entry("Op8TBGY5KHg", "pthread_cond_wait", hle_cond_wait),
    implemented_entry("mkx2fVhNMsg", "pthread_cond_broadcast", hle_cond_broadcast),
    implemented_entry("0Cq8ipKr9n0", "sceKernelUtimes", stub_return_zero),
    implemented_entry("WlyEA-sLDf0", "sceKernelTruncate", hle_kernel_reject_write),
    implemented_entry("fgIsQ10xYVA", "sceKernelChmod", hle_kernel_reject_write),
    implemented_entry("8+s5BzZjxSg", "scePthreadAttrGetaffinity", stub_return_zero),
    implemented_entry("bIHoZCTomsI", "scePthreadRwlockTrywrlock", hle_rwlock_trywrlock),
    implemented_entry("XD3mDeybCnk", "scePthreadRwlockTryrdlock", hle_rwlock_tryrdlock),
    implemented_entry("adh--6nIqTk", "scePthreadRwlockTimedwrlock", hle_rwlock_timedwrlock),
    implemented_entry("iPtZRWICjrM", "scePthreadRwlockTimedrdlock", hle_rwlock_timedrdlock),
    stub_entry("B2n8aDorSH4"),
    stub_entry("PZQhiiLXRFs"),
    stub_entry("q2y-wDIVWZA"),
    stub_entry("Hc4CaR6JBL0"),
    // --- Variantes POSIX / PS5 adicionales de Fase 5 ---
    implemented_entry("BPE9s9vQQXo", "mmap", hle_mmap),
    implemented_entry("UqDGjXA5yUM", "munmap", hle_munmap),
    implemented_entry("YQOfxL4QfeU", "mprotect", stub_return_zero),
    implemented_entry("QcteRwbsnV0", "usleep", hle_usleep),
    implemented_entry("mL8NDH86iQI", "sceKernelMapNamedFlexibleMemory", hle_map_flexible_memory),
    implemented_entry("How7B8Oet6k", "scePthreadGetname", hle_pthread_getname),
    implemented_entry("EotR8a3ASf4", "pthread_self", hle_pthread_self),
    implemented_entry("Z4QosVuAsA0", "pthread_once", hle_pthread_once),
    implemented_entry("ttHNfU+qDBU", "pthread_mutex_init", hle_mutex_init),
    implemented_entry("ltCfaGr2JGE", "pthread_mutex_destroy", hle_mutex_destroy),
    implemented_entry("K-jXhbt2gn4", "pthread_mutex_trylock", hle_mutex_trylock),
    implemented_entry("ytQULN-nhL4", "pthread_rwlock_init", hle_rwlock_init),
    implemented_entry("1471ajPzxh0", "pthread_rwlock_destroy", hle_rwlock_destroy),
    implemented_entry("0TyVk4MSLt0", "pthread_cond_init", hle_cond_init),
    implemented_entry("RXXqi4CtF8w", "pthread_cond_destroy", hle_cond_destroy),
    implemented_entry("2MOy+rUfuhQ", "pthread_cond_signal", hle_cond_signal),
    implemented_entry("mqULNdimTn0", "pthread_key_create", hle_pthread_key_create),
    implemented_entry("6BpEZuDT7YI", "pthread_key_delete", hle_pthread_key_delete),
    implemented_entry("0-KXaS70xy4", "pthread_getspecific", hle_pthread_getspecific),
    implemented_entry("WrOLvHU0yQM", "pthread_setspecific", hle_pthread_setspecific),
    // --- Fase 7: EventFlags (`sceKernel*Eflag` / `sceKernel*EventFlag`) y Semaforos extra ---
    implemented_entry("AZsQzbqYWsM", "sceKernelCreateEflag", hle_create_eflag),
    implemented_entry("y63GYK7cd5k", "sceKernelDeleteEflag", hle_delete_eflag),
    implemented_entry("fqcQCt1fVo8", "sceKernelSetEflag", hle_set_eflag),
    implemented_entry("694vLRxGK0c", "sceKernelClearEflag", hle_clear_eflag),
    implemented_entry("spVXA2WPeCY", "sceKernelWaitEflag", hle_wait_eflag),
    implemented_entry("wkbqGgWHqQ8", "sceKernelPollEflag", hle_poll_eflag),
    implemented_entry("eHVzVdmi9GU", "sceKernelCancelEflag", hle_cancel_eflag),
    implemented_entry("BpFoboUJoZU", "sceKernelCreateEventFlag", hle_create_eflag),
    implemented_entry("8mql9OcQnd4", "sceKernelDeleteEventFlag", hle_delete_eflag),
    implemented_entry("IOnSvHzqu6A", "sceKernelSetEventFlag", hle_set_eflag),
    implemented_entry("7uhBFWRAS60", "sceKernelClearEventFlag", hle_clear_eflag),
    implemented_entry("JTvBflhYazQ", "sceKernelWaitEventFlag", hle_wait_eflag),
    implemented_entry("9lvj5DjHZiA", "sceKernelPollEventFlag", hle_poll_eflag),
    implemented_entry("PZku4ZrXJqg", "sceKernelCancelEventFlag", hle_cancel_eflag),
    implemented_entry("12wOHk8ywb0", "sceKernelPollSema", hle_poll_sema),
    implemented_entry("4DM06U2BNEY", "sceKernelCancelSema", hle_cancel_sema),
];

/// Registra las entradas de `libkernel` en el despachador HLE.
pub fn register(dispatcher: &mut HleDispatcher) {
    dispatcher.register_entries(KERNEL_ENTRIES);
}
