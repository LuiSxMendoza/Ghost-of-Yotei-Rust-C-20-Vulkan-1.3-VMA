//! Cobertura HLE de `libc` (138 NIDs importados en `eboot.bin`).
//!
//! En Fase 5 los servicios clave de `libc` dejan de devolver `NULL`/`0` ciego:
//! - Heap real (`malloc`/`calloc`/`realloc`/`free`/`memalign`/`posix_memalign`/
//!   `aligned_alloc`) y mspaces (`sceLibcMspace*`) respaldados por `GuestAllocator`.
//! - Guardas C++ (`__cxa_guard_acquire` devuelve `1` la primera vez para que el
//!   invitado ejecute su inicializacion estatica, `__cxa_guard_release` la marca
//!   como completada y `__cxa_guard_abort` la libera).
//! - `atexit` / `__cxa_atexit` con registro de callbacks en `HleRuntimeState`.
//! - Memoria y cadenas (`memcpy`, `memmove`, `memset`, `memcmp`, `strlen`,
//!   `strcmp`, `strncmp`, `strcpy`, `strchr`, `strrchr`, `memchr`, etc.).
//! - `__error()` devuelve la direccion del `errno` invitado; `_init_env`,
//!   `catchReturnFromMain`, `_Mtx_*`, `_Getpctype*`, `_Stdout`/`_Stderr`,
//!   `time`/`gmtime` y stubs seguros para funciones matematicas/de formato.

use std::time::{SystemTime, UNIX_EPOCH};

use crate::dispatcher::{HleDispatcher, HleRuntimeState, HleStubEntry, stub_return_zero};
use crate::guest_heap::{ensure_guest_range_readable, ensure_guest_range_writable};
use crate::vfs::{ERRNO_EBADF, ERRNO_EROFS};

const MODULE: &str = "libc";

const MAX_CSTR_LEN: usize = 1 << 20;

/// Lee una cadena C de la memoria invitada (acotada a `MAX_CSTR_LEN`).
/// Si `ptr == 0` devuelve una cadena vacia para no provocar accesos invalidos.
unsafe fn read_cstr(ptr: u64) -> Vec<u8> {
    let mut out = Vec::new();
    if ptr == 0 {
        return out;
    }
    let mut cur = ptr as usize as *const u8;
    while out.len() < MAX_CSTR_LEN {
        let b = *cur;
        if b == 0 {
            break;
        }
        out.push(b);
        cur = cur.add(1);
    }
    out
}

// ---------------------------------------------------------------------------
// Heap / mspaces respaldados por GuestAllocator
// ---------------------------------------------------------------------------

fn hle_malloc(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let size = args.first().copied().unwrap_or(0) as usize;
    state.guest_heap.alloc(size, 16)
}

fn hle_calloc(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let nmemb = args.first().copied().unwrap_or(0) as usize;
    let size = args.get(1).copied().unwrap_or(0) as usize;
    state.guest_heap.calloc(nmemb, size)
}

fn hle_realloc(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let ptr = args.first().copied().unwrap_or(0);
    let size = args.get(1).copied().unwrap_or(0) as usize;
    state.guest_heap.realloc(ptr, size, 16)
}

fn hle_free(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let ptr = args.first().copied().unwrap_or(0);
    let _ = state.guest_heap.free(ptr);
    0
}

fn hle_memalign(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let align = args.first().copied().unwrap_or(16) as usize;
    let size = args.get(1).copied().unwrap_or(0) as usize;
    state.guest_heap.alloc(size, align.max(16))
}

fn hle_posix_memalign(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let out_ptr = args.first().copied().unwrap_or(0);
    let align = args.get(1).copied().unwrap_or(16) as usize;
    let size = args.get(2).copied().unwrap_or(0) as usize;
    let addr = state.guest_heap.alloc(size, align.max(16));
    if addr == 0 {
        return 12; // ENOMEM
    }
    if out_ptr != 0 {
        unsafe {
            std::ptr::write_unaligned(out_ptr as usize as *mut u64, addr);
        }
    }
    0
}

fn hle_aligned_alloc(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let align = args.first().copied().unwrap_or(16) as usize;
    let size = args.get(1).copied().unwrap_or(0) as usize;
    state.guest_heap.alloc(size, align.max(16))
}

/// `sceLibcMspaceCreate(name, base, size, flags)`: crea un mspace logico.
/// Si `base == 0`, reserva un bloque real en `GuestAllocator`.
fn hle_mspace_create(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let base = args.get(1).copied().unwrap_or(0);
    let size = args.get(2).copied().unwrap_or(0) as usize;
    let effective_size = if size == 0 { 1024 * 1024 } else { size };
    let backing = if base != 0 {
        base
    } else {
        state.guest_heap.alloc(effective_size, 64)
    };
    if backing == 0 {
        return 0;
    }
    let handle = state.alloc_handle();
    state.mspaces.insert(handle, (backing, effective_size));
    handle
}

fn hle_mspace_destroy(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let handle = args.first().copied().unwrap_or(0);
    let _ = state.mspaces.remove(&handle);
    0
}

fn hle_mspace_malloc(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let size = args.get(1).copied().unwrap_or(0) as usize;
    state.guest_heap.alloc(size, 16)
}

fn hle_mspace_calloc(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let nmemb = args.get(1).copied().unwrap_or(0) as usize;
    let size = args.get(2).copied().unwrap_or(0) as usize;
    state.guest_heap.calloc(nmemb, size)
}

fn hle_mspace_realloc(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let ptr = args.get(1).copied().unwrap_or(0);
    let size = args.get(2).copied().unwrap_or(0) as usize;
    state.guest_heap.realloc(ptr, size, 16)
}

fn hle_mspace_reallocalign(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let ptr = args.get(1).copied().unwrap_or(0);
    let align = args.get(2).copied().unwrap_or(16) as usize;
    let size = args.get(3).copied().unwrap_or(0) as usize;
    state.guest_heap.realloc(ptr, size, align.max(16))
}

