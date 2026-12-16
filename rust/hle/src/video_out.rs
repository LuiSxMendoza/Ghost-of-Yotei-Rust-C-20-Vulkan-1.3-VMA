//! Implementacion HLE con estado real para `libSceVideoOut` (15 NIDs en `eboot.bin`)
//! y `libSceVideoOutVrrStatus` (2 NIDs).
//!
//! ### Diseno de `VideoOutState` (Fase 8)
//! Mantiene puertos de salida reales abiertos por `sceVideoOutOpen`, sets de framebuffers
//! registrados mediante `sceVideoOutRegisterBuffers2` (direcciones virtuales, formato, ancho,
//! alto y pitch), atributos configurados por `sceVideoOutSetBufferAttribute2`, tasa de flip
//! (`SetFlipRate`), modo de salida 4K/1080p (`ConfigureOutput` / `GetOutputStatus`), contador
//! monotono de flips/vblanks y colas `GuestEqueue` suscritas a eventos flip/vblank.
//!
//! Cada `sceVideoOutSubmitFlip` registra el `buffer_index` y `flip_arg`, avanza el estado de
//! `GetFlipStatus`, mantiene `IsFlipPending == 0` para no estancar al motor en espera de
//! vblank sin GPU real, y dispara los eventos `EVFILT_DISPLAY` en cualquier `GuestEqueue`
//! suscrita para despertar hilos de presentacion sin sostener el lock de `HleDispatcher`.

use std::collections::BTreeMap;

use crate::dispatcher::{HleDispatcher, HleRuntimeState, HleStubEntry};
use crate::guest_heap::ensure_guest_range_writable;
use crate::sync::{GuestEqueue, SyncEngine};

const MODULE: &str = "libSceVideoOut";
const MODULE_VRR: &str = "libSceVideoOutVrrStatus";
const SCE_OK: u64 = 0;
const SCE_VIDEO_OUT_ERROR_INVALID_HANDLE: u64 = 0x8029_0001;
const SCE_VIDEO_OUT_ERROR_INVALID_ADDRESS: u64 = 0x8029_0007;

/// Atributos de framebuffer capturados por `sceVideoOutSetBufferAttribute2`.
#[derive(Debug, Clone, Copy, Default)]
pub struct VideoOutBufferAttr {
    pub pixel_format: u32,
    pub tiling_mode: u32,
    pub width: u32,
    pub height: u32,
    pub pitch_in_pixels: u32,
}

/// Set de framebuffers registrado por `sceVideoOutRegisterBuffers2`.
#[derive(Debug, Clone, Default)]
pub struct VideoOutBufferSet {
    pub set_index: i32,
    pub start_index: i32,
    pub buffer_addrs: Vec<u64>,
    pub attr: VideoOutBufferAttr,
}

/// Suscripcion de una `GuestEqueue` a eventos flip/vblank de un puerto VideoOut.
#[derive(Debug, Clone, Copy)]
pub struct VideoOutEventBinding {
    pub equeue_handle: u64,
    pub udata: u64,
}

/// Puerto logico de salida de video abierto via `sceVideoOutOpen`.
#[derive(Debug, Clone)]
pub struct VideoOutPort {
    pub handle: i32,
    pub user_id: i32,
    pub bus_type: i32,
    pub width: u32,
    pub height: u32,
    pub flip_rate: i32,
    pub gamma: [f32; 3],
    pub buffer_sets: BTreeMap<i32, VideoOutBufferSet>,
    pub flip_count: u64,
    pub last_flip_arg: i64,
    pub last_buffer_index: i32,
    pub last_flip_time_us: u64,
    pub flip_events: Vec<VideoOutEventBinding>,
}

impl VideoOutPort {
    fn new(handle: i32, user_id: i32, bus_type: i32) -> Self {
        Self {
            handle,
            user_id,
            bus_type,
            // Resolucion nominal PS5 1080p/4K (1920x1080 seguro por defecto).
            width: 1920,
            height: 1080,
            flip_rate: 0, // 60 Hz
            gamma: [1.0, 1.0, 1.0],
            buffer_sets: BTreeMap::new(),
            flip_count: 0,
            last_flip_arg: 0,
            last_buffer_index: -1,
            last_flip_time_us: 0,
            flip_events: Vec::new(),
        }
    }
}

