//! Asignador de memoria invitada (`GuestAllocator`) respaldado por `VirtualAlloc`.
//!
//! En PS5 el codigo invitado (`eboot.bin` y `libc.prx`) reserva memoria dinamica
//! mediante `malloc`/`calloc`/`realloc`/`memalign`, `sceLibcMspace*`, `mmap` y
//! `sceKernelMap*FlexibleMemory`/`DirectMemory`. Para evitar devolver punteros
//! nulos (`NULL`) y garantizar direcciones legibles/escribibles en el espacio de
//! direcciones del proceso Windows x64 sin fugas:
//! - Las asignaciones pequenas/medianas (`<= 256 KiB`) se atienden desde arenas
//!   de `4 MiB` reservadas con `VirtualAlloc(MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE)`
//!   respetando cualquier alineacion potencia de 2 (minimo 16 bytes).
//! - Las asignaciones grandes (`> 256 KiB`) y mapeos de memoria (`mmap`,
//!   `FlexibleMemory`, `DirectMemory`) usan regiones dedicadas de `VirtualAlloc`
//!   alineadas a pagina/64 KiB y liberables de forma individual con `VirtualFree`.
//! - Una pagina de globals invitados (`globals_base`) aloja estructuras persistentes
//!   como `errno`, `SceProcParam`, `_sceLibcParam` y descriptores `stdin/stdout/stderr`.
//! - Al soltar `GuestAllocator` (RAII al destruir `YoteiRuntime`), `Drop` libera
//!   deterministamente todas las arenas, mapeos directos y la pagina de globals
//!   con `VirtualFree(..., 0, MEM_RELEASE)` -> cero fugas de memoria.

use std::collections::BTreeMap;
use std::ffi::c_void;
use std::ptr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{OnceLock, RwLock};

const MEM_COMMIT: u32 = 0x0000_1000;
const MEM_RESERVE: u32 = 0x0000_2000;
const MEM_DECOMMIT: u32 = 0x0000_4000;
const MEM_RELEASE: u32 = 0x0000_8000;
const MEM_FREE: u32 = 0x0001_0000;
const MEM_PRIVATE: u32 = 0x0002_0000;
const PAGE_READONLY: u32 = 0x02;
const PAGE_READWRITE: u32 = 0x04;
const PAGE_EXECUTE_READ: u32 = 0x20;
const PAGE_EXECUTE_READWRITE: u32 = 0x40;

#[cfg(windows)]
#[repr(C)]
struct MemoryBasicInformation {
    base_address: *mut c_void,
    allocation_base: *mut c_void,
    allocation_protect: u32,
    partition_id: u16,
    _pad: u16,
    region_size: usize,
    state: u32,
    protect: u32,
    mem_type: u32,
}

/// Tamano de cada arena de bloques pequenos/medianos (4 MiB).
const ARENA_SIZE_BYTES: usize = 4 * 1024 * 1024;
/// Umbral por encima del cual se usa una region `VirtualAlloc` dedicada.
const DIRECT_ALLOC_THRESHOLD: usize = 256 * 1024;
/// Tamano de pagina x86-64.
const PAGE_SIZE: usize = 4096;

// ---------------------------------------------------------------------------
// Cache ligero de rangos de memoria invitada (Fase 13 — anti-lag PM4 / BLK-032)
// ---------------------------------------------------------------------------
// Mantiene intervalos ordenados y fusionados `[start, end)` de regiones
// comprometidas cuyo ciclo de vida controlan `GuestAllocator` (arenas, mmap,
// DirectMemory/FlexibleMemory) y el loader ELF/PRX (`MappedImage`).
// En el camino caliente de PM4/SRT/AJM, una busqueda binaria bajo `RwLock::read`
// evita syscalls `VirtualQuery` repetitivas sin riesgo de falsos positivos
// porque toda liberacion (`free`/`munmap`/`Drop`) desregistra el rango antes
// de llamar a `VirtualFree`.

#[derive(Debug, Default)]
struct GuestRangeCache {
    readable: Vec<(u64, u64)>,
    writable: Vec<(u64, u64)>,
    /// Fase 17: regiones reservadas o comprometidas del espacio virtual invitado
    /// (incluye DirectMemory > 1 GiB en `MEM_RESERVE`) para validar direcciones GPU `T#`/`V#`/SRT
    /// en O(log N) sin disparar `VirtualQuery` ni aceptar falsos positivos.
    reserved: Vec<(u64, u64)>,
}

impl GuestRangeCache {
    fn insert_range(list: &mut Vec<(u64, u64)>, start: u64, end: u64) {
        if start >= end {
            return;
        }
        let idx = list.partition_point(|&(s, _)| s < start);
        list.insert(idx, (start, end));
        // Fusionar con vecinos solapados o adyacentes.
        let mut i = idx.saturating_sub(1);
        while i + 1 < list.len() {
            if list[i].1 >= list[i + 1].0 {
                list[i].1 = list[i].1.max(list[i + 1].1);
                list.remove(i + 1);
            } else {
                i += 1;
                if i > idx + 1 {
                    break;
                }
            }
        }
    }

    fn remove_range(list: &mut Vec<(u64, u64)>, start: u64, end: u64) {
        if start >= end || list.is_empty() {
            return;
        }
        let mut out = Vec::with_capacity(list.len());
        for &(s, e) in list.iter() {
            if e <= start || s >= end {
                out.push((s, e));
            } else {
                if s < start {
                    out.push((s, start));
                }
                if e > end {
                    out.push((end, e));
                }
            }
        }
        *list = out;
    }

    #[inline]
    fn contains(list: &[(u64, u64)], start: u64, end: u64) -> bool {
        if list.is_empty() || start >= end {
            return false;
        }
        let idx = list.partition_point(|&(s, _)| s <= start);
        if idx == 0 {
            return false;
        }
        let (s, e) = list[idx - 1];
        s <= start && end <= e
    }
}

static GUEST_RANGE_CACHE: OnceLock<RwLock<GuestRangeCache>> = OnceLock::new();
static GUEST_RANGE_CACHE_HITS: AtomicU64 = AtomicU64::new(0);
static GUEST_RANGE_CACHE_MISSES: AtomicU64 = AtomicU64::new(0);

fn range_cache() -> &'static RwLock<GuestRangeCache> {
    GUEST_RANGE_CACHE.get_or_init(|| RwLock::new(GuestRangeCache::default()))
}

/// Registra un rango reservado del espacio virtual invitado (p. ej. DirectMemory > 1 GiB en
/// `MEM_RESERVE`), sin marcarlo como comprometido para lectura CPU.
pub fn register_guest_reserved_range(start: u64, len: usize) {
    if start < 0x10000 || len == 0 {
        return;
    }
    let Some(end) = start.checked_add(len as u64) else {
        return;
    };
    if let Ok(mut guard) = range_cache().write() {
        GuestRangeCache::insert_range(&mut guard.reserved, start, end);
    }
}

