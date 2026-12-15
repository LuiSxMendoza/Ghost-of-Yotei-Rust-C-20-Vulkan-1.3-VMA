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
use std::sync::OnceLock;

use yotei_hle::dispatcher::HleDispatcher;
use yotei_hle::HleContext;
use yotei_loader::memory_map::{
    diagnose_lle_module_path, map_and_relocate_image_path, LleModuleDiagnostic, MappedImage,
};
use yotei_loader::{analyze_image_path, probe_game_root, GameRootSummary, ImageSummaryFlat};
use yotei_shader_lifter::rdna2_asm::{
    sample_compute_rdna2, sample_triangle_fragment_rdna2, sample_triangle_vertex_rdna2,
};
use yotei_shader_lifter::{lift_rdna2_stage, lift_rdna2_to_spirv, ShaderStage, LIFTER_ABI_HASH};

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

/// Etapa de shader soportada por el traductor RDNA2 -> SPIR-V 1.6.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum YoteiShaderStage {
    Vertex = 0,
    Fragment = 1,
    Compute = 2,
}

impl From<YoteiShaderStage> for ShaderStage {
    fn from(s: YoteiShaderStage) -> Self {
        match s {
            YoteiShaderStage::Vertex => ShaderStage::Vertex,
            YoteiShaderStage::Fragment => ShaderStage::Fragment,
            YoteiShaderStage::Compute => ShaderStage::Compute,
        }
    }
}

/// Estadisticas del lifting RDNA2 -> IR -> SPIR-V 1.6 para C++.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct YoteiLiftStats {
    pub total_instructions: u32,
    pub decoded_instructions: u32,
    pub unknown_opcodes: u32,
    pub export_count: u32,
    pub ir_ops: u32,
    pub uses_push_constants: bool,
    pub shader_key: u64,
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

/// Resumen plano de la imagen principal (`eboot.bin`) de Fase 1.
/// Frontera FFI gruesa: Rust parsea todo y entrega numeros ya calculados
/// a C++ en un unico struct POD, sin punteros complejos.
/// `YoteiImageSummary` se rellena con `yotei_runtime_inspect_eboot`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct YoteiImageSummary {
    /// `true` si `eboot.bin` venia envuelto en contenedor SELF.
    pub is_self: bool,
    /// Numero de entradas SELF (ej. 12 en eboot.bin).
    pub self_entry_count: u32,
    /// Numero de segmentos `PT_LOAD` mapeables.
    pub pt_load_count: u32,
    /// Tamano del rango virtual total (end - base, sin alinear).
    pub total_virtual_span_bytes: u64,
    /// Punto de entrada ELF (`e_entry`).
    pub entry_point: u64,
    /// Tamano TLS en memoria (`PT_TLS.memsz`, 0 si no hay).
    pub tls_memsz: u64,
    /// Numero de entradas `PT_DYNAMIC`.
    pub dynamic_entry_count: u32,
    /// Numero de modulos requeridos (`DT_NEEDED`).
    pub needed_module_count: u32,
    /// Numero de librerias importadas (`DT_SCE_IMPORT_LIB`).
    pub import_lib_count: u32,
    /// Simbolos indefinidos (imports reales del binario).
    pub undefined_symbol_count: u32,
    /// Entradas RELA (relocalizaciones de datos).
    pub rela_count: u32,
    /// Entradas JMPREL (tabla PLT de saltos a funciones importadas).
    pub jmprel_count: u32,
    /// Numero de entradas declaradas en `PT_SCE_PROC_PARAM` (`+0x0C`).
    pub proc_param_entry_count: u32,
    /// Version real de SDK de `PT_SCE_PROC_PARAM` (`+0x10`; 0 si no accesible).
    pub sdk_version: u32,
}

impl From<&ImageSummaryFlat> for YoteiImageSummary {
    fn from(f: &ImageSummaryFlat) -> Self {
        Self {
            is_self: f.is_self,
            self_entry_count: f.self_entry_count,
            pt_load_count: f.pt_load_count,
            total_virtual_span_bytes: f.total_virtual_span_bytes,
            entry_point: f.entry_point,
            tls_memsz: f.tls_memsz,
            dynamic_entry_count: f.dynamic_entry_count,
            needed_module_count: f.needed_module_count,
            import_lib_count: f.import_lib_count,
            undefined_symbol_count: f.undefined_symbol_count,
            rela_count: f.rela_count,
            jmprel_count: f.jmprel_count,
            proc_param_entry_count: f.proc_param_entry_count,
            sdk_version: f.sdk_version,
        }
    }
}

/// Segmento `PT_LOAD` mapeado en memoria virtual (diagnostico forense de Fase 4).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct YoteiLoadSegment {
    /// Indice del segmento en la tabla de program headers.
    pub index: u32,
    /// Permisos ELF (R=4, W=2, X=1).
    pub flags: u32,
    /// Direccion virtual del segmento dentro del ELF.
    pub vaddr: u64,
    /// Tamano en memoria (`p_memsz`).
    pub memsz: u64,
    /// Tamano presente en el archivo (`p_filesz`).
    pub filesz: u64,
}

