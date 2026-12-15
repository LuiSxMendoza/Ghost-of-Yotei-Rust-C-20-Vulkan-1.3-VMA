//! Stubs HLE para `libScePsml` (13 NIDs importados en `eboot.bin`).
//!
//! `libScePsml` proporciona primitivas de sincronizacion ligera/colas de tareas
//! en userland para PS5. En Fase 2 se registran sus 13 NIDs reales con retorno
//! seguro `0` (`SCE_OK`).

use crate::dispatcher::{HleDispatcher, HleStubEntry, stub_return_zero};

const MODULE: &str = "libScePsml";

const fn stub_entry(nid: &'static str) -> HleStubEntry {
    HleStubEntry {
        module: MODULE,
        nid,
        symbol_name: "",
        implemented: false,
        handler: stub_return_zero,
    }
}

/// Los 13 NIDs reales de `libScePsml` importados por `eboot.bin`.
pub const PSML_ENTRIES: &[HleStubEntry] = &[
    stub_entry("3WVD91e12ZQ"),
    stub_entry("+2KpvixvL6E"),
    stub_entry("eWoKNeB6V-k"),
    stub_entry("jEevBXmagOQ"),
    stub_entry("VGjrQa-WqdU"),
    stub_entry("fccGInHrj8A"),
    stub_entry("JaLBe0P3jSU"),
    stub_entry("AHalTX9wFZY"),
    stub_entry("94iBp3KvIuI"),
    stub_entry("GHna9-DvnUk"),
    stub_entry("GJY0MvuTcs8"),
    stub_entry("LXq+6mIxpCw"),
    stub_entry("FSGaTQze0UY"),
];

/// Registra los 13 NIDs de `libScePsml` en el despachador HLE.
pub fn register(dispatcher: &mut HleDispatcher) {
    dispatcher.register_entries(PSML_ENTRIES);
}
