//! Emulacion HLE de `libSceVideodec2` (decodificador de video H.264/HEVC por hardware de PS5).
//!
//! Ciclo de vida `libSceVideodec2` verificado contra `eboot.bin` de Ghost of Yotei:
//! 1. `sceVideodec2QueryComputeMemoryInfo` (`RnDibcGCPKw`) -> informa requisitos de memoria compute.
//! 2. `sceVideodec2AllocateComputeQueue` (`eD+X2SmxUt4`) -> crea cola de computo asociada al decodificador.
//! 3. `sceVideodec2QueryDecoderMemoryInfo` (`qqMCwlULR+E`) -> informa `cpuMemorySize`, `gpuMemorySize`,
//!    `cpuGpuMemorySize`, `maxFrameBufferSize` (divisor para el pool de framebuffers en `MovieDecoder`)
//!    y `frameBufferAlignment` (potencia de 2).
//! 4. `sceVideodec2CreateDecoder` (`CNNRoRYd8XI`) -> instancia el decodificador (respaldado por el
//!    decodificador nativo Windows Media Foundation MFT cuando hay hooks del host registrados).
//! 5. `sceVideodec2Reset` (`wJXikG6QFN8`) -> reinicia el estado interno antes de decodificar un stream.
//! 6. `sceVideodec2Decode` (`852F5+q6+iM`) -> recibe Access Units Annex-B H.264/HEVC, decodifica a
//!    NV12 (plano Y `W*H` + plano UV intercalado `W*(H/2)`), escribe el cuadro validado en memoria
//!    invitada, actualiza `SceVideodec2OutputInfo` (`+0x08 isValid`, `+0x10 width`, `+0x18 height`)
//!    y publica un snapshot RGBA8 (BT.709) para presentacion directa `[VIDEO]` en Vulkan 1.3.
//! 7. `sceVideodec2Flush` (`l1hXwscLuCY`) -> drena cuadros restantes al final del bitstream.
//! 8. `sceVideodec2DeleteDecoder` (`jwImxXRGSKA`) / `sceVideodec2ReleaseComputeQueue` (`UvtA3FAiF4Y`).
//!
//! Seguridad concurrente (`BLK-015`):
//! `sceVideodec2Decode` y `sceVideodec2Flush` nunca ejecutan la decodificacion MFT reteniendo
//! `Mutex<HleDispatcher>`. Preparan un trabajo `Videodec2DecodeJob` y lo despachan como
//! `PendingBlockingOp::Videodec2Decode` tras liberar el lock global del despachador.

use std::collections::BTreeMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use crate::dispatcher::{HleDispatcher, HleRuntimeState, HleStubEntry};
use crate::guest_heap::{ensure_guest_range_readable, ensure_guest_range_writable};
use crate::sync::PendingBlockingOp;

/// Codigo de exito SCE.
const SCE_OK: u64 = 0;
/// `SCE_VIDEODEC2_ERROR_INVALID_POINTER`.
const SCE_VIDEODEC2_ERROR_INVALID_POINTER: u64 = 0x8062_0801;
/// `SCE_VIDEODEC2_ERROR_INVALID_HANDLE`.
const SCE_VIDEODEC2_ERROR_INVALID_HANDLE: u64 = 0x8062_0804;

/// Tipo de codec H.264/AVC (`SCE_VIDEODEC2_TYPE_AVC`).
pub const VIDEODEC2_CODEC_AVC: u32 = 0;
/// Tipo de codec H.265/HEVC (`SCE_VIDEODEC2_TYPE_HEVC`).
pub const VIDEODEC2_CODEC_HEVC: u32 = 1;

/// Resolucion de respaldo cuando el invitado no especifica dimensiones en la configuracion.
const DEFAULT_VIDEO_WIDTH: u32 = 1920;
const DEFAULT_VIDEO_HEIGHT: u32 = 1080;

/// Callbacks FFI del host C++ para decodificacion nativa H.264/HEVC mediante
/// Windows Media Foundation MFT (`mfplat.dll` cargado dinamicamente).
#[derive(Clone, Copy, Default)]
pub struct Videodec2HostHooks {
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

// Safety: los punteros de funcion y `user_ctx` son thread-safe en el host C++ y viven
// al menos tanto como el `YoteiRuntime` que los registra.
unsafe impl Send for Videodec2HostHooks {}
unsafe impl Sync for Videodec2HostHooks {}

impl std::fmt::Debug for Videodec2HostHooks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Videodec2HostHooks")
            .field("has_create", &self.create_fn.is_some())
            .field("has_decode", &self.decode_fn.is_some())
            .finish()
    }
}

/// Metadatos extraidos de un Access Unit Annex-B (H.264 o HEVC).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AnnexBInfo {
    pub nal_count: u32,
    pub has_sps: bool,
    pub has_pps: bool,
    pub has_idr: bool,
    pub has_slice: bool,
    pub detected_width: u32,
    pub detected_height: u32,
}

/// Snapshot thread-safe del ultimo cuadro decodificado listo para presentacion `[VIDEO]`.
#[derive(Debug, Clone, Default)]
pub struct DecodedVideoFrame {
    pub frame_seq: u64,
    pub width: u32,
    pub height: u32,
    pub codec_type: u32,
    pub pts: u64,
    pub checksum_fnv64: u64,
    pub rgba8: Vec<u8>,
}

/// Resumen plano de telemetria `libSceVideodec2` para FFI y consola.
#[derive(Debug, Clone, Copy, Default)]
pub struct Videodec2Telemetry {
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

/// Instancia individual de decodificador `SceVideodec2Decoder`, protegida por su propio
/// `Mutex` para que el hilo `MovieDecoder` decodifique sin bloquear `HleDispatcher`.
struct DecoderInstance {
    codec_type: u32,
    width: u32,
    height: u32,
    max_fb_size: usize,
    host_handle: *mut c_void,
    hooks: Videodec2HostHooks,
    /// Acumulador de SPS/PPS cuando el invitado envia cabeceras en un AU previo al IDR.
    pending_param_sets: Vec<u8>,
    /// Buffer scratch reutilizable de salida NV12 para evitar realocaciones por cuadro.
    nv12_scratch: Vec<u8>,
    frames_emitted: u64,
}

// Safety: el acceso a `host_handle` esta serializado exclusivamente bajo el `Mutex<DecoderInstance>`.
unsafe impl Send for DecoderInstance {}

impl std::fmt::Debug for DecoderInstance {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DecoderInstance")
            .field("codec_type", &self.codec_type)
            .field("width", &self.width)
            .field("height", &self.height)
            .field("has_host_handle", &(!self.host_handle.is_null()))
            .field("frames_emitted", &self.frames_emitted)
            .finish()
    }
}

impl Drop for DecoderInstance {
    fn drop(&mut self) {
        if !self.host_handle.is_null() {
            if let Some(destroy_fn) = self.hooks.destroy_fn {
                unsafe {
                    destroy_fn(self.host_handle, self.hooks.user_ctx);
                }
            }
            self.host_handle = std::ptr::null_mut();
        }
    }
}