/// Reporte plano (POD) del mapeo virtual y relocalizacion de `eboot.bin` en Fase 2.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct YoteiMapReport {
    /// Direccion base real reservada con `VirtualAlloc`.
    pub mapped_base: u64,
    /// Bytes totales reservados y comprometidos (alineados a 64 KiB).
    pub reserved_bytes: u64,
    /// Segmentos `PT_LOAD` copiados.
    pub pt_load_copied: u32,
    /// Relocalizaciones `R_X86_64_RELATIVE` (tipo 8) aplicadas.
    pub rela_relative_applied: u32,
    /// Relocalizaciones `R_X86_64_64` (tipo 1) aplicadas.
    pub rela_64_applied: u32,
    /// Relocalizaciones `R_X86_64_GLOB_DAT` (tipo 6) aplicadas.
    pub rela_glob_dat_applied: u32,
    /// Entradas `JMPREL` (`R_X86_64_JUMP_SLOT`) enlazadas al trampolin HLE.
    pub jmprel_bound: u32,
    /// Entradas `JMPREL` reconocidas directamente en las tablas HLE de Fase 2.
    pub jmprel_known_nids: u32,
    /// Total de NIDs registrados en el despachador HLE.
    pub hle_registered_nids: u32,
    /// Total de NIDs con handler especifico implementado en el despachador HLE.
    pub hle_implemented_nids: u32,
    /// Segmentos protegidos con `VirtualProtect`.
    pub protected_segments: u32,
}

/// Reporte plano (POD) de un slot `JMPREL` de `eboot.bin` para C++.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct YoteiJmprelSlot {
    /// Indice de slot (0..714 en `eboot.bin`).
    pub slot_index: u32,
    /// Direccion virtual relativa al ELF de la entrada GOT (`r_offset`).
    pub got_vaddr: u64,
    /// Direccion virtual absoluta de la GOT en memoria mapeada (`base + got_vaddr`).
    pub got_absolute: u64,
    /// Puntero estable (vida del `YoteiRuntime`) al nombre del modulo importado (UTF-8 NUL).
    pub module_utf8: *const c_char,
    /// Puntero estable al NID normalizado (11 chars base64, UTF-8 NUL).
    pub nid_utf8: *const c_char,
    /// Puntero estable al simbolo/NID completo (ej. `bzQExy189ZI#2#x`, UTF-8 NUL).
    pub symbol_utf8: *const c_char,
    /// `true` si `(modulo, nid)` existe en la tabla HLE.
    pub known_in_hle: bool,
    /// `true` si `(modulo, nid)` tiene handler HLE especifico.
    pub implemented_in_hle: bool,
}

/// Diagnostico LLE plano (POD) de un modulo PS5 (`libc.prx`, `eboot.bin`, ...).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct YoteiLleDiagnostic {
    pub is_self: bool,
    pub pt_load_count: u32,
    pub entry_point: u64,
    pub tls_filesz: u64,
    pub tls_memsz: u64,
    pub tls_align: u64,
    pub rela_count: u32,
    pub rela_relative: u32,
    pub rela_64: u32,
    pub rela_glob_dat: u32,
    pub rela_tls_dtpmod: u32,
    pub rela_other: u32,
    pub jmprel_count: u32,
    pub defined_symbols: u32,
    pub undefined_symbols: u32,
    pub import_libs: u32,
    pub export_libs: u32,
    pub imports_known_nids: u32,
    pub imports_implemented_nids: u32,
    pub imports_missing_nids: u32,
}

impl From<LleModuleDiagnostic> for YoteiLleDiagnostic {
    fn from(d: LleModuleDiagnostic) -> Self {
        Self {
            is_self: d.is_self,
            pt_load_count: d.pt_load_count,
            entry_point: d.entry_point,
            tls_filesz: d.tls_filesz,
            tls_memsz: d.tls_memsz,
            tls_align: d.tls_align,
            rela_count: d.rela_count,
            rela_relative: d.rela_relative,
            rela_64: d.rela_64,
            rela_glob_dat: d.rela_glob_dat,
            rela_tls_dtpmod: d.rela_tls_dtpmod,
            rela_other: d.rela_other,
            jmprel_count: d.jmprel_count,
            defined_symbols: d.defined_symbols,
            undefined_symbols: d.undefined_symbols,
            import_libs: d.import_libs,
            export_libs: d.export_libs,
            imports_known_nids: d.imports_known_nids,
            imports_implemented_nids: d.imports_implemented_nids,
            imports_missing_nids: d.imports_missing_nids,
        }
    }
}

/// Entrada detallada de la traza HLE por slot `JMPREL` para C++.
/// Las cadenas viven en buffers fijos NUL-terminados propiedad de esta struct.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct YoteiSlotTraceEntry {
    pub slot_index: u32,
    pub used_fallback: bool,
    pub rdi: u64,
    pub rsi: u64,
    pub rdx: u64,
    pub rcx: u64,
    pub r8: u64,
    pub r9: u64,
    pub value: u64,
    pub module_utf8: [c_char; 32],
    pub nid_utf8: [c_char; 32],
    pub symbol_utf8: [c_char; 64],
}

fn copy_str_to_c_buf(dst: &mut [c_char], s: &str) {
    let bytes = s.as_bytes();
    let max = dst.len().saturating_sub(1);
    let n = bytes.len().min(max);
    for (i, &b) in bytes[..n].iter().enumerate() {
        dst[i] = b as c_char;
    }
}

/// Reporte de la sonda de arranque controlada (`--boot-probe`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct YoteiBootProbeReport {
    pub entry_point_absolute: u64,
    pub tls_init_bytes: u32,
    pub tls_memsz: u64,
    pub tls_align: u64,
    pub jmprel_slots_live: u32,
    pub hle_dispatches: u64,
    pub slot_trace_entries: u32,
    pub hle_call_limit_reached: bool,
}

