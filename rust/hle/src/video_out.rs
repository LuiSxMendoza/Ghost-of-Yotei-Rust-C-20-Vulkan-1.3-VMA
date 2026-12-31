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
use crate::guest_heap::{ensure_guest_range_readable_commit_rw, ensure_guest_range_writable};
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

/// Snapshot forense en solo lectura del framebuffer presentado en el ultimo flip.
///
/// Se captura de forma segura mediante `ensure_guest_range_readable` al ejecutarse
/// `sceVideoOutSubmitFlip`, `sceAgcDriverSetFlip` o `sce::Agc::Core::setFlip`.
#[derive(Debug, Clone, Copy, Default)]
pub struct VideoOutFramebufferSnapshot {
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
    pub nonzero_bytes_sampled: u64,
    pub sample_bytes_checked: u64,
    pub checksum_fnv64: u64,
    pub first_nonzero_pixel: u32,
}

impl VideoOutPort {
    /// Resuelve la direccion virtual y atributos del framebuffer asociado a `buffer_index`.
    pub fn resolve_buffer(&self, buffer_index: i32) -> Option<(u64, VideoOutBufferAttr)> {
        for set in self.buffer_sets.values() {
            if buffer_index >= set.start_index {
                let local_idx = (buffer_index - set.start_index) as usize;
                if let Some(&addr) = set.buffer_addrs.get(local_idx) {
                    return Some((addr, set.attr));
                }
            }
        }
        // Fallback: si el juego uso un indice relativo al primer set registrado.
        if buffer_index >= 0 {
            let idx = buffer_index as usize;
            for set in self.buffer_sets.values() {
                if let Some(&addr) = set.buffer_addrs.get(idx) {
                    return Some((addr, set.attr));
                }
            }
        }
        None
    }
}

/// Inspecciona de forma segura (solo lectura + muestreo acotado) un framebuffer invitado.
///
/// Toma hasta 64 bloques de 4 KiB distribuidos uniformemente a lo largo del buffer
/// (maximo 256 KiB por flip) validando cada bloque con `ensure_guest_range_readable` para
/// evitar cualquier Access Violation y mantener baja latencia incluso a 3840x2160.
pub fn inspect_guest_framebuffer(
    flip_seq: u64,
    port_handle: i32,
    buffer_index: i32,
    flip_arg: i64,
    buffer_addr: u64,
    attr: VideoOutBufferAttr,
) -> VideoOutFramebufferSnapshot {
    let pitch = attr.pitch_in_pixels.max(attr.width).max(1);
    let height = attr.height.max(1);
    // Asumimos 4 bytes por pixel (RGBA8 / BGRA8 / A2R10G10B10) como cota base segura.
    let total_bytes = (u64::from(pitch)).saturating_mul(u64::from(height)).saturating_mul(4);
    let mut snap = VideoOutFramebufferSnapshot {
        flip_seq,
        port_handle,
        buffer_index,
        flip_arg,
        buffer_addr,
        width: attr.width,
        height: attr.height,
        pitch_in_pixels: pitch,
        pixel_format: attr.pixel_format,
        tiling_mode: attr.tiling_mode,
        total_bytes,
        readable: false,
        has_nonzero_pixels: false,
        nonzero_bytes_sampled: 0,
        sample_bytes_checked: 0,
        checksum_fnv64: 0xcbf2_9ce4_8422_2325,
        first_nonzero_pixel: 0,
    };
    if buffer_addr < 0x10000 || total_bytes == 0 {
        return snap;
    }
    const CHUNK_BYTES: usize = 4096;
    const MAX_CHUNKS: usize = 64;
    let total_usize = (total_bytes as usize).min(256 * 1024 * 1024);
    let num_chunks = if total_usize <= CHUNK_BYTES * MAX_CHUNKS {
        (total_usize + CHUNK_BYTES - 1) / CHUNK_BYTES
    } else {
        MAX_CHUNKS
    };
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut any_readable = false;
    let mut nonzero_bytes: u64 = 0;
    let mut checked_bytes: u64 = 0;
    let mut first_nz_px: u32 = 0;

    for c in 0..num_chunks {
        let offset = if num_chunks <= 1 {
            0
        } else {
            let max_off = total_usize.saturating_sub(CHUNK_BYTES);
            (max_off.saturating_mul(c)) / (num_chunks - 1)
        };
        let chunk_len = CHUNK_BYTES.min(total_usize.saturating_sub(offset));
        if chunk_len == 0 {
            continue;
        }
        let addr = buffer_addr.wrapping_add(offset as u64);
        // Los framebuffers en direct memory (> 1 GiB) pueden seguir en MEM_RESERVE privada RW
        // si la CPU aun no escribio en ellos; comprometemos de forma segura cada bloque muestreado.
        if !ensure_guest_range_readable_commit_rw(addr, chunk_len) {
            continue;
        }
        any_readable = true;
        checked_bytes = checked_bytes.saturating_add(chunk_len as u64);
        let slice = unsafe { std::slice::from_raw_parts(addr as usize as *const u8, chunk_len) };
        for &b in slice {
            if b != 0 {
                nonzero_bytes = nonzero_bytes.saturating_add(1);
            }
            hash ^= u64::from(b);
            hash = hash.wrapping_mul(0x0000_0100_0000_01B3);
        }
        if first_nz_px == 0 {
            for px in slice.chunks_exact(4) {
                let v = u32::from_le_bytes([px[0], px[1], px[2], px[3]]);
                if v != 0 {
                    first_nz_px = v;
                    break;
                }
            }
        }
    }
    snap.readable = any_readable;
    snap.sample_bytes_checked = checked_bytes;
    snap.nonzero_bytes_sampled = nonzero_bytes;
    snap.has_nonzero_pixels = nonzero_bytes > 0;
    snap.checksum_fnv64 = hash;
    snap.first_nonzero_pixel = first_nz_px;
    snap
}