/// Estado compartido thread-safe de `libSceVideodec2` (accesible desde `PendingBlockingOp`
/// y desde el hilo principal de render Vulkan sin tomar `Mutex<HleDispatcher>`).
#[derive(Debug)]
pub struct Videodec2Shared {
    hooks: Mutex<Videodec2HostHooks>,
    decoders: Mutex<BTreeMap<u64, Arc<Mutex<DecoderInstance>>>>,
    last_frame: Mutex<DecodedVideoFrame>,
    pub compute_queues_created: AtomicU64,
    pub decoders_created: AtomicU64,
    pub decode_calls: AtomicU64,
    pub flush_calls: AtomicU64,
    pub reset_calls: AtomicU64,
    pub frames_decoded: AtomicU64,
    pub annex_b_aus_parsed: AtomicU64,
    pub host_mft_active: AtomicBool,
    pub last_width: AtomicU32,
    pub last_height: AtomicU32,
    pub last_codec_type: AtomicU32,
    pub last_frame_seq: AtomicU64,
    pub last_frame_checksum: AtomicU64,
    /// Fase 26: marca temporal (us desde inicio) de la ultima llamada `sceVideodec2Decode`.
    pub last_decode_elapsed_us: AtomicU64,
}

impl Default for Videodec2Shared {
    fn default() -> Self {
        Self {
            hooks: Mutex::new(Videodec2HostHooks::default()),
            decoders: Mutex::new(BTreeMap::new()),
            last_frame: Mutex::new(DecodedVideoFrame::default()),
            compute_queues_created: AtomicU64::new(0),
            decoders_created: AtomicU64::new(0),
            decode_calls: AtomicU64::new(0),
            flush_calls: AtomicU64::new(0),
            reset_calls: AtomicU64::new(0),
            frames_decoded: AtomicU64::new(0),
            annex_b_aus_parsed: AtomicU64::new(0),
            host_mft_active: AtomicBool::new(false),
            last_width: AtomicU32::new(0),
            last_height: AtomicU32::new(0),
            last_codec_type: AtomicU32::new(VIDEODEC2_CODEC_AVC),
            last_frame_seq: AtomicU64::new(0),
            last_frame_checksum: AtomicU64::new(0),
            last_decode_elapsed_us: AtomicU64::new(0),
        }
    }
}

impl Videodec2Shared {
    pub fn set_host_hooks(&self, hooks: Videodec2HostHooks) {
        let mut g = self.hooks.lock().unwrap_or_else(|e| e.into_inner());
        *g = hooks;
    }

    /// Libera las instancias activas de decodificador host (invoca `Drop` -> `destroy_fn`)
    /// preservando los contadores y el ultimo snapshot RGBA8 para el reporte y el modo pausa.
    pub fn release_all_decoders(&self) {
        let mut map = self.decoders.lock().unwrap_or_else(|e| e.into_inner());
        map.clear();
    }

    pub fn host_hooks(&self) -> Videodec2HostHooks {
        *self.hooks.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Fase 26: indica si `Videodec2` decodifico un frame recientemente (`< 500 ms`) para no
    /// aplicar el limitador VSync de menu durante la intro cinematica.
    #[inline]
    pub fn is_actively_decoding(&self, now_elapsed_us: u64) -> bool {
        if self.decode_calls.load(Ordering::Relaxed) == 0 {
            return false;
        }
        let last_us = self.last_decode_elapsed_us.load(Ordering::Relaxed);
        last_us > 0 && now_elapsed_us.saturating_sub(last_us) < 500_000
    }

    /// Devuelve telemetria consolidada sin bloquear decodificaciones en curso.
    pub fn telemetry(&self) -> Videodec2Telemetry {
        let active = self
            .decoders
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .len() as u32;
        Videodec2Telemetry {
            compute_queues_created: self.compute_queues_created.load(Ordering::Relaxed),
            decoders_created: self.decoders_created.load(Ordering::Relaxed),
            decoders_active: active,
            decode_calls: self.decode_calls.load(Ordering::Relaxed),
            flush_calls: self.flush_calls.load(Ordering::Relaxed),
            reset_calls: self.reset_calls.load(Ordering::Relaxed),
            frames_decoded: self.frames_decoded.load(Ordering::Relaxed),
            annex_b_aus_parsed: self.annex_b_aus_parsed.load(Ordering::Relaxed),
            host_mft_active: self.host_mft_active.load(Ordering::Relaxed),
            last_width: self.last_width.load(Ordering::Relaxed),
            last_height: self.last_height.load(Ordering::Relaxed),
            last_codec_type: self.last_codec_type.load(Ordering::Relaxed),
            last_frame_seq: self.last_frame_seq.load(Ordering::Relaxed),
            last_frame_checksum: self.last_frame_checksum.load(Ordering::Relaxed),
        }
    }

    /// Copia el ultimo cuadro decodificado RGBA8 a un buffer del host (reescalando por
    /// vecino mas cercano solo si `dst_w/dst_h` difieren; si coinciden hace `copy_from_slice`).
    pub fn copy_last_frame_rgba8(
        &self,
        dst_rgba: &mut [u8],
        dst_w: u32,
        dst_h: u32,
    ) -> Option<(u64, u32, u32)> {
        let expected = (dst_w as usize).checked_mul(dst_h as usize)?.checked_mul(4)?;
        if dst_rgba.len() < expected || dst_w == 0 || dst_h == 0 {
            return None;
        }
        let guard = self.last_frame.lock().unwrap_or_else(|e| e.into_inner());
        if guard.frame_seq == 0 || guard.width == 0 || guard.height == 0 || guard.rgba8.is_empty() {
            return None;
        }
        let src_w = guard.width as usize;
        let src_h = guard.height as usize;
        if guard.rgba8.len() < src_w * src_h * 4 {
            return None;
        }
        if guard.width == dst_w && guard.height == dst_h {
            dst_rgba[..expected].copy_from_slice(&guard.rgba8[..expected]);
        } else {
            let dw = dst_w as usize;
            let dh = dst_h as usize;
            for y in 0..dh {
                let sy = (y * src_h) / dh;
                for x in 0..dw {
                    let sx = (x * src_w) / dw;
                    let si = (sy * src_w + sx) * 4;
                    let di = (y * dw + x) * 4;
                    dst_rgba[di..di + 4].copy_from_slice(&guard.rgba8[si..si + 4]);
                }
            }
        }
        Some((guard.frame_seq, guard.width, guard.height))
    }

    /// Publica un nuevo cuadro decodificado RGBA8 y actualiza los contadores atomicos.
    fn publish_rgba_frame(&self, width: u32, height: u32, codec_type: u32, pts: u64, rgba8: Vec<u8>) {
        let checksum = fnv1a64_sampled(&rgba8);
        let seq = self.frames_decoded.fetch_add(1, Ordering::AcqRel) + 1;
        self.last_width.store(width, Ordering::Release);
        self.last_height.store(height, Ordering::Release);
        self.last_codec_type.store(codec_type, Ordering::Release);
        self.last_frame_checksum.store(checksum, Ordering::Release);
        self.last_frame_seq.store(seq, Ordering::Release);
        let mut g = self.last_frame.lock().unwrap_or_else(|e| e.into_inner());
        g.frame_seq = seq;
        g.width = width;
        g.height = height;
        g.codec_type = codec_type;
        g.pts = pts;
        g.checksum_fnv64 = checksum;
        g.rgba8 = rgba8;
    }

    fn get_decoder(&self, handle: u64) -> Option<Arc<Mutex<DecoderInstance>>> {
        self.decoders
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&handle)
            .cloned()
    }
}