/// Handle opaco del runtime Rust.
pub struct YoteiRuntime {
    game_root: Option<String>,
    #[allow(dead_code)] vram_budget_mb: u64,
    #[allow(dead_code)] enable_async_shader_compile: bool,
    #[allow(dead_code)] hle: HleContext,
    dispatcher: HleDispatcher,
    probe: Option<GameRootSummary>,
    mapped_image: Option<MappedImage>,
    /// Cadenas C estables para los punteros de `YoteiJmprelSlot` (misma longitud/orden que `jmprel_slots`).
    jmprel_slot_strings: Vec<(std::ffi::CString, std::ffi::CString, std::ffi::CString)>,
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
    let dispatcher = HleDispatcher::with_default_tables();

    let runtime = Box::new(YoteiRuntime {
        game_root: Some(game_root),
        vram_budget_mb: cfg.vram_budget_mb,
        enable_async_shader_compile: cfg.enable_async_shader_compile,
        hle,
        dispatcher,
        probe: None,
        mapped_image: None,
        jmprel_slot_strings: Vec::new(),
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

/// Fase 1: inspecciona `eboot.bin` en solo lectura (SELF + ELF64 + SCE
/// dinamico) y rellena `out_summary` con numeros ya calculados para C++.
/// Localiza el `eboot.bin` con el mismo sondeo que `probe_data` y, si
/// existe, lo parsea completo en memoria sin escribir nada en el juego.
/// Devuelve `Ok` si el resumen se relleno; `NotFound` si no hay eboot;
/// `InvalidArg` si algun puntero es nulo.
///
/// # Safety
/// `runtime` debe ser un handle valido y `out_summary` un puntero escribible.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_inspect_eboot(
    runtime: *mut YoteiRuntime,
    out_summary: *mut YoteiImageSummary,
) -> YoteiStatus {
    if runtime.is_null() || out_summary.is_null() {
        return YoteiStatus::InvalidArg;
    }
    let runtime = &mut *runtime;
    let summary = match runtime.probe_summary() {
        Some(s) => s.clone(),
        None => {
            *out_summary = YoteiImageSummary::default();
            return YoteiStatus::NotFound;
        }
    };
    let Some(eboot) = summary.eboot else {
        *out_summary = YoteiImageSummary::default();
        return YoteiStatus::NotFound;
    };
    match analyze_image_path(&eboot.path) {
        Ok(analysis) => {
            let flat = ImageSummaryFlat::from_analysis(&analysis);
            *out_summary = YoteiImageSummary::from(&flat);
            // Fase 1: sincronizar el registro HLE con las librerias reales
            // importadas detectadas por el loader (no solo la lista Fase 0).
            let names: Vec<String> = analysis.dynamic.import_libs.iter().map(|l| l.name.clone()).collect();
            let refs: Vec<&str> = names.iter().map(String::as_str).collect();
            runtime.hle.sync_with_loader_modules(&refs);
            YoteiStatus::Ok
        }
        Err(_) => {
            *out_summary = YoteiImageSummary::default();
            YoteiStatus::NotFound
        }
    }
}

/// Fase 2: mapea `eboot.bin` en memoria virtual Windows (`VirtualAlloc`),
/// copia los `PT_LOAD` desde el SELF, aplica `RELA` y `JMPREL` enlazando los
/// NIDs al despachador HLE y protege cada segmento con `VirtualProtect`.
/// Nunca ejecuta `e_entry`. La memoria se conserva viva en `YoteiRuntime` y se
/// libera con `VirtualFree(..., MEM_RELEASE)` al llamar a `yotei_runtime_destroy`.
///
/// # Safety
/// `runtime` debe ser un handle valido y `out_report` un puntero escribible.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_map_and_relocate_eboot(
    runtime: *mut YoteiRuntime,
    out_report: *mut YoteiMapReport,
) -> YoteiStatus {
    if runtime.is_null() || out_report.is_null() {
        return YoteiStatus::InvalidArg;
    }
    let runtime = &mut *runtime;
    let summary = match runtime.probe_summary() {
        Some(s) => s.clone(),
        None => {
            *out_report = YoteiMapReport::default();
            return YoteiStatus::NotFound;
        }
    };
    let Some(eboot) = summary.eboot else {
        *out_report = YoteiMapReport::default();
        return YoteiStatus::NotFound;
    };

    let dispatcher = &runtime.dispatcher;
    match map_and_relocate_image_path(&eboot.path, |module, nid| {
        dispatcher.lookup(module, nid).is_some()
    }) {
        Ok(mapped) => {
            let stats = mapped.stats;
            *out_report = YoteiMapReport {
                mapped_base: stats.mapped_base,
                reserved_bytes: stats.reserved_bytes,
                pt_load_copied: stats.pt_load_copied,
                rela_relative_applied: stats.rela_relative_applied,
                rela_64_applied: stats.rela_64_applied,
                rela_glob_dat_applied: stats.rela_glob_dat_applied,
                jmprel_bound: stats.jmprel_bound,
                jmprel_known_nids: stats.jmprel_known_nids,
                hle_registered_nids: runtime.dispatcher.registered_nid_count() as u32,
                hle_implemented_nids: runtime.dispatcher.implemented_nid_count() as u32,
                protected_segments: stats.protected_segments,
            };
            runtime.mapped_image = Some(mapped);
            // Fase 4: exponer tabla de slots JMPREL + TLS al puente C++ (thunks vivos).
            runtime.jmprel_slot_strings.clear();
            if let Some(img) = runtime.mapped_image.as_ref() {
                for slot in img.jmprel_slots() {
                    let c = |s: &str| std::ffi::CString::new(s).unwrap_or_default();
                    runtime.jmprel_slot_strings.push((
                        c(&slot.module),
                        c(&slot.nid),
                        c(&slot.symbol),
                    ));
                }
            }
            YoteiStatus::Ok
        }
        Err(_) => {
            *out_report = YoteiMapReport::default();
            YoteiStatus::NotFound
        }
    }
}

/// Fase 4: numero de slots `JMPREL` registrados tras mapear `eboot.bin`.
///
/// # Safety
/// `runtime` debe ser un handle valido y `out_count` un puntero escribible.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_jmprel_slot_count(
    runtime: *mut YoteiRuntime,
    out_count: *mut u32,
) -> YoteiStatus {
    if runtime.is_null() || out_count.is_null() {
        return YoteiStatus::InvalidArg;
    }
    let runtime = &mut *runtime;
    let Some(img) = runtime.mapped_image.as_ref() else {
        *out_count = 0;
        return YoteiStatus::NotFound;
    };
    *out_count = img.jmprel_slots().len() as u32;
    YoteiStatus::Ok
}

