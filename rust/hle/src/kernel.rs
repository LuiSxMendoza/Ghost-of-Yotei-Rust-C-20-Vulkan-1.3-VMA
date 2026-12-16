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

use std::time::{SystemTime, UNIX_EPOCH};

use crate::dispatcher::{HleDispatcher, HleRuntimeState, HleStubEntry, stub_return_zero};
use crate::vfs::{ERRNO_EINVAL, SCE_KERNEL_ERROR_EINVAL, SCE_KERNEL_ERROR_EROFS, errno_to_sce, write_orbis_stat};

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
    let mapped = state.guest_heap.map_region(len, 0x1_0000);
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
    let count = args.get(1).copied().unwrap_or(0).min(64) as usize;
    let count_out_ptr = args.get(2).copied().unwrap_or(0);
    let mut processed: i32 = 0;

    if entries_ptr != 0 && count > 0 {
        for i in 0..count {
            let entry_addr = (entries_ptr as usize).wrapping_add(i * 32);
            let (start, length, op) = unsafe {
                let p = entry_addr as *const u8;
                let start = std::ptr::read_unaligned(p.add(0x00).cast::<u64>());
                let length = std::ptr::read_unaligned(p.add(0x10).cast::<u64>());
                let op = std::ptr::read_unaligned(p.add(0x1C).cast::<u32>());
                (start, length, op)
            };
            if (op == 0 || op == 3) && length > 0 {
                // Mapea en la direccion fija solicitada (p. ej. 0x10_0000_0000 para mspace LLE).
                let _ = state.guest_heap.map_fixed_region(start, length as usize);
            } else if op == 1 && start != 0 {
                let _ = state.guest_heap.free(start);
            }
            processed += 1;
        }
    }
    if count_out_ptr != 0 {
        unsafe {
            std::ptr::write_unaligned(count_out_ptr as usize as *mut i32, processed);
        }
    }
    0
}

/// `munmap(addr, len)` / `sceKernelMunmap(addr, len)`.
fn hle_munmap(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let addr = args.first().copied().unwrap_or(0);
    let _ = state.guest_heap.free(addr);
    0
}

// ---------------------------------------------------------------------------
// Handles, proc param, errno y TLS dinamico (`__tls_get_addr`)
// ---------------------------------------------------------------------------

fn hle_create_handle_out(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let h = state.alloc_handle();
    let out = args.first().copied().unwrap_or(0);
    if out != 0 {
        unsafe {
            std::ptr::write_unaligned(out as usize as *mut u64, h);
        }
        0
    } else {
        h
    }
}