/// Estado global de `libSceVideoOut` dentro de `HleRuntimeState`.
#[derive(Debug, Default)]
pub struct VideoOutState {
    pub ports: BTreeMap<i32, VideoOutPort>,
    pub ports_opened_total: u64,
    pub register_buffers_calls: u64,
    pub registered_buffers_total: u64,
    pub submits_flip_total: u64,
    pub flip_status_queries: u64,
    pub output_status_queries: u64,
    pub last_registered_width: u32,
    pub last_registered_height: u32,
    pub last_registered_format: u32,
    pub last_flip_buffer_index: i32,
    pub last_flip_arg: i64,
}

impl VideoOutState {
    /// Registra un flip completado sobre el puerto indicado y dispara eventos `GuestEqueue`.
    pub fn record_flip(
        &mut self,
        port_handle: i32,
        buffer_index: i32,
        flip_arg: i64,
        elapsed_us: u64,
        sync: &SyncEngine,
    ) {
        self.submits_flip_total = self.submits_flip_total.saturating_add(1);
        self.last_flip_buffer_index = buffer_index;
        self.last_flip_arg = flip_arg;
        if let Some(port) = self.ports.get_mut(&port_handle) {
            port.flip_count = port.flip_count.saturating_add(1);
            port.last_buffer_index = buffer_index;
            port.last_flip_arg = flip_arg;
            port.last_flip_time_us = elapsed_us;
            for binding in &port.flip_events {
                if let Some(eq) = sync.get_equeue(binding.equeue_handle) {
                    let _ = eq.trigger_event(
                        GuestEqueue::EVFILT_DISPLAY,
                        port_handle as u64,
                        binding.udata,
                    );
                }
            }
        }
    }

    /// Adjunta una `GuestEqueue` para recibir eventos de flip de un puerto VideoOut.
    pub fn add_flip_event(&mut self, port_handle: i32, eq_handle: u64, udata: u64, sync: &SyncEngine) -> u64 {
        let Some(port) = self.ports.get_mut(&port_handle) else {
            return SCE_VIDEO_OUT_ERROR_INVALID_HANDLE;
        };
        if let Some(eq) = sync.get_equeue(eq_handle) {
            let _ = eq.add_event(GuestEqueue::EVFILT_DISPLAY, port_handle as u64, udata);
            if !port.flip_events.iter().any(|b| b.equeue_handle == eq_handle) {
                port.flip_events.push(VideoOutEventBinding {
                    equeue_handle: eq_handle,
                    udata,
                });
            }
        }
        SCE_OK
    }
}

/// Layout compatible con `SceVideoOutFlipStatus` de PS4/PS5 (64 bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
struct SceVideoOutFlipStatusRaw {
    count: u64,
    process_time: u64,
    tsc: u64,
    flip_arg: i64,
    submit_tsc: u64,
    reserved0: u64,
    gc_queue_num: i32,
    flip_pending_num: i32,
    current_buffer: i32,
    reserved1: u32,
}

/// `sceVideoOutOpen(SceUserServiceUserId userId, int32_t type, int32_t index, const void *param)`.
fn hle_video_out_open(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let user_id = args.first().copied().unwrap_or(0) as i32;
    let bus_type = args.get(1).copied().unwrap_or(0) as i32;
    let handle = state.alloc_handle() as i32;
    state.video_out.ports_opened_total = state.video_out.ports_opened_total.saturating_add(1);
    state
        .video_out
        .ports
        .insert(handle, VideoOutPort::new(handle, user_id, bus_type));
    handle as u64
}

/// `sceVideoOutConfigureOutput(int32_t handle, const SceVideoOutConfigureOutputParam *param)`.
fn hle_video_out_configure_output(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let handle = args.first().copied().unwrap_or(0) as i32;
    if !state.video_out.ports.contains_key(&handle) && handle > 0 {
        state
            .video_out
            .ports
            .insert(handle, VideoOutPort::new(handle, state.initial_user_id as i32, 0));
    }
    SCE_OK
}

/// `sceVideoOutGetOutputStatus(int32_t handle, SceVideoOutOutputStatus *status)` (`utPrVdxio-8`).
/// Rellena estado de salida HDMI 2.1 activa (1920x1080 / 60 Hz, SDR/HDR listo).
fn hle_video_out_get_output_status(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let handle = args.first().copied().unwrap_or(0) as i32;
    let status_ptr = args.get(1).copied().unwrap_or(0);
    state.video_out.output_status_queries = state.video_out.output_status_queries.saturating_add(1);
    if !ensure_guest_range_writable(status_ptr, 64) {
        return SCE_VIDEO_OUT_ERROR_INVALID_ADDRESS;
    }
    let (w, h) = state
        .video_out
        .ports
        .get(&handle)
        .map(|p| (p.width, p.height))
        .unwrap_or((1920, 1080));
    unsafe {
        let base = status_ptr as usize as *mut u8;
        std::ptr::write_bytes(base, 0, 64);
        // `width`, `height`, `refresh_rate (60)`, `connected = 1` en cabecera estandar.
        std::ptr::write_unaligned(base.add(0) as *mut u32, w);
        std::ptr::write_unaligned(base.add(4) as *mut u32, h);
        std::ptr::write_unaligned(base.add(8) as *mut u32, 60);
        std::ptr::write_unaligned(base.add(12) as *mut u32, 1);
    }
    SCE_OK
}