/// Registra un rango comprometido de solo lectura (p. ej. segmentos RO/RX de `eboot.bin`/`libc.prx`).
pub fn register_guest_readable_range(start: u64, len: usize) {
    if start < 0x10000 || len == 0 {
        return;
    }
    let Some(end) = start.checked_add(len as u64) else {
        return;
    };
    if let Ok(mut guard) = range_cache().write() {
        GuestRangeCache::insert_range(&mut guard.readable, start, end);
        GuestRangeCache::insert_range(&mut guard.reserved, start, end);
    }
}

/// Registra un rango comprometido de lectura y escritura (arenas, `mmap`, DirectMemory, BSS).
pub fn register_guest_rw_range(start: u64, len: usize) {
    if start < 0x10000 || len == 0 {
        return;
    }
    let Some(end) = start.checked_add(len as u64) else {
        return;
    };
    if let Ok(mut guard) = range_cache().write() {
        GuestRangeCache::insert_range(&mut guard.readable, start, end);
        GuestRangeCache::insert_range(&mut guard.writable, start, end);
        GuestRangeCache::insert_range(&mut guard.reserved, start, end);
    }
}

/// Desregistra un rango antes de liberarlo con `VirtualFree` / `munmap` / `Drop`.
pub fn unregister_guest_range(start: u64, len: usize) {
    if start < 0x10000 || len == 0 {
        return;
    }
    let Some(end) = start.checked_add(len as u64) else {
        return;
    };
    if let Ok(mut guard) = range_cache().write() {
        GuestRangeCache::remove_range(&mut guard.readable, start, end);
        GuestRangeCache::remove_range(&mut guard.writable, start, end);
        GuestRangeCache::remove_range(&mut guard.reserved, start, end);
    }
}

/// Desregistra solo `readable`/`writable` antes de un `MEM_DECOMMIT` parcial,
/// manteniendo la reserva viva en `reserved`.
pub fn unregister_guest_rw_only(start: u64, len: usize) {
    if start < 0x10000 || len == 0 {
        return;
    }
    let Some(end) = start.checked_add(len as u64) else {
        return;
    };
    if let Ok(mut guard) = range_cache().write() {
        GuestRangeCache::remove_range(&mut guard.readable, start, end);
        GuestRangeCache::remove_range(&mut guard.writable, start, end);
    }
}

/// Fase 17: indica si ya se han registrado rangos del invitado en `GuestRangeCache`.
#[inline]
pub fn has_registered_guest_ranges() -> bool {
    range_cache()
        .read()
        .map(|g| !g.reserved.is_empty())
        .unwrap_or(false)
}

/// Fase 17: comprueba en O(log N) (sin `VirtualQuery`) si `[addr, addr + len)` cae dentro de
/// cualquier region reservada o comprometida del invitado (incluye VRAM/DirectMemory).
#[inline]
pub fn is_guest_mapped_address(addr: u64, len: usize) -> bool {
    if len == 0 || addr < 0x10000 || addr >= 0x0000_7FFF_FFFF_0000 {
        return false;
    }
    let Some(end) = addr.checked_add(len as u64) else {
        return false;
    };
    range_cache()
        .read()
        .map(|g| GuestRangeCache::contains(&g.reserved, addr, end))
        .unwrap_or(false)
}

/// Fase 17: comprueba en O(log N) (sin `VirtualQuery`) si `[addr, addr + len)` esta registrado
/// como comprometido y legible por la CPU.
#[inline]
pub fn is_guest_readable_cached(addr: u64, len: usize) -> bool {
    if len == 0 || addr < 0x10000 || addr >= 0x0000_7FFF_FFFF_0000 {
        return false;
    }
    let Some(end) = addr.checked_add(len as u64) else {
        return false;
    };
    range_cache()
        .read()
        .map(|g| GuestRangeCache::contains(&g.readable, addr, end))
        .unwrap_or(false)
}

/// Devuelve `(hits, misses)` acumulados del cache de rangos de memoria invitada.
pub fn guest_range_cache_stats() -> (u64, u64) {
    (
        GUEST_RANGE_CACHE_HITS.load(Ordering::Relaxed),
        GUEST_RANGE_CACHE_MISSES.load(Ordering::Relaxed),
    )
}

#[inline]
fn cached_range_is_readable(addr: u64, end: u64) -> bool {
    if let Ok(guard) = range_cache().read() {
        if GuestRangeCache::contains(&guard.readable, addr, end) {
            GUEST_RANGE_CACHE_HITS.fetch_add(1, Ordering::Relaxed);
            return true;
        }
    }
    GUEST_RANGE_CACHE_MISSES.fetch_add(1, Ordering::Relaxed);
    false
}

#[inline]
fn cached_range_is_writable(addr: u64, end: u64) -> bool {
    if let Ok(guard) = range_cache().read() {
        if GuestRangeCache::contains(&guard.writable, addr, end) {
            GUEST_RANGE_CACHE_HITS.fetch_add(1, Ordering::Relaxed);
            return true;
        }
    }
    GUEST_RANGE_CACHE_MISSES.fetch_add(1, Ordering::Relaxed);
    false
}

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn VirtualAlloc(
        lp_address: *mut c_void,
        dw_size: usize,
        fl_allocation_type: u32,
        fl_protect: u32,
    ) -> *mut c_void;

    fn VirtualFree(lp_address: *mut c_void, dw_size: usize, dw_free_type: u32) -> i32;

    fn VirtualQuery(
        lp_address: *const c_void,
        lp_buffer: *mut MemoryBasicInformation,
        dw_length: usize,
    ) -> usize;
}

/// Estadisticas del asignador de memoria invitada (`GuestHeap`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GuestHeapStats {
    pub alloc_count: u64,
    pub free_count: u64,
    pub active_allocs: u64,
    pub bytes_allocated_total: u64,
    pub bytes_in_use: u64,
    pub peak_bytes_in_use: u64,
    pub mmap_count: u64,
    pub arena_count: u32,
}

#[derive(Debug)]
struct Arena {
    base: *mut u8,
    size: usize,
    cursor: usize,
}

#[derive(Debug, Clone, Copy)]
struct AllocRecord {
    size: usize,
    align: usize,
    is_direct: bool,
    /// Base real devuelta por `VirtualAlloc` cuando `is_direct == true`.
    raw_base: usize,
    raw_size: usize,
    freed: bool,
}

