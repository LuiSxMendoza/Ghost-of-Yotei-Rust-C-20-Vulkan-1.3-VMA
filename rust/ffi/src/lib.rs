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

use std::collections::BTreeSet;
use std::ffi::{c_char, c_void, CStr};
use std::path::Path;
use std::ptr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use yotei_hle::ajm::{AjmAt9HostHooks, AjmHostShared, AjmState};
use yotei_hle::audio_out2::{AudioOut2HostHooks, AudioOut2Shared, AudioOut2State};
use yotei_hle::dispatcher::HleDispatcher;
use yotei_hle::guest_heap::{
    ensure_guest_range_readable, guest_range_cache_stats, register_guest_readable_range,
    register_guest_rw_range, unregister_guest_range,
};
use yotei_hle::subsystems::PadSharedState;
use yotei_hle::sync::{SyncEngine, ThreadHostHooks};
use yotei_hle::videodec2::{Videodec2HostHooks, Videodec2Shared};
use yotei_hle::HleContext;
use yotei_loader::memory_map::{
    diagnose_lle_module_path, map_and_relocate_image_path,
    map_and_relocate_image_path_with_id, LleModuleDiagnostic, MappedImage,
};
use yotei_loader::{analyze_image_path, probe_game_root, GameRootSummary, ImageSummaryFlat};
use yotei_shader_lifter::rdna2_asm::{
    sample_compute_rdna2, sample_triangle_fragment_rdna2, sample_triangle_vertex_rdna2,
};
use yotei_shader_lifter::rdna2_decode::{decode_rdna2, DecodedKind, InstFamily};
use yotei_shader_lifter::{
    lift_rdna2_stage, lift_rdna2_stage_with_mrt_mask, lift_rdna2_stage_with_options,
    lift_rdna2_to_spirv, LiftOptions,
    ShaderStage, LIFTER_ABI_HASH,
};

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
    /// Fase 16: indica si el shader Compute escribe en `storageImage` (Set 0 binding 3).
    pub uses_storage_image: bool,
    /// Fase 19 (ABI v17): numero de slots `T#` muestreados en `Set 0` binding 1 (`0..=16`).
    pub sampled_tex_slots: u8,
    /// Fase 19 (ABI v17): offset exacto de dword SRT por cada slot `sampler2D[0..15]` (`-1` si no aplica).
    pub sampled_tex_srt_dwords: [i32; 16],
    /// Fase 32 (Bloque B, ABI-neutral): metadatos de sub-SRT para `T#` muestreados (`-1` = SRT raiz).
    pub sampled_tex_parent_srt_dwords: [i32; 16],
    pub sampled_tex_parent_is_ud: [u8; 16],
    /// Fase 19 (ABI v10): numero de slots UAV `storageImage` en `Set 0` binding 3 (`0..=8`).
    pub uav_image_slots: u8,
    /// Fase 19 (ABI v10): offset exacto de dword SRT por cada slot UAV `image2D[0..7]` (`-1` si no aplica).
    pub uav_srt_dwords: [i32; 8],
    /// Fase 19 (ABI v18): texturas 3D muestreadas (`Set 0` binding 5, `sampler3D[4]`).
    pub sampled_tex3d_slots: u8,
    pub sampled_tex3d_srt_dwords: [i32; 4],
    /// Fase 19 (ABI v18): imágenes UAV 3D (`Set 0` binding 6, `image3D[4]` RGBA16F).
    pub uses_storage_image_3d: bool,
    pub uav3d_image_slots: u8,
    pub uav3d_srt_dwords: [i32; 4],
    /// Fase 19 (ABI v14): primer `srsrc`/`sbase` SGPR de `Mubuf::Load*`/`Smem` en Vertex (`-1` si no aplica).
    pub vs_mubuf_srsrc: i8,
    pub vs_smem_sbase: i8,
    /// Fase 19/26 (ABI v26): hasta 16 slots `s_buffer_load*` indirectos/inline de Fragment.
    pub ind_smem_srt_dwords: [i32; 16],
    pub ind_smem_byte_offsets: [i32; 16],
    /// Fase 22 (ABI v21): mascara de salidas de color MRT (`bit k` = `Location k` presente en PS).
    pub color_export_mask: u8,
    /// Fase 25 (ABI v24): verdadero si el Fragment Shader emite `exp mrtz` (`BuiltIn FragDepth`).
    pub exports_depth: bool,
    /// Fase 29/33 (ABI v35): metadatos de slots SSBO `Set 0 binding 7[0..31]` y regiones SMEM de VS.
    pub ssbo_slot_count: u8,
    pub ssbo_write_mask: u32,
    pub ssbo_slot_kind: [u8; 32],
    pub ssbo_slot_arg0: [i32; 32],
    pub ssbo_slot_arg1: [i32; 32],
    pub vs_cbv_sbases: [i8; 4],
    pub vs_srt_sbases: [i8; 2],
    pub shader_key: u64,
}

/// Fase 26: descriptor `V#` RDNA2 resuelto (desde SRT, inline USER_DATA, fetch-table o sub-SRT).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct YoteiVSharpInfo {
    pub base_addr: u64,
    pub byte_size: u64,
    pub stride: u32,
    pub num_records: u32,
    pub format: u8,
    pub format_code: u32,
    pub attr_byte_off: u32,
    pub instanced: bool,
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

/// Reporte plano (POD) de la carga LLE real de `sce_module/libc.prx`
/// (`module_id = 2`) y del enlace dinamico de sus exports hacia la GOT y
/// relocalizaciones de datos de `eboot.bin`.
///
/// Refleja el soporte de `R_X86_64_DTPMOD64` (3 entradas en `libc.prx` con
/// `module_id = 2`), la indexacion de exports desde `DT_SYMTAB` (`st_shndx != 0
/// && st_value != 0`) y el numero de imports `libc` de `eboot.bin` enlazados
/// directamente a codigo/objetos reales de `libc.prx`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct YoteiLleLoadReport {
    pub module_id: u64,
    pub mapped_base: u64,
    pub reserved_bytes: u64,
    pub pt_load_copied: u32,
    pub rela_relative_applied: u32,
    pub rela_64_applied: u32,
    pub rela_glob_dat_applied: u32,
    pub rela_tls_dtpmod_applied: u32,
    pub jmprel_bound: u32,
    pub exported_symbols: u32,
    pub tls_init_bytes: u32,
    pub tls_memsz: u64,
    pub tls_align: u64,
    pub dt_init_absolute: u64,
    pub jmprel_linked_eboot: u32,
    pub jmprel_missing_eboot: u32,
    pub data_relocs_linked_eboot: u32,
    pub libc_jmprel_count: u32,
}

/// Estadisticas planas del asignador de memoria invitada (`GuestAllocator`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct YoteiGuestHeapStats {
    pub alloc_count: u64,
    pub free_count: u64,
    pub active_allocs: u64,
    pub bytes_allocated_total: u64,
    pub bytes_in_use: u64,
    pub peak_bytes_in_use: u64,
    pub mmap_count: u64,
    pub arenas: u32,
}

/// Entrada detallada del bufer circular de traza HLE por slot `JMPREL` para C++.
/// Incluye `call_seq` (secuencia global 1-based) y `guest_tid` del hilo invitado.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct YoteiSlotTraceEntry {
    pub call_seq: u64,
    pub guest_tid: u64,
    pub slot_index: u32,
    pub used_fallback: bool,
    pub is_implemented: bool,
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

/// Fase 7: tabla de callbacks C++ para gestores de hilos Win32 reales y TLS/VEH por hilo.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct YoteiThreadHooks {
    pub spawn_fn: Option<
        unsafe extern "C" fn(
            guest_tid: u64,
            entry_rip: u64,
            arg: u64,
            stack_size: u64,
            name_utf8: *const c_char,
            user_ctx: *mut c_void,
        ) -> i32,
    >,
    pub join_fn: Option<
        unsafe extern "C" fn(
            guest_tid: u64,
            out_retval: *mut u64,
            user_ctx: *mut c_void,
        ) -> i32,
    >,
    pub detach_fn: Option<unsafe extern "C" fn(guest_tid: u64, user_ctx: *mut c_void) -> i32>,
    pub current_tid_fn: Option<unsafe extern "C" fn(user_ctx: *mut c_void) -> u64>,
    pub current_errno_fn: Option<unsafe extern "C" fn(user_ctx: *mut c_void) -> u64>,
    pub current_dtv_fn: Option<unsafe extern "C" fn(module_id: u64, user_ctx: *mut c_void) -> u64>,
    pub exit_thread_fn: Option<unsafe extern "C" fn(retval: u64, user_ctx: *mut c_void)>,
    /// Fase 11: invoca una funcion invitada SysV AMD64 (`entry_rip(rdi, rsi, rdx, rcx)`)
    /// desde el hilo actual fuera de `Mutex<HleDispatcher>`.
    pub call_sysv_fn: Option<
        unsafe extern "C" fn(
            entry_rip: u64,
            rdi: u64,
            rsi: u64,
            rdx: u64,
            rcx: u64,
            user_ctx: *mut c_void,
        ) -> u64,
    >,
    pub user_ctx: *mut c_void,
}

/// Entrada plana del histograma de NIDs y del resumen de fallbacks/stubs no implementados.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct YoteiNidUsageSummary {
    pub count: u64,
    pub known_in_table: bool,
    pub implemented: bool,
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
#[derive(Debug, Clone, Copy)]
pub struct YoteiBootProbeReport {
    pub entry_point_absolute: u64,
    pub tls_init_bytes: u32,
    pub tls_memsz: u64,
    pub tls_align: u64,
    pub jmprel_slots_live: u32,
    pub hle_dispatches: u64,
    pub slot_trace_entries: u32,
    pub hle_call_limit_reached: bool,
    /// `true` si la parada HLE fue causada por el detector de bucle sin progreso
    /// (misma firma `(slot, rdi, rsi)` repetida >= 64 veces consecutivas).
    pub hle_loop_detected: bool,
    /// Numero de despachos atendidos por el fallback generico (NID no registrado).
    pub hle_fallbacks: u64,
    /// Estadisticas de `GuestAllocator` al momento del reporte.
    pub guest_heap_active_allocs: u64,
    pub guest_heap_bytes_in_use: u64,
    pub guest_heap_arenas: u32,
    pub guest_heap_mmap_count: u64,
    /// `true` si `sce_module/libc.prx` esta mapeado y enlazado en modo LLE.
    pub libc_lle_loaded: bool,
    /// Tamano TLS (`PT_TLS.memsz`) de `libc.prx` (0 si no se cargo LLE).
    pub libc_tls_memsz: u64,
    /// `module_id` asignado a `libc.prx` en la DTV (`2` cuando esta cargado).
    pub libc_module_id: u64,
    /// Fase 6: telemetria del VFS estrictamente solo lectura (`/app0/`).
    pub vfs_opens_ok: u64,
    pub vfs_opens_not_found: u64,
    pub vfs_writes_rejected: u64,
    pub vfs_bytes_read: u64,
    /// Fase 6/7: numero de hilos secundarios solicitados via `scePthreadCreate`.
    pub spawned_thread_requests: u64,
    /// Fase 7: parada por timeout cooperativo (`--timeout-ms`) y estadisticas reales de hilos/sync.
    pub hle_timeout_reached: bool,
    pub real_threads_spawned: u64,
    pub real_threads_joined: u64,
    pub sync_mutex_locks: u64,
    pub sync_cond_waits: u64,
    pub sync_eflag_waits: u64,
    pub sync_sema_waits: u64,
    pub sync_sleeps: u64,
    /// Ultima ruta invitada abierta/resuelta con exito en `/app0/`.
    pub vfs_last_path_utf8: [c_char; 128],
    /// Fase 8: numero de rutas unicas abiertas/resueltas bajo `/app0/` (VFS + APR).
    pub vfs_unique_paths_count: u32,
    /// Fase 8: telemetria con estado real de `libSceVideoOut`.
    pub video_out_ports_opened: u64,
    pub video_out_register_buffers_calls: u64,
    pub video_out_registered_buffers: u64,
    pub video_out_flips: u64,
    pub video_out_last_width: u32,
    pub video_out_last_height: u32,
    /// Fase 8: telemetria de `libSceAgc` + `libSceAgcDriver` (tabla 2JtWUUiYBXs, DCB/ACB, PM4).
    pub agc_config_entries: u32,
    pub agc_shaders_created: u64,
    pub agc_dcb_submits: u64,
    pub agc_acb_submits: u64,
    pub agc_cmd_bytes: u64,
    pub agc_pm4_packets: u64,
    pub agc_suspend_points: u64,
    /// Fase 8: telemetria con estado real de `libSceAudioOut2`.
    pub audio_out2_contexts: u64,
    pub audio_out2_ports: u64,
    pub audio_out2_pushes: u64,
    pub audio_out2_advances: u64,
    /// Fase 9: `true` si la sonda alcanzo el numero objetivo `--target-flips`.
    pub target_flips_reached: bool,
}

/// Fase 9: reporte plano de la maquina de estados y decodificador PM4 Type-3 RDNA2.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct YoteiPm4Report {
    pub total_packets: u64,
    pub type3_packets: u64,
    pub type0_packets: u64,
    pub type2_packets: u64,
    pub nop_packets: u64,
    pub ib_followed: u64,
    pub set_context_reg_pkts: u64,
    pub set_sh_reg_pkts: u64,
    pub set_uconfig_reg_pkts: u64,
    pub set_config_reg_pkts: u64,
    pub release_mem_pkts: u64,
    pub write_data_pkts: u64,
    pub copy_data_pkts: u64,
    pub dma_fill_pkts: u64,
    pub dma_copy_pkts: u64,
    pub draw_count: u64,
    pub dispatch_count: u64,
    pub matched_shader_draws: u64,
    pub matched_shader_dispatches: u64,
    pub unique_context_regs: u32,
    pub unique_sh_regs: u32,
    pub unique_uconfig_regs: u32,
    pub last_cb0_base: u64,
    pub last_cb0_width: u32,
    pub last_cb0_height: u32,
    pub last_vs_pgm: u64,
    pub last_ps_pgm: u64,
    pub last_cs_pgm: u64,
    pub has_clear_color: bool,
    pub clear_rgba: [f32; 4],
    /// Fase 12: telemetria de descriptores RDNA2 (`V#`/`T#`/`S#`) y SRTs.
    pub vsharp_decoded_total: u64,
    pub tsharp_decoded_total: u64,
    pub ssharp_decoded_total: u64,
    pub srt_ptrs_followed_total: u64,
    pub draws_with_descriptors: u64,
    pub dispatches_with_descriptors: u64,
    pub last_primitive_type: u32,
    pub last_vsharp_addr: u64,
    pub last_vsharp_size: u64,
    pub last_vsharp_stride: u32,
    pub last_tsharp_addr: u64,
    pub last_tsharp_width: u32,
    pub last_tsharp_height: u32,
    pub last_tsharp_format: u16,
    pub last_ssharp_mag_filter: u8,
    pub last_ssharp_min_filter: u8,
    /// Fase 32 (Bloque A): conteo de detecciones de clear Depth/Stencil `[DB_RENDER_CONTROL, DMA_FILL, CS_HTILE]`.
    pub db_clear_hits: [u64; 3],
}

/// Fase 9: entrada del histograma de opcodes PM4 Type-3.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct YoteiPm4OpcodeEntry {
    pub opcode: u8,
    pub count: u64,
    pub name_utf8: [c_char; 32],
}

impl Default for YoteiPm4OpcodeEntry {
    fn default() -> Self {
        unsafe { std::mem::zeroed() }
    }
}

/// Fase 11/15: evento `DRAW_*` PM4 RDNA2/Oberon decodificado del DCB invitado.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct YoteiPm4DrawEvent {
    /// Fase 15: numero secuencial global monotono del draw (1..N) para drenaje completo.
    pub draw_seq: u64,
    /// Fase 23 (Bloque 2): secuencia PM4 compartida con `YoteiPm4DispatchEvent` y `YoteiPm4GdsOp`.
    pub op_seq: u64,
    pub submit_seq: u64,
    pub opcode: u8,
    pub matched_vs_shader: bool,
    pub matched_ps_shader: bool,
    pub blend_enable: bool,
    pub cb0_blend_control: u32,
    /// Fase 23 (Bloque 2): registros crudos `CB_BLEND0..7_CONTROL` (`0xA1E0..0xA1E7`).
    pub cb_blend_controls: [u32; 8],
    /// Fase 21: constantes RGBA f32 de blending (`CB_BLEND_RED..ALPHA`, 0xA105..0xA108).
    pub cb_blend_constants: [f32; 4],
    pub cb0_color_write_mask: u8,
    pub cull_mode: u8,
    pub front_face_cw: bool,
    pub vport_y_flip: bool,
    /// Fase 27: viewport 0 (`PA_CL_VPORT_X/Y_SCALE/OFFSET`) y scissor (`PA_SC_*_SCISSOR`) reales.
    pub has_vport: bool,
    pub vport_xscale: f32,
    pub vport_xoffset: f32,
    pub vport_yscale: f32,
    pub vport_yoffset: f32,
    /// Fase 33: profundidad de viewport 0 (`PA_CL_VPORT_ZSCALE`/`ZOFFSET`) y `PA_CL_CLIP_CNTL`.
    pub has_vport_z: bool,
    pub vport_zscale: f32,
    pub vport_zoffset: f32,
    pub pa_clip_cntl: u32,
    pub has_scissor: bool,
    pub scissor_tl_x: u32,
    pub scissor_tl_y: u32,
    pub scissor_br_x: u32,
    pub scissor_br_y: u32,
    pub cb0_cleared_before: bool,
    pub count: u32,
    pub instance_count: u32,
    /// Fase 25: soporte real de `DRAW_INDEX_2` / `DRAW_INDEX_OFFSET_2` (`index_type`: 0=u16, 1=u32).
    pub is_indexed: bool,
    pub index_type: u8,
    pub index_base: u64,
    /// Fase 28: numero de indices totales del index buffer.
    pub index_buffer_size: u32,
    /// Fase 26/30: soporte real de `DRAW_INDIRECT` (`0x24`), `DRAW_INDEX_INDIRECT` (`0x25`)
    /// y `DRAW_INDEX_INDIRECT_MULTI` (`0x38`).
    pub is_indirect: bool,
    pub is_multi_indirect: bool,
    pub indirect_addr: u64,
    pub indirect_args: [u32; 5],
    pub indirect_draw_count: u32,
    pub indirect_stride: u32,
    pub indirect_count_indirect: bool,
    pub indirect_count_addr: u64,
    pub cb0_base: u64,
    pub cb0_width: u32,
    pub cb0_height: u32,
    pub vs_pgm: u64,
    pub ps_pgm: u64,
    pub gs_pgm: u64,
    pub hs_pgm: u64,
    pub vs_srt_ptr: u64,
    pub ps_srt_ptr: u64,
    pub primitive_type: u32,
    pub vsharp_count: u32,
    pub tsharp_count: u32,
    pub ssharp_count: u32,
    pub srt_ptrs_followed: u32,
    pub primary_vsharp_addr: u64,
    pub primary_vsharp_size: u64,
    /// Fase 19 (ABI v14): descriptores `V#` de `USER_DATA_VS` por bloque de 4 SGPRs (`s8/s12/s16/s20`).
    pub vs_vsharp_addrs: [u64; 4],
    pub vs_vsharp_sizes: [u64; 4],
    /// Fase 26: bloques completos de 32 SGPRs `USER_DATA` de VS y PS capturados en el draw.
    pub vs_ud: [u32; 32],
    pub ps_ud: [u32; 32],
    pub primary_tsharp_addr: u64,
    pub primary_tsharp_width: u32,
    pub primary_tsharp_height: u32,
    pub primary_tsharp_format: u16,
    /// Fase 17: arreglo ordenado por SRT de hasta 8 descriptores `T#` para `sampler2D[8]`.
    pub tsharp_slot_count: u32,
    pub tsharp_addrs: [u64; 8],
    pub tsharp_widths: [u32; 8],
    pub tsharp_heights: [u32; 8],
    pub tsharp_formats: [u16; 8],
    /// Fase 22 (Bloque 1): estado crudo MRT `CB_COLOR0..7` y depth `DB_Z` por draw (solo
    /// telemetria de traza; no altera el pipeline Vulkan ni `LIFTER_ABI_VERSION`).
    pub cb_bases: [u64; 8],
    pub cb_infos: [u32; 8],
    pub cb_widths: [u32; 8],
    pub cb_heights: [u32; 8],
    pub cb_target_mask: u32,
    pub cb_shader_mask: u32,
    /// Fase 22 (Bloque 2): `CB_COLOR_CONTROL` (`0xA202`, `MODE = (v >> 4) & 7`; `0` = `CB_DISABLE`).
    pub cb_color_control: u32,
    pub db_z_read_base: u64,
    pub db_z_write_base: u64,
    pub db_stencil_read_base: u64,
    pub db_stencil_write_base: u64,
    pub db_htile_base: u64,
    pub db_z_info: u32,
    pub db_stencil_info: u32,
    pub db_depth_clear: f32,
    pub db_stencil_clear: u32,
    pub db_depth_control: u32,
    pub db_stencil_control: u32,
    pub db_stencil_ref_mask: u32,
    pub db_stencil_ref_mask_bf: u32,
    pub db_shader_control: u32,
    pub db_width: u32,
    pub db_height: u32,
    /// Fase 32 (Bloque A): mascara de clear pendiente de Depth/Stencil (bit 0 = depth, bit 1 = stencil).
    pub db_clear_mask: u8,
}

/// Fase 11/12/15: evento `DISPATCH_*` PM4 RDNA2/Oberon decodificado de DCB/ACB.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct YoteiPm4DispatchEvent {
    /// Fase 15: numero secuencial global monotono del dispatch (1..N) para drenaje completo.
    pub dispatch_seq: u64,
    /// Fase 19: secuencia PM4 compartida con `YoteiPm4GdsOp` para intercalar en GPU.
    pub op_seq: u64,
    pub submit_seq: u64,
    pub is_async_compute: bool,
    pub opcode: u8,
    pub is_indirect: bool,
    pub matched_cs_shader: bool,
    pub indirect_addr: u64,
    pub groups_x: u32,
    pub groups_y: u32,
    pub groups_z: u32,
    /// Fase 16: dimensiones de workgroup (`COMPUTE_NUM_THREAD_X/Y/Z`).
    pub threads_x: u32,
    pub threads_y: u32,
    pub threads_z: u32,
    /// Fase 17: registro `COMPUTE_PGM_RSRC2` (`0x2E13`) para mapear `WorkgroupId`/`LocalInvocationId`.
    pub compute_pgm_rsrc2: u32,
    pub cs_pgm: u64,
    pub cs_srt_ptr: u64,
    /// Fase 19: primeros 4 registros inline `COMPUTE_USER_DATA_0..3` (`s0..s3`).
    pub user_data_head: [u32; 4],
    /// Fase 28: bloque completo `COMPUTE_USER_DATA_0..15` para resolver SSBOs Compute.
    pub cs_ud: [u32; 16],
    pub vsharp_count: u32,
    pub tsharp_count: u32,
    pub ssharp_count: u32,
    pub srt_ptrs_followed: u32,
    pub primary_vsharp_addr: u64,
    pub primary_vsharp_size: u64,
    pub primary_tsharp_addr: u64,
    pub primary_tsharp_width: u32,
    pub primary_tsharp_height: u32,
    /// Fase 17: arreglo ordenado por SRT de hasta 8 descriptores `T#` muestreados por Compute.
    pub tsharp_slot_count: u32,
    pub tsharp_addrs: [u64; 8],
    pub tsharp_widths: [u32; 8],
    pub tsharp_heights: [u32; 8],
    pub tsharp_formats: [u16; 8],
}

/// Fase 9: snapshot forense en solo lectura del ultimo framebuffer `libSceVideoOut`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct YoteiVideoOutSnapshot {
    pub flip_seq: u64,
    pub port_handle: i32,
    pub buffer_index: i32,
    pub flip_arg: i64,
    pub buffer_addr: u64,
    pub width: u32,
    pub height: u32,
    pub pitch_in_pixels: u32,
    pub pixel_format: u32,
    pub tiling_mode: u32,
    pub total_bytes: u64,
    pub readable: bool,
    pub has_nonzero_pixels: bool,
    pub flips_with_nonzero_pixels: u64,
    pub nonzero_bytes_sampled: u64,
    pub sample_bytes_checked: u64,
    pub checksum_fnv64: u64,
    pub first_nonzero_pixel: u32,
}

/// Fase 9: reporte de auditoria en seco de los shaders reales `sce::Agc::Shader`
/// capturados en `AgcState` contra `yotei-shader-lifter`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct YoteiShaderAuditReport {
    pub catalog_count: u32,
    pub valid_header_count: u32,
    pub audited_count: u32,
    pub readable_code_count: u32,
    pub lifted_ok_count: u32,
    pub total_instructions: u64,
    pub decoded_instructions: u64,
    pub unknown_opcodes: u64,
    pub sopp_count: u64,
    pub sop_count: u64,
    pub vop_count: u64,
    pub smem_count: u64,
    pub exp_count: u64,
    pub mem_vbuf_mimg_ds_flat_count: u64,
    pub vintrp_count: u64,
    pub stage_counts: [u32; 8],
}

/// Fase 10: callbacks C++ del decodificador nativo Windows Media Foundation MFT para `libSceVideodec2`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct YoteiVideodec2Hooks {
    pub create_fn: Option<
        unsafe extern "C" fn(
            codec_type: u32,
            max_width: u32,
            max_height: u32,
            user_ctx: *mut c_void,
        ) -> *mut c_void,
    >,
    pub destroy_fn: Option<unsafe extern "C" fn(instance: *mut c_void, user_ctx: *mut c_void)>,
    pub reset_fn: Option<unsafe extern "C" fn(instance: *mut c_void, user_ctx: *mut c_void)>,
    pub decode_fn: Option<
        unsafe extern "C" fn(
            instance: *mut c_void,
            au_ptr: *const u8,
            au_size: usize,
            pts: u64,
            nv12_out: *mut u8,
            nv12_capacity: usize,
            out_width: *mut u32,
            out_height: *mut u32,
            out_stride: *mut u32,
            out_written_bytes: *mut usize,
            user_ctx: *mut c_void,
        ) -> i32,
    >,
    pub user_ctx: *mut c_void,
}

/// Fase 10: telemetria consolidada de `libSceVideodec2` (MFT H.264/HEVC + snapshots RGBA8).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct YoteiVideodec2Report {
    pub compute_queues_created: u64,
    pub decoders_created: u64,
    pub decoders_active: u32,
    pub decode_calls: u64,
    pub flush_calls: u64,
    pub reset_calls: u64,
    pub frames_decoded: u64,
    pub annex_b_aus_parsed: u64,
    pub host_mft_active: bool,
    pub last_width: u32,
    pub last_height: u32,
    pub last_codec_type: u32,
    pub last_frame_seq: u64,
    pub last_frame_checksum: u64,
}

/// Fase 13: callbacks C++ del decodificador nativo LibAtrac9 (MIT) para `libSceAjm`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct YoteiAjmAt9Hooks {
    pub create_fn: Option<unsafe extern "C" fn(config_bytes: *const u8, user_ctx: *mut c_void) -> u64>,
    pub destroy_fn: Option<unsafe extern "C" fn(handle: u64, user_ctx: *mut c_void)>,
    pub decode_fn: Option<
        unsafe extern "C" fn(
            handle: u64,
            in_ptr: *const u8,
            in_len: usize,
            out_s16: *mut i16,
            out_cap_samples: usize,
            out_channels: u32,
            out_consumed: *mut usize,
            out_samples: *mut usize,
            user_ctx: *mut c_void,
        ) -> i32,
    >,
    pub user_ctx: *mut c_void,
}

/// Fase 12: callbacks C++ del sink WASAPI para `libSceAudioOut2` (ejecutados fuera de lock).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct YoteiAudioOut2Hooks {
    pub push_pcm_fn: Option<
        unsafe extern "C" fn(
            data: *const c_void,
            byte_len: usize,
            sample_rate: u32,
            channels: u32,
            is_float32: u32,
            volume: f32,
            user_ctx: *mut c_void,
        ),
    >,
    pub user_ctx: *mut c_void,
}

/// Fase 12: telemetria consolidada de `libSceAudioOut2` (PCM/WASAPI) y `libSceAjm` (codecs).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct YoteiAudioOut2Report {
    pub host_wasapi_active: bool,
    pub pcm_blocks_received: u64,
    pub pcm_frames_forwarded: u64,
    pub pcm_nonzero_blocks: u64,
    pub pcm_peak_milli: u32,
    pub pcm_rms_milli: u32,
    pub last_sample_rate: u32,
    pub last_channels: u32,
    pub last_is_float32: bool,
    pub last_block_bytes: u32,
    pub ajm_run_split_calls: u64,
    pub ajm_samples_produced: u64,
    /// Mascara de codecs instanciados en `libSceAjm` (bit0=MP3, bit1=AT9, bit2=AAC, bit3=Opus).
    pub ajm_codecs_mask: u32,
}

impl Default for YoteiBootProbeReport {
    fn default() -> Self {
        // SAFETY: Todos los campos son primitivos numericos, booleanos o arrays de c_char.
        unsafe { std::mem::zeroed() }
    }
}

/// Handle opaco del runtime Rust (seguro para acceso concurrente entre hilos invitados).
pub struct YoteiRuntime {
    game_root: Option<String>,
    #[allow(dead_code)] vram_budget_mb: u64,
    #[allow(dead_code)] enable_async_shader_compile: bool,
    #[allow(dead_code)] hle: HleContext,
    /// Despachador HLE protegido por `Mutex`; las esperas bloqueantes se ejecutan
    /// fuera de este lock mediante `HleDispatcher::dispatch_slot_concurrent`.
    dispatcher: Mutex<HleDispatcher>,
    /// Referencia directa al `SyncEngine` para consultar/activar `stop_requested` sin bloquear.
    sync: Arc<SyncEngine>,
    /// Fase 10: referencia directa a `Videodec2Shared` para hooks MFT y copias RGBA8 sin bloquear HLE.
    videodec2_shared: Arc<Videodec2Shared>,
    /// Fase 12: referencia directa a `AudioOut2Shared` para hooks WASAPI y telemetria PCM sin bloquear HLE.
    audio_out2_shared: Arc<AudioOut2Shared>,
    /// Fase 29: mutex dedicado de `libSceAudioOut2` fuera de `Mutex<HleDispatcher>`.
    audio_out2_state: Arc<Mutex<AudioOut2State>>,
    /// Fase 13: referencia directa a `AjmHostShared` para hooks LibAtrac9 sin bloquear HLE.
    ajm_host_shared: Arc<AjmHostShared>,
    /// Fase 29: mutex dedicado de `libSceAjm` fuera de `Mutex<HleDispatcher>`.
    ajm_state: Arc<Mutex<AjmState>>,
    /// Fase 13: referencia directa a `PadSharedState` para entrada XInput/teclado lock-free.
    pad_shared: Arc<PadSharedState>,
    probe: Option<GameRootSummary>,
    mapped_image: Option<MappedImage>,
    /// Modulo LLE `sce_module/libc.prx` mapeado con `module_id = 2` (Fase 5).
    libc_module: Option<MappedImage>,
    /// Cadenas C estables para los punteros de `YoteiJmprelSlot` (misma longitud/orden que `jmprel_slots`).
    jmprel_slot_strings: Vec<(std::ffi::CString, std::ffi::CString, std::ffi::CString)>,
    /// Cadenas C estables para los slots `JMPREL` de `libc.prx`.
    libc_jmprel_slot_strings: Vec<(std::ffi::CString, std::ffi::CString, std::ffi::CString)>,
    /// Indices de slots `eboot.bin` enlazados directamente a exports reales de `libc.prx`
    /// (no deben sobrescribirse con thunks HLE).
    libc_linked_eboot_slots: BTreeSet<u32>,
    step_count: AtomicU64,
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
    let mut dispatcher = HleDispatcher::with_default_tables();
    dispatcher
        .state
        .set_game_root_dir(Path::new(&game_root).to_path_buf());
    let sync = Arc::clone(&dispatcher.state.sync);
    let videodec2_shared = Arc::clone(&dispatcher.state.videodec2.shared);
    let audio_out2_state = Arc::clone(&dispatcher.state.audio_out2);
    let ajm_state = Arc::clone(&dispatcher.state.ajm);
    let audio_out2_shared = {
        let a = audio_out2_state.lock().unwrap_or_else(|e| e.into_inner());
        Arc::clone(&a.shared)
    };
    let ajm_host_shared = {
        let j = ajm_state.lock().unwrap_or_else(|e| e.into_inner());
        Arc::clone(&j.host_shared)
    };
    let pad_shared = Arc::clone(&dispatcher.state.pad_shared);

