//! `yotei-ffi`: puente FFI plano (`extern "C"`) entre el runtime Rust y C++20.
//!
//! Propiedad estricta de memoria:
//! - Rust asigna y destruye TODO lo que cruza la frontera FFI.
//! - `YoteiSpirvBlob.words` pertenece a Rust: se libera exclusivamente con
//!   [`yotei_free_spirv_blob`] (nunca con `free`/`delete` desde C++).
//! - `YoteiRuntime` es un handle opaco: solo se usa con las funciones expuestas
//!   y se libera con [`yotei_runtime_destroy`].
//! - Todas las entradas `*const c_char` deben ser UTF-8 validas y terminadas
//!   en NUL; si no, se devuelve `YoteiStatus::InvalidArg`.

use std::ffi::{c_char, CStr};
use std::path::Path;
use std::ptr;

use yotei_hle::HleContext;
use yotei_loader::{probe_game_root, GameRootSummary};
use yotei_shader_lifter::lift_rdna2_to_spirv;

/// Codigo de estado plano devuelto por la API FFI.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum YoteiStatus {
    /// Operacion completada.
    Ok = 0,
    /// Argumento invalido (puntero nulo, UTF-8 invalido, etc.).
    InvalidArg = 1,
    /// Recurso no encontrado (p. ej. ruta del juego inexistente).
    NotFound = 2,
    /// Fallo al traducir shader RDNA2 -> SPIR-V.
    LiftFailed = 3,
}

/// Configuracion inicial del runtime.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct YoteiConfig {
    /// Ruta raiz de datos del juego en UTF-8 terminada en NUL.
    pub game_root_utf8: *const c_char,
    /// Presupuesto de VRAM en MiB (0 = usar el presupuesto detectado por Vulkan/VMA).
    pub vram_budget_mb: u64,
    /// Habilita compilacion asincrona de shaders en segundo plano.
    pub enable_async_shader_compile: bool,
}

/// Bloque de palabras SPIR-V propiedad de Rust.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct YoteiSpirvBlob {
    /// Puntero a las palabras SPIR-V (asignado por Rust).
    pub words: *mut u32,
    /// Numero de palabras validas.
    pub word_count: usize,
    /// Capacidad reservada (siempre `>= word_count`).
    pub word_capacity: usize,
}

/// Resultado del sondeo de solo lectura de la carpeta de datos del juego.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct YoteiProbeResult {
    /// La raiz existe y es un directorio legible.
    pub root_exists: bool,
    /// Se encontro `eboot.bin`.
    pub eboot_found: bool,
    /// Tamano de `eboot.bin` en bytes (0 si no se encontro).
    pub eboot_size_bytes: u64,
    /// Numero de modulos `.prx` / `.sprx` encontrados.
    pub prx_count: u32,
}

/// Handle opaco del runtime Rust.
pub struct YoteiRuntime {
    game_root: Option<String>,
    #[allow(dead_code)] vram_budget_mb: u64,
    #[allow(dead_code)] enable_async_shader_compile: bool,
    #[allow(dead_code)] hle: HleContext,
    probe: Option<GameRootSummary>,
    step_count: u64,
}

impl YoteiRuntime {
    fn probe_summary(&mut self) -> Option<&GameRootSummary> {
        let root = self.game_root.as_deref()?;
        if self.probe.is_none() {
            match probe_game_root(Path::new(root)) {
                Ok(summary) => self.probe = Some(summary),
                Err(_) => return None,
            }
        }
        self.probe.as_ref()
    }
}

/// Convierte un `*const c_char` UTF-8 terminado en NUL a `String`.
///
/// # Safety
/// `ptr` debe ser nulo o apuntar a una cadena C valida.
unsafe fn cstr_to_string(ptr: *const c_char) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    CStr::from_ptr(ptr).to_str().ok().map(|s| s.to_owned())
}