/// Estado global de `libSceVideoOut` dentro de `HleRuntimeState`.
#[derive(Debug, Default)]
pub struct VideoOutState {
    pub ports: BTreeMap<i32, VideoOutPort>,
    pub ports_opened_total: u64,
    pub register_buffers_calls: u64,
    pub registered_buffers_total: u64,
    pub submits_flip_total: u64,
    pub flips_with_nonzero_pixels: u64,
    pub flip_status_queries: u64,
    pub output_status_queries: u64,
    pub last_registered_width: u32,
    pub last_registered_height: u32,
    pub last_registered_format: u32,
    pub last_flip_buffer_index: i32,
    pub last_flip_arg: i64,
    /// Fase 26: marca temporal (us) del ultimo flip regulado por el limitador cooperativo VSync.
    pub last_paced_flip_us: u64,
    /// Snapshot forense del ultimo flip completado (para telemetria y puente Vulkan 1.3).
    pub last_flip_snapshot: VideoOutFramebufferSnapshot,
}

impl VideoOutState {
    /// Registra un flip completado sobre el puerto indicado, inspecciona en solo lectura el
    /// framebuffer asociado y dispara eventos `EVFILT_DISPLAY` en `GuestEqueue`.
    pub fn record_flip(
        &mut self,
        port_handle: i32,
        buffer_index: i32,
        flip_arg: i64,
        elapsed_us: u64,
        sync: &SyncEngine,
    ) {
        self.submits_flip_total = self.submits_flip_total.saturating_add(1);
        let flip_seq = self.submits_flip_total;
        self.last_flip_buffer_index = buffer_index;
        self.last_flip_arg = flip_arg;
        let resolved = if let Some(port) = self.ports.get_mut(&port_handle) {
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
            port.resolve_buffer(buffer_index)
        } else {
            // Si el juego paso un handle distinto o implicito, buscar en el primer puerto activo.
            self.ports
                .values()
                .next()
                .and_then(|p| p.resolve_buffer(buffer_index))
        };

        if let Some((buf_addr, attr)) = resolved {
            let snap = inspect_guest_framebuffer(
                flip_seq,
                port_handle,
                buffer_index,
                flip_arg,
                buf_addr,
                attr,
            );
            if snap.has_nonzero_pixels {
                self.flips_with_nonzero_pixels = self.flips_with_nonzero_pixels.saturating_add(1);
            }
            self.last_flip_snapshot = snap;
        } else {
            self.last_flip_snapshot = VideoOutFramebufferSnapshot {
                flip_seq,
                port_handle,
                buffer_index,
                flip_arg,
                width: self.last_registered_width,
                height: self.last_registered_height,
                pixel_format: self.last_registered_format,
                ..VideoOutFramebufferSnapshot::default()
            };
        }
    }