/// Estado `libSceVideodec2` incrustado en `HleRuntimeState`.
#[derive(Debug)]
pub struct Videodec2State {
    pub shared: Arc<Videodec2Shared>,
    next_handle: u64,
    pub compute_queues: BTreeMap<u64, u64>,
    pub last_max_fb_size: usize,
}

impl Default for Videodec2State {
    fn default() -> Self {
        Self {
            shared: Arc::new(Videodec2Shared::default()),
            next_handle: 0x5644_3200_0000_0001, // "VD2\0..."
            compute_queues: BTreeMap::new(),
            last_max_fb_size: compute_nv12_fb_size(DEFAULT_VIDEO_WIDTH, DEFAULT_VIDEO_HEIGHT),
        }
    }
}

impl Videodec2State {
    fn alloc_handle(&mut self) -> u64 {
        let h = self.next_handle;
        self.next_handle = self.next_handle.wrapping_add(1);
        h
    }
}

/// Trabajo diferido de `sceVideodec2Decode` / `sceVideodec2Flush` ejecutado FUERA de
/// `Mutex<HleDispatcher>` para respetar `BLK-015`.
#[derive(Debug)]
pub struct Videodec2DecodeJob {
    pub shared: Arc<Videodec2Shared>,
    pub decoder_handle: u64,
    pub is_flush: bool,
    pub au_bytes: Vec<u8>,
    pub pts: u64,
    pub dts: u64,
    pub user_data: u64,
    pub fb_addr: u64,
    pub fb_size: usize,
    pub output_info_ptr: u64,
    pub output_info_size: usize,
}

impl Videodec2DecodeJob {
    /// Ejecuta la decodificacion del Access Unit (o flush), escribe NV12 validado en memoria
    /// invitada, rellena `SceVideodec2OutputInfo` y publica snapshot RGBA8 BT.709.
    pub fn execute(self) -> u64 {
        let Some(dec_arc) = self.shared.get_decoder(self.decoder_handle) else {
            write_output_info_invalid(self.output_info_ptr, self.output_info_size);
            return SCE_VIDEODEC2_ERROR_INVALID_HANDLE;
        };

        let mut dec = dec_arc.lock().unwrap_or_else(|e| e.into_inner());
        let annex_info = if !self.au_bytes.is_empty() {
            self.shared.annex_b_aus_parsed.fetch_add(1, Ordering::Relaxed);
            let info = parse_annex_b_info(&self.au_bytes, dec.codec_type);
            if info.detected_width >= 16 && info.detected_height >= 16 {
                dec.width = info.detected_width;
                dec.height = info.detected_height;
            }
            info
        } else {
            AnnexBInfo::default()
        };

        // Prepara el buffer de entrada: si un AU previo contenia solo SPS/PPS sin slice,
        // lo anteponemos al primer slice para que el MFT tenga la configuracion completa.
        let mut combined_au: Vec<u8> = Vec::new();
        let au_slice: &[u8] = if !self.is_flush && !self.au_bytes.is_empty() {
            if (annex_info.has_sps || annex_info.has_pps) && !annex_info.has_slice && !annex_info.has_idr {
                dec.pending_param_sets.clear();
                dec.pending_param_sets.extend_from_slice(&self.au_bytes);
                &self.au_bytes
            } else if !dec.pending_param_sets.is_empty() {
                combined_au.reserve(dec.pending_param_sets.len() + self.au_bytes.len());
                combined_au.extend_from_slice(&dec.pending_param_sets);
                combined_au.extend_from_slice(&self.au_bytes);
                dec.pending_param_sets.clear();
                &combined_au
            } else {
                &self.au_bytes
            }
        } else {
            &[]
        };

        let mut out_w: u32 = dec.width.max(16);
        let mut out_h: u32 = dec.height.max(16);
        let mut out_stride: u32 = out_w;
        let mut written_bytes: usize = 0;
        let mut produced_frame = false;

        // 1) Ruta principal: decodificador nativo Windows Media Foundation MFT.
        if !dec.host_handle.is_null() {
            if let Some(decode_fn) = dec.hooks.decode_fn {
                let min_cap = compute_nv12_fb_size(out_w.max(DEFAULT_VIDEO_WIDTH), out_h.max(DEFAULT_VIDEO_HEIGHT))
                    .max(dec.max_fb_size);
                if dec.nv12_scratch.len() < min_cap {
                    dec.nv12_scratch.resize(min_cap, 0);
                }
                let au_ptr = if self.is_flush || au_slice.is_empty() {
                    std::ptr::null()
                } else {
                    au_slice.as_ptr()
                };
                let au_len = if self.is_flush { 0 } else { au_slice.len() };
                let cap = dec.nv12_scratch.len();
                let rc = unsafe {
                    decode_fn(
                        dec.host_handle,
                        au_ptr,
                        au_len,
                        self.pts,
                        dec.nv12_scratch.as_mut_ptr(),
                        cap,
                        &mut out_w,
                        &mut out_h,
                        &mut out_stride,
                        &mut written_bytes,
                        dec.hooks.user_ctx,
                    )
                };
                if rc == 1 && out_w >= 16 && out_h >= 16 && written_bytes >= nv12_min_bytes(out_w, out_h, out_stride) {
                    produced_frame = true;
                    dec.width = out_w;
                    dec.height = out_h;
                }
            }
        } else if !self.is_flush && (annex_info.has_idr || annex_info.has_slice) {
            // 2) Respaldo determinista sin MFT (entornos de prueba unitaria sin GPU/MFT):
            //    genera un cuadro NV12 valido no nulo derivado del bitstream para validar
            //    todo el ciclo NV12 -> invitado -> BT.709 RGBA8 sin provocar fallos.
            out_w = dec.width.max(16) & !1;
            out_h = dec.height.max(16) & !1;
            out_stride = out_w;
            let needed = nv12_min_bytes(out_w, out_h, out_stride);
            if dec.nv12_scratch.len() < needed {
                dec.nv12_scratch.resize(needed, 0);
            }
            let y_len = (out_stride as usize) * (out_h as usize);
            let luma = 32u8.wrapping_add((dec.frames_emitted as u8).wrapping_mul(7));
            dec.nv12_scratch[..y_len].fill(luma);
            dec.nv12_scratch[y_len..needed].fill(128);
            written_bytes = needed;
            produced_frame = true;
        }

        if produced_frame {
            dec.frames_emitted = dec.frames_emitted.saturating_add(1);
            let y_bytes = (out_stride as usize) * (out_h as usize);
            let uv_bytes = (out_stride as usize) * ((out_h as usize) / 2);
            let total_nv12 = y_bytes + uv_bytes;
            let copy_len = total_nv12.min(written_bytes).min(dec.nv12_scratch.len());

            // Escribe los planos NV12 (Y seguido de UV intercalado) al framebuffer del invitado
            // validando previamente que el rango destino es escribible.
            if self.fb_addr != 0 && self.fb_size > 0 && copy_len > 0 {
                let to_write = copy_len.min(self.fb_size);
                if ensure_guest_range_writable(self.fb_addr, to_write) {
                    unsafe {
                        std::ptr::copy_nonoverlapping(
                            dec.nv12_scratch.as_ptr(),
                            self.fb_addr as usize as *mut u8,
                            to_write,
                        );
                    }
                }
            }

            // Convierte NV12 -> RGBA8 (matriz BT.709 rango limitado) y actualiza snapshot `[VIDEO]`.
            let mut rgba = vec![0u8; (out_w as usize) * (out_h as usize) * 4];
            nv12_bt709_to_rgba8(
                &dec.nv12_scratch[..copy_len],
                out_w,
                out_h,
                out_stride,
                &mut rgba,
            );
            let codec = dec.codec_type;
            drop(dec);
            self.shared
                .publish_rgba_frame(out_w, out_h, codec, self.pts, rgba);

            // Compas del ring buffer de `MovieDecoder` con PTS/DTS y flips:
            // El motor de reproduccion acopla los cuadros NV12 del ring buffer al reloj maestro
            // de `NCA::PumpThread` (granos de 48 kHz / 256 muestras en `libSceAudioOut2`) y a
            // los flips de `libSceVideoOut`. Devolver exactamente los `pts`/`dts`/`user_data`
            // recibidos en `SceVideodec2OutputInfo` (con `isValid=1`) permite que `MovieDecoder`
            // libere el slot consumido del ring buffer y avance al siguiente Access Unit sin
            // atascarse en el tope inicial de 10 cuadros pre-buffereados.
            write_output_info_valid(
                self.output_info_ptr,
                self.output_info_size,
                out_w,
                out_h,
                out_stride,
                self.pts,
                self.dts,
                self.user_data,
            );
        } else {
            drop(dec);
            write_output_info_invalid(self.output_info_ptr, self.output_info_size);
        }

        SCE_OK
    }
}