    let runtime = Box::new(YoteiRuntime {
        game_root: Some(game_root),
        vram_budget_mb: cfg.vram_budget_mb,
        enable_async_shader_compile: cfg.enable_async_shader_compile,
        hle,
        dispatcher: Mutex::new(dispatcher),
        sync,
        videodec2_shared,
        audio_out2_shared,
        audio_out2_state,
        ajm_host_shared,
        ajm_state,
        pad_shared,
        probe: None,
        mapped_image: None,
        libc_module: None,
        jmprel_slot_strings: Vec::new(),
        libc_jmprel_slot_strings: Vec::new(),
        libc_linked_eboot_slots: BTreeSet::new(),
        step_count: AtomicU64::new(0),
    });
    Box::into_raw(runtime)
}

/// Destruye un runtime creado por [`yotei_runtime_create`]. Acepta `NULL`.
///
/// # Safety
/// `runtime` debe ser un puntero devuelto por `yotei_runtime_create` y no
/// haberse liberado antes.
impl Drop for YoteiRuntime {
    fn drop(&mut self) {
        // Desregistrar rangos de imagenes mapeadas antes de liberarlas con VirtualFree.
        if let Some(img) = self.libc_module.take() {
            unregister_guest_range(img.base_addr(), img.reserved_bytes());
        }
        if let Some(img) = self.mapped_image.take() {
            unregister_guest_range(img.base_addr(), img.reserved_bytes());
        }
    }
}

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

    let disp = runtime.dispatcher.lock().unwrap_or_else(|e| e.into_inner());
    let map_res = map_and_relocate_image_path(&eboot.path, |module, nid| {
        disp.lookup(module, nid).is_some()
    });
    let registered_nids = disp.registered_nid_count() as u32;
    let implemented_nids = disp.implemented_nid_count() as u32;
    drop(disp);
    match map_res {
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
                hle_registered_nids: registered_nids,
                hle_implemented_nids: implemented_nids,
                protected_segments: stats.protected_segments,
            };
            if let Some(prev) = runtime.mapped_image.take() {
                unregister_guest_range(prev.base_addr(), prev.reserved_bytes());
            }
            if let Some(prev_libc) = runtime.libc_module.take() {
                unregister_guest_range(prev_libc.base_addr(), prev_libc.reserved_bytes());
            }
            // Registrar toda la imagen mapeada en el cache de rangos legibles para acelerar PM4/SRT,
            // y registrar sus segmentos `PT_LOAD` escribibles (`PF_W`) para evitar misses en `VirtualQuery`.
            register_guest_readable_range(mapped.base_addr(), mapped.reserved_bytes());
            for seg in mapped.load_segments() {
                if (seg.flags & 2) != 0 && seg.memsz > 0 {
                    let rel = seg.vaddr.saturating_sub(mapped.elf_base_vaddr());
                    let avail = mapped.reserved_bytes().saturating_sub(rel as usize);
                    let len = (seg.memsz as usize).min(avail);
                    if len > 0 {
                        register_guest_rw_range(mapped.base_addr().wrapping_add(rel), len);
                    }
                }
            }
            runtime.mapped_image = Some(mapped);
            runtime.libc_jmprel_slot_strings.clear();
            runtime.libc_linked_eboot_slots.clear();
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
    let disp = runtime.dispatcher.lock().unwrap_or_else(|e| e.into_inner());
    *out_slot = YoteiJmprelSlot {
        slot_index: slot.slot_index,
        got_vaddr: slot.got_vaddr,
        got_absolute: img.base_addr().wrapping_add(slot.got_vaddr),
        module_utf8: strings.0.as_ptr(),
        nid_utf8: strings.1.as_ptr(),
        symbol_utf8: strings.2.as_ptr(),
        known_in_hle: disp.is_known_nid(&slot.module, &slot.nid),
        implemented_in_hle: disp.is_implemented_nid(&slot.module, &slot.nid),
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
    let disp = runtime.dispatcher.lock().unwrap_or_else(|e| e.into_inner());
    match diagnose_lle_module_path(
        &path,
        |module, nid| disp.is_known_nid(module, nid),
        |module, nid| disp.is_implemented_nid(module, nid),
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
    let runtime = &*runtime;
    // Fase 5/7: reinicia la ventana de sonda conservando heap y DTV.
    let mut disp = runtime.dispatcher.lock().unwrap_or_else(|e| e.into_inner());
    disp.reset_probe_window(max_calls);
    runtime.sync.stop_requested.store(false, Ordering::Release);
    YoteiStatus::Ok
}

/// Fase 7: registra los hooks C++ del gestor de hilos Win32 (`GuestThreadManager`)
/// y de `VehGuard` (`current_tid`, `current_errno`, `current_dtv`, `exit_thread`).
///
/// # Safety
/// `runtime` debe ser valido; `hooks` puede ser nulo para limpiar hooks.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_set_thread_hooks(
    runtime: *mut YoteiRuntime,
    hooks: *const YoteiThreadHooks,
    enable_threads: bool,
) -> YoteiStatus {
    if runtime.is_null() {
        return YoteiStatus::InvalidArg;
    }
    let runtime = &*runtime;
    let rust_hooks = if hooks.is_null() {
        ThreadHostHooks::default()
    } else {
        let h = *hooks;
        ThreadHostHooks {
            spawn_fn: h.spawn_fn,
            join_fn: h.join_fn,
            detach_fn: h.detach_fn,
            current_tid_fn: h.current_tid_fn,
            current_errno_fn: h.current_errno_fn,
            current_dtv_fn: h.current_dtv_fn,
            exit_thread_fn: h.exit_thread_fn,
            call_sysv_fn: h.call_sysv_fn,
            user_ctx: h.user_ctx,
        }
    };
    runtime.sync.set_host_hooks(rust_hooks, enable_threads);
    YoteiStatus::Ok
}

/// Fase 7: configura el timeout cooperativo (`--timeout-ms`, 0 = sin timeout)
/// y reinicia el cronometro de la sonda.
///
/// # Safety
/// `runtime` debe ser un handle valido.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_set_timeout_ms(
    runtime: *mut YoteiRuntime,
    timeout_ms: u64,
) -> YoteiStatus {
    if runtime.is_null() {
        return YoteiStatus::InvalidArg;
    }
    let runtime = &*runtime;
    runtime.sync.reset_probe_timing(timeout_ms);
    YoteiStatus::Ok
}

/// Fase 9: configura el objetivo de flips VideoOut (`--target-flips`, 0 = sin limite)
/// para detener cooperativamente la sonda al alcanzar el frame deseado.
///
/// # Safety
/// `runtime` debe ser un handle valido.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_set_target_flips(
    runtime: *mut YoteiRuntime,
    target_flips: u64,
) -> YoteiStatus {
    if runtime.is_null() {
        return YoteiStatus::InvalidArg;
    }
    let runtime = &*runtime;
    let mut disp = runtime.dispatcher.lock().unwrap_or_else(|e| e.into_inner());
    disp.state.target_flips = target_flips;
    disp.state.target_flips_reached = false;
    YoteiStatus::Ok
}

/// Fase 26: habilita o deshabilita el limitador cooperativo VSync (`16_000 us`) en `VideoOut`.
/// Debe activarse solo en `--boot-window` interactivo (nunca en `--boot-probe` o `--boot-window-smoke`).
///
/// # Safety
/// `runtime` debe ser un handle valido.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_set_interactive_vsync_pacing(
    runtime: *mut YoteiRuntime,
    enabled: bool,
) -> YoteiStatus {
    if runtime.is_null() {
        return YoteiStatus::InvalidArg;
    }
    let runtime = &*runtime;
    let mut disp = runtime.dispatcher.lock().unwrap_or_else(|e| e.into_inner());
    disp.state.interactive_vsync_pacing = enabled;
    YoteiStatus::Ok
}

/// Fase 7: solicita apagado cooperativo inmediato y despierta todos los hilos dormidos
/// en primitivas de sincronizacion (`mutex`, `condvar`, `rwlock`, `eflag`, `sema`).
///
/// # Safety
/// `runtime` debe ser un handle valido.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_request_stop(runtime: *mut YoteiRuntime) -> YoteiStatus {
    if runtime.is_null() {
        return YoteiStatus::InvalidArg;
    }
    let runtime = &*runtime;
    runtime.sync.request_stop();
    YoteiStatus::Ok
}

/// Fase 7: consulta sin bloquear si `stop_requested` esta activo o expiro `--timeout-ms`.
///
/// # Safety
/// `runtime` y `out_stopped` deben ser validos.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_is_stop_requested(
    runtime: *mut YoteiRuntime,
    out_stopped: *mut bool,
) -> YoteiStatus {
    if runtime.is_null() || out_stopped.is_null() {
        return YoteiStatus::InvalidArg;
    }
    let runtime = &*runtime;
    *out_stopped = runtime.sync.should_stop();
    YoteiStatus::Ok
}

/// Fase 4/7: `true` si se alcanzo `max_hle_calls`, bucle sin progreso o parada cooperativa.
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
    let runtime = &*runtime;
    // Fase 11: consulta 100% lock-free para evitar doble adquisicion de `Mutex<HleDispatcher>`
    // tras cada despacho HLE en `jmprel_slot_bridge`.
    *out_reached =
        runtime.sync.should_stop() || runtime.sync.hle_limit_reached.load(Ordering::Acquire);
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
    let runtime = &*runtime;
    let disp = runtime.dispatcher.lock().unwrap_or_else(|e| e.into_inner());
    *out_count = disp.state.slot_trace_detailed.len() as u32;
    YoteiStatus::Ok
}

/// Fase 4/7: copia una entrada de la traza HLE detallada por indice (0..count-1).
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
    let runtime = &*runtime;
    let disp = runtime.dispatcher.lock().unwrap_or_else(|e| e.into_inner());
    let Some(entry) = disp.state.slot_trace_detailed.get(index as usize) else {
        return YoteiStatus::InvalidArg;
    };
    let mut out = YoteiSlotTraceEntry {
        call_seq: entry.call_seq,
        guest_tid: entry.guest_tid,
        slot_index: entry.slot_index,
        used_fallback: entry.used_fallback,
        is_implemented: entry.is_implemented,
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

/// Fase 7: numero de hilos invitados distintos con despachos HLE registrados.
///
/// # Safety
/// `runtime` y `out_count` deben ser validos.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_per_thread_dispatch_count(
    runtime: *mut YoteiRuntime,
    out_count: *mut u32,
) -> YoteiStatus {
    if runtime.is_null() || out_count.is_null() {
        return YoteiStatus::InvalidArg;
    }
    let runtime = &*runtime;
    let disp = runtime.dispatcher.lock().unwrap_or_else(|e| e.into_inner());
    *out_count = disp.state.per_thread_dispatches.len() as u32;
    YoteiStatus::Ok
}

/// Fase 7: consulta el par `(guest_tid, dispatches)` del hilo `index`.
///
/// # Safety
/// Todos los punteros deben ser validos.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_per_thread_dispatch_entry(
    runtime: *mut YoteiRuntime,
    index: u32,
    out_tid: *mut u64,
    out_calls: *mut u64,
) -> YoteiStatus {
    if runtime.is_null() || out_tid.is_null() || out_calls.is_null() {
        return YoteiStatus::InvalidArg;
    }
    let runtime = &*runtime;
    let disp = runtime.dispatcher.lock().unwrap_or_else(|e| e.into_inner());
    let Some((&tid, &calls)) = disp.state.per_thread_dispatches.iter().nth(index as usize) else {
        return YoteiStatus::InvalidArg;
    };
    *out_tid = tid;
    *out_calls = calls;
    YoteiStatus::Ok
}

/// Fase 8: numero de rutas unicas abiertas/resueltas bajo `/app0/` (VFS + APR).
///
/// # Safety
/// `runtime` y `out_count` deben ser validos.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_vfs_opened_path_count(
    runtime: *mut YoteiRuntime,
    out_count: *mut u32,
) -> YoteiStatus {
    if runtime.is_null() || out_count.is_null() {
        return YoteiStatus::InvalidArg;
    }
    let runtime = &*runtime;
    let disp = runtime.dispatcher.lock().unwrap_or_else(|e| e.into_inner());
    *out_count = disp.state.vfs.unique_opened_paths_len() as u32;
    YoteiStatus::Ok
}

/// Fase 8: copia en `out_buf` (UTF-8 NUL-terminado) la ruta unica `index` abierta en `/app0/`.
///
/// # Safety
/// `runtime` y `out_buf` deben ser validos con capacidad `buf_len >= 1`.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_vfs_opened_path_entry(
    runtime: *mut YoteiRuntime,
    index: u32,
    out_buf: *mut c_char,
    buf_len: usize,
) -> YoteiStatus {
    if runtime.is_null() || out_buf.is_null() || buf_len == 0 {
        return YoteiStatus::InvalidArg;
    }
    let runtime = &*runtime;
    let disp = runtime.dispatcher.lock().unwrap_or_else(|e| e.into_inner());
    let Some(path) = disp.state.vfs.unique_opened_path_at(index as usize) else {
        return YoteiStatus::InvalidArg;
    };
    let slice = std::slice::from_raw_parts_mut(out_buf, buf_len);
    for b in slice.iter_mut() {
        *b = 0;
    }
    copy_str_to_c_buf(slice, &path);
    YoteiStatus::Ok
}

/// Fase 6: numero de NIDs unicos sin implementar (fallbacks o stubs `implemented == false`)
/// invocados en la sonda actual.
///
/// # Safety
/// `runtime` debe ser un handle valido y `out_count` escribible.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_unimplemented_summary_count(
    runtime: *mut YoteiRuntime,
    out_count: *mut u32,
) -> YoteiStatus {
    if runtime.is_null() || out_count.is_null() {
        return YoteiStatus::InvalidArg;
    }
    let runtime = &*runtime;
    let disp = runtime.dispatcher.lock().unwrap_or_else(|e| e.into_inner());
    *out_count = disp.state.unimplemented_calls.len() as u32;
    YoteiStatus::Ok
}

/// Fase 6: copia la entrada `index` (ordenada por conteo descendente) del resumen de
/// fallbacks y stubs no implementados invocados en la sonda actual.
///
/// # Safety
/// `runtime` debe ser un handle valido y `out_entry` escribible.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_unimplemented_summary_entry(
    runtime: *mut YoteiRuntime,
    index: u32,
    out_entry: *mut YoteiNidUsageSummary,
) -> YoteiStatus {
    if runtime.is_null() || out_entry.is_null() {
        return YoteiStatus::InvalidArg;
    }
    let runtime = &*runtime;
    let disp = runtime.dispatcher.lock().unwrap_or_else(|e| e.into_inner());
    let summary = disp.unimplemented_summary();
    let Some(item) = summary.get(index as usize) else {
        return YoteiStatus::InvalidArg;
    };
    let mut out = YoteiNidUsageSummary {
        count: item.count,
        known_in_table: item.known_in_table,
        implemented: item.implemented,
        module_utf8: [0; 32],
        nid_utf8: [0; 32],
        symbol_utf8: [0; 64],
    };
    copy_str_to_c_buf(&mut out.module_utf8, &item.module);
    copy_str_to_c_buf(&mut out.nid_utf8, &item.nid);
    copy_str_to_c_buf(&mut out.symbol_utf8, &item.symbol_name);
    *out_entry = out;
    YoteiStatus::Ok
}

/// Fase 6: numero de NIDs distintos presentes en el histograma de la sonda actual.
///
/// # Safety
/// `runtime` debe ser un handle valido y `out_count` escribible.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_nid_histogram_count(
    runtime: *mut YoteiRuntime,
    out_count: *mut u32,
) -> YoteiStatus {
    if runtime.is_null() || out_count.is_null() {
        return YoteiStatus::InvalidArg;
    }
    let runtime = &*runtime;
    let disp = runtime.dispatcher.lock().unwrap_or_else(|e| e.into_inner());
    *out_count = disp.nid_histogram().len() as u32;
    YoteiStatus::Ok
}

/// Fase 6: copia la entrada `index` del histograma de NIDs mas invocados (orden descendente).
///
/// # Safety
/// `runtime` debe ser un handle valido y `out_entry` escribible.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_nid_histogram_entry(
    runtime: *mut YoteiRuntime,
    index: u32,
    out_entry: *mut YoteiNidUsageSummary,
) -> YoteiStatus {
    if runtime.is_null() || out_entry.is_null() {
        return YoteiStatus::InvalidArg;
    }
    let runtime = &*runtime;
    let disp = runtime.dispatcher.lock().unwrap_or_else(|e| e.into_inner());
    let hist = disp.nid_histogram();
    let Some(item) = hist.get(index as usize) else {
        return YoteiStatus::InvalidArg;
    };
    let mut out = YoteiNidUsageSummary {
        count: item.count,
        known_in_table: item.known_in_table,
        implemented: item.implemented,
        module_utf8: [0; 32],
        nid_utf8: [0; 32],
        symbol_utf8: [0; 64],
    };
    copy_str_to_c_buf(&mut out.module_utf8, &item.module);
    copy_str_to_c_buf(&mut out.nid_utf8, &item.nid);
    copy_str_to_c_buf(&mut out.symbol_utf8, &item.symbol_name);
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
    // Referencia compartida inmutable: multiples hilos invitados pueden despachar
    // concurrentemente sin alias `&mut`, serializando solo el acceso a `HleDispatcher`
    // y soltando el lock antes de cualquier espera bloqueante.
    let runtime = &*runtime;
    let Some(img) = runtime.mapped_image.as_ref() else {
        return YoteiStatus::NotFound;
    };
    let Some(slot) = img.jmprel_slots().get(slot_index as usize) else {
        return YoteiStatus::InvalidArg;
    };
    let args: &[u64] = if args6.is_null() || arg_count == 0 {
        &[]
    } else {
        std::slice::from_raw_parts(args6, arg_count)
    };
    if let Some(fast_val) = HleDispatcher::try_fast_path_concurrent(
        &runtime.sync,
        &runtime.audio_out2_state,
        &runtime.ajm_state,
        &slot.module,
        &slot.nid,
        args,
    ) {
        *out_value = fast_val;
        return YoteiStatus::Ok;
    }
    let outcome = HleDispatcher::dispatch_slot_concurrent(
        &runtime.dispatcher,
        slot_index,
        &slot.module,
        &slot.nid,
        args,
    );
    *out_value = outcome.value;
    YoteiStatus::Ok
}

/// Fase 4/7: rellena un reporte plano del estado de la sonda de arranque
/// (punto de entrada absoluto, TLS, slots vivos, despachos, VFS, hilos y sync).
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
    let runtime = &*runtime;
    let Some(img) = runtime.mapped_image.as_ref() else {
        *out_report = YoteiBootProbeReport::default();
        return YoteiStatus::NotFound;
    };
    let (audio_out2_contexts, audio_out2_ports, audio_out2_pushes, audio_out2_advances) = {
        let audio = runtime.audio_out2_state.lock().unwrap_or_else(|e| e.into_inner());
        (
            audio.contexts_created_total,
            audio.ports_created_total,
            audio.pushes_total,
            audio.advances_total,
        )
    };
    let disp = runtime.dispatcher.lock().unwrap_or_else(|e| e.into_inner());
    let heap_stats = disp.state.guest_heap.stats;
    *out_report = YoteiBootProbeReport {
        entry_point_absolute: img.entry_point_absolute(),
        tls_init_bytes: img.tls_init_data().len() as u32,
        tls_memsz: img.tls_memsz(),
        tls_align: img.tls_align(),
        jmprel_slots_live: img.jmprel_slots().len() as u32,
        hle_dispatches: disp.total_dispatches(),
        slot_trace_entries: disp.state.slot_trace.len() as u32,
        hle_call_limit_reached: disp.state.hle_call_limit_reached,
        hle_loop_detected: disp.state.loop_detected,
        hle_fallbacks: disp.state.fallback_dispatches,
        guest_heap_active_allocs: heap_stats.active_allocs,
        guest_heap_bytes_in_use: heap_stats.bytes_in_use,
        guest_heap_arenas: heap_stats.arena_count,
        guest_heap_mmap_count: heap_stats.mmap_count,
        libc_lle_loaded: runtime.libc_module.is_some(),
        libc_tls_memsz: runtime
            .libc_module
            .as_ref()
            .map(|m| m.tls_memsz())
            .unwrap_or(0),
        libc_module_id: runtime
            .libc_module
            .as_ref()
            .map(|m| m.module_id())
            .unwrap_or(0),
        vfs_opens_ok: disp.state.vfs.opens_ok(),
        vfs_opens_not_found: disp.state.vfs.opens_not_found(),
        vfs_writes_rejected: disp.state.vfs.stats.writes_rejected,
        vfs_bytes_read: disp.state.vfs.total_bytes_read(),
        spawned_thread_requests: disp.state.spawned_thread_requests,
        hle_timeout_reached: disp.state.timeout_reached,
        real_threads_spawned: runtime.sync.real_threads_spawned.load(Ordering::Relaxed),
        real_threads_joined: runtime.sync.real_threads_joined.load(Ordering::Relaxed),
        sync_mutex_locks: runtime.sync.mutex_locks_total.load(Ordering::Relaxed),
        sync_cond_waits: runtime.sync.cond_waits_total.load(Ordering::Relaxed),
        sync_eflag_waits: runtime.sync.eflag_waits_total.load(Ordering::Relaxed),
        sync_sema_waits: runtime.sync.sema_waits_total.load(Ordering::Relaxed),
        sync_sleeps: runtime.sync.sleeps_total.load(Ordering::Relaxed),
        vfs_last_path_utf8: {
            let mut buf = [0 as c_char; 128];
            if let Some(p) = disp.state.vfs.last_opened_guest_path() {
                copy_str_to_c_buf(&mut buf, &p);
            }
            buf
        },
        vfs_unique_paths_count: disp.state.vfs.unique_opened_paths_len() as u32,
        video_out_ports_opened: disp.state.video_out.ports_opened_total,
        video_out_register_buffers_calls: disp.state.video_out.register_buffers_calls,
        video_out_registered_buffers: disp.state.video_out.registered_buffers_total,
        video_out_flips: disp.state.video_out.submits_flip_total,
        video_out_last_width: disp.state.video_out.last_registered_width,
        video_out_last_height: disp.state.video_out.last_registered_height,
        agc_config_entries: disp.state.agc.config_table_entries,
        agc_shaders_created: disp.state.agc.shaders_created,
        agc_dcb_submits: disp.state.agc.dcb_submits,
        agc_acb_submits: disp.state.agc.acb_submits,
        agc_cmd_bytes: disp.state.agc.total_cmd_bytes,
        agc_pm4_packets: disp.state.agc.pm4_packets_parsed,
        agc_suspend_points: disp.state.agc.suspend_points,
        audio_out2_contexts,
        audio_out2_ports,
        audio_out2_pushes,
        audio_out2_advances,
        target_flips_reached: disp.state.target_flips_reached,
    };
    YoteiStatus::Ok
}

/// Fase 9: devuelve la telemetria completa del decodificador y maquina de estados PM4 Type-3.
///
/// # Safety
/// `runtime` y `out_report` deben ser punteros validos.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_pm4_report(
    runtime: *mut YoteiRuntime,
    out_report: *mut YoteiPm4Report,
) -> YoteiStatus {
    if runtime.is_null() || out_report.is_null() {
        return YoteiStatus::InvalidArg;
    }
    let runtime = &*runtime;
    let disp = runtime.dispatcher.lock().unwrap_or_else(|e| e.into_inner());
    let pm4 = &disp.state.agc.pm4;
    let (has_clear_color, clear_rgba) = match pm4.last_clear_rgba {
        Some(c) => (true, c),
        None => (false, [0.0, 0.0, 0.0, 1.0]),
    };
    *out_report = YoteiPm4Report {
        total_packets: pm4.total_packets,
        type3_packets: pm4.type3_packets,
        type0_packets: pm4.type0_packets,
        type2_packets: pm4.type2_packets,
        nop_packets: pm4.nop_packets,
        ib_followed: pm4.ib_followed,
        set_context_reg_pkts: pm4.set_context_reg_pkts,
        set_sh_reg_pkts: pm4.set_sh_reg_pkts,
        set_uconfig_reg_pkts: pm4.set_uconfig_reg_pkts,
        set_config_reg_pkts: pm4.set_config_reg_pkts,
        release_mem_pkts: pm4.release_mem_pkts,
        write_data_pkts: pm4.write_data_pkts,
        copy_data_pkts: pm4.copy_data_pkts,
        dma_fill_pkts: pm4.dma_fill_pkts,
        dma_copy_pkts: pm4.dma_copy_pkts,
        draw_count: pm4.draw_count,
        dispatch_count: pm4.dispatch_count,
        matched_shader_draws: pm4.matched_shader_draws,
        matched_shader_dispatches: pm4.matched_shader_dispatches,
        unique_context_regs: pm4.unique_context_reg_count(),
        unique_sh_regs: pm4.unique_sh_reg_count(),
        unique_uconfig_regs: pm4.unique_uconfig_reg_count(),
        last_cb0_base: pm4.last_cb0_base,
        last_cb0_width: pm4.last_cb0_width,
        last_cb0_height: pm4.last_cb0_height,
        last_vs_pgm: pm4.last_vs_pgm,
        last_ps_pgm: pm4.last_ps_pgm,
        last_cs_pgm: pm4.last_cs_pgm,
        has_clear_color,
        clear_rgba,
        vsharp_decoded_total: pm4.vsharp_decoded_total,
        tsharp_decoded_total: pm4.tsharp_decoded_total,
        ssharp_decoded_total: pm4.ssharp_decoded_total,
        srt_ptrs_followed_total: pm4.srt_ptrs_followed_total,
        draws_with_descriptors: pm4.draws_with_descriptors,
        dispatches_with_descriptors: pm4.dispatches_with_descriptors,
        last_primitive_type: pm4.last_primitive_type,
        last_vsharp_addr: pm4.last_vsharp.map(|v| v.base_addr).unwrap_or(0),
        last_vsharp_size: pm4.last_vsharp.map(|v| v.byte_size()).unwrap_or(0),
        last_vsharp_stride: pm4.last_vsharp.map(|v| v.stride).unwrap_or(0),
        last_tsharp_addr: pm4.last_tsharp.map(|t| t.base_addr).unwrap_or(0),
        last_tsharp_width: pm4.last_tsharp.map(|t| t.width).unwrap_or(0),
        last_tsharp_height: pm4.last_tsharp.map(|t| t.height).unwrap_or(0),
        last_tsharp_format: pm4.last_tsharp.map(|t| t.format).unwrap_or(0),
        last_ssharp_mag_filter: pm4.last_ssharp.map(|s| s.mag_filter).unwrap_or(0),
        last_ssharp_min_filter: pm4.last_ssharp.map(|s| s.min_filter).unwrap_or(0),
        db_clear_hits: pm4.db_clear_hits,
    };
    YoteiStatus::Ok
}

/// Fase 9: devuelve el numero de opcodes PM4 Type-3 distintos observados en los command buffers.
///
/// # Safety
/// `runtime` y `out_count` deben ser punteros validos.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_pm4_opcode_count(
    runtime: *mut YoteiRuntime,
    out_count: *mut u32,
) -> YoteiStatus {
    if runtime.is_null() || out_count.is_null() {
        return YoteiStatus::InvalidArg;
    }
    let runtime = &*runtime;
    let disp = runtime.dispatcher.lock().unwrap_or_else(|e| e.into_inner());
    *out_count = disp.state.agc.pm4.opcode_histogram.len() as u32;
    YoteiStatus::Ok
}

/// Fase 9: devuelve la entrada `index` del histograma de opcodes PM4 ordenado por frecuencia.
///
/// # Safety
/// `runtime` y `out_entry` deben ser punteros validos.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_pm4_opcode_entry(
    runtime: *mut YoteiRuntime,
    index: u32,
    out_entry: *mut YoteiPm4OpcodeEntry,
) -> YoteiStatus {
    if runtime.is_null() || out_entry.is_null() {
        return YoteiStatus::InvalidArg;
    }
    let runtime = &*runtime;
    let disp = runtime.dispatcher.lock().unwrap_or_else(|e| e.into_inner());
    let hist = disp.state.agc.pm4.sorted_opcode_histogram();
    let Some(&(opcode, count, name)) = hist.get(index as usize) else {
        *out_entry = YoteiPm4OpcodeEntry::default();
        return YoteiStatus::NotFound;
    };
    let mut entry = YoteiPm4OpcodeEntry {
        opcode,
        count,
        name_utf8: [0; 32],
    };
    copy_str_to_c_buf(&mut entry.name_utf8, name);
    *out_entry = entry;
    YoteiStatus::Ok
}

fn map_tsharp_arrays(
    slots: &[Option<yotei_hle::pm4::Rdna2ImageDesc>; 8],
) -> ([u64; 8], [u32; 8], [u32; 8], [u16; 8]) {
    let mut addrs = [0u64; 8];
    let mut widths = [0u32; 8];
    let mut heights = [0u32; 8];
    let mut formats = [0u16; 8];
    for (i, slot) in slots.iter().enumerate() {
        if let Some(t) = slot {
            addrs[i] = t.base_addr;
            widths[i] = t.width;
            heights[i] = t.height;
            formats[i] = t.format;
        }
    }
    (addrs, widths, heights, formats)
}