/// Asignador de heap y mapeos virtuales del invitado con limpieza RAII.
#[derive(Debug)]
pub struct GuestAllocator {
    arenas: Vec<Arena>,
    records: BTreeMap<u64, AllocRecord>,
    /// Pagina RW reservada para globals sinteticos del invitado (`errno`, `SceProcParam`, etc.).
    globals_page: *mut u8,
    /// Offset fisico monotono para `sceKernelAllocateDirectMemory`.
    next_direct_phys_offset: u64,
    pub stats: GuestHeapStats,
}

// Safety: `GuestAllocator` gestiona memoria `VirtualAlloc` valida en el espacio
// de direcciones del proceso y su acceso mutuo se serializa mediante `Mutex`.
unsafe impl Send for GuestAllocator {}
unsafe impl Sync for GuestAllocator {}

impl Default for GuestAllocator {
    fn default() -> Self {
        Self::new()
    }
}

fn align_up(val: usize, align: usize) -> Option<usize> {
    let a = align.max(1);
    val.checked_add(a - 1).map(|v| v & !(a - 1))
}

fn normalize_align(align: usize) -> usize {
    let a = align.max(16);
    if a.is_power_of_two() {
        a
    } else {
        a.next_power_of_two()
    }
}

#[cfg(windows)]
unsafe fn os_alloc_rw(size: usize) -> *mut u8 {
    VirtualAlloc(ptr::null_mut(), size, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE).cast::<u8>()
}

#[cfg(not(windows))]
unsafe fn os_alloc_rw(size: usize) -> *mut u8 {
    let layout = std::alloc::Layout::from_size_align(size, PAGE_SIZE).ok();
    match layout {
        Some(l) => std::alloc::alloc_zeroed(l),
        None => ptr::null_mut(),
    }
}

#[cfg(windows)]
unsafe fn os_free(ptr: *mut u8, _size: usize) {
    if !ptr.is_null() {
        let _ = VirtualFree(ptr.cast::<c_void>(), 0, MEM_RELEASE);
    }
}

#[cfg(not(windows))]
unsafe fn os_free(ptr: *mut u8, size: usize) {
    if !ptr.is_null() {
        if let Ok(l) = std::alloc::Layout::from_size_align(size, PAGE_SIZE) {
            std::alloc::dealloc(ptr, l);
        }
    }
}

impl GuestAllocator {
    /// Offsets fijos dentro de la pagina de globals invitados (`globals_page`).
    const OFF_ERRNO: usize = 0x000;
    const OFF_PROC_PARAM: usize = 0x040;
    const OFF_LIBC_PARAM: usize = 0x100;
    const OFF_HEAP_SIZE: usize = 0x1C0;
    const OFF_MAX_HEAP_SIZE: usize = 0x1C8;
    const OFF_STD_FILES: usize = 0x200;
    const OFF_LIBC_TRACE_MASK: usize = 0x400; // 8 B: bitmap u64 de slots mspace (libc+0x198960)
    const OFF_LIBC_TRACE_TABLE: usize = 0x440; // 1024 B: 128 punteros mspace (libc+0x1988e0)

    /// Crea un asignador vacio; las arenas y la pagina de globals se reservan bajo demanda.
    pub fn new() -> Self {
        Self {
            arenas: Vec::new(),
            records: BTreeMap::new(),
            globals_page: ptr::null_mut(),
            next_direct_phys_offset: 0x0010_0000,
            stats: GuestHeapStats::default(),
        }
    }

    /// Garantiza que la pagina de globals del invitado (`errno`, `SceProcParam`,
    /// `_sceLibcParam`) este reservada e inicializada.
    fn ensure_globals_page(&mut self) -> *mut u8 {
        if !self.globals_page.is_null() {
            return self.globals_page;
        }
        // Safety: reserva una pagina RW inicializada a cero.
        let page = unsafe { os_alloc_rw(PAGE_SIZE) };
        if page.is_null() {
            return ptr::null_mut();
        }
        self.globals_page = page;
        register_guest_rw_range(page as usize as u64, PAGE_SIZE);
        unsafe {
            let base = page as usize as u64;
            // Heap size / max heap size para `_sceLibcParam` (512 MiB por defecto).
            let heap_sz_ptr = page.add(Self::OFF_HEAP_SIZE).cast::<u64>();
            let max_heap_ptr = page.add(Self::OFF_MAX_HEAP_SIZE).cast::<u64>();
            ptr::write_unaligned(heap_sz_ptr, 512 * 1024 * 1024);
            ptr::write_unaligned(max_heap_ptr, 1024 * 1024 * 1024);

            // `_sceLibcParam` (layout PS5 SceLibcParam compatible con libc.prx version=1):
            //   +0x00: size (0xA8)
            //   +0x08: version (1u32), +0x0C: magic (0u32)
            //   +0x10: sceLibcHeapSize* (puntero a u64)
            //   +0x28: sceLibcHeapInitialSize*
            //   +0x30..+0xA8: 0 (no colisionar con SceLibcMallocReplace*/NewReplace* en PS5)
            let lp = page.add(Self::OFF_LIBC_PARAM);
            ptr::write_unaligned(lp.add(0x00).cast::<u64>(), 0xA8);
            ptr::write_unaligned(lp.add(0x08).cast::<u32>(), 1);
            ptr::write_unaligned(lp.add(0x0C).cast::<u32>(), 0);
            ptr::write_unaligned(lp.add(0x10).cast::<u64>(), base + Self::OFF_HEAP_SIZE as u64);
            ptr::write_unaligned(lp.add(0x28).cast::<u64>(), base + Self::OFF_HEAP_SIZE as u64);

            // `SceProcParam` (layout PS4/PS5):
            //   +0x00: size (0x60)
            //   +0x08: magic (0x4942524F = "ORBI")
            //   +0x0C: entry_count (1)
            //   +0x10: sdk_version (0x09000040)
            //   +0x28: sceLibcParam* (PS4)
            //   +0x38: sceLibcParam* (PS5, leido por libc.prx DT_INIT)
            let pp = page.add(Self::OFF_PROC_PARAM);
            ptr::write_unaligned(pp.add(0x00).cast::<u64>(), 0x60);
            ptr::write_unaligned(pp.add(0x08).cast::<u32>(), 0x4942_524F);
            ptr::write_unaligned(pp.add(0x0C).cast::<u32>(), 1);
            ptr::write_unaligned(pp.add(0x10).cast::<u32>(), 0x0900_0040);
            ptr::write_unaligned(pp.add(0x28).cast::<u64>(), base + Self::OFF_LIBC_PARAM as u64);
            ptr::write_unaligned(pp.add(0x38).cast::<u64>(), base + Self::OFF_LIBC_PARAM as u64);
        }
        page
    }

    /// Direccion de un `int32_t errno` escribible para `__error()`.
    pub fn errno_addr(&mut self) -> u64 {
        let page = self.ensure_globals_page();
        if page.is_null() {
            0
        } else {
            page as usize as u64 + Self::OFF_ERRNO as u64
        }
    }