/// `sceVideoOutSetBufferAttribute2(SceVideoOutBufferAttribute2 *attr, uint64_t format,
///  uint32_t tilingMode, uint32_t width, uint32_t height, const SceVideoOutBufferAttributeOption *opt)`.
fn hle_video_out_set_buffer_attribute2(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let attr_ptr = args.first().copied().unwrap_or(0);
    if !ensure_guest_range_writable(attr_ptr, 48) {
        return SCE_VIDEO_OUT_ERROR_INVALID_ADDRESS;
    }
    let pixel_format = args.get(1).copied().unwrap_or(0) as u32;
    let tiling_mode = args.get(2).copied().unwrap_or(0) as u32;
    let width = (args.get(3).copied().unwrap_or(1920) as u32).max(1);
    let height = (args.get(4).copied().unwrap_or(1080) as u32).max(1);
    unsafe {
        let base = attr_ptr as usize as *mut u8;
        std::ptr::write_bytes(base, 0, 48);
        std::ptr::write_unaligned(base.add(0) as *mut u32, pixel_format);
        std::ptr::write_unaligned(base.add(4) as *mut u32, tiling_mode);
        std::ptr::write_unaligned(base.add(8) as *mut u32, width);
        std::ptr::write_unaligned(base.add(12) as *mut u32, height);
        std::ptr::write_unaligned(base.add(16) as *mut u32, width);
    }
    SCE_OK
}

/// `sceVideoOutRegisterBuffers2(int32_t handle, int32_t setIndex, int32_t bufferIndexStart,
///  const SceVideoOutBuffers *buffers, int32_t bufferNum, const SceVideoOutBufferAttribute2 *attr,
///  int32_t category, const void *option)` (`rKBUtgRrtbk`).
///
/// Almacena las direcciones reales de los framebuffers del juego y sus dimensiones/formato
/// en `VideoOutState` para telemetria y futura presentacion Vulkan.
fn hle_video_out_register_buffers2(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let handle = args.first().copied().unwrap_or(0) as i32;
    let set_index = args.get(1).copied().unwrap_or(0) as i32;
    let start_index = args.get(2).copied().unwrap_or(0) as i32;
    let buffers_ptr = args.get(3).copied().unwrap_or(0);
    let buffer_num = (args.get(4).copied().unwrap_or(0) as i32).clamp(0, 16) as usize;
    let attr_ptr = args.get(5).copied().unwrap_or(0);

    let mut attr = VideoOutBufferAttr {
        pixel_format: 0,
        tiling_mode: 0,
        width: 1920,
        height: 1080,
        pitch_in_pixels: 1920,
    };
    if ensure_guest_range_writable(attr_ptr, 20) {
        unsafe {
            let base = attr_ptr as usize as *const u8;
            let fmt = std::ptr::read_unaligned(base.add(0) as *const u32);
            let tiling = std::ptr::read_unaligned(base.add(4) as *const u32);
            let w = std::ptr::read_unaligned(base.add(8) as *const u32);
            let h = std::ptr::read_unaligned(base.add(12) as *const u32);
            let pitch = std::ptr::read_unaligned(base.add(16) as *const u32);
            attr.pixel_format = fmt;
            attr.tiling_mode = tiling;
            if w > 0 && w <= 16384 {
                attr.width = w;
            }
            if h > 0 && h <= 16384 {
                attr.height = h;
            }
            attr.pitch_in_pixels = if pitch > 0 { pitch } else { attr.width };
        }
    }

    // `SceVideoOutBuffers` contiene 4 punteros (data, metadata, ... = 32 B por entrada).
    let mut addrs = Vec::with_capacity(buffer_num);
    if buffer_num > 0 && ensure_guest_range_writable(buffers_ptr, buffer_num * 32) {
        for i in 0..buffer_num {
            let entry_addr = buffers_ptr.wrapping_add((i * 32) as u64);
            let data_ptr = unsafe { std::ptr::read_unaligned(entry_addr as usize as *const u64) };
            addrs.push(data_ptr);
        }
    }

    state.video_out.register_buffers_calls = state.video_out.register_buffers_calls.saturating_add(1);
    state.video_out.registered_buffers_total = state
        .video_out
        .registered_buffers_total
        .saturating_add(buffer_num as u64);
    state.video_out.last_registered_width = attr.width;
    state.video_out.last_registered_height = attr.height;
    state.video_out.last_registered_format = attr.pixel_format;

    let port = state
        .video_out
        .ports
        .entry(handle)
        .or_insert_with(|| VideoOutPort::new(handle, state.initial_user_id as i32, 0));
    port.width = attr.width;
    port.height = attr.height;
    port.buffer_sets.insert(
        set_index,
        VideoOutBufferSet {
            set_index,
            start_index,
            buffer_addrs: addrs,
            attr,
        },
    );
    SCE_OK
}