/// Fase 4: devuelve los metadatos de un slot `JMPREL` (indice, GOT, modulo, NID, simbolo).
///
/// # Safety
/// `runtime` debe ser un handle valido y `out_slot` un puntero escribible.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_jmprel_slot(
    runtime: *mut YoteiRuntime,
    slot_index: u32,
    out_slot: *mut YoteiJmprelSlot,
) -> YoteiStatus {
    if runtime.is_null() || out_slot.is_null() {
        return YoteiStatus::InvalidArg;
    }
    let runtime = &mut *runtime;
    let Some(img) = runtime.mapped_image.as_ref() else {
        return YoteiStatus::NotFound;
    };
    let Some(slot) = img.jmprel_slots().get(slot_index as usize) else {
        return YoteiStatus::InvalidArg;
    };
    let Some(strings) = runtime.jmprel_slot_strings.get(slot_index as usize) else {
        return YoteiStatus::NotFound;
    };
    *out_slot = YoteiJmprelSlot {
        slot_index: slot.slot_index,
        got_vaddr: slot.got_vaddr,
        got_absolute: img.base_addr().wrapping_add(slot.got_vaddr),
        module_utf8: strings.0.as_ptr(),
        nid_utf8: strings.1.as_ptr(),
        symbol_utf8: strings.2.as_ptr(),
        known_in_hle: runtime.dispatcher.is_known_nid(&slot.module, &slot.nid),
        implemented_in_hle: runtime.dispatcher.is_implemented_nid(&slot.module, &slot.nid),
    };
    YoteiStatus::Ok
}

/// Fase 4: parchea en vivo la GOT del slot `JMPREL` para apuntar a `trampoline_addr`
/// (thunk W^X emitido por `AbiTrampolinePool`). Devuelve el valor previo en `out_previous`
/// si no es nulo.
///
/// # Safety
/// `runtime` debe ser un handle valido; `out_previous` puede ser nulo o escribible.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_patch_jmprel_slot(
    runtime: *mut YoteiRuntime,
    slot_index: u32,
    trampoline_addr: u64,
    out_previous: *mut u64,
) -> YoteiStatus {
    if runtime.is_null() || trampoline_addr == 0 {
        return YoteiStatus::InvalidArg;
    }
    let runtime = &mut *runtime;
    let Some(img) = runtime.mapped_image.as_ref() else {
        return YoteiStatus::NotFound;
    };
    let Some(slot) = img.jmprel_slots().get(slot_index as usize) else {
        return YoteiStatus::InvalidArg;
    };
    let got = slot.got_vaddr;
    let previous = img.read_u64_at_vaddr(got).unwrap_or(0);
    if !img.write_u64_at_vaddr(got, trampoline_addr) {
        return YoteiStatus::InvalidArg;
    }
    if !out_previous.is_null() {
        *out_previous = previous;
    }
    YoteiStatus::Ok
}

/// Fase 4: lee la plantilla `PT_TLS` (`.tdata`) de `eboot.bin` mapeado.
/// El puntero devuelto pertenece al runtime y permanece valido hasta `destroy`.
///
/// # Safety
/// Todos los punteros de salida deben ser no nulos y escribibles.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_get_eboot_tls(
    runtime: *mut YoteiRuntime,
    out_init_ptr: *mut *const u8,
    out_init_len: *mut usize,
    out_memsz: *mut u64,
    out_align: *mut u64,
) -> YoteiStatus {
    if runtime.is_null()
        || out_init_ptr.is_null()
        || out_init_len.is_null()
        || out_memsz.is_null()
        || out_align.is_null()
    {
        return YoteiStatus::InvalidArg;
    }
    let runtime = &mut *runtime;
    let Some(img) = runtime.mapped_image.as_ref() else {
        return YoteiStatus::NotFound;
    };
    let data = img.tls_init_data();
    *out_init_ptr = if data.is_empty() {
        ptr::null()
    } else {
        data.as_ptr()
    };
    *out_init_len = data.len();
    *out_memsz = img.tls_memsz();
    *out_align = img.tls_align();
    YoteiStatus::Ok
}