    /// Direccion de un `SceProcParam` valido para `sceKernelGetProcParam()`.
    pub fn proc_param_addr(&mut self) -> u64 {
        let page = self.ensure_globals_page();
        if page.is_null() {
            0
        } else {
            page as usize as u64 + Self::OFF_PROC_PARAM as u64
        }
    }

    /// Direccion de `_sceLibcParam` valido.
    pub fn libc_param_addr(&mut self) -> u64 {
        let page = self.ensure_globals_page();
        if page.is_null() {
            0
        } else {
            page as usize as u64 + Self::OFF_LIBC_PARAM as u64
        }
    }

    /// Direccion de un descriptor FILE sintetico (`idx`: 0=stdin, 1=stdout, 2=stderr).
    pub fn std_file_addr(&mut self, idx: usize) -> u64 {
        let page = self.ensure_globals_page();
        if page.is_null() {
            0
        } else {
            page as usize as u64 + (Self::OFF_STD_FILES + (idx.min(3)) * 0x80) as u64
        }
    }

    /// Direcciones persistentes `(mask_ptr, table_ptr)` para `SceLibcHeapTraceInfo`
    /// (`libc.prx`: bitmap `u64` en `+0x198960` y tabla `[u64; 128]` en `+0x1988e0`).
    pub fn libc_trace_addrs(&mut self) -> (u64, u64) {
        let page = self.ensure_globals_page();
        if page.is_null() {
            (0, 0)
        } else {
            let base = page as usize as u64;
            (
                base + Self::OFF_LIBC_TRACE_MASK as u64,
                base + Self::OFF_LIBC_TRACE_TABLE as u64,
            )
        }
    }

    /// Reserva `size` bytes con alineacion `align` (minimo 16 bytes, inicializado a cero).
    /// Devuelve la direccion virtual invitada (`!= 0`) o `0` si falla.
    pub fn alloc(&mut self, size: usize, align: usize) -> u64 {
        let effective_size = size.max(1);
        let effective_align = normalize_align(align);

        // Bloques grandes o alineacion superior a pagina -> VirtualAlloc dedicado.
        if effective_size > DIRECT_ALLOC_THRESHOLD || effective_align > PAGE_SIZE {
            return self.alloc_direct(effective_size, effective_align, false);
        }

        // Intentar servir desde la arena actual.
        if let Some(last) = self.arenas.last_mut() {
            let base_addr = last.base as usize;
            if let Some(aligned_abs) = align_up(base_addr + last.cursor, effective_align) {
                let next_cursor = (aligned_abs - base_addr).saturating_add(effective_size);
                if next_cursor <= last.size {
                    last.cursor = next_cursor;
                    let addr = aligned_abs as u64;
                    self.record_alloc(addr, effective_size, effective_align, false, 0, 0);
                    return addr;
                }
            }
        }

        // Crear nueva arena de 4 MiB.
        let arena_size = ARENA_SIZE_BYTES.max(effective_size + effective_align);
        let base = unsafe { os_alloc_rw(arena_size) };
        if base.is_null() {
            return 0;
        }
        let base_addr = base as usize;
        let aligned_abs = align_up(base_addr, effective_align).unwrap_or(base_addr);
        let cursor = (aligned_abs - base_addr) + effective_size;
        register_guest_rw_range(base as usize as u64, arena_size);
        self.arenas.push(Arena {
            base,
            size: arena_size,
            cursor,
        });
        self.stats.arena_count = self.arenas.len() as u32;
        let addr = aligned_abs as u64;
        self.record_alloc(addr, effective_size, effective_align, false, 0, 0);
        addr
    }

    /// Reserva una region dedicada con `VirtualAlloc` (usada para bloques grandes, `mmap`,
    /// `sceKernelMapFlexibleMemory` y `sceKernelMapNamedDirectMemory`).
    pub fn map_region(&mut self, size: usize, align: usize) -> u64 {
        let effective_size = size.max(PAGE_SIZE);
        let effective_align = normalize_align(align.max(PAGE_SIZE));
        self.alloc_direct(effective_size, effective_align, true)
    }

