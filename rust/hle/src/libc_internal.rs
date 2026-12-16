//! Cobertura HLE para `libSceLibcInternalExt` (6 NIDs importados por `libc.prx`).
//!
//! En PS5 `sce_module/libc.prx` importa 6 NIDs de `libSceLibcInternalExt`
//! (trazado de heap y extensiones internas del asignador). Registrar los 6
//! NIDs reales evita fallbacks al cargar `libc.prx` en modo LLE.

use crate::dispatcher::{HleDispatcher, HleRuntimeState, HleStubEntry, stub_return_zero};

const MODULE: &str = "libSceLibcInternalExt";

/// `sceLibcHeapGetTraceInfo`: devuelve 0 (sin trazador externo activo).
fn hle_heap_get_trace_info(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let out = args.first().copied().unwrap_or(0);
    if out != 0 {
        unsafe {
            std::ptr::write_bytes(out as usize as *mut u8, 0, 32);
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
    stub_entry("OQ-dzhlnM28"),
    stub_entry("qBS714-Jr3g"),
];

/// Registra los 6 NIDs de `libSceLibcInternalExt` en el despachador HLE.
pub fn register(dispatcher: &mut HleDispatcher) {
    dispatcher.register_entries(LIBC_INTERNAL_EXT_ENTRIES);
}
