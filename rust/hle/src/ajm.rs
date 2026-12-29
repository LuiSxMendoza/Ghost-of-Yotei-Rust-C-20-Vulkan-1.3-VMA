//! Emulacion HLE de `libSceAjm` (Audio Job Manager de PS5).
//!
//! Implementa los 17 NIDs importados por `eboot.bin` para `NCA::DecoderManagerAjm`
//! (`ScreamWorker1/2`), permitiendo crear instancias de decodificacion (AT9, Opus,
//! AAC, MP3), inicializar lotes (`SceAjmBatchInfo`), ejecutar jobs de control y
//! decodificacion (`sceAjmBatchJobRunSplit`), rellenar los sidebands de salida
//! (`iSizeConsumed`, `iSizeProduced`, `iTotalDecodedSamples`) y producir PCM
//! S16LE valido para que el reloj de audio de SCREAM avance a tiempo real.

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use crate::atrac9::{At9Config, At9Decoder};
use crate::dispatcher::{HleDispatcher, HleRuntimeState, HleStubEntry};
use crate::guest_heap::{ensure_guest_range_readable, ensure_guest_range_writable};
use crate::sync::PendingBlockingOp;

/// Codigos de codec de `libSceAjm` (SDK PS4/PS5).
pub const SCE_AJM_CODEC_MP3_DEC: u32 = 0x00;
pub const SCE_AJM_CODEC_AT9_DEC: u32 = 0x01;
pub const SCE_AJM_CODEC_AAC_DEC: u32 = 0x02;
pub const SCE_AJM_CODEC_OPUS_DEC: u32 = 0x18;

/// Informacion parseada de configuracion ATRAC9 (`SceAjmDecAt9CodecInfo`, 20 bytes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct At9ConfigInfo {
    pub channels: u32,
    pub channel_config: u32,
    pub sample_rate: u32,
    pub superframe_samples: u32,
    pub superframe_size: u32,
}

/// Callbacks FFI del decodificador nativo LibAtrac9 (MIT) para decodificacion exacta bit a bit.
pub type AjmAt9CreateFn = unsafe extern "C" fn(config_bytes: *const u8, user_ctx: *mut c_void) -> u64;
pub type AjmAt9DestroyFn = unsafe extern "C" fn(handle: u64, user_ctx: *mut c_void);
pub type AjmAt9DecodeFn = unsafe extern "C" fn(
    handle: u64,
    in_ptr: *const u8,
    in_len: usize,
    out_s16: *mut i16,
    out_cap_samples: usize,
    out_channels: u32,
    out_consumed: *mut usize,
    out_samples: *mut usize,
    user_ctx: *mut c_void,
) -> i32;

#[derive(Clone, Copy, Default)]
pub struct AjmAt9HostHooks {
    pub create_fn: Option<AjmAt9CreateFn>,
    pub destroy_fn: Option<AjmAt9DestroyFn>,
    pub decode_fn: Option<AjmAt9DecodeFn>,
    pub user_ctx: *mut c_void,
}

// Safety: `user_ctx` apunta a `Atrac9HostDecoderManager` protegido internamente con mutex.
unsafe impl Send for AjmAt9HostHooks {}
unsafe impl Sync for AjmAt9HostHooks {}

impl std::fmt::Debug for AjmAt9HostHooks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AjmAt9HostHooks")
            .field("has_decode_fn", &self.decode_fn.is_some())
            .finish()
    }
}

/// Estado compartido thread-safe de hooks LibAtrac9 accesible fuera de `Mutex<HleDispatcher>`.
#[derive(Debug, Default)]
pub struct AjmHostShared {
    hooks: Mutex<AjmAt9HostHooks>,
    pub host_at9_active: AtomicBool,
}

impl AjmHostShared {
    pub fn set_hooks(&self, hooks: AjmAt9HostHooks) {
        let active = hooks.create_fn.is_some() && hooks.decode_fn.is_some();
        let mut g = self.hooks.lock().unwrap_or_else(|e| e.into_inner());
        *g = hooks;
        self.host_at9_active.store(active, Ordering::Release);
    }