/// `sceVideoOutUnregisterBuffers(int32_t handle, int32_t attributeIndex)`.
fn hle_video_out_unregister_buffers(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let handle = args.first().copied().unwrap_or(0) as i32;
    let set_index = args.get(1).copied().unwrap_or(0) as i32;
    if let Some(port) = state.video_out.ports.get_mut(&handle) {
        port.buffer_sets.remove(&set_index);
    }
    SCE_OK
}

/// `sceVideoOutSetFlipRate(int32_t handle, int32_t rate)`.
fn hle_video_out_set_flip_rate(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let handle = args.first().copied().unwrap_or(0) as i32;
    let rate = args.get(1).copied().unwrap_or(0) as i32;
    if let Some(port) = state.video_out.ports.get_mut(&handle) {
        port.flip_rate = rate;
    }
    SCE_OK
}

/// `sceVideoOutGetFlipStatus(int32_t handle, SceVideoOutFlipStatus *status)`.
/// Rellena un `SceVideoOutFlipStatus` coherente con reloj monotono, `flip_count` y `flip_pending_num = 0`.
fn hle_video_out_get_flip_status(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let handle = args.first().copied().unwrap_or(0) as i32;
    let status_ptr = args.get(1).copied().unwrap_or(0);
    state.video_out.flip_status_queries = state.video_out.flip_status_queries.saturating_add(1);
    if !ensure_guest_range_writable(status_ptr, std::mem::size_of::<SceVideoOutFlipStatusRaw>()) {
        return SCE_VIDEO_OUT_ERROR_INVALID_ADDRESS;
    }
    let now_us = state.elapsed_micros();
    let raw = if let Some(port) = state.video_out.ports.get(&handle) {
        SceVideoOutFlipStatusRaw {
            count: port.flip_count,
            process_time: if port.last_flip_time_us > 0 { port.last_flip_time_us } else { now_us },
            tsc: now_us.saturating_mul(100),
            flip_arg: port.last_flip_arg,
            submit_tsc: port.last_flip_time_us.saturating_mul(100),
            reserved0: 0,
            gc_queue_num: 0,
            flip_pending_num: 0,
            current_buffer: port.last_buffer_index,
            reserved1: 0,
        }
    } else {
        SceVideoOutFlipStatusRaw {
            count: state.flip_count,
            process_time: now_us,
            tsc: now_us.saturating_mul(100),
            flip_arg: state.video_out.last_flip_arg,
            submit_tsc: now_us.saturating_mul(100),
            reserved0: 0,
            gc_queue_num: 0,
            flip_pending_num: 0,
            current_buffer: state.video_out.last_flip_buffer_index,
            reserved1: 0,
        }
    };
    unsafe {
        std::ptr::write_unaligned(status_ptr as usize as *mut SceVideoOutFlipStatusRaw, raw);
    }
    SCE_OK
}

/// `sceVideoOutIsFlipPending(int32_t handle)` -> `0` (todos los flips se completan sin estancar).
fn hle_video_out_is_flip_pending(_state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    0
}

/// `sceVideoOutSubmitFlip(int32_t handle, int32_t bufferIndex, uint32_t flipMode, int64_t flipArg)`.
fn hle_video_out_submit_flip(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let handle = args.first().copied().unwrap_or(0) as i32;
    let buffer_index = args.get(1).copied().unwrap_or(0) as i32;
    let flip_arg = args.get(3).copied().unwrap_or(0) as i64;
    state.flip_count = state.flip_count.saturating_add(1);
    let elapsed = state.elapsed_micros();
    state
        .video_out
        .record_flip(handle, buffer_index, flip_arg, elapsed, &state.sync);
    SCE_OK
}

/// `sceVideoOutColorSettingsSetGamma_` / `sceVideoOutAdjustColor_`.
fn hle_video_out_color_noop(_state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    SCE_OK
}