    /// Copia y reescala de forma segura el ultimo framebuffer invitado legible a un buffer RGBA8
    /// del host (`dst_w * dst_h * 4` bytes) para subirlo al swapchain Vulkan 1.3.
    ///
    /// Devuelve `true` si el framebuffer invitado estaba legible y contenia pixeles no nulos.
    pub fn copy_last_frame_to_rgba8(&self, dst: &mut [u8], dst_w: u32, dst_h: u32) -> bool {
        let snap = self.last_flip_snapshot;
        let needed = (dst_w as usize).saturating_mul(dst_h as usize).saturating_mul(4);
        if !snap.readable
            || !snap.has_nonzero_pixels
            || snap.buffer_addr < 0x10000
            || snap.width == 0
            || snap.height == 0
            || dst_w == 0
            || dst_h == 0
            || dst.len() < needed
        {
            return false;
        }
        let src_w = snap.width as usize;
        let src_h = snap.height as usize;
        let src_pitch = (snap.pitch_in_pixels.max(snap.width) as usize).max(src_w);
        let row_bytes = src_w.saturating_mul(4);
        let dst_w_us = dst_w as usize;
        let dst_h_us = dst_h as usize;

        for dy in 0..dst_h_us {
            let sy = (dy.saturating_mul(src_h)) / dst_h_us;
            let row_addr = snap
                .buffer_addr
                .wrapping_add((sy.saturating_mul(src_pitch).saturating_mul(4)) as u64);
            if !ensure_guest_range_readable_commit_rw(row_addr, row_bytes) {
                return false;
            }
            let src_row = unsafe { std::slice::from_raw_parts(row_addr as usize as *const u8, row_bytes) };
            let dst_row = &mut dst[dy * dst_w_us * 4..(dy + 1) * dst_w_us * 4];
            for dx in 0..dst_w_us {
                let sx = (dx.saturating_mul(src_w)) / dst_w_us;
                let s_off = sx * 4;
                let d_off = dx * 4;
                // Los framebuffers PS5 suelen ser BGRA8 o RGBA8; preservamos canales y forzamos alpha opaco.
                dst_row[d_off] = src_row[s_off];
                dst_row[d_off + 1] = src_row[s_off + 1];
                dst_row[d_off + 2] = src_row[s_off + 2];
                dst_row[d_off + 3] = if src_row[s_off + 3] == 0 { 0xFF } else { src_row[s_off + 3] };
            }
        }
        true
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

/// Fase 26/30: aplica un limitador cooperativo VSync (`16_000 us` base = 62,5 Hz) fuera de
/// `dispatcher.lock()` via `PendingBlockingOp::Sleep` solo cuando `--boot-window` interactivo
/// esta activo y `Videodec2` no esta reproduciendo video. En Fase 30 escala gradualmente hasta
/// `48_000 us` cuando el backlog PM4 no drenado supera el 40% del pool para reducir
/// `undrained_drops` sin bloquear ni afectar el reloj de audio.
pub(crate) fn compute_vsync_pacing_interval_us(
    pending_draws: u64,
    draw_pool_len: usize,
    pending_disps: u64,
    disp_pool_len: usize,
    consumer_active: bool,
) -> u64 {
    const MIN_FLIP_INTERVAL_US: u64 = 16_000;
    if !consumer_active || draw_pool_len == 0 {
        return MIN_FLIP_INTERVAL_US;
    }
    // Fase 30/31/32: escalar pacing cooperativo por saturacion del pool de draws y, una vez activa
    // la escena 3D (`pending_draws >= 128`), tambien por saturacion de dispatches (`disp_pct >= 65`)
    // para reducir `undrained_drops` de compute/GDS sin frenar la carga inicial VFS/APR ni superar 48 ms.
    let draw_pct = pending_draws.saturating_mul(100) / (draw_pool_len as u64);
    let disp_pct = if pending_draws >= 128 && disp_pool_len > 0 {
        let raw = pending_disps.saturating_mul(100) / (disp_pool_len as u64);
        if raw >= 65 { raw } else { 0 }
    } else {
        0
    };
    let eff_pct = draw_pct.max(disp_pct);
    if eff_pct >= 90 {
        48_000
    } else if eff_pct >= 75 {
        36_000
    } else if eff_pct >= 50 {
        24_000
    } else {
        MIN_FLIP_INTERVAL_US
    }
}

pub(crate) fn maybe_schedule_vsync_pacing(state: &mut HleRuntimeState, elapsed_us: u64) {
    if !state.interactive_vsync_pacing {
        return;
    }
    if state.videodec2.shared.is_actively_decoding(elapsed_us) {
        state.video_out.last_paced_flip_us = elapsed_us;
        return;
    }
    let pm4 = &state.agc.pm4;
    let consumer_active = pm4.last_drained_draw_seq > 0 || pm4.last_drained_dispatch_seq > 0;
    let pending_draws = pm4.draw_count.saturating_sub(pm4.last_drained_draw_seq);
    let pending_disps = pm4.dispatch_count.saturating_sub(pm4.last_drained_dispatch_seq);
    let min_interval_us = compute_vsync_pacing_interval_us(
        pending_draws,
        crate::pm4::PM4_SNAPSHOT_POOL_LEN,
        pending_disps,
        crate::pm4::PM4_DISPATCH_SNAPSHOT_POOL_LEN,
        consumer_active,
    );
    let prev = state.video_out.last_paced_flip_us;
    if prev > 0 {
        let delta = elapsed_us.saturating_sub(prev);
        if delta < min_interval_us {
            let rem_us = min_interval_us - delta;
            state.video_out.last_paced_flip_us = elapsed_us.saturating_add(rem_us);
            state.pending_blocking_op = Some(crate::sync::PendingBlockingOp::Sleep {
                engine: std::sync::Arc::clone(&state.sync),
                duration: std::time::Duration::from_micros(rem_us),
            });
            return;
        }
    }
    state.video_out.last_paced_flip_us = elapsed_us;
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
    maybe_schedule_vsync_pacing(state, elapsed);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inspects_valid_framebuffer_and_downsamples_safely() {
        let mut vo = VideoOutState::default();
        let sync = SyncEngine::new();
        let mut port = VideoOutPort::new(1, 0x1000_0001, 0);
        let mut fb = vec![0u8; 64 * 64 * 4];
        // Pintamos un patron RGBA no nulo en el framebuffer invitado.
        for px in fb.chunks_exact_mut(4) {
            px[0] = 0x20;
            px[1] = 0x60;
            px[2] = 0xA0;
            px[3] = 0xFF;
        }
        let fb_addr = fb.as_ptr() as usize as u64;
        port.buffer_sets.insert(
            0,
            VideoOutBufferSet {
                set_index: 0,
                start_index: 0,
                buffer_addrs: vec![fb_addr],
                attr: VideoOutBufferAttr {
                    pixel_format: 0x8000_0000,
                    tiling_mode: 0,
                    width: 64,
                    height: 64,
                    pitch_in_pixels: 64,
                },
            },
        );
        vo.ports.insert(1, port);

        vo.record_flip(1, 0, 77, 1000, &sync);
        assert_eq!(vo.submits_flip_total, 1);
        assert_eq!(vo.flips_with_nonzero_pixels, 1);
        assert!(vo.last_flip_snapshot.readable);
        assert!(vo.last_flip_snapshot.has_nonzero_pixels);
        assert_eq!(vo.last_flip_snapshot.first_nonzero_pixel, 0xFF_A0_60_20);

        let mut out = vec![0u8; 16 * 16 * 4];
        assert!(vo.copy_last_frame_to_rgba8(&mut out, 16, 16));
        assert_eq!(&out[0..4], &[0x20, 0x60, 0xA0, 0xFF]);
    }

    #[test]
    fn invalid_framebuffer_pointer_never_panics() {
        let snap = inspect_guest_framebuffer(
            1,
            1,
            0,
            0,
            0x100,
            VideoOutBufferAttr {
                pixel_format: 0,
                tiling_mode: 0,
                width: 3840,
                height: 2160,
                pitch_in_pixels: 3840,
            },
        );
        assert!(!snap.readable);
        assert!(!snap.has_nonzero_pixels);
    }

    #[test]
    fn vsync_pacing_scales_cooperatively_with_pm4_backlog() {
        assert_eq!(compute_vsync_pacing_interval_us(3800, 4096, 0, 16384, false), 16_000);
        // Carga inicial sin backlog de draws: no frena VFS/APR aunque haya rafaga compute.
        assert_eq!(compute_vsync_pacing_interval_us(32, 4096, 15000, 16384, true), 16_000);
        // Escena 3D activa (`pending_draws >= 128`) con saturacion de dispatches >= 80%.
        assert_eq!(compute_vsync_pacing_interval_us(500, 4096, 13500, 16384, true), 36_000);
        assert_eq!(compute_vsync_pacing_interval_us(1500, 4096, 15000, 16384, true), 48_000);
        assert_eq!(compute_vsync_pacing_interval_us(2100, 4096, 0, 16384, true), 24_000);
        assert_eq!(compute_vsync_pacing_interval_us(3100, 4096, 0, 16384, true), 36_000);
        assert_eq!(compute_vsync_pacing_interval_us(3750, 4096, 0, 16384, true), 48_000);
    }
}