/// Crea un runtime con la configuracion dada. Devuelve `NULL` si `config` es
/// nulo, la ruta no es UTF-8 valida o falta la ruta.
///
/// # Safety
/// `config` debe ser un puntero valido a `YoteiConfig` o nulo.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_create(config: *const YoteiConfig) -> *mut YoteiRuntime {
    if config.is_null() {
        return ptr::null_mut();
    }
    let cfg = *config;
    let Some(game_root) = cstr_to_string(cfg.game_root_utf8) else {
        return ptr::null_mut();
    };
    if game_root.is_empty() {
        return ptr::null_mut();
    }

    let mut hle = HleContext::new();
    hle.register_default_modules();

    let runtime = Box::new(YoteiRuntime {
        game_root: Some(game_root),
        vram_budget_mb: cfg.vram_budget_mb,
        enable_async_shader_compile: cfg.enable_async_shader_compile,
        hle,
        probe: None,
        step_count: 0,
    });
    Box::into_raw(runtime)
}

/// Destruye un runtime creado por [`yotei_runtime_create`]. Acepta `NULL`.
///
/// # Safety
/// `runtime` debe ser un puntero devuelto por `yotei_runtime_create` y no
/// haberse liberado antes.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_destroy(runtime: *mut YoteiRuntime) {
    if !runtime.is_null() {
        drop(Box::from_raw(runtime));
    }
}

/// Sondea la carpeta de datos del juego en modo solo lectura y rellena
/// `out_result`.
///
/// # Safety
/// `runtime` debe ser un handle valido y `out_result` un puntero escribible.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_probe_data(
    runtime: *mut YoteiRuntime,
    out_result: *mut YoteiProbeResult,
) -> YoteiStatus {
    if runtime.is_null() || out_result.is_null() {
        return YoteiStatus::InvalidArg;
    }
    let runtime = &mut *runtime;
    let result = match runtime.probe_summary() {
        Some(summary) => YoteiProbeResult {
            root_exists: summary.root_exists,
            eboot_found: summary.eboot.is_some(),
            eboot_size_bytes: summary.eboot_size_bytes,
            prx_count: summary.prx_count,
        },
        None => YoteiProbeResult::default(),
    };
    *out_result = result;
    if result.root_exists {
        YoteiStatus::Ok
    } else {
        YoteiStatus::NotFound
    }
}

/// Avanza un paso del bucle del runtime (stub de Fase 0).
///
/// # Safety
/// `runtime` debe ser un handle valido.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_step(runtime: *mut YoteiRuntime) -> YoteiStatus {
    if runtime.is_null() {
        return YoteiStatus::InvalidArg;
    }
    let runtime = &mut *runtime;
    runtime.step_count = runtime.step_count.wrapping_add(1);
    // Fase 0: despacho HLE de ejemplo (stub) para ejercitar el contexto libSce*.
    let _ = runtime.hle.dispatch("libSceAgc", 0, &[]);
    YoteiStatus::Ok
}

/// Traduce bytes de ISA RDNA2 a un blob SPIR-V propiedad de Rust.
///
/// `isa_bytes` puede ser nulo solo si `isa_len == 0` (se devuelve `InvalidArg`).
/// Si la traduccion falla se devuelve `LiftFailed` y `*out_blob` se rellena con
/// un blob vacio seguro de liberar.
///
/// # Safety
/// `isa_bytes` debe apuntar a `isa_len` bytes legibles; `out_blob` debe ser
/// escribible.
#[no_mangle]
pub unsafe extern "C" fn yotei_lift_shader(
    isa_bytes: *const u8,
    isa_len: usize,
    out_blob: *mut YoteiSpirvBlob,
) -> YoteiStatus {
    if out_blob.is_null() {
        return YoteiStatus::InvalidArg;
    }
    let out = &mut *out_blob;
    out.words = ptr::null_mut();
    out.word_count = 0;
    out.word_capacity = 0;

    if isa_bytes.is_null() || isa_len == 0 {
        return YoteiStatus::InvalidArg;
    }

    let input = std::slice::from_raw_parts(isa_bytes, isa_len);
    match lift_rdna2_to_spirv(input) {
        Ok(words) => {
            let mut words = words;
            let word_count = words.len();
            let word_capacity = words.capacity();
            let ptr = words.as_mut_ptr();
            std::mem::forget(words);
            out.words = ptr;
            out.word_count = word_count;
            out.word_capacity = word_capacity;
            YoteiStatus::Ok
        }
        Err(_) => YoteiStatus::LiftFailed,
    }
}