/// Calcula el tamano alineado a 64 KiB necesario para almacenar un cuadro NV12 (`W * H * 3 / 2`).
#[inline]
pub fn compute_nv12_fb_size(width: u32, height: u32) -> usize {
    let w = (width.max(16) as usize + 15) & !15;
    let h = (height.max(16) as usize + 15) & !15;
    let raw = (w * h * 3) / 2;
    (raw + 0xFFFF) & !0xFFFF
}

#[inline]
fn nv12_min_bytes(width: u32, height: u32, stride: u32) -> usize {
    let s = stride.max(width) as usize;
    let h = height as usize;
    s * h + s * (h / 2)
}

/// Convierte una imagen NV12 (plano Y de `stride * height` seguido del plano UV intercalado
/// de `stride * (height / 2)`) a RGBA8888 usando la matriz ITU-R BT.709 rango limitado
/// (estandar de video HD / PS5).
pub fn nv12_bt709_to_rgba8(
    nv12: &[u8],
    width: u32,
    height: u32,
    stride: u32,
    out_rgba: &mut [u8],
) {
    let w = width as usize;
    let h = height as usize;
    let s = stride.max(width) as usize;
    let y_plane_size = s.saturating_mul(h);
    let uv_plane_size = s.saturating_mul(h / 2);
    if w == 0
        || h == 0
        || nv12.len() < y_plane_size.saturating_add(uv_plane_size)
        || out_rgba.len() < w.saturating_mul(h).saturating_mul(4)
    {
        return;
    }

    let y_plane = &nv12[..y_plane_size];
    let uv_plane = &nv12[y_plane_size..y_plane_size + uv_plane_size];

    for row in 0..h {
        let y_row = &y_plane[row * s..row * s + w];
        let uv_row_idx = (row >> 1).min((h / 2).saturating_sub(1));
        let uv_row = &uv_plane[uv_row_idx * s..uv_row_idx * s + s];
        let dst_row = &mut out_rgba[row * w * 4..(row + 1) * w * 4];

        for col in 0..w {
            let y_val = i32::from(y_row[col]);
            let uv_base = (col & !1).min(s.saturating_sub(2));
            let u_val = i32::from(uv_row[uv_base]);
            let v_val = i32::from(uv_row[uv_base + 1]);

            // BT.709 studio swing (Y in [16..235], U/V in [16..240]):
            //   R = 1.16438*(Y-16) + 1.79274*(V-128)
            //   G = 1.16438*(Y-16) - 0.21325*(U-128) - 0.53291*(V-128)
            //   B = 1.16438*(Y-16) + 2.11240*(U-128)
            let c = (y_val - 16).max(0);
            let d = u_val - 128;
            let e = v_val - 128;

            let r = ((298 * c + 459 * e + 128) >> 8).clamp(0, 255) as u8;
            let g = ((298 * c - 55 * d - 136 * e + 128) >> 8).clamp(0, 255) as u8;
            let b = ((298 * c + 541 * d + 128) >> 8).clamp(0, 255) as u8;

            let di = col * 4;
            dst_row[di] = r;
            dst_row[di + 1] = g;
            dst_row[di + 2] = b;
            dst_row[di + 3] = 255;
        }
    }
}

/// FNV-1a 64-bit muestreado sobre el cuadro RGBA8 para diagnostico forense rapido.
fn fnv1a64_sampled(data: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let step = (data.len() / 4096).max(1);
    let mut i = 0usize;
    while i < data.len() {
        hash ^= u64::from(data[i]);
        hash = hash.wrapping_mul(0x0000_0100_0000_01B3);
        i += step;
    }
    hash
}