    pub fn hooks(&self) -> AjmAt9HostHooks {
        *self.hooks.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Handle persistente de LibAtrac9 + acumulador `RunSplit` por instancia AJM.
///
/// En PS5 SDK 9.04 (`NCA::DecoderManagerAjm`), `sceAjmBatchJobRunSplit` puede entregar
/// fragmentos de bitstream menores o no multiplos exactos de `superframe_bytes`.
/// `pending_in` acumula el residuo entre llamadas (acotado a 64 KiB) para entregar
/// superframes completos a `LibAtrac9` sin perder alineacion ni devolver `(0, 0)`.
#[derive(Debug, Default)]
pub struct HostAt9Handle {
    pub handle: u64,
    pub config_bytes: [u8; 4],
    pub pending_in: Vec<u8>,
}

/// Contadores atomicos compartidos de `libSceAjm` actualizables fuera de `Mutex<HleDispatcher>`.
#[derive(Debug, Default)]
pub struct AjmSharedCounters {
    pub bytes_consumed: AtomicU64,
    pub bytes_produced: AtomicU64,
    pub samples_produced: AtomicU64,
    pub at9_jobs_decoded: AtomicU64,
}

/// Trabajo diferido de decodificacion ATRAC9 ejecutado en `PendingBlockingOp::AjmDecode`
/// fuera de `Mutex<HleDispatcher>` (respetando la barandilla `BLK-015`).
#[derive(Debug)]
pub struct AjmDecodeJob {
    pub decoder: Arc<Mutex<At9Decoder>>,
    pub host_shared: Arc<AjmHostShared>,
    pub host_handle: Arc<Mutex<HostAt9Handle>>,
    pub config_bytes: [u8; 4],
    pub out_channels: u32,
    pub superframe_bytes: usize,
    pub frame_samples: usize,
    pub total_decoded_samples: Arc<AtomicU32>,
    pub counters: Arc<AjmSharedCounters>,
    pub in_bytes: Vec<u8>,
    pub out_descs: Vec<(u64, usize)>,
    pub max_out_samples: usize,
    pub bytes_per_sample_frame: usize,
    pub sideband_ptr: u64,
    pub sideband_sz: usize,
    pub batch_ptr: u64,
}

impl AjmDecodeJob {
    /// Decodifica el lote ATRAC9 a PCM S16LE real usando LibAtrac9 (MIT) cuando el host
    /// registra los hooks nativos, rellena los buffers de salida del ring de SCREAM y
    /// actualiza `SceAjmSidebandResult` + `SceAjmSidebandStream`.
    pub fn execute(self) -> u64 {
        let mut pcm_buf = Vec::new();
        let hooks = self.host_shared.hooks();
        let (consumed, samples_out) = if let (Some(create_fn), Some(decode_fn)) =
            (hooks.create_fn, hooks.decode_fn)
        {
            let mut hh = self.host_handle.lock().unwrap_or_else(|e| e.into_inner());
            if hh.handle == 0 || hh.config_bytes != self.config_bytes {
                if hh.handle != 0 {
                    if let Some(destroy_fn) = hooks.destroy_fn {
                        unsafe { destroy_fn(hh.handle, hooks.user_ctx) };
                    }
                }
                hh.handle = unsafe { create_fn(self.config_bytes.as_ptr(), hooks.user_ctx) };
                hh.config_bytes = self.config_bytes;
                hh.pending_in.clear();
            }
            if hh.handle != 0 {
                // Reensamblar fragmentos `RunSplit`: anteponemos cualquier residuo previo de la
                // misma instancia y acotamos la cola a 64 KiB para evitar crecimiento ilimitado.
                const MAX_PENDING_BYTES: usize = 64 * 1024;
                let prev_pending = hh.pending_in.len();
                if prev_pending.saturating_add(self.in_bytes.len()) > MAX_PENDING_BYTES {
                    hh.pending_in.clear();
                }
                let prev_len = hh.pending_in.len();
                hh.pending_in.extend_from_slice(&self.in_bytes);

                let cap_smp = self.max_out_samples.min(65_536);
                let ch = self.out_channels.clamp(1, 16) as usize;
                let mut s16_buf = vec![0i16; cap_smp.saturating_mul(ch)];
                let mut c_used: usize = 0;
                let mut s_out: usize = 0;
                let rc = unsafe {
                    decode_fn(
                        hh.handle,
                        hh.pending_in.as_ptr(),
                        hh.pending_in.len(),
                        s16_buf.as_mut_ptr(),
                        cap_smp,
                        self.out_channels.clamp(1, 16),
                        &mut c_used,
                        &mut s_out,
                        hooks.user_ctx,
                    )
                };
                if rc == 0 && s_out > 0 && c_used > 0 {
                    let drain_n = c_used.min(hh.pending_in.len());
                    hh.pending_in.drain(..drain_n);
                    // Si queda un residuo pequeno (< superframe_bytes), se conserva en
                    // `pending_in` y reportamos consumido todo `in_bytes`. Si queda >= 1
                    // superframe (p. ej. por limite de `max_out_samples`), limpiamos
                    // `pending_in` y devolvemos solo los bytes realmente consumidos de
                    // `in_bytes` para que SCREAM reenvie el resto sin duplicar superframes.
                    let sf_b = self.superframe_bytes.max(16);
                    let guest_consumed = if hh.pending_in.len() < sf_b {
                        self.in_bytes.len()
                    } else {
                        hh.pending_in.clear();
                        c_used.saturating_sub(prev_len).min(self.in_bytes.len()).max(1)
                    };
                    let total_i16 = s_out.saturating_mul(ch).min(s16_buf.len());
                    pcm_buf.reserve(total_i16 * 2);
                    for &s in &s16_buf[..total_i16] {
                        pcm_buf.extend_from_slice(&s.to_le_bytes());
                    }
                    (guest_consumed, s_out)
                } else {
                    // Fragmento insuficiente para un superframe completo: mantenemos los bytes
                    // en `pending_in` para reensamblar en la siguiente llamada y avanzamos el
                    // reloj de SCREAM con silencio minimo alineado (evita atasco en frame 13).
                    let sf_b = self.superframe_bytes.max(16);
                    let sf_s = self.frame_samples.max(256);
                    let prop = ((self.in_bytes.len() as u64 * sf_s as u64) / sf_b as u64) as usize;
                    let s_sil = prop.max(256).min(self.max_out_samples);
                    pcm_buf.resize(s_sil.saturating_mul(self.bytes_per_sample_frame), 0);
                    (self.in_bytes.len(), s_sil)
                }
            } else {
                // `configData` propietario/no soportado por LibAtrac9 (p. ej. ch_cfg=7): consumir
                // superframes con silencio limpio para no frenar SCREAM ni generar estatica.
                let sf_b = self.superframe_bytes.max(16);
                let sf_s = self.frame_samples.max(256);
                let (c_sil, s_sil) = if self.in_bytes.len() >= sf_b && self.max_out_samples >= sf_s {
                    let n_sf = (self.in_bytes.len() / sf_b)
                        .min(self.max_out_samples / sf_s)
                        .max(1);
                    (n_sf * sf_b, n_sf * sf_s)
                } else {
                    let prop = ((self.in_bytes.len() as u64 * sf_s as u64) / sf_b as u64) as usize;
                    let smp = prop.max(256).min(self.max_out_samples);
                    (self.in_bytes.len(), smp)
                };
                pcm_buf.resize(s_sil.saturating_mul(self.bytes_per_sample_frame), 0);
                (c_sil, s_sil)
            }
        } else {
            let mut dec = self.decoder.lock().unwrap_or_else(|e| e.into_inner());
            dec.decode_to_s16le(&self.in_bytes, self.max_out_samples, &mut pcm_buf)
        };

        let produced = samples_out.saturating_mul(self.bytes_per_sample_frame).min(pcm_buf.len());

        // Copiar el PCM S16LE decodificado hacia los descriptores de salida del ring invitado.
        if produced > 0 {
            let mut offset = 0usize;
            for (addr, sz) in self.out_descs {
                if offset >= produced {
                    break;
                }
                let to_copy = (produced - offset).min(sz);
                if to_copy > 0 && ensure_guest_range_writable(addr, to_copy) {
                    unsafe {
                        std::ptr::copy_nonoverlapping(
                            pcm_buf.as_ptr().add(offset),
                            addr as usize as *mut u8,
                            to_copy,
                        );
                    }
                }
                offset += to_copy;
            }
        }

        let prev_total = self
            .total_decoded_samples
            .fetch_add(samples_out as u32, Ordering::Relaxed);
        let total_decoded = prev_total.wrapping_add(samples_out as u32);

        self.counters
            .bytes_consumed
            .fetch_add(consumed as u64, Ordering::Relaxed);
        self.counters
            .bytes_produced
            .fetch_add(produced as u64, Ordering::Relaxed);
        self.counters
            .samples_produced
            .fetch_add(samples_out as u64, Ordering::Relaxed);
        self.counters
            .at9_jobs_decoded
            .fetch_add(1, Ordering::Relaxed);

        // Rellenar SceAjmSidebandResult (8 B) + SceAjmSidebandStream (12 B+) en `sideband_ptr`.
        let sb_len = self.sideband_sz.min(64);
        if self.sideband_ptr != 0
            && sb_len >= 20
            && ensure_guest_range_writable(self.sideband_ptr, sb_len)
        {
            unsafe {
                std::ptr::write_bytes(self.sideband_ptr as usize as *mut u8, 0, sb_len);
                let base = self.sideband_ptr as usize as *mut u32;
                std::ptr::write_unaligned(base, 0); // +0x00 iResult = SCE_OK
                std::ptr::write_unaligned(base.add(1), 0); // +0x04 iInternalResult = 0
                std::ptr::write_unaligned(base.add(2), consumed as u32); // +0x08 iSizeConsumed
                std::ptr::write_unaligned(base.add(3), produced as u32); // +0x0C iSizeProduced
                std::ptr::write_unaligned(base.add(4), total_decoded); // +0x10 iTotalDecodedSamples
            }
        }

        bump_batch_size(self.batch_ptr, 32);
        0
    }
}

/// Estado de una instancia de decodificacion `SceAjmInstanceId`.
#[derive(Debug, Clone)]
pub struct AjmInstance {
    pub id: u32,
    pub context_id: u32,
    pub codec: u32,
    pub flags: u64,
    pub channels: u32,
    pub sample_rate: u32,
    pub frame_samples: u32,
    pub superframe_bytes: u32,
    pub config_bytes: [u8; 4],
    pub total_decoded_samples: Arc<AtomicU32>,
    pub at9_decoder: Option<Arc<Mutex<At9Decoder>>>,
    pub host_handle: Arc<Mutex<HostAt9Handle>>,
}

/// Estado global del subsistema `libSceAjm` (protegido por su propio `Mutex` fuera de `HleDispatcher`).
#[derive(Debug, Default)]
pub struct AjmState {
    pub contexts_created: u64,
    /// Asignador de handles de contexto disjunto (`0x5000_0001..=0x5FFF_FFFF`).
    pub next_context_id: u32,
    pub next_instance_id: u32,
    pub next_batch_id: u32,
    pub instances: HashMap<u32, AjmInstance>,
    pub batch_inits: u64,
    pub batch_starts: u64,
    pub batch_waits: u64,
    pub run_split_calls: u64,
    pub total_bytes_consumed: u64,
    pub total_bytes_produced: u64,
    pub total_samples_produced: u64,
    pub shared_counters: Arc<AjmSharedCounters>,
    pub host_shared: Arc<AjmHostShared>,
    /// Mascara de codecs instanciados (bit 0=MP3, bit 1=AT9, bit 2=AAC, bit 3=Opus).
    pub codecs_mask: u32,
}

impl AjmState {
    fn alloc_context_id(&mut self) -> u32 {
        if self.next_context_id < 0x5000_0001 || self.next_context_id >= 0x5FFF_FFFF {
            self.next_context_id = 0x5000_0001;
        }
        let id = self.next_context_id;
        self.next_context_id = self.next_context_id.wrapping_add(1);
        id
    }
    fn alloc_instance_id(&mut self) -> u32 {
        self.next_instance_id = self.next_instance_id.wrapping_add(1);
        if self.next_instance_id == 0 || self.next_instance_id == u32::MAX {
            self.next_instance_id = 1;
        }
        self.next_instance_id
    }

    fn alloc_batch_id(&mut self) -> u32 {
        self.next_batch_id = self.next_batch_id.wrapping_add(1);
        if self.next_batch_id == 0 || self.next_batch_id == u32::MAX {
            self.next_batch_id = 1;
        }
        self.next_batch_id
    }
}

/// Decodifica los 4 bytes de configuracion ATRAC9 (formato estandar Sony, BE o LE).
pub fn parse_at9_config_bytes(cfg: [u8; 4]) -> At9ConfigInfo {
    if let Some(parsed) = At9Config::from_config_bytes(cfg) {
        return At9ConfigInfo {
            channels: parsed.channels,
            channel_config: parsed.channel_config_index as u32,
            sample_rate: parsed.sample_rate,
            superframe_samples: parsed.superframe_samples as u32,
            superframe_size: parsed.superframe_bytes as u32,
        };
    }

    // Respaldo seguro no nulo para evitar bucles infinitos en eboot+0x350660.
    At9ConfigInfo {
        channels: 2,
        channel_config: 2,
        sample_rate: 48_000,
        superframe_samples: 1024,
        superframe_size: 512,
    }
}

/// Calcula las muestras de un paquete Opus a partir de su byte TOC (RFC 6716) y frecuencia.
fn opus_toc_samples(toc: u8, sample_rate: u32) -> u32 {
    let config = toc >> 3;
    let frame_ms_x10: u32 = if config < 12 {
        match config & 3 {
            0 => 100,
            1 => 200,
            2 => 400,
            _ => 600,
        }
    } else if config < 16 {
        match config & 1 {
            0 => 100,
            _ => 200,
        }
    } else {
        match config & 3 {
            0 => 25,
            1 => 50,
            2 => 100,
            _ => 200,
        }
    };
    let sr = if sample_rate == 0 { 48_000 } else { sample_rate };
    ((sr as u64 * frame_ms_x10 as u64) / 10_000).max(120) as u32
}

/// Incrementa el campo `iSize` (`+0x08`) de `SceAjmBatchInfo` para que `eboot+0x350d72`
/// considere el lote no vacio e invoque `sceAjmBatchStart`.
fn bump_batch_size(batch_ptr: u64, delta: u64) {
    if ensure_guest_range_readable(batch_ptr, 24) && ensure_guest_range_writable(batch_ptr, 24) {
        unsafe {
            let size_ptr = (batch_ptr + 8) as usize as *mut u64;
            let cur = std::ptr::read_unaligned(size_ptr);
            std::ptr::write_unaligned(size_ptr, cur.saturating_add(delta));
        }
    }
}

/// `sceAjmInitialize(int64_t reserved, SceAjmContextId *pContext)` (`dl+4eHSzUu4`).
fn ajm_initialize_inner(ajm: &mut AjmState, args: &[u64]) -> (u64, Option<AjmDecodeJob>) {
    let out_ctx = args.get(1).copied().unwrap_or(0);
    let handle = ajm.alloc_context_id();
    ajm.contexts_created += 1;
    if ensure_guest_range_writable(out_ctx, 4) {
        unsafe {
            std::ptr::write_unaligned(out_ctx as usize as *mut u32, handle);
        }
    }
    (0, None)
}

/// `sceAjmInstanceCreate(uiContext, uiCodec, uiFlags, SceAjmInstanceId *pInstance)` (`AxoDrINp4J8`).
///
/// En `eboot+0x34ff43`, un valor distinto de `0` provoca `[decoder+0x1E0] = -12` (`0xF4`)
/// y aborta la decodificacion de audio de SCREAM/MoviePlayer.
fn ajm_instance_create_inner(ajm: &mut AjmState, args: &[u64]) -> (u64, Option<AjmDecodeJob>) {
    let context_id = args.first().copied().unwrap_or(0) as u32;
    let codec = args.get(1).copied().unwrap_or(0) as u32;
    let flags = args.get(2).copied().unwrap_or(0);
    let out_instance = args.get(3).copied().unwrap_or(0);

    let id = ajm.alloc_instance_id();
    // En eboot+0x34fee1..0x34fefc, SCREAM codifica `numChannels` en `flags & 0x7F`
    // (p. ej. 12 canales para el stream principal del splash y 2 para el secundario).
    let flags_channels = (flags & 0x7F) as u32;
    let channels = if (1..=16).contains(&flags_channels) {
        flags_channels
    } else {
        2
    };
    let (frame_samples, superframe_bytes) = match codec {
        SCE_AJM_CODEC_MP3_DEC => {
            ajm.codecs_mask |= 1 << 0;
            (1152, 417)
        }
        SCE_AJM_CODEC_AT9_DEC => {
            ajm.codecs_mask |= 1 << 1;
            (1024, 512)
        }
        SCE_AJM_CODEC_AAC_DEC => {
            ajm.codecs_mask |= 1 << 2;
            (1024, 512)
        }
        SCE_AJM_CODEC_OPUS_DEC => {
            ajm.codecs_mask |= 1 << 3;
            (960, 256)
        }
        _ => (1024, 512),
    };

    let at9_decoder = if codec == SCE_AJM_CODEC_AT9_DEC {
        let cfg = At9Config::default_stereo_48k(
            channels,
            superframe_bytes as usize,
            frame_samples as usize,
        );
        Some(Arc::new(Mutex::new(At9Decoder::new(cfg, channels))))
    } else {
        None
    };

    ajm.instances.insert(
        id,
        AjmInstance {
            id,
            context_id,
            codec,
            flags,
            channels,
            sample_rate: 48_000,
            frame_samples,
            superframe_bytes,
            config_bytes: [0xFE, 0x74, 0x0F, 0xF0],
            total_decoded_samples: Arc::new(AtomicU32::new(0)),
            at9_decoder,
            host_handle: Arc::new(Mutex::new(HostAt9Handle::default())),
        },
    );

    if ensure_guest_range_writable(out_instance, 4) {
        unsafe {
            std::ptr::write_unaligned(out_instance as usize as *mut u32, id);
        }
    }
    (0, None)
}

/// `sceAjmInstanceDestroy(uiContext, uiInstance)` (`RbLbuKv8zho`).
fn ajm_instance_destroy_inner(ajm: &mut AjmState, args: &[u64]) -> (u64, Option<AjmDecodeJob>) {
    let instance_id = args.get(1).copied().unwrap_or(0) as u32;
    if let Some(inst) = ajm.instances.remove(&instance_id) {
        let hooks = ajm.host_shared.hooks();
        if let Some(destroy_fn) = hooks.destroy_fn {
            let mut hh = inst.host_handle.lock().unwrap_or_else(|e| e.into_inner());
            if hh.handle != 0 {
                unsafe { destroy_fn(hh.handle, hooks.user_ctx) };
                hh.handle = 0;
            }
        }
    }
    (0, None)
}

/// `sceAjmDecAt9ParseConfigData(const uint8_t *pConfigData, SceAjmDecAt9CodecInfo *pInfo)` (`1t3ixYNXyuc`).
fn ajm_dec_at9_parse_config_data_inner(_ajm: &mut AjmState, args: &[u64]) -> (u64, Option<AjmDecodeJob>) {
    let cfg_ptr = args.first().copied().unwrap_or(0);
    let info_ptr = args.get(1).copied().unwrap_or(0);

    let mut cfg = [0u8; 4];
    if ensure_guest_range_readable(cfg_ptr, 4) {
        unsafe {
            std::ptr::copy_nonoverlapping(cfg_ptr as usize as *const u8, cfg.as_mut_ptr(), 4);
        }
    }
    let info = parse_at9_config_bytes(cfg);

    if ensure_guest_range_writable(info_ptr, 20) {
        unsafe {
            let base = info_ptr as usize as *mut u32;
            std::ptr::write_unaligned(base, info.channels);
            std::ptr::write_unaligned(base.add(1), info.channel_config);
            std::ptr::write_unaligned(base.add(2), info.sample_rate);
            std::ptr::write_unaligned(base.add(3), info.superframe_samples);
            std::ptr::write_unaligned(base.add(4), info.superframe_size);
        }
    }
    (0, None)
}

/// `sceAjmDecMp3ParseFrame(pFrame, szFrame, iOffset, SceAjmDecMp3CodecInfo *pInfo)` (`eDFeTyi+G3Y`).
fn ajm_dec_mp3_parse_frame_inner(_ajm: &mut AjmState, args: &[u64]) -> (u64, Option<AjmDecodeJob>) {
    let info_ptr = args.get(3).copied().unwrap_or(0);
    if ensure_guest_range_writable(info_ptr, 24) {
        unsafe {
            let base = info_ptr as usize as *mut u32;
            std::ptr::write_unaligned(base, 2); // uiNumChannels
            std::ptr::write_unaligned(base.add(1), 48_000); // uiSampleRate
            std::ptr::write_unaligned(base.add(2), 128_000); // uiBitRate
            std::ptr::write_unaligned(base.add(3), 1152); // uiSamplesPerFrame
            std::ptr::write_unaligned(base.add(4), 417); // uiFrameSize
            std::ptr::write_unaligned(base.add(5), 0); // uiHeaderOffset
        }
    }
    (0, None)
}

/// `sceAjmBatchInitialize(void *pBuffer, size_t szBuffer, SceAjmBatchInfo *pBatch)` (`MmpF1XsQiHw`).
fn ajm_batch_initialize_inner(ajm: &mut AjmState, args: &[u64]) -> (u64, Option<AjmDecodeJob>) {
    let buf_ptr = args.first().copied().unwrap_or(0);
    let buf_sz = args.get(1).copied().unwrap_or(0);
    let batch_ptr = args.get(2).copied().unwrap_or(0);

    ajm.batch_inits += 1;
    if ensure_guest_range_writable(batch_ptr, 24) {
        unsafe {
            let base = batch_ptr as usize as *mut u64;
            std::ptr::write_unaligned(base, buf_ptr);
            std::ptr::write_unaligned(base.add(1), 0); // iSize = 0 inicialmente
            std::ptr::write_unaligned(base.add(2), buf_sz); // iCapacity
        }
    }
    (0, None)
}

/// `sceAjmBatchJobControl(pBatch, uiInstance, uiFlags, pInput, szInput, pOutput, szOutput)` (`7FZsbyVRM4U`).
fn ajm_batch_job_control_inner(ajm: &mut AjmState, args: &[u64]) -> (u64, Option<AjmDecodeJob>) {
    let batch_ptr = args.first().copied().unwrap_or(0);
    let instance_id = args.get(1).copied().unwrap_or(0) as u32;
    let _job_flags = args.get(2).copied().unwrap_or(0);
    let input_ptr = args.get(3).copied().unwrap_or(0);
    let input_sz = args.get(4).copied().unwrap_or(0) as usize;
    let output_ptr = args.get(5).copied().unwrap_or(0);
    let output_sz = args.get(6).copied().unwrap_or(0) as usize;

    // Extraer metadatos del codec pasados desde eboot+0x350200..0x35027c.
    if let Some(inst) = ajm.instances.get_mut(&instance_id) {
        if input_ptr != 0 && input_sz >= 8 && ensure_guest_range_readable(input_ptr, input_sz.min(32)) {
            unsafe {
                let raw = std::slice::from_raw_parts(input_ptr as usize as *const u8, input_sz.min(32));
                match inst.codec {
                    SCE_AJM_CODEC_OPUS_DEC if raw.len() >= 16 => {
                        // En eboot+0x350221: +0x08 = channels (decoder+0x1EC), +0x0C = sample_rate (decoder+0x1F0)
                        let ch = u32::from_le_bytes([raw[8], raw[9], raw[10], raw[11]]);
                        let sr = u32::from_le_bytes([raw[12], raw[13], raw[14], raw[15]]);
                        if (1..=8).contains(&ch) {
                            inst.channels = ch;
                        }
                        if (8_000..=192_000).contains(&sr) {
                            inst.sample_rate = sr;
                        }
                    }
                    SCE_AJM_CODEC_AT9_DEC if raw.len() >= 12 => {
                        // En eboot+0x35010b: +0x08 = configData[4] (decoder+0x1EC).
                        // Conservamos `inst.channels` si vino explicito en `flags & 0x7F`
                        // para mantener paridad exacta con `numChannels` del ring PCM de SCREAM.
                        let cfg_bytes = [raw[8], raw[9], raw[10], raw[11]];
                        inst.config_bytes = cfg_bytes;
                        let info = parse_at9_config_bytes(cfg_bytes);
                        if (inst.flags & 0x7F) == 0 {
                            inst.channels = info.channels;
                        }
                        inst.sample_rate = info.sample_rate;
                        inst.frame_samples = info.superframe_samples;
                        inst.superframe_bytes = info.superframe_size;
                        let at9_cfg = At9Config::from_config_bytes(cfg_bytes).unwrap_or_else(|| {
                            At9Config::default_stereo_48k(
                                inst.channels,
                                inst.superframe_bytes as usize,
                                inst.frame_samples as usize,
                            )
                        });
                        if let Some(dec_arc) = &inst.at9_decoder {
                            let mut dec = dec_arc.lock().unwrap_or_else(|e| e.into_inner());
                            dec.reconfigure(at9_cfg, inst.channels);
                        } else {
                            inst.at9_decoder =
                                Some(Arc::new(Mutex::new(At9Decoder::new(at9_cfg, inst.channels))));
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    // Escribir SceAjmSidebandResult (iResult=0, iInternalResult=0).
    let clear_len = output_sz.min(64);
    if output_ptr != 0 && clear_len > 0 && ensure_guest_range_writable(output_ptr, clear_len) {
        unsafe {
            std::ptr::write_bytes(output_ptr as usize as *mut u8, 0, clear_len);
        }
    }

    bump_batch_size(batch_ptr, 16);
    (0, None)
}

/// `sceAjmBatchJobRunSplit(pBatch, uiInstance, uiFlags, pInBufs, numIn, pOutBufs, numOut, pSideband, szSideband)` (`Z9NVCesiP0Q`).
///
/// Consume los paquetes de entrada entregados por `NCA::DecoderManagerAjm`, escribe silencio
/// PCM S16LE en `pOutBufs` y actualiza `SceAjmSidebandResult` + `SceAjmSidebandStream`
/// (`iSizeConsumed`, `iSizeProduced`, `iTotalDecodedSamples`) para que el ring PCM y el
/// reloj de voces de SCREAM avancen de forma continua.
fn ajm_batch_job_run_split_inner(ajm: &mut AjmState, args: &[u64]) -> (u64, Option<AjmDecodeJob>) {
    let batch_ptr = args.first().copied().unwrap_or(0);
    let instance_id = args.get(1).copied().unwrap_or(0) as u32;
    let in_bufs_ptr = args.get(3).copied().unwrap_or(0);
    let num_in = (args.get(4).copied().unwrap_or(0) as usize).min(16);
    let out_bufs_ptr = args.get(5).copied().unwrap_or(0);
    let num_out = (args.get(6).copied().unwrap_or(0) as usize).min(16);
    let sideband_ptr = args.get(7).copied().unwrap_or(0);
    let sideband_sz = args.get(8).copied().unwrap_or(0) as usize;

    ajm.run_split_calls += 1;

    // Recolectar descriptores SceAjmBuffer { pAddress: u64, szSize: u64 } de entrada.
    let mut in_descs: Vec<(u64, usize)> = Vec::with_capacity(num_in);
    let mut total_in: usize = 0;
    if in_bufs_ptr != 0 && num_in > 0 && ensure_guest_range_readable(in_bufs_ptr, num_in * 16) {
        for i in 0..num_in {
            unsafe {
                let p = (in_bufs_ptr + (i as u64) * 16) as usize as *const u64;
                let addr = std::ptr::read_unaligned(p);
                let sz = std::ptr::read_unaligned(p.add(1)) as usize;
                if addr != 0 && sz > 0 {
                    in_descs.push((addr, sz));
                    total_in = total_in.saturating_add(sz);
                }
            }
        }
    }

    // Recolectar descriptores SceAjmBuffer de salida (ring PCM S16LE).
    let mut out_descs: Vec<(u64, usize)> = Vec::with_capacity(num_out);
    let mut total_out: usize = 0;
    if out_bufs_ptr != 0 && num_out > 0 && ensure_guest_range_readable(out_bufs_ptr, num_out * 16) {
        for i in 0..num_out {
            unsafe {
                let p = (out_bufs_ptr + (i as u64) * 16) as usize as *const u64;
                let addr = std::ptr::read_unaligned(p);
                let sz = std::ptr::read_unaligned(p.add(1)) as usize;
                if addr != 0 && sz > 0 {
                    out_descs.push((addr, sz));
                    total_out = total_out.saturating_add(sz);
                }
            }
        }
    }

    let inst = ajm.instances.entry(instance_id).or_insert_with(|| {
        let cfg = At9Config::default_stereo_48k(2, 512, 1024);
        AjmInstance {
            id: instance_id,
            context_id: 1,
            codec: SCE_AJM_CODEC_AT9_DEC,
            flags: 0,
            channels: 2,
            sample_rate: 48_000,
            frame_samples: 1024,
            superframe_bytes: 512,
            config_bytes: [0xFE, 0x74, 0x0F, 0xF0],
            total_decoded_samples: Arc::new(AtomicU32::new(0)),
            at9_decoder: Some(Arc::new(Mutex::new(At9Decoder::new(cfg, 2)))),
            host_handle: Arc::new(Mutex::new(HostAt9Handle::default())),
        }
    });

    let bytes_per_sample_frame = (inst.channels.max(1) as usize) * 2; // PCM S16LE
    let max_out_samples = total_out / bytes_per_sample_frame;

    // Fase 13/29: decodificacion real ATRAC9 fuera de todo mutex mediante `AjmDecodeJob`.
    if inst.codec == SCE_AJM_CODEC_AT9_DEC && total_in > 0 && max_out_samples > 0 {
        let cap_in = total_in.min(256 * 1024);
        let mut in_bytes = Vec::with_capacity(cap_in);
        for &(addr, sz) in &in_descs {
            if in_bytes.len() >= cap_in {
                break;
            }
            let take = sz.min(cap_in - in_bytes.len());
            if take > 0 && ensure_guest_range_readable(addr, take) {
                let old_len = in_bytes.len();
                in_bytes.resize(old_len + take, 0);
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        addr as usize as *const u8,
                        in_bytes.as_mut_ptr().add(old_len),
                        take,
                    );
                }
            }
        }
        if !in_bytes.is_empty() {
            let dec_arc = inst
                .at9_decoder
                .get_or_insert_with(|| {
                    let cfg = At9Config::default_stereo_48k(
                        inst.channels,
                        inst.superframe_bytes as usize,
                        inst.frame_samples as usize,
                    );
                    Arc::new(Mutex::new(At9Decoder::new(cfg, inst.channels)))
                })
                .clone();
            let total_decoded_arc = Arc::clone(&inst.total_decoded_samples);
            let host_handle_arc = Arc::clone(&inst.host_handle);
            let cfg_bytes = inst.config_bytes;
            let out_channels = inst.channels.max(1);
            let superframe_bytes = inst.superframe_bytes.max(16) as usize;
            let frame_samples = inst.frame_samples.max(256) as usize;
            let counters_arc = Arc::clone(&ajm.shared_counters);
            let host_shared_arc = Arc::clone(&ajm.host_shared);
            return (
                0,
                Some(AjmDecodeJob {
                    decoder: dec_arc,
                    host_shared: host_shared_arc,
                    host_handle: host_handle_arc,
                    config_bytes: cfg_bytes,
                    out_channels,
                    superframe_bytes,
                    frame_samples,
                    total_decoded_samples: total_decoded_arc,
                    counters: counters_arc,
                    in_bytes,
                    out_descs,
                    max_out_samples,
                    bytes_per_sample_frame,
                    sideband_ptr,
                    sideband_sz,
                    batch_ptr,
                }),
            );
        }
    }

    let mut consumed: usize = 0;
    let mut samples_out: usize = 0;

    if total_in > 0 && max_out_samples > 0 {
        if inst.codec == SCE_AJM_CODEC_OPUS_DEC && !in_descs.is_empty() {
            // Intentar recorrer paquetes Opus con cabecera u16 big/little-endian + byte TOC.
            let mut parsed_consumed = 0usize;
            let mut parsed_samples = 0usize;
            let (first_addr, first_sz) = in_descs[0];
            if ensure_guest_range_readable(first_addr, first_sz.min(65536)) {
                let slice = unsafe {
                    std::slice::from_raw_parts(first_addr as usize as *const u8, first_sz.min(65536))
                };
                let mut off = 0usize;
                while off + 3 <= slice.len() {
                    let pkt_len = u16::from_le_bytes([slice[off], slice[off + 1]]) as usize;
                    if pkt_len == 0 || off + 2 + pkt_len > slice.len() {
                        break;
                    }
                    let toc = slice[off + 2];
                    let pkt_samples = opus_toc_samples(toc, inst.sample_rate) as usize;
                    if parsed_samples + pkt_samples > max_out_samples {
                        break;
                    }
                    off += 2 + pkt_len;
                    parsed_consumed = off;
                    parsed_samples += pkt_samples;
                }
            }
            if parsed_consumed > 0 && parsed_samples > 0 {
                consumed = parsed_consumed;
                samples_out = parsed_samples;
            }
        }

        if consumed == 0 {
            // Ruta general (AAC/MP3/Opus crudo o fallback sin datos): eboot+0x35014c ya acoto `total_in` al
            // espacio libre del ring de salida usando `[decoder+0x1D8]`.
            consumed = total_in;
            let sf_bytes = (inst.superframe_bytes.max(16)) as usize;
            let f_samples = (inst.frame_samples.max(256)) as usize;
            let est_frames = (consumed / sf_bytes).max(1);
            samples_out = est_frames.saturating_mul(f_samples).min(max_out_samples);
            if samples_out == 0 {
                samples_out = max_out_samples.min(f_samples);
            }
            // Alinear `samples_out` a multiplo de 32 muestras (cuando hay margen) garantiza
            // que `produced = samples_out * channels * 2` sea siempre multiplo de 64 bytes
            // y evita fragmentar la lista de nodos del ring buffer PCM de SCREAM (0x351280).
            if samples_out >= 32 {
                samples_out &= !31usize;
            }
        }
    }

    let produced = samples_out.saturating_mul(bytes_per_sample_frame);

    // Escribir silencio PCM S16LE en los buffers de salida validados.
    if produced > 0 {
        let mut remaining = produced;
        for (addr, sz) in out_descs {
            if remaining == 0 {
                break;
            }
            let to_zero = remaining.min(sz);
            if ensure_guest_range_writable(addr, to_zero) {
                unsafe {
                    std::ptr::write_bytes(addr as usize as *mut u8, 0, to_zero);
                }
            }
            remaining -= to_zero;
        }
    }

    let prev_total = inst
        .total_decoded_samples
        .fetch_add(samples_out as u32, Ordering::Relaxed);
    let total_decoded = prev_total.wrapping_add(samples_out as u32);

    ajm.total_bytes_consumed += consumed as u64;
    ajm.total_bytes_produced += produced as u64;
    ajm.total_samples_produced += samples_out as u64;

    // Rellenar SceAjmSidebandResult (8B) + SceAjmSidebandStream (12B+) en sideband_ptr.
    let sb_len = sideband_sz.min(64);
    if sideband_ptr != 0 && sb_len >= 20 && ensure_guest_range_writable(sideband_ptr, sb_len) {
        unsafe {
            std::ptr::write_bytes(sideband_ptr as usize as *mut u8, 0, sb_len);
            let base = sideband_ptr as usize as *mut u32;
            std::ptr::write_unaligned(base, 0); // +0x00 iResult = SCE_OK
            std::ptr::write_unaligned(base.add(1), 0); // +0x04 iInternalResult = 0
            std::ptr::write_unaligned(base.add(2), consumed as u32); // +0x08 iSizeConsumed
            std::ptr::write_unaligned(base.add(3), produced as u32); // +0x0C iSizeProduced
            std::ptr::write_unaligned(base.add(4), total_decoded); // +0x10 iTotalDecodedSamples
        }
    }

    bump_batch_size(batch_ptr, 32);
    (0, None)
}

/// `3cAg7xN995U` (`sceAjmBatchJobStatistics` / inline status en `eboot+0x350d6d`).
/// Limpia el bloque de resultados/estadisticas (`[batch_slot+8]`) para que `eboot+0x350b90`
/// lea `iResult = 0` y carga DSP `0.0f`.
fn ajm_batch_job_stats_inner(_ajm: &mut AjmState, args: &[u64]) -> (u64, Option<AjmDecodeJob>) {
    let stats_ptr = args.get(1).copied().unwrap_or(0);
    if stats_ptr != 0 && ensure_guest_range_writable(stats_ptr, 16) {
        unsafe {
            std::ptr::write_bytes(stats_ptr as usize as *mut u8, 0, 16);
        }
    }
    (0, None)
}

/// `sceAjmBatchStart(uiContext, pBatch, uiPriority, pBatchError, pBatchId)` (`5tOfnaClcqM`).
fn ajm_batch_start_inner(ajm: &mut AjmState, args: &[u64]) -> (u64, Option<AjmDecodeJob>) {
    let err_ptr = args.get(3).copied().unwrap_or(0);
    let out_batch_id = args.get(4).copied().unwrap_or(0);

    ajm.batch_starts += 1;
    if err_ptr != 0 && ensure_guest_range_writable(err_ptr, 16) {
        unsafe {
            std::ptr::write_bytes(err_ptr as usize as *mut u8, 0, 16);
        }
    }
    if out_batch_id != 0 && ensure_guest_range_writable(out_batch_id, 4) {
        let batch_id = ajm.alloc_batch_id();
        unsafe {
            std::ptr::write_unaligned(out_batch_id as usize as *mut u32, batch_id);
        }
    }
    (0, None)
}

/// `sceAjmBatchWait(uiContext, uiBatch, uiTimeout, pBatchError)` (`-qLsfDAywIY`).
fn ajm_batch_wait_inner(ajm: &mut AjmState, args: &[u64]) -> (u64, Option<AjmDecodeJob>) {
    let err_ptr = args.get(3).copied().unwrap_or(0);
    ajm.batch_waits += 1;
    if err_ptr != 0 && ensure_guest_range_writable(err_ptr, 16) {
        unsafe {
            std::ptr::write_bytes(err_ptr as usize as *mut u8, 0, 16);
        }
    }
    (0, None)
}

fn dispatch_ajm_locked(ajm: &mut AjmState, nid: &str, args: &[u64]) -> Option<(u64, Option<AjmDecodeJob>)> {
    match nid {
        "dl+4eHSzUu4" => Some(ajm_initialize_inner(ajm, args)),
        "MHur6qCsUus" | "Q3dyFuwGn64" | "Wi7DtlLV+KI" | "bkRHEYG6lEM" | "pIpGiaYkHkM" | "WfAiBW8Wcek" => {
            Some((0, None))
        }
        "AxoDrINp4J8" => Some(ajm_instance_create_inner(ajm, args)),
        "RbLbuKv8zho" => Some(ajm_instance_destroy_inner(ajm, args)),
        "1t3ixYNXyuc" => Some(ajm_dec_at9_parse_config_data_inner(ajm, args)),
        "eDFeTyi+G3Y" => Some(ajm_dec_mp3_parse_frame_inner(ajm, args)),
        "MmpF1XsQiHw" => Some(ajm_batch_initialize_inner(ajm, args)),
        "7FZsbyVRM4U" => Some(ajm_batch_job_control_inner(ajm, args)),
        "Z9NVCesiP0Q" => Some(ajm_batch_job_run_split_inner(ajm, args)),
        "3cAg7xN995U" => Some(ajm_batch_job_stats_inner(ajm, args)),
        "5tOfnaClcqM" => Some(ajm_batch_start_inner(ajm, args)),
        "-qLsfDAywIY" => Some(ajm_batch_wait_inner(ajm, args)),
        _ => None,
    }
}

/// Fase 29: fast-path concurrente de `libSceAjm` fuera de `Mutex<HleDispatcher>`.
/// Adquiere unicamente `Mutex<AjmState>`, libera el lock antes de decodificar ATRAC9
/// (`AjmDecodeJob::execute`) y elimina la contencion contra los hilos graficos.
pub fn try_fast_path_ajm(
    ajm_mutex: &Mutex<AjmState>,
    nid: &str,
    args: &[u64],
) -> Option<u64> {
    let (ret, pending_job) = {
        let mut ajm = ajm_mutex.lock().unwrap_or_else(|e| e.into_inner());
        dispatch_ajm_locked(&mut ajm, nid, args)?
    };
    if let Some(job) = pending_job {
        return Some(job.execute());
    }
    Some(ret)
}

fn run_ajm_handler(
    state: &mut HleRuntimeState,
    args: &[u64],
    func: fn(&mut AjmState, &[u64]) -> (u64, Option<AjmDecodeJob>),
) -> u64 {
    let (ret, pending_job) = {
        let mut ajm = state.ajm.lock().unwrap_or_else(|e| e.into_inner());
        func(&mut ajm, args)
    };
    if let Some(job) = pending_job {
        state.pending_blocking_op = Some(PendingBlockingOp::AjmDecode(job));
    }
    ret
}

fn hle_ajm_initialize(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    run_ajm_handler(state, args, ajm_initialize_inner)
}

fn hle_ajm_return_zero(_state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    0
}

fn hle_ajm_instance_create(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    run_ajm_handler(state, args, ajm_instance_create_inner)
}

fn hle_ajm_instance_destroy(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    run_ajm_handler(state, args, ajm_instance_destroy_inner)
}

fn hle_ajm_dec_at9_parse_config_data(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    run_ajm_handler(state, args, ajm_dec_at9_parse_config_data_inner)
}

fn hle_ajm_dec_mp3_parse_frame(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    run_ajm_handler(state, args, ajm_dec_mp3_parse_frame_inner)
}

fn hle_ajm_batch_initialize(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    run_ajm_handler(state, args, ajm_batch_initialize_inner)
}

fn hle_ajm_batch_job_control(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    run_ajm_handler(state, args, ajm_batch_job_control_inner)
}

fn hle_ajm_batch_job_run_split(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    run_ajm_handler(state, args, ajm_batch_job_run_split_inner)
}

fn hle_ajm_batch_job_stats(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    run_ajm_handler(state, args, ajm_batch_job_stats_inner)
}

fn hle_ajm_batch_start(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    run_ajm_handler(state, args, ajm_batch_start_inner)
}

fn hle_ajm_batch_wait(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    run_ajm_handler(state, args, ajm_batch_wait_inner)
}

const fn entry(
    nid: &'static str,
    symbol_name: &'static str,
    handler: fn(&mut HleRuntimeState, &[u64]) -> u64,
) -> HleStubEntry {
    HleStubEntry {
        module: "libSceAjm",
        nid,
        symbol_name,
        implemented: true,
        handler,
    }
}

pub const AJM_ENTRIES: &[HleStubEntry] = &[
    entry("dl+4eHSzUu4", "sceAjmInitialize", hle_ajm_initialize),
    entry("MHur6qCsUus", "sceAjmFinalize", hle_ajm_return_zero),
    entry("Q3dyFuwGn64", "sceAjmModuleRegister", hle_ajm_return_zero),
    entry("Wi7DtlLV+KI", "sceAjmModuleUnregister", hle_ajm_return_zero),
    entry("bkRHEYG6lEM", "sceAjmMemoryRegister", hle_ajm_return_zero),
    entry("pIpGiaYkHkM", "sceAjmMemoryUnregister", hle_ajm_return_zero),
    entry("AxoDrINp4J8", "sceAjmInstanceCreate", hle_ajm_instance_create),
    entry("RbLbuKv8zho", "sceAjmInstanceDestroy", hle_ajm_instance_destroy),
    entry("1t3ixYNXyuc", "sceAjmDecAt9ParseConfigData", hle_ajm_dec_at9_parse_config_data),
    entry("eDFeTyi+G3Y", "sceAjmDecMp3ParseFrame", hle_ajm_dec_mp3_parse_frame),
    entry("MmpF1XsQiHw", "sceAjmBatchInitialize", hle_ajm_batch_initialize),
    entry("7FZsbyVRM4U", "sceAjmBatchJobControl", hle_ajm_batch_job_control),
    entry("Z9NVCesiP0Q", "sceAjmBatchJobRunSplit", hle_ajm_batch_job_run_split),
    entry("3cAg7xN995U", "sceAjmBatchJobStatistics", hle_ajm_batch_job_stats),
    entry("5tOfnaClcqM", "sceAjmBatchStart", hle_ajm_batch_start),
    entry("-qLsfDAywIY", "sceAjmBatchWait", hle_ajm_batch_wait),
    entry("WfAiBW8Wcek", "sceAjmBatchErrorDump", hle_ajm_return_zero),
];

pub fn register(dispatcher: &mut HleDispatcher) {
    dispatcher.register_entries(AJM_ENTRIES);
}
