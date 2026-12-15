//! Stubs HLE para `libSceAgc` (71 NIDs importados en `eboot.bin`).
//!
//! En PS5, `libSceAgc` es la interfaz de alto nivel sobre la GPU RDNA2
//! (contextos, recursos, estado grafico y command buffers). En Fase 2 se
//! registran los 71 NIDs reales importados por `eboot.bin` con retorno seguro
//! `0` (`SCE_OK`) mientras sus hashes SHA-1 y contratos se expanden en Fase 3.

use crate::dispatcher::{HleDispatcher, HleStubEntry, stub_return_zero};

const MODULE: &str = "libSceAgc";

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
    stub_entry("2JtWUUiYBXs"),
    stub_entry("23LRUSvYu1M"),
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
    stub_entry("f3dg2CSgRKY"),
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