/// Libera un blob SPIR-V creado por [`yotei_lift_shader`]. Acepta blobs vacios
/// o nulos. Tras la llamada el blob queda a cero.
///
/// # Safety
/// `blob` debe ser un puntero a un `YoteiSpirvBlob` devuelto por
/// `yotei_lift_shader` y no liberado previamente.
#[no_mangle]
pub unsafe extern "C" fn yotei_free_spirv_blob(blob: *mut YoteiSpirvBlob) {
    if blob.is_null() {
        return;
    }
    let blob = &mut *blob;
    if !blob.words.is_null() && blob.word_capacity > 0 {
        // Reconstruye el Vec con la capacidad original para liberar exactamente
        // el buffer asignado por Rust.
        let _ = Vec::from_raw_parts(blob.words, blob.word_count, blob.word_capacity);
    }
    blob.words = ptr::null_mut();
    blob.word_count = 0;
    blob.word_capacity = 0;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lift_y_free_roundtrip() {
        let mut blob = YoteiSpirvBlob {
            words: ptr::null_mut(),
            word_count: 0,
            word_capacity: 0,
        };
        let isa = [0x00u8, 0x00, 0x81, 0xBF];
        let status = unsafe { yotei_lift_shader(isa.as_ptr(), isa.len(), &mut blob) };
        assert_eq!(status, YoteiStatus::Ok);
        assert_eq!(blob.word_count, 5);
        let words = unsafe { std::slice::from_raw_parts(blob.words, blob.word_count) };
        assert_eq!(words[0], 0x0723_0203);
        assert_eq!(words[1], 0x0001_0600);
        unsafe { yotei_free_spirv_blob(&mut blob) };
        assert!(blob.words.is_null());
        assert_eq!(blob.word_count, 0);
    }

    #[test]
    fn lift_rejects_empty_and_null() {
        let mut blob = YoteiSpirvBlob {
            words: ptr::null_mut(),
            word_count: 0,
            word_capacity: 0,
        };
        let isa = [0x00u8, 0x00, 0x81, 0xBF];
        let s1 = unsafe { yotei_lift_shader(isa.as_ptr(), 0, &mut blob) };
        assert_eq!(s1, YoteiStatus::InvalidArg);
        let s2 = unsafe { yotei_lift_shader(ptr::null(), 4, &mut blob) };
        assert_eq!(s2, YoteiStatus::InvalidArg);
    }

    #[test]
    fn runtime_create_probe_step_destroy() {
        let root = std::ffi::CString::new("Z:/ruta/inexistente/yotei").unwrap();
        let cfg = YoteiConfig {
            game_root_utf8: root.as_ptr(),
            vram_budget_mb: 0,
            enable_async_shader_compile: false,
        };
        let rt = unsafe { yotei_runtime_create(&cfg) };
        assert!(!rt.is_null());
        let mut probe = YoteiProbeResult::default();
        let st = unsafe { yotei_runtime_probe_data(rt, &mut probe) };
        assert_eq!(st, YoteiStatus::NotFound);
        assert!(!probe.root_exists);
        assert_eq!(unsafe { yotei_runtime_step(rt) }, YoteiStatus::Ok);
        unsafe { yotei_runtime_destroy(rt) };
    }
}
