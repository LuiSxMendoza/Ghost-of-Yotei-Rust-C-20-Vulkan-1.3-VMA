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

const MEM_COMMIT: u32 = 0x0000_1000;
const MEM_RESERVE: u32 = 0x0000_2000;
const MEM_RELEASE: u32 = 0x0000_8000;
const PAGE_READWRITE: u32 = 0x04;

/// Tamano de cada arena de bloques pequenos/medianos (4 MiB).
const ARENA_SIZE_BYTES: usize = 4 * 1024 * 1024;
/// Umbral por encima del cual se usa una region `VirtualAlloc` dedicada.
const DIRECT_ALLOC_THRESHOLD: usize = 256 * 1024;
/// Tamano de pagina x86-64.
const PAGE_SIZE: usize = 4096;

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

// Safety: `GuestAllocator` es propiedad exclusiva de `YoteiRuntime` y solo se accede
// bajo la disciplina de propiedad de `YoteiRuntime`.
unsafe impl Send for GuestAllocator {}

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
        unsafe {
            let base = page as usize as u64;
            // Heap size / max heap size para `_sceLibcParam` (512 MiB por defecto).
            let heap_sz_ptr = page.add(Self::OFF_HEAP_SIZE).cast::<u64>();
            let max_heap_ptr = page.add(Self::OFF_MAX_HEAP_SIZE).cast::<u64>();
            ptr::write_unaligned(heap_sz_ptr, 512 * 1024 * 1024);
            ptr::write_unaligned(max_heap_ptr, 1024 * 1024 * 1024);

            // `_sceLibcParam` (layout PS4/PS5 SceLibcParam simplificado y seguro):
            //   +0x00: size (0x60)
            //   +0x08: magic (0x00000001_00000000)
            //   +0x10: sceLibcHeapSize* (puntero a u64)
            //   +0x18: sceLibcHeapDelayedAlloc*
            //   +0x20: sceLibcHeapExtendedAlloc*
            //   +0x28: sceLibcHeapInitialSize*
            let lp = page.add(Self::OFF_LIBC_PARAM);
            ptr::write_unaligned(lp.add(0x00).cast::<u64>(), 0x60);
            ptr::write_unaligned(lp.add(0x08).cast::<u64>(), 1);
            ptr::write_unaligned(lp.add(0x10).cast::<u64>(), base + Self::OFF_HEAP_SIZE as u64);
            ptr::write_unaligned(lp.add(0x28).cast::<u64>(), base + Self::OFF_HEAP_SIZE as u64);
            ptr::write_unaligned(lp.add(0x30).cast::<u64>(), base + Self::OFF_MAX_HEAP_SIZE as u64);

            // `SceProcParam` (layout PS4/PS5):
            //   +0x00: size (0x50)
            //   +0x08: magic (0x4942524F = "ORBI")
            //   +0x0C: entry_count (1)
            //   +0x10: sdk_version (0x09000040)
            //   +0x28: sceLibcParam*
            let pp = page.add(Self::OFF_PROC_PARAM);
            ptr::write_unaligned(pp.add(0x00).cast::<u64>(), 0x50);
            ptr::write_unaligned(pp.add(0x08).cast::<u32>(), 0x4942_524F);
            ptr::write_unaligned(pp.add(0x0C).cast::<u32>(), 1);
            ptr::write_unaligned(pp.add(0x10).cast::<u32>(), 0x0900_0040);
            ptr::write_unaligned(pp.add(0x28).cast::<u64>(), base + Self::OFF_LIBC_PARAM as u64);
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
    /// (por ejemplo `sceKernelBatchMap` en `0x10_0000_0000` para el heap de `libc.prx` LLE).
    ///
    /// Si el tamano solicitado supera 64 MiB y el commit completo falla por cuota del SO,
    /// reserva el rango completo (`MEM_RESERVE`) y compromete los primeros 64 MiB para
    /// permitir que `sceLibcMspaceCreate` y el arranque inicial operen sin agotar RAM.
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
        let base_req = (requested_addr as usize) & !(0xFFFFusize);
        let offset_in_gran = (requested_addr as usize) - base_req;
        let Some(total_size) = align_up(aligned_size.saturating_add(offset_in_gran), PAGE_SIZE) else {
            return 0;
        };

        #[cfg(windows)]
        let raw_base: *mut u8 = unsafe {
            // En Windows, `MEM_COMMIT` en `PAGE_READWRITE` es lazy en paginas fisicas:
            // solo consume RAM por cada pagina realmente tocada. Permitimos commit
            // completo hasta 1 GiB (suficiente para el mspace principal de ~620 MiB
            // de `libc.prx` LLE); por encima de 1 GiB comprometemos cabecera y cola.
            let max_eager_commit: usize = 1024 * 1024 * 1024;
            if total_size <= max_eager_commit {
                VirtualAlloc(
                    base_req as *mut c_void,
                    total_size,
                    MEM_RESERVE | MEM_COMMIT,
                    PAGE_READWRITE,
                )
                .cast::<u8>()
            } else {
                let reserved = VirtualAlloc(
                    base_req as *mut c_void,
                    total_size,
                    MEM_RESERVE,
                    PAGE_READWRITE,
                );
                if reserved.is_null() {
                    ptr::null_mut()
                } else {
                    let head_commit = (64 * 1024 * 1024).min(total_size);
                    let tail_commit = (4 * 1024 * 1024).min(total_size.saturating_sub(head_commit));
                    let head_ok = !VirtualAlloc(
                        reserved,
                        head_commit,
                        MEM_COMMIT,
                        PAGE_READWRITE,
                    )
                    .is_null();
                    let tail_ok = if tail_commit > 0 {
                        let tail_ptr = reserved.cast::<u8>().add(total_size - tail_commit);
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
                        reserved.cast::<u8>()
                    }
                }
            }
        };

        #[cfg(not(windows))]
        let raw_base: *mut u8 = ptr::null_mut();

        if raw_base.is_null() {
            return 0;
        }
        let raw_addr = raw_base as usize;
        self.stats.mmap_count = self.stats.mmap_count.saturating_add(1);
        self.record_alloc(
            requested_addr,
            total_size.min(64 * 1024 * 1024),
            0x1_0000,
            true,
            raw_addr,
            total_size,
        );
        requested_addr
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
            unsafe { os_free(raw_base as *mut u8, raw_size) };
            self.records.remove(&ptr_addr);
        }
        true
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

impl Drop for GuestAllocator {
    fn drop(&mut self) {
        // 1. Liberar todas las asignaciones directas aun activas.
        for rec in self.records.values() {
            if rec.is_direct && !rec.freed && rec.raw_base != 0 {
                unsafe { os_free(rec.raw_base as *mut u8, rec.raw_size) };
            }
        }
        self.records.clear();

        // 2. Liberar todas las arenas.
        for arena in self.arenas.drain(..) {
            unsafe { os_free(arena.base, arena.size) };
        }

        // 3. Liberar la pagina de globals invitados.
        if !self.globals_page.is_null() {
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
}