/// Escanea start codes Annex-B (`00 00 01` / `00 00 00 01`) de H.264/HEVC para identificar
/// SPS/PPS/IDR/slices y extraer resolucion del SPS H.264 cuando esta presente.
pub fn parse_annex_b_info(data: &[u8], codec_type: u32) -> AnnexBInfo {
    let mut info = AnnexBInfo::default();
    let len = data.len();
    let mut i = 0usize;

    while i + 3 < len {
        let sc_len = if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
            3
        } else if i + 4 < len
            && data[i] == 0
            && data[i + 1] == 0
            && data[i + 2] == 0
            && data[i + 3] == 1
        {
            4
        } else {
            i += 1;
            continue;
        };

        let nal_start = i + sc_len;
        if nal_start >= len {
            break;
        }
        // Busca el inicio del siguiente start code para delimitar esta unidad NAL.
        let mut next = nal_start + 1;
        while next + 2 < len {
            if data[next] == 0
                && data[next + 1] == 0
                && (data[next + 2] == 1
                    || (next + 3 < len && data[next + 2] == 0 && data[next + 3] == 1))
            {
                break;
            }
            next += 1;
        }
        let nal_end = if next + 2 < len { next } else { len };
        let nal = &data[nal_start..nal_end];
        if !nal.is_empty() {
            info.nal_count = info.nal_count.saturating_add(1);
            if codec_type == VIDEODEC2_CODEC_HEVC {
                let nal_type = (nal[0] >> 1) & 0x3F;
                match nal_type {
                    33 => info.has_sps = true,
                    34 => info.has_pps = true,
                    19 | 20 => info.has_idr = true,
                    0..=9 | 16..=21 => info.has_slice = true,
                    _ => {}
                }
            } else {
                let nal_type = nal[0] & 0x1F;
                match nal_type {
                    7 => {
                        info.has_sps = true;
                        if let Some((w, h)) = parse_h264_sps_dimensions(&nal[1..]) {
                            info.detected_width = w;
                            info.detected_height = h;
                        }
                    }
                    8 => info.has_pps = true,
                    5 => {
                        info.has_idr = true;
                        info.has_slice = true;
                    }
                    1 => info.has_slice = true,
                    _ => {}
                }
            }
        }
        i = nal_end;
    }

    info
}

/// Lector de bits RBSP (eliminando emulation prevention bytes `00 00 03`) para SPS H.264.
struct RbspBitReader {
    bytes: Vec<u8>,
    bit_pos: usize,
}

impl RbspBitReader {
    fn from_nal_payload(payload: &[u8]) -> Self {
        let mut rbsp = Vec::with_capacity(payload.len().min(256));
        let mut i = 0usize;
        let limit = payload.len().min(256);
        while i < limit {
            if i + 2 < limit && payload[i] == 0 && payload[i + 1] == 0 && payload[i + 2] == 3 {
                rbsp.push(0);
                rbsp.push(0);
                i += 3;
            } else {
                rbsp.push(payload[i]);
                i += 1;
            }
        }
        Self {
            bytes: rbsp,
            bit_pos: 0,
        }
    }

    fn read_bit(&mut self) -> Option<u32> {
        let byte_idx = self.bit_pos >> 3;
        if byte_idx >= self.bytes.len() {
            return None;
        }
        let shift = 7 - (self.bit_pos & 7);
        self.bit_pos += 1;
        Some(u32::from((self.bytes[byte_idx] >> shift) & 1))
    }

    fn read_bits(&mut self, n: usize) -> Option<u32> {
        let mut val = 0u32;
        for _ in 0..n {
            val = (val << 1) | self.read_bit()?;
        }
        Some(val)
    }

    fn read_ue(&mut self) -> Option<u32> {
        let mut zeros = 0usize;
        while self.read_bit()? == 0 {
            zeros += 1;
            if zeros > 31 {
                return None;
            }
        }
        let suffix = if zeros == 0 { 0 } else { self.read_bits(zeros)? };
        Some(((1u32 << zeros) - 1).checked_add(suffix)?)
    }

    fn read_se(&mut self) -> Option<i32> {
        let code = self.read_ue()?;
        let signed = if (code & 1) == 1 {
            ((code + 1) / 2) as i32
        } else {
            -((code / 2) as i32)
        };
        Some(signed)
    }
}

/// Extrae `(width, height)` visibles de un SPS H.264 (High/Main/Baseline Profile).
fn parse_h264_sps_dimensions(sps_payload: &[u8]) -> Option<(u32, u32)> {
    let mut br = RbspBitReader::from_nal_payload(sps_payload);
    let profile_idc = br.read_bits(8)?;
    let _constraint_flags = br.read_bits(8)?;
    let _level_idc = br.read_bits(8)?;
    let _sps_id = br.read_ue()?;

    let mut chroma_format_idc = 1u32;
    if matches!(
        profile_idc,
        100 | 110 | 122 | 244 | 44 | 83 | 86 | 118 | 128 | 138 | 139 | 134
    ) {
        chroma_format_idc = br.read_ue()?;
        if chroma_format_idc == 3 {
            let _separate_colour_plane = br.read_bit()?;
        }
        let _bit_depth_luma_minus8 = br.read_ue()?;
        let _bit_depth_chroma_minus8 = br.read_ue()?;
        let _qpprime_y_zero_transform_bypass = br.read_bit()?;
        let seq_scaling_matrix_present = br.read_bit()?;
        if seq_scaling_matrix_present != 0 {
            let count = if chroma_format_idc != 3 { 8 } else { 12 };
            for i in 0..count {
                if br.read_bit()? != 0 {
                    let size = if i < 6 { 16 } else { 64 };
                    let mut last_scale = 8i32;
                    let mut next_scale = 8i32;
                    for _ in 0..size {
                        if next_scale != 0 {
                            let delta = br.read_se()?;
                            next_scale = (last_scale + delta + 256) % 256;
                        }
                        last_scale = if next_scale == 0 { last_scale } else { next_scale };
                    }
                }
            }
        }
    }

    let _log2_max_frame_num_minus4 = br.read_ue()?;
    let pic_order_cnt_type = br.read_ue()?;
    if pic_order_cnt_type == 0 {
        let _log2_max_poc_lsb_minus4 = br.read_ue()?;
    } else if pic_order_cnt_type == 1 {
        let _delta_pic_order_always_zero = br.read_bit()?;
        let _offset_for_non_ref_pic = br.read_se()?;
        let _offset_for_top_to_bottom_field = br.read_se()?;
        let num_ref_frames_in_poc = br.read_ue()?;
        for _ in 0..num_ref_frames_in_poc.min(256) {
            let _ = br.read_se()?;
        }
    }
    let _max_num_ref_frames = br.read_ue()?;
    let _gaps_in_frame_num_allowed = br.read_bit()?;
    let pic_width_in_mbs_minus1 = br.read_ue()?;
    let pic_height_in_map_units_minus1 = br.read_ue()?;
    let frame_mbs_only_flag = br.read_bit()?;
    if frame_mbs_only_flag == 0 {
        let _mb_adaptive_frame_field = br.read_bit()?;
    }
    let _direct_8x8_inference = br.read_bit()?;
    let frame_cropping_flag = br.read_bit()?;
    let (crop_l, crop_r, crop_t, crop_b) = if frame_cropping_flag != 0 {
        (br.read_ue()?, br.read_ue()?, br.read_ue()?, br.read_ue()?)
    } else {
        (0, 0, 0, 0)
    };

    let raw_w = (pic_width_in_mbs_minus1 + 1).checked_mul(16)?;
    let raw_h = (2 - frame_mbs_only_flag)
        .checked_mul(pic_height_in_map_units_minus1 + 1)?
        .checked_mul(16)?;

    let (crop_unit_x, crop_unit_y) = match chroma_format_idc {
        0 => (1u32, 2 - frame_mbs_only_flag),
        1 => (2u32, 2 * (2 - frame_mbs_only_flag)),
        2 => (2u32, 2 - frame_mbs_only_flag),
        _ => (1u32, 2 - frame_mbs_only_flag),
    };

    let width = raw_w.saturating_sub((crop_l + crop_r).saturating_mul(crop_unit_x));
    let height = raw_h.saturating_sub((crop_t + crop_b).saturating_mul(crop_unit_y));
    if (16..=8192).contains(&width) && (16..=8192).contains(&height) {
        Some((width, height))
    } else {
        None
    }
}

