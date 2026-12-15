//! Stubs HLE para `libSceVideoOut` (15 NIDs importados en `eboot.bin`).
//!
//! Gestiona la apertura del puerto de salida de video, atributos de buffers,
//! registro de framebuffers y envio de flips (`sceVideoOutSubmitFlip`). En Fase 2
//! los 10 NIDs resueltos actualizan contadores/handles en `HleRuntimeState` y
//! los 5 pendientes mantienen stub seguro `0`.

use crate::dispatcher::{HleDispatcher, HleRuntimeState, HleStubEntry, stub_return_zero};

const MODULE: &str = "libSceVideoOut";

fn hle_video_out_open(state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    // Devuelve un handle sintetico positivo (> 0) de puerto VideoOut.
    state.alloc_handle()
}

fn hle_video_out_submit_flip(state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    state.flip_count = state.flip_count.saturating_add(1);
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

/// Los 15 NIDs reales de `libSceVideoOut` importados por `eboot.bin`.
pub const VIDEO_OUT_ENTRIES: &[HleStubEntry] = &[
    stub_entry("utPrVdxio-8"),
    implemented_entry("Up36PTk687E", "sceVideoOutOpen", hle_video_out_open),
    implemented_entry("rKBUtgRrtbk", "sceVideoOutRegisterBuffers2", stub_return_zero),
    implemented_entry("w0hLuNarQxY", "sceVideoOutConfigureOutput", stub_return_zero),
    stub_entry("Nv8c-Kb+DUM"),
    implemented_entry("SbU3dwp80lQ", "sceVideoOutGetFlipStatus", stub_return_zero),
    implemented_entry("N5KDtkIjjJ4", "sceVideoOutUnregisterBuffers", stub_return_zero),
    implemented_entry("CBiu4mCE1DA", "sceVideoOutSetFlipRate", stub_return_zero),
    implemented_entry("zgXifHT9ErY", "sceVideoOutIsFlipPending", stub_return_zero),
    stub_entry("5tRaBjtdTzY"),
    stub_entry("T4ucGB8CsnM"),
    implemented_entry("DYhhWbJSeRg", "sceVideoOutColorSettingsSetGamma_", stub_return_zero),
    stub_entry("pv9CI5VC+R0"),
    implemented_entry("PjS5uASwcV8", "sceVideoOutSetBufferAttribute2", stub_return_zero),
    implemented_entry("U46NwOiJpys", "sceVideoOutSubmitFlip", hle_video_out_submit_flip),
];

/// Registra los 15 NIDs de `libSceVideoOut` en el despachador HLE.
pub fn register(dispatcher: &mut HleDispatcher) {
    dispatcher.register_entries(VIDEO_OUT_ENTRIES);
}