fn map_pm4_draw_event(ev: &yotei_hle::pm4::Pm4DrawEvent) -> YoteiPm4DrawEvent {
    let (tsharp_addrs, tsharp_widths, tsharp_heights, tsharp_formats) =
        map_tsharp_arrays(&ev.tsharps);
    YoteiPm4DrawEvent {
        draw_seq: ev.draw_seq,
        op_seq: ev.op_seq,
        submit_seq: ev.submit_seq,
        opcode: ev.opcode,
        matched_vs_shader: ev.matched_vs_shader,
        matched_ps_shader: ev.matched_ps_shader,
        blend_enable: ev.blend_enable,
        cb0_blend_control: ev.cb0_blend_control,
        cb_blend_controls: ev.cb_blend_controls,
        cb_blend_constants: ev.cb_blend_constants,
        cb0_color_write_mask: ev.cb0_color_write_mask,
        cull_mode: ev.cull_mode,
        front_face_cw: ev.front_face_cw,
        vport_y_flip: ev.vport_y_flip,
        has_vport: ev.has_vport,
        vport_xscale: ev.vport_xscale,
        vport_xoffset: ev.vport_xoffset,
        vport_yscale: ev.vport_yscale,
        vport_yoffset: ev.vport_yoffset,
        has_vport_z: ev.has_vport_z,
        vport_zscale: ev.vport_zscale,
        vport_zoffset: ev.vport_zoffset,
        pa_clip_cntl: ev.pa_clip_cntl,
        has_scissor: ev.has_scissor,
        scissor_tl_x: ev.scissor_tl_x,
        scissor_tl_y: ev.scissor_tl_y,
        scissor_br_x: ev.scissor_br_x,
        scissor_br_y: ev.scissor_br_y,
        cb0_cleared_before: ev.cb0_cleared_before,
        count: ev.count,
        instance_count: ev.instance_count,
        is_indexed: ev.is_indexed,
        index_type: ev.index_type,
        index_base: ev.index_base,
        index_buffer_size: ev.index_buffer_size,
        is_indirect: ev.is_indirect,
        is_multi_indirect: ev.is_multi_indirect,
        indirect_addr: ev.indirect_addr,
        indirect_args: ev.indirect_args,
        indirect_draw_count: ev.indirect_draw_count,
        indirect_stride: ev.indirect_stride,
        indirect_count_indirect: ev.indirect_count_indirect,
        indirect_count_addr: ev.indirect_count_addr,
        cb0_base: ev.cb0_base,
        cb0_width: ev.cb0_width,
        cb0_height: ev.cb0_height,
        vs_pgm: ev.vs_pgm,
        ps_pgm: ev.ps_pgm,
        gs_pgm: ev.gs_pgm,
        hs_pgm: ev.hs_pgm,
        vs_srt_ptr: ev.vs_srt_ptr,
        ps_srt_ptr: ev.ps_srt_ptr,
        primitive_type: ev.primitive_type,
        vsharp_count: ev.vsharp_count,
        tsharp_count: ev.tsharp_count,
        ssharp_count: ev.ssharp_count,
        srt_ptrs_followed: ev.srt_ptrs_followed,
        primary_vsharp_addr: ev.primary_vsharp.map(|v| v.base_addr).unwrap_or(0),
        primary_vsharp_size: ev.primary_vsharp.map(|v| v.byte_size()).unwrap_or(0),
        vs_vsharp_addrs: ev.vs_ud_vsharps.map(|opt| opt.map(|v| v.base_addr).unwrap_or(0)),
        vs_vsharp_sizes: ev.vs_ud_vsharps.map(|opt| opt.map(|v| v.byte_size()).unwrap_or(0)),
        vs_ud: ev.vs_ud,
        ps_ud: ev.ps_ud,
        primary_tsharp_addr: ev.primary_tsharp.map(|t| t.base_addr).unwrap_or(0),
        primary_tsharp_width: ev.primary_tsharp.map(|t| t.width).unwrap_or(0),
        primary_tsharp_height: ev.primary_tsharp.map(|t| t.height).unwrap_or(0),
        primary_tsharp_format: ev.primary_tsharp.map(|t| t.format).unwrap_or(0),
        tsharp_slot_count: u32::from(ev.tsharp_slot_count),
        tsharp_addrs,
        tsharp_widths,
        tsharp_heights,
        tsharp_formats,
        // Fase 22 (Bloque 1): productores MRT/DB_Z crudos (solo traza).
        cb_bases: ev.cb_bases,
        cb_infos: ev.cb_infos,
        cb_widths: ev.cb_widths,
        cb_heights: ev.cb_heights,
        cb_target_mask: ev.cb_target_mask,
        cb_shader_mask: ev.cb_shader_mask,
        cb_color_control: ev.cb_color_control,
        db_z_read_base: ev.db_z_read_base,
        db_z_write_base: ev.db_z_write_base,
        db_stencil_read_base: ev.db_stencil_read_base,
        db_stencil_write_base: ev.db_stencil_write_base,
        db_htile_base: ev.db_htile_base,
        db_z_info: ev.db_z_info,
        db_stencil_info: ev.db_stencil_info,
        db_depth_clear: ev.db_depth_clear,
        db_stencil_clear: ev.db_stencil_clear,
        db_depth_control: ev.db_depth_control,
        db_stencil_control: ev.db_stencil_control,
        db_stencil_ref_mask: ev.db_stencil_ref_mask,
        db_stencil_ref_mask_bf: ev.db_stencil_ref_mask_bf,
        db_shader_control: ev.db_shader_control,
        db_width: ev.db_width,
        db_height: ev.db_height,
        db_clear_mask: ev.db_clear_mask,
    }
}

fn map_pm4_dispatch_event(ev: &yotei_hle::pm4::Pm4DispatchEvent) -> YoteiPm4DispatchEvent {
    let (tsharp_addrs, tsharp_widths, tsharp_heights, tsharp_formats) =
        map_tsharp_arrays(&ev.tsharps);
    YoteiPm4DispatchEvent {
        dispatch_seq: ev.dispatch_seq,
        op_seq: ev.op_seq,
        submit_seq: ev.submit_seq,
        is_async_compute: ev.is_async_compute,
        opcode: ev.opcode,
        is_indirect: ev.is_indirect,
        matched_cs_shader: ev.matched_cs_shader,
        indirect_addr: ev.indirect_addr,
        groups_x: ev.groups_x,
        groups_y: ev.groups_y,
        groups_z: ev.groups_z,
        threads_x: ev.threads_x,
        threads_y: ev.threads_y,
        threads_z: ev.threads_z,
        compute_pgm_rsrc2: ev.compute_pgm_rsrc2,
        cs_pgm: ev.cs_pgm,
        cs_srt_ptr: ev.cs_srt_ptr,
        user_data_head: ev.user_data_head,
        cs_ud: ev.cs_ud,
        vsharp_count: ev.vsharp_count,
        tsharp_count: ev.tsharp_count,
        ssharp_count: ev.ssharp_count,
        srt_ptrs_followed: ev.srt_ptrs_followed,
        primary_vsharp_addr: ev.primary_vsharp.map(|v| v.base_addr).unwrap_or(0),
        primary_vsharp_size: ev.primary_vsharp.map(|v| v.byte_size()).unwrap_or(0),
        primary_tsharp_addr: ev.primary_tsharp.map(|t| t.base_addr).unwrap_or(0),
        primary_tsharp_width: ev.primary_tsharp.map(|t| t.width).unwrap_or(0),
        primary_tsharp_height: ev.primary_tsharp.map(|t| t.height).unwrap_or(0),
        tsharp_slot_count: u32::from(ev.tsharp_slot_count),
        tsharp_addrs,
        tsharp_widths,
        tsharp_heights,
        tsharp_formats,
    }
}

/// Fase 19: operacion GDS ordenada (`DMA_DATA` fill/copy) para ejecutarse en GPU por `op_seq`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct YoteiPm4GdsOp {
    pub op_seq: u64,
    pub kind: u8,
    /// Fase 32 (Bloque C): bit 0 = `1` si `mem_va` pertenece a `indirect_page_hints`.
    pub flags: u8,
    pub src_gds_off: u32,
    pub dst_gds_off: u32,
    pub src_mem_va: u64,
    pub mem_va: u64,
    pub size_bytes: u32,
    pub fill_value: u32,
    pub inline_len: u32,
    pub inline_data: [u8; 256],
}

impl Default for YoteiPm4GdsOp {
    fn default() -> Self {
        Self {
            op_seq: 0,
            kind: 0,
            flags: 0,
            src_gds_off: 0,
            dst_gds_off: 0,
            src_mem_va: 0,
            mem_va: 0,
            size_bytes: 0,
            fill_value: 0,
            inline_len: 0,
            inline_data: [0u8; 256],
        }
    }
}

/// Fase 11/15: devuelve el ultimo evento `DRAW_*` PM4 capturado (o `NotFound` si aun no hay draws).
///
/// # Safety
/// `runtime` y `out_draw` deben ser punteros validos.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_pm4_last_draw(
    runtime: *mut YoteiRuntime,
    out_draw: *mut YoteiPm4DrawEvent,
) -> YoteiStatus {
    if runtime.is_null() || out_draw.is_null() {
        return YoteiStatus::InvalidArg;
    }
    let runtime = &*runtime;
    let disp = runtime.dispatcher.lock().unwrap_or_else(|e| e.into_inner());
    let Some(ev) = disp.state.agc.pm4.recent_draws.back() else {
        *out_draw = YoteiPm4DrawEvent::default();
        return YoteiStatus::NotFound;
    };
    *out_draw = map_pm4_draw_event(ev);
    YoteiStatus::Ok
}

/// Fase 15: drena en orden cronologico todos los eventos `DRAW_*` con `draw_seq > after_seq`
/// (hasta `max_count`) para acumular multiples draws por frame sobre `CB0` sin perder intermedios.
///
/// # Safety
/// `runtime`, `out_draws` y `out_count` deben ser punteros validos.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_pm4_drain_draws(
    runtime: *mut YoteiRuntime,
    after_seq: u64,
    out_draws: *mut YoteiPm4DrawEvent,
    max_count: u32,
    out_count: *mut u32,
) -> YoteiStatus {
    if runtime.is_null() || out_draws.is_null() || out_count.is_null() || max_count == 0 {
        return YoteiStatus::InvalidArg;
    }
    *out_count = 0;
    let runtime = &*runtime;
    let mut disp = runtime.dispatcher.lock().unwrap_or_else(|e| e.into_inner());
    let dst = std::slice::from_raw_parts_mut(out_draws, max_count as usize);
    let mut written = 0usize;
    let mut max_seq = disp.state.agc.pm4.last_drained_draw_seq;
    for ev in &disp.state.agc.pm4.recent_draws {
        if ev.draw_seq > after_seq {
            if written >= dst.len() {
                break;
            }
            dst[written] = map_pm4_draw_event(ev);
            if ev.draw_seq > max_seq {
                max_seq = ev.draw_seq;
            }
            written += 1;
        }
    }
    // Fase 21: registrar hasta que draw_seq fue drenado para distinguir expulsiones reales.
    disp.state.agc.pm4.last_drained_draw_seq = max_seq;
    *out_count = written as u32;
    YoteiStatus::Ok
}

/// Fase 11/12/15: devuelve el ultimo evento `DISPATCH_*` PM4 capturado (o `NotFound` si aun no hay dispatches).
///
/// # Safety
/// `runtime` y `out_dispatch` deben ser punteros validos.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_pm4_last_dispatch(
    runtime: *mut YoteiRuntime,
    out_dispatch: *mut YoteiPm4DispatchEvent,
) -> YoteiStatus {
    if runtime.is_null() || out_dispatch.is_null() {
        return YoteiStatus::InvalidArg;
    }
    let runtime = &*runtime;
    let disp = runtime.dispatcher.lock().unwrap_or_else(|e| e.into_inner());
    let Some(ev) = disp.state.agc.pm4.recent_dispatches.back() else {
        *out_dispatch = YoteiPm4DispatchEvent::default();
        return YoteiStatus::NotFound;
    };
    *out_dispatch = map_pm4_dispatch_event(ev);
    YoteiStatus::Ok
}

/// Fase 15: drena en orden cronologico todos los eventos `DISPATCH_*` con `dispatch_seq > after_seq`
/// (hasta `max_count`) para encadenar Compute Shaders antes de los draws sobre `CB0`.
///
/// # Safety
/// `runtime`, `out_dispatches` y `out_count` deben ser punteros validos.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_pm4_drain_dispatches(
    runtime: *mut YoteiRuntime,
    after_seq: u64,
    out_dispatches: *mut YoteiPm4DispatchEvent,
    max_count: u32,
    out_count: *mut u32,
) -> YoteiStatus {
    if runtime.is_null() || out_dispatches.is_null() || out_count.is_null() || max_count == 0 {
        return YoteiStatus::InvalidArg;
    }
    *out_count = 0;
    let runtime = &*runtime;
    let mut disp = runtime.dispatcher.lock().unwrap_or_else(|e| e.into_inner());
    let dst = std::slice::from_raw_parts_mut(out_dispatches, max_count as usize);
    let mut written = 0usize;
    let mut max_seq = disp.state.agc.pm4.last_drained_dispatch_seq;
    for ev in &disp.state.agc.pm4.recent_dispatches {
        if ev.dispatch_seq > after_seq {
            if written >= dst.len() {
                break;
            }
            dst[written] = map_pm4_dispatch_event(ev);
            if ev.dispatch_seq > max_seq {
                max_seq = ev.dispatch_seq;
            }
            written += 1;
        }
    }
    // Fase 21: registrar hasta que dispatch_seq fue entregado para medir perdidas reales.
    disp.state.agc.pm4.last_drained_dispatch_seq = max_seq;
    *out_count = written as u32;
    YoteiStatus::Ok
}

/// Fase 20: drena eventos `DISPATCH_*` junto con sus snapshots inmutables SRT/`V#`
/// bajo el mismo lock de `HleDispatcher`, eliminando la carrera entre `drain` y `copy_snapshot`.
///
/// # Safety
/// Los punteros de salida deben ser validos; `dst_srt_flat` y `dst_vsharp_flat` deben tener
/// capacidad para `max_count * srt_stride` y `max_count * vsharp_stride` bytes respectivamente.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_pm4_drain_dispatches_with_snapshots(
    runtime: *mut YoteiRuntime,
    after_seq: u64,
    out_dispatches: *mut YoteiPm4DispatchEvent,
    max_count: u32,
    out_count: *mut u32,
    dst_srt_flat: *mut u8,
    srt_stride: usize,
    out_srt_lens: *mut usize,
    dst_vsharp_flat: *mut u8,
    vsharp_stride: usize,
    out_vsharp_lens: *mut usize,
    out_snap_ok: *mut u8,
    out_snap_misses: *mut u64,
) -> YoteiStatus {
    if runtime.is_null() || out_dispatches.is_null() || out_count.is_null() || max_count == 0 {
        return YoteiStatus::InvalidArg;
    }
    *out_count = 0;
    if !out_snap_misses.is_null() {
        *out_snap_misses = 0;
    }
    let runtime = &*runtime;
    let mut disp = runtime.dispatcher.lock().unwrap_or_else(|e| e.into_inner());
    let dst = std::slice::from_raw_parts_mut(out_dispatches, max_count as usize);
    let mut written = 0usize;
    let mut misses = 0u64;
    let mut max_seq = disp.state.agc.pm4.last_drained_dispatch_seq;
    for ev in &disp.state.agc.pm4.recent_dispatches {
        if ev.dispatch_seq > after_seq {
            if written >= dst.len() {
                break;
            }
            dst[written] = map_pm4_dispatch_event(ev);
            if ev.dispatch_seq > max_seq {
                max_seq = ev.dispatch_seq;
            }
            let srt_slice: &mut [u8] = if !dst_srt_flat.is_null() && srt_stride > 0 {
                std::slice::from_raw_parts_mut(dst_srt_flat.add(written * srt_stride), srt_stride)
            } else {
                &mut []
            };
            let v_slice: &mut [u8] = if !dst_vsharp_flat.is_null() && vsharp_stride > 0 {
                std::slice::from_raw_parts_mut(
                    dst_vsharp_flat.add(written * vsharp_stride),
                    vsharp_stride,
                )
            } else {
                &mut []
            };
            if let Some((slen, vlen)) =
                disp.state
                    .agc
                    .pm4
                    .copy_dispatch_snapshot(ev.dispatch_seq, srt_slice, v_slice)
            {
                if !out_srt_lens.is_null() {
                    *out_srt_lens.add(written) = slen;
                }
                if !out_vsharp_lens.is_null() {
                    *out_vsharp_lens.add(written) = vlen;
                }
                if !out_snap_ok.is_null() {
                    *out_snap_ok.add(written) = 1;
                }
            } else {
                if !out_srt_lens.is_null() {
                    *out_srt_lens.add(written) = 0;
                }
                if !out_vsharp_lens.is_null() {
                    *out_vsharp_lens.add(written) = 0;
                }
                if !out_snap_ok.is_null() {
                    *out_snap_ok.add(written) = 0;
                }
                misses = misses.saturating_add(1);
            }
            written += 1;
        }
    }
    // Fase 21: avanzar el cursor de drenaje bajo el mismo lock del snapshot atomico.
    disp.state.agc.pm4.last_drained_dispatch_seq = max_seq;
    *out_count = written as u32;
    if !out_snap_misses.is_null() {
        *out_snap_misses = misses;
    }
    YoteiStatus::Ok
}

/// Fase 20: devuelve el acumulado de eventos expulsados de los ring buffers PM4 (draws/dispatches/gds).
///
/// # Safety
/// `runtime` debe ser valido; los punteros de salida pueden ser nulos.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_pm4_drop_counts(
    runtime: *mut YoteiRuntime,
    out_draws_dropped: *mut u64,
    out_dispatches_dropped: *mut u64,
    out_gds_dropped: *mut u64,
) -> YoteiStatus {
    if runtime.is_null() {
        return YoteiStatus::InvalidArg;
    }
    let runtime = &*runtime;
    let disp = runtime.dispatcher.lock().unwrap_or_else(|e| e.into_inner());
    let pm4 = &disp.state.agc.pm4;
    if !out_draws_dropped.is_null() {
        *out_draws_dropped = pm4.draws_dropped;
    }
    if !out_dispatches_dropped.is_null() {
        *out_dispatches_dropped = pm4.dispatches_dropped;
    }
    if !out_gds_dropped.is_null() {
        *out_gds_dropped = pm4.gds_ops_dropped;
    }
    YoteiStatus::Ok
}

/// Fase 21: devuelve el acumulado de eventos expulsados antes de haber sido drenados por el consumidor.
///
/// # Safety
/// `runtime` debe ser valido; los punteros de salida pueden ser nulos.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_pm4_undrained_drop_counts(
    runtime: *mut YoteiRuntime,
    out_draws_dropped: *mut u64,
    out_dispatches_dropped: *mut u64,
    out_gds_dropped: *mut u64,
) -> YoteiStatus {
    if runtime.is_null() {
        return YoteiStatus::InvalidArg;
    }
    let runtime = &*runtime;
    let disp = runtime.dispatcher.lock().unwrap_or_else(|e| e.into_inner());
    let pm4 = &disp.state.agc.pm4;
    if !out_draws_dropped.is_null() {
        *out_draws_dropped = pm4.undrained_draws_dropped;
    }
    if !out_dispatches_dropped.is_null() {
        *out_dispatches_dropped = pm4.undrained_dispatches_dropped;
    }
    if !out_gds_dropped.is_null() {
        *out_gds_dropped = pm4.undrained_gds_ops_dropped;
    }
    YoteiStatus::Ok
}

#[inline]
fn map_pm4_gds_op(op: &yotei_hle::pm4::Pm4GdsOp) -> YoteiPm4GdsOp {
    YoteiPm4GdsOp {
        op_seq: op.op_seq,
        kind: op.kind,
        flags: op.flags,
        src_gds_off: op.src_gds_off,
        dst_gds_off: op.dst_gds_off,
        src_mem_va: op.src_mem_va,
        mem_va: op.mem_va,
        size_bytes: op.size_bytes,
        fill_value: op.fill_value,
        inline_len: op.inline_len,
        inline_data: op.inline_data,
    }
}

/// Fase 24: buffers provistos por el caller para `yotei_runtime_pm4_drain_batch`.
///
/// Cualquier cola con `max_* == 0` se omite y no restringe `cutoff_op_seq`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct YoteiPm4DrainBatchBuffers {
    pub after_dispatch_seq: u64,
    pub after_gds_op_seq: u64,
    pub after_draw_seq: u64,
    pub out_dispatches: *mut YoteiPm4DispatchEvent,
    pub max_dispatches: u32,
    pub dst_disp_srt_flat: *mut u8,
    pub disp_srt_stride: usize,
    pub out_disp_srt_lens: *mut usize,
    pub dst_disp_vsharp_flat: *mut u8,
    pub disp_vsharp_stride: usize,
    pub out_disp_vsharp_lens: *mut usize,
    pub out_disp_snap_ok: *mut u8,
    pub out_gds_ops: *mut YoteiPm4GdsOp,
    pub max_gds_ops: u32,
    pub out_draws: *mut YoteiPm4DrawEvent,
    pub max_draws: u32,
    pub dst_draw_srt_flat: *mut u8,
    pub draw_srt_stride: usize,
    pub out_draw_srt_lens: *mut usize,
    pub dst_draw_vsharp_flat: *mut u8,
    pub draw_vsharp_stride: usize,
    pub out_draw_vsharp_lens: *mut usize,
    pub dst_draw_vs_vsharps_flat: *mut u8,
    pub draw_vs_vsharp_stride: usize,
    pub out_draw_vs_vsharp_lens: *mut usize,
    pub dst_draw_index_flat: *mut u8,
    pub draw_index_stride: usize,
    pub out_draw_index_lens: *mut usize,
    pub dst_draw_extra_flat: *mut u8,
    pub draw_extra_stride: usize,
    pub out_draw_extra_lens: *mut usize,
    /// Fase 27: snapshot submit-time dedicado (hasta 32 KiB) del `V#` de vertices en `VS_SRT`.
    pub dst_draw_vs_srt_vb_flat: *mut u8,
    pub draw_vs_srt_vb_stride: usize,
    pub out_draw_vs_srt_vb_vas: *mut u64,
    pub out_draw_vs_srt_vb_lens: *mut usize,
    pub out_draw_snap_ok: *mut u8,
}

/// Fase 24/25/27: resultado del drenado atomico de las 3 colas PM4 bajo un unico lock.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct YoteiPm4DrainBatchResult {
    pub dispatch_count: u32,
    pub gds_count: u32,
    pub draw_count: u32,
    pub has_more: bool,
    /// Fase 27: `true` cuando el lote alcanzo exactamente un marcador `IT_NOP` `"FLIP"`.
    pub flip_reached: bool,
    pub flip_op_seq: u64,
    pub flip_fb_va: u64,
    pub disp_snap_misses: u64,
    pub draw_snap_misses: u64,
    pub last_dispatch_seq: u64,
    pub last_gds_op_seq: u64,
    pub last_draw_seq: u64,
    pub cutoff_op_seq: u64,
    pub dma_total_pkts: u64,
}