/// Fase 4: devuelve la direccion virtual absoluta del punto de entrada mapeado
/// (`mapped_base + e_entry`) para la sonda `--boot-probe`.
///
/// # Safety
/// `runtime` debe ser un handle valido y `out_entry_abs` escribible.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_get_eboot_entry_abs(
    runtime: *mut YoteiRuntime,
    out_entry_abs: *mut u64,
) -> YoteiStatus {
    if runtime.is_null() || out_entry_abs.is_null() {
        return YoteiStatus::InvalidArg;
    }
    let runtime = &mut *runtime;
    let Some(img) = runtime.mapped_image.as_ref() else {
        return YoteiStatus::NotFound;
    };
    *out_entry_abs = img.entry_point_absolute();
    YoteiStatus::Ok
}

/// Fase 4: diagnostico LLE de un modulo relativo a la raiz del juego
/// (ej. `sce_module/libc.prx`) evaluado contra las tablas HLE del runtime.
///
/// # Safety
/// `module_rel_utf8` debe ser una cadena C UTF-8 valida y `out_diag` escribible.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_diagnose_module(
    runtime: *mut YoteiRuntime,
    module_rel_utf8: *const c_char,
    out_diag: *mut YoteiLleDiagnostic,
) -> YoteiStatus {
    if runtime.is_null() || out_diag.is_null() {
        return YoteiStatus::InvalidArg;
    }
    let Some(rel) = cstr_to_string(module_rel_utf8) else {
        return YoteiStatus::InvalidArg;
    };
    let runtime = &mut *runtime;
    let Some(root) = runtime.game_root.clone() else {
        return YoteiStatus::NotFound;
    };
    let path = Path::new(&root).join(&rel);
    let dispatcher = &runtime.dispatcher;
    match diagnose_lle_module_path(
        &path,
        |module, nid| dispatcher.is_known_nid(module, nid),
        |module, nid| dispatcher.is_implemented_nid(module, nid),
    ) {
        Ok(d) => {
            *out_diag = YoteiLleDiagnostic::from(d);
            YoteiStatus::Ok
        }
        Err(_) => {
            *out_diag = YoteiLleDiagnostic::default();
            YoteiStatus::NotFound
        }
    }
}

/// Fase 4: fija el limite de despachos HLE permitidos durante una sonda de
/// arranque (`0` = sin limite).
///
/// # Safety
/// `runtime` debe ser un handle valido.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_set_hle_call_limit(
    runtime: *mut YoteiRuntime,
    max_calls: u64,
) -> YoteiStatus {
    if runtime.is_null() {
        return YoteiStatus::InvalidArg;
    }
    let runtime = &mut *runtime;
    runtime.dispatcher.state.max_hle_calls = max_calls;
    runtime.dispatcher.state.hle_call_limit_reached = false;
    runtime.dispatcher.state.slot_trace.clear();
    runtime.dispatcher.state.slot_trace_detailed.clear();
    YoteiStatus::Ok
}

/// Fase 4: `true` si el ultimo despacho HLE fue bloqueado por alcanzar `max_hle_calls`.
///
/// # Safety
/// `runtime` debe ser un handle valido y `out_reached` escribible.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_hle_limit_reached(
    runtime: *mut YoteiRuntime,
    out_reached: *mut bool,
) -> YoteiStatus {
    if runtime.is_null() || out_reached.is_null() {
        return YoteiStatus::InvalidArg;
    }
    let runtime = &mut *runtime;
    *out_reached = runtime.dispatcher.state.hle_call_limit_reached;
    YoteiStatus::Ok
}

/// Fase 4: numero de entradas en la traza HLE detallada (en orden de llamada).
///
/// # Safety
/// `runtime` debe ser un handle valido y `out_count` escribible.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_slot_trace_count(
    runtime: *mut YoteiRuntime,
    out_count: *mut u32,
) -> YoteiStatus {
    if runtime.is_null() || out_count.is_null() {
        return YoteiStatus::InvalidArg;
    }
    let runtime = &mut *runtime;
    *out_count = runtime.dispatcher.state.slot_trace_detailed.len() as u32;
    YoteiStatus::Ok
}

/// Fase 4: copia una entrada de la traza HLE detallada por indice (0..count-1).
///
/// # Safety
/// `runtime` debe ser un handle valido y `out_entry` escribible.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_slot_trace_entry(
    runtime: *mut YoteiRuntime,
    index: u32,
    out_entry: *mut YoteiSlotTraceEntry,
) -> YoteiStatus {
    if runtime.is_null() || out_entry.is_null() {
        return YoteiStatus::InvalidArg;
    }
    let runtime = &mut *runtime;
    let Some(entry) = runtime.dispatcher.state.slot_trace_detailed.get(index as usize) else {
        return YoteiStatus::InvalidArg;
    };
    let mut out = YoteiSlotTraceEntry {
        slot_index: entry.slot_index,
        used_fallback: entry.used_fallback,
        rdi: entry.args6[0],
        rsi: entry.args6[1],
        rdx: entry.args6[2],
        rcx: entry.args6[3],
        r8: entry.args6[4],
        r9: entry.args6[5],
        value: entry.value,
        module_utf8: [0; 32],
        nid_utf8: [0; 32],
        symbol_utf8: [0; 64],
    };
    copy_str_to_c_buf(&mut out.module_utf8, &entry.module);
    copy_str_to_c_buf(&mut out.nid_utf8, &entry.nid);
    copy_str_to_c_buf(&mut out.symbol_utf8, &entry.symbol_name);
    *out_entry = out;
    YoteiStatus::Ok
}