fn read_u64_guest(addr: u64) -> Option<u64> {
    if addr < 0x10000 || !ensure_guest_range_readable(addr, 8) {
        return None;
    }
    Some(unsafe { std::ptr::read_unaligned(addr as usize as *const u64) })
}

fn read_u32_guest(addr: u64) -> Option<u32> {
    if addr < 0x10000 || !ensure_guest_range_readable(addr, 4) {
        return None;
    }
    Some(unsafe { std::ptr::read_unaligned(addr as usize as *const u32) })
}

fn write_output_info_invalid(ptr: u64, size: usize) {
    let write_sz = size.clamp(0x20, 0x68);
    if ptr < 0x10000 || !ensure_guest_range_writable(ptr, write_sz) {
        return;
    }
    unsafe {
        let base = ptr as usize as *mut u8;
        // Conserva `thisSize` en +0x00 y limpia el resto (`isValid = 0`).
        std::ptr::write_bytes(base.add(8), 0, write_sz - 8);
    }
}

#[allow(clippy::too_many_arguments)]
fn write_output_info_valid(
    ptr: u64,
    size: usize,
    width: u32,
    height: u32,
    stride: u32,
    pts: u64,
    dts: u64,
    user_data: u64,
) {
    let write_sz = size.clamp(0x20, 0x68);
    if ptr < 0x10000 || !ensure_guest_range_writable(ptr, write_sz) {
        return;
    }
    unsafe {
        let base = ptr as usize as *mut u8;
        std::ptr::write_bytes(base.add(8), 0, write_sz - 8);
        // Layout `SceVideodec2OutputInfo` verificado en `eboot.bin` (`0xeb5b50` y `0xeb9740`):
        //   +0x08: isValid (`1` = cuadro listo)
        //   +0x09: isErrorFrame (`0`)
        //   +0x10: frameWidth (`u32`, copiado a `frame_slot+0x10`)
        //   +0x14: framePitch (`u32`)
        //   +0x18: frameHeight (`u32`, copiado a `frame_slot+0x14`)
        std::ptr::write_unaligned(base.add(0x08), 1u8);
        std::ptr::write_unaligned(base.add(0x09), 0u8);
        std::ptr::write_unaligned(base.add(0x10) as *mut u32, width);
        std::ptr::write_unaligned(base.add(0x14) as *mut u32, stride.max(width));
        std::ptr::write_unaligned(base.add(0x18) as *mut u32, height);
        if write_sz >= 0x38 {
            std::ptr::write_unaligned(base.add(0x20) as *mut u64, pts);
            std::ptr::write_unaligned(base.add(0x28) as *mut u64, dts);
            std::ptr::write_unaligned(base.add(0x30) as *mut u64, user_data);
        }
    }
}

/// Extrae `(codec_type, max_width, max_height)` desde `SceVideodec2DecoderConfigInfo`.
/// En PS4/PS5 `libSceVideodec2`: `SCE_VIDEODEC2_TYPE_AVC = 0x00000001` (H.264) y
/// `SCE_VIDEODEC2_TYPE_HEVC = 0x00000002` (o `0x100` en variantes SDK).
fn parse_decoder_config(cfg_ptr: u64) -> (u32, u32, u32) {
    if cfg_ptr < 0x10000 || !ensure_guest_range_readable(cfg_ptr, 0x20) {
        return (VIDEODEC2_CODEC_AVC, DEFAULT_VIDEO_WIDTH, DEFAULT_VIDEO_HEIGHT);
    }
    let codec_raw = read_u32_guest(cfg_ptr + 0x0C).unwrap_or(1);
    let codec_type = if codec_raw == 2 || codec_raw == 0x100 {
        VIDEODEC2_CODEC_HEVC
    } else {
        VIDEODEC2_CODEC_AVC
    };
    let w_raw = read_u32_guest(cfg_ptr + 0x18).unwrap_or(0);
    let h_raw = read_u32_guest(cfg_ptr + 0x1C).unwrap_or(0);
    let width = if (16..=7680).contains(&w_raw) {
        w_raw
    } else {
        DEFAULT_VIDEO_WIDTH
    };
    let height = if (16..=4320).contains(&h_raw) {
        h_raw
    } else {
        DEFAULT_VIDEO_HEIGHT
    };
    (codec_type, width, height)
}

// ---------------------------------------------------------------------------
// 9 handlers HLE de `libSceVideodec2` (todos los NIDs importados por eboot.bin)
// ---------------------------------------------------------------------------

/// `sceVideodec2QueryComputeMemoryInfo` (`RnDibcGCPKw`).
/// Layout `SceVideodec2ComputeMemoryInfo` (`thisSize = 0x18`):
///   +0x00 thisSize, +0x08 cpuGpuMemorySize, +0x10 cpuGpuMemory.
fn hle_videodec2_query_compute_mem_info(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let arg0 = args.first().copied().unwrap_or(0);
    let arg1 = args.get(1).copied().unwrap_or(0);
    // Autodetecta firma de 1 argumento `(memInfo)` vs 2 argumentos `(cfgInfo, memInfo)`.
    let mem_info_ptr = if read_u64_guest(arg0) == Some(0x18) {
        arg0
    } else if read_u64_guest(arg1) == Some(0x18) {
        arg1
    } else if arg0 != 0 {
        arg0
    } else {
        arg1
    };
    if !ensure_guest_range_writable(mem_info_ptr, 0x18) {
        return SCE_VIDEODEC2_ERROR_INVALID_POINTER;
    }
    unsafe {
        let base = mem_info_ptr as usize as *mut u8;
        // 256 KiB para la cola compute (suficiente y moderado para el allocator del juego).
        std::ptr::write_unaligned(base.add(0x08) as *mut u64, 256 * 1024);
    }
    SCE_OK
}