    /// Mapea memoria virtual en una direccion fija solicitada por el invitado
    /// (por ejemplo `sceKernelBatchMap` en `0x10_0000_0000` o en subrangos de 16 KiB).
    ///
    /// Gestiona correctamente subrangos dentro de bloques de 64 KiB ya reservados en
    /// Windows: si la direccion cae en `MEM_RESERVE` hace `MEM_COMMIT` sin re-reservar;
    /// si ya esta en `MEM_COMMIT` RW reutiliza el mapeo; si esta en `MEM_FREE` reserva
    /// el bloque de 64 KiB y compromete el rango (hasta 1 GiB eager, o cabecera/cola).
    pub fn map_fixed_region(&mut self, requested_addr: u64, size: usize) -> u64 {
        if size == 0 {
            return 0;
        }
        let Some(aligned_size) = align_up(size.max(PAGE_SIZE), PAGE_SIZE) else {
            return 0;
        };
        if requested_addr == 0 {
            return self.map_region(aligned_size, 0x1_0000);
        }
        let req_page_start = (requested_addr as usize) & !(PAGE_SIZE - 1);
        let req_end_raw = (requested_addr as usize).saturating_add(size);
        let Some(req_page_end) = align_up(req_end_raw, PAGE_SIZE) else {
            return 0;
        };
        let span = req_page_end.saturating_sub(req_page_start);
        if span == 0 {
            return 0;
        }

        #[cfg(windows)]
        {
            let mut cur = req_page_start;
            let mut newly_reserved = false;
            let mut first_raw_base: usize = 0;
            let mut first_raw_size: usize = 0;
            while cur < req_page_end {
                let mut mbi: MemoryBasicInformation = unsafe { std::mem::zeroed() };
                let q = unsafe {
                    VirtualQuery(
                        cur as *const c_void,
                        &mut mbi,
                        std::mem::size_of::<MemoryBasicInformation>(),
                    )
                };
                if q == 0 {
                    return 0;
                }
                let region_start = mbi.base_address as usize;
                let region_end = region_start.saturating_add(mbi.region_size);
                let seg_end = req_page_end.min(region_end);
                let seg_len = seg_end.saturating_sub(cur);
                if seg_len == 0 {
                    break;
                }

                if mbi.state == MEM_COMMIT {
                    // Ya comprometida: verificar que es RW y continuar.
                    let prot = mbi.protect & 0xFF;
                    if prot != PAGE_READWRITE && prot != PAGE_EXECUTE_READWRITE {
                        return 0;
                    }
                } else if mbi.state == MEM_RESERVE {
                    // Bloque de 64 KiB ya reservado: solo comprometer el subrango solicitado.
                    let max_eager_commit: usize = 1024 * 1024 * 1024;
                    if seg_len <= max_eager_commit {
                        let p = unsafe {
                            VirtualAlloc(cur as *mut c_void, seg_len, MEM_COMMIT, PAGE_READWRITE)
                        };
                        if p.is_null() {
                            return 0;
                        }
                        register_guest_rw_range(cur as u64, seg_len);
                    } else {
                        let head = (64 * 1024 * 1024).min(seg_len);
                        let p = unsafe {
                            VirtualAlloc(cur as *mut c_void, head, MEM_COMMIT, PAGE_READWRITE)
                        };
                        if p.is_null() {
                            return 0;
                        }
                        register_guest_rw_range(cur as u64, head);
                    }
                } else if mbi.state == MEM_FREE {
                    let base_64k = cur & !(0xFFFFusize);
                    let end_64k = align_up(seg_end, 0x1_0000).unwrap_or(seg_end).min(region_end);
                    let reserve_len = end_64k.saturating_sub(base_64k);
                    if reserve_len == 0 {
                        return 0;
                    }
                    let max_eager_commit: usize = 1024 * 1024 * 1024;
                    let raw = unsafe {
                        if reserve_len <= max_eager_commit {
                            VirtualAlloc(
                                base_64k as *mut c_void,
                                reserve_len,
                                MEM_RESERVE | MEM_COMMIT,
                                PAGE_READWRITE,
                            )
                        } else {
                            let reserved = VirtualAlloc(
                                base_64k as *mut c_void,
                                reserve_len,
                                MEM_RESERVE,
                                PAGE_READWRITE,
                            );
                            if reserved.is_null() {
                                ptr::null_mut()
                            } else {
                                let head_commit = (64 * 1024 * 1024).min(reserve_len);
                                let tail_commit = (4 * 1024 * 1024)
                                    .min(reserve_len.saturating_sub(head_commit));
                                let head_ok = !VirtualAlloc(
                                    reserved,
                                    head_commit,
                                    MEM_COMMIT,
                                    PAGE_READWRITE,
                                )
                                .is_null();
                                let tail_ok = if tail_commit > 0 {
                                    let tail_ptr =
                                        reserved.cast::<u8>().add(reserve_len - tail_commit);
                                    !VirtualAlloc(
                                        tail_ptr.cast::<c_void>(),
                                        tail_commit,
                                        MEM_COMMIT,
                                        PAGE_READWRITE,
                                    )
                                    .is_null()
                                } else {
                                    true
                                };
                                if !head_ok || !tail_ok {
                                    let _ = VirtualFree(reserved, 0, MEM_RELEASE);
                                    ptr::null_mut()
                                } else {
                                    reserved
                                }
                            }
                        }
                    };
                    if raw.is_null() {
                        return 0;
                    }
                    if reserve_len <= max_eager_commit {
                        register_guest_rw_range(raw as usize as u64, reserve_len);
                    } else {
                        // Fase 17: registrar todo el bloque reservado en el indice `reserved`
                        // para validar descriptores GPU en `MEM_RESERVE` sin `VirtualQuery`.
                        register_guest_reserved_range(raw as usize as u64, reserve_len);
                        let head_commit = (64 * 1024 * 1024).min(reserve_len);
                        register_guest_rw_range(raw as usize as u64, head_commit);
                        let tail_commit = (4 * 1024 * 1024).min(reserve_len.saturating_sub(head_commit));
                        if tail_commit > 0 {
                            register_guest_rw_range((raw as usize + reserve_len - tail_commit) as u64, tail_commit);
                        }
                    }
                    if !newly_reserved {
                        newly_reserved = true;
                        first_raw_base = raw as usize;
                        first_raw_size = reserve_len;
                    } else {
                        // Registrar bloques adicionales reservados para liberarlos en Drop sin colisionar claves.
                        self.record_alloc(
                            raw as usize as u64,
                            reserve_len.min(64 * 1024 * 1024),
                            0x1_0000,
                            true,
                            raw as usize,
                            reserve_len,
                        );
                    }
                } else {
                    return 0;
                }
                cur = seg_end;
            }

            self.stats.mmap_count = self.stats.mmap_count.saturating_add(1);
            if newly_reserved {
                self.record_alloc(
                    first_raw_base as u64,
                    first_raw_size.min(64 * 1024 * 1024),
                    0x1_0000,
                    true,
                    first_raw_base,
                    first_raw_size,
                );
            }
            requested_addr
        }

        #[cfg(not(windows))]
        {
            let _ = (requested_addr, span);
            0
        }
    }

    fn alloc_direct(&mut self, size: usize, align: usize, is_mmap: bool) -> u64 {
        let extra = if align > PAGE_SIZE { align } else { 0 };
        let Some(raw_size) = align_up(size.saturating_add(extra), PAGE_SIZE) else {
            return 0;
        };
        let raw_base = unsafe { os_alloc_rw(raw_size) };
        if raw_base.is_null() {
            return 0;
        }
        let raw_addr = raw_base as usize;
        register_guest_rw_range(raw_addr as u64, raw_size);
        let aligned_addr = align_up(raw_addr, align).unwrap_or(raw_addr);
        if is_mmap {
            self.stats.mmap_count = self.stats.mmap_count.saturating_add(1);
        }
        let addr = aligned_addr as u64;
        self.record_alloc(addr, size, align, true, raw_addr, raw_size);
        addr
    }

    fn record_alloc(
        &mut self,
        addr: u64,
        size: usize,
        align: usize,
        is_direct: bool,
        raw_base: usize,
        raw_size: usize,
    ) {
        self.records.insert(
            addr,
            AllocRecord {
                size,
                align,
                is_direct,
                raw_base,
                raw_size,
                freed: false,
            },
        );
        self.stats.alloc_count = self.stats.alloc_count.saturating_add(1);
        self.stats.active_allocs = self.stats.active_allocs.saturating_add(1);
        self.stats.bytes_allocated_total = self.stats.bytes_allocated_total.saturating_add(size as u64);
        self.stats.bytes_in_use = self.stats.bytes_in_use.saturating_add(size as u64);
        if self.stats.bytes_in_use > self.stats.peak_bytes_in_use {
            self.stats.peak_bytes_in_use = self.stats.bytes_in_use;
        }
    }

    /// Reserva `nmemb * size` bytes inicializados a cero (`calloc`).
    pub fn calloc(&mut self, nmemb: usize, size: usize) -> u64 {
        let Some(total) = nmemb.checked_mul(size) else {
            return 0;
        };
        // VirtualAlloc entrega memoria ya puesta a cero.
        self.alloc(total, 16)
    }