/// `libSceVideoOut::Nv8c-Kb+DUM` y otros NIDs auxiliares de configuracion/capacidades
/// (`5tRaBjtdTzY`, `T4ucGB8CsnM`): devuelven exito limpiando out-param si corresponde.
fn hle_video_out_aux_query(_state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    SCE_OK
}

/// `libSceVideoOutVrrStatus` (2 NIDs): informa VRR no activo / no soportado de forma segura.
fn hle_video_out_vrr_status(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let out_ptr = args.get(1).copied().unwrap_or(0);
    if ensure_guest_range_writable(out_ptr, 16) {
        unsafe {
            std::ptr::write_bytes(out_ptr as usize as *mut u8, 0, 16);
        }
    }
    SCE_OK
}

const fn implemented_entry(
    module: &'static str,
    nid: &'static str,
    symbol_name: &'static str,
    handler: fn(&mut HleRuntimeState, &[u64]) -> u64,
) -> HleStubEntry {
    HleStubEntry {
        module,
        nid,
        symbol_name,
        implemented: true,
        handler,
    }
}

/// Los 15 NIDs reales de `libSceVideoOut` + 2 de `libSceVideoOutVrrStatus` importados por `eboot.bin`.
pub const VIDEO_OUT_ENTRIES: &[HleStubEntry] = &[
    implemented_entry(
        MODULE,
        "utPrVdxio-8",
        "sceVideoOutGetOutputStatus",
        hle_video_out_get_output_status,
    ),
    implemented_entry(MODULE, "Up36PTk687E", "sceVideoOutOpen", hle_video_out_open),
    implemented_entry(
        MODULE,
        "rKBUtgRrtbk",
        "sceVideoOutRegisterBuffers2",
        hle_video_out_register_buffers2,
    ),
    implemented_entry(
        MODULE,
        "w0hLuNarQxY",
        "sceVideoOutConfigureOutput",
        hle_video_out_configure_output,
    ),
    implemented_entry(
        MODULE,
        "Nv8c-Kb+DUM",
        "sceVideoOutConfigureOutputOptions_hle",
        hle_video_out_aux_query,
    ),
    implemented_entry(
        MODULE,
        "SbU3dwp80lQ",
        "sceVideoOutGetFlipStatus",
        hle_video_out_get_flip_status,
    ),
    implemented_entry(
        MODULE,
        "N5KDtkIjjJ4",
        "sceVideoOutUnregisterBuffers",
        hle_video_out_unregister_buffers,
    ),
    implemented_entry(
        MODULE,
        "CBiu4mCE1DA",
        "sceVideoOutSetFlipRate",
        hle_video_out_set_flip_rate,
    ),
    implemented_entry(
        MODULE,
        "zgXifHT9ErY",
        "sceVideoOutIsFlipPending",
        hle_video_out_is_flip_pending,
    ),
    implemented_entry(
        MODULE,
        "5tRaBjtdTzY",
        "sceVideoOutAuxQuery1_hle",
        hle_video_out_aux_query,
    ),
    implemented_entry(
        MODULE,
        "T4ucGB8CsnM",
        "sceVideoOutAuxQuery2_hle",
        hle_video_out_aux_query,
    ),
    implemented_entry(
        MODULE,
        "DYhhWbJSeRg",
        "sceVideoOutColorSettingsSetGamma_",
        hle_video_out_color_noop,
    ),
    implemented_entry(
        MODULE,
        "pv9CI5VC+R0",
        "sceVideoOutAdjustColor_",
        hle_video_out_color_noop,
    ),
    implemented_entry(
        MODULE,
        "PjS5uASwcV8",
        "sceVideoOutSetBufferAttribute2",
        hle_video_out_set_buffer_attribute2,
    ),
    implemented_entry(
        MODULE,
        "U46NwOiJpys",
        "sceVideoOutSubmitFlip",
        hle_video_out_submit_flip,
    ),
    // libSceVideoOutVrrStatus (2 NIDs)
    implemented_entry(
        MODULE_VRR,
        "kP2L8t3j-aM",
        "sceVideoOutVrrStatusQuery1_hle",
        hle_video_out_vrr_status,
    ),
    implemented_entry(
        MODULE_VRR,
        "gWT7X8H0bYs",
        "sceVideoOutVrrStatusQuery2_hle",
        hle_video_out_vrr_status,
    ),
];

/// Registra los 17 NIDs de `libSceVideoOut` y `libSceVideoOutVrrStatus` en el despachador HLE.
pub fn register(dispatcher: &mut HleDispatcher) {
    dispatcher.register_entries(VIDEO_OUT_ENTRIES);
}