/// `sceVideodec2AllocateComputeQueue` (`eD+X2SmxUt4`).
fn hle_videodec2_allocate_compute_queue(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let arg0 = args.first().copied().unwrap_or(0);
    let arg1 = args.get(1).copied().unwrap_or(0);
    let arg2 = args.get(2).copied().unwrap_or(0);
    // Soporta `(cfg, memInfo, outQueue)` y `(memInfo, outQueue)`.
    let out_queue_ptr = if read_u64_guest(arg1) == Some(0x18) && arg2 != 0 {
        arg2
    } else if arg2 != 0 && ensure_guest_range_writable(arg2, 8) {
        arg2
    } else {
        arg1
    };
    if !ensure_guest_range_writable(out_queue_ptr, 8) {
        return SCE_VIDEODEC2_ERROR_INVALID_POINTER;
    }
    let handle = state.videodec2.alloc_handle();
    state.videodec2.compute_queues.insert(handle, arg0);
    state
        .videodec2
        .shared
        .compute_queues_created
        .fetch_add(1, Ordering::Relaxed);
    unsafe {
        std::ptr::write_unaligned(out_queue_ptr as usize as *mut u64, handle);
    }
    SCE_OK
}

/// `sceVideodec2ReleaseComputeQueue` (`UvtA3FAiF4Y`).
fn hle_videodec2_release_compute_queue(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let handle = args.first().copied().unwrap_or(0);
    state.videodec2.compute_queues.remove(&handle);
    SCE_OK
}

/// `sceVideodec2QueryDecoderMemoryInfo` (`qqMCwlULR+E`).
/// Layout `SceVideodec2DecoderMemoryInfo` (`thisSize = 0x48`):
///   +0x08 cpuMemorySize, +0x18 gpuMemorySize, +0x28 cpuGpuMemorySize,
///   +0x38 maxFrameBufferSize (divisor en `MovieDecoder` @ `0xeb242a`, debe ser > 0),
///   +0x40 frameBufferAlignment (potencia de 2).
fn hle_videodec2_query_decoder_mem_info(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let cfg_ptr = args.first().copied().unwrap_or(0);
    let mem_info_ptr = args.get(1).copied().unwrap_or(0);
    if !ensure_guest_range_writable(mem_info_ptr, 0x48) {
        return SCE_VIDEODEC2_ERROR_INVALID_POINTER;
    }
    let (_codec, max_w, max_h) = parse_decoder_config(cfg_ptr);
    let fb_size = compute_nv12_fb_size(max_w, max_h);
    state.videodec2.last_max_fb_size = fb_size;

    unsafe {
        let base = mem_info_ptr as usize as *mut u8;
        // Tamanos realistas y acotados para que el pool del motor cree >= 4 framebuffers NV12.
        std::ptr::write_unaligned(base.add(0x08) as *mut u64, 1024 * 1024); // cpuMemorySize: 1 MiB
        std::ptr::write_unaligned(base.add(0x18) as *mut u64, 1024 * 1024); // gpuMemorySize: 1 MiB
        std::ptr::write_unaligned(base.add(0x28) as *mut u64, 1024 * 1024); // cpuGpuMemorySize: 1 MiB
        std::ptr::write_unaligned(base.add(0x38) as *mut u64, fb_size as u64); // maxFrameBufferSize
        std::ptr::write_unaligned(base.add(0x40) as *mut u64, 256u64); // frameBufferAlignment
    }
    SCE_OK
}

/// `sceVideodec2CreateDecoder` (`CNNRoRYd8XI`).
/// Firma verificada en `eboot.bin` (`0xeb60c5`):
/// `(const SceVideodec2DecoderConfigInfo *cfg, const SceVideodec2DecoderMemoryInfo *mem, SceVideodec2Decoder *outDecoder)`.
fn hle_videodec2_create_decoder(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let cfg_ptr = args.first().copied().unwrap_or(0);
    let mem_ptr = args.get(1).copied().unwrap_or(0);
    let out_decoder_ptr = args.get(2).copied().unwrap_or(0);
    if !ensure_guest_range_writable(out_decoder_ptr, 8) {
        return SCE_VIDEODEC2_ERROR_INVALID_POINTER;
    }

    let (codec_type, max_w, max_h) = parse_decoder_config(cfg_ptr);
    let max_fb_size = read_u64_guest(mem_ptr.wrapping_add(0x38))
        .filter(|&v| (65536..=(64 * 1024 * 1024)).contains(&v))
        .map(|v| v as usize)
        .unwrap_or_else(|| compute_nv12_fb_size(max_w, max_h));

    let hooks = state.videodec2.shared.host_hooks();
    let host_handle = if let Some(create_fn) = hooks.create_fn {
        let h = unsafe { create_fn(codec_type, max_w, max_h, hooks.user_ctx) };
        if !h.is_null() {
            state
                .videodec2
                .shared
                .host_mft_active
                .store(true, Ordering::Release);
        }
        h
    } else {
        std::ptr::null_mut()
    };

    let handle = state.videodec2.alloc_handle();
    let instance = Arc::new(Mutex::new(DecoderInstance {
        codec_type,
        width: max_w,
        height: max_h,
        max_fb_size,
        host_handle,
        hooks,
        pending_param_sets: Vec::new(),
        nv12_scratch: Vec::new(),
        frames_emitted: 0,
    }));
    state
        .videodec2
        .shared
        .decoders
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(handle, instance);
    state
        .videodec2
        .shared
        .decoders_created
        .fetch_add(1, Ordering::Relaxed);
    state
        .videodec2
        .shared
        .last_codec_type
        .store(codec_type, Ordering::Release);

    unsafe {
        std::ptr::write_unaligned(out_decoder_ptr as usize as *mut u64, handle);
    }
    SCE_OK
}

/// `sceVideodec2DeleteDecoder` (`jwImxXRGSKA`).
fn hle_videodec2_delete_decoder(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let handle = args.first().copied().unwrap_or(0);
    state
        .videodec2
        .shared
        .decoders
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&handle);
    SCE_OK
}

/// `sceVideodec2Reset` (`wJXikG6QFN8`).
fn hle_videodec2_reset(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let handle = args.first().copied().unwrap_or(0);
    state
        .videodec2
        .shared
        .reset_calls
        .fetch_add(1, Ordering::Relaxed);
    if let Some(dec_arc) = state.videodec2.shared.get_decoder(handle) {
        let mut dec = dec_arc.lock().unwrap_or_else(|e| e.into_inner());
        dec.pending_param_sets.clear();
        if !dec.host_handle.is_null() {
            if let Some(reset_fn) = dec.hooks.reset_fn {
                unsafe {
                    reset_fn(dec.host_handle, dec.hooks.user_ctx);
                }
            }
        }
    }
    SCE_OK
}

