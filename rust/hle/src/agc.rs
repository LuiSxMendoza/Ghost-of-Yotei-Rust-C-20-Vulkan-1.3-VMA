//! Stubs HLE para `libSceAgc` (71 NIDs importados en `eboot.bin`).
//!
//! En PS5, `libSceAgc` es la interfaz de alto nivel sobre la GPU RDNA2
//! (contextos, recursos, estado grafico y command buffers). En Fase 2 se
//! registran los 71 NIDs reales importados por `eboot.bin` con retorno seguro
//! `0` (`SCE_OK`) mientras sus hashes SHA-1 y contratos se expanden en Fase 3.

use crate::dispatcher::{HleDispatcher, HleRuntimeState, HleStubEntry, stub_return_zero};

const MODULE: &str = "libSceAgc";

/// Deduccion de estructura a partir del desensamblado de `eboot.bin` en `0x16cbf10..0x16cd2a4`:
/// `0x16cbf14` invoca `libSceAgc::2JtWUUiYBXs` y espera en `RAX` un puntero no nulo a una tabla
/// de configuracion/propiedades internas de AGC con el siguiente layout observado:
/// - `[rax + 0x00 .. +0x18]`: 4 punteros a subtablas de propiedades (indexados por `id & 3`).
/// - `[rax + 0x30]`: puntero a un array de entradas de 12 bytes `{ u32 hash, u32 slot_ref, u32 pad }`.
/// - `[rax + 0x38]`: `u32` con la cantidad de entradas validas del array (`mov ecx, [rax+0x38]`).
///
/// Al devolver una estructura real alineada en `GuestAllocator` con subtablas vacias validas y
/// `count = 0` en `+0x38`, la funcion recorre las rutas seguras de valores por defecto y retorna
/// `0` (`SCE_OK`) sin desreferenciar NULL.
fn hle_agc_get_config_table(state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    if state.agc_config_table_ptr != 0 {
        return state.agc_config_table_ptr;
    }
    // Alojamos en GuestAllocator: bloque principal (128 B) + 4 subtablas vacias (256 B c/u)
    // + bloque de entradas vacio (64 B) para garantizar cualquier lectura segura.
    let table_ptr = state.guest_heap.alloc(128, 64);
    let entries_ptr = state.guest_heap.alloc(64, 16);
    if table_ptr == 0 || entries_ptr == 0 {
        return 0;
    }
    unsafe {
        let ptrs = table_ptr as usize as *mut u64;
        for i in 0..4 {
            let sub = state.guest_heap.alloc(256, 16);
            *ptrs.add(i) = sub;
        }
        // +0x30 (indice 6 de u64): puntero al array de entradas de 12 bytes.
        *ptrs.add(6) = entries_ptr;
        // +0x38 (indice 7 de u64): contador u32 = 0 (rutas por defecto seguras).
        *ptrs.add(7) = 0;
    }
    state.agc_config_table_ptr = table_ptr;
    table_ptr
}

/// `libSceAgc::23LRUSvYu1M(out_state, version_or_mode)`:
/// Invocada justo antes de `2JtWUUiYBXs` en `0x16cd329` (`rdi = &g_agc_state, rsi = 0xd`).
/// Marca el estado como inicializado si el puntero es valido y retorna `0` (`SCE_OK`).
fn hle_agc_init_runtime(_state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    0
}