/// Fase 24/25: drena `dispatches` (+ snapshots), `gds_ops` y `draws` (+ snapshots) bajo un unico
/// lock de `HleDispatcher`, aplicando un corte coherente `cutoff_op_seq` cuando alguna cola activa
/// se llena para preservar el orden causal entre colas y evitar `snap_miss`.
///
/// # Safety
/// `runtime`, `req` y `out_result` deben ser punteros validos, alineados y no solapados. Cada
/// buffer `out_*` debe tener capacidad para `max_*` elementos cuando `max_* > 0` (`max_draws * 4`
/// para `out_draw_vs_vsharp_lens`). Los buffers de snapshots (`dst_*`, `out_*_lens`, `out_*_ok`)
/// son opcionales (pueden ser nulos); cuando un `dst_*_flat` no sea nulo y su `stride > 0`, debe
/// tener capacidad no solapada de al menos `max_* * stride` bytes (`max_draws * 4 * stride` para
/// `dst_draw_vs_vsharps_flat`), siempre `<= isize::MAX`.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_pm4_drain_batch(
    runtime: *mut YoteiRuntime,
    req: *const YoteiPm4DrainBatchBuffers,
    out_result: *mut YoteiPm4DrainBatchResult,
) -> YoteiStatus {
    if runtime.is_null() || req.is_null() || out_result.is_null() {
        return YoteiStatus::InvalidArg;
    }
    let r = &*req;
    let max_d = r.max_dispatches as usize;
    let max_g = r.max_gds_ops as usize;
    let max_dr = r.max_draws as usize;
    if (max_d > 0 && r.out_dispatches.is_null())
        || (max_g > 0 && r.out_gds_ops.is_null())
        || (max_dr > 0 && r.out_draws.is_null())
    {
        return YoteiStatus::InvalidArg;
    }
    if max_d > 0 {
        if !r.dst_disp_srt_flat.is_null()
            && r.disp_srt_stride > 0
            && max_d
                .checked_mul(r.disp_srt_stride)
                .map_or(true, |n| n > isize::MAX as usize)
        {
            return YoteiStatus::InvalidArg;
        }
        if !r.dst_disp_vsharp_flat.is_null()
            && r.disp_vsharp_stride > 0
            && max_d
                .checked_mul(r.disp_vsharp_stride)
                .map_or(true, |n| n > isize::MAX as usize)
        {
            return YoteiStatus::InvalidArg;
        }
    }
    if max_dr > 0 {
        if !r.dst_draw_srt_flat.is_null()
            && r.draw_srt_stride > 0
            && max_dr
                .checked_mul(r.draw_srt_stride)
                .map_or(true, |n| n > isize::MAX as usize)
        {
            return YoteiStatus::InvalidArg;
        }
        if !r.dst_draw_vsharp_flat.is_null()
            && r.draw_vsharp_stride > 0
            && max_dr
                .checked_mul(r.draw_vsharp_stride)
                .map_or(true, |n| n > isize::MAX as usize)
        {
            return YoteiStatus::InvalidArg;
        }
        if !r.dst_draw_vs_vsharps_flat.is_null()
            && r.draw_vs_vsharp_stride > 0
            && max_dr
                .checked_mul(4)
                .and_then(|n| n.checked_mul(r.draw_vs_vsharp_stride))
                .map_or(true, |n| n > isize::MAX as usize)
        {
            return YoteiStatus::InvalidArg;
        }
        if !r.dst_draw_index_flat.is_null()
            && r.draw_index_stride > 0
            && max_dr
                .checked_mul(r.draw_index_stride)
                .map_or(true, |n| n > isize::MAX as usize)
        {
            return YoteiStatus::InvalidArg;
        }
        if !r.dst_draw_extra_flat.is_null()
            && r.draw_extra_stride > 0
            && max_dr
                .checked_mul(r.draw_extra_stride)
                .map_or(true, |n| n > isize::MAX as usize)
        {
            return YoteiStatus::InvalidArg;
        }
        if !r.dst_draw_vs_srt_vb_flat.is_null()
            && r.draw_vs_srt_vb_stride > 0
            && max_dr
                .checked_mul(r.draw_vs_srt_vb_stride)
                .map_or(true, |n| n > isize::MAX as usize)
        {
            return YoteiStatus::InvalidArg;
        }
    }
    let mut res = YoteiPm4DrainBatchResult {
        last_dispatch_seq: r.after_dispatch_seq,
        last_gds_op_seq: r.after_gds_op_seq,
        last_draw_seq: r.after_draw_seq,
        cutoff_op_seq: u64::MAX,
        ..YoteiPm4DrainBatchResult::default()
    };
    *out_result = res;

    let runtime = &*runtime;
    // Fase 29 (Bloque C): drenado atomico bajo un unico `runtime.dispatcher.lock()` con saltos O(log N)
    // (`partition_point`), consumiendo `cut.flip_reached` al cierre del lote para evitar evicciones inter-chunk.
    let mut disp = runtime.dispatcher.lock().unwrap_or_else(|e| e.into_inner());
    let pm4 = &mut disp.state.agc.pm4;
    let floor_op = pm4.min_live_op_seq;
    let cut = pm4.compute_drain_batch_cutoff(
        r.after_dispatch_seq,
        max_d,
        r.after_gds_op_seq,
        max_g,
        r.after_draw_seq,
        max_dr,
    );
    res.cutoff_op_seq = cut.cutoff_op_seq;
    let mut has_more = cut.has_more;

    if max_g > 0 {
        let dst = std::slice::from_raw_parts_mut(r.out_gds_ops, max_g);
        let mut written = 0usize;
        let mut max_seq = pm4.last_drained_gds_op_seq;
        let start_idx = pm4
            .recent_gds_ops
            .partition_point(|op| op.op_seq <= r.after_gds_op_seq);
        for op in pm4.recent_gds_ops.iter().skip(start_idx) {
            if op.op_seq <= r.after_gds_op_seq {
                continue;
            }
            if op.op_seq < floor_op {
                if op.op_seq > res.last_gds_op_seq {
                    res.last_gds_op_seq = op.op_seq;
                }
                if op.op_seq > max_seq {
                    max_seq = op.op_seq;
                }
                continue;
            }
            if op.op_seq > cut.cutoff_op_seq || written >= dst.len() {
                has_more = true;
                break;
            }
            dst[written] = map_pm4_gds_op(op);
            if op.op_seq > res.last_gds_op_seq {
                res.last_gds_op_seq = op.op_seq;
            }
            if op.op_seq > max_seq {
                max_seq = op.op_seq;
            }
            written += 1;
        }
        pm4.last_drained_gds_op_seq = max_seq;
        res.gds_count = written as u32;
    }

    if max_d > 0 {
        let dst = std::slice::from_raw_parts_mut(r.out_dispatches, max_d);
        let mut written = 0usize;
        let mut misses = 0u64;
        let mut max_seq = pm4.last_drained_dispatch_seq;
        let start_idx = pm4
            .recent_dispatches
            .partition_point(|ev| ev.dispatch_seq <= r.after_dispatch_seq);
        for ev in pm4.recent_dispatches.iter().skip(start_idx) {
            if ev.dispatch_seq <= r.after_dispatch_seq {
                continue;
            }
            if ev.op_seq < floor_op {
                if ev.dispatch_seq > res.last_dispatch_seq {
                    res.last_dispatch_seq = ev.dispatch_seq;
                }
                if ev.dispatch_seq > max_seq {
                    max_seq = ev.dispatch_seq;
                }
                continue;
            }
            if ev.op_seq > cut.cutoff_op_seq || written >= dst.len() {
                has_more = true;
                break;
            }
            dst[written] = map_pm4_dispatch_event(ev);
            if ev.dispatch_seq > res.last_dispatch_seq {
                res.last_dispatch_seq = ev.dispatch_seq;
            }
            if ev.dispatch_seq > max_seq {
                max_seq = ev.dispatch_seq;
            }
            let srt_slice: &mut [u8] =
                if !r.dst_disp_srt_flat.is_null() && r.disp_srt_stride > 0 {
                    std::slice::from_raw_parts_mut(
                        r.dst_disp_srt_flat.add(written * r.disp_srt_stride),
                        r.disp_srt_stride,
                    )
                } else {
                    &mut []
                };
            let v_slice: &mut [u8] =
                if !r.dst_disp_vsharp_flat.is_null() && r.disp_vsharp_stride > 0 {
                    std::slice::from_raw_parts_mut(
                        r.dst_disp_vsharp_flat.add(written * r.disp_vsharp_stride),
                        r.disp_vsharp_stride,
                    )
                } else {
                    &mut []
                };
            if let Some((slen, vlen)) =
                pm4.copy_dispatch_snapshot(ev.dispatch_seq, srt_slice, v_slice)
            {
                if !r.out_disp_srt_lens.is_null() {
                    *r.out_disp_srt_lens.add(written) = slen;
                }
                if !r.out_disp_vsharp_lens.is_null() {
                    *r.out_disp_vsharp_lens.add(written) = vlen;
                }
                if !r.out_disp_snap_ok.is_null() {
                    *r.out_disp_snap_ok.add(written) = 1;
                }
            } else {
                if !r.out_disp_srt_lens.is_null() {
                    *r.out_disp_srt_lens.add(written) = 0;
                }
                if !r.out_disp_vsharp_lens.is_null() {
                    *r.out_disp_vsharp_lens.add(written) = 0;
                }
                if !r.out_disp_snap_ok.is_null() {
                    *r.out_disp_snap_ok.add(written) = 0;
                }
                misses = misses.saturating_add(1);
            }
            written += 1;
        }
        pm4.last_drained_dispatch_seq = max_seq;
        res.dispatch_count = written as u32;
        res.disp_snap_misses = misses;
    }

    if max_dr > 0 {
        let dst = std::slice::from_raw_parts_mut(r.out_draws, max_dr);
        let mut written = 0usize;
        let mut misses = 0u64;
        let mut max_seq = pm4.last_drained_draw_seq;
        let want_draw_snap = !r.dst_draw_srt_flat.is_null()
            || !r.dst_draw_vsharp_flat.is_null()
            || !r.dst_draw_vs_vsharps_flat.is_null()
            || !r.dst_draw_index_flat.is_null()
            || !r.dst_draw_extra_flat.is_null()
            || !r.dst_draw_vs_srt_vb_flat.is_null()
            || !r.out_draw_snap_ok.is_null();
        let start_idx = pm4
            .recent_draws
            .partition_point(|ev| ev.draw_seq <= r.after_draw_seq);
        let mut deferred_db_clears = std::mem::take(&mut pm4.deferred_drain_db_clears);
        for ev in pm4.recent_draws.iter().skip(start_idx) {
            if ev.draw_seq <= r.after_draw_seq {
                continue;
            }
            let ev_db_va = if ev.db_z_write_base >= 0x10000 {
                ev.db_z_write_base
            } else if ev.db_z_read_base >= 0x10000 {
                ev.db_z_read_base
            } else {
                0
            };
            if ev.op_seq < floor_op {
                // Fase 33: preservar `db_clear_mask` de draws saltados por `floor_op`.
                if ev.db_clear_mask != 0
                    && ev_db_va >= 0x10000
                    && (deferred_db_clears.len() < 64 || deferred_db_clears.contains_key(&ev_db_va))
                {
                    *deferred_db_clears.entry(ev_db_va).or_insert(0) |= ev.db_clear_mask;
                }
                if ev.draw_seq > res.last_draw_seq {
                    res.last_draw_seq = ev.draw_seq;
                }
                if ev.draw_seq > max_seq {
                    max_seq = ev.draw_seq;
                }
                continue;
            }
            if ev.op_seq > cut.cutoff_op_seq || written >= dst.len() {
                has_more = true;
                break;
            }
            dst[written] = map_pm4_draw_event(ev);
            if !deferred_db_clears.is_empty()
                && ev_db_va >= 0x10000
                && (ev.db_z_info & 0x7) != 0
                && (ev.db_depth_control & 0x6) == 0x6
                && ev.vs_pgm != 0
            {
                if let Some(carried) = deferred_db_clears.remove(&ev_db_va) {
                    dst[written].db_clear_mask |= carried;
                }
            }
            if ev.draw_seq > res.last_draw_seq {
                res.last_draw_seq = ev.draw_seq;
            }
            if ev.draw_seq > max_seq {
                max_seq = ev.draw_seq;
            }
            if want_draw_snap {
                let srt_slice: &mut [u8] =
                    if !r.dst_draw_srt_flat.is_null() && r.draw_srt_stride > 0 {
                        std::slice::from_raw_parts_mut(
                            r.dst_draw_srt_flat.add(written * r.draw_srt_stride),
                            r.draw_srt_stride,
                        )
                    } else {
                        &mut []
                    };
                let pv_slice: &mut [u8] =
                    if !r.dst_draw_vsharp_flat.is_null() && r.draw_vsharp_stride > 0 {
                        std::slice::from_raw_parts_mut(
                            r.dst_draw_vsharp_flat.add(written * r.draw_vsharp_stride),
                            r.draw_vsharp_stride,
                        )
                    } else {
                        &mut []
                    };
                let (vs0, vs1, vs2, vs3): (&mut [u8], &mut [u8], &mut [u8], &mut [u8]) =
                    if !r.dst_draw_vs_vsharps_flat.is_null() && r.draw_vs_vsharp_stride > 0 {
                        let base = r
                            .dst_draw_vs_vsharps_flat
                            .add(written * 4 * r.draw_vs_vsharp_stride);
                        (
                            std::slice::from_raw_parts_mut(base, r.draw_vs_vsharp_stride),
                            std::slice::from_raw_parts_mut(
                                base.add(r.draw_vs_vsharp_stride),
                                r.draw_vs_vsharp_stride,
                            ),
                            std::slice::from_raw_parts_mut(
                                base.add(2 * r.draw_vs_vsharp_stride),
                                r.draw_vs_vsharp_stride,
                            ),
                            std::slice::from_raw_parts_mut(
                                base.add(3 * r.draw_vs_vsharp_stride),
                                r.draw_vs_vsharp_stride,
                            ),
                        )
                    } else {
                        (&mut [], &mut [], &mut [], &mut [])
                    };
                let mut vs_slices: [&mut [u8]; 4] = [vs0, vs1, vs2, vs3];
                let idx_slice: &mut [u8] = if ev.is_indexed
                    && !r.dst_draw_index_flat.is_null()
                    && r.draw_index_stride > 0
                {
                    std::slice::from_raw_parts_mut(
                        r.dst_draw_index_flat.add(written * r.draw_index_stride),
                        r.draw_index_stride,
                    )
                } else {
                    &mut []
                };
                let extra_slice: &mut [u8] =
                    if !r.dst_draw_extra_flat.is_null() && r.draw_extra_stride > 0 {
                        std::slice::from_raw_parts_mut(
                            r.dst_draw_extra_flat.add(written * r.draw_extra_stride),
                            r.draw_extra_stride,
                        )
                    } else {
                        &mut []
                    };
                if let Some((slen, pvlen, vslens, ilen, elen)) = pm4.copy_draw_snapshot_all(
                    ev.draw_seq,
                    srt_slice,
                    pv_slice,
                    &mut vs_slices,
                    idx_slice,
                    extra_slice,
                ) {
                    if !r.out_draw_srt_lens.is_null() {
                        *r.out_draw_srt_lens.add(written) = slen;
                    }
                    if !r.out_draw_vsharp_lens.is_null() {
                        *r.out_draw_vsharp_lens.add(written) = pvlen;
                    }
                    if !r.out_draw_vs_vsharp_lens.is_null() {
                        for k in 0..4 {
                            *r.out_draw_vs_vsharp_lens.add(written * 4 + k) = vslens[k];
                        }
                    }
                    if !r.out_draw_index_lens.is_null() {
                        *r.out_draw_index_lens.add(written) = ilen;
                    }
                    if !r.out_draw_extra_lens.is_null() {
                        *r.out_draw_extra_lens.add(written) = elen;
                    }
                    if !r.dst_draw_vs_srt_vb_flat.is_null() && r.draw_vs_srt_vb_stride > 0 {
                        let vb_slice = std::slice::from_raw_parts_mut(
                            r.dst_draw_vs_srt_vb_flat
                                .add(written * r.draw_vs_srt_vb_stride),
                            r.draw_vs_srt_vb_stride,
                        );
                        if let Some((vb_va, vb_len)) =
                            pm4.copy_draw_vs_srt_vb_snapshot(ev.draw_seq, vb_slice)
                        {
                            if !r.out_draw_vs_srt_vb_vas.is_null() {
                                *r.out_draw_vs_srt_vb_vas.add(written) = vb_va;
                            }
                            if !r.out_draw_vs_srt_vb_lens.is_null() {
                                *r.out_draw_vs_srt_vb_lens.add(written) = vb_len;
                            }
                        } else {
                            if !r.out_draw_vs_srt_vb_vas.is_null() {
                                *r.out_draw_vs_srt_vb_vas.add(written) = 0;
                            }
                            if !r.out_draw_vs_srt_vb_lens.is_null() {
                                *r.out_draw_vs_srt_vb_lens.add(written) = 0;
                            }
                        }
                    }
                    if !r.out_draw_snap_ok.is_null() {
                        *r.out_draw_snap_ok.add(written) = 1;
                    }
                } else {
                    if !r.out_draw_srt_lens.is_null() {
                        *r.out_draw_srt_lens.add(written) = 0;
                    }
                    if !r.out_draw_vsharp_lens.is_null() {
                        *r.out_draw_vsharp_lens.add(written) = 0;
                    }
                    if !r.out_draw_vs_vsharp_lens.is_null() {
                        for k in 0..4 {
                            *r.out_draw_vs_vsharp_lens.add(written * 4 + k) = 0;
                        }
                    }
                    if !r.out_draw_index_lens.is_null() {
                        *r.out_draw_index_lens.add(written) = 0;
                    }
                    if !r.out_draw_extra_lens.is_null() {
                        *r.out_draw_extra_lens.add(written) = 0;
                    }
                    if !r.out_draw_vs_srt_vb_vas.is_null() {
                        *r.out_draw_vs_srt_vb_vas.add(written) = 0;
                    }
                    if !r.out_draw_vs_srt_vb_lens.is_null() {
                        *r.out_draw_vs_srt_vb_lens.add(written) = 0;
                    }
                    if !r.out_draw_snap_ok.is_null() {
                        *r.out_draw_snap_ok.add(written) = 0;
                    }
                    misses = misses.saturating_add(1);
                }
            }
            written += 1;
        }
        pm4.deferred_drain_db_clears = deferred_db_clears;
        pm4.last_drained_draw_seq = max_seq;
        res.draw_count = written as u32;
        res.draw_snap_misses = misses;
    }

    if cut.flip_reached {
        res.flip_reached = true;
        res.flip_op_seq = cut.flip_op_seq;
        res.flip_fb_va = cut.flip_fb_va;
        pm4.last_drained_flip_op_seq = pm4.last_drained_flip_op_seq.max(cut.flip_op_seq);
        while let Some(&(front_op, _)) = pm4.recent_flip_op_seqs.front() {
            if front_op <= pm4.last_drained_flip_op_seq {
                let _ = pm4.recent_flip_op_seqs.pop_front();
            } else {
                break;
            }
        }
    }
    res.dma_total_pkts = pm4.dma_fill_pkts.saturating_add(pm4.dma_copy_pkts);
    res.has_more = has_more;
    *out_result = res;
    YoteiStatus::Ok
}

/// Fase 25: avanza los cursores `last_drained_*` hasta el final actual de las 3 colas PM4
/// bajo un unico lock (usado mientras un video a pantalla completa de `Videodec2` cubre la ventana).
///
/// # Safety
/// `runtime` y los punteros de salida no nulos deben ser validos y escribibles.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_pm4_advance_all_drained(
    runtime: *mut YoteiRuntime,
    out_last_dispatch_seq: *mut u64,
    out_last_gds_op_seq: *mut u64,
    out_last_draw_seq: *mut u64,
    out_dma_total_pkts: *mut u64,
) -> YoteiStatus {
    if runtime.is_null() {
        return YoteiStatus::InvalidArg;
    }
    let runtime = &*runtime;
    let mut disp = runtime.dispatcher.lock().unwrap_or_else(|e| e.into_inner());
    let (last_d, last_g, last_dr, dma_total) = disp.state.agc.pm4.advance_all_drained_to_latest();
    if !out_last_dispatch_seq.is_null() {
        *out_last_dispatch_seq = last_d;
    }
    if !out_last_gds_op_seq.is_null() {
        *out_last_gds_op_seq = last_g;
    }
    if !out_last_draw_seq.is_null() {
        *out_last_draw_seq = last_dr;
    }
    if !out_dma_total_pkts.is_null() {
        *out_dma_total_pkts = dma_total;
    }
    YoteiStatus::Ok
}

/// Fase 19: drena en orden cronologico las ops GDS (`DMA_DATA` fill/copy) con `op_seq > after_seq`
/// copiando solo metadatos pequenos bajo el lock de `HleDispatcher`.
///
/// # Safety
/// `runtime`, `out_ops` y `out_count` deben ser punteros validos.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_pm4_drain_gds_ops(
    runtime: *mut YoteiRuntime,
    after_seq: u64,
    out_ops: *mut YoteiPm4GdsOp,
    max_count: u32,
    out_count: *mut u32,
) -> YoteiStatus {
    if runtime.is_null() || out_ops.is_null() || out_count.is_null() || max_count == 0 {
        return YoteiStatus::InvalidArg;
    }
    *out_count = 0;
    let runtime = &*runtime;
    let mut disp = runtime.dispatcher.lock().unwrap_or_else(|e| e.into_inner());
    let dst = std::slice::from_raw_parts_mut(out_ops, max_count as usize);
    let mut written = 0usize;
    let mut max_seq = disp.state.agc.pm4.last_drained_gds_op_seq;
    for op in &disp.state.agc.pm4.recent_gds_ops {
        if op.op_seq > after_seq {
            if written >= dst.len() {
                break;
            }
            dst[written] = map_pm4_gds_op(op);
            if op.op_seq > max_seq {
                max_seq = op.op_seq;
            }
            written += 1;
        }
    }
    // Fase 21: registrar hasta que op_seq GDS fue drenado para separar expulsiones reales.
    disp.state.agc.pm4.last_drained_gds_op_seq = max_seq;
    *out_count = written as u32;
    YoteiStatus::Ok
}

/// Fase 19 (ABI v12): lee el contenido actual de la memoria GDS (64 KiB) y su generacion `gds_gen`.
///
/// # Safety
/// `runtime`, `out_len` y `out_gen` deben ser punteros validos; si `out_bytes` no es nulo,
/// debe apuntar a al menos `max_bytes` bytes escribibles.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_pm4_read_gds(
    runtime: *mut YoteiRuntime,
    out_bytes: *mut u8,
    max_bytes: usize,
    out_len: *mut usize,
    out_gen: *mut u64,
) -> YoteiStatus {
    if runtime.is_null() || out_len.is_null() || out_gen.is_null() {
        return YoteiStatus::InvalidArg;
    }
    *out_len = 0;
    *out_gen = 0;
    let runtime = &*runtime;
    let disp = runtime.dispatcher.lock().unwrap_or_else(|e| e.into_inner());
    let pm4 = &disp.state.agc.pm4;
    *out_gen = pm4.gds_gen;
    if !pm4.gds_mem.is_empty() && !out_bytes.is_null() && max_bytes > 0 {
        let n = pm4.gds_mem.len().min(max_bytes);
        std::ptr::copy_nonoverlapping(pm4.gds_mem.as_ptr(), out_bytes, n);
        *out_len = n;
    }
    YoteiStatus::Ok
}

/// Fase 9: devuelve el snapshot forense del ultimo framebuffer presentado en `libSceVideoOut`.
///
/// # Safety
/// `runtime` y `out_snapshot` deben ser punteros validos.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_video_out_snapshot(
    runtime: *mut YoteiRuntime,
    out_snapshot: *mut YoteiVideoOutSnapshot,
) -> YoteiStatus {
    if runtime.is_null() || out_snapshot.is_null() {
        return YoteiStatus::InvalidArg;
    }
    let runtime = &*runtime;
    let disp = runtime.dispatcher.lock().unwrap_or_else(|e| e.into_inner());
    let vo = &disp.state.video_out;
    let snap = vo.last_flip_snapshot;
    *out_snapshot = YoteiVideoOutSnapshot {
        flip_seq: snap.flip_seq,
        port_handle: snap.port_handle,
        buffer_index: snap.buffer_index,
        flip_arg: snap.flip_arg,
        buffer_addr: snap.buffer_addr,
        width: snap.width,
        height: snap.height,
        pitch_in_pixels: snap.pitch_in_pixels,
        pixel_format: snap.pixel_format,
        tiling_mode: snap.tiling_mode,
        total_bytes: snap.total_bytes,
        readable: snap.readable,
        has_nonzero_pixels: snap.has_nonzero_pixels,
        flips_with_nonzero_pixels: vo.flips_with_nonzero_pixels,
        nonzero_bytes_sampled: snap.nonzero_bytes_sampled,
        sample_bytes_checked: snap.sample_bytes_checked,
        checksum_fnv64: snap.checksum_fnv64,
        first_nonzero_pixel: snap.first_nonzero_pixel,
    };
    YoteiStatus::Ok
}

/// Fase 9: copia de forma segura el ultimo framebuffer invitado legible a un buffer RGBA8
/// del host (`dst_w * dst_h * 4` bytes) para presentarlo en el swapchain Vulkan 1.3.
///
/// `*out_copied` es `true` solo si el framebuffer tenia pixeles no nulos y pudo leerse.
///
/// # Safety
/// `runtime` y `out_copied` deben ser validos; `dst_rgba` debe tener `dst_w * dst_h * 4` bytes.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_copy_last_frame_rgba8(
    runtime: *mut YoteiRuntime,
    dst_rgba: *mut u8,
    dst_w: u32,
    dst_h: u32,
    out_copied: *mut bool,
) -> YoteiStatus {
    if runtime.is_null() || out_copied.is_null() || dst_rgba.is_null() || dst_w == 0 || dst_h == 0 {
        return YoteiStatus::InvalidArg;
    }
    let Some(byte_len) = (dst_w as usize)
        .checked_mul(dst_h as usize)
        .and_then(|px| px.checked_mul(4))
    else {
        return YoteiStatus::InvalidArg;
    };
    let runtime = &*runtime;
    let disp = runtime.dispatcher.lock().unwrap_or_else(|e| e.into_inner());
    let dst = std::slice::from_raw_parts_mut(dst_rgba, byte_len);
    *out_copied = disp.state.video_out.copy_last_frame_to_rgba8(dst, dst_w, dst_h);
    YoteiStatus::Ok
}

/// Fase 10: registra o desregistra los callbacks del decodificador nativo MFT (`libSceVideodec2`).
/// Al pasar `hooks == NULL`, libera todas las instancias activas antes de que el host cierre MFT.
///
/// # Safety
/// `runtime` debe ser un handle valido; `hooks` puede ser nulo o apuntar a una tabla valida.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_set_videodec2_hooks(
    runtime: *mut YoteiRuntime,
    hooks: *const YoteiVideodec2Hooks,
) -> YoteiStatus {
    if runtime.is_null() {
        return YoteiStatus::InvalidArg;
    }
    let runtime = &*runtime;
    if hooks.is_null() {
        runtime.videodec2_shared.release_all_decoders();
        runtime
            .videodec2_shared
            .set_host_hooks(Videodec2HostHooks::default());
    } else {
        let h = *hooks;
        runtime.videodec2_shared.set_host_hooks(Videodec2HostHooks {
            create_fn: h.create_fn,
            destroy_fn: h.destroy_fn,
            reset_fn: h.reset_fn,
            decode_fn: h.decode_fn,
            user_ctx: h.user_ctx,
        });
    }
    YoteiStatus::Ok
}

/// Fase 10: consulta telemetria consolidada de `libSceVideodec2` sin bloquear `Mutex<HleDispatcher>`.
///
/// # Safety
/// `runtime` y `out_report` deben ser punteros validos.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_videodec2_report(
    runtime: *mut YoteiRuntime,
    out_report: *mut YoteiVideodec2Report,
) -> YoteiStatus {
    if runtime.is_null() || out_report.is_null() {
        return YoteiStatus::InvalidArg;
    }
    let runtime = &*runtime;
    let t = runtime.videodec2_shared.telemetry();
    *out_report = YoteiVideodec2Report {
        compute_queues_created: t.compute_queues_created,
        decoders_created: t.decoders_created,
        decoders_active: t.decoders_active,
        decode_calls: t.decode_calls,
        flush_calls: t.flush_calls,
        reset_calls: t.reset_calls,
        frames_decoded: t.frames_decoded,
        annex_b_aus_parsed: t.annex_b_aus_parsed,
        host_mft_active: t.host_mft_active,
        last_width: t.last_width,
        last_height: t.last_height,
        last_codec_type: t.last_codec_type,
        last_frame_seq: t.last_frame_seq,
        last_frame_checksum: t.last_frame_checksum,
    };
    YoteiStatus::Ok
}

/// Fase 10: copia el ultimo cuadro RGBA8 (convertido de NV12 BT.709) producido por `libSceVideodec2`
/// para su presentacion directa `[VIDEO]` en Vulkan 1.3.
///
/// # Safety
/// `runtime`, `dst_rgba` y `out_copied` deben ser punteros validos; `dst_rgba` debe tener
/// al menos `dst_w * dst_h * 4` bytes.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_copy_last_video_frame_rgba8(
    runtime: *mut YoteiRuntime,
    dst_rgba: *mut u8,
    dst_w: u32,
    dst_h: u32,
    out_frame_seq: *mut u64,
    out_src_w: *mut u32,
    out_src_h: *mut u32,
    out_copied: *mut bool,
) -> YoteiStatus {
    if runtime.is_null() || out_copied.is_null() || dst_rgba.is_null() || dst_w == 0 || dst_h == 0 {
        return YoteiStatus::InvalidArg;
    }
    let Some(byte_len) = (dst_w as usize)
        .checked_mul(dst_h as usize)
        .and_then(|px| px.checked_mul(4))
    else {
        return YoteiStatus::InvalidArg;
    };
    let runtime = &*runtime;
    let dst = std::slice::from_raw_parts_mut(dst_rgba, byte_len);
    if let Some((seq, sw, sh)) = runtime
        .videodec2_shared
        .copy_last_frame_rgba8(dst, dst_w, dst_h)
    {
        if !out_frame_seq.is_null() {
            *out_frame_seq = seq;
        }
        if !out_src_w.is_null() {
            *out_src_w = sw;
        }
        if !out_src_h.is_null() {
            *out_src_h = sh;
        }
        *out_copied = true;
    } else {
        *out_copied = false;
    }
    YoteiStatus::Ok
}

/// Fase 13: registra o desregistra los callbacks del decodificador nativo LibAtrac9 para `libSceAjm`.
/// Pasar `hooks == NULL` desactiva los callbacks antes de destruir `Atrac9HostDecoderManager`.
///
/// # Safety
/// `runtime` debe ser un handle valido; `hooks` puede ser nulo o apuntar a una tabla valida.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_set_ajm_at9_hooks(
    runtime: *mut YoteiRuntime,
    hooks: *const YoteiAjmAt9Hooks,
) -> YoteiStatus {
    if runtime.is_null() {
        return YoteiStatus::InvalidArg;
    }
    let runtime = &*runtime;
    if hooks.is_null() {
        runtime.ajm_host_shared.set_hooks(AjmAt9HostHooks::default());
    } else {
        let h = *hooks;
        runtime.ajm_host_shared.set_hooks(AjmAt9HostHooks {
            create_fn: h.create_fn,
            destroy_fn: h.destroy_fn,
            decode_fn: h.decode_fn,
            user_ctx: h.user_ctx,
        });
    }
    YoteiStatus::Ok
}

/// Fase 12: registra o desregistra los callbacks del sink WASAPI para `libSceAudioOut2`.
/// Pasar `hooks == NULL` desactiva el reenvio de muestras antes de destruir `WasapiAudioOut`.
///
/// # Safety
/// `runtime` debe ser un handle valido; `hooks` puede ser nulo o apuntar a una tabla valida.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_set_audio_out2_hooks(
    runtime: *mut YoteiRuntime,
    hooks: *const YoteiAudioOut2Hooks,
) -> YoteiStatus {
    if runtime.is_null() {
        return YoteiStatus::InvalidArg;
    }
    let runtime = &*runtime;
    if hooks.is_null() {
        runtime
            .audio_out2_shared
            .set_host_hooks(AudioOut2HostHooks::default());
    } else {
        let h = *hooks;
        runtime.audio_out2_shared.set_host_hooks(AudioOut2HostHooks {
            push_pcm_fn: h.push_pcm_fn,
            user_ctx: h.user_ctx,
        });
    }
    YoteiStatus::Ok
}

/// Fase 12: consulta telemetria consolidada de `libSceAudioOut2` (PCM/WASAPI) y `libSceAjm`.
///
/// # Safety
/// `runtime` y `out_report` deben ser punteros validos.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_audio_out2_report(
    runtime: *mut YoteiRuntime,
    out_report: *mut YoteiAudioOut2Report,
) -> YoteiStatus {
    if runtime.is_null() || out_report.is_null() {
        return YoteiStatus::InvalidArg;
    }
    let runtime = &*runtime;
    let t = runtime.audio_out2_shared.telemetry();
    let (ajm_run_split_calls, ajm_samples_produced, ajm_codecs_mask) = {
        let ajm = runtime.ajm_state.lock().unwrap_or_else(|e| e.into_inner());
        let async_samples = ajm
            .shared_counters
            .samples_produced
            .load(std::sync::atomic::Ordering::Relaxed);
        (
            ajm.run_split_calls,
            ajm.total_samples_produced.saturating_add(async_samples),
            ajm.codecs_mask,
        )
    };
    *out_report = YoteiAudioOut2Report {
        host_wasapi_active: t.host_wasapi_active,
        pcm_blocks_received: t.pcm_blocks_received,
        pcm_frames_forwarded: t.pcm_frames_forwarded,
        pcm_nonzero_blocks: t.pcm_nonzero_blocks,
        pcm_peak_milli: t.pcm_peak_milli,
        pcm_rms_milli: t.pcm_rms_milli,
        last_sample_rate: t.last_sample_rate,
        last_channels: t.last_channels,
        last_is_float32: t.last_is_float32,
        last_block_bytes: t.last_block_bytes,
        ajm_run_split_calls,
        ajm_samples_produced,
        ajm_codecs_mask,
    };
    YoteiStatus::Ok
}

/// Metadatos de una textura `T#` RDNA2 decodificada a RGBA8 (Fase 13).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct YoteiTSharpDecodedInfo {
    pub base_addr: u64,
    pub src_width: u32,
    pub src_height: u32,
    pub dst_width: u32,
    pub dst_height: u32,
    pub format: u16,
    pub sw_mode: u8,
    pub bytes_per_pixel: u8,
    pub has_nonzero_pixels: bool,
    pub fnv64: u64,
}

/// Fase 28: metadatos de una textura `T#` BCn linealizada (`BC6H`/`BC7`/etc.) para subida nativa Vulkan.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct YoteiTSharpBcnInfo {
    pub base_addr: u64,
    pub width: u32,
    pub height: u32,
    pub blocks_w: u32,
    pub blocks_h: u32,
    pub block_bytes: u8,
    pub format: u16,
    pub sw_mode: u8,
    pub dst_sel: u16,
    pub has_nonzero_blocks: bool,
    pub fnv64: u64,
}

/// Telemetria de entrada `libScePad` (Fase 13).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct YoteiPadReport {
    pub buttons: u32,
    pub left_x: u8,
    pub left_y: u8,
    pub right_x: u8,
    pub right_y: u8,
    pub l2_analog: u8,
    pub r2_analog: u8,
    pub connected: bool,
    pub xinput_connected: bool,
    pub read_count: u64,
}

/// Estadisticas del cache global de rangos de memoria invitada (`GuestRangeCache`, Fase 13).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct YoteiGuestRangeCacheStats {
    pub hits: u64,
    pub misses: u64,
}

/// Fase 13: actualiza de forma atomica y lock-free el estado del mando `libScePad`
/// desde XInput/Steam Input + teclado Win32 en `--boot-window`.
///
/// # Safety
/// `runtime` debe ser un handle valido.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_set_pad_state(
    runtime: *mut YoteiRuntime,
    buttons: u32,
    left_x: u8,
    left_y: u8,
    right_x: u8,
    right_y: u8,
    l2_analog: u8,
    r2_analog: u8,
    connected: bool,
    xinput_connected: bool,
) -> YoteiStatus {
    if runtime.is_null() {
        return YoteiStatus::InvalidArg;
    }
    let runtime = &*runtime;
    runtime.pad_shared.update(
        buttons,
        left_x,
        left_y,
        right_x,
        right_y,
        l2_analog,
        r2_analog,
        connected,
        xinput_connected,
    );
    YoteiStatus::Ok
}

/// Fase 13: consulta el estado y contadores de lectura de `libScePad` sin tomar locks.
///
/// # Safety
/// `runtime` y `out_report` deben ser punteros validos.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_pad_report(
    runtime: *mut YoteiRuntime,
    out_report: *mut YoteiPadReport,
) -> YoteiStatus {
    if runtime.is_null() || out_report.is_null() {
        return YoteiStatus::InvalidArg;
    }
    let runtime = &*runtime;
    let snap = runtime.pad_shared.snapshot();
    *out_report = YoteiPadReport {
        buttons: snap.buttons,
        left_x: snap.left_x,
        left_y: snap.left_y,
        right_x: snap.right_x,
        right_y: snap.right_y,
        l2_analog: snap.l2_analog,
        r2_analog: snap.r2_analog,
        connected: snap.connected,
        xinput_connected: snap.xinput_connected,
        read_count: snap.read_count,
    };
    YoteiStatus::Ok
}

/// Fase 13: decodifica la ultima textura `T#` RDNA2 capturada en PM4 a RGBA8 con detiling
/// 2D y hash FNV-64 para subirla a Vulkan 1.3 (Set 0 binding 1 y ruta `[LIVE]`).
///
/// # Safety
/// `runtime`, `dst_rgba` y `out_info` deben ser validos; `dst_rgba` debe tener `dst_w * dst_h * 4` bytes.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_copy_last_tsharp_rgba8(
    runtime: *mut YoteiRuntime,
    dst_rgba: *mut u8,
    dst_w: u32,
    dst_h: u32,
    out_info: *mut YoteiTSharpDecodedInfo,
) -> YoteiStatus {
    if runtime.is_null() || dst_rgba.is_null() || out_info.is_null() || dst_w == 0 || dst_h == 0 {
        return YoteiStatus::InvalidArg;
    }
    let Some(byte_len) = (dst_w as usize)
        .checked_mul(dst_h as usize)
        .and_then(|px| px.checked_mul(4))
    else {
        return YoteiStatus::InvalidArg;
    };
    let runtime = &*runtime;
    let last_tsharp = {
        let disp = runtime.dispatcher.lock().unwrap_or_else(|e| e.into_inner());
        disp.state.agc.pm4.last_tsharp
    };
    let Some(t_desc) = last_tsharp else {
        *out_info = YoteiTSharpDecodedInfo::default();
        return YoteiStatus::NotFound;
    };
    let dst = std::slice::from_raw_parts_mut(dst_rgba, byte_len);
    let Some(info) = t_desc.decode_to_rgba8(dst, dst_w, dst_h) else {
        *out_info = YoteiTSharpDecodedInfo::default();
        return YoteiStatus::NotFound;
    };
    *out_info = YoteiTSharpDecodedInfo {
        base_addr: info.base_addr,
        src_width: info.src_width,
        src_height: info.src_height,
        dst_width: info.dst_width,
        dst_height: info.dst_height,
        format: info.format,
        sw_mode: info.sw_mode,
        bytes_per_pixel: info.bytes_per_pixel,
        has_nonzero_pixels: info.has_nonzero_pixels,
        fnv64: info.fnv64,
    };
    YoteiStatus::Ok
}

