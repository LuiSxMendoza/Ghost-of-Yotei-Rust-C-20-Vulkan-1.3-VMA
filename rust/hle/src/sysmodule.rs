//! Stubs HLE para `libSceSysmodule` (2 NIDs importados en `eboot.bin`).
//!
//! En PS5 el arranque carga modulos del sistema via `sceSysmoduleLoadModule` /
//! `sceSysmoduleUnloadModule`. En Fase 4 se registran como stubs seguros
//! (`SCE_OK = 0`) para que el diagnostico LLE de `libc.prx` y la sonda de
//! arranque de `eboot.bin` tengan cobertura HLE real sin efectos laterales.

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

/// Los 2 NIDs reales de `libSceSysmodule` importados por `eboot.bin` y `libc.prx`.
pub const SYSMODULE_ENTRIES: &[HleStubEntry] = &[
    implemented_entry("g8cM39EUZ6o", "sceSysmoduleLoadModule", hle_sysmodule_load),
    implemented_entry("eR2bZFAAU0Q", "sceSysmoduleUnloadModule", hle_sysmodule_unload),
];

/// Registra las entradas de `libSceSysmodule` en el despachador.
pub fn register(dispatcher: &mut HleDispatcher) {
    dispatcher.register_entries(SYSMODULE_ENTRIES);
}

// Referencia viva al stub generico para evitar warnings si se amplia la tabla.
#[allow(dead_code)]
const _: fn(&mut HleRuntimeState, &[u64]) -> u64 = stub_return_zero;
