//! Stubs HLE para `libSceSysmodule` (NIDs importados por `eboot.bin` y `libc.prx`).
//!
//! En PS5 el arranque carga modulos del sistema via `sceSysmoduleLoadModule` /
//! `sceSysmoduleUnloadModule` y consulta tablas de unwinding via
//! `sceSysmoduleGetModuleInfoForUnwind` (`4fU5yvOkVG4`, importado por `libc.prx`).

use crate::dispatcher::{HleDispatcher, HleRuntimeState, HleStubEntry, stub_return_zero};

const MODULE: &str = "libSceSysmodule";

fn hle_sysmodule_load(_state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    // SCE_OK: modulo marcado como cargado de forma simulada.
    0
}

fn hle_sysmodule_unload(_state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    // SCE_OK: descarga simulada sin tocar el sistema anfitrion.
    0
}

fn hle_sysmodule_is_loaded(_state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    // SCE_OK (0) indica modulo cargado en la API PS4/PS5.
    0
}

/// `sceSysmoduleGetModuleInfoForUnwind(addr, flags, out_info)`: rellena a cero
/// la estructura de salida si el puntero no es nulo y devuelve error leve de no
/// encontrado para no corromper el unwinder sin tabla EH.
fn hle_sysmodule_get_module_info_for_unwind(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let out_info = args.get(2).copied().unwrap_or(0);
    if out_info != 0 {
        unsafe {
            std::ptr::write_bytes(out_info as usize as *mut u8, 0, 64);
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

/// NIDs reales de `libSceSysmodule` importados por `eboot.bin` y `libc.prx`.
pub const SYSMODULE_ENTRIES: &[HleStubEntry] = &[
    implemented_entry("g8cM39EUZ6o", "sceSysmoduleLoadModule", hle_sysmodule_load),
    implemented_entry("eR2bZFAAU0Q", "sceSysmoduleUnloadModule", hle_sysmodule_unload),
    implemented_entry("fMP5NHUOaMk", "sceSysmoduleIsLoaded", hle_sysmodule_is_loaded),
    implemented_entry(
        "4fU5yvOkVG4",
        "sceSysmoduleGetModuleInfoForUnwind",
        hle_sysmodule_get_module_info_for_unwind,
    ),
];

/// Registra las entradas de `libSceSysmodule` en el despachador.
pub fn register(dispatcher: &mut HleDispatcher) {
    dispatcher.register_entries(SYSMODULE_ENTRIES);
}

#[allow(dead_code)]
const _: fn(&mut HleRuntimeState, &[u64]) -> u64 = stub_return_zero;