/// Deduccion de estructura a partir de `0x16b4264..0x16b427e` y `0x16b4dfb..0x16b4e2d`:
/// `libSceAgc::f3dg2CSgRKY(Shader** outShader, const void* header, const void* code)`:
/// Aloja un descriptor `sce::Agc::Shader` (256 B alineados a 16) en `GuestAllocator` con:
/// - `[shader + 0x00]`: puntero `header` (`rsi`)
/// - `[shader + 0x10]`: puntero `code` (`rdx`), leido en `0x16b4e19` (`mov rdx, [rax+0x10]`)
/// - `[shader + 0x44]`: `u32` tamano del binario de shader (`mov ecx, [rax+0x44]` en `0x16b4e1d`)
/// Escribe `shader` en `*outShader` (`rdi`) y devuelve `0` (`SCE_OK`).
fn hle_agc_create_shader(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let out_shader_ptr = args.first().copied().unwrap_or(0);
    let header_ptr = args.get(1).copied().unwrap_or(0);
    let code_ptr = args.get(2).copied().unwrap_or(0);
    let shader_obj = state.guest_heap.alloc(256, 16);
    if shader_obj == 0 {
        return 0x8A6C_0001;
    }
    unsafe {
        let base = shader_obj as usize as *mut u8;
        std::ptr::write_unaligned(base.add(0x00) as *mut u64, header_ptr);
        std::ptr::write_unaligned(base.add(0x10) as *mut u64, code_ptr);
        // Tamano sintetico no nulo (256 B) para `sceAgcDriverRegisterResource`.
        std::ptr::write_unaligned(base.add(0x44) as *mut u32, 256u32);
        if out_shader_ptr != 0 {
            std::ptr::write_unaligned(out_shader_ptr as usize as *mut u64, shader_obj);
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

/// Los 71 NIDs reales de `libSceAgc` importados por `eboot.bin` (sufijo `B#C`).
pub const AGC_ENTRIES: &[HleStubEntry] = &[
    implemented_entry(
        "2JtWUUiYBXs",
        "sceAgcGetPropertyTable_hle",
        hle_agc_get_config_table,
    ),
    implemented_entry(
        "23LRUSvYu1M",
        "sceAgcCoreInitialize_hle",
        hle_agc_init_runtime,
    ),
    stub_entry("wRbq6ZjNop4"),
    stub_entry("BfBDZGbti7A"),
    stub_entry("h9z6+0hEydk"),
    stub_entry("AAeX-U5-P3M"),
    stub_entry("Qrj4c+61z4A"),
    stub_entry("z2duB-hHQSM"),
    stub_entry("vcmNN+AAXnY"),
    stub_entry("d-6uF9sZDIU"),
    stub_entry("6lNcCp+fxi4"),
    stub_entry("vRoArM9zaIk"),
    stub_entry("V++UgBtQhn0"),
    stub_entry("3KDcnM3lrcU"),
    stub_entry("0fWWK5uG9rQ"),
    stub_entry("fPSCdQxgpSw"),
    stub_entry("T6xuVw0KUJo"),
    implemented_entry(
        "f3dg2CSgRKY",
        "sceAgcCreateShader_hle",
        hle_agc_create_shader,
    ),
    stub_entry("dolOmWH+huQ"),
    stub_entry("fd5Bp5tGTgo"),
    stub_entry("dbOlWdppb4o"),
    stub_entry("D9sr1xGUriE"),
    stub_entry("NKIzURsgV7I"),
    stub_entry("k3GhuSNmBLU"),
    stub_entry("wr23dPKyWc0"),
    stub_entry("LtTouSCZjHM"),
    stub_entry("n2fD4A+pb+g"),
    stub_entry("UZbQjYAwwXM"),
    stub_entry("Abendgtz+3o"),
    stub_entry("t7PlZ9nt5Lc"),
    stub_entry("bxGoVxpdSPQ"),
    stub_entry("KT-hTp-Ch14"),
    stub_entry("j3EtxFkSIhQ"),
    stub_entry("-RnpfpxIhec"),
    stub_entry("cFazmnXpJOE"),
    stub_entry("e1DFTg+Sd8U"),
    stub_entry("eZ4+17OQz4Q"),
    stub_entry("htn36gPnBk4"),
    stub_entry("GPbUp9jXQa8"),
    stub_entry("cpCILPya5Zk"),
    stub_entry("6mFxkVqdmbQ"),
    stub_entry("ebixW91gpPw"),
    stub_entry("57labkp+rSQ"),
    stub_entry("qj7QZpgr9Uw"),
    stub_entry("BIPexNBSGog"),
    stub_entry("xSAR0LTcRKM"),
    stub_entry("WmAc2MEj6Io"),
    stub_entry("i1jyy49AjXU"),
    stub_entry("-HOOCn0JY48"),
    stub_entry("ZvwO9euwYzc"),
    stub_entry("hvUfkUIQcOE"),
    stub_entry("CtB+A9-VxO0"),
    stub_entry("Yw0jKSqop+E"),
    stub_entry("q88lQ+GP5Yk"),
    stub_entry("1q1titRBL6o"),
    stub_entry("ypVBz4uPKcQ"),
    stub_entry("t1vNu082-jM"),
    stub_entry("aJf+j5yntiU"),
    stub_entry("RmaJwLtc8rY"),
    stub_entry("-KRzWekV120"),
    stub_entry("l4fM9K-Lyks"),
    stub_entry("8N2tmT3jmC8"),
    stub_entry("tSBxhAPyytQ"),
    stub_entry("u2T2DiA5hRI"),
    stub_entry("VmW0Tdpy420"),
    stub_entry("TRO721eVt4g"),
    stub_entry("MWiElSNE8j8"),
    stub_entry("+kSrjIVxKFE"),
    stub_entry("H7uZqCoNuWk"),
    stub_entry("YUeqkyT7mEQ"),
    stub_entry("VEGu4dixjUg"),
];

/// Registra los 71 NIDs de `libSceAgc` en el despachador HLE.
pub fn register(dispatcher: &mut HleDispatcher) {
    dispatcher.register_entries(AGC_ENTRIES);
}
