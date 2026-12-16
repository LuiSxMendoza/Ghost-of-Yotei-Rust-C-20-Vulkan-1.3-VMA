//! Stubs HLE para `libSceSysmodule` (NIDs importados por `eboot.bin` y `libc.prx`).
//!
//! En PS5 el arranque carga modulos del sistema via `sceSysmoduleLoadModule` /
//! `sceSysmoduleUnloadModule` y consulta tablas de unwinding via
//! `sceSysmoduleGetModuleInfoForUnwind` (`4fU5yvOkVG4`, importado por `libc.prx`).

use crate::dispatcher::{HleDispatcher, HleRuntimeState, HleStubEntry, stub_return_zero};

const MODULE: &str = "libSceSysmodule";

/// Codigo de error PS4/PS5 `SCE_SYSMODULE_ERROR_UNLOADED` (0x805A1000).
pub const SCE_SYSMODULE_ERROR_UNLOADED: u64 = 0x805A_1000;

/// `sceSysmoduleLoadModule(id)`: registra el ID en la tabla real `loaded_sysmodules` y retorna `SCE_OK`.
fn hle_sysmodule_load(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let module_id = args.first().copied().unwrap_or(0) as u32;
    state.loaded_sysmodules.insert(module_id);
    0
}

/// `sceSysmoduleUnloadModule(id)`: elimina el ID de la tabla `loaded_sysmodules` y retorna `SCE_OK`.
fn hle_sysmodule_unload(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let module_id = args.first().copied().unwrap_or(0) as u32;
    state.loaded_sysmodules.remove(&module_id);
    0
}

/// `sceSysmoduleIsLoaded(id)`: devuelve `SCE_OK` (0) si el modulo fue cargado
/// previamente mediante `sceSysmoduleLoadModule`, o `SCE_SYSMODULE_ERROR_UNLOADED` si no.
fn hle_sysmodule_is_loaded(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let module_id = args.first().copied().unwrap_or(0) as u32;
    if state.loaded_sysmodules.contains(&module_id) {
        0
    } else {
        SCE_SYSMODULE_ERROR_UNLOADED
    }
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