    /// Redimensiona un bloque existente manteniendo su contenido (`realloc` / `reallocalign`).
    pub fn realloc(&mut self, ptr_addr: u64, new_size: usize, align: usize) -> u64 {
        if ptr_addr == 0 {
            return self.alloc(new_size, align);
        }
        if new_size == 0 {
            self.free(ptr_addr);
            return 0;
        }
        let old_info = self.records.get(&ptr_addr).copied();
        let effective_align = match old_info { Some(r) => align.max(r.align), None => align };
        let new_addr = self.alloc(new_size, effective_align);
        if new_addr == 0 {
            return 0;
        }
        if let Some(rec) = old_info {
            if !rec.freed {
                let copy_len = rec.size.min(new_size);
                // Safety: tanto el bloque antiguo como el nuevo pertenecen a `GuestAllocator`.
                unsafe {
                    ptr::copy_nonoverlapping(
                        ptr_addr as usize as *const u8,
                        new_addr as usize as *mut u8,
                        copy_len,
                    );
                }
                self.free(ptr_addr);
            }
        }
        new_addr
    }

    /// Libera un bloque previamente asignado. Tolera `0` o punteros desconocidos sin crashear.
    pub fn free(&mut self, ptr_addr: u64) -> bool {
        if ptr_addr == 0 {
            return true;
        }
        let Some(rec) = self.records.get_mut(&ptr_addr) else {
            return false;
        };
        if rec.freed {
            return false;
        }
        rec.freed = true;
        let sz = rec.size as u64;
        let is_direct = rec.is_direct;
        let raw_base = rec.raw_base;
        let raw_size = rec.raw_size;

        self.stats.free_count = self.stats.free_count.saturating_add(1);
        self.stats.active_allocs = self.stats.active_allocs.saturating_sub(1);
        self.stats.bytes_in_use = self.stats.bytes_in_use.saturating_sub(sz);

        if is_direct && raw_base != 0 {
            unregister_guest_range(raw_base as u64, raw_size);
            unsafe { os_free(raw_base as *mut u8, raw_size) };
            self.records.remove(&ptr_addr);
        }
        true
    }

    /// Desmapea `[addr, addr + len)` para `munmap` / `sceKernelBatchMap(UNMAP)`.
    /// Solo libera con `MEM_RELEASE` cuando el rango cubre completamente el bloque reservado;
    /// si es un desmapeo parcial aplica `MEM_DECOMMIT` preservando el resto de la region.
    pub fn unmap_range(&mut self, addr: u64, len: usize) -> bool {
        if addr == 0 {
            return true;
        }
        if let Some(rec) = self.records.get(&addr) {
            if !rec.freed && rec.is_direct && rec.raw_base != 0 {
                let raw_base = rec.raw_base;
                let raw_size = rec.raw_size;
                let aligned_len = if len == 0 {
                    raw_size
                } else {
                    align_up(len, PAGE_SIZE).unwrap_or(raw_size)
                };
                if addr == raw_base as u64 && (len == 0 || aligned_len >= raw_size) {
                    return self.free(addr);
                }
                let page_start = (addr as usize) & !(PAGE_SIZE - 1);
                let region_end = raw_base.saturating_add(raw_size);
                let sub_end = page_start.saturating_add(aligned_len).min(region_end);
                let sub_len = sub_end.saturating_sub(page_start);
                if sub_len > 0 {
                    unregister_guest_rw_only(page_start as u64, sub_len);
                    #[cfg(windows)]
                    unsafe {
                        let _ = VirtualFree(page_start as *mut c_void, sub_len, MEM_DECOMMIT);
                    }
                }
                return true;
            }
        }
        if len > 0 {
            let page_start = (addr as usize) & !(PAGE_SIZE - 1);
            let Some(page_end) = align_up((addr as usize).saturating_add(len), PAGE_SIZE) else {
                return false;
            };
            let mut covering: Option<(usize, usize)> = None;
            for rec in self.records.values() {
                if !rec.freed && rec.is_direct && rec.raw_base != 0 {
                    let r_start = rec.raw_base;
                    let r_end = r_start.saturating_add(rec.raw_size);
                    if page_start >= r_start && page_start < r_end {
                        covering = Some((r_start, r_end));
                        break;
                    }
                }
            }
            if let Some((_r_start, r_end)) = covering {
                let sub_end = page_end.min(r_end);
                let sub_len = sub_end.saturating_sub(page_start);
                if sub_len > 0 {
                    unregister_guest_rw_only(page_start as u64, sub_len);
                    #[cfg(windows)]
                    unsafe {
                        let _ = VirtualFree(page_start as *mut c_void, sub_len, MEM_DECOMMIT);
                    }
                }
                return true;
            }
        }
        self.free(addr)
    }

    /// Devuelve el tamano util registrado de un bloque activo (0 si no existe).
    pub fn usable_size(&self, ptr_addr: u64) -> usize {
        self.records
            .get(&ptr_addr)
            .filter(|r| !r.freed)
            .map(|r| r.size)
            .unwrap_or(0)
    }

    /// Comprueba si una direccion pertenece a alguna region asignada por el heap invitado.
    pub fn contains_address(&self, addr: u64) -> bool {
        if addr == 0 {
            return false;
        }
        if !self.globals_page.is_null() {
            let b = self.globals_page as usize as u64;
            if addr >= b && addr < b + PAGE_SIZE as u64 {
                return true;
            }
        }
        for arena in &self.arenas {
            let b = arena.base as usize as u64;
            if addr >= b && addr < b + arena.size as u64 {
                return true;
            }
        }
        for (&a, rec) in &self.records {
            if rec.is_direct && !rec.freed && addr >= a && addr < a + rec.size as u64 {
                return true;
            }
        }
        false
    }

    /// Asigna un offset fisico sintetico alineado para `sceKernelAllocateDirectMemory`.
    pub fn alloc_direct_phys_offset(&mut self, len: u64, align: u64) -> u64 {
        let a = align.max(0x1_0000);
        let aligned = (self.next_direct_phys_offset + a - 1) & !(a - 1);
        self.next_direct_phys_offset = aligned.saturating_add(len.max(0x1_0000));
        aligned
    }
}