/// `sceLibcMspaceMemalign(mspace, align, size)` — critico en `0x164453f`.
fn hle_mspace_memalign(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let align = args.get(1).copied().unwrap_or(16) as usize;
    let size = args.get(2).copied().unwrap_or(0) as usize;
    let addr = state.guest_heap.alloc(size, align.max(16));
    if addr != 0 {
        addr
    } else {
        // Respaldo minimo garantizado para no devolver NULL al invitado.
        state.guest_heap.alloc(64, align.max(16))
    }
}

fn hle_mspace_free(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let ptr = args.get(1).copied().unwrap_or(0);
    let _ = state.guest_heap.free(ptr);
    0
}

fn hle_mspace_usable_size(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let ptr = args.get(1).copied().unwrap_or(0);
    state.guest_heap.usable_size(ptr) as u64
}

fn hle_libc_param(state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    state.guest_heap.libc_param_addr()
}

// ---------------------------------------------------------------------------
// Guardas C++, atexit y arranque libc
// ---------------------------------------------------------------------------

/// `__cxa_guard_acquire`: devuelve `1` al primer llamador para que ejecute la
/// inicializacion estatica (clave para superar el mspace en `0x167348c`) y `0`
/// si ya estaba inicializada.
fn hle_cxa_guard_acquire(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let guard = args.first().copied().unwrap_or(0);
    if guard == 0 {
        return 1;
    }
    unsafe {
        let ptr = guard as usize as *mut u8;
        if *ptr == 0 {
            *ptr = 1;
            1
        } else {
            0
        }
    }
}

/// `__cxa_guard_release`: marca la guarda como inicializada (`1`).
fn hle_cxa_guard_release(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let guard = args.first().copied().unwrap_or(0);
    if guard != 0 {
        unsafe {
            std::ptr::write_unaligned(guard as usize as *mut u16, 1);
        }
    }
    0
}

/// `__cxa_guard_abort`: reinicia la guarda para permitir reintentar.
fn hle_cxa_guard_abort(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let guard = args.first().copied().unwrap_or(0);
    if guard != 0 {
        unsafe {
            std::ptr::write_unaligned(guard as usize as *mut u16, 0);
        }
    }
    0
}

fn hle_atexit(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let func = args.first().copied().unwrap_or(0);
    if func != 0 {
        state.atexit_handlers.push((func, 0, 0));
    }
    0
}

fn hle_cxa_atexit(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let func = args.first().copied().unwrap_or(0);
    let arg = args.get(1).copied().unwrap_or(0);
    let dso = args.get(2).copied().unwrap_or(0);
    if func != 0 {
        state.atexit_handlers.push((func, arg, dso));
    }
    0
}

fn hle_error(state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    state.guest_heap.errno_addr()
}

fn hle_time(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let out = args.first().copied().unwrap_or(0);
    if out != 0 {
        unsafe {
            std::ptr::write_unaligned(out as usize as *mut u64, now);
        }
    }
    now
}

/// `gmtime` / `gmtime_r`: devuelve un `struct tm` sintetico de 9 enteros (36 B).
fn hle_gmtime(state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    let addr = state.guest_heap.alloc(64, 16);
    if addr == 0 {
        return 0;
    }
    unsafe {
        let p = addr as usize as *mut i32;
        // tm_sec..tm_isdst en cero; tm_year = 126 (2026), tm_mon = 11 (dic).
        *p.add(5) = 126;
        *p.add(4) = 11;
        *p.add(7) = 0;
    }
    addr
}

fn hle_operator_new(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let size = args.first().copied().unwrap_or(0) as usize;
    state.guest_heap.alloc(size, 16)
}

// ---------------------------------------------------------------------------
// Memoria y cadenas
// ---------------------------------------------------------------------------

fn hle_memcpy(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let dst = args.first().copied().unwrap_or(0);
    let src = args.get(1).copied().unwrap_or(0);
    let n = args.get(2).copied().unwrap_or(0) as usize;
    if dst != 0
        && src != 0
        && n > 0
        && ensure_guest_range_readable(src, n)
        && ensure_guest_range_writable(dst, n)
    {
        unsafe {
            std::ptr::copy(src as usize as *const u8, dst as usize as *mut u8, n);
        }
    }
    dst
}

fn hle_memmove(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let dst = args.first().copied().unwrap_or(0);
    let src = args.get(1).copied().unwrap_or(0);
    let n = args.get(2).copied().unwrap_or(0) as usize;
    if dst != 0
        && src != 0
        && n > 0
        && ensure_guest_range_readable(src, n)
        && ensure_guest_range_writable(dst, n)
    {
        unsafe {
            std::ptr::copy(src as usize as *const u8, dst as usize as *mut u8, n);
        }
    }
    dst
}

fn hle_memset(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let dst = args.first().copied().unwrap_or(0);
    let val = args.get(1).copied().unwrap_or(0) as u8;
    let n = args.get(2).copied().unwrap_or(0) as usize;
    if dst != 0 && n > 0 && ensure_guest_range_writable(dst, n) {
        unsafe {
            std::ptr::write_bytes(dst as usize as *mut u8, val, n);
        }
    }
    dst
}

fn hle_memset_s(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let dst = args.first().copied().unwrap_or(0);
    let dstsz = args.get(1).copied().unwrap_or(0) as usize;
    let val = args.get(2).copied().unwrap_or(0) as u8;
    let n = (args.get(3).copied().unwrap_or(0) as usize).min(dstsz);
    if dst != 0 && n > 0 && ensure_guest_range_writable(dst, n) {
        unsafe {
            std::ptr::write_bytes(dst as usize as *mut u8, val, n);
        }
    }
    0
}

fn hle_memcmp(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let a = args.first().copied().unwrap_or(0);
    let b = args.get(1).copied().unwrap_or(0);
    let n = args.get(2).copied().unwrap_or(0) as usize;
    if a == 0 || b == 0 || n == 0 {
        return 0;
    }
    unsafe {
        for i in 0..n {
            let x = *(a as usize as *const u8).add(i);
            let y = *(b as usize as *const u8).add(i);
            if x != y {
                return (x as i64 - y as i64) as u64;
            }
        }
    }
    0
}

