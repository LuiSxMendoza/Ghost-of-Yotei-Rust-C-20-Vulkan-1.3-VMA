//! Stubs HLE para `libSceAgcDriver` (8 NIDs en `eboot.bin` + 29 NIDs propios de `libSceAgc.sprx`).
//!
//! `libSceAgcDriver` gestiona la capa de driver GPU de bajo nivel (memoria de
//! comandos, registro de recursos, envios y flip). En Fase 2 se incluyen todos
//! los NIDs detectados en `eboot.bin` y `libSceAgc.sprx`, destacando
//! `sceAgcDriverRegisterResource` y `sceAgcDriverSetFlip`.

use crate::dispatcher::{HleDispatcher, HleRuntimeState, HleStubEntry, stub_return_zero};

const MODULE: &str = "libSceAgcDriver";

fn hle_agc_driver_register_owner(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let out_handle = args.first().copied().unwrap_or(0);
    let handle = state.alloc_handle() as u32;
    if out_handle != 0 {
        unsafe {
            std::ptr::write_unaligned(out_handle as usize as *mut u32, handle);
        }
    }
    0
}

fn hle_agc_driver_register_resource(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let out_handle = args.first().copied().unwrap_or(0);
    let handle = state.alloc_handle() as u32;
    if out_handle != 0 {
        unsafe {
            std::ptr::write_unaligned(out_handle as usize as *mut u32, handle);
        }
    }
    0
}

fn hle_agc_driver_set_flip(state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    state.flip_count = state.flip_count.saturating_add(1);
    0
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

/// NIDs de `libSceAgcDriver` (8 de `eboot.bin` + 28 adicionales de `libSceAgc.sprx`;
/// `gSRnr79F8tQ` aparece en ambos y se registra una sola vez = 36 NIDs unicos).
pub const AGC_DRIVER_ENTRIES: &[HleStubEntry] = &[
    // 8 NIDs importados por `eboot.bin`
    stub_entry("UglJIZjGssM"),
    stub_entry("AhGvpITrf4M"),
    stub_entry("gSRnr79F8tQ"),
    stub_entry("w2rJhmD+dsE"),
    HleStubEntry {
        module: MODULE,
        nid: "X-Nm5KLREeg",
        symbol_name: "sceAgcDriverRegisterOwner",
        implemented: true,
        handler: hle_agc_driver_register_owner,
    },
    HleStubEntry {
        module: MODULE,
        nid: "W5z4eZrjEas",
        symbol_name: "sceAgcDriverRegisterResource",
        implemented: true,
        handler: hle_agc_driver_register_resource,
    },
    stub_entry("XlNp7jzGiPo"),
    stub_entry("MM4IZSEYytQ"),
    // 28 NIDs adicionales observados en la tabla propia de `libSceAgc.sprx`
    stub_entry("VhLnEiTuuWo"),
    stub_entry("-vc-xL+G8u0"),
    stub_entry("zmw2uVSEj94"),
    stub_entry("+b34-CLWc0s"),
    stub_entry("LEnn-4ARRJM"),
    stub_entry("2PrsbRYyZi4"),
    HleStubEntry {
        module: MODULE,
        nid: "cwbxjPSJ7WQ",
        symbol_name: "sceAgcDriverSetFlip",
        implemented: true,
        handler: hle_agc_driver_set_flip,
    },
    stub_entry("0MtUJ3BpGhE"),
    stub_entry("u8BkdHb1+Po"),
    stub_entry("gyVTZWyySpM"),
    stub_entry("UM9b9NunSrE"),
    stub_entry("WNyjOWq8-Vk"),
    stub_entry("i6bfTi13ApA"),
    stub_entry("k8rLr8nq-hE"),
    stub_entry("AU87qNukGi4"),
    stub_entry("aCfbPzyjU90"),
    stub_entry("kAPt2J4U3v8"),
    stub_entry("oFb2hMcoJa4"),
    stub_entry("xDPdCurOujQ"),
    stub_entry("KtIXf8La96k"),
    stub_entry("UM8rn9hRWrY"),
    stub_entry("lYz7vbL4W4A"),
    stub_entry("nR6xhiFsOoc"),
    stub_entry("SFB48L57OKQ"),
    stub_entry("yuO+lNrj+Do"),
    stub_entry("Um-jkyDy9rI"),
    stub_entry("HMnVBVUyajk"),
    stub_entry("+ADiO6FQvEA"),
];

/// Registra los 36 NIDs unicos de `libSceAgcDriver` en el despachador HLE.
pub fn register(dispatcher: &mut HleDispatcher) {
    dispatcher.register_entries(AGC_DRIVER_ENTRIES);
}