/// Verifica en Windows que todo el rango `[addr, addr + len)` es escribible (y si alguna
/// subpagina esta en `MEM_RESERVE` privada `PAGE_READWRITE`, la compromete de forma segura).
/// Evita cualquier Access Violation dentro de Rust mientras se retiene `Mutex<HleDispatcher>`.
pub fn ensure_guest_range_writable(addr: u64, len: usize) -> bool {
    if len == 0 {
        return true;
    }
    if addr < 0x10000 || addr >= 0x0000_7FFF_FFFF_0000 {
        return false;
    }
    let Some(end) = (addr as usize).checked_add(len) else {
        return false;
    };
    if cached_range_is_writable(addr, end as u64) {
        return true;
    }
    #[cfg(windows)]
    {
        let mut cur = addr as usize;
        while cur < end {
            let mut mbi: MemoryBasicInformation = unsafe { std::mem::zeroed() };
            let q = unsafe {
                VirtualQuery(
                    cur as *const c_void,
                    &mut mbi,
                    std::mem::size_of::<MemoryBasicInformation>(),
                )
            };
            if q == 0 {
                return false;
            }
            let region_end = (mbi.base_address as usize).saturating_add(mbi.region_size);
            let seg_end = end.min(region_end);
            if seg_end <= cur {
                return false;
            }
            if mbi.state == MEM_COMMIT {
                let prot = mbi.protect & 0xFF;
                if prot != PAGE_READWRITE && prot != PAGE_EXECUTE_READWRITE {
                    return false;
                }
                // Si la pagina pertenece a una region `reserved` del invitado (p. ej. comprometida
                // bajo demanda por VehGuard en bloques de 64 KiB), la promovemos al cache RW.
                let base_u64 = mbi.base_address as usize as u64;
                if is_guest_mapped_address(base_u64, mbi.region_size) {
                    register_guest_rw_range(base_u64, mbi.region_size);
                }
            } else if mbi.state == MEM_RESERVE
                && mbi.mem_type == MEM_PRIVATE
                && (mbi.allocation_protect & 0xFF) == PAGE_READWRITE
            {
                let page_start = cur & !(PAGE_SIZE - 1);
                let page_end = align_up(seg_end, PAGE_SIZE).unwrap_or(seg_end).min(region_end);
                let commit_len = page_end.saturating_sub(page_start);
                if commit_len == 0 {
                    return false;
                }
                let p = unsafe {
                    VirtualAlloc(page_start as *mut c_void, commit_len, MEM_COMMIT, PAGE_READWRITE)
                };
                if p.is_null() {
                    return false;
                }
                register_guest_rw_range(page_start as u64, commit_len);
            } else {
                return false;
            }
            cur = seg_end;
        }
        true
    }
    #[cfg(not(windows))]
    {
        let _ = end;
        true
    }
}

/// Verifica en Windows que todo el rango `[addr, addr + len)` esta comprometido y es legible
/// (incluyendo paginas `PAGE_READONLY`/`PAGE_EXECUTE_READ` como `.rodata` de `eboot.bin`).
pub fn ensure_guest_range_readable(addr: u64, len: usize) -> bool {
    if len == 0 {
        return true;
    }
    if addr < 0x10000 || addr >= 0x0000_7FFF_FFFF_0000 {
        return false;
    }
    let Some(end) = (addr as usize).checked_add(len) else {
        return false;
    };
    if cached_range_is_readable(addr, end as u64) {
        return true;
    }
    #[cfg(windows)]
    {
        let mut cur = addr as usize;
        while cur < end {
            let mut mbi: MemoryBasicInformation = unsafe { std::mem::zeroed() };
            let q = unsafe {
                VirtualQuery(
                    cur as *const c_void,
                    &mut mbi,
                    std::mem::size_of::<MemoryBasicInformation>(),
                )
            };
            if q == 0 || mbi.state != MEM_COMMIT {
                return false;
            }
            let prot = mbi.protect & 0xFF;
            if prot != PAGE_READONLY
                && prot != PAGE_READWRITE
                && prot != PAGE_EXECUTE_READ
                && prot != PAGE_EXECUTE_READWRITE
            {
                return false;
            }
            let base_u64 = mbi.base_address as usize as u64;
            if is_guest_mapped_address(base_u64, mbi.region_size) {
                if prot == PAGE_READWRITE || prot == PAGE_EXECUTE_READWRITE {
                    register_guest_rw_range(base_u64, mbi.region_size);
                } else {
                    register_guest_readable_range(base_u64, mbi.region_size);
                }
            }
            let region_end = (mbi.base_address as usize).saturating_add(mbi.region_size);
            let seg_end = end.min(region_end);
            if seg_end <= cur {
                return false;
            }
            cur = seg_end;
        }
        true
    }
    #[cfg(not(windows))]
    {
        let _ = end;
        true
    }
}

/// Variante de `ensure_guest_range_readable` para buffers GPU/VideoOut alojados en regiones
/// `MEM_RESERVE` privadas `PAGE_READWRITE` (p. ej. direct memory > 1 GiB cuyos framebuffers
/// aun no fueron tocados por la CPU): compromete bajo demanda dichas paginas antes de leer.
pub fn ensure_guest_range_readable_commit_rw(addr: u64, len: usize) -> bool {
    if len == 0 {
        return true;
    }
    if addr < 0x10000 || addr >= 0x0000_7FFF_FFFF_0000 {
        return false;
    }
    let Some(end) = (addr as usize).checked_add(len) else {
        return false;
    };
    if cached_range_is_readable(addr, end as u64) {
        return true;
    }
    #[cfg(windows)]
    {
        let mut cur = addr as usize;
        while cur < end {
            let mut mbi: MemoryBasicInformation = unsafe { std::mem::zeroed() };
            let q = unsafe {
                VirtualQuery(
                    cur as *const c_void,
                    &mut mbi,
                    std::mem::size_of::<MemoryBasicInformation>(),
                )
            };
            if q == 0 {
                return false;
            }
            let region_end = (mbi.base_address as usize).saturating_add(mbi.region_size);
            let seg_end = end.min(region_end);
            if seg_end <= cur {
                return false;
            }
            if mbi.state == MEM_COMMIT {
                let prot = mbi.protect & 0xFF;
                if prot != PAGE_READONLY
                    && prot != PAGE_READWRITE
                    && prot != PAGE_EXECUTE_READ
                    && prot != PAGE_EXECUTE_READWRITE
                {
                    return false;
                }
            } else if mbi.state == MEM_RESERVE
                && mbi.mem_type == MEM_PRIVATE
                && (mbi.allocation_protect & 0xFF) == PAGE_READWRITE
            {
                let page_start = cur & !(PAGE_SIZE - 1);
                let page_end = align_up(seg_end, PAGE_SIZE).unwrap_or(seg_end).min(region_end);
                let commit_len = page_end.saturating_sub(page_start);
                if commit_len == 0 {
                    return false;
                }
                let p = unsafe {
                    VirtualAlloc(page_start as *mut c_void, commit_len, MEM_COMMIT, PAGE_READWRITE)
                };
                if p.is_null() {
                    return false;
                }
                register_guest_rw_range(page_start as u64, commit_len);
            } else {
                return false;
            }
            cur = seg_end;
        }
        true
    }
    #[cfg(not(windows))]
    {
        let _ = end;
        true
    }
}