fn hle_memchr(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let ptr = args.first().copied().unwrap_or(0);
    let needle = args.get(1).copied().unwrap_or(0) as u8;
    let n = args.get(2).copied().unwrap_or(0) as usize;
    if ptr == 0 {
        return 0;
    }
    unsafe {
        for i in 0..n {
            let p = (ptr as usize as *const u8).add(i);
            if *p == needle {
                return p as usize as u64;
            }
        }
    }
    0
}

fn hle_strlen(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let ptr = args.first().copied().unwrap_or(0);
    if ptr == 0 {
        return 0;
    }
    let mut len = 0usize;
    unsafe {
        while len < MAX_CSTR_LEN && *(ptr as usize as *const u8).add(len) != 0 {
            len += 1;
        }
    }
    len as u64
}

fn hle_strnlen(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let ptr = args.first().copied().unwrap_or(0);
    let max = args.get(1).copied().unwrap_or(0) as usize;
    if ptr == 0 {
        return 0;
    }
    let mut len = 0usize;
    unsafe {
        while len < max && *(ptr as usize as *const u8).add(len) != 0 {
            len += 1;
        }
    }
    len as u64
}

fn hle_strcmp(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let a = args.first().copied().unwrap_or(0);
    let b = args.get(1).copied().unwrap_or(0);
    if a == 0 && b == 0 {
        return 0;
    }
    if a == 0 {
        return u64::MAX;
    }
    if b == 0 {
        return 1;
    }
    unsafe {
        let mut i = 0usize;
        loop {
            let x = *(a as usize as *const u8).add(i);
            let y = *(b as usize as *const u8).add(i);
            if x != y || x == 0 {
                return (x as i64 - y as i64) as u64;
            }
            i += 1;
            if i >= MAX_CSTR_LEN {
                return 0;
            }
        }
    }
}

fn hle_strncmp(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let a = args.first().copied().unwrap_or(0);
    let b = args.get(1).copied().unwrap_or(0);
    let n = args.get(2).copied().unwrap_or(0) as usize;
    if (a == 0 || b == 0) && n == 0 {
        return 0;
    }
    if a == 0 {
        return u64::MAX;
    }
    if b == 0 {
        return 1;
    }
    unsafe {
        for i in 0..n {
            let x = *(a as usize as *const u8).add(i);
            let y = *(b as usize as *const u8).add(i);
            if x != y || x == 0 {
                return (x as i64 - y as i64) as u64;
            }
        }
    }
    0
}

fn hle_strcasecmp(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let a = args.first().copied().unwrap_or(0);
    let b = args.get(1).copied().unwrap_or(0);
    if a == 0 && b == 0 {
        return 0;
    }
    if a == 0 {
        return u64::MAX;
    }
    if b == 0 {
        return 1;
    }
    unsafe {
        let mut i = 0usize;
        loop {
            let x = (*(a as usize as *const u8).add(i)).to_ascii_lowercase();
            let y = (*(b as usize as *const u8).add(i)).to_ascii_lowercase();
            if x != y || x == 0 {
                return (x as i64 - y as i64) as u64;
            }
            i += 1;
            if i >= MAX_CSTR_LEN {
                return 0;
            }
        }
    }
}

fn hle_strncasecmp(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let a = args.first().copied().unwrap_or(0);
    let b = args.get(1).copied().unwrap_or(0);
    let n = args.get(2).copied().unwrap_or(0) as usize;
    if a == 0 && b == 0 {
        return 0;
    }
    if a == 0 {
        return u64::MAX;
    }
    if b == 0 {
        return 1;
    }
    unsafe {
        for i in 0..n {
            let x = (*(a as usize as *const u8).add(i)).to_ascii_lowercase();
            let y = (*(b as usize as *const u8).add(i)).to_ascii_lowercase();
            if x != y || x == 0 {
                return (x as i64 - y as i64) as u64;
            }
        }
    }
    0
}

fn hle_strcpy(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let dst = args.first().copied().unwrap_or(0);
    let src = args.get(1).copied().unwrap_or(0);
    if dst == 0 || src == 0 {
        return dst;
    }
    unsafe {
        let mut i = 0usize;
        loop {
            let b = *(src as usize as *const u8).add(i);
            *(dst as usize as *mut u8).add(i) = b;
            if b == 0 || i >= MAX_CSTR_LEN {
                break;
            }
            i += 1;
        }
    }
    dst
}

fn hle_strncpy(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let dst = args.first().copied().unwrap_or(0);
    let src = args.get(1).copied().unwrap_or(0);
    let n = args.get(2).copied().unwrap_or(0) as usize;
    if dst == 0 || src == 0 {
        return dst;
    }
    unsafe {
        let mut i = 0usize;
        while i < n {
            let b = *(src as usize as *const u8).add(i);
            *(dst as usize as *mut u8).add(i) = b;
            if b == 0 {
                for j in (i + 1)..n {
                    *(dst as usize as *mut u8).add(j) = 0;
                }
                break;
            }
            i += 1;
        }
    }
    dst
}

fn hle_strchr(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let s = args.first().copied().unwrap_or(0);
    let c = args.get(1).copied().unwrap_or(0) as u8;
    if s == 0 {
        return 0;
    }
    unsafe {
        let mut p = s as usize as *const u8;
        loop {
            let b = *p;
            if b == c {
                return p as usize as u64;
            }
            if b == 0 {
                return 0;
            }
            p = p.add(1);
        }
    }
}

fn hle_strrchr(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let s = args.first().copied().unwrap_or(0);
    let c = args.get(1).copied().unwrap_or(0) as u8;
    if s == 0 {
        return 0;
    }
    let mut found = 0u64;
    unsafe {
        let mut p = s as usize as *const u8;
        loop {
            let b = *p;
            if b == c {
                found = p as usize as u64;
            }
            if b == 0 {
                break;
            }
            p = p.add(1);
        }
    }
    found
}