/// Fase 4: lee bytes de la imagen `eboot.bin` mapeada en memoria virtual
/// (`vaddr` relativo al ELF, `0x10` = DT_INIT, `0x70` = e_entry).
///
/// # Safety
/// `out_buf` debe apuntar a `buf_len` bytes escribibles y `out_read` escribible.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_read_eboot_bytes(
    runtime: *mut YoteiRuntime,
    vaddr: u64,
    out_buf: *mut u8,
    buf_len: usize,
    out_read: *mut usize,
) -> YoteiStatus {
    if runtime.is_null() || out_buf.is_null() || out_read.is_null() || buf_len == 0 {
        return YoteiStatus::InvalidArg;
    }
    let runtime = &mut *runtime;
    let Some(img) = runtime.mapped_image.as_ref() else {
        *out_read = 0;
        return YoteiStatus::NotFound;
    };
    let Some(slice) = img.read_bytes_at_vaddr(vaddr, buf_len) else {
        *out_read = 0;
        return YoteiStatus::InvalidArg;
    };
    ptr::copy_nonoverlapping(slice.as_ptr(), out_buf, buf_len);
    *out_read = buf_len;
    YoteiStatus::Ok
}

/// Fase 4: numero de segmentos `PT_LOAD` mapeados y rango virtual cubierto.
///
/// # Safety
/// `runtime` debe ser un handle valido; `out_count` y `out_span` escribibles.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_load_segment_count(
    runtime: *mut YoteiRuntime,
    out_count: *mut u32,
    out_span: *mut u64,
) -> YoteiStatus {
    if runtime.is_null() || out_count.is_null() || out_span.is_null() {
        return YoteiStatus::InvalidArg;
    }
    let runtime = &mut *runtime;
    let Some(img) = runtime.mapped_image.as_ref() else {
        *out_count = 0;
        *out_span = 0;
        return YoteiStatus::NotFound;
    };
    *out_count = img.load_segments().len() as u32;
    *out_span = img.reserved_bytes() as u64;
    YoteiStatus::Ok
}

/// Fase 4: copia un segmento `PT_LOAD` mapeado por indice (0..count-1).
///
/// # Safety
/// `runtime` debe ser un handle valido y `out_segment` escribible.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_load_segment(
    runtime: *mut YoteiRuntime,
    index: u32,
    out_segment: *mut YoteiLoadSegment,
) -> YoteiStatus {
    if runtime.is_null() || out_segment.is_null() {
        return YoteiStatus::InvalidArg;
    }
    let runtime = &mut *runtime;
    let Some(img) = runtime.mapped_image.as_ref() else {
        return YoteiStatus::NotFound;
    };
    let Some(seg) = img.load_segments().get(index as usize) else {
        return YoteiStatus::InvalidArg;
    };
    *out_segment = YoteiLoadSegment {
        index: seg.index,
        flags: seg.flags,
        vaddr: seg.vaddr,
        memsz: seg.memsz,
        filesz: seg.filesz,
    };
    YoteiStatus::Ok
}

/// Fase 4: devuelve la direccion base absoluta de `eboot.bin` mapeado.
///
/// # Safety
/// `runtime` debe ser un handle valido y `out_base` escribible.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_get_eboot_base_abs(
    runtime: *mut YoteiRuntime,
    out_base: *mut u64,
) -> YoteiStatus {
    if runtime.is_null() || out_base.is_null() {
        return YoteiStatus::InvalidArg;
    }
    let runtime = &mut *runtime;
    let Some(img) = runtime.mapped_image.as_ref() else {
        return YoteiStatus::NotFound;
    };
    *out_base = img.base_addr();
    YoteiStatus::Ok
}

/// Fase 4: despacha una llamada viva desde un slot `JMPREL` (thunk ABI SysV -> Win64)
/// hacia `HleDispatcher::dispatch_slot`. `args6` puede ser nulo si `arg_count == 0`.
///
/// # Safety
/// `args6` debe apuntar a `arg_count` u64 legibles o ser nulo; `out_value` escribible.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_dispatch_jmprel_slot(
    runtime: *mut YoteiRuntime,
    slot_index: u32,
    args6: *const u64,
    arg_count: usize,
    out_value: *mut u64,
) -> YoteiStatus {
    if runtime.is_null() || out_value.is_null() {
        return YoteiStatus::InvalidArg;
    }
    let runtime = &mut *runtime;
    let Some(img) = runtime.mapped_image.as_ref() else {
        return YoteiStatus::NotFound;
    };
    let Some(slot) = img.jmprel_slots().get(slot_index as usize) else {
        return YoteiStatus::InvalidArg;
    };
    let module = slot.module.clone();
    let nid = slot.nid.clone();
    let args: &[u64] = if args6.is_null() || arg_count == 0 {
        &[]
    } else {
        std::slice::from_raw_parts(args6, arg_count)
    };
    let outcome = runtime.dispatcher.dispatch_slot(slot_index, &module, &nid, args);
    *out_value = outcome.value;
    YoteiStatus::Ok
}

/// Fase 4: rellena un reporte plano del estado de la sonda de arranque
/// (punto de entrada absoluto, TLS, slots vivos, despachos y traza).
///
/// # Safety
/// `runtime` debe ser un handle valido y `out_report` escribible.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_boot_probe_stats(
    runtime: *mut YoteiRuntime,
    out_report: *mut YoteiBootProbeReport,
) -> YoteiStatus {
    if runtime.is_null() || out_report.is_null() {
        return YoteiStatus::InvalidArg;
    }
    let runtime = &mut *runtime;
    let Some(img) = runtime.mapped_image.as_ref() else {
        *out_report = YoteiBootProbeReport::default();
        return YoteiStatus::NotFound;
    };
    *out_report = YoteiBootProbeReport {
        entry_point_absolute: img.entry_point_absolute(),
        tls_init_bytes: img.tls_init_data().len() as u32,
        tls_memsz: img.tls_memsz(),
        tls_align: img.tls_align(),
        jmprel_slots_live: img.jmprel_slots().len() as u32,
        hle_dispatches: runtime.dispatcher.total_dispatches(),
        slot_trace_entries: runtime.dispatcher.state.slot_trace.len() as u32,
        hle_call_limit_reached: runtime.dispatcher.state.hle_call_limit_reached,
    };
    YoteiStatus::Ok
}