/// Fase 13: copia de forma segura hasta `max_bytes` del ultimo buffer `V#` RDNA2 capturado
/// en PM4 para poblar el SSBO real (Set 0 binding 0) en Vulkan 1.3.
///
/// # Safety
/// `runtime`, `dst_buf` y `out_copied_bytes` deben ser punteros validos.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_copy_last_vsharp_bytes(
    runtime: *mut YoteiRuntime,
    dst_buf: *mut u8,
    max_bytes: usize,
    out_copied_bytes: *mut usize,
) -> YoteiStatus {
    if runtime.is_null() || dst_buf.is_null() || out_copied_bytes.is_null() || max_bytes == 0 {
        return YoteiStatus::InvalidArg;
    }
    *out_copied_bytes = 0;
    let runtime = &*runtime;
    let last_vsharp = {
        let disp = runtime.dispatcher.lock().unwrap_or_else(|e| e.into_inner());
        disp.state.agc.pm4.last_vsharp
    };
    let Some(v_desc) = last_vsharp else {
        return YoteiStatus::NotFound;
    };
    let copy_len = (v_desc.byte_size() as usize).min(max_bytes);
    if copy_len == 0 || !ensure_guest_range_readable(v_desc.base_addr, copy_len) {
        return YoteiStatus::NotFound;
    }
    std::ptr::copy_nonoverlapping(v_desc.base_addr as usize as *const u8, dst_buf, copy_len);
    *out_copied_bytes = copy_len;
    YoteiStatus::Ok
}

/// Fase 15: copia de forma segura hasta `max_bytes` (p. ej. 4 KiB) de constantes SMEM/SRT
/// desde la tabla `srt_ptr` capturada por un draw/dispatch (o desde los `USER_DATA` de la etapa
/// `stage`: `0=VS`, `1=PS`, `2=CS` como respaldo) para poblar Set 0 binding 2 en Vulkan 1.3.
///
/// # Safety
/// `runtime`, `dst_buf` y `out_copied_bytes` deben ser punteros validos.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_copy_smem_constants(
    runtime: *mut YoteiRuntime,
    srt_ptr: u64,
    stage: u32,
    dst_buf: *mut u8,
    max_bytes: usize,
    out_copied_bytes: *mut usize,
) -> YoteiStatus {
    if runtime.is_null() || dst_buf.is_null() || out_copied_bytes.is_null() || max_bytes == 0 {
        return YoteiStatus::InvalidArg;
    }
    *out_copied_bytes = 0;
    let runtime = &*runtime;
    let dst = std::slice::from_raw_parts_mut(dst_buf, max_bytes);
    // Via rapida libre de lock (BLK-028/034/036): si ya tenemos srt_ptr del evento drenado,
    // copiamos directo desde memoria invitada sin competir por Mutex<HleDispatcher> con WASAPI.
    if srt_ptr >= 0x0001_0000 && (srt_ptr & 0x3) == 0 {
        let empty_ud = [0u32; 16];
        let copied = yotei_hle::pm4::copy_stage_smem_constants(srt_ptr, &empty_ud, dst);
        if copied > 0 {
            *out_copied_bytes = copied;
            return YoteiStatus::Ok;
        }
    }
    let (resolved_ptr, fallback_ud, fallback_len) = {
        let disp = runtime.dispatcher.lock().unwrap_or_else(|e| e.into_inner());
        let pm4 = &disp.state.agc.pm4;
        let mut buf = [0u32; 32];
        match stage {
            0 => {
                buf.copy_from_slice(&pm4.last_vs_user_data);
                (if srt_ptr != 0 { srt_ptr } else { pm4.last_vs_srt_ptr }, buf, 32usize)
            }
            2 => {
                buf[..16].copy_from_slice(&pm4.last_cs_user_data);
                (if srt_ptr != 0 { srt_ptr } else { pm4.last_cs_srt_ptr }, buf, 16usize)
            }
            _ => {
                buf.copy_from_slice(&pm4.last_ps_user_data);
                (if srt_ptr != 0 { srt_ptr } else { pm4.last_ps_srt_ptr }, buf, 32usize)
            }
        }
    };
    let copied = yotei_hle::pm4::copy_stage_smem_constants(resolved_ptr, &fallback_ud[..fallback_len], dst);
    if copied == 0 {
        return YoteiStatus::NotFound;
    }
    *out_copied_bytes = copied;
    YoteiStatus::Ok
}

/// Fase 19 (ABI v16): pre-resuelve lecturas `s_buffer_load*` estaticas de Fragment
/// desde `srt_ptr` hacia bytes `1024..1535` (`dwords 256..383`) de `dst_buf`.
///
/// # Safety
/// `srt_dwords`, `byte_offsets` y `dst_buf` deben ser punteros validos.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_fill_indirect_smem_table(
    srt_ptr: u64,
    srt_dwords: *const i32,
    byte_offsets: *const i32,
    dst_buf: *mut u8,
    max_bytes: usize,
) -> YoteiStatus {
    if srt_dwords.is_null() || byte_offsets.is_null() || dst_buf.is_null() || max_bytes < 2048 {
        return YoteiStatus::InvalidArg;
    }
    let mut dw_arr = [-1i32; 16];
    let mut off_arr = [0i32; 16];
    std::ptr::copy_nonoverlapping(srt_dwords, dw_arr.as_mut_ptr(), 16);
    std::ptr::copy_nonoverlapping(byte_offsets, off_arr.as_mut_ptr(), 16);
    let dst = std::slice::from_raw_parts_mut(dst_buf, max_bytes);
    if yotei_hle::pm4::fill_indirect_smem_table(srt_ptr, &dw_arr, &off_arr, dst) {
        YoteiStatus::Ok
    } else {
        YoteiStatus::NotFound
    }
}

/// Fase 15: copia de forma segura hasta `max_bytes` desde una direccion de buffer `V#` concreta
/// de un draw/dispatch (hasta 64 KiB) sin depender del ultimo `last_vsharp` global.
///
/// # Safety
/// `dst_buf` y `out_copied_bytes` deben ser punteros validos.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_copy_guest_buffer_bytes(
    guest_addr: u64,
    guest_size: u64,
    dst_buf: *mut u8,
    max_bytes: usize,
    out_copied_bytes: *mut usize,
) -> YoteiStatus {
    if dst_buf.is_null() || out_copied_bytes.is_null() || max_bytes == 0 || guest_addr < 0x10000 {
        return YoteiStatus::InvalidArg;
    }
    *out_copied_bytes = 0;
    let copy_len = (guest_size as usize).min(max_bytes);
    if copy_len == 0 {
        return YoteiStatus::NotFound;
    }
    let readable = if yotei_hle::guest_heap::has_registered_guest_ranges() {
        yotei_hle::guest_heap::is_guest_readable_cached(guest_addr, copy_len)
            || (yotei_hle::guest_heap::is_guest_mapped_address(guest_addr, copy_len)
                && ensure_guest_range_readable(guest_addr, copy_len))
    } else {
        ensure_guest_range_readable(guest_addr, copy_len)
    };
    if !readable {
        return YoteiStatus::NotFound;
    }
    std::ptr::copy_nonoverlapping(guest_addr as usize as *const u8, dst_buf, copy_len);
    *out_copied_bytes = copy_len;
    YoteiStatus::Ok
}

/// Fase 26: calcula un hash FNV-64 muestreado rapido de un rango de memoria invitada para
/// detectar escrituras CPU en buffers `!gpu_written` de `ssbo_buffer_cache_` sin copiar todo el rango.
///
/// # Safety
/// `out_fnv64` debe ser un puntero valido.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_hash_guest_buffer_sample(
    guest_addr: u64,
    byte_len: u64,
    out_fnv64: *mut u64,
) -> YoteiStatus {
    if out_fnv64.is_null() || guest_addr < 0x10000 || byte_len == 0 {
        return YoteiStatus::InvalidArg;
    }
    *out_fnv64 = 0;
    let len = (byte_len as usize).min(16 * 1024 * 1024);
    let readable = if yotei_hle::guest_heap::has_registered_guest_ranges() {
        yotei_hle::guest_heap::is_guest_readable_cached(guest_addr, len)
            || (yotei_hle::guest_heap::is_guest_mapped_address(guest_addr, len)
                && ensure_guest_range_readable(guest_addr, len))
    } else {
        ensure_guest_range_readable(guest_addr, len)
    };
    if !readable {
        return YoteiStatus::NotFound;
    }
    let slice = std::slice::from_raw_parts(guest_addr as usize as *const u8, len);
    let mut h: u64 = 0xcbf2_9ce4_8422_2325 ^ (len as u64);
    if len <= 1024 {
        for chunk in slice.chunks_exact(8) {
            let v = u64::from_le_bytes(chunk.try_into().unwrap());
            h ^= v;
            h = h.wrapping_mul(0x0000_0100_0000_01B3);
        }
        for &b in slice.chunks_exact(8).remainder() {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0000_0100_0000_01B3);
        }
    } else {
        // Muestreo determinista: cabeza (256 B), centro (256 B), cola (256 B) y 16 puntos espaciados.
        let mid = (len / 2).saturating_sub(128);
        let tail = len.saturating_sub(256);
        for &start in &[0usize, mid, tail] {
            let end = (start + 256).min(len);
            for chunk in slice[start..end].chunks_exact(8) {
                let v = u64::from_le_bytes(chunk.try_into().unwrap());
                h ^= v;
                h = h.wrapping_mul(0x0000_0100_0000_01B3);
            }
        }
        let stride = (len / 16).max(8);
        for k in 0..16usize {
            let off = (k * stride).min(len.saturating_sub(8));
            let v = u64::from_le_bytes(slice[off..off + 8].try_into().unwrap());
            h ^= v;
            h = h.wrapping_mul(0x0000_0100_0000_01B3);
        }
    }
    *out_fnv64 = h;
    YoteiStatus::Ok
}

/// Fase 15: decodifica a RGBA8 la textura `T#` asociada a un `draw_seq` concreto (o la ultima
/// `T#` capturada si ese draw no declaro una nueva) para enlazarla a Set 0 binding 1.
///
/// # Safety
/// `runtime`, `dst_rgba` y `out_info` deben ser validos; `dst_rgba` debe tener `dst_w * dst_h * 4` bytes.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_copy_draw_tsharp_rgba8(
    runtime: *mut YoteiRuntime,
    draw_seq: u64,
    dst_rgba: *mut u8,
    dst_w: u32,
    dst_h: u32,
    out_info: *mut YoteiTSharpDecodedInfo,
) -> YoteiStatus {
    if runtime.is_null() || dst_rgba.is_null() || out_info.is_null() || dst_w == 0 || dst_h == 0 {
        return YoteiStatus::InvalidArg;
    }
    let Some(byte_len) = (dst_w as usize)
        .checked_mul(dst_h as usize)
        .and_then(|px| px.checked_mul(4))
    else {
        return YoteiStatus::InvalidArg;
    };
    let runtime = &*runtime;
    let t_desc_opt = {
        let disp = runtime.dispatcher.lock().unwrap_or_else(|e| e.into_inner());
        let pm4 = &disp.state.agc.pm4;
        pm4.recent_draws
            .iter()
            .rev()
            .find(|d| d.draw_seq == draw_seq)
            .and_then(|d| d.primary_tsharp)
            .or(pm4.last_tsharp)
    };
    let Some(t_desc) = t_desc_opt else {
        *out_info = YoteiTSharpDecodedInfo::default();
        return YoteiStatus::NotFound;
    };
    let dst = std::slice::from_raw_parts_mut(dst_rgba, byte_len);
    let Some(info) = t_desc.decode_to_rgba8(dst, dst_w, dst_h) else {
        *out_info = YoteiTSharpDecodedInfo::default();
        return YoteiStatus::NotFound;
    };
    *out_info = YoteiTSharpDecodedInfo {
        base_addr: info.base_addr,
        src_width: info.src_width,
        src_height: info.src_height,
        dst_width: info.dst_width,
        dst_height: info.dst_height,
        format: info.format,
        sw_mode: info.sw_mode,
        bytes_per_pixel: info.bytes_per_pixel,
        has_nonzero_pixels: info.has_nonzero_pixels,
        fnv64: info.fnv64,
    };
    YoteiStatus::Ok
}

/// Fase 17: decodifica a RGBA8 un descriptor `T#` concreto (slot `0..7` de la SRT) de un draw
/// (`is_dispatch == false`) o dispatch (`is_dispatch == true`) identificado por su secuencia
/// monotona, copiando solo el descriptor bajo el lock y decodificando los pixeles fuera del lock.
///
/// # Safety
/// `runtime`, `dst_rgba` y `out_info` deben ser validos; `dst_rgba` debe tener `dst_w * dst_h * 4` bytes.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_copy_event_tsharp_slot_rgba8(
    runtime: *mut YoteiRuntime,
    event_seq: u64,
    is_dispatch: bool,
    slot_index: u32,
    dst_rgba: *mut u8,
    dst_w: u32,
    dst_h: u32,
    out_info: *mut YoteiTSharpDecodedInfo,
) -> YoteiStatus {
    if runtime.is_null()
        || dst_rgba.is_null()
        || out_info.is_null()
        || dst_w == 0
        || dst_h == 0
        || slot_index >= 8
    {
        return YoteiStatus::InvalidArg;
    }
    let Some(byte_len) = (dst_w as usize)
        .checked_mul(dst_h as usize)
        .and_then(|px| px.checked_mul(4))
    else {
        return YoteiStatus::InvalidArg;
    };
    let runtime = &*runtime;
    let t_desc_opt = {
        let disp = runtime.dispatcher.lock().unwrap_or_else(|e| e.into_inner());
        let pm4 = &disp.state.agc.pm4;
        let idx = slot_index as usize;
        if is_dispatch {
            pm4.recent_dispatches
                .iter()
                .rev()
                .find(|d| d.dispatch_seq == event_seq)
                .and_then(|d| d.tsharps[idx])
        } else {
            pm4.recent_draws
                .iter()
                .rev()
                .find(|d| d.draw_seq == event_seq)
                .and_then(|d| d.tsharps[idx])
        }
    };
    let Some(t_desc) = t_desc_opt else {
        *out_info = YoteiTSharpDecodedInfo::default();
        return YoteiStatus::NotFound;
    };
    let dst = std::slice::from_raw_parts_mut(dst_rgba, byte_len);
    let Some(info) = t_desc.decode_to_rgba8(dst, dst_w, dst_h) else {
        *out_info = YoteiTSharpDecodedInfo::default();
        return YoteiStatus::NotFound;
    };
    *out_info = YoteiTSharpDecodedInfo {
        base_addr: info.base_addr,
        src_width: info.src_width,
        src_height: info.src_height,
        dst_width: info.dst_width,
        dst_height: info.dst_height,
        format: info.format,
        sw_mode: info.sw_mode,
        bytes_per_pixel: info.bytes_per_pixel,
        has_nonzero_pixels: info.has_nonzero_pixels,
        fnv64: info.fnv64,
    };
    YoteiStatus::Ok
}

/// Fase 18: consulta metadatos (`base_addr`, `width`, `height`) de un descriptor `T#` en el
/// offset exacto de dword SRT (`srt_ptr + dword_offset * 4`) sin adquirir `Mutex<HleDispatcher>`.
/// Permite emparejar cada slot `sampler2D[slot]` emitido por `shader-lifter` con su textura real.
///
/// # Safety
/// `out_base_addr`, `out_width` y `out_height` deben ser punteros escribibles validos.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_peek_srt_tsharp(
    srt_ptr: u64,
    dword_offset: i32,
    out_base_addr: *mut u64,
    out_width: *mut u32,
    out_height: *mut u32,
) -> YoteiStatus {
    if out_base_addr.is_null() || out_width.is_null() || out_height.is_null() {
        return YoteiStatus::InvalidArg;
    }
    *out_base_addr = 0;
    *out_width = 0;
    *out_height = 0;
    let Some(desc) = yotei_hle::pm4::read_srt_tsharp_at_dword(srt_ptr, dword_offset) else {
        return YoteiStatus::NotFound;
    };
    *out_base_addr = desc.base_addr;
    *out_width = desc.width;
    *out_height = desc.height;
    YoteiStatus::Ok
}

/// Fase 19 (ABI v18): inspecciona un descriptor `T#` en `srt_ptr + dword_offset * 4` incluyendo
/// `depth` e `img_type` (`10` = `SQ_RSRC_IMG_3D`).
///
/// # Safety
/// Los punteros de salida deben ser validos.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_peek_srt_tsharp_ext(
    srt_ptr: u64,
    dword_offset: i32,
    out_base_addr: *mut u64,
    out_width: *mut u32,
    out_height: *mut u32,
    out_depth: *mut u32,
    out_img_type: *mut u8,
) -> YoteiStatus {
    if out_base_addr.is_null()
        || out_width.is_null()
        || out_height.is_null()
        || out_depth.is_null()
        || out_img_type.is_null()
    {
        return YoteiStatus::InvalidArg;
    }
    *out_base_addr = 0;
    *out_width = 0;
    *out_height = 0;
    *out_depth = 0;
    *out_img_type = 0;
    let Some(desc) = yotei_hle::pm4::read_srt_tsharp_at_dword(srt_ptr, dword_offset) else {
        return YoteiStatus::NotFound;
    };
    *out_base_addr = desc.base_addr;
    *out_width = desc.width;
    *out_height = desc.height;
    *out_depth = desc.depth;
    *out_img_type = desc.img_type;
    YoteiStatus::Ok
}

/// Fase 18: lee y decodifica a RGBA8 (con BCn, swizzle `DST_SEL` y formatos HDR GFX10.3) el
/// descriptor `T#` ubicado exactamente en `srt_ptr + dword_offset * 4`, sin sostener mutex.
///
/// # Safety
/// `dst_rgba` y `out_info` deben ser validos; `dst_rgba` debe tener `dst_w * dst_h * 4` bytes.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_copy_srt_tsharp_rgba8(
    srt_ptr: u64,
    dword_offset: i32,
    dst_rgba: *mut u8,
    dst_w: u32,
    dst_h: u32,
    out_info: *mut YoteiTSharpDecodedInfo,
) -> YoteiStatus {
    if dst_rgba.is_null() || out_info.is_null() || dst_w == 0 || dst_h == 0 {
        return YoteiStatus::InvalidArg;
    }
    let Some(byte_len) = (dst_w as usize)
        .checked_mul(dst_h as usize)
        .and_then(|px| px.checked_mul(4))
    else {
        return YoteiStatus::InvalidArg;
    };
    let Some(t_desc) = yotei_hle::pm4::read_srt_tsharp_at_dword(srt_ptr, dword_offset) else {
        *out_info = YoteiTSharpDecodedInfo::default();
        return YoteiStatus::NotFound;
    };
    let dst = std::slice::from_raw_parts_mut(dst_rgba, byte_len);
    let Some(info) = t_desc.decode_to_rgba8(dst, dst_w, dst_h) else {
        *out_info = YoteiTSharpDecodedInfo::default();
        return YoteiStatus::NotFound;
    };
    *out_info = YoteiTSharpDecodedInfo {
        base_addr: info.base_addr,
        src_width: info.src_width,
        src_height: info.src_height,
        dst_width: info.dst_width,
        dst_height: info.dst_height,
        format: info.format,
        sw_mode: info.sw_mode,
        bytes_per_pixel: info.bytes_per_pixel,
        has_nonzero_pixels: info.has_nonzero_pixels,
        fnv64: info.fnv64,
    };
    YoteiStatus::Ok
}

/// Fase 19: lee y decodifica una textura 3D (`SQ_RSRC_IMG_3D`, `sw_mode == 0` lineal) a `RGBA16F`
/// (`dst_rgba16f` con `dst_len_u16 >= width * height * depth * 4` elementos `u16`), sin sostener mutex.
///
/// # Safety
/// `dst_rgba16f` y `out_info` deben ser validos; `dst_rgba16f` debe tener `dst_len_u16` elementos `u16`.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_copy_srt_tsharp3d_rgba16f(
    srt_ptr: u64,
    dword_offset: i32,
    dst_rgba16f: *mut u16,
    dst_len_u16: usize,
    out_info: *mut YoteiTSharpDecodedInfo,
) -> YoteiStatus {
    if dst_rgba16f.is_null() || out_info.is_null() || dst_len_u16 == 0 {
        return YoteiStatus::InvalidArg;
    }
    let Some(t_desc) = yotei_hle::pm4::read_srt_tsharp_at_dword(srt_ptr, dword_offset) else {
        *out_info = YoteiTSharpDecodedInfo::default();
        return YoteiStatus::NotFound;
    };
    let dst = std::slice::from_raw_parts_mut(dst_rgba16f, dst_len_u16);
    let Some(info) = t_desc.decode_3d_to_rgba16f(dst) else {
        *out_info = YoteiTSharpDecodedInfo::default();
        return YoteiStatus::NotFound;
    };
    *out_info = YoteiTSharpDecodedInfo {
        base_addr: info.base_addr,
        src_width: info.src_width,
        src_height: info.src_height,
        dst_width: info.dst_width,
        dst_height: info.dst_height,
        format: info.format,
        sw_mode: info.sw_mode,
        bytes_per_pixel: info.bytes_per_pixel,
        has_nonzero_pixels: info.has_nonzero_pixels,
        fnv64: info.fnv64,
    };
    YoteiStatus::Ok
}

/// Fase 19: copia el snapshot inmutable de SRT/`V#`/`vs_smem` capturado en `record_draw`
/// para `draw_seq` (evita carreras TOCTOU contra el ring buffer del invitado tras EOP).
///
/// # Safety
/// Los punteros de salida deben ser validos; `dst_*` pueden ser nulos si su `*_cap` es 0.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_pm4_copy_draw_snapshot(
    runtime: *mut YoteiRuntime,
    draw_seq: u64,
    dst_srt: *mut u8,
    srt_cap: usize,
    out_srt_len: *mut usize,
    vs_mubuf_slot: i32,
    dst_vsharp: *mut u8,
    vsharp_cap: usize,
    out_vsharp_len: *mut usize,
    vs_smem_slot: i32,
    dst_vs_smem: *mut u8,
    vs_smem_cap: usize,
    out_vs_smem_len: *mut usize,
) -> YoteiStatus {
    if runtime.is_null() {
        return YoteiStatus::InvalidArg;
    }
    if !out_srt_len.is_null() {
        *out_srt_len = 0;
    }
    if !out_vsharp_len.is_null() {
        *out_vsharp_len = 0;
    }
    if !out_vs_smem_len.is_null() {
        *out_vs_smem_len = 0;
    }
    let srt_slice: &mut [u8] = if !dst_srt.is_null() && srt_cap > 0 {
        std::slice::from_raw_parts_mut(dst_srt, srt_cap)
    } else {
        &mut []
    };
    let v_slice: &mut [u8] = if !dst_vsharp.is_null() && vsharp_cap > 0 {
        std::slice::from_raw_parts_mut(dst_vsharp, vsharp_cap)
    } else {
        &mut []
    };
    let vs_smem_slice: &mut [u8] = if !dst_vs_smem.is_null() && vs_smem_cap > 0 {
        std::slice::from_raw_parts_mut(dst_vs_smem, vs_smem_cap)
    } else {
        &mut []
    };
    let runtime = &*runtime;
    let disp = runtime.dispatcher.lock().unwrap_or_else(|e| e.into_inner());
    let Some((slen, vlen, vss_len)) = disp.state.agc.pm4.copy_draw_snapshot(
        draw_seq,
        srt_slice,
        vs_mubuf_slot,
        v_slice,
        vs_smem_slot,
        vs_smem_slice,
    ) else {
        return YoteiStatus::NotFound;
    };
    if !out_srt_len.is_null() {
        *out_srt_len = slen;
    }
    if !out_vsharp_len.is_null() {
        *out_vsharp_len = vlen;
    }
    if !out_vs_smem_len.is_null() {
        *out_vs_smem_len = vss_len;
    }
    YoteiStatus::Ok
}

/// Fase 25: copia el snapshot inmutable del index buffer capturado para un `DRAW_INDEX_*`.
///
/// # Safety
/// `runtime` debe ser valido; `dst_index` puede ser nulo si `index_cap == 0`.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_pm4_copy_draw_index_snapshot(
    runtime: *mut YoteiRuntime,
    draw_seq: u64,
    dst_index: *mut u8,
    index_cap: usize,
    out_index_len: *mut usize,
) -> YoteiStatus {
    if runtime.is_null() {
        return YoteiStatus::InvalidArg;
    }
    if !out_index_len.is_null() {
        *out_index_len = 0;
    }
    let idx_slice: &mut [u8] = if !dst_index.is_null() && index_cap > 0 {
        std::slice::from_raw_parts_mut(dst_index, index_cap)
    } else {
        &mut []
    };
    let runtime = &*runtime;
    let disp = runtime.dispatcher.lock().unwrap_or_else(|e| e.into_inner());
    let Some(ilen) = disp.state.agc.pm4.copy_draw_index_snapshot(draw_seq, idx_slice) else {
        return YoteiStatus::NotFound;
    };
    if !out_index_len.is_null() {
        *out_index_len = ilen;
    }
    YoteiStatus::Ok
}

/// Fase 19: copia el snapshot inmutable de SRT/`V#` capturado en `record_dispatch`
/// para `dispatch_seq` (evita carreras TOCTOU contra el ring buffer del invitado tras EOP).
///
/// # Safety
/// Los punteros de salida deben ser validos; `dst_*` pueden ser nulos si su `*_cap` es 0.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_pm4_copy_dispatch_snapshot(
    runtime: *mut YoteiRuntime,
    dispatch_seq: u64,
    dst_srt: *mut u8,
    srt_cap: usize,
    out_srt_len: *mut usize,
    dst_vsharp: *mut u8,
    vsharp_cap: usize,
    out_vsharp_len: *mut usize,
) -> YoteiStatus {
    if runtime.is_null() {
        return YoteiStatus::InvalidArg;
    }
    if !out_srt_len.is_null() {
        *out_srt_len = 0;
    }
    if !out_vsharp_len.is_null() {
        *out_vsharp_len = 0;
    }
    let srt_slice: &mut [u8] = if !dst_srt.is_null() && srt_cap > 0 {
        std::slice::from_raw_parts_mut(dst_srt, srt_cap)
    } else {
        &mut []
    };
    let v_slice: &mut [u8] = if !dst_vsharp.is_null() && vsharp_cap > 0 {
        std::slice::from_raw_parts_mut(dst_vsharp, vsharp_cap)
    } else {
        &mut []
    };
    let runtime = &*runtime;
    let disp = runtime.dispatcher.lock().unwrap_or_else(|e| e.into_inner());
    let Some((slen, vlen)) = disp
        .state
        .agc
        .pm4
        .copy_dispatch_snapshot(dispatch_seq, srt_slice, v_slice)
    else {
        return YoteiStatus::NotFound;
    };
    if !out_srt_len.is_null() {
        *out_srt_len = slen;
    }
    if !out_vsharp_len.is_null() {
        *out_vsharp_len = vlen;
    }
    YoteiStatus::Ok
}

/// Fase 19: lee metadatos de un descriptor `T#` desde bytes SRT snapshoteados sin leer RAM viva.
///
/// # Safety
/// Los punteros deben ser validos.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_peek_srt_bytes_tsharp_ext(
    srt_bytes: *const u8,
    srt_len: usize,
    dword_offset: i32,
    out_base_addr: *mut u64,
    out_width: *mut u32,
    out_height: *mut u32,
    out_depth: *mut u32,
    out_img_type: *mut u8,
) -> YoteiStatus {
    if srt_bytes.is_null()
        || out_base_addr.is_null()
        || out_width.is_null()
        || out_height.is_null()
        || out_depth.is_null()
        || out_img_type.is_null()
    {
        return YoteiStatus::InvalidArg;
    }
    *out_base_addr = 0;
    *out_width = 0;
    *out_height = 0;
    *out_depth = 0;
    *out_img_type = 0;
    let srt = std::slice::from_raw_parts(srt_bytes, srt_len);
    let Some(desc) = yotei_hle::pm4::read_tsharp_from_srt_bytes(srt, dword_offset) else {
        return YoteiStatus::NotFound;
    };
    *out_base_addr = desc.base_addr;
    *out_width = desc.width;
    *out_height = desc.height;
    *out_depth = desc.depth;
    *out_img_type = desc.img_type;
    YoteiStatus::Ok
}

/// Fase 19: decodifica a RGBA8 un `T#` cuyo descriptor proviene del snapshot SRT inmutable.
///
/// # Safety
/// `srt_bytes`, `dst_rgba` y `out_info` deben ser validos.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_copy_srt_bytes_tsharp_rgba8(
    srt_bytes: *const u8,
    srt_len: usize,
    dword_offset: i32,
    dst_rgba: *mut u8,
    dst_w: u32,
    dst_h: u32,
    out_info: *mut YoteiTSharpDecodedInfo,
) -> YoteiStatus {
    if srt_bytes.is_null() || dst_rgba.is_null() || out_info.is_null() || dst_w == 0 || dst_h == 0 {
        return YoteiStatus::InvalidArg;
    }
    let Some(byte_len) = (dst_w as usize)
        .checked_mul(dst_h as usize)
        .and_then(|px| px.checked_mul(4))
    else {
        return YoteiStatus::InvalidArg;
    };
    let srt = std::slice::from_raw_parts(srt_bytes, srt_len);
    let Some(t_desc) = yotei_hle::pm4::read_tsharp_from_srt_bytes(srt, dword_offset) else {
        *out_info = YoteiTSharpDecodedInfo::default();
        return YoteiStatus::NotFound;
    };
    let dst = std::slice::from_raw_parts_mut(dst_rgba, byte_len);
    let Some(info) = t_desc.decode_to_rgba8(dst, dst_w, dst_h) else {
        *out_info = YoteiTSharpDecodedInfo::default();
        return YoteiStatus::NotFound;
    };
    *out_info = YoteiTSharpDecodedInfo {
        base_addr: info.base_addr,
        src_width: info.src_width,
        src_height: info.src_height,
        dst_width: info.dst_width,
        dst_height: info.dst_height,
        format: info.format,
        sw_mode: info.sw_mode,
        bytes_per_pixel: info.bytes_per_pixel,
        has_nonzero_pixels: info.has_nonzero_pixels,
        fnv64: info.fnv64,
    };
    YoteiStatus::Ok
}

/// Fase 28: extrae y linealiza los bloques 4x4 de un `T#` BCn (`BC6H`/`BC7`/etc.)
/// en `dst_blocks` sin decodificacion CPU para subida nativa a `VkImage` comprimida.
///
/// # Safety
/// `srt_bytes`, `dst_blocks` y `out_info` deben ser punteros validos.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_copy_srt_bytes_tsharp_bcn(
    srt_bytes: *const u8,
    srt_len: usize,
    dword_offset: i32,
    dst_blocks: *mut u8,
    dst_cap: usize,
    out_info: *mut YoteiTSharpBcnInfo,
) -> YoteiStatus {
    if srt_bytes.is_null() || dst_blocks.is_null() || out_info.is_null() || dst_cap == 0 {
        return YoteiStatus::InvalidArg;
    }
    *out_info = YoteiTSharpBcnInfo::default();
    let srt = std::slice::from_raw_parts(srt_bytes, srt_len);
    let Some(t_desc) = yotei_hle::pm4::read_tsharp_from_srt_bytes(srt, dword_offset) else {
        return YoteiStatus::NotFound;
    };
    let dst = std::slice::from_raw_parts_mut(dst_blocks, dst_cap);
    let Some(info) = t_desc.detile_bcn_blocks(dst) else {
        return YoteiStatus::NotFound;
    };
    *out_info = YoteiTSharpBcnInfo {
        base_addr: info.base_addr,
        width: info.width,
        height: info.height,
        blocks_w: info.blocks_w,
        blocks_h: info.blocks_h,
        block_bytes: info.block_bytes,
        format: info.format,
        sw_mode: info.sw_mode,
        dst_sel: info.dst_sel,
        has_nonzero_blocks: info.has_nonzero_blocks,
        fnv64: info.fnv64,
    };
    YoteiStatus::Ok
}