fn hle_strstr(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let hay = args.first().copied().unwrap_or(0);
    let needle = args.get(1).copied().unwrap_or(0);
    if hay == 0 || needle == 0 {
        return 0;
    }
    unsafe {
        let n = read_cstr(needle);
        if n.is_empty() {
            return hay;
        }
        let mut p = hay as usize as *const u8;
        loop {
            let b = *p;
            if b == 0 {
                return 0;
            }
            let mut matched = true;
            for (i, &nb) in n.iter().enumerate() {
                if *p.add(i) != nb {
                    matched = false;
                    break;
                }
            }
            if matched {
                return p as usize as u64;
            }
            p = p.add(1);
        }
    }
}

fn hle_strspn(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let s = args.first().copied().unwrap_or(0);
    let accept = args.get(1).copied().unwrap_or(0);
    if s == 0 || accept == 0 {
        return 0;
    }
    unsafe {
        let set = read_cstr(accept);
        let mut p = s as usize as *const u8;
        let mut count = 0u64;
        loop {
            let b = *p;
            if b == 0 || !set.contains(&b) {
                break;
            }
            count += 1;
            p = p.add(1);
        }
        count
    }
}

fn hle_strerror(state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    // Cadena vacia valida en memoria invitada.
    state.guest_heap.alloc(1, 1)
}

fn hle_swprintf_s(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let out = args.first().copied().unwrap_or(0);
    if out != 0 {
        unsafe {
            std::ptr::write_unaligned(out as usize as *mut u16, 0);
        }
    }
    0
}

/// Formateador ligero `printf`-style para `snprintf`/`sprintf` en modo HLE puro.
/// Permite construir rutas de recursos reales (como `/app0/cache_ps5/all_shaders.xpps`)
/// a partir de los registros SysV (`args`), sin depender de `libc.prx` LLE.
fn format_c_string(fmt: &[u8], varargs: &[u64]) -> Vec<u8> {
    let mut out = Vec::with_capacity(fmt.len() + 32);
    let mut i = 0usize;
    let mut arg_idx = 0usize;
    while i < fmt.len() {
        if fmt[i] != b'%' {
            out.push(fmt[i]);
            i += 1;
            continue;
        }
        i += 1;
        if i >= fmt.len() {
            break;
        }
        if fmt[i] == b'%' {
            out.push(b'%');
            i += 1;
            continue;
        }
        // Flags (-, +, espacio, #, 0)
        let mut zero_pad = false;
        while i < fmt.len() && matches!(fmt[i], b'-' | b'+' | b' ' | b'#' | b'0') {
            if fmt[i] == b'0' {
                zero_pad = true;
            }
            i += 1;
        }
        // Ancho opcional
        let mut width = 0usize;
        while i < fmt.len() && fmt[i].is_ascii_digit() {
            width = width.saturating_mul(10).saturating_add((fmt[i] - b'0') as usize);
            i += 1;
        }
        // Precision opcional (p. ej. `%.Ns` o `%.*s`)
        let mut precision: Option<usize> = None;
        if i < fmt.len() && fmt[i] == b'.' {
            i += 1;
            if i < fmt.len() && fmt[i] == b'*' {
                let p = varargs.get(arg_idx).copied().unwrap_or(0) as usize;
                arg_idx += 1;
                precision = Some(p);
                i += 1;
            } else {
                let mut p = 0usize;
                while i < fmt.len() && fmt[i].is_ascii_digit() {
                    p = p.saturating_mul(10).saturating_add((fmt[i] - b'0') as usize);
                    i += 1;
                }
                precision = Some(p);
            }
        }
        // Modificadores de longitud (h, l, ll, z, j, t)
        let mut is_long = false;
        while i < fmt.len() && matches!(fmt[i], b'h' | b'l' | b'z' | b'j' | b't') {
            if matches!(fmt[i], b'l' | b'z' | b'j' | b't') {
                is_long = true;
            }
            i += 1;
        }
        if i >= fmt.len() {
            break;
        }
        let spec = fmt[i];
        i += 1;
        let raw = varargs.get(arg_idx).copied().unwrap_or(0);
        arg_idx += 1;

        let formatted = match spec {
            b's' => {
                if raw == 0 {
                    "(null)".to_owned()
                } else {
                    let bytes = unsafe { read_cstr(raw) };
                    let slice = match precision {
                        Some(p) => &bytes[..bytes.len().min(p)],
                        None => &bytes[..],
                    };
                    String::from_utf8_lossy(slice).into_owned()
                }
            }
            b'c' => ((raw as u8) as char).to_string(),
            b'd' | b'i' => {
                if is_long {
                    format!("{}", raw as i64)
                } else {
                    format!("{}", raw as i32)
                }
            }
            b'u' => {
                if is_long {
                    format!("{}", raw)
                } else {
                    format!("{}", raw as u32)
                }
            }
            b'x' => {
                if is_long {
                    format!("{:x}", raw)
                } else {
                    format!("{:x}", raw as u32)
                }
            }
            b'X' => {
                if is_long {
                    format!("{:X}", raw)
                } else {
                    format!("{:X}", raw as u32)
                }
            }
            b'p' => format!("0x{:x}", raw),
            _ => String::new(),
        };
        if width > formatted.len() {
            let pad = if zero_pad { b'0' } else { b' ' };
            for _ in 0..(width - formatted.len()) {
                out.push(pad);
            }
        }
        out.extend_from_slice(formatted.as_bytes());
    }
    out
}

/// `snprintf(char *buf, size_t size, const char *fmt, ...)`.
fn hle_snprintf(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let dst = args.first().copied().unwrap_or(0);
    let size = args.get(1).copied().unwrap_or(0) as usize;
    let fmt_ptr = args.get(2).copied().unwrap_or(0);
    if fmt_ptr == 0 {
        return 0;
    }
    let fmt = unsafe { read_cstr(fmt_ptr) };
    let rendered = format_c_string(&fmt, if args.len() > 3 { &args[3..] } else { &[] });
    if dst != 0 && size > 0 {
        let n = rendered.len().min(size - 1);
        if ensure_guest_range_writable(dst, n + 1) {
            unsafe {
                std::ptr::copy_nonoverlapping(rendered.as_ptr(), dst as usize as *mut u8, n);
                *(dst as usize as *mut u8).add(n) = 0;
            }
        }
    }
    rendered.len() as u64
}

