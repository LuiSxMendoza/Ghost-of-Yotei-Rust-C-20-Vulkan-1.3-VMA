//! Cobertura HLE para `libSceLibcInternalExt` (6 NIDs importados por `libc.prx`).
//!
//! En PS5 `sce_module/libc.prx` importa 6 NIDs de `libSceLibcInternalExt`
//! (trazado de heap y extensiones internas del asignador). Registrar los 6
//! NIDs reales evita fallbacks al cargar `libc.prx` en modo LLE.

use crate::dispatcher::{HleDispatcher, HleRuntimeState, HleStubEntry, stub_return_zero};

const MODULE: &str = "libSceLibcInternalExt";

/// `sceLibcHeapGetTraceInfo`: rellena `SceLibcHeapTraceInfo` (32 B) con trazado
/// deshabilitado (`trace_enabled=0`) y punteros persistentes no nulos para el
/// bitmap de mspaces (`+0x10`) y la tabla de 128 punteros (`+0x18`).
fn hle_heap_get_trace_info(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let out = args.first().copied().unwrap_or(0);
    if out != 0 && crate::guest_heap::ensure_guest_range_writable(out, 32) {
        let (mask_ptr, table_ptr) = state.guest_heap.libc_trace_addrs();
        unsafe {
            let base = out as usize as *mut u8;
            std::ptr::write_unaligned(base.add(0x00) as *mut u64, 0x20);
            std::ptr::write_unaligned(base.add(0x08) as *mut u32, 1);
            std::ptr::write_unaligned(base.add(0x0C) as *mut u32, 0);
            std::ptr::write_unaligned(base.add(0x10) as *mut u64, mask_ptr);
            std::ptr::write_unaligned(base.add(0x18) as *mut u64, table_ptr);
        }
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

/// Los 6 NIDs de `libSceLibcInternalExt` importados por `sce_module/libc.prx`.
pub const LIBC_INTERNAL_EXT_ENTRIES: &[HleStubEntry] = &[
    implemented_entry("NWtTN10cJzE", "sceLibcHeapGetTraceInfo", hle_heap_get_trace_info),
    stub_entry("EHsF2i9FXPM"),
    stub_entry("al3JzFI9MQ0"),
    stub_entry("tB59hFLH3SA"),
    implemented_entry("OQ-dzhlnM28", "sceLibcHeapExit_hle", stub_return_zero),
    stub_entry("qBS714-Jr3g"),
];

/// Registra los 6 NIDs de `libSceLibcInternalExt` en el despachador HLE.
pub fn register(dispatcher: &mut HleDispatcher) {
    dispatcher.register_entries(LIBC_INTERNAL_EXT_ENTRIES);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heap_get_trace_info_fills_non_null_mask_and_table() {
        let mut state = HleRuntimeState::default();
        let mut buf = [0xAAu8; 32];
        let rc = hle_heap_get_trace_info(&mut state, &[buf.as_mut_ptr() as usize as u64]);
        assert_eq!(rc, 0);
        assert_eq!(u64::from_le_bytes(buf[0x00..0x08].try_into().unwrap()), 0x20);
        assert_eq!(u32::from_le_bytes(buf[0x08..0x0C].try_into().unwrap()), 1);
        assert_eq!(u32::from_le_bytes(buf[0x0C..0x10].try_into().unwrap()), 0);
        let mask_ptr = u64::from_le_bytes(buf[0x10..0x18].try_into().unwrap());
        let table_ptr = u64::from_le_bytes(buf[0x18..0x20].try_into().unwrap());
        assert_ne!(mask_ptr, 0);
        assert_ne!(table_ptr, 0);
        let (exp_mask, exp_table) = state.guest_heap.libc_trace_addrs();
        assert_eq!(mask_ptr, exp_mask);
        assert_eq!(table_ptr, exp_table);
    }
}