/// Fase 28: consulta formato y `dst_sel` de un `T#` dentro del snapshot SRT.
///
/// # Safety
/// `srt_bytes`, `out_format` y `out_dst_sel` deben ser punteros validos.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_peek_srt_bytes_tsharp_format(
    srt_bytes: *const u8,
    srt_len: usize,
    dword_offset: i32,
    out_format: *mut u16,
    out_dst_sel: *mut u16,
) -> YoteiStatus {
    if srt_bytes.is_null() || out_format.is_null() || out_dst_sel.is_null() {
        return YoteiStatus::InvalidArg;
    }
    *out_format = 0;
    *out_dst_sel = 0;
    let srt = std::slice::from_raw_parts(srt_bytes, srt_len);
    let Some(t_desc) = yotei_hle::pm4::read_tsharp_from_srt_bytes(srt, dword_offset) else {
        return YoteiStatus::NotFound;
    };
    *out_format = t_desc.format;
    *out_dst_sel = (t_desc.raw[3] & 0x0FFF) as u16;
    YoteiStatus::Ok
}

/// Fase 26 B3: hash FNV-64 ultrarrapido sobre la memoria cruda del `T#` apuntado por `srt_bytes`
/// para validar cache GPU persistente de atlas HD (`<= 2048x2048`) sin re-decodificar cada frame.
///
/// # Safety
/// `srt_bytes` y `out_hash` deben ser validos.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_hash_srt_bytes_tsharp(
    srt_bytes: *const u8,
    srt_len: usize,
    dword_offset: i32,
    out_hash: *mut u64,
) -> YoteiStatus {
    if srt_bytes.is_null() || out_hash.is_null() {
        return YoteiStatus::InvalidArg;
    }
    *out_hash = 0;
    let srt = std::slice::from_raw_parts(srt_bytes, srt_len);
    let Some(t_desc) = yotei_hle::pm4::read_tsharp_from_srt_bytes(srt, dword_offset) else {
        return YoteiStatus::NotFound;
    };
    let Some(h) = t_desc.quick_raw_hash() else {
        return YoteiStatus::NotFound;
    };
    *out_hash = h;
    YoteiStatus::Ok
}

/// Fase 19: decodifica a RGBA16F una textura 3D cuyo descriptor `T#` proviene del snapshot SRT.
///
/// # Safety
/// `srt_bytes`, `dst_rgba16f` y `out_info` deben ser validos.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_copy_srt_bytes_tsharp3d_rgba16f(
    srt_bytes: *const u8,
    srt_len: usize,
    dword_offset: i32,
    dst_rgba16f: *mut u16,
    dst_len_u16: usize,
    out_info: *mut YoteiTSharpDecodedInfo,
) -> YoteiStatus {
    if srt_bytes.is_null() || dst_rgba16f.is_null() || out_info.is_null() || dst_len_u16 == 0 {
        return YoteiStatus::InvalidArg;
    }
    let srt = std::slice::from_raw_parts(srt_bytes, srt_len);
    let Some(t_desc) = yotei_hle::pm4::read_tsharp_from_srt_bytes(srt, dword_offset) else {
        *out_info = YoteiTSharpDecodedInfo::default();
        return YoteiStatus::NotFound;
    };
    let dst = std::slice::from_raw_parts_mut(dst_rgba16f, dst_len_u16);
    let Some(info) = t_desc.decode_3d_to_rgba16f(dst) else {
        *out_info = YoteiTSharpDecodedInfo::default();
        return YoteiStatus::NotFound;
    };
    *out_info = YoteiTSharpDecodedInfo {
        base_addr: info.base_addr,
        src_width: info.src_width,
        src_height: info.src_height,
        dst_width: info.dst_width,
        dst_height: info.dst_height,
        format: info.format,
        sw_mode: info.sw_mode,
        bytes_per_pixel: info.bytes_per_pixel,
        has_nonzero_pixels: info.has_nonzero_pixels,
        fnv64: info.fnv64,
    };
    YoteiStatus::Ok
}

/// Fase 19/26: pre-resuelve hasta 16 slots de la tabla indirecta SMEM de Fragment usando
/// los descriptores `V#` de la SRT snapshoteada y/o `ps_ud[0..31]` (`ps_ud` puede ser nulo).
///
/// # Safety
/// `srt_dwords`, `byte_offsets` y `dst` deben ser punteros validos (`dst_cap >= 2048`).
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_fill_indirect_smem_table_from_bytes(
    srt_bytes: *const u8,
    srt_len: usize,
    ps_ud: *const u32,
    extra_snap: *const u8,
    extra_len: usize,
    srt_dwords: *const i32,
    byte_offsets: *const i32,
    dst: *mut u8,
    dst_cap: usize,
) -> YoteiStatus {
    if srt_dwords.is_null()
        || byte_offsets.is_null()
        || dst.is_null()
        || dst_cap < 2048
    {
        return YoteiStatus::InvalidArg;
    }
    let srt = if srt_bytes.is_null() || srt_len == 0 {
        &[][..]
    } else {
        std::slice::from_raw_parts(srt_bytes, srt_len)
    };
    let ps_ud_opt = if ps_ud.is_null() {
        None
    } else {
        Some(&*(ps_ud as *const [u32; 32]))
    };
    let extra = if extra_snap.is_null() || extra_len == 0 {
        &[][..]
    } else {
        std::slice::from_raw_parts(extra_snap, extra_len)
    };
    let dws: &[i32; 16] = &*(srt_dwords as *const [i32; 16]);
    let offs: &[i32; 16] = &*(byte_offsets as *const [i32; 16]);
    let out = std::slice::from_raw_parts_mut(dst, dst_cap);
    if yotei_hle::pm4::fill_indirect_smem_table_from_snapshot(srt, ps_ud_opt, extra, dws, offs, out) {
        YoteiStatus::Ok
    } else {
        YoteiStatus::NotFound
    }
}

/// Fase 26: lee un descriptor `V#` exacto desde bytes SRT snapshoteados sin lock ni lectura de RAM viva.
///
/// # Safety
/// `srt_bytes` y `out_info` deben ser punteros validos.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_peek_srt_bytes_vsharp(
    srt_bytes: *const u8,
    srt_len: usize,
    dword_offset: i32,
    out_info: *mut YoteiVSharpInfo,
) -> YoteiStatus {
    if srt_bytes.is_null() || out_info.is_null() {
        return YoteiStatus::InvalidArg;
    }
    *out_info = YoteiVSharpInfo::default();
    let srt = std::slice::from_raw_parts(srt_bytes, srt_len);
    let Some(desc) = yotei_hle::pm4::read_vsharp_from_srt_bytes(srt, dword_offset) else {
        return YoteiStatus::NotFound;
    };
    *out_info = YoteiVSharpInfo {
        base_addr: desc.base_addr,
        byte_size: desc.byte_size(),
        stride: desc.stride,
        num_records: desc.num_records,
        format: desc.format,
        format_code: yotei_hle::pm4::vsharp_format_code(desc.format),
        attr_byte_off: 0,
        instanced: false,
    };
    YoteiStatus::Ok
}

/// Fase 26: resuelve un slot `Set 0 binding 7[slot]` para Vertex Shader (`kind`: 1=SRT_DWORD,
/// 2=INLINE_UD, 3=VS_FETCH_TABLE, 4=VS_SUB_SRT).
///
/// # Safety
/// `vs_ud` y `out_info` deben ser punteros validos; `srt_bytes` puede ser nulo si `kind != 1`.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_resolve_vs_ssbo_slot(
    vs_ud: *const u32,
    vs_srt_ptr: u64,
    ps_srt_ptr: u64,
    srt_bytes: *const u8,
    srt_len: usize,
    extra_snap: *const u8,
    extra_len: usize,
    kind: u8,
    arg0: i32,
    arg1: i32,
    out_info: *mut YoteiVSharpInfo,
) -> YoteiStatus {
    if vs_ud.is_null() || out_info.is_null() {
        return YoteiStatus::InvalidArg;
    }
    *out_info = YoteiVSharpInfo::default();
    let vs_ud_arr: &[u32; 32] = &*(vs_ud as *const [u32; 32]);
    let resolved = match kind {
        1 => {
            let ud_sgpr = ((arg0 >> 16) & 0xFF) as u8;
            let dw_off = arg0 & 0xFFFF;
            let base_ptr = if ud_sgpr != 0 {
                yotei_hle::pm4::vs_sgpr_to_ud_index(ud_sgpr)
                    .and_then(|idx| yotei_hle::pm4::read_ud_ptr64(vs_ud_arr, idx))
            } else if vs_srt_ptr >= 0x10000 {
                Some(vs_srt_ptr)
            } else {
                None
            };
            let desc_opt = if let Some(base) = base_ptr {
                let mut from_snap = None;
                if base == vs_srt_ptr && !extra_snap.is_null() && extra_len > 0 {
                    let extra = std::slice::from_raw_parts(extra_snap, extra_len);
                    if let Some(vs_snap) = yotei_hle::pm4::read_cbv_snap_entry(
                        extra,
                        yotei_hle::pm4::PM4_VS_SRT_SNAP_KEY,
                    ) {
                        from_snap = yotei_hle::pm4::read_vsharp_from_srt_bytes(vs_snap, dw_off);
                    }
                }
                if from_snap.is_none()
                    && (base == ps_srt_ptr || (ps_srt_ptr == 0 && base == vs_srt_ptr))
                    && !srt_bytes.is_null()
                    && srt_len >= 16
                {
                    let srt = std::slice::from_raw_parts(srt_bytes, srt_len);
                    from_snap = yotei_hle::pm4::read_vsharp_from_srt_bytes(srt, dw_off);
                }
                from_snap.or_else(|| {
                    (dw_off >= 0)
                        .then_some(base)
                        .and_then(|b| b.checked_add((dw_off as u64).saturating_mul(4)))
                        .and_then(yotei_hle::pm4::read_guest_vsharp_at)
                })
            } else if ud_sgpr == 0 && !srt_bytes.is_null() && srt_len >= 16 {
                let srt = std::slice::from_raw_parts(srt_bytes, srt_len);
                yotei_hle::pm4::read_vsharp_from_srt_bytes(srt, dw_off)
            } else {
                None
            };
            desc_opt.map(|desc| yotei_hle::pm4::ResolvedVsSsboSlot {
                desc,
                format_code: yotei_hle::pm4::vsharp_format_code(desc.format),
                attr_byte_off: 0,
                instanced: false,
            })
        }
        2 => {
            if arg0 >= 0 && arg0 < 40 {
                yotei_hle::pm4::vs_sgpr_to_ud_index(arg0 as u8)
                    .and_then(|idx| yotei_hle::pm4::read_inline_vsharp_from_ud(vs_ud_arr, idx))
                    .map(|desc| yotei_hle::pm4::ResolvedVsSsboSlot {
                        desc,
                        format_code: yotei_hle::pm4::vsharp_format_code(desc.format),
                        attr_byte_off: 0,
                        instanced: false,
                    })
            } else {
                None
            }
        }
        3 => {
            let extra = if !extra_snap.is_null() && extra_len > 0 {
                std::slice::from_raw_parts(extra_snap, extra_len)
            } else {
                &[]
            };
            yotei_hle::pm4::resolve_vs_fetch_table_slot_with_snap(
                vs_ud_arr,
                vs_srt_ptr,
                extra,
                arg0,
                arg1,
            )
        }
        4 => {
            let extra = if !extra_snap.is_null() && extra_len > 0 {
                std::slice::from_raw_parts(extra_snap, extra_len)
            } else {
                &[]
            };
            yotei_hle::pm4::resolve_vs_sub_srt_slot_with_snap(
                vs_ud_arr,
                vs_srt_ptr,
                extra,
                arg0,
                arg1,
            )
        }
        _ => None,
    };
    let Some(r) = resolved else {
        return YoteiStatus::NotFound;
    };
    *out_info = YoteiVSharpInfo {
        base_addr: r.desc.base_addr,
        byte_size: r.desc.byte_size(),
        stride: r.desc.stride,
        num_records: r.desc.num_records,
        format: r.desc.format,
        format_code: r.format_code,
        attr_byte_off: r.attr_byte_off,
        instanced: r.instanced,
    };
    YoteiStatus::Ok
}

/// Fase 31 (ABI v33): resuelve un slot `Set 0 binding 7[12..23]` para Fragment Shader
/// (`kind`: 1=SRT_DWORD, 2=INLINE_UD, 4=SUB_SRT) usando `ps_ud[0..31]` directo (sin `-8`),
/// `ps_srt_ptr` y el snapshot `srt_bytes`.
///
/// # Safety
/// `ps_ud` y `out_info` deben ser punteros validos; `srt_bytes` puede ser nulo.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_resolve_ps_ssbo_slot(
    ps_ud: *const u32,
    ps_srt_ptr: u64,
    srt_bytes: *const u8,
    srt_len: usize,
    kind: u8,
    arg0: i32,
    arg1: i32,
    out_info: *mut YoteiVSharpInfo,
) -> YoteiStatus {
    if ps_ud.is_null() || out_info.is_null() {
        return YoteiStatus::InvalidArg;
    }
    *out_info = YoteiVSharpInfo::default();
    let ps_ud_arr: &[u32; 32] = &*(ps_ud as *const [u32; 32]);
    let srt_opt = if !srt_bytes.is_null() && srt_len >= 16 {
        Some(std::slice::from_raw_parts(srt_bytes, srt_len))
    } else {
        None
    };
    let resolved = match kind {
        1 => {
            let ud_sgpr = ((arg0 >> 16) & 0xFF) as u8;
            let dw_off = arg0 & 0xFFFF;
            let base_ptr = if ud_sgpr != 0 {
                if (ud_sgpr as usize) + 2 <= 32 {
                    yotei_hle::pm4::read_ud_ptr64(ps_ud_arr, ud_sgpr as usize)
                } else {
                    None
                }
            } else if ps_srt_ptr >= 0x10000 {
                Some(ps_srt_ptr)
            } else {
                None
            };
            let desc_opt = if let Some(base) = base_ptr {
                let from_snap = if base == ps_srt_ptr {
                    srt_opt.and_then(|srt| yotei_hle::pm4::read_vsharp_from_srt_bytes(srt, dw_off))
                } else {
                    None
                };
                from_snap.or_else(|| {
                    (dw_off >= 0)
                        .then_some(base)
                        .and_then(|b| b.checked_add((dw_off as u64).saturating_mul(4)))
                        .and_then(yotei_hle::pm4::read_guest_vsharp_at)
                })
            } else if ud_sgpr == 0 {
                srt_opt.and_then(|srt| yotei_hle::pm4::read_vsharp_from_srt_bytes(srt, dw_off))
            } else {
                None
            };
            desc_opt.map(|desc| yotei_hle::pm4::ResolvedVsSsboSlot {
                desc,
                format_code: yotei_hle::pm4::vsharp_format_code(desc.format),
                attr_byte_off: 0,
                instanced: false,
            })
        }
        2 => {
            if arg0 >= 0 && (arg0 as usize) + 4 <= 32 {
                yotei_hle::pm4::read_inline_vsharp_from_ud(ps_ud_arr, arg0 as usize).map(|desc| {
                    yotei_hle::pm4::ResolvedVsSsboSlot {
                        desc,
                        format_code: yotei_hle::pm4::vsharp_format_code(desc.format),
                        attr_byte_off: 0,
                        instanced: false,
                    }
                })
            } else {
                None
            }
        }
        4 => yotei_hle::pm4::resolve_ps_sub_srt_slot(ps_ud_arr, ps_srt_ptr, srt_opt, arg0, arg1),
        _ => None,
    };
    let Some(r) = resolved else {
        return YoteiStatus::NotFound;
    };
    *out_info = YoteiVSharpInfo {
        base_addr: r.desc.base_addr,
        byte_size: r.desc.byte_size(),
        stride: r.desc.stride,
        num_records: r.desc.num_records,
        format: r.desc.format,
        format_code: r.format_code,
        attr_byte_off: r.attr_byte_off,
        instanced: r.instanced,
    };
    YoteiStatus::Ok
}

/// Fase 28/31: resuelve un slot SSBO Compute (`kind == 1` SRT/UD ptr, `kind == 2` inline UD
/// o `kind == 4` sub-SRT) usando `cs_ud[0..15]` y `cs_srt_ptr`.
///
/// # Safety
/// `cs_ud` y `out_info` deben ser punteros validos.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_resolve_cs_ssbo_slot(
    cs_ud: *const u32,
    cs_srt_ptr: u64,
    kind: u8,
    arg0: i32,
    arg1: i32,
    out_info: *mut YoteiVSharpInfo,
) -> YoteiStatus {
    if cs_ud.is_null() || out_info.is_null() {
        return YoteiStatus::InvalidArg;
    }
    *out_info = YoteiVSharpInfo::default();
    let cs_ud_arr: &[u32; 16] = &*(cs_ud as *const [u32; 16]);
    let resolved = match kind {
        1 => {
            let ud_sgpr = ((arg0 >> 16) & 0xFF) as u8;
            let dw_off = arg0 & 0xFFFF;
            let base_ptr = if ud_sgpr != 0 {
                if (ud_sgpr as usize) + 2 <= 16 {
                    yotei_hle::pm4::read_ud_ptr64(cs_ud_arr, ud_sgpr as usize)
                } else {
                    None
                }
            } else if cs_srt_ptr >= 0x10000 {
                Some(cs_srt_ptr)
            } else {
                None
            };
            base_ptr
                .filter(|_| dw_off >= 0)
                .and_then(|b| b.checked_add((dw_off as u64).saturating_mul(4)))
                .and_then(yotei_hle::pm4::read_guest_vsharp_at)
                .map(|desc| yotei_hle::pm4::ResolvedVsSsboSlot {
                    desc,
                    format_code: yotei_hle::pm4::vsharp_format_code(desc.format),
                    attr_byte_off: 0,
                    instanced: false,
                })
        }
        2 => {
            if arg0 >= 0 && (arg0 as usize) + 4 <= 16 {
                yotei_hle::pm4::read_inline_vsharp_from_ud(cs_ud_arr, arg0 as usize).map(|desc| {
                    yotei_hle::pm4::ResolvedVsSsboSlot {
                        desc,
                        format_code: yotei_hle::pm4::vsharp_format_code(desc.format),
                        attr_byte_off: 0,
                        instanced: false,
                    }
                })
            } else {
                None
            }
        }
        4 => yotei_hle::pm4::resolve_cs_sub_srt_slot(cs_ud_arr, cs_srt_ptr, arg0, arg1),
        _ => None,
    };
    let Some(r) = resolved else {
        return YoteiStatus::NotFound;
    };
    *out_info = YoteiVSharpInfo {
        base_addr: r.desc.base_addr,
        byte_size: r.desc.byte_size(),
        stride: r.desc.stride,
        num_records: r.desc.num_records,
        format: r.desc.format,
        format_code: r.format_code,
        attr_byte_off: r.attr_byte_off,
        instanced: r.instanced,
    };
    YoteiStatus::Ok
}

/// Fase 26: puebla las regiones SMEM de Vertex (`dwords 512..1535` para 4 CBVs de 1 KiB y
/// `dwords 1536..1791` para 2 SRTs de 512 B) dentro de un buffer `Set 0 binding 2` de 8 KiB.
///
/// # Safety
/// `vs_ud`, `vs_cbv_sbases`, `vs_srt_sbases` y `dst` deben ser punteros validos (`dst_cap >= 7168`).
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_fill_vs_smem_regions(
    vs_ud: *const u32,
    vs_srt_ptr: u64,
    vs_cbv_sbases: *const i8,
    vs_srt_sbases: *const i8,
    vs_vsharps_flat: *const u8,
    vs_vsharp_stride: usize,
    vs_vsharp_lens: *const usize,
    extra_snap: *const u8,
    extra_len: usize,
    dst: *mut u8,
    dst_cap: usize,
) -> YoteiStatus {
    if vs_ud.is_null()
        || vs_cbv_sbases.is_null()
        || vs_srt_sbases.is_null()
        || dst.is_null()
        || dst_cap < 7168
    {
        return YoteiStatus::InvalidArg;
    }
    let vs_ud_arr: &[u32; 32] = &*(vs_ud as *const [u32; 32]);
    let cbvs: &[i8; 4] = &*(vs_cbv_sbases as *const [i8; 4]);
    let srts: &[i8; 2] = &*(vs_srt_sbases as *const [i8; 2]);
    let mut vs_snaps: [&[u8]; 4] = [&[]; 4];
    if !vs_vsharps_flat.is_null() && !vs_vsharp_lens.is_null() && vs_vsharp_stride > 0 {
        for k in 0..4 {
            let len = (*vs_vsharp_lens.add(k)).min(vs_vsharp_stride);
            if len > 0 {
                vs_snaps[k] = std::slice::from_raw_parts(vs_vsharps_flat.add(k * vs_vsharp_stride), len);
            }
        }
    }
    let extra = if extra_snap.is_null() || extra_len == 0 {
        &[][..]
    } else {
        std::slice::from_raw_parts(extra_snap, extra_len)
    };
    let vs_srt_snap = yotei_hle::pm4::read_cbv_snap_entry(extra, yotei_hle::pm4::PM4_VS_SRT_SNAP_KEY).unwrap_or(&[]);
    let out = std::slice::from_raw_parts_mut(dst, dst_cap);
    if yotei_hle::pm4::fill_vs_smem_regions(vs_ud_arr, vs_srt_ptr, cbvs, srts, &vs_snaps, vs_srt_snap, out) {
        YoteiStatus::Ok
    } else {
        YoteiStatus::NotFound
    }
}

/// Fase 13: consulta aciertos/fallos del cache global de rangos de memoria invitada.
///
/// # Safety
/// `out_stats` debe ser un puntero valido.
#[no_mangle]
pub unsafe extern "C" fn yotei_guest_range_cache_report(
    out_stats: *mut YoteiGuestRangeCacheStats,
) -> YoteiStatus {
    if out_stats.is_null() {
        return YoteiStatus::InvalidArg;
    }
    let (hits, misses) = guest_range_cache_stats();
    *out_stats = YoteiGuestRangeCacheStats { hits, misses };
    YoteiStatus::Ok
}

/// Fase 25: registra un rango RW comprometido (pilas invitadas, demand-commit VEH)
/// en `GuestRangeCache` para evitar misses repetidos de `VirtualQuery`.
#[no_mangle]
pub extern "C" fn yotei_guest_range_register_rw(addr: u64, len: usize) {
    register_guest_rw_range(addr, len);
}

/// Fase 25: desregistra un rango de `GuestRangeCache` antes de liberarlo con `VirtualFree`.
#[no_mangle]
pub extern "C" fn yotei_guest_range_unregister(addr: u64, len: usize) {
    unregister_guest_range(addr, len);
}

/// Fase 9: audita en seco hasta `max_shaders` del catalogo real `sce::Agc::Shader` capturado
/// en `AgcState` usando `yotei-shader-lifter` (`decode_rdna2` + `lift_rdna2_stage`).
///
/// Valida cada buffer de bytecode RDNA2 con `ensure_guest_range_readable` antes de leerlo.
///
/// # Safety
/// `runtime` y `out_report` deben ser punteros validos.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_audit_captured_shaders(
    runtime: *mut YoteiRuntime,
    max_shaders: u32,
    out_report: *mut YoteiShaderAuditReport,
) -> YoteiStatus {
    if runtime.is_null() || out_report.is_null() {
        return YoteiStatus::InvalidArg;
    }
    let runtime = &*runtime;
    // Copiamos los metadatos de shaders bajo el lock y liberamos el Mutex antes de decodificar.
    let catalog = {
        let disp = runtime.dispatcher.lock().unwrap_or_else(|e| e.into_inner());
        disp.state.agc.shader_catalog.clone()
    };
    let mut rep = YoteiShaderAuditReport {
        catalog_count: catalog.len() as u32,
        ..YoteiShaderAuditReport::default()
    };
    let limit = if max_shaders == 0 {
        catalog.len()
    } else {
        (max_shaders as usize).min(catalog.len())
    };
    for sh in &catalog {
        if sh.valid_agc_header {
            rep.valid_header_count = rep.valid_header_count.saturating_add(1);
        }
        let st_idx = (sh.stage as usize).min(7);
        rep.stage_counts[st_idx] = rep.stage_counts[st_idx].saturating_add(1);
    }
    for sh in catalog.iter().take(limit) {
        rep.audited_count = rep.audited_count.saturating_add(1);
        // Acotamos a 64 KiB por shader para la auditoria en seco.
        let code_len = (sh.code_size as usize).clamp(4, 65536) & !3;
        if sh.code_ptr < 0x10000 || code_len < 4 || !ensure_guest_range_readable(sh.code_ptr, code_len) {
            continue;
        }
        rep.readable_code_count = rep.readable_code_count.saturating_add(1);
        let bytes = std::slice::from_raw_parts(sh.code_ptr as usize as *const u8, code_len);
        let decoded = decode_rdna2(bytes);
        rep.total_instructions = rep
            .total_instructions
            .saturating_add(decoded.instructions.len() as u64);
        rep.unknown_opcodes = rep
            .unknown_opcodes
            .saturating_add(u64::from(decoded.stats.unknown_opcodes));
        for inst in &decoded.instructions {
            match inst.kind {
                DecodedKind::Sopp { .. } => {
                    rep.sopp_count = rep.sopp_count.saturating_add(1);
                    rep.decoded_instructions = rep.decoded_instructions.saturating_add(1);
                }
                DecodedKind::Sop1 { .. }
                | DecodedKind::Sop2 { .. }
                | DecodedKind::Sopk { .. }
                | DecodedKind::Sopc { .. } => {
                    rep.sop_count = rep.sop_count.saturating_add(1);
                    rep.decoded_instructions = rep.decoded_instructions.saturating_add(1);
                }
                DecodedKind::Vop1 { .. }
                | DecodedKind::Vop2 { .. }
                | DecodedKind::Vop3 { .. }
                | DecodedKind::Vop3p { .. }
                | DecodedKind::Vopc { .. } => {
                    rep.vop_count = rep.vop_count.saturating_add(1);
                    rep.decoded_instructions = rep.decoded_instructions.saturating_add(1);
                }
                DecodedKind::Smem { .. } => {
                    rep.smem_count = rep.smem_count.saturating_add(1);
                    rep.decoded_instructions = rep.decoded_instructions.saturating_add(1);
                }
                DecodedKind::Exp { .. } => {
                    rep.exp_count = rep.exp_count.saturating_add(1);
                    rep.decoded_instructions = rep.decoded_instructions.saturating_add(1);
                }
                DecodedKind::Vintrp { .. } => {
                    rep.vintrp_count = rep.vintrp_count.saturating_add(1);
                    rep.decoded_instructions = rep.decoded_instructions.saturating_add(1);
                }
                DecodedKind::Mimg { .. }
                | DecodedKind::Mubuf { .. }
                | DecodedKind::Mtbuf { .. }
                | DecodedKind::Ds { .. }
                | DecodedKind::Flat { .. } => {
                    rep.mem_vbuf_mimg_ds_flat_count =
                        rep.mem_vbuf_mimg_ds_flat_count.saturating_add(1);
                    rep.decoded_instructions = rep.decoded_instructions.saturating_add(1);
                }
                DecodedKind::Unknown { family, .. } => match family {
                    InstFamily::Mubuf
                    | InstFamily::Mtbuf
                    | InstFamily::Mimg
                    | InstFamily::Ds
                    | InstFamily::Flat => {
                        rep.mem_vbuf_mimg_ds_flat_count =
                            rep.mem_vbuf_mimg_ds_flat_count.saturating_add(1);
                    }
                    InstFamily::Vintrp => {
                        rep.vintrp_count = rep.vintrp_count.saturating_add(1);
                    }
                    _ => {}
                },
            }
        }
        // Mapeo real de `m_stage` AGC PS5 (verificado en Fase 14): 1 = PS, 2 = VS/NGG, 0 = CS.
        let stage = match sh.stage {
            1 => ShaderStage::Fragment,
            2 | 3 | 4 | 5 => ShaderStage::Vertex,
            _ => ShaderStage::Compute,
        };
        if lift_rdna2_stage(stage, bytes).is_ok() {
            rep.lifted_ok_count = rep.lifted_ok_count.saturating_add(1);
        }
    }
    *out_report = rep;
    YoteiStatus::Ok
}

/// Fase 5: carga LLE real de `sce_module/libc.prx` con `module_id = 2` y enlaza
/// sus exports (`DT_SYMTAB`) contra la GOT y las relocalizaciones de datos de
/// `eboot.bin` (`bind_imports_from_module("libc", ...)`).
///
/// Las relocalizaciones `R_X86_64_DTPMOD64` de `libc.prx` reciben
/// `module_id = 2` para que `__tls_get_addr` resuelva su bloque TLS en la DTV
/// multimodulo (`dtv[2]`, 1128 B).
///
/// # Safety
/// `runtime` debe ser un handle valido y `out_report` escribible.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_load_lle_libc(
    runtime: *mut YoteiRuntime,
    out_report: *mut YoteiLleLoadReport,
) -> YoteiStatus {
    if runtime.is_null() || out_report.is_null() {
        return YoteiStatus::InvalidArg;
    }
    let runtime = &mut *runtime;
    let Some(root) = runtime.game_root.clone() else {
        *out_report = YoteiLleLoadReport::default();
        return YoteiStatus::NotFound;
    };
    if runtime.mapped_image.is_none() {
        *out_report = YoteiLleLoadReport::default();
        return YoteiStatus::NotFound;
    }
    let libc_path = Path::new(&root).join("sce_module").join("libc.prx");
    let mapped = {
        let disp = runtime.dispatcher.lock().unwrap_or_else(|e| e.into_inner());
        map_and_relocate_image_path_with_id(&libc_path, 2, |module, nid| {
            disp.is_known_nid(module, nid)
        })
    };
    let mapped = match mapped {
        Ok(m) => m,
        Err(_) => {
            *out_report = YoteiLleLoadReport::default();
            return YoteiStatus::NotFound;
        }
    };

    // Enlaza los imports `libc` de eboot.bin (GOT + relocs de datos) hacia los
    // exports reales de libc.prx; los slots resultantes no se sobrescriben con
    // thunks HLE.
    let link = {
        let Some(eboot) = runtime.mapped_image.as_ref() else {
            *out_report = YoteiLleLoadReport::default();
            return YoteiStatus::NotFound;
        };
        eboot.bind_imports_from_module("libc", &mapped)
    };

    let strings: Vec<(std::ffi::CString, std::ffi::CString, std::ffi::CString)> = mapped
        .jmprel_slots()
        .iter()
        .map(|slot| {
            let c = |s: &str| std::ffi::CString::new(s).unwrap_or_default();
            (c(&slot.module), c(&slot.nid), c(&slot.symbol))
        })
        .collect();
    let libc_jmprel_count = mapped.jmprel_slots().len() as u32;
    let tls_init_bytes = mapped.tls_init_data().len() as u32;
    let report = YoteiLleLoadReport {
        module_id: mapped.module_id(),
        mapped_base: mapped.base_addr(),
        reserved_bytes: mapped.reserved_bytes() as u64,
        pt_load_copied: mapped.stats.pt_load_copied,
        rela_relative_applied: mapped.stats.rela_relative_applied,
        rela_64_applied: mapped.stats.rela_64_applied,
        rela_glob_dat_applied: mapped.stats.rela_glob_dat_applied,
        rela_tls_dtpmod_applied: mapped.stats.rela_tls_dtpmod_applied,
        jmprel_bound: mapped.stats.jmprel_bound,
        exported_symbols: mapped.stats.exported_symbols,
        tls_init_bytes,
        tls_memsz: mapped.tls_memsz(),
        tls_align: mapped.tls_align(),
        dt_init_absolute: mapped.dt_init_absolute().unwrap_or(0),
        jmprel_linked_eboot: link.jmprel_linked,
        jmprel_missing_eboot: link.jmprel_missing,
        data_relocs_linked_eboot: link.data_relocs_linked,
        libc_jmprel_count,
    };
    runtime.libc_linked_eboot_slots = link.linked_slot_indices;
    runtime.libc_jmprel_slot_strings = strings;
    if let Some(prev_libc) = runtime.libc_module.take() {
        unregister_guest_range(prev_libc.base_addr(), prev_libc.reserved_bytes());
    }
    register_guest_readable_range(mapped.base_addr(), mapped.reserved_bytes());
    for seg in mapped.load_segments() {
        if (seg.flags & 2) != 0 && seg.memsz > 0 {
            let rel = seg.vaddr.saturating_sub(mapped.elf_base_vaddr());
            let avail = mapped.reserved_bytes().saturating_sub(rel as usize);
            let len = (seg.memsz as usize).min(avail);
            if len > 0 {
                register_guest_rw_range(mapped.base_addr().wrapping_add(rel), len);
            }
        }
    }
    runtime.libc_module = Some(mapped);
    *out_report = report;
    YoteiStatus::Ok
}