/// `sceVideodec2Decode` (`852F5+q6+iM`).
/// Firma verificada en `eboot.bin` (`0xeb5b50`):
/// `(decoder, inputData, frameBuffer, outputInfo)`.
///
/// Copia el Access Unit bajo validacion de memoria y encola `PendingBlockingOp::Videodec2Decode`
/// para ejecutar la decodificacion MFT fuera del lock global de `HleDispatcher`.
fn hle_videodec2_decode(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let decoder = args.first().copied().unwrap_or(0);
    let input_ptr = args.get(1).copied().unwrap_or(0);
    let fb_ptr = args.get(2).copied().unwrap_or(0);
    let output_ptr = args.get(3).copied().unwrap_or(0);

    state
        .videodec2
        .shared
        .decode_calls
        .fetch_add(1, Ordering::Relaxed);
    state
        .videodec2
        .shared
        .last_decode_elapsed_us
        .store(state.elapsed_micros().max(1), Ordering::Relaxed);

    if output_ptr < 0x10000 {
        return SCE_VIDEODEC2_ERROR_INVALID_POINTER;
    }

    let output_size = read_u64_guest(output_ptr)
        .map(|v| (v as usize).clamp(0x20, 0x68))
        .unwrap_or(0x48);

    // Lee `SceVideodec2InputData` (`thisSize = 0x30`: +0x08 auData, +0x10 auSize, +0x18 pts, +0x20 dts, +0x28 userData).
    let mut au_bytes = Vec::new();
    let mut pts = 0u64;
    let mut dts = 0u64;
    let mut user_data = 0u64;
    if input_ptr >= 0x10000 && ensure_guest_range_readable(input_ptr, 0x30) {
        let au_addr = read_u64_guest(input_ptr + 0x08).unwrap_or(0);
        let au_size = read_u64_guest(input_ptr + 0x10).unwrap_or(0) as usize;
        pts = read_u64_guest(input_ptr + 0x18).unwrap_or(0);
        dts = read_u64_guest(input_ptr + 0x20).unwrap_or(0);
        user_data = read_u64_guest(input_ptr + 0x28).unwrap_or(0);
        // Acotamos a 16 MiB por Access Unit por seguridad defensiva.
        if au_addr >= 0x10000 && au_size > 0 && au_size <= 16 * 1024 * 1024 {
            if ensure_guest_range_readable(au_addr, au_size) {
                let slice = unsafe { std::slice::from_raw_parts(au_addr as usize as *const u8, au_size) };
                au_bytes.extend_from_slice(slice);
            }
        }
    }

    // Lee `SceVideodec2FrameBuffer` (`thisSize = 0x20`: +0x08 frameBuffer, +0x10 frameBufferSize).
    let (fb_addr, fb_size) = if fb_ptr >= 0x10000 && ensure_guest_range_readable(fb_ptr, 0x18) {
        (
            read_u64_guest(fb_ptr + 0x08).unwrap_or(0),
            read_u64_guest(fb_ptr + 0x10).unwrap_or(0) as usize,
        )
    } else {
        (0, 0)
    };

    state.pending_blocking_op = Some(PendingBlockingOp::Videodec2Decode(Videodec2DecodeJob {
        shared: Arc::clone(&state.videodec2.shared),
        decoder_handle: decoder,
        is_flush: false,
        au_bytes,
        pts,
        dts,
        user_data,
        fb_addr,
        fb_size,
        output_info_ptr: output_ptr,
        output_info_size: output_size,
    }));
    SCE_OK
}

/// `sceVideodec2Flush` (`l1hXwscLuCY`).
/// Firma verificada en `eboot.bin` (`0xeb5dc4`):
/// `(decoder, frameBuffer, outputInfo)`.
fn hle_videodec2_flush(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let decoder = args.first().copied().unwrap_or(0);
    let fb_ptr = args.get(1).copied().unwrap_or(0);
    let output_ptr = args.get(2).copied().unwrap_or(0);

    state
        .videodec2
        .shared
        .flush_calls
        .fetch_add(1, Ordering::Relaxed);

    if output_ptr < 0x10000 {
        return SCE_VIDEODEC2_ERROR_INVALID_POINTER;
    }

    let output_size = read_u64_guest(output_ptr)
        .map(|v| (v as usize).clamp(0x20, 0x68))
        .unwrap_or(0x48);

    let (fb_addr, fb_size) = if fb_ptr >= 0x10000 && ensure_guest_range_readable(fb_ptr, 0x18) {
        (
            read_u64_guest(fb_ptr + 0x08).unwrap_or(0),
            read_u64_guest(fb_ptr + 0x10).unwrap_or(0) as usize,
        )
    } else {
        (0, 0)
    };

    state.pending_blocking_op = Some(PendingBlockingOp::Videodec2Decode(Videodec2DecodeJob {
        shared: Arc::clone(&state.videodec2.shared),
        decoder_handle: decoder,
        is_flush: true,
        au_bytes: Vec::new(),
        pts: 0,
        dts: 0,
        user_data: 0,
        fb_addr,
        fb_size,
        output_info_ptr: output_ptr,
        output_info_size: output_size,
    }));
    SCE_OK
}

const fn entry(
    nid: &'static str,
    symbol_name: &'static str,
    handler: fn(&mut HleRuntimeState, &[u64]) -> u64,
) -> HleStubEntry {
    HleStubEntry {
        module: "libSceVideodec2",
        nid,
        symbol_name,
        implemented: true,
        handler,
    }
}

/// Los 9 NIDs de `libSceVideodec2` verificados por SHA-1 contra `eboot.bin`.
pub const VIDEODEC2_ENTRIES: &[HleStubEntry] = &[
    entry(
        "RnDibcGCPKw",
        "sceVideodec2QueryComputeMemoryInfo",
        hle_videodec2_query_compute_mem_info,
    ),
    entry(
        "eD+X2SmxUt4",
        "sceVideodec2AllocateComputeQueue",
        hle_videodec2_allocate_compute_queue,
    ),
    entry(
        "UvtA3FAiF4Y",
        "sceVideodec2ReleaseComputeQueue",
        hle_videodec2_release_compute_queue,
    ),
    entry(
        "qqMCwlULR+E",
        "sceVideodec2QueryDecoderMemoryInfo",
        hle_videodec2_query_decoder_mem_info,
    ),
    entry(
        "CNNRoRYd8XI",
        "sceVideodec2CreateDecoder",
        hle_videodec2_create_decoder,
    ),
    entry(
        "jwImxXRGSKA",
        "sceVideodec2DeleteDecoder",
        hle_videodec2_delete_decoder,
    ),
    entry("852F5+q6+iM", "sceVideodec2Decode", hle_videodec2_decode),
    entry("l1hXwscLuCY", "sceVideodec2Flush", hle_videodec2_flush),
    entry("wJXikG6QFN8", "sceVideodec2Reset", hle_videodec2_reset),
];

/// Registra los 9 handlers de `libSceVideodec2` en el despachador HLE.
pub fn register(dispatcher: &mut HleDispatcher) {
    dispatcher.register_entries(VIDEODEC2_ENTRIES);
}