/// `sprintf(char *buf, const char *fmt, ...)`.
fn hle_sprintf(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let dst = args.first().copied().unwrap_or(0);
    let fmt_ptr = args.get(1).copied().unwrap_or(0);
    if fmt_ptr == 0 {
        return 0;
    }
    let fmt = unsafe { read_cstr(fmt_ptr) };
    let rendered = format_c_string(&fmt, if args.len() > 2 { &args[2..] } else { &[] });
    if dst != 0 && ensure_guest_range_writable(dst, rendered.len() + 1) {
        unsafe {
            std::ptr::copy_nonoverlapping(
                rendered.as_ptr(),
                dst as usize as *mut u8,
                rendered.len(),
            );
            *(dst as usize as *mut u8).add(rendered.len()) = 0;
        }
    }
    rendered.len() as u64
}

fn hle_puts(_state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    0
}

fn hle_putchar(_state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    0
}

/// `fopen(path, mode)`: abre archivos exclusivamente en modo SOLO LECTURA
/// bajo `/app0/` -> `game_root_dir`. Cualquier modo con escritura (`w`, `a`, `+`)
/// se rechaza con `errno = EROFS` y retorna `NULL` (0).
fn hle_fopen(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let path_ptr = args.first().copied().unwrap_or(0);
    let mode_ptr = args.get(1).copied().unwrap_or(0);
    if path_ptr == 0 {
        state.set_errno(ERRNO_EBADF);
        return 0;
    }
    let path_bytes = unsafe { read_cstr(path_ptr) };
    let path_str = String::from_utf8_lossy(&path_bytes);
    let mode_str = if mode_ptr != 0 {
        let mode_bytes = unsafe { read_cstr(mode_ptr) };
        String::from_utf8_lossy(&mode_bytes).into_owned()
    } else {
        "rb".to_owned()
    };
    let errno_addr = state.current_errno_addr();
    match state.vfs.prepare_fopen_job(&path_str, &mode_str, errno_addr) {
        Ok(job) => {
            state.pending_blocking_op = Some(crate::sync::PendingBlockingOp::VfsOpen(job));
            0
        }
        Err(errno) => {
            state.set_errno(errno);
            0
        }
    }
}

/// `fclose(FILE *stream)`: cierra un stream abierto por `hle_fopen`.
fn hle_fclose(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let stream = args.first().copied().unwrap_or(0);
    if stream == 0 {
        return u64::MAX;
    }
    match state.vfs.fclose(stream) {
        Ok(()) => 0,
        Err(errno) => {
            state.set_errno(errno);
            u64::MAX
        }
    }
}

/// `fread(ptr, size, nmemb, stream)`: lee elementos reales desde el VFS solo lectura.
fn hle_fread(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let dst = args.first().copied().unwrap_or(0);
    let elem_size = args.get(1).copied().unwrap_or(0) as usize;
    let nmemb = args.get(2).copied().unwrap_or(0) as usize;
    let stream = args.get(3).copied().unwrap_or(0);
    if dst == 0 || elem_size == 0 || nmemb == 0 {
        return 0;
    }
    let Some(fd) = state.vfs.stream_fd(stream) else {
        state.set_errno(ERRNO_EBADF);
        return 0;
    };
    let total = elem_size.saturating_mul(nmemb);
    let errno_addr = state.current_errno_addr();
    match state
        .vfs
        .prepare_read_job(fd, dst, total, elem_size, true, true, errno_addr)
    {
        Ok(job) => {
            state.pending_blocking_op = Some(crate::sync::PendingBlockingOp::VfsRead(job));
            0
        }
        Err(errno) => {
            state.set_errno(errno);
            0
        }
    }
}

/// `fwrite(ptr, size, nmemb, stream)`: rechaza escritura en disco con `EROFS`.
/// Solo descarta sin error si apunta a los descriptores sinteticos `stdout`/`stderr`.
fn hle_fwrite(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let nmemb = args.get(2).copied().unwrap_or(0);
    let stream = args.get(3).copied().unwrap_or(0);
    if stream == state.guest_heap.std_file_addr(1) || stream == state.guest_heap.std_file_addr(2) {
        return nmemb;
    }
    let err = state.vfs.reject_write();
    state.set_errno(err);
    0
}

/// `fseek(stream, offset, whence)`: mueve el cursor del archivo en el VFS solo lectura.
fn hle_fseek(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let stream = args.first().copied().unwrap_or(0);
    let offset = args.get(1).copied().unwrap_or(0) as i64;
    let whence = args.get(2).copied().unwrap_or(0) as i32;
    let Some(fd) = state.vfs.stream_fd(stream) else {
        state.set_errno(ERRNO_EBADF);
        return u64::MAX;
    };
    match state.vfs.seek(fd, offset, whence) {
        Ok(_) => 0,
        Err(errno) => {
            state.set_errno(errno);
            u64::MAX
        }
    }
}

/// `ftell(stream)`: devuelve la posicion actual en bytes del stream VFS.
fn hle_ftell(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let stream = args.first().copied().unwrap_or(0);
    let Some(fd) = state.vfs.stream_fd(stream) else {
        state.set_errno(ERRNO_EBADF);
        return u64::MAX;
    };
    match state.vfs.tell(fd) {
        Ok(pos) => pos,
        Err(errno) => {
            state.set_errno(errno);
            u64::MAX
        }
    }
}

/// `feof(stream)`: devuelve `1` si el stream alcanzo fin de archivo, `0` en caso contrario.
fn hle_feof(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let stream = args.first().copied().unwrap_or(0);
    let Some(fd) = state.vfs.stream_fd(stream) else {
        return 1;
    };
    if state.vfs.is_eof(fd) { 1 } else { 0 }
}

fn hle_fputs(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let stream = args.get(1).copied().unwrap_or(0);
    if stream == state.guest_heap.std_file_addr(1) || stream == state.guest_heap.std_file_addr(2) {
        return 0;
    }
    state.set_errno(ERRNO_EROFS);
    u64::MAX
}

fn hle_rand(_state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    0
}

fn hle_qsort(_state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    0
}

fn hle_bsearch(_state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    0
}

fn hle_atof(_state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    0
}