/// Fase 5: lee la plantilla `PT_TLS` de `libc.prx` cargado en modo LLE
/// (esperado: 384 B de datos iniciales, `memsz = 1128`, `align = 16`).
///
/// # Safety
/// Todos los punteros de salida deben ser no nulos y escribibles.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_get_libc_tls(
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
    let Some(img) = runtime.libc_module.as_ref() else {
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

/// Fase 5: numero de slots `JMPREL` propios de `libc.prx` (114).
///
/// # Safety
/// `runtime` debe ser un handle valido y `out_count` escribible.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_libc_jmprel_slot_count(
    runtime: *mut YoteiRuntime,
    out_count: *mut u32,
) -> YoteiStatus {
    if runtime.is_null() || out_count.is_null() {
        return YoteiStatus::InvalidArg;
    }
    let runtime = &mut *runtime;
    let Some(img) = runtime.libc_module.as_ref() else {
        *out_count = 0;
        return YoteiStatus::NotFound;
    };
    *out_count = img.jmprel_slots().len() as u32;
    YoteiStatus::Ok
}

/// Fase 5: devuelve los metadatos de un slot `JMPREL` de `libc.prx`
/// (`got_absolute = base de libc.prx + got_vaddr`).
///
/// # Safety
/// `runtime` debe ser un handle valido y `out_slot` escribible.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_libc_jmprel_slot(
    runtime: *mut YoteiRuntime,
    slot_index: u32,
    out_slot: *mut YoteiJmprelSlot,
) -> YoteiStatus {
    if runtime.is_null() || out_slot.is_null() {
        return YoteiStatus::InvalidArg;
    }
    let runtime = &mut *runtime;
    let Some(img) = runtime.libc_module.as_ref() else {
        return YoteiStatus::NotFound;
    };
    let Some(slot) = img.jmprel_slots().get(slot_index as usize) else {
        return YoteiStatus::InvalidArg;
    };
    let Some(strings) = runtime.libc_jmprel_slot_strings.get(slot_index as usize) else {
        return YoteiStatus::NotFound;
    };
    let disp = runtime.dispatcher.lock().unwrap_or_else(|e| e.into_inner());
    *out_slot = YoteiJmprelSlot {
        slot_index: slot.slot_index,
        got_vaddr: slot.got_vaddr,
        got_absolute: img.base_addr().wrapping_add(slot.got_vaddr),
        module_utf8: strings.0.as_ptr(),
        nid_utf8: strings.1.as_ptr(),
        symbol_utf8: strings.2.as_ptr(),
        known_in_hle: disp.is_known_nid(&slot.module, &slot.nid),
        implemented_in_hle: disp.is_implemented_nid(&slot.module, &slot.nid),
    };
    YoteiStatus::Ok
}

/// Fase 5: parchea en vivo un slot `JMPREL` de `libc.prx` (GOT de la PRX) con un
/// thunk del segundo `AbiTrampolinePool`. Devuelve el valor previo si `out_previous`
/// no es nulo.
///
/// # Safety
/// `runtime` debe ser un handle valido; `out_previous` puede ser nulo o escribible.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_patch_libc_jmprel_slot(
    runtime: *mut YoteiRuntime,
    slot_index: u32,
    trampoline_addr: u64,
    out_previous: *mut u64,
) -> YoteiStatus {
    if runtime.is_null() || trampoline_addr == 0 {
        return YoteiStatus::InvalidArg;
    }
    let runtime = &mut *runtime;
    let Some(img) = runtime.libc_module.as_ref() else {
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

/// Fase 5: despacha una llamada viva desde un thunk de un slot `JMPREL` de
/// `libc.prx`. Usa un indice sintetico `slot_index + 1_000_000` para separar la
/// traza HLE de eboot.bin y conservar el limite/detector de bucle globales.
///
/// # Safety
/// `args6` puede ser nulo si `arg_count == 0`; `out_value` escribible.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_dispatch_libc_jmprel_slot(
    runtime: *mut YoteiRuntime,
    slot_index: u32,
    args6: *const u64,
    arg_count: usize,
    out_value: *mut u64,
) -> YoteiStatus {
    if runtime.is_null() || out_value.is_null() {
        return YoteiStatus::InvalidArg;
    }
    let runtime = &*runtime;
    let Some(img) = runtime.libc_module.as_ref() else {
        return YoteiStatus::NotFound;
    };
    let Some(slot) = img.jmprel_slots().get(slot_index as usize) else {
        return YoteiStatus::InvalidArg;
    };
    let args: &[u64] = if args6.is_null() || arg_count == 0 {
        &[]
    } else {
        std::slice::from_raw_parts(args6, arg_count)
    };
    if let Some(fast_val) = HleDispatcher::try_fast_path_concurrent(
        &runtime.sync,
        &runtime.audio_out2_state,
        &runtime.ajm_state,
        &slot.module,
        &slot.nid,
        args,
    ) {
        *out_value = fast_val;
        return YoteiStatus::Ok;
    }
    let outcome = HleDispatcher::dispatch_slot_concurrent(
        &runtime.dispatcher,
        slot_index.saturating_add(1_000_000),
        &slot.module,
        &slot.nid,
        args,
    );
    *out_value = outcome.value;
    YoteiStatus::Ok
}

/// Fase 5: `true` si un slot `JMPREL` de `eboot.bin` fue enlazado directamente
/// a un export LLE real de `libc.prx` (no debe sobrescribirse con thunk HLE).
///
/// # Safety
/// `runtime` debe ser un handle valido y `out_linked` escribible.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_is_slot_lle_linked(
    runtime: *mut YoteiRuntime,
    slot_index: u32,
    out_linked: *mut bool,
) -> YoteiStatus {
    if runtime.is_null() || out_linked.is_null() {
        return YoteiStatus::InvalidArg;
    }
    let runtime = &mut *runtime;
    *out_linked = runtime.libc_linked_eboot_slots.contains(&slot_index);
    YoteiStatus::Ok
}

/// Fase 5: registra en la DTV HLE (`__tls_get_addr`) la direccion base del
/// bloque TLS de un modulo (`1 = eboot.bin`, `2 = libc.prx`).
///
/// # Safety
/// `runtime` debe ser un handle valido.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_register_tls_module(
    runtime: *mut YoteiRuntime,
    module_id: u64,
    tls_base: u64,
    tls_memsz: u64,
) -> YoteiStatus {
    if runtime.is_null() || module_id == 0 || tls_base == 0 {
        return YoteiStatus::InvalidArg;
    }
    let _ = tls_memsz;
    let runtime = &*runtime;
    let mut disp = runtime.dispatcher.lock().unwrap_or_else(|e| e.into_inner());
    disp.state.register_tls_module_base(module_id, tls_base);
    YoteiStatus::Ok
}

/// Fase 5: escanea los segmentos ejecutables (`PT_LOAD` con `flags & 1 != 0`) de
/// `eboot.bin` o de `libc.prx` (`use_libc_module = true`) en busca de pares
/// `0F 05` (`syscall`) y escribe sus direcciones absolutas en `out_addrs` (hasta
/// `capacity`). `out_count` recibe siempre el total de sitios encontrados;
/// `out_addrs` puede ser nulo para contar primero.
///
/// # Safety
/// `runtime` y `out_count` no nulos; `out_addrs` nulo o apuntando a `capacity` u64 escribibles.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_collect_syscall_sites(
    runtime: *mut YoteiRuntime,
    use_libc_module: bool,
    out_addrs: *mut u64,
    capacity: u32,
    out_count: *mut u32,
) -> YoteiStatus {
    if runtime.is_null() || out_count.is_null() {
        return YoteiStatus::InvalidArg;
    }
    let runtime = &mut *runtime;
    let img = if use_libc_module {
        match runtime.libc_module.as_ref() {
            Some(img) => img,
            None => {
                *out_count = 0;
                return YoteiStatus::NotFound;
            }
        }
    } else {
        match runtime.mapped_image.as_ref() {
            Some(img) => img,
            None => {
                *out_count = 0;
                return YoteiStatus::NotFound;
            }
        }
    };

    // En PS5/FreeBSD x86-64, toda invocacion `syscall` (0F 05) real va precedida por
    // `mov r10, rcx` (`49 89 CA` o `4C 8B D1`) porque `syscall` sobreescribe RCX.
    // Filtrar por ese prefijo evita parchear falsos positivos `0F 05` dentro de
    // desplazamientos `rel32` (como `e8 84 0f 05 00` = `call 0x313550` en SCREAM).
    const BLOCK_BYTES: u64 = 256 * 1024;
    const PREFIX_OVERLAP: u64 = 3;
    let mut total: u32 = 0;
    let mut written: u32 = 0;
    for seg in img.load_segments() {
        if (seg.flags & 1) == 0 || seg.memsz == 0 {
            continue;
        }
        let mut offset: u64 = 0;
        while offset < seg.memsz {
            let remaining = seg.memsz - offset;
            let block = remaining.min(BLOCK_BYTES);
            let back = offset.min(PREFIX_OVERLAP);
            let read_start = offset - back;
            // Incluimos 3 bytes previos de contexto y 1 extra al final para bordes de bloque.
            let read_len = (back + block + 1).min(seg.memsz - read_start) as usize;
            if let Some(bytes) = img.read_bytes_at_vaddr(seg.vaddr + read_start, read_len) {
                let start_i = back as usize;
                let end_i = (back + block) as usize;
                for i in start_i..end_i {
                    if i + 1 >= read_len {
                        break;
                    }
                    if bytes[i] == 0x0F && bytes[i + 1] == 0x05 && i >= 3 {
                        let p0 = bytes[i - 3];
                        let p1 = bytes[i - 2];
                        let p2 = bytes[i - 1];
                        let is_mov_r10_rcx = (p0 == 0x49 && p1 == 0x89 && p2 == 0xCA)
                            || (p0 == 0x4C && p1 == 0x8B && p2 == 0xD1);
                        if !is_mov_r10_rcx {
                            continue;
                        }
                        let addr = img
                            .base_addr()
                            .wrapping_add(seg.vaddr)
                            .wrapping_add(read_start)
                            .wrapping_add(i as u64);
                        total = total.saturating_add(1);
                        if !out_addrs.is_null() && written < capacity {
                            *out_addrs.add(written as usize) = addr;
                            written = written.saturating_add(1);
                        }
                    }
                }
            }
            offset += block;
        }
    }
    *out_count = total;
    YoteiStatus::Ok
}

/// Fase 5: estadisticas planas del asignador de memoria invitada (`GuestAllocator`).
///
/// # Safety
/// `runtime` debe ser un handle valido y `out_stats` escribible.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_get_guest_heap_stats(
    runtime: *mut YoteiRuntime,
    out_stats: *mut YoteiGuestHeapStats,
) -> YoteiStatus {
    if runtime.is_null() || out_stats.is_null() {
        return YoteiStatus::InvalidArg;
    }
    let runtime = &*runtime;
    let disp = runtime.dispatcher.lock().unwrap_or_else(|e| e.into_inner());
    let s = disp.state.guest_heap.stats;
    *out_stats = YoteiGuestHeapStats {
        alloc_count: s.alloc_count,
        free_count: s.free_count,
        active_allocs: s.active_allocs,
        bytes_allocated_total: s.bytes_allocated_total,
        bytes_in_use: s.bytes_in_use,
        peak_bytes_in_use: s.peak_bytes_in_use,
        mmap_count: s.mmap_count,
        arenas: s.arena_count,
    };
    YoteiStatus::Ok
}

/// Fase 5: despacho HLE directo por `(modulo, nid)` para pruebas e integracion
/// de `libkernel`/`libc`/`libSceLibcInternalExt`/`libSceSysmodule`.
///
/// # Safety
/// `module_utf8`/`nid_utf8` cadenas C validas; `args6` nulo o `arg_count` u64; `out_value` escribible.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_dispatch_nid(
    runtime: *mut YoteiRuntime,
    module_utf8: *const c_char,
    nid_utf8: *const c_char,
    args6: *const u64,
    arg_count: usize,
    out_value: *mut u64,
) -> YoteiStatus {
    if runtime.is_null() || out_value.is_null() {
        return YoteiStatus::InvalidArg;
    }
    let Some(module) = cstr_to_string(module_utf8) else {
        return YoteiStatus::InvalidArg;
    };
    let Some(nid) = cstr_to_string(nid_utf8) else {
        return YoteiStatus::InvalidArg;
    };
    let runtime = &*runtime;
    let args: &[u64] = if args6.is_null() || arg_count == 0 {
        &[]
    } else {
        std::slice::from_raw_parts(args6, arg_count)
    };
    let (mut outcome, pending) = {
        let mut disp = runtime.dispatcher.lock().unwrap_or_else(|e| e.into_inner());
        disp.dispatch_nid_deferred(&module, &nid, args)
    };
    if let Some(op) = pending {
        outcome.value = op.execute();
    }
    *out_value = outcome.value;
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
    let runtime = &*runtime;
    runtime.step_count.fetch_add(1, Ordering::Relaxed);
    // Fase 2: ejercita el despachador HLE por (modulo, nid) real.
    let mut disp = runtime.dispatcher.lock().unwrap_or_else(|e| e.into_inner());
    let _ = disp.dispatch_nid("libkernel", "pO96TwzOm5E#1#J", &[]);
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
#[inline]
fn map_lift_stats(stats: &yotei_shader_lifter::IrStats, shader_key: u64) -> YoteiLiftStats {
    YoteiLiftStats {
        total_instructions: stats.total_instructions,
        decoded_instructions: stats.decoded_instructions,
        unknown_opcodes: stats.unknown_opcodes,
        export_count: stats.export_count,
        ir_ops: stats.ir_ops,
        uses_push_constants: stats.uses_push_constants,
        uses_storage_image: stats.uses_storage_image,
        sampled_tex_slots: stats.sampled_tex_slots,
        sampled_tex_srt_dwords: stats.sampled_tex_srt_dwords,
        sampled_tex_parent_srt_dwords: stats.sampled_tex_parent_srt_dwords,
        sampled_tex_parent_is_ud: stats.sampled_tex_parent_is_ud,
        uav_image_slots: stats.uav_image_slots,
        uav_srt_dwords: stats.uav_srt_dwords,
        sampled_tex3d_slots: stats.sampled_tex3d_slots,
        sampled_tex3d_srt_dwords: stats.sampled_tex3d_srt_dwords,
        uses_storage_image_3d: stats.uses_storage_image_3d,
        uav3d_image_slots: stats.uav3d_image_slots,
        uav3d_srt_dwords: stats.uav3d_srt_dwords,
        vs_mubuf_srsrc: stats.vs_mubuf_srsrc,
        vs_smem_sbase: stats.vs_smem_sbase,
        ind_smem_srt_dwords: stats.ind_smem_srt_dwords,
        ind_smem_byte_offsets: stats.ind_smem_byte_offsets,
        color_export_mask: stats.color_export_mask,
        exports_depth: stats.exports_depth,
        ssbo_slot_count: stats.ssbo_slot_count,
        ssbo_write_mask: stats.ssbo_write_mask,
        ssbo_slot_kind: stats.ssbo_slot_kind,
        ssbo_slot_arg0: stats.ssbo_slot_arg0,
        ssbo_slot_arg1: stats.ssbo_slot_arg1,
        vs_cbv_sbases: stats.vs_cbv_sbases,
        vs_srt_sbases: stats.vs_srt_sbases,
        shader_key,
    }
}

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
                *out_stats = map_lift_stats(&lifted.stats, lifted.shader_key);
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

/// Fase 14: levanta un shader RDNA2 invitado real desde su direccion virtual (`guest_addr`)
/// a un modulo SPIR-V 1.6 listo para compilar en Vulkan 1.3.
///
/// Busca primero el tamano exacto en `AgcState::shader_catalog` (copiando solo el tamano
/// bajo `Mutex<HleDispatcher>` y soltando el lock antes de leer memoria o levantar).
///
/// # Safety
/// `runtime` y `out_blob` deben ser punteros validos; `out_stats` puede ser nulo.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_lift_guest_shader(
    runtime: *mut YoteiRuntime,
    guest_addr: u64,
    stage: YoteiShaderStage,
    out_blob: *mut YoteiSpirvBlob,
    out_stats: *mut YoteiLiftStats,
) -> YoteiStatus {
    yotei_runtime_lift_guest_shader_with_mrt(runtime, guest_addr, stage, 0xFF, out_blob, out_stats)
}