/// Avanza un paso del bucle del runtime.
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
    // Fase 2: ejercita el despachador HLE por (modulo, nid) real.
    let _ = runtime
        .dispatcher
        .dispatch_nid("libkernel", "pO96TwzOm5E#1#J", &[]);
    YoteiStatus::Ok
}

/// Devuelve el hash determinista de ABI del shader lifter (`LIFTER_ABI_HASH`).
///
/// La cache de pipelines (`YVKC`) usa este valor para invalidar automaticamente
/// los blobs compilados cuando cambia el traductor RDNA2 -> SPIR-V 1.6.
#[no_mangle]
pub extern "C" fn yotei_lifter_abi_hash() -> u64 {
    LIFTER_ABI_HASH
}

/// Traduce bytes de ISA RDNA2 a un blob SPIR-V 1.6 para la etapa dada y rellena
/// opcionalmente las estadisticas de analisis (`out_stats`).
///
/// # Safety
/// `isa_bytes` debe apuntar a `isa_len` bytes legibles; `out_blob` debe ser
/// escribible; `out_stats` puede ser nulo o apuntar a un `YoteiLiftStats` escribible.
#[no_mangle]
pub unsafe extern "C" fn yotei_lift_shader_stage(
    stage: YoteiShaderStage,
    isa_bytes: *const u8,
    isa_len: usize,
    out_blob: *mut YoteiSpirvBlob,
    out_stats: *mut YoteiLiftStats,
) -> YoteiStatus {
    if out_blob.is_null() {
        return YoteiStatus::InvalidArg;
    }
    let out = &mut *out_blob;
    out.words = ptr::null_mut();
    out.word_count = 0;
    out.word_capacity = 0;
    if !out_stats.is_null() {
        *out_stats = YoteiLiftStats::default();
    }

    if isa_bytes.is_null() || isa_len == 0 {
        return YoteiStatus::InvalidArg;
    }

    let input = std::slice::from_raw_parts(isa_bytes, isa_len);
    match lift_rdna2_stage(stage.into(), input) {
        Ok(lifted) => {
            if !out_stats.is_null() {
                *out_stats = YoteiLiftStats {
                    total_instructions: lifted.stats.total_instructions,
                    decoded_instructions: lifted.stats.decoded_instructions,
                    unknown_opcodes: lifted.stats.unknown_opcodes,
                    export_count: lifted.stats.export_count,
                    ir_ops: lifted.stats.ir_ops,
                    uses_push_constants: lifted.stats.uses_push_constants,
                    shader_key: lifted.shader_key,
                };
            }
            let mut words = lifted.spirv_words;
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

/// Entrega un programa RDNA2 real ensamblado para pruebas de integracion por etapa
/// (`Vertex` / `Fragment` del triangulo inicial, o `Compute`).
///
/// El buffer devuelto tiene vida estatica (`'static`) y no debe liberarse.
///
/// # Safety
/// `out_ptr` y `out_len` deben ser punteros escribibles no nulos.
#[no_mangle]
pub unsafe extern "C" fn yotei_sample_rdna2_shader(
    stage: YoteiShaderStage,
    out_ptr: *mut *const u8,
    out_len: *mut usize,
) -> YoteiStatus {
    if out_ptr.is_null() || out_len.is_null() {
        return YoteiStatus::InvalidArg;
    }
    static SAMPLE_VS: OnceLock<Vec<u8>> = OnceLock::new();
    static SAMPLE_FS: OnceLock<Vec<u8>> = OnceLock::new();
    static SAMPLE_CS: OnceLock<Vec<u8>> = OnceLock::new();

    let buf: &'static Vec<u8> = match stage {
        YoteiShaderStage::Vertex => SAMPLE_VS.get_or_init(sample_triangle_vertex_rdna2),
        YoteiShaderStage::Fragment => SAMPLE_FS.get_or_init(sample_triangle_fragment_rdna2),
        YoteiShaderStage::Compute => SAMPLE_CS.get_or_init(sample_compute_rdna2),
    };
    *out_ptr = buf.as_ptr();
    *out_len = buf.len();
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
        assert!(blob.word_count > 5);
        let words = unsafe { std::slice::from_raw_parts(blob.words, blob.word_count) };
        assert_eq!(words[0], 0x0723_0203);
        assert_eq!(words[1], 0x0001_0600);
        unsafe { yotei_free_spirv_blob(&mut blob) };
        assert!(blob.words.is_null());
        assert_eq!(blob.word_count, 0);
    }

    #[test]
    fn lift_stage_y_sample_rdna2_roundtrip() {
        assert_ne!(yotei_lifter_abi_hash(), 0);

        for stage in [
            YoteiShaderStage::Vertex,
            YoteiShaderStage::Fragment,
            YoteiShaderStage::Compute,
        ] {
            let mut ptr: *const u8 = ptr::null();
            let mut len: usize = 0;
            let st_sample = unsafe { yotei_sample_rdna2_shader(stage, &mut ptr, &mut len) };
            assert_eq!(st_sample, YoteiStatus::Ok);
            assert!(!ptr.is_null() && len >= 4);

            let mut blob = YoteiSpirvBlob {
                words: ptr::null_mut(),
                word_count: 0,
                word_capacity: 0,
            };
            let mut stats = YoteiLiftStats::default();
            let st_lift = unsafe {
                yotei_lift_shader_stage(stage, ptr, len, &mut blob, &mut stats)
            };
            assert_eq!(st_lift, YoteiStatus::Ok);
            assert!(blob.word_count > 10);
            assert_eq!(stats.unknown_opcodes, 0);
            assert_ne!(stats.shader_key, 0);

            let words = unsafe { std::slice::from_raw_parts(blob.words, blob.word_count) };
            assert_eq!(words[0], 0x0723_0203);
            assert_eq!(words[1], 0x0001_0600);

            unsafe { yotei_free_spirv_blob(&mut blob) };
            assert!(blob.words.is_null());
        }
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

    #[test]
    fn phase4_ffi_slots_tls_y_diagnostico_libc() {
        let real_root = Path::new(r"H:\PC Ports Rooms\PS5\Ghost of Yotei\Data");
        if !real_root.join("eboot.bin").exists() {
            return;
        }
        let root = std::ffi::CString::new(real_root.to_str().unwrap()).unwrap();
        let cfg = YoteiConfig {
            game_root_utf8: root.as_ptr(),
            vram_budget_mb: 4096,
            enable_async_shader_compile: false,
        };
        let rt = unsafe { yotei_runtime_create(&cfg) };
        assert!(!rt.is_null());

        let mut map = YoteiMapReport::default();
        assert_eq!(
            unsafe { yotei_runtime_map_and_relocate_eboot(rt, &mut map) },
            YoteiStatus::Ok
        );
        assert_eq!(map.jmprel_bound, 715);

        let mut slot_count: u32 = 0;
        assert_eq!(
            unsafe { yotei_runtime_jmprel_slot_count(rt, &mut slot_count) },
            YoteiStatus::Ok
        );
        assert_eq!(slot_count, 715);

        let mut slot0 = YoteiJmprelSlot {
            slot_index: 0,
            got_vaddr: 0,
            got_absolute: 0,
            module_utf8: ptr::null(),
            nid_utf8: ptr::null(),
            symbol_utf8: ptr::null(),
            known_in_hle: false,
            implemented_in_hle: false,
        };
        assert_eq!(
            unsafe { yotei_runtime_jmprel_slot(rt, 0, &mut slot0) },
            YoteiStatus::Ok
        );
        let sym0 = unsafe { std::ffi::CStr::from_ptr(slot0.symbol_utf8) }
            .to_str()
            .unwrap();
        assert_eq!(sym0, "bzQExy189ZI#2#x");

        let mut prev: u64 = 0;
        assert_eq!(
            unsafe { yotei_runtime_patch_jmprel_slot(rt, 0, 0x0000_0001_0000_1234, &mut prev) },
            YoteiStatus::Ok
        );
        assert_ne!(prev, 0);

        let mut tls_ptr: *const u8 = ptr::null();
        let mut tls_len: usize = 0;
        let mut tls_memsz: u64 = 0;
        let mut tls_align: u64 = 0;
        assert_eq!(
            unsafe {
                yotei_runtime_get_eboot_tls(
                    rt,
                    &mut tls_ptr,
                    &mut tls_len,
                    &mut tls_memsz,
                    &mut tls_align,
                )
            },
            YoteiStatus::Ok
        );
        assert!(!tls_ptr.is_null());
        assert_eq!(tls_len, 92);
        assert_eq!(tls_memsz, 392);
        assert_eq!(tls_align, 16);

        let mut entry_abs: u64 = 0;
        assert_eq!(
            unsafe { yotei_runtime_get_eboot_entry_abs(rt, &mut entry_abs) },
            YoteiStatus::Ok
        );
        assert_eq!(entry_abs & 0xFFF, 0x070);

        let rel = std::ffi::CString::new("sce_module/libc.prx").unwrap();
        let mut libc = YoteiLleDiagnostic::default();
        assert_eq!(
            unsafe { yotei_runtime_diagnose_module(rt, rel.as_ptr(), &mut libc) },
            YoteiStatus::Ok
        );
        assert_eq!(libc.pt_load_count, 5);
        assert_eq!(libc.tls_memsz, 1128);
        assert_eq!(libc.rela_relative, 2882);
        assert_eq!(libc.rela_tls_dtpmod, 3);
        assert_eq!(libc.undefined_symbols, 116);

        assert_eq!(
            unsafe { yotei_runtime_set_hle_call_limit(rt, 4) },
            YoteiStatus::Ok
        );
        let args = [0u64; 6];
        let mut ret_val: u64 = 0;
        assert_eq!(
            unsafe { yotei_runtime_dispatch_jmprel_slot(rt, 35, args.as_ptr(), 6, &mut ret_val) },
            YoteiStatus::Ok
        );
        assert_eq!(ret_val, 12 * 1024 * 1024 * 1024);

        let mut report = YoteiBootProbeReport::default();
        assert_eq!(
            unsafe { yotei_runtime_boot_probe_stats(rt, &mut report) },
            YoteiStatus::Ok
        );
        assert_eq!(report.jmprel_slots_live, 715);
        assert_eq!(report.hle_dispatches, 1);
        assert_eq!(report.slot_trace_entries, 1);
        assert!(!report.hle_call_limit_reached);

        unsafe { yotei_runtime_destroy(rt) };
    }
}