fn parse_i64(s: &[u8], base: u32) -> i64 {
    let text = String::from_utf8_lossy(s);
    let trimmed = text.trim_start();
    if base == 0 {
        if let Some(rest) = trimmed.strip_prefix("0x").or_else(|| trimmed.strip_prefix("0X")) {
            i64::from_str_radix(rest, 16).unwrap_or(0)
        } else if trimmed.starts_with('0') && trimmed.len() > 1 {
            i64::from_str_radix(&trimmed[1..], 8).unwrap_or(0)
        } else {
            trimmed.parse::<i64>().unwrap_or(0)
        }
    } else {
        i64::from_str_radix(trimmed, base.max(2)).unwrap_or_else(|_| trimmed.parse::<i64>().unwrap_or(0))
    }
}

fn hle_strtol(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let ptr = args.first().copied().unwrap_or(0);
    let base = args.get(2).copied().unwrap_or(10) as u32;
    if ptr == 0 {
        return 0;
    }
    let bytes = unsafe { read_cstr(ptr) };
    parse_i64(&bytes, base) as u64
}

fn hle_strtoll(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    hle_strtol(_state, args)
}

// ---------------------------------------------------------------------------
// Sincronizacion libc (`_Mtx_*`) y tablas de ctype
// ---------------------------------------------------------------------------

fn hle_mtx_init(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let mtx = args.first().copied().unwrap_or(0);
    if mtx != 0 {
        state.mutex_locks.insert(mtx, 0);
    }
    0
}

fn hle_mtx_destroy(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let mtx = args.first().copied().unwrap_or(0);
    state.mutex_locks.remove(&mtx);
    0
}

fn hle_mtx_lock(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let mtx = args.first().copied().unwrap_or(0);
    if mtx != 0 {
        let e = state.mutex_locks.entry(mtx).or_insert(0);
        *e = e.saturating_add(1);
    }
    0
}

fn hle_mtx_unlock(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let mtx = args.first().copied().unwrap_or(0);
    if mtx != 0 {
        if let Some(e) = state.mutex_locks.get_mut(&mtx) {
            *e = e.saturating_sub(1);
        }
    }
    0
}

/// Tabla de 256 bytes con `[0..256)` para `_Getpctype`/`_Getptolower`/`_Getptoupper`.
fn hle_ctype_table(state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    let addr = state.guest_heap.alloc(256, 256);
    if addr != 0 {
        unsafe {
            for i in 0..256usize {
                *(addr as usize as *mut u8).add(i) = i as u8;
            }
        }
    }
    addr
}

fn hle_stdout(state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    state.guest_heap.std_file_addr(1)
}

fn hle_stderr(state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    state.guest_heap.std_file_addr(2)
}