/// Fase 22 (Bloque 2): variante que filtra salidas `Location k` de Fragment por
/// `active_mrt_mask` (omite escrituras muertas hacia attachments no enlazados).
///
/// # Safety
/// `runtime` y `out_blob` deben ser punteros validos; `out_stats` puede ser nulo.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_lift_guest_shader_with_mrt(
    runtime: *mut YoteiRuntime,
    guest_addr: u64,
    stage: YoteiShaderStage,
    active_mrt_mask: u8,
    out_blob: *mut YoteiSpirvBlob,
    out_stats: *mut YoteiLiftStats,
) -> YoteiStatus {
    if runtime.is_null() || out_blob.is_null() || guest_addr < 0x10000 {
        return YoteiStatus::InvalidArg;
    }
    let out = &mut *out_blob;
    out.words = ptr::null_mut();
    out.word_count = 0;
    out.word_capacity = 0;
    if !out_stats.is_null() {
        *out_stats = YoteiLiftStats::default();
    }

    let runtime = &*runtime;
    // Consultar tamano conocido en el mapa sin tope `shader_code_sizes` y soltar el lock (BLK-015).
    let catalog_size: usize = {
        let disp = runtime.dispatcher.lock().unwrap_or_else(|e| e.into_inner());
        disp.state
            .agc
            .shader_code_sizes
            .get(&guest_addr)
            .or_else(|| disp.state.agc.shader_code_sizes.get(&(guest_addr & !0xFFu64)))
            .copied()
            .map(|sz| sz as usize)
            .or_else(|| {
                disp.state
                    .agc
                    .shader_catalog
                    .iter()
                    .find(|s| s.code_ptr == guest_addr)
                    .map(|s| s.code_size as usize)
            })
            .unwrap_or(4096)
    };
    // Fase 27/30: extender lectura mas alla de `catalog_size` (+4096 B para tablas PC-relativas
    // post-`s_endpgm`) con tope 128 KiB (`131072` B) para no truncar shaders 3D G-Buffer/PBR > 16 KiB
    // antes de sus `EXP MRT` (`ps=0x8030cc3200`), preservando longitudes identicas si <= 12 KiB.
    const MAX_SHADER_LIFT_BYTES: usize = 131072;
    let base_len = catalog_size.clamp(64, MAX_SHADER_LIFT_BYTES) & !3;
    let ext_len = catalog_size.saturating_add(4096).clamp(base_len, MAX_SHADER_LIFT_BYTES) & !3;
    let mid_len = catalog_size.saturating_add(512).clamp(base_len, MAX_SHADER_LIFT_BYTES) & !3;
    let mut readable_len = if ensure_guest_range_readable(guest_addr, ext_len) {
        ext_len
    } else if ensure_guest_range_readable(guest_addr, mid_len) {
        mid_len
    } else {
        base_len
    };
    while readable_len >= 64 && !ensure_guest_range_readable(guest_addr, readable_len) {
        readable_len = (readable_len / 2) & !3;
    }
    if readable_len < 64 || !ensure_guest_range_readable(guest_addr, readable_len) {
        return YoteiStatus::NotFound;
    }

    let input = std::slice::from_raw_parts(guest_addr as usize as *const u8, readable_len);
    match lift_rdna2_stage_with_mrt_mask(
        stage.into(),
        input,
        LiftOptions::default(),
        active_mrt_mask,
    ) {
        Ok(lifted) => {
            if !out_stats.is_null() {
                *out_stats = map_lift_stats(&lifted.stats, lifted.shader_key);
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

/// Fase 17: levanta un Compute Shader RDNA2 invitado inyectando `LocalSize` real
/// (`threads_x/y/z` de `COMPUTE_NUM_THREAD_*`) y `COMPUTE_PGM_RSRC2`.
///
/// Suelta `Mutex<HleDispatcher>` antes de leer la memoria invitada o emitir SPIR-V.
///
/// # Safety
/// `runtime` y `out_blob` deben ser punteros validos; `out_stats` puede ser nulo.
#[no_mangle]
pub unsafe extern "C" fn yotei_runtime_lift_guest_compute_shader(
    runtime: *mut YoteiRuntime,
    guest_addr: u64,
    threads_x: u32,
    threads_y: u32,
    threads_z: u32,
    compute_pgm_rsrc2: u32,
    out_blob: *mut YoteiSpirvBlob,
    out_stats: *mut YoteiLiftStats,
) -> YoteiStatus {
    if runtime.is_null() || out_blob.is_null() || guest_addr < 0x10000 {
        return YoteiStatus::InvalidArg;
    }
    let out = &mut *out_blob;
    out.words = ptr::null_mut();
    out.word_count = 0;
    out.word_capacity = 0;
    if !out_stats.is_null() {
        *out_stats = YoteiLiftStats::default();
    }

    let runtime = &*runtime;
    let catalog_size: usize = {
        let disp = runtime.dispatcher.lock().unwrap_or_else(|e| e.into_inner());
        disp.state
            .agc
            .shader_code_sizes
            .get(&guest_addr)
            .or_else(|| disp.state.agc.shader_code_sizes.get(&(guest_addr & !0xFFu64)))
            .copied()
            .map(|sz| sz as usize)
            .or_else(|| {
                disp.state
                    .agc
                    .shader_catalog
                    .iter()
                    .find(|s| s.code_ptr == guest_addr)
                    .map(|s| s.code_size as usize)
            })
            .unwrap_or(4096)
    };
    // Fase 27/30: extender lectura mas alla de `catalog_size` con tope 128 KiB (`131072` B).
    const MAX_SHADER_LIFT_BYTES: usize = 131072;
    let base_len = catalog_size.clamp(64, MAX_SHADER_LIFT_BYTES) & !3;
    let ext_len = catalog_size.saturating_add(4096).clamp(base_len, MAX_SHADER_LIFT_BYTES) & !3;
    let mid_len = catalog_size.saturating_add(512).clamp(base_len, MAX_SHADER_LIFT_BYTES) & !3;
    let mut readable_len = if ensure_guest_range_readable(guest_addr, ext_len) {
        ext_len
    } else if ensure_guest_range_readable(guest_addr, mid_len) {
        mid_len
    } else {
        base_len
    };
    while readable_len >= 64 && !ensure_guest_range_readable(guest_addr, readable_len) {
        readable_len = (readable_len / 2) & !3;
    }
    if readable_len < 64 || !ensure_guest_range_readable(guest_addr, readable_len) {
        return YoteiStatus::NotFound;
    }

    let opts = LiftOptions {
        workgroup_size: [threads_x.max(1), threads_y.max(1), threads_z.max(1)],
        compute_pgm_rsrc2,
    };
    let input = std::slice::from_raw_parts(guest_addr as usize as *const u8, readable_len);
    match lift_rdna2_stage_with_options(ShaderStage::Compute, input, opts) {
        Ok(lifted) => {
            if !out_stats.is_null() {
                *out_stats = map_lift_stats(&lifted.stats, lifted.shader_key);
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

    #[test]
    fn fase5_ffi_sysvec_sites_y_heap() {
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

        // 1) Escaneo de sitios `syscall` canonicos (`mov r10, rcx; syscall`) en eboot.bin:
        //    no debe reportar falsos positivos `0F 05` dentro de operandos rel32/inmediatos.
        let mut site_count: u32 = 0;
        assert_eq!(
            unsafe { yotei_runtime_collect_syscall_sites(rt, false, ptr::null_mut(), 0, &mut site_count) },
            YoteiStatus::Ok
        );
        assert_eq!(site_count, 0);
        let mut sites = vec![0u64; site_count.max(1) as usize];
        let mut site_count2: u32 = 0;
        assert_eq!(
            unsafe {
                yotei_runtime_collect_syscall_sites(
                    rt,
                    false,
                    sites.as_mut_ptr(),
                    sites.len() as u32,
                    &mut site_count2,
                )
            },
            YoteiStatus::Ok
        );
        assert_eq!(site_count2, site_count);

        // 2) Registro DTV de modulo 2 y resolucion via `__tls_get_addr` (`libkernel::vNe1w4diLCs`).
        assert_eq!(
            unsafe { yotei_runtime_register_tls_module(rt, 2, 0x2000_0000, 1128) },
            YoteiStatus::Ok
        );
        let tls_index = [2u64, 0x10u64];
        let mod_kern = std::ffi::CString::new("libkernel").unwrap();
        let nid_tls = std::ffi::CString::new("vNe1w4diLCs").unwrap();
        let tls_args = [tls_index.as_ptr() as usize as u64];
        let mut tls_addr: u64 = 0;
        assert_eq!(
            unsafe {
                yotei_runtime_dispatch_nid(
                    rt,
                    mod_kern.as_ptr(),
                    nid_tls.as_ptr(),
                    tls_args.as_ptr(),
                    1,
                    &mut tls_addr,
                )
            },
            YoteiStatus::Ok
        );
        assert_eq!(tls_addr, 0x2000_0010);

        // 3) Guardas C++ (`__cxa_guard_acquire` / `__cxa_guard_release`) via FFI.
        let mod_libc = std::ffi::CString::new("libc").unwrap();
        let nid_acq = std::ffi::CString::new("3GPpjQdAMTw").unwrap();
        let nid_rel = std::ffi::CString::new("9rAeANT2tyE").unwrap();
        let mut guard_var: u64 = 0;
        let g_args = [&mut guard_var as *mut u64 as usize as u64];
        let mut acq1: u64 = 0;
        assert_eq!(
            unsafe {
                yotei_runtime_dispatch_nid(
                    rt,
                    mod_libc.as_ptr(),
                    nid_acq.as_ptr(),
                    g_args.as_ptr(),
                    1,
                    &mut acq1,
                )
            },
            YoteiStatus::Ok
        );
        assert_eq!(acq1, 1);
        let mut rel_ret: u64 = 99;
        assert_eq!(
            unsafe {
                yotei_runtime_dispatch_nid(
                    rt,
                    mod_libc.as_ptr(),
                    nid_rel.as_ptr(),
                    g_args.as_ptr(),
                    1,
                    &mut rel_ret,
                )
            },
            YoteiStatus::Ok
        );
        assert_eq!(rel_ret, 0);
        let mut acq2: u64 = 99;
        assert_eq!(
            unsafe {
                yotei_runtime_dispatch_nid(
                    rt,
                    mod_libc.as_ptr(),
                    nid_acq.as_ptr(),
                    g_args.as_ptr(),
                    1,
                    &mut acq2,
                )
            },
            YoteiStatus::Ok
        );
        assert_eq!(acq2, 0);

        // 4) `malloc` / `free` sobre GuestAllocator y estadisticas FFI.
        let nid_malloc = std::ffi::CString::new("gQX+4GDQjpM").unwrap();
        let nid_free = std::ffi::CString::new("tIhsqj0qsFE").unwrap();
        let malloc_args = [256u64];
        let mut ptr_guest: u64 = 0;
        assert_eq!(
            unsafe {
                yotei_runtime_dispatch_nid(
                    rt,
                    mod_libc.as_ptr(),
                    nid_malloc.as_ptr(),
                    malloc_args.as_ptr(),
                    1,
                    &mut ptr_guest,
                )
            },
            YoteiStatus::Ok
        );
        assert_ne!(ptr_guest, 0);
        let mut stats = YoteiGuestHeapStats::default();
        assert_eq!(
            unsafe { yotei_runtime_get_guest_heap_stats(rt, &mut stats) },
            YoteiStatus::Ok
        );
        assert!(stats.alloc_count >= 1);
        assert!(stats.active_allocs >= 1);
        assert!(stats.bytes_in_use >= 256);
        assert!(stats.arenas >= 1);

        let free_args = [ptr_guest];
        let mut free_ret: u64 = 99;
        assert_eq!(
            unsafe {
                yotei_runtime_dispatch_nid(
                    rt,
                    mod_libc.as_ptr(),
                    nid_free.as_ptr(),
                    free_args.as_ptr(),
                    1,
                    &mut free_ret,
                )
            },
            YoteiStatus::Ok
        );
        assert_eq!(free_ret, 0);
        assert_eq!(
            unsafe { yotei_runtime_get_guest_heap_stats(rt, &mut stats) },
            YoteiStatus::Ok
        );
        assert!(stats.free_count >= 1);
        assert_eq!(stats.active_allocs, 0);

        unsafe { yotei_runtime_destroy(rt) };
    }

    #[test]
    fn fase5_ffi_lle_libc_y_dtv() {
        let real_root = Path::new(r"H:\PC Ports Rooms\PS5\Ghost of Yotei\Data");
        if !real_root.join("eboot.bin").exists()
            || !real_root.join("sce_module").join("libc.prx").exists()
        {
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

        let mut lle = YoteiLleLoadReport::default();
        assert_eq!(
            unsafe { yotei_runtime_load_lle_libc(rt, &mut lle) },
            YoteiStatus::Ok
        );
        assert_eq!(lle.module_id, 2);
        assert_eq!(lle.rela_tls_dtpmod_applied, 3);
        assert!(lle.exported_symbols >= 2900);
        assert!(lle.jmprel_linked_eboot > 0);
        assert_eq!(lle.jmprel_missing_eboot, 0);
        assert_eq!(lle.libc_jmprel_count, 114);
        assert_eq!(lle.tls_memsz, 1128);

        let mut tls_ptr: *const u8 = ptr::null();
        let mut tls_len: usize = 0;
        let mut tls_memsz: u64 = 0;
        let mut tls_align: u64 = 0;
        assert_eq!(
            unsafe {
                yotei_runtime_get_libc_tls(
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
        assert_eq!(tls_len, 384);
        assert_eq!(tls_memsz, 1128);
        assert_eq!(tls_align, 16);

        let mut libc_slots: u32 = 0;
        assert_eq!(
            unsafe { yotei_runtime_libc_jmprel_slot_count(rt, &mut libc_slots) },
            YoteiStatus::Ok
        );
        assert_eq!(libc_slots, 114);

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
            unsafe { yotei_runtime_libc_jmprel_slot(rt, 0, &mut slot0) },
            YoteiStatus::Ok
        );
        assert_ne!(slot0.got_absolute, 0);
        let mut prev: u64 = 0;
        assert_eq!(
            unsafe { yotei_runtime_patch_libc_jmprel_slot(rt, 0, 0x0000_0001_0000_5678, &mut prev) },
            YoteiStatus::Ok
        );
        assert_ne!(prev, 0);

        // Comprobar que al menos un slot de eboot.bin figura como enlazado LLE.
        let mut linked_count: u32 = 0;
        let mut eboot_slots: u32 = 0;
        assert_eq!(
            unsafe { yotei_runtime_jmprel_slot_count(rt, &mut eboot_slots) },
            YoteiStatus::Ok
        );
        for idx in 0..eboot_slots {
            let mut linked = false;
            assert_eq!(
                unsafe { yotei_runtime_is_slot_lle_linked(rt, idx, &mut linked) },
                YoteiStatus::Ok
            );
            if linked {
                linked_count += 1;
            }
        }
        assert_eq!(linked_count, lle.jmprel_linked_eboot);

        let mut report = YoteiBootProbeReport::default();
        assert_eq!(
            unsafe { yotei_runtime_boot_probe_stats(rt, &mut report) },
            YoteiStatus::Ok
        );
        assert!(report.libc_lle_loaded);
        assert_eq!(report.libc_tls_memsz, 1128);
        assert_eq!(report.libc_module_id, 2);

        unsafe { yotei_runtime_destroy(rt) };
    }

    #[test]
    fn fase9_ffi_pm4_videoout_snapshot_y_shader_audit() {
        let root = std::ffi::CString::new("Z:/ruta/inexistente/yotei").unwrap();
        let cfg = YoteiConfig {
            game_root_utf8: root.as_ptr(),
            vram_budget_mb: 0,
            enable_async_shader_compile: false,
        };
        let rt = unsafe { yotei_runtime_create(&cfg) };
        assert!(!rt.is_null());

        // 1) Registrar un shader real ensamblado (cabecera "1234" + bytecode RDNA2).
        let mut hdr = [0u8; 0x60];
        hdr[0..4].copy_from_slice(b"1234");
        let sample_cs = sample_compute_rdna2();
        hdr[0x44..0x48].copy_from_slice(&(sample_cs.len() as u32).to_le_bytes());
        hdr[0x5a] = 0; // Compute
        let mut out_shader_ptr: u64 = 0;
        let mod_agc = std::ffi::CString::new("libSceAgc").unwrap();
        let nid_create_sh = std::ffi::CString::new("f3dg2CSgRKY").unwrap();
        let sh_args = [
            (&mut out_shader_ptr as *mut u64) as usize as u64,
            hdr.as_ptr() as usize as u64,
            sample_cs.as_ptr() as usize as u64,
        ];
        let mut ret_v: u64 = 99;
        assert_eq!(
            unsafe {
                yotei_runtime_dispatch_nid(
                    rt,
                    mod_agc.as_ptr(),
                    nid_create_sh.as_ptr(),
                    sh_args.as_ptr(),
                    sh_args.len(),
                    &mut ret_v,
                )
            },
            YoteiStatus::Ok
        );
        assert_eq!(ret_v, 0);
        assert_ne!(out_shader_ptr, 0);

        let mut audit = YoteiShaderAuditReport::default();
        assert_eq!(
            unsafe { yotei_runtime_audit_captured_shaders(rt, 32, &mut audit) },
            YoteiStatus::Ok
        );
        assert_eq!(audit.catalog_count, 1);
        assert_eq!(audit.valid_header_count, 1);
        assert_eq!(audit.readable_code_count, 1);
        assert_eq!(audit.lifted_ok_count, 1);
        assert!(audit.decoded_instructions > 0);

        // 2) Enviar un ACB con SET_SH_REG + DISPATCH_DIRECT via libSceAgcDriver.
        let cs_addr = sample_cs.as_ptr() as usize as u64;
        let pm4_words: Vec<u32> = vec![
            (3u32 << 30) | (2u32 << 16) | (0x76u32 << 8),
            0x2E03 - 0x2C00,
            (cs_addr >> 8) as u32,
            (cs_addr >> 40) as u32,
            (3u32 << 30) | (3u32 << 16) | (0x15u32 << 8),
            4,
            2,
            1,
            0x21,
        ];
        #[repr(C)]
        struct SubmitDesc {
            ptr: u64,
            dwords: u32,
            flag: u32,
        }
        let desc = SubmitDesc {
            ptr: pm4_words.as_ptr() as usize as u64,
            dwords: pm4_words.len() as u32,
            flag: 0,
        };
        let mod_drv = std::ffi::CString::new("libSceAgcDriver").unwrap();
        let nid_acb = std::ffi::CString::new("gSRnr79F8tQ").unwrap();
        let acb_args = [0u64, (&desc as *const SubmitDesc) as usize as u64];
        assert_eq!(
            unsafe {
                yotei_runtime_dispatch_nid(
                    rt,
                    mod_drv.as_ptr(),
                    nid_acb.as_ptr(),
                    acb_args.as_ptr(),
                    acb_args.len(),
                    &mut ret_v,
                )
            },
            YoteiStatus::Ok
        );
        let mut pm4_rep = YoteiPm4Report::default();
        assert_eq!(
            unsafe { yotei_runtime_pm4_report(rt, &mut pm4_rep) },
            YoteiStatus::Ok
        );
        assert_eq!(pm4_rep.type3_packets, 2);
        assert_eq!(pm4_rep.dispatch_count, 1);
        assert_eq!(pm4_rep.set_sh_reg_pkts, 1);
        let mut op_count = 0u32;
        assert_eq!(
            unsafe { yotei_runtime_pm4_opcode_count(rt, &mut op_count) },
            YoteiStatus::Ok
        );
        assert_eq!(op_count, 2);
        let mut op0 = YoteiPm4OpcodeEntry::default();
        assert_eq!(
            unsafe { yotei_runtime_pm4_opcode_entry(rt, 0, &mut op0) },
            YoteiStatus::Ok
        );
        assert_eq!(op0.count, 1);

        // 3) Target flips + VideoOut snapshot + copia RGBA8.
        assert_eq!(
            unsafe { yotei_runtime_set_target_flips(rt, 3) },
            YoteiStatus::Ok
        );
        let mut vo_snap = YoteiVideoOutSnapshot::default();
        assert_eq!(
            unsafe { yotei_runtime_video_out_snapshot(rt, &mut vo_snap) },
            YoteiStatus::Ok
        );
        assert_eq!(vo_snap.flip_seq, 0);
        let mut rgba = vec![0u8; 8 * 8 * 4];
        let mut copied = true;
        assert_eq!(
            unsafe { yotei_runtime_copy_last_frame_rgba8(rt, rgba.as_mut_ptr(), 8, 8, &mut copied) },
            YoteiStatus::Ok
        );
        assert!(!copied);

        unsafe { yotei_runtime_destroy(rt) };
    }

    #[test]
    fn fase24_pm4_drain_batch_orden_truncamiento_y_guardas() {
        use yotei_hle::pm4::{
            Pm4DrawEvent, Pm4GdsOp, IT_DISPATCH_DIRECT, IT_DRAW_INDEX_AUTO, IT_SET_SH_REG,
            PM4_SH_REG_BASE, PM4_SNAPSHOT_POOL_LEN, REG_COMPUTE_USER_DATA_0,
            REG_SPI_SHADER_PGM_LO_PS, REG_SPI_SHADER_PGM_LO_VS,
        };

        let root = std::ffi::CString::new("Z:/ruta/inexistente/yotei").unwrap();
        let cfg = YoteiConfig {
            game_root_utf8: root.as_ptr(),
            vram_budget_mb: 0,
            enable_async_shader_compile: false,
        };
        let rt = unsafe { yotei_runtime_create(&cfg) };
        assert!(!rt.is_null());

        let mut res = YoteiPm4DrainBatchResult::default();
        let req_null = YoteiPm4DrainBatchBuffers {
            after_dispatch_seq: 0,
            after_gds_op_seq: 0,
            after_draw_seq: 0,
            out_dispatches: ptr::null_mut(),
            max_dispatches: 1,
            dst_disp_srt_flat: ptr::null_mut(),
            disp_srt_stride: 0,
            out_disp_srt_lens: ptr::null_mut(),
            dst_disp_vsharp_flat: ptr::null_mut(),
            disp_vsharp_stride: 0,
            out_disp_vsharp_lens: ptr::null_mut(),
            out_disp_snap_ok: ptr::null_mut(),
            out_gds_ops: ptr::null_mut(),
            max_gds_ops: 0,
            out_draws: ptr::null_mut(),
            max_draws: 0,
            dst_draw_srt_flat: ptr::null_mut(),
            draw_srt_stride: 0,
            out_draw_srt_lens: ptr::null_mut(),
            dst_draw_vsharp_flat: ptr::null_mut(),
            draw_vsharp_stride: 0,
            out_draw_vsharp_lens: ptr::null_mut(),
            dst_draw_vs_vsharps_flat: ptr::null_mut(),
            draw_vs_vsharp_stride: 0,
            out_draw_vs_vsharp_lens: ptr::null_mut(),
            dst_draw_index_flat: ptr::null_mut(),
            draw_index_stride: 0,
            out_draw_index_lens: ptr::null_mut(),
            dst_draw_extra_flat: ptr::null_mut(),
            draw_extra_stride: 0,
            out_draw_extra_lens: ptr::null_mut(),
            dst_draw_vs_srt_vb_flat: ptr::null_mut(),
            draw_vs_srt_vb_stride: 0,
            out_draw_vs_srt_vb_vas: ptr::null_mut(),
            out_draw_vs_srt_vb_lens: ptr::null_mut(),
            out_draw_snap_ok: ptr::null_mut(),
        };
        assert_eq!(
            unsafe { yotei_runtime_pm4_drain_batch(ptr::null_mut(), &req_null, &mut res) },
            YoteiStatus::InvalidArg
        );
        assert_eq!(
            unsafe { yotei_runtime_pm4_drain_batch(rt, ptr::null(), &mut res) },
            YoteiStatus::InvalidArg
        );
        assert_eq!(
            unsafe { yotei_runtime_pm4_drain_batch(rt, &req_null, ptr::null_mut()) },
            YoteiStatus::InvalidArg
        );
        assert_eq!(
            unsafe { yotei_runtime_pm4_drain_batch(rt, &req_null, &mut res) },
            YoteiStatus::InvalidArg
        );
        let req_null_gds = YoteiPm4DrainBatchBuffers {
            max_dispatches: 0,
            max_gds_ops: 1,
            ..req_null
        };
        assert_eq!(
            unsafe { yotei_runtime_pm4_drain_batch(rt, &req_null_gds, &mut res) },
            YoteiStatus::InvalidArg
        );
        let req_null_draw = YoteiPm4DrainBatchBuffers {
            max_dispatches: 0,
            max_draws: 1,
            ..req_null
        };
        assert_eq!(
            unsafe { yotei_runtime_pm4_drain_batch(rt, &req_null_draw, &mut res) },
            YoteiStatus::InvalidArg
        );

        let req_empty = YoteiPm4DrainBatchBuffers {
            max_dispatches: 0,
            ..req_null
        };
        assert_eq!(
            unsafe { yotei_runtime_pm4_drain_batch(rt, &req_empty, &mut res) },
            YoteiStatus::Ok
        );
        assert_eq!(res.dispatch_count, 0);
        assert_eq!(res.gds_count, 0);
        assert_eq!(res.draw_count, 0);
        assert!(!res.has_more);

        // Poblar cola intercalada via PM4 real:
        // disp(1,op1), draw(1,op2), disp(2,op3), draw(2,op4), gds(op5).
        let pm4_type3 = |op: u8, count: u32| -> u32 {
            (3u32 << 30) | ((count.saturating_sub(1) & 0x3FFF) << 16) | (u32::from(op) << 8)
        };
        let cs_addr: u64 = 0x0000_8000_0020_0000;
        let vs_addr: u64 = 0x0000_8000_0030_0000;
        let ps_addr: u64 = 0x0000_8000_0030_1000;
        let disp_pkt = |ud0: u32| -> Vec<u32> {
            vec![
                pm4_type3(IT_SET_SH_REG, 3),
                0x2E03 - PM4_SH_REG_BASE,
                (cs_addr >> 8) as u32,
                (cs_addr >> 40) as u32,
                pm4_type3(IT_SET_SH_REG, 2),
                REG_COMPUTE_USER_DATA_0 - PM4_SH_REG_BASE,
                ud0,
                pm4_type3(IT_DISPATCH_DIRECT, 4),
                1,
                1,
                1,
                0x21,
            ]
        };
        let draw_pkt = vec![
            pm4_type3(IT_SET_SH_REG, 3),
            REG_SPI_SHADER_PGM_LO_VS - PM4_SH_REG_BASE,
            (vs_addr >> 8) as u32,
            (vs_addr >> 40) as u32,
            pm4_type3(IT_SET_SH_REG, 3),
            REG_SPI_SHADER_PGM_LO_PS - PM4_SH_REG_BASE,
            (ps_addr >> 8) as u32,
            (ps_addr >> 40) as u32,
            pm4_type3(IT_DRAW_INDEX_AUTO, 2),
            3,
            0,
        ];
        {
            let rt_ref = unsafe { &*rt };
            let mut disp = rt_ref.dispatcher.lock().unwrap();
            let pm4 = &mut disp.state.agc.pm4;
            let known = |a: u64| a == cs_addr || a == vs_addr || a == ps_addr;
            pm4.process_words(&disp_pkt(0x4433_2211), true, 1, &known);
            pm4.process_words(&draw_pkt, false, 2, &known);
            pm4.process_words(&disp_pkt(0x0000_BBAA), true, 3, &known);
            pm4.process_words(&draw_pkt, false, 4, &known);
            pm4.recent_gds_ops.push_back(Pm4GdsOp {
                op_seq: 5,
                kind: 1,
                ..Pm4GdsOp::default()
            });
            pm4.dma_fill_pkts = 7;
            pm4.dma_copy_pkts = 3;
        }

        let mut d_buf = vec![YoteiPm4DispatchEvent::default(); 8];
        let mut srt_flat = vec![0u8; 8 * 16];
        let mut srt_lens = vec![0usize; 8];
        let mut snap_ok = vec![0u8; 8];
        let mut g_buf = vec![YoteiPm4GdsOp::default(); 8];
        let mut dr_buf = vec![YoteiPm4DrawEvent::default(); 8];

        let mut draw_srt_flat = vec![0u8; 8 * 16];
        let mut draw_srt_lens = vec![0usize; 8];
        let mut draw_snap_ok = vec![0u8; 8];

        // Guarda de overflow / isize::MAX en disp_srt_stride y draw_vs_vsharp_stride.
        let req_overflow = YoteiPm4DrainBatchBuffers {
            after_dispatch_seq: 0,
            after_gds_op_seq: 0,
            after_draw_seq: 0,
            out_dispatches: d_buf.as_mut_ptr(),
            max_dispatches: 2,
            dst_disp_srt_flat: srt_flat.as_mut_ptr(),
            disp_srt_stride: usize::MAX,
            out_disp_srt_lens: srt_lens.as_mut_ptr(),
            dst_disp_vsharp_flat: ptr::null_mut(),
            disp_vsharp_stride: 0,
            out_disp_vsharp_lens: ptr::null_mut(),
            out_disp_snap_ok: snap_ok.as_mut_ptr(),
            out_gds_ops: g_buf.as_mut_ptr(),
            max_gds_ops: 8,
            out_draws: dr_buf.as_mut_ptr(),
            max_draws: 8,
            dst_draw_srt_flat: ptr::null_mut(),
            draw_srt_stride: 0,
            out_draw_srt_lens: ptr::null_mut(),
            dst_draw_vsharp_flat: ptr::null_mut(),
            draw_vsharp_stride: 0,
            out_draw_vsharp_lens: ptr::null_mut(),
            dst_draw_vs_vsharps_flat: ptr::null_mut(),
            draw_vs_vsharp_stride: 0,
            out_draw_vs_vsharp_lens: ptr::null_mut(),
            dst_draw_index_flat: ptr::null_mut(),
            draw_index_stride: 0,
            out_draw_index_lens: ptr::null_mut(),
            dst_draw_extra_flat: ptr::null_mut(),
            draw_extra_stride: 0,
            out_draw_extra_lens: ptr::null_mut(),
            dst_draw_vs_srt_vb_flat: ptr::null_mut(),
            draw_vs_srt_vb_stride: 0,
            out_draw_vs_srt_vb_vas: ptr::null_mut(),
            out_draw_vs_srt_vb_lens: ptr::null_mut(),
            out_draw_snap_ok: ptr::null_mut(),
        };
        assert_eq!(
            unsafe { yotei_runtime_pm4_drain_batch(rt, &req_overflow, &mut res) },
            YoteiStatus::InvalidArg
        );
        let req_overflow_vs = YoteiPm4DrainBatchBuffers {
            max_dispatches: 0,
            dst_disp_srt_flat: ptr::null_mut(),
            disp_srt_stride: 0,
            dst_draw_vs_vsharps_flat: draw_srt_flat.as_mut_ptr(),
            draw_vs_vsharp_stride: isize::MAX as usize / 2,
            ..req_overflow
        };
        assert_eq!(
            unsafe { yotei_runtime_pm4_drain_batch(rt, &req_overflow_vs, &mut res) },
            YoteiStatus::InvalidArg
        );

        // 1) Truncamiento en max_dispatches=1 -> cutoff_op_seq=1, solo sale disp1.
        let req_trunc_disp = YoteiPm4DrainBatchBuffers {
            after_dispatch_seq: 0,
            after_gds_op_seq: 0,
            after_draw_seq: 0,
            out_dispatches: d_buf.as_mut_ptr(),
            max_dispatches: 1,
            dst_disp_srt_flat: srt_flat.as_mut_ptr(),
            disp_srt_stride: 16,
            out_disp_srt_lens: srt_lens.as_mut_ptr(),
            dst_disp_vsharp_flat: ptr::null_mut(),
            disp_vsharp_stride: 0,
            out_disp_vsharp_lens: ptr::null_mut(),
            out_disp_snap_ok: snap_ok.as_mut_ptr(),
            out_gds_ops: g_buf.as_mut_ptr(),
            max_gds_ops: 8,
            out_draws: dr_buf.as_mut_ptr(),
            max_draws: 8,
            dst_draw_srt_flat: draw_srt_flat.as_mut_ptr(),
            draw_srt_stride: 16,
            out_draw_srt_lens: draw_srt_lens.as_mut_ptr(),
            dst_draw_vsharp_flat: ptr::null_mut(),
            draw_vsharp_stride: 0,
            out_draw_vsharp_lens: ptr::null_mut(),
            dst_draw_vs_vsharps_flat: ptr::null_mut(),
            draw_vs_vsharp_stride: 0,
            out_draw_vs_vsharp_lens: ptr::null_mut(),
            dst_draw_index_flat: ptr::null_mut(),
            draw_index_stride: 0,
            out_draw_index_lens: ptr::null_mut(),
            dst_draw_extra_flat: ptr::null_mut(),
            draw_extra_stride: 0,
            out_draw_extra_lens: ptr::null_mut(),
            dst_draw_vs_srt_vb_flat: ptr::null_mut(),
            draw_vs_srt_vb_stride: 0,
            out_draw_vs_srt_vb_vas: ptr::null_mut(),
            out_draw_vs_srt_vb_lens: ptr::null_mut(),
            out_draw_snap_ok: draw_snap_ok.as_mut_ptr(),
        };
        assert_eq!(
            unsafe { yotei_runtime_pm4_drain_batch(rt, &req_trunc_disp, &mut res) },
            YoteiStatus::Ok
        );
        assert_eq!(res.cutoff_op_seq, 1);
        assert!(res.has_more);
        assert_eq!((res.dispatch_count, res.gds_count, res.draw_count), (1, 0, 0));
        assert_eq!(res.disp_snap_misses, 0);
        assert_eq!(snap_ok[0], 1);
        assert_eq!(srt_lens[0], 16);
        assert_eq!(&srt_flat[..4], &[0x11, 0x22, 0x33, 0x44]);
        assert_eq!(res.last_dispatch_seq, 1);
        assert_eq!(res.last_gds_op_seq, 0);
        assert_eq!(res.last_draw_seq, 0);
        assert_eq!(res.dma_total_pkts, 10);
        {
            let rt_ref = unsafe { &*rt };
            let disp = rt_ref.dispatcher.lock().unwrap();
            let pm4 = &disp.state.agc.pm4;
            assert_eq!(
                (pm4.last_drained_dispatch_seq, pm4.last_drained_gds_op_seq, pm4.last_drained_draw_seq),
                (1, 0, 0)
            );
        }

        // 2) Truncamiento en max_draws=1 -> cutoff_op_seq=2, solo sale draw1 con vs/ps reales.
        let req_trunc_draw = YoteiPm4DrainBatchBuffers {
            after_dispatch_seq: res.last_dispatch_seq,
            after_gds_op_seq: res.last_gds_op_seq,
            after_draw_seq: res.last_draw_seq,
            max_dispatches: 8,
            max_draws: 1,
            ..req_trunc_disp
        };
        assert_eq!(
            unsafe { yotei_runtime_pm4_drain_batch(rt, &req_trunc_draw, &mut res) },
            YoteiStatus::Ok
        );
        assert_eq!(res.cutoff_op_seq, 2);
        assert!(res.has_more);
        assert_eq!((res.dispatch_count, res.gds_count, res.draw_count), (0, 0, 1));
        assert_eq!(dr_buf[0].draw_seq, 1);
        assert_eq!(dr_buf[0].vs_pgm, vs_addr);
        assert_eq!(dr_buf[0].ps_pgm, ps_addr);
        assert_eq!(res.draw_snap_misses, 0);
        assert_eq!(draw_snap_ok[0], 1);
        assert_eq!(draw_srt_lens[0], 0);
        assert_eq!((res.last_dispatch_seq, res.last_gds_op_seq, res.last_draw_seq), (1, 0, 1));
        {
            let rt_ref = unsafe { &*rt };
            let disp = rt_ref.dispatcher.lock().unwrap();
            let pm4 = &disp.state.agc.pm4;
            assert_eq!(
                (pm4.last_drained_dispatch_seq, pm4.last_drained_gds_op_seq, pm4.last_drained_draw_seq),
                (1, 0, 1)
            );
        }

        // 3) Tercera llamada con dst_disp_srt_flat nulo y out_disp_srt_lens no nulo -> seguro (srt_lens[0] == 0).
        srt_lens[0] = 99;
        let req_rest = YoteiPm4DrainBatchBuffers {
            after_dispatch_seq: res.last_dispatch_seq,
            after_gds_op_seq: res.last_gds_op_seq,
            after_draw_seq: res.last_draw_seq,
            max_dispatches: 8,
            max_draws: 8,
            dst_disp_srt_flat: ptr::null_mut(),
            disp_srt_stride: 0,
            ..req_trunc_disp
        };
        assert_eq!(
            unsafe { yotei_runtime_pm4_drain_batch(rt, &req_rest, &mut res) },
            YoteiStatus::Ok
        );
        assert!(!res.has_more);
        assert_eq!((res.dispatch_count, res.gds_count, res.draw_count), (1, 1, 1));
        assert_eq!(d_buf[0].dispatch_seq, 2);
        assert_eq!(g_buf[0].op_seq, 5);
        assert_eq!(dr_buf[0].draw_seq, 2);
        assert_eq!(dr_buf[0].vs_pgm, vs_addr);
        assert_eq!(dr_buf[0].ps_pgm, ps_addr);
        assert_eq!(snap_ok[0], 1);
        assert_eq!(srt_lens[0], 0);
        assert_eq!((res.last_dispatch_seq, res.last_gds_op_seq, res.last_draw_seq), (2, 5, 2));

        // 4) Honestidad de undrained_draws_dropped verificando que el cursor ya quedo en 2.
        let drops = {
            let rt_ref = unsafe { &*rt };
            let mut disp = rt_ref.dispatcher.lock().unwrap();
            let pm4 = &mut disp.state.agc.pm4;
            assert_eq!(pm4.last_drained_draw_seq, 2);
            for i in 0..(PM4_SNAPSHOT_POOL_LEN + 2) {
                if pm4.recent_draws.len() >= PM4_SNAPSHOT_POOL_LEN {
                    if let Some(evicted) = pm4.recent_draws.pop_front() {
                        if evicted.draw_seq > pm4.last_drained_draw_seq {
                            pm4.undrained_draws_dropped = pm4.undrained_draws_dropped.saturating_add(1);
                        }
                    }
                }
                pm4.recent_draws.push_back(Pm4DrawEvent {
                    draw_seq: 3 + i as u64,
                    op_seq: 10 + i as u64,
                    ..Pm4DrawEvent::default()
                });
            }
            (
                pm4.undrained_draws_dropped,
                pm4.undrained_dispatches_dropped,
                pm4.undrained_gds_ops_dropped,
            )
        };
        assert_eq!(drops, (2, 0, 0));

        unsafe { yotei_runtime_destroy(rt) };
    }

    #[test]
    fn p26_b3_resolve_vs_ssbo_slot_prefers_vs_srt_ptr_over_stale_srt_bytes() {
        let vs_target = [0x1122_3344u32; 8];
        let ps_target = [0x5566_7788u32; 8];
        let make_vs = |addr: u64| -> [u32; 4] {
            [
                addr as u32,
                (((addr >> 32) & 0xFFFF) as u32) | (16u32 << 16),
                2u32,
                0x0000_0000,
            ]
        };
        let vs_srt = make_vs(vs_target.as_ptr() as u64);
        let ps_srt = make_vs(ps_target.as_ptr() as u64);
        let ps_srt_bytes: Vec<u8> = ps_srt.iter().flat_map(|w| w.to_le_bytes()).collect();
        let vs_srt_ptr = vs_srt.as_ptr() as u64;
        let ps_target_ptr = ps_target.as_ptr() as u64;
        yotei_hle::guest_heap::register_guest_readable_range(vs_srt_ptr, 16);
        yotei_hle::guest_heap::register_guest_readable_range(vs_target.as_ptr() as u64, 32);
        yotei_hle::guest_heap::register_guest_readable_range(ps_target_ptr, 32);
        let vs_ud = [0u32; 32];
        let ps_srt_ptr = ps_srt.as_ptr() as u64;
        let mut info = YoteiVSharpInfo::default();
        let st = unsafe {
            yotei_runtime_resolve_vs_ssbo_slot(
                vs_ud.as_ptr(),
                vs_srt_ptr,
                ps_srt_ptr,
                ps_srt_bytes.as_ptr(),
                ps_srt_bytes.len(),
                std::ptr::null(),
                0,
                1,
                0,
                0,
                &mut info,
            )
        };
        assert_eq!(st, YoteiStatus::Ok);
        assert_eq!(info.base_addr, vs_target.as_ptr() as u64);
        // Cuando el SRT en RAM viva fue reciclado a ceros, debe resolver desde el snapshot
        // submit-time (`srt_bytes`) si `vs_ud` apunta al mismo `ps_srt_ptr`.
        let zero_live_srt = [0u32; 4];
        let zero_live_ptr = zero_live_srt.as_ptr() as u64;
        let mut vs_ud_snap = [0u32; 32];
        vs_ud_snap[0] = zero_live_ptr as u32;
        vs_ud_snap[1] = (zero_live_ptr >> 32) as u32;
        let mut info_snap = YoteiVSharpInfo::default();
        let st_snap = unsafe {
            yotei_runtime_resolve_vs_ssbo_slot(
                vs_ud_snap.as_ptr(),
                zero_live_ptr,
                zero_live_ptr,
                ps_srt_bytes.as_ptr(),
                ps_srt_bytes.len(),
                std::ptr::null(),
                0,
                1,
                8 << 16,
                0,
                &mut info_snap,
            )
        };
        assert_eq!(st_snap, YoteiStatus::Ok);
        assert_eq!(info_snap.base_addr, ps_target_ptr);
        // Cuando vs_srt_ptr es 0, debe seguir usando srt_bytes como respaldo.
        let mut info_fb = YoteiVSharpInfo::default();
        let st_fb = unsafe {
            yotei_runtime_resolve_vs_ssbo_slot(
                vs_ud.as_ptr(),
                0,
                0,
                ps_srt_bytes.as_ptr(),
                ps_srt_bytes.len(),
                std::ptr::null(),
                0,
                1,
                0,
                0,
                &mut info_fb,
            )
        };
        yotei_hle::guest_heap::unregister_guest_range(vs_srt_ptr, 16);
        yotei_hle::guest_heap::unregister_guest_range(vs_target.as_ptr() as u64, 32);
        yotei_hle::guest_heap::unregister_guest_range(ps_target_ptr, 32);
        assert_eq!(st_fb, YoteiStatus::Ok);
        assert_eq!(info_fb.base_addr, ps_target_ptr);
    }

    #[test]
    fn p26_b3_hash_srt_bytes_tsharp_detects_content_mutation() {
        let mut backing = vec![0u8; 8192];
        let base = (backing.as_ptr() as usize + 255) & !255;
        let off = base - (backing.as_ptr() as usize);
        backing[off] = 0x33;
        backing[off + 128] = 0x77;
        yotei_hle::guest_heap::register_guest_readable_range(
            backing.as_ptr() as u64,
            backing.len(),
        );
        let w63 = 63u32;
        let dw: [u32; 8] = [
            (((base as u64) >> 8) & 0xFFFF_FFFF) as u32,
            ((((base as u64) >> 40) & 0xFF) as u32) | (0x01u32 << 20) | ((w63 & 0x3) << 30),
            ((w63 >> 2) & 0x0FFF) | ((w63 & 0x3FFF) << 14),
            (9u32 << 28) | (5u32 << 20) | 0x0924,
            0,
            0,
            0,
            0,
        ];
        let srt: Vec<u8> = dw.iter().flat_map(|v| v.to_le_bytes()).collect();
        let mut h1 = 0u64;
        let st1 = unsafe { yotei_runtime_hash_srt_bytes_tsharp(srt.as_ptr(), srt.len(), 0, &mut h1) };
        backing[off] ^= 0xAA;
        let mut h2 = 0u64;
        let st2 = unsafe { yotei_runtime_hash_srt_bytes_tsharp(srt.as_ptr(), srt.len(), 0, &mut h2) };
        yotei_hle::guest_heap::unregister_guest_range(backing.as_ptr() as u64, backing.len());
        assert_eq!(st1, YoteiStatus::Ok);
        assert_eq!(st2, YoteiStatus::Ok);
        assert_ne!(h1, 0);
        assert_ne!(h1, h2);
    }
}