impl Drop for GuestAllocator {
    fn drop(&mut self) {
        // 1. Liberar todas las asignaciones directas aun activas.
        for rec in self.records.values() {
            if rec.is_direct && !rec.freed && rec.raw_base != 0 {
                unregister_guest_range(rec.raw_base as u64, rec.raw_size);
                unsafe { os_free(rec.raw_base as *mut u8, rec.raw_size) };
            }
        }
        self.records.clear();

        // 2. Liberar todas las arenas.
        for arena in self.arenas.drain(..) {
            unregister_guest_range(arena.base as usize as u64, arena.size);
            unsafe { os_free(arena.base, arena.size) };
        }

        // 3. Liberar la pagina de globals invitados.
        if !self.globals_page.is_null() {
            unregister_guest_range(self.globals_page as usize as u64, PAGE_SIZE);
            unsafe { os_free(self.globals_page, PAGE_SIZE) };
            self.globals_page = ptr::null_mut();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guest_allocator_alineacion_escritura_realloc_y_free() {
        let mut heap = GuestAllocator::new();

        let p1 = heap.alloc(24, 16);
        assert_ne!(p1, 0);
        assert_eq!(p1 % 16, 0);
        assert_eq!(heap.usable_size(p1), 24);

        let p2 = heap.alloc(128, 64);
        assert_ne!(p2, 0);
        assert_eq!(p2 % 64, 0);
        unsafe {
            ptr::write_bytes(p2 as usize as *mut u8, 0xA5, 128);
            assert_eq!(*(p2 as usize as *const u8), 0xA5);
            assert_eq!(*((p2 as usize + 127) as *const u8), 0xA5);
        }

        // Realloc conserva datos previos.
        let p3 = heap.realloc(p2, 256, 64);
        assert_ne!(p3, 0);
        assert_eq!(p3 % 64, 0);
        unsafe {
            assert_eq!(*(p3 as usize as *const u8), 0xA5);
            assert_eq!(*((p3 as usize + 127) as *const u8), 0xA5);
        }

        // Bloque grande (VirtualAlloc directo) y mmap.
        let big = heap.alloc(512 * 1024, 4096);
        assert_ne!(big, 0);
        assert_eq!(big % 4096, 0);
        assert!(heap.contains_address(big));

        let mapped = heap.map_region(65536, 4096);
        assert_ne!(mapped, 0);
        assert_eq!(heap.stats.mmap_count, 1);

        assert!(heap.free(p1));
        assert!(heap.free(p3));
        assert!(heap.free(big));
        assert!(heap.free(mapped));
        assert_eq!(heap.stats.active_allocs, 0);
        assert_eq!(heap.stats.bytes_in_use, 0);

        // Globals invitados legibles/escribibles.
        let err_p = heap.errno_addr();
        let pp = heap.proc_param_addr();
        let lp = heap.libc_param_addr();
        assert_ne!(err_p, 0);
        assert_ne!(pp, 0);
        assert_ne!(lp, 0);
        unsafe {
            ptr::write_unaligned(err_p as usize as *mut i32, 22);
            assert_eq!(ptr::read_unaligned(err_p as usize as *const i32), 22);
            assert_eq!(ptr::read_unaligned((pp + 8) as usize as *const u32), 0x4942_524F);
        }
    }

    #[test]
    fn guest_range_cache_acierta_y_desregistra() {
        let mut heap = GuestAllocator::new();
        let big = heap.alloc(512 * 1024, 4096);
        assert_ne!(big, 0);
        let (hits_before, _) = guest_range_cache_stats();
        assert!(ensure_guest_range_readable(big, 4096));
        assert!(ensure_guest_range_writable(big + 4096, 4096));
        let (hits_after, _) = guest_range_cache_stats();
        assert!(hits_after >= hits_before + 2);
        assert!(heap.free(big));
    }

    #[test]
    fn fase17_guest_range_cache_reserved_index() {
        let fake_base: u64 = 0x0000_5555_0000_0000;
        let fake_len: usize = 2 * 1024 * 1024;
        register_guest_reserved_range(fake_base, fake_len);
        assert!(has_registered_guest_ranges());
        assert!(is_guest_mapped_address(fake_base + 4096, 256));
        assert!(!is_guest_readable_cached(fake_base + 4096, 256));
        assert!(!is_guest_mapped_address(fake_base + fake_len as u64 + 65536, 256));
        unregister_guest_range(fake_base, fake_len);
        assert!(!is_guest_mapped_address(fake_base + 4096, 256));
    }

    #[test]
    fn proc_param_exposes_ps5_libc_param_layout() {
        let mut heap = GuestAllocator::new();
        let pp = heap.proc_param_addr();
        let lp = heap.libc_param_addr();
        assert_ne!(pp, 0);
        assert_ne!(lp, 0);
        unsafe {
            assert_eq!(ptr::read_unaligned(pp as usize as *const u64), 0x60);
            assert_eq!(ptr::read_unaligned((pp + 0x28) as usize as *const u64), lp);
            assert_eq!(ptr::read_unaligned((pp + 0x38) as usize as *const u64), lp);
            assert_eq!(ptr::read_unaligned(lp as usize as *const u64), 0xA8);
            assert_eq!(ptr::read_unaligned((lp + 0x08) as usize as *const u32), 1);
            assert_eq!(ptr::read_unaligned((lp + 0x0C) as usize as *const u32), 0);
            assert_eq!(ptr::read_unaligned((lp + 0x30) as usize as *const u64), 0);
        }
        let std3_end = heap.std_file_addr(3) + 0x80;
        let (mask_ptr, table_ptr) = heap.libc_trace_addrs();
        assert!(mask_ptr >= std3_end);
        assert!(table_ptr >= mask_ptr + 8);
        assert!(ensure_guest_range_writable(mask_ptr, 8));
        assert!(ensure_guest_range_writable(table_ptr, 128 * 8));
    }

    #[test]
    fn unmap_range_parcial_preserva_paginas_vecinas_y_recommit() {
        let mut heap = GuestAllocator::new();
        let base: u64 = 0x0000_5678_1000_0000;
        let mapped = heap.map_fixed_region(base, 64 * 1024);
        assert_eq!(mapped, base);
        assert!(ensure_guest_range_writable(base, 64 * 1024));
        unsafe {
            ptr::write_unaligned((base + 16 * 1024) as usize as *mut u64, 0xCAFE_BABE_1234_5678);
        }
        assert!(heap.unmap_range(base, 16 * 1024));
        assert!(!is_guest_readable_cached(base, 4096));
        assert!(is_guest_mapped_address(base, 4096));
        assert!(ensure_guest_range_readable(base + 16 * 1024, 4096));
        unsafe {
            assert_eq!(
                ptr::read_unaligned((base + 16 * 1024) as usize as *const u64),
                0xCAFE_BABE_1234_5678
            );
        }
        assert!(ensure_guest_range_writable(base, 16 * 1024));
        assert!(heap.unmap_range(base, 64 * 1024));
        assert!(!is_guest_mapped_address(base, 64 * 1024));
    }
}