fn hle_udivti3(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let a_lo = args.first().copied().unwrap_or(0);
    let a_hi = args.get(1).copied().unwrap_or(0);
    let b_lo = args.get(2).copied().unwrap_or(0);
    let b_hi = args.get(3).copied().unwrap_or(0);
    let a = ((a_hi as u128) << 64) | (a_lo as u128);
    let b = ((b_hi as u128) << 64) | (b_lo as u128);
    if b == 0 {
        return 0;
    }
    (a / b) as u64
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

/// Los 138 NIDs reales de `libc` importados por `eboot.bin` (algunos sin nombre
/// resuelto por SHA-1 se registran como stub seguro conocido para no caer en
/// el fallback generico y evitar devolver `NULL` en punteros criticos).
pub const LIBC_ENTRIES: &[HleStubEntry] = &[
    // Heap y mspaces
    implemented_entry("gQX+4GDQjpM", "malloc", hle_malloc),
    implemented_entry("2X5agFjKxMc", "calloc", hle_calloc),
    implemented_entry("Y7aJ1uydPMo", "realloc", hle_realloc),
    implemented_entry("tIhsqj0qsFE", "free", hle_free),
    implemented_entry("Ujf3KzMvRmI", "memalign", hle_memalign),
    implemented_entry("cVSk9y8URbc", "posix_memalign", hle_posix_memalign),
    implemented_entry("2Btkg8k24Zg", "aligned_alloc", hle_aligned_alloc),
    implemented_entry("-hn1tcVHq5Q", "sceLibcMspaceCreate", hle_mspace_create),
    implemented_entry("W6SiVSiCDtI", "sceLibcMspaceDestroy", hle_mspace_destroy),
    implemented_entry("OJjm-QOIHlI", "sceLibcMspaceMalloc", hle_mspace_malloc),
    implemented_entry("LYo3GhIlB38", "sceLibcMspaceCalloc", hle_mspace_calloc),
    implemented_entry("gigoVHZvVPE", "sceLibcMspaceRealloc", hle_mspace_realloc),
    implemented_entry("iF1iQHzxBJU", "sceLibcMspaceMemalign", hle_mspace_memalign),
    implemented_entry("p6lrRW8-MLY", "sceLibcMspaceReallocalign", hle_mspace_reallocalign),
    implemented_entry("Vla-Z+eXlxo", "sceLibcMspaceFree", hle_mspace_free),
    implemented_entry("mfHdJTIvhuo", "sceLibcMspaceMallocStats", stub_return_zero),
    implemented_entry("k04jLXu3+Ic", "sceLibcMspaceMallocStatsFast", stub_return_zero),
    implemented_entry("fEoW6BJsPt4", "sceLibcMspaceMallocUsableSize", hle_mspace_usable_size),
    implemented_entry("fJnpuVVBbKk", "_Znwm", hle_operator_new),
    implemented_entry("hdm0YfMa7TQ", "_Znam", hle_operator_new),
    implemented_entry("z+P+xCnWLBk", "_ZdlPv", hle_free),
    implemented_entry("MLWl90SFWNE", "_ZdaPv", hle_free),
    implemented_entry("lYDzBVE5mZs", "_ZdlPvm", hle_free),
    implemented_entry("FOt55ZNaVJk", "_ZdaPvm", hle_free),
    implemented_entry("bo7LMxqtM0Q", "_sceLibcParam", hle_libc_param),
    // Guardas C++, atexit y base libc
    implemented_entry("bzQExy189ZI", "_init_env", stub_return_zero),
    implemented_entry("8G2LB+A3rzg", "atexit", hle_atexit),
    implemented_entry("tsvEmnenz48", "__cxa_atexit", hle_cxa_atexit),
    implemented_entry("3GPpjQdAMTw", "__cxa_guard_acquire", hle_cxa_guard_acquire),
    implemented_entry("9rAeANT2tyE", "__cxa_guard_release", hle_cxa_guard_release),
    implemented_entry("2emaaluWzUw", "__cxa_guard_abort", hle_cxa_guard_abort),
    implemented_entry("XKRegsFpEpk", "catchReturnFromMain", stub_return_zero),
    implemented_entry("uMei1W9uyNo", "exit", stub_return_zero),
    implemented_entry("P330P3dFF68", "Need_sceLibc", stub_return_zero),
    implemented_entry("zr094EQ39Ww", "__cxa_pure_virtual", stub_return_zero),
    // Memoria y cadenas
    implemented_entry("Q3VBxCXhUHs", "memcpy", hle_memcpy),
    implemented_entry("+P6FRGH4LfA", "memmove", hle_memmove),
    implemented_entry("8zTFvBIAIN8", "memset", hle_memset),
    implemented_entry("h8GwqPFbu6I", "memset_s", hle_memset_s),
    implemented_entry("DfivPArhucg", "memcmp", hle_memcmp),
    implemented_entry("8u8lPzUEq+U", "memchr", hle_memchr),
    implemented_entry("j4ViWNHEgww", "strlen", hle_strlen),
    implemented_entry("5jNubw4vlAA", "strnlen", hle_strnlen),
    implemented_entry("Ovb2dSJOAuE", "strcmp", hle_strcmp),
    implemented_entry("aesyjrHVWy4", "strncmp", hle_strncmp),
    implemented_entry("AV6ipCNa4Rw", "strcasecmp", hle_strcasecmp),
    implemented_entry("pXvbDfchu6k", "strncasecmp", hle_strncasecmp),
    implemented_entry("kiZSXIWd9vg", "strcpy", hle_strcpy),
    implemented_entry("6sJWiWSRuqk", "strncpy", hle_strncpy),
    implemented_entry("ob5xAW4ln-0", "strchr", hle_strchr),
    implemented_entry("9yDWMxEFdJU", "strrchr", hle_strrchr),
    implemented_entry("viiwFMaNamA", "strstr", hle_strstr),
    implemented_entry("-kU6bB4M-+k", "strspn", hle_strspn),
    implemented_entry("RIa6GnWp+iU", "strerror", hle_strerror),
    implemented_entry("o+ok6Y+DtgY", "strerror_s", stub_return_zero),
    implemented_entry("mXlxhmLNMPg", "strtol", hle_strtol),
    implemented_entry("VOBg+iNwB-4", "strtoll", hle_strtoll),
    implemented_entry("xENtRue8dpI", "strtof", hle_atof),
    implemented_entry("SRI6S9B+-a4", "atof", hle_atof),
    // errno, time, sincronizacion, ctype y stdio
    implemented_entry("9BcDykPmo1I", "__error", hle_error),
    implemented_entry("wLlFkwG9UcQ", "time", hle_time),
    implemented_entry("1mecP7RgI2A", "gmtime", hle_gmtime),
    implemented_entry("YaHc3GS7y7g", "_Mtx_init", hle_mtx_init),
    implemented_entry("5Lf51jvohTQ", "_Mtx_destroy", hle_mtx_destroy),
    implemented_entry("iS4aWbUonl0", "_Mtx_lock", hle_mtx_lock),
    implemented_entry("gTuXQwP9rrs", "_Mtx_unlock", hle_mtx_unlock),
    implemented_entry("sUP1hBaouOw", "_Getpctype", hle_ctype_table),
    implemented_entry("1uJgoVq3bQU", "_Getptolower", hle_ctype_table),
    implemented_entry("rcQCUr0EaRU", "_Getptoupper", hle_ctype_table),
    implemented_entry("2sWzhYqFH4E", "_Stdout", hle_stdout),
    implemented_entry("H8AprKeZtNg", "_Stderr", hle_stderr),
    implemented_entry("802pFCwC9w0", "__udivti3", hle_udivti3),
    // Formato / E/S acotada (stubs seguros sin devolver punteros invalidos)
    implemented_entry("hcuQgD53UxM", "printf", stub_return_zero),
    implemented_entry("fffwELXNVFA", "fprintf", stub_return_zero),
    implemented_entry("pDBDcY6uLSA", "vfprintf", stub_return_zero),
    implemented_entry("tcVi5SivF7Q", "sprintf", hle_sprintf),
    implemented_entry("eLdDw6l0-bU", "snprintf", hle_snprintf),
    implemented_entry("Q2V+iqvjgC0", "vsnprintf", stub_return_zero),
    implemented_entry("YQ0navp+YIc", "puts", hle_puts),
    implemented_entry("QrZZdJ8XsX0", "fputs", hle_fputs),
    implemented_entry("aZK8lNei-Qw", "fputc", hle_puts),
    implemented_entry("m5wN+SwZOR4", "putchar", hle_putchar),
    implemented_entry("nJz16JE1txM", "swprintf", stub_return_zero),
    implemented_entry("Im55VJ-Bekc", "swprintf_s", hle_swprintf_s),
    implemented_entry("1Pk0qZQGeWo", "sscanf", stub_return_zero),
    implemented_entry("xeYO4u7uyJ0", "fopen", hle_fopen),
    implemented_entry("uodLYyUip20", "fclose", hle_fclose),
    implemented_entry("lbB+UlZqVG0", "fread", hle_fread),
    implemented_entry("MpxhMh8QFro", "fwrite", hle_fwrite),
    implemented_entry("MUjC4lbHrK4", "fflush", stub_return_zero),
    implemented_entry("rQFVBXp-Cxg", "fseek", hle_fseek),
    implemented_entry("Qazy8LmXTvw", "ftell", hle_ftell),
    implemented_entry("AHxyhN96dy4", "ferror", stub_return_zero),
    implemented_entry("LxcEU+ICu8U", "feof", hle_feof),
    implemented_entry("St9nbxSoezk", "clearerr", stub_return_zero),
    implemented_entry("vZMcAfsA31I", "setbuf", stub_return_zero),
    implemented_entry("WkkeywLJcgU", "wcslen", stub_return_zero),
    implemented_entry("pNtJdE3x49E", "wcscmp", stub_return_zero),
    implemented_entry("6f5f-qx4ucA", "wcscpy_s", stub_return_zero),
    implemented_entry("fL3O02ypZFE", "wmemcpy", stub_return_zero),
    implemented_entry("Noj9PsJrsa8", "wmemmove", stub_return_zero),
    implemented_entry("sZLrjx-yEx4", "wcstombs_s", stub_return_zero),
    implemented_entry("tdcAqgCS+uI", "mbstowcs_s", stub_return_zero),
    implemented_entry("cpCOXWMgha0", "rand", hle_rand),
    implemented_entry("AEJdIVZTEmo", "qsort", hle_qsort),
    implemented_entry("NesIgTmfF0Q", "bsearch", hle_bsearch),
    implemented_entry("tQIo+GIPklo", "_ZSt14_Xlength_errorPKc", stub_return_zero),
    implemented_entry("ozMAr28BwSY", "_ZSt14_Xout_of_rangePKc", stub_return_zero),
    implemented_entry("eT2UsmTewbU", "_ZSt11_Xbad_allocv", stub_return_zero),
    implemented_entry("bZx+FFSlkUM", "_ZdlPvSt11align_val_t", hle_free),
    // Matematicas / clasificacion / intrínsecos (argumentos en XMM en SysV:
    // el thunk HLE solo captura GPR, por lo que se devuelve un valor seguro).
    implemented_entry("EH-x713A99c", "atan2f", stub_return_zero),
    implemented_entry("3m2ro+Di+Ck", "nextafterf", stub_return_zero),
    implemented_entry("Q8pvJimUWis", "__isfinitef", stub_return_zero),
    implemented_entry("yPPtp1RMihw", "asinhf", stub_return_zero),
    implemented_entry("XJp2C-b0tRU", "acoshf", stub_return_zero),
    implemented_entry("cPGyc5FGjy0", "atanhf", stub_return_zero),
    implemented_entry("3+UPM-9E6xY", "modff", stub_return_zero),
    implemented_entry("pztV4AF18iI", "sincosf", stub_return_zero),
    implemented_entry("kn0yiYeExgA", "ldexpf", stub_return_zero),
    implemented_entry("lA94ZgT+vMM", "__isnanf", stub_return_zero),
    implemented_entry("0WMHDb5Dt94", "modf", stub_return_zero),
    implemented_entry("HUbZmOnT-Dg", "atan2", stub_return_zero),
    implemented_entry("ZE6RNL+eLbk", "tanf", stub_return_zero),
    implemented_entry("weDug8QD-lE", "atanf", stub_return_zero),
    implemented_entry("hsi9drzHR2k", "log2f", stub_return_zero),
    implemented_entry("Q4rRL34CEeE", "sinf", stub_return_zero),
    implemented_entry("wuAQt-j+p4o", "exp2f", stub_return_zero),
    implemented_entry("rDMyAf1Jhug", "__isinff", stub_return_zero),
    implemented_entry("dhK16CKwhQg", "__isfinite", stub_return_zero),
    implemented_entry("1D0H2KNjshE", "powf", stub_return_zero),
    implemented_entry("8zsu04XNsZ4", "expf", stub_return_zero),
    implemented_entry("-P6FNMzk2Kc", "cosf", stub_return_zero),
    implemented_entry("lhpd6Wk6ccs", "log10f", stub_return_zero),
    implemented_entry("QI-x0SL8jhw", "acosf", stub_return_zero),
    implemented_entry("1t1-JoZ0sZQ", "sinhf", stub_return_zero),
    implemented_entry("H8ya2H00jbI", "sin", stub_return_zero),
    implemented_entry("RQXLbdT2lc4", "logf", stub_return_zero),
    implemented_entry("jMB7EFyu30Y", "sincos", stub_return_zero),
    implemented_entry("88Vv-AzHVj8", "fmodf", stub_return_zero),
    implemented_entry("2WE3BTYVwKM", "cos", stub_return_zero),
    implemented_entry("GZWjF-YIFFk", "asinf", stub_return_zero),
    implemented_entry("RCQAffkEh9A", "coshf", stub_return_zero),
    implemented_entry("NVadfnzQhHQ", "exp", stub_return_zero),
    implemented_entry("T7uyNqP7vQA", "tan", stub_return_zero),
    implemented_entry("SAd0Z3wKwLA", "tanhf", stub_return_zero),
    implemented_entry("H+8UBOwfScI", "__powidf2", stub_return_zero),
    implemented_entry("EiMkgQsOfU0", "__powisf2", stub_return_zero),
    // NIDs sin nombre SHA-1 resuelto: se registran conocidos con stub seguro.
    stub_entry("5TjaJwkLWxE"),
    stub_entry("IvF98yl5u4s"),
    stub_entry("zlfEH8FmyUA"),
    stub_entry("RePA3bDBJqo"),
    stub_entry("bRujIheWlB0"),
];

/// Registra los 138 NIDs de `libc` en el despachador HLE.
pub fn register(dispatcher: &mut HleDispatcher) {
    dispatcher.register_entries(LIBC_ENTRIES);
    // Tambien se registran bajo `libSceLibcInternal` (mismo ABI/NIDs en PS5)
    // para cubrir imports directos de `libc.prx` a la libreria interna.
    let internal_entries: Vec<HleStubEntry> = LIBC_ENTRIES
        .iter()
        .map(|e| HleStubEntry {
            module: "libSceLibcInternal",
            ..*e
        })
        .collect();
    dispatcher.register_entries(&internal_entries);
}

/// Facilita pruebas y verificacion de cobertura de la tabla `libc`.
pub fn libc_entry_count() -> usize {
    LIBC_ENTRIES.len()
}