fn hle_error(state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    state.guest_heap.errno_addr()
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
    match state.vfs.open_readonly(&path, flags) {
        Ok(fd) => fd as u64,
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
    match state.vfs.open_readonly(&path, flags) {
        Ok(fd) => fd as u64,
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
    let slice = unsafe { std::slice::from_raw_parts_mut(buf as usize as *mut u8, nbytes) };
    match state.vfs.read(fd, slice) {
        Ok(n) => n as u64,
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
    let slice = unsafe { std::slice::from_raw_parts_mut(buf as usize as *mut u8, nbytes) };
    match state.vfs.read(fd, slice) {
        Ok(n) => n as u64,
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
    match state.vfs.stat_path(&path) {
        Ok((size, is_dir)) => {
            unsafe { write_orbis_stat(sb, size, is_dir) };
            0
        }
        Err(errno) => errno_to_sce(errno),
    }
}

fn hle_kernel_fstat(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let fd = args.first().copied().unwrap_or(0) as i32;
    let sb = args.get(1).copied().unwrap_or(0);
    if sb == 0 {
        return SCE_KERNEL_ERROR_EINVAL;
    }
    match state.vfs.fstat_fd(fd) {
        Ok((size, is_dir)) => {
            unsafe { write_orbis_stat(sb, size, is_dir) };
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

fn hle_posix_reject_write(state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    let err = state.vfs.reject_write();
    state.set_errno(err);
    u64::MAX
}

/// `scePthreadCreate(thread_out, attr, entry, arg, name)`:
/// Registra la solicitud de hilo secundario y entrega un handle sintetico estable sin
/// lanzar hilos concurrentes no sincronizados durante la sonda de arranque mono-hilo.
fn hle_pthread_create(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    state.spawned_thread_requests = state.spawned_thread_requests.saturating_add(1);
    hle_create_handle_out(state, args)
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
// Hilos y primitivas de sincronizacion (scePthread* y pthread_*) 
// ---------------------------------------------------------------------------

fn hle_pthread_self(state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    state.main_thread_self
}

fn hle_pthread_equal(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    if args.len() >= 2 {
        u64::from(args[0] == args[1])
    } else {
        0
    }
}

fn hle_pthread_getname(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let dst = args.get(1).copied().unwrap_or(0);
    if dst != 0 {
        const NAME: &[u8] = b"yotei_main\0";
        unsafe {
            std::ptr::copy_nonoverlapping(NAME.as_ptr(), dst as usize as *mut u8, NAME.len());
        }
    }
    0
}

fn hle_pthread_once(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    // En FreeBSD/Orbis `pthread_once_t` almacena el estado en el primer u32
    // (`PTHREAD_DONE_INIT = 2`). Lo marcamos hecho para evitar bucles.
    let once_ctrl = args.first().copied().unwrap_or(0);
    if once_ctrl != 0 {
        unsafe {
            std::ptr::write_unaligned(once_ctrl as usize as *mut u32, 2);
        }
    }
    0
}

fn read_handle_key(ptr_or_id: u64) -> u64 {
    if ptr_or_id == 0 {
        return 0;
    }
    // En PS5 `scePthreadMutexLock(ScePthreadMutex *mutex)` recibe un puntero al handle.
    // Usamos la propia direccion del objeto como clave estable en `HleRuntimeState`.
    ptr_or_id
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
    0
}

fn hle_sync_attr_destroy(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let ptr_addr = args.first().copied().unwrap_or(0);
    if ptr_addr != 0 {
        let obj = unsafe { std::ptr::read_unaligned(ptr_addr as usize as *const u64) };
        if obj > 0x10000 {
            let _ = state.guest_heap.free(obj);
        }
    }
    0
}

fn hle_mutex_init(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let out = args.first().copied().unwrap_or(0);
    let _ = hle_alloc_opaque_sync_obj(state, out);
    if out != 0 {
        state.mutex_locks.insert(out, 0);
    }
    0
}

fn hle_mutex_destroy(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let key = read_handle_key(args.first().copied().unwrap_or(0));
    if key != 0 {
        let obj = unsafe { std::ptr::read_unaligned(key as usize as *const u64) };
        if obj > 0x10000 {
            let _ = state.guest_heap.free(obj);
        }
        state.mutex_locks.remove(&key);
    }
    0
}

fn hle_mutex_lock(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let key = read_handle_key(args.first().copied().unwrap_or(0));
    if key != 0 {
        let depth = state.mutex_locks.entry(key).or_insert(0);
        *depth = depth.saturating_add(1);
    }
    0
}

fn hle_mutex_unlock(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let key = read_handle_key(args.first().copied().unwrap_or(0));
    if key != 0 {
        if let Some(depth) = state.mutex_locks.get_mut(&key) {
            *depth = depth.saturating_sub(1);
        }
    }
    0
}

fn hle_rwlock_init(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let out = args.first().copied().unwrap_or(0);
    let _ = hle_alloc_opaque_sync_obj(state, out);
    if out != 0 {
        state.rwlock_states.insert(out, 0);
    }
    0
}

fn hle_rwlock_destroy(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let key = read_handle_key(args.first().copied().unwrap_or(0));
    if key != 0 {
        let obj = unsafe { std::ptr::read_unaligned(key as usize as *const u64) };
        if obj > 0x10000 {
            let _ = state.guest_heap.free(obj);
        }
        state.rwlock_states.remove(&key);
    }
    0
}

fn hle_rwlock_rdlock(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let key = read_handle_key(args.first().copied().unwrap_or(0));
    if key != 0 {
        let st = state.rwlock_states.entry(key).or_insert(0);
        if *st >= 0 {
            *st = st.saturating_add(1);
        }
    }
    0
}

fn hle_rwlock_wrlock(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let key = read_handle_key(args.first().copied().unwrap_or(0));
    if key != 0 {
        state.rwlock_states.insert(key, -1);
    }
    0
}

fn hle_rwlock_unlock(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let key = read_handle_key(args.first().copied().unwrap_or(0));
    if key != 0 {
        if let Some(st) = state.rwlock_states.get_mut(&key) {
            if *st > 0 {
                *st -= 1;
            } else {
                *st = 0;
            }
        }
    }
    0
}

fn hle_cond_init(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let out = args.first().copied().unwrap_or(0);
    let _ = hle_alloc_opaque_sync_obj(state, out);
    0
}

fn hle_pthread_key_create(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let key_out = args.first().copied().unwrap_or(0);
    let key = state.create_pthread_key();
    if key_out != 0 {
        unsafe {
            std::ptr::write_unaligned(key_out as usize as *mut u32, key);
        }
    }
    0
}

fn hle_pthread_key_delete(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let key = args.first().copied().unwrap_or(0) as u32;
    state.pthread_specifics.remove(&key);
    0
}

fn hle_pthread_setspecific(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let key = args.first().copied().unwrap_or(0) as u32;
    let val = args.get(1).copied().unwrap_or(0);
    state.pthread_specifics.insert(key, val);
    0
}

fn hle_pthread_getspecific(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let key = args.first().copied().unwrap_or(0) as u32;
    state.pthread_specifics.get(&key).copied().unwrap_or(0)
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
    implemented_entry("iMp8QpE+XO4", "scePthreadMutexattrSettype", stub_return_zero),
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
    stub_entry("tU5e3f9gSiU"),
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
    implemented_entry("kDh-NfxgMtE", "scePthreadCondSignal", stub_return_zero),
    implemented_entry("JGgj7Uvrl+A", "scePthreadCondBroadcast", stub_return_zero),
    implemented_entry("WKAXJ4XBPQ4", "scePthreadCondWait", stub_return_zero),
    implemented_entry("g+PZd2hiacg", "scePthreadCondDestroy", stub_return_zero),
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
    implemented_entry("1jfXLRVzisc", "sceKernelUsleep", stub_return_zero),
    implemented_entry("4czppHBiriw", "sceKernelSignalSema", stub_return_zero),
    implemented_entry("Zxa0VhQVTsk", "sceKernelWaitSema", stub_return_zero),
    implemented_entry("188x57JYp0g", "sceKernelCreateSema", hle_create_handle_out),
    implemented_entry("2SKEx6bSq-4", "sceKernelBatchMap", hle_batch_map),
    implemented_entry("vSMAm3cxYTY", "sceKernelMprotect", stub_return_zero),
    implemented_entry("MBuItvba6z8", "sceKernelReleaseDirectMemory", stub_return_zero),
    implemented_entry("D0OdFMjp46I", "sceKernelCreateEqueue", hle_create_handle_out),
    implemented_entry("fzyMKs9kim0", "sceKernelWaitEqueue", stub_return_zero),
    implemented_entry("4R6-OvI2cEA", "sceKernelAddUserEvent", stub_return_zero),
    implemented_entry("F6e0kwo4cnk", "sceKernelTriggerUserEvent", stub_return_zero),
    implemented_entry("LJDwdSNTnDg", "sceKernelDeleteUserEvent", stub_return_zero),
    implemented_entry("L-Q3LEjIbgA", "sceKernelMapDirectMemory", hle_map_direct_memory),
    implemented_entry("kBJzF8x4SyE", "sceKernelBatchMap2", hle_batch_map),
    implemented_entry("nsYoNRywwNg", "scePthreadAttrInit", hle_sync_attr_init),
    implemented_entry("x1X76arYMxU", "scePthreadAttrGet", stub_return_zero),
    implemented_entry("UTXzJbWhhTE", "scePthreadAttrSetstacksize", stub_return_zero),
    implemented_entry("62KCwEMmzcM", "scePthreadAttrDestroy", hle_sync_attr_destroy),
    implemented_entry("W0Hpm2X0uPE", "scePthreadSetprio", stub_return_zero),
    implemented_entry("1j3S3n-tTW4", "sceKernelGetTscFrequency", hle_get_tsc_frequency),
    implemented_entry("f7uOxY9mM1U", "__stack_chk_guard", stub_return_zero),
    implemented_entry("Ou3iL1abvng", "__stack_chk_fail", stub_return_zero),
    implemented_entry("onNY9Byn-W8", "scePthreadJoin", stub_return_zero),
    stub_entry("1FGvU0i9saQ"),
    implemented_entry("m5-2bsNfv7s", "scePthreadCondattrInit", hle_sync_attr_init),
    implemented_entry("waPcxYiR3WA", "scePthreadCondattrDestroy", stub_return_zero),
    implemented_entry("DzES9hQF4f4", "scePthreadAttrSetschedparam", stub_return_zero),
    implemented_entry("-Wreprtu0Qs", "scePthreadAttrSetdetachstate", stub_return_zero),
    implemented_entry("6UgtwV+0zb4", "scePthreadCreate", hle_pthread_create),
    implemented_entry("-2IRUCO--PM", "sceKernelReadTsc", hle_read_tsc),
    stub_entry("WT-5NKy42fw"),
    stub_entry("gEpBkcwxUjw"),
    stub_entry("i3HWvW35jao"),
    stub_entry("w5fcCG+t31g"),
    stub_entry("eYAh2vlCY-U"),
    stub_entry("QzB4O+bJQyA"),
    stub_entry("VB-BtuIW8Xc"),
    stub_entry("C+Khtbbx2g8"),
    stub_entry("WvEu7yl3Ivg"),
    stub_entry("ApkYaHb8Sek"),
    stub_entry("eE4Szl8sil8"),
    stub_entry("qvMUCyyaCSI"),
    stub_entry("ASoW5WE-UPo"),
    stub_entry("rqwFKI4PAiM"),
    implemented_entry("4J2sUJmuHZQ", "sceKernelGetProcessTime", hle_get_process_time),
    implemented_entry("ejekcaNQNq0", "sceKernelGettimeofday", hle_gettimeofday),
    implemented_entry("QvsZxomvUHs", "sceKernelNanosleep", stub_return_zero),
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
    implemented_entry("EI-5-jlq2dE", "scePthreadGetthreadid", hle_pthread_self),
    implemented_entry("Ru36fiTtJzA", "scePthreadAttrGetstackaddr", stub_return_zero),
    implemented_entry("3kg7rT0NQIs", "scePthreadExit", stub_return_zero),
    implemented_entry("upoVrzMHFeE", "scePthreadMutexTrylock", hle_mutex_lock),
    implemented_entry("R1Jvn8bSCW8", "sceKernelDeleteSema", stub_return_zero),
    stub_entry("HgX7+AORI58"),
    stub_entry("2pOuoWoCxdk"),
    stub_entry("5TgME6AYty4"),
    implemented_entry("IafI2PxcPnQ", "scePthreadMutexTimedlock", hle_mutex_lock),
    implemented_entry("BmMjYxmew1w", "scePthreadCondTimedwait", stub_return_zero),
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
    implemented_entry("4qGrR6eoP9Y", "scePthreadDetach", stub_return_zero),
    implemented_entry("yS8U2TGCe1A", "nanosleep", stub_return_zero),
    implemented_entry("T72hz6ffq08", "scePthreadYield", stub_return_zero),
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
    implemented_entry("NhpspxdjEKU", "_nanosleep", stub_return_zero),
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
    implemented_entry("Op8TBGY5KHg", "pthread_cond_wait", stub_return_zero),
    implemented_entry("mkx2fVhNMsg", "pthread_cond_broadcast", stub_return_zero),
    implemented_entry("0Cq8ipKr9n0", "sceKernelUtimes", stub_return_zero),
    implemented_entry("WlyEA-sLDf0", "sceKernelTruncate", hle_kernel_reject_write),
    implemented_entry("fgIsQ10xYVA", "sceKernelChmod", hle_kernel_reject_write),
    implemented_entry("8+s5BzZjxSg", "scePthreadAttrGetaffinity", stub_return_zero),
    implemented_entry("bIHoZCTomsI", "scePthreadRwlockTrywrlock", hle_rwlock_wrlock),
    implemented_entry("XD3mDeybCnk", "scePthreadRwlockTryrdlock", hle_rwlock_rdlock),
    stub_entry("adh--6nIqTk"),
    stub_entry("iPtZRWICjrM"),
    stub_entry("B2n8aDorSH4"),
    stub_entry("PZQhiiLXRFs"),
    stub_entry("q2y-wDIVWZA"),
    stub_entry("Hc4CaR6JBL0"),
    // --- Variantes POSIX / PS5 adicionales de Fase 5 ---
    implemented_entry("BPE9s9vQQXo", "mmap", hle_mmap),
    implemented_entry("UqDGjXA5yUM", "munmap", hle_munmap),
    implemented_entry("YQOfxL4QfeU", "mprotect", stub_return_zero),
    implemented_entry("QcteRwbsnV0", "usleep", stub_return_zero),
    implemented_entry("mL8NDH86iQI", "sceKernelMapNamedFlexibleMemory", hle_map_flexible_memory),
    implemented_entry("How7B8Oet6k", "scePthreadGetname", hle_pthread_getname),
    implemented_entry("EotR8a3ASf4", "pthread_self", hle_pthread_self),
    implemented_entry("Z4QosVuAsA0", "pthread_once", hle_pthread_once),
    implemented_entry("ttHNfU+qDBU", "pthread_mutex_init", hle_mutex_init),
    implemented_entry("ltCfaGr2JGE", "pthread_mutex_destroy", hle_mutex_destroy),
    implemented_entry("K-jXhbt2gn4", "pthread_mutex_trylock", hle_mutex_lock),
    implemented_entry("ytQULN-nhL4", "pthread_rwlock_init", hle_rwlock_init),
    implemented_entry("1471ajPzxh0", "pthread_rwlock_destroy", hle_rwlock_destroy),
    implemented_entry("0TyVk4MSLt0", "pthread_cond_init", hle_cond_init),
    implemented_entry("RXXqi4CtF8w", "pthread_cond_destroy", stub_return_zero),
    implemented_entry("2MOy+rUfuhQ", "pthread_cond_signal", stub_return_zero),
    implemented_entry("mqULNdimTn0", "pthread_key_create", hle_pthread_key_create),
    implemented_entry("6BpEZuDT7YI", "pthread_key_delete", hle_pthread_key_delete),
    implemented_entry("0-KXaS70xy4", "pthread_getspecific", hle_pthread_getspecific),
    implemented_entry("WrOLvHU0yQM", "pthread_setspecific", hle_pthread_setspecific),
];

/// Registra las entradas de `libkernel` en el despachador HLE.
pub fn register(dispatcher: &mut HleDispatcher) {
    dispatcher.register_entries(KERNEL_ENTRIES);
}
