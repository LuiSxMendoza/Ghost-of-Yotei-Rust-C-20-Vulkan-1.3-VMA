//! Implementacion HLE con estado real y puente WASAPI para `libSceAudioOut2` (18 NIDs en `eboot.bin`).
//!
//! En PS5, `libSceAudioOut2` gestiona usuarios de audio, contextos de mezcla y puertos PCM/objetos
//! (`ContextQueryMemory`, `ContextCreate`, `UserCreate`, `PortCreate`, `ContextPush`, `ContextAdvance`).
//!
//! ### Puente de audio real WASAPI (Fase 12)
//! - Siguiendo `BLK-015`, el envio de muestras PCM al sink WASAPI del host NUNCA ocurre bajo
//!   `Mutex<HleDispatcher>`: `sceAudioOut2ContextPush` valida y copia de forma acotada el bloque
//!   PCM invitado (`ensure_guest_range_readable`), y devuelve un `PendingBlockingOp::AudioOut2Push`
//!   que se ejecuta tras liberar el lock global del despachador.
//! - `AudioOut2Shared` mantiene los hooks del host y telemetria atomica (frames PCM enviados,
//!   bloques no nulos, pico/RMS y formato real detectado: frecuencia, canales, S16LE vs Float32).

use std::collections::BTreeMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use crate::dispatcher::{HleDispatcher, HleRuntimeState, HleStubEntry};
use crate::guest_heap::{ensure_guest_range_readable, ensure_guest_range_writable};
use crate::sync::PendingBlockingOp;

const MODULE: &str = "libSceAudioOut2";
const SCE_OK: u64 = 0;
/// Capacidad nominal de cola en granos (256 muestras a 48 kHz = 5.333 ms por grano).
const AUDIO2_QUEUE_MAX_GRAINS: u32 = 4;
/// Tamano maximo de un bloque PCM copiado por `ContextPush` para evitar lecturas descontroladas (256 KiB).
const AUDIO2_MAX_PUSH_BYTES: usize = 256 * 1024;

/// Callback FFI del host (WASAPI) para recibir bloques PCM fuera de `Mutex<HleDispatcher>`.
pub type AudioOut2PushPcmFn = unsafe extern "C" fn(
    data: *const c_void,
    byte_len: usize,
    sample_rate: u32,
    channels: u32,
    is_float32: u32,
    volume: f32,
    user_ctx: *mut c_void,
);

/// Tabla de hooks del host para el sink WASAPI.
#[derive(Clone, Copy, Default)]
pub struct AudioOut2HostHooks {
    pub push_pcm_fn: Option<AudioOut2PushPcmFn>,
    pub user_ctx: *mut c_void,
}

// Safety: `user_ctx` apunta al objeto `WasapiAudioOut` protegido internamente con mutex/atomicos.
unsafe impl Send for AudioOut2HostHooks {}
unsafe impl Sync for AudioOut2HostHooks {}

impl std::fmt::Debug for AudioOut2HostHooks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AudioOut2HostHooks")
            .field("has_push_fn", &self.push_pcm_fn.is_some())
            .finish()
    }
}

/// Instantanea de telemetria de `libSceAudioOut2` exportable por FFI sin tomar locks globales.
#[derive(Debug, Clone, Copy, Default)]
pub struct AudioOut2Telemetry {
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
}

/// Estado compartido thread-safe de `libSceAudioOut2` accesible fuera de `Mutex<HleDispatcher>`.
#[derive(Debug)]
pub struct AudioOut2Shared {
    hooks: Mutex<AudioOut2HostHooks>,
    pub host_wasapi_active: AtomicBool,
    pub pcm_blocks_received: AtomicU64,
    pub pcm_frames_forwarded: AtomicU64,
    pub pcm_nonzero_blocks: AtomicU64,
    pub pcm_peak_milli: AtomicU32,
    pub pcm_rms_milli: AtomicU32,
    pub last_sample_rate: AtomicU32,
    pub last_channels: AtomicU32,
    pub last_is_float32: AtomicBool,
    pub last_block_bytes: AtomicU32,
}

impl Default for AudioOut2Shared {
    fn default() -> Self {
        Self {
            hooks: Mutex::new(AudioOut2HostHooks::default()),
            host_wasapi_active: AtomicBool::new(false),
            pcm_blocks_received: AtomicU64::new(0),
            pcm_frames_forwarded: AtomicU64::new(0),
            pcm_nonzero_blocks: AtomicU64::new(0),
            pcm_peak_milli: AtomicU32::new(0),
            pcm_rms_milli: AtomicU32::new(0),
            last_sample_rate: AtomicU32::new(48_000),
            last_channels: AtomicU32::new(2),
            last_is_float32: AtomicBool::new(false),
            last_block_bytes: AtomicU32::new(0),
        }
    }
}

impl AudioOut2Shared {
    pub fn set_host_hooks(&self, hooks: AudioOut2HostHooks) {
        let has_fn = hooks.push_pcm_fn.is_some();
        let mut g = self.hooks.lock().unwrap_or_else(|e| e.into_inner());
        *g = hooks;
        self.host_wasapi_active.store(has_fn, Ordering::Release);
    }

    pub fn host_hooks(&self) -> AudioOut2HostHooks {
        *self.hooks.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn telemetry(&self) -> AudioOut2Telemetry {
        AudioOut2Telemetry {
            host_wasapi_active: self.host_wasapi_active.load(Ordering::Acquire),
            pcm_blocks_received: self.pcm_blocks_received.load(Ordering::Relaxed),
            pcm_frames_forwarded: self.pcm_frames_forwarded.load(Ordering::Relaxed),
            pcm_nonzero_blocks: self.pcm_nonzero_blocks.load(Ordering::Relaxed),
            pcm_peak_milli: self.pcm_peak_milli.load(Ordering::Relaxed),
            pcm_rms_milli: self.pcm_rms_milli.load(Ordering::Relaxed),
            last_sample_rate: self.last_sample_rate.load(Ordering::Relaxed),
            last_channels: self.last_channels.load(Ordering::Relaxed),
            last_is_float32: self.last_is_float32.load(Ordering::Relaxed),
            last_block_bytes: self.last_block_bytes.load(Ordering::Relaxed),
        }
    }
}

/// Estadisticas de nivel (pico y RMS en escala 0.0..1.0) de un bloque PCM.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PcmLevelMetrics {
    pub frames: u64,
    pub nonzero_samples: u64,
    pub peak: f32,
    pub rms: f32,
}

/// Analiza un bloque PCM (S16LE o Float32 intercalado) devolviendo frames, muestras no nulas, pico y RMS.
pub fn analyze_pcm_block(bytes: &[u8], channels: u32, is_float32: bool) -> PcmLevelMetrics {
    let ch = channels.max(1) as usize;
    let sample_bytes = if is_float32 { 4usize } else { 2usize };
    let frame_bytes = ch.saturating_mul(sample_bytes);
    if frame_bytes == 0 || bytes.len() < frame_bytes {
        return PcmLevelMetrics::default();
    }
    let frames = bytes.len() / frame_bytes;
    let total_samples = frames.saturating_mul(ch);
    let mut peak = 0.0f32;
    let mut sum_sq = 0.0f64;
    let mut nonzero = 0u64;

    if is_float32 {
        for chunk in bytes[..frames * frame_bytes].chunks_exact(4) {
            let s = f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
            let v = if s.is_finite() { s.clamp(-1.0, 1.0) } else { 0.0 };
            let a = v.abs();
            if a > 1e-6 {
                nonzero += 1;
            }
            if a > peak {
                peak = a;
            }
            sum_sq += f64::from(v) * f64::from(v);
        }
    } else {
        for chunk in bytes[..frames * frame_bytes].chunks_exact(2) {
            let s16 = i16::from_le_bytes([chunk[0], chunk[1]]);
            if s16 != 0 {
                nonzero += 1;
            }
            let v = (f32::from(s16) / 32768.0).clamp(-1.0, 1.0);
            let a = v.abs();
            if a > peak {
                peak = a;
            }
            sum_sq += f64::from(v) * f64::from(v);
        }
    }

    let rms = if total_samples > 0 {
        (sum_sq / (total_samples as f64)).sqrt() as f32
    } else {
        0.0
    };
    PcmLevelMetrics {
        frames: frames as u64,
        nonzero_samples: nonzero,
        peak,
        rms,
    }
}

/// Trabajo diferido de envio PCM hacia WASAPI ejecutado FUERA de `Mutex<HleDispatcher>`.
#[derive(Debug)]
pub struct AudioOut2PushJob {
    pub shared: Arc<AudioOut2Shared>,
    pub pcm_bytes: Vec<u8>,
    pub sample_rate: u32,
    pub channels: u32,
    pub is_float32: bool,
    pub volume: f32,
}

impl AudioOut2PushJob {
    /// Analiza el bloque PCM, actualiza la telemetria atomica y lo reenvia al sink WASAPI del host.
    pub fn execute(self) -> u64 {
        let metrics = analyze_pcm_block(&self.pcm_bytes, self.channels, self.is_float32);
        self.shared
            .pcm_blocks_received
            .fetch_add(1, Ordering::Relaxed);
        self.shared
            .pcm_frames_forwarded
            .fetch_add(metrics.frames, Ordering::Relaxed);
        self.shared
            .last_sample_rate
            .store(self.sample_rate, Ordering::Relaxed);
        self.shared
            .last_channels
            .store(self.channels, Ordering::Relaxed);
        self.shared
            .last_is_float32
            .store(self.is_float32, Ordering::Relaxed);
        self.shared
            .last_block_bytes
            .store(self.pcm_bytes.len().min(u32::MAX as usize) as u32, Ordering::Relaxed);

        if metrics.nonzero_samples > 0 {
            self.shared
                .pcm_nonzero_blocks
                .fetch_add(1, Ordering::Relaxed);
            let peak_milli = (metrics.peak * 1000.0).round() as u32;
            let rms_milli = (metrics.rms * 1000.0).round() as u32;
            self.shared
                .pcm_peak_milli
                .fetch_max(peak_milli, Ordering::Relaxed);
            self.shared
                .pcm_rms_milli
                .store(rms_milli, Ordering::Relaxed);
        }

        let hooks = self.shared.host_hooks();
        if let Some(push_fn) = hooks.push_pcm_fn {
            if !self.pcm_bytes.is_empty() {
                unsafe {
                    push_fn(
                        self.pcm_bytes.as_ptr() as *const c_void,
                        self.pcm_bytes.len(),
                        self.sample_rate,
                        self.channels,
                        u32::from(self.is_float32),
                        self.volume,
                        hooks.user_ctx,
                    );
                }
            }
        }
        SCE_OK
    }
}

/// Estado persistente de `libSceAudioOut2` (protegido por su propio `Mutex` fuera de `HleDispatcher`).
#[derive(Debug, Default)]
pub struct AudioOut2State {
    pub initialized: bool,
    /// Asignador de handles disjunto para `libSceAudioOut2` (`0x4000_0001..=0x4FFF_FFFF`).
    pub next_handle: u32,
    pub shared: Arc<AudioOut2Shared>,
    pub contexts: BTreeMap<u32, AudioOut2Context>,
    pub users: BTreeMap<u32, AudioOut2User>,
    pub ports: BTreeMap<u32, AudioOut2Port>,
    pub contexts_created_total: u64,
    pub ports_created_total: u64,
    pub pushes_total: u64,
    pub advances_total: u64,
    pub speaker_queries_total: u64,
    /// Fase 13: acumulador de mezcla estereo por grano para combinar todos los puertos
    /// entregados en `PortSetAttributes` antes de enviar un unico bloque en `ContextAdvance`.
    pub grain_mix_stereo: Vec<f32>,
    pub grain_mix_frames: usize,
    pub grain_mix_sample_rate: u32,
    pub grain_mix_ports: u32,
}

impl AudioOut2State {
    /// Asigna un handle unico en el rango exclusivo `0x4000_0001..=0x4FFF_FFFF`
    /// (disjunto de `HleRuntimeState::next_handle` y de `AjmState`).
    pub fn alloc_handle(&mut self) -> u32 {
        if self.next_handle < 0x4000_0001 || self.next_handle >= 0x4FFF_FFFF {
            self.next_handle = 0x4000_0001;
        }
        let h = self.next_handle;
        self.next_handle = self.next_handle.wrapping_add(1);
        h
    }
    /// Mezcla un bloque PCM (S16LE o Float32, 1..N canales) dentro del grano estereo actual.
    pub fn mix_port_pcm(
        &mut self,
        bytes: &[u8],
        sample_rate: u32,
        channels: u32,
        is_float32: bool,
        volume: f32,
    ) {
        let ch = channels.clamp(1, 16) as usize;
        let sample_bytes = if is_float32 { 4usize } else { 2usize };
        let frame_bytes = ch.saturating_mul(sample_bytes);
        if frame_bytes == 0 || bytes.len() < frame_bytes {
            return;
        }
        let frames = (bytes.len() / frame_bytes).min(4096);
        if frames == 0 {
            return;
        }
        let vol = if volume.is_finite() {
            volume.clamp(0.0, 2.0)
        } else {
            1.0
        };
        if self.grain_mix_stereo.len() < frames * 2 {
            self.grain_mix_stereo.resize(frames * 2, 0.0);
        }
        for f in 0..frames {
            let base = f * frame_bytes;
            let mut ch_s = [0.0f32; 16];
            if is_float32 {
                for c in 0..ch {
                    let off = base + c * 4;
                    let s = f32::from_le_bytes([
                        bytes[off],
                        bytes[off + 1],
                        bytes[off + 2],
                        bytes[off + 3],
                    ]);
                    ch_s[c] = if s.is_finite() { s * vol } else { 0.0 };
                }
            } else {
                for c in 0..ch {
                    let off = base + c * 2;
                    let s16 = i16::from_le_bytes([bytes[off], bytes[off + 1]]);
                    ch_s[c] = (f32::from(s16) / 32768.0) * vol;
                }
            }
            let (l, r) = match ch {
                1 => (ch_s[0], ch_s[0]),
                2 => (ch_s[0], ch_s[1]),
                6 => (
                    ch_s[0] + 0.70710678 * ch_s[2] + 0.70710678 * ch_s[4],
                    ch_s[1] + 0.70710678 * ch_s[2] + 0.70710678 * ch_s[5],
                ),
                c if c >= 8 => (
                    ch_s[0] + 0.70710678 * ch_s[2] + 0.5 * (ch_s[4] + ch_s[6]),
                    ch_s[1] + 0.70710678 * ch_s[2] + 0.5 * (ch_s[5] + ch_s[7]),
                ),
                _ => {
                    let mut l = ch_s[0];
                    let mut r = ch_s[1];
                    for c in 2..ch {
                        if (c & 1) == 0 {
                            l += 0.5 * ch_s[c];
                        } else {
                            r += 0.5 * ch_s[c];
                        }
                    }
                    (l, r)
                }
            };
            self.grain_mix_stereo[f * 2] += l;
            self.grain_mix_stereo[f * 2 + 1] += r;
        }
        self.grain_mix_frames = self.grain_mix_frames.max(frames);
        self.grain_mix_sample_rate = sample_rate.max(8_000);
        self.grain_mix_ports = self.grain_mix_ports.saturating_add(1);
    }

    /// Extrae el grano estereo mezclado como bytes Float32 intercalados y reinicia el acumulador.
    pub fn take_mixed_grain_job(&mut self) -> Option<AudioOut2PushJob> {
        if self.grain_mix_ports == 0 || self.grain_mix_frames == 0 {
            return None;
        }
        let frames = self.grain_mix_frames;
        let sr = if self.grain_mix_sample_rate >= 8_000 {
            self.grain_mix_sample_rate
        } else {
            48_000
        };
        let mut pcm_bytes = Vec::with_capacity(frames * 2 * 4);
        for &s in &self.grain_mix_stereo[..frames * 2] {
            let clamped = if s.is_finite() { s.clamp(-1.0, 1.0) } else { 0.0 };
            pcm_bytes.extend_from_slice(&clamped.to_le_bytes());
        }
        self.grain_mix_stereo[..frames * 2].fill(0.0);
        self.grain_mix_frames = 0;
        self.grain_mix_ports = 0;
        Some(AudioOut2PushJob {
            shared: Arc::clone(&self.shared),
            pcm_bytes,
            sample_rate: sr,
            channels: 2,
            is_float32: true,
            volume: 1.0,
        })
    }
}

#[derive(Debug, Clone)]
pub struct AudioOut2Context {
    pub handle: u32,
    pub sample_rate: u32,
    pub grain_samples: u32,
    /// Profundidad nominal de cola en granos (`SceAudioOut2ContextParam+0x0c`, 1..=32).
    pub queue_depth: u32,
    /// Instante de referencia del drenaje FIFO activo (evita deriva acumulada a 48 kHz).
    pub drain_origin: Instant,
    /// Granos drenados desde `drain_origin` durante la rafaga activa actual.
    pub drained_from_origin: u64,
    /// Granos actualmente encolados en hardware (`0..=queue_depth`).
    pub queued_grains: u32,
    /// Granos enviados por el motor mediante `sceAudioOut2ContextAdvance`.
    pub advances: u64,
}

impl Default for AudioOut2Context {
    fn default() -> Self {
        Self {
            handle: 0,
            sample_rate: 48_000,
            grain_samples: 256,
            queue_depth: AUDIO2_QUEUE_MAX_GRAINS,
            drain_origin: Instant::now(),
            drained_from_origin: 0,
            queued_grains: 0,
            advances: 0,
        }
    }
}

impl AudioOut2Context {
    /// Actualiza el drenaje FIFO segun el reloj hardware real de `sample_rate / grain_samples`
    /// (48 kHz / 256 muestras = 187.5 granos/s exactos) sin acumular credito cuando la cola
    /// esta vacia.
    pub fn update_drain(&mut self, now: Instant) {
        if self.queued_grains == 0 {
            self.drain_origin = now;
            self.drained_from_origin = 0;
            return;
        }
        let sr = u128::from(self.sample_rate.max(8_000));
        let grain = u128::from(self.grain_samples.max(64));
        let elapsed_ns = now.saturating_duration_since(self.drain_origin).as_nanos();
        let total_due = (elapsed_ns.saturating_mul(sr)) / (1_000_000_000u128.saturating_mul(grain));
        let delta = total_due.saturating_sub(u128::from(self.drained_from_origin));
        if delta == 0 {
            return;
        }
        if delta >= u128::from(self.queued_grains) {
            self.queued_grains = 0;
            self.drain_origin = now;
            self.drained_from_origin = 0;
        } else {
            self.queued_grains = self.queued_grains.saturating_sub(delta as u32);
            self.drained_from_origin = self.drained_from_origin.saturating_add(delta as u64);
        }
    }

    /// Registra la entrada de 1 grano via `sceAudioOut2ContextAdvance`.
    pub fn enqueue_grain(&mut self, now: Instant) {
        self.update_drain(now);
        if self.queued_grains == 0 {
            self.drain_origin = now;
            self.drained_from_origin = 0;
        }
        let cap = self.queue_depth.clamp(1, 32);
        self.queued_grains = self.queued_grains.saturating_add(1).min(cap);
        self.advances = self.advances.saturating_add(1);
    }

    /// Devuelve `(queued, available)` segun el contrato PS5 de `sceAudioOut2ContextGetQueueLevel`
    /// verificado en `eboot.bin` (`0x344980`, `0x340bc4`, `0x3410b5`): `*outAvailable` es el numero
    /// de huecos libres en cola (`queue_depth - queued`), nunca un contador monotono infinito.
    /// Al crearse (`advances == 0`), devuelve `(0, 1)` para arrancar suavemente `NCA::PumpThread`.
    pub fn queue_level(&mut self, now: Instant) -> (u32, u32) {
        self.update_drain(now);
        if self.advances == 0 {
            return (0, 1);
        }
        let cap = self.queue_depth.clamp(1, 32);
        let queued = self.queued_grains.min(cap);
        let available = cap.saturating_sub(queued);
        (queued, available)
    }
}

#[derive(Debug, Clone, Default)]
pub struct AudioOut2User {
    pub handle: u32,
    pub user_id: i32,
}

#[derive(Debug, Clone, Default)]
pub struct AudioOut2Port {
    pub handle: u32,
    pub context_or_user: u32,
    pub channels: u32,
    pub sample_rate: u32,
    pub is_float32: bool,
    pub grain_samples: u32,
    pub volume: f32,
}

/// Deduce `(channels, is_float32)` a partir de `SceAudioOut2DataFormat` (SDK PS5).
/// Soporta tanto el enumerado compacto (`0..=8`) como la codificacion real de PS5 SDK 9.04:
/// - `0x100` = FLOAT_MONO (1 ch), `0x200` = FLOAT_STEREO (2 ch),
/// - `0x800` = FLOAT_8CH (8 ch), `0x880` = FLOAT_8CH_STD (8 ch),
/// - `0xC00` = FLOAT_7_1_4 (12 ch), y variantes S16 (`(fmt & 0x1) != 0`).
pub fn decode_audio_out2_format(fmt: u32) -> (u32, bool) {
    if fmt >= 0x100 {
        let ch = ((fmt >> 8) & 0x1F).clamp(1, 16);
        let is_float32 = (fmt & 0x1) == 0;
        return (ch, is_float32);
    }
    match fmt {
        0 => (1, false),
        1 => (2, false),
        2 | 6 => (8, false),
        3 => (1, true),
        4 => (2, true),
        5 | 7 => (8, true),
        8 => (12, true),
        _ => (2, true),
    }
}

const AUDIO2_INITIAL_USER_ID: i32 = 0x1000_0001;

/// `sceAudioOut2Initialize()`.
fn audio2_initialize_inner(audio: &mut AudioOut2State, _args: &[u64]) -> (u64, Option<AudioOut2PushJob>) {
    audio.initialized = true;
    (SCE_OK, None)
}

/// `sceAudioOut2ContextQueryMemory(const SceAudioOut2ContextParam *param, size_t *outSize)`.
/// Firma PS5 verificada en `eboot.bin` (`0x342c79`, `0x344a90`): el segundo parametro es un unico
/// `uint64_t*` (`size_t`) de 8 bytes ubicado en pila justo antes de `SceAudioOut2ContextParam`.
fn audio2_context_query_memory_inner(_audio: &mut AudioOut2State, args: &[u64]) -> (u64, Option<AudioOut2PushJob>) {
    let out_ptr = if ensure_guest_range_writable(args.get(1).copied().unwrap_or(0), 8) {
        args[1]
    } else if ensure_guest_range_writable(args.first().copied().unwrap_or(0), 8) {
        args[0]
    } else {
        0
    };
    if out_ptr != 0 {
        unsafe {
            std::ptr::write_unaligned(out_ptr as usize as *mut u64, 64 * 1024);
        }
    }
    (SCE_OK, None)
}

/// `sceAudioOut2ContextCreate(const SceAudioOut2ContextParam *param, void *mem, size_t size, SceAudioOut2ContextHandle *outHandle)`.
fn audio2_context_create_inner(audio: &mut AudioOut2State, args: &[u64]) -> (u64, Option<AudioOut2PushJob>) {
    let handle = audio.alloc_handle();
    let param_ptr = args.first().copied().unwrap_or(0);
    let mut queue_depth = AUDIO2_QUEUE_MAX_GRAINS;
    if param_ptr >= 0x10000 && ensure_guest_range_readable(param_ptr, 24) {
        // Layout verificado en `eboot.bin` (`0x342c55..0x342c60`): `param+0x0c` contiene `queueDepth` (`[obj+0x70]`).
        let raw_depth = unsafe { std::ptr::read_unaligned((param_ptr + 0x0c) as usize as *const u32) };
        if (1..=32).contains(&raw_depth) {
            queue_depth = raw_depth;
        }
    }
    audio.initialized = true;
    audio.contexts_created_total = audio.contexts_created_total.saturating_add(1);
    audio.contexts.insert(
        handle,
        AudioOut2Context {
            handle,
            sample_rate: 48_000,
            grain_samples: 256,
            queue_depth,
            drain_origin: Instant::now(),
            drained_from_origin: 0,
            queued_grains: 0,
            advances: 0,
        },
    );
    let arg3 = args.get(3).copied().unwrap_or(0);
    if ensure_guest_range_writable(arg3, 8) {
        unsafe {
            std::ptr::write_unaligned(arg3 as usize as *mut u64, u64::from(handle));
        }
    } else if arg3 == 0 && ensure_guest_range_writable(args.get(1).copied().unwrap_or(0), 4) {
        unsafe {
            std::ptr::write_unaligned(args[1] as usize as *mut u32, handle);
        }
    }
    (SCE_OK, None)
}

/// `sceAudioOut2ContextDestroy(SceAudioOut2ContextHandle handle)`.
fn audio2_context_destroy_inner(audio: &mut AudioOut2State, args: &[u64]) -> (u64, Option<AudioOut2PushJob>) {
    let handle = args.first().copied().unwrap_or(0) as u32;
    audio.contexts.remove(&handle);
    (SCE_OK, None)
}

/// `sceAudioOut2ContextSetAttributes(handle, attrs, numAttrs)`.
fn audio2_context_set_attributes_inner(_audio: &mut AudioOut2State, _args: &[u64]) -> (u64, Option<AudioOut2PushJob>) {
    (SCE_OK, None)
}

/// `sceAudioOut2ContextPush(handle, const SceAudioOut2ContextPushData *data, uint32_t numData)` (`aII9h5nli9U`).
///
/// Inspecciona de forma segura los descriptores `SceAudioOut2ContextPushData` (puerto, puntero PCM,
/// tamano) y devuelve un `AudioOut2PushJob` para reenviar el bloque PCM a WASAPI fuera de todo mutex.
fn audio2_context_push_inner(audio: &mut AudioOut2State, args: &[u64]) -> (u64, Option<AudioOut2PushJob>) {
    audio.pushes_total = audio.pushes_total.saturating_add(1);
    let ctx_handle = args.first().copied().unwrap_or(0) as u32;
    let push_ptr = args.get(1).copied().unwrap_or(0);
    let num_data = (args.get(2).copied().unwrap_or(1) as usize).clamp(1, 8);
    let mut pending_job = None;

    let (ctx_sr, ctx_grain) = audio
        .contexts
        .get(&ctx_handle)
        .map(|c| (c.sample_rate, c.grain_samples))
        .unwrap_or((48_000, 256));

    // Extraer el primer bloque PCM legible de los descriptores de `ContextPush`.
    // En PS5 SDK, `SceAudioOut2ContextPushData` puede ser `{ u64 portHandle, const void *data, size_t size }`
    // (24 B) o un puntero directo a buffer PCM si `push_ptr` no contiene un puntero interior valido.
    if push_ptr >= 0x10000 {
        let mut extracted: Option<(Vec<u8>, u32, u32, bool, f32)> = None;
        if ensure_guest_range_readable(push_ptr, num_data.saturating_mul(24).max(24)) {
            for i in 0..num_data {
                let base = push_ptr.saturating_add((i as u64) * 24);
                let (w0, w1, w2) = unsafe {
                    let p = base as usize as *const u64;
                    (
                        std::ptr::read_unaligned(p),
                        std::ptr::read_unaligned(p.add(1)),
                        std::ptr::read_unaligned(p.add(2)),
                    )
                };
                // Caso A: { port_handle (w0), pcm_ptr (w1), byte_len (w2) }
                if w1 >= 0x10000 && w2 >= 64 && (w2 as usize) <= AUDIO2_MAX_PUSH_BYTES {
                    let len = w2 as usize;
                    if ensure_guest_range_readable(w1, len) {
                        let port = audio.ports.get(&(w0 as u32));
                        let channels = port.map(|p| p.channels).unwrap_or(2).max(1);
                        let is_f32 = port.map(|p| p.is_float32).unwrap_or(true);
                        let sr = port.map(|p| p.sample_rate).unwrap_or(ctx_sr).max(8_000);
                        let vol = port.map(|p| p.volume).unwrap_or(1.0);
                        let mut buf = vec![0u8; len];
                        unsafe {
                            std::ptr::copy_nonoverlapping(w1 as usize as *const u8, buf.as_mut_ptr(), len);
                        }
                        extracted = Some((buf, sr, channels, is_f32, vol));
                        break;
                    }
                }
                // Caso B: { pcm_ptr (w0), byte_len (w1) } (layout compacto 16B)
                if w0 >= 0x10000 && w1 >= 64 && (w1 as usize) <= AUDIO2_MAX_PUSH_BYTES {
                    let len = w1 as usize;
                    if ensure_guest_range_readable(w0, len) {
                        let mut buf = vec![0u8; len];
                        unsafe {
                            std::ptr::copy_nonoverlapping(w0 as usize as *const u8, buf.as_mut_ptr(), len);
                        }
                        let expected_f32 = (ctx_grain as usize) * 2 * 4;
                        let is_f32 = len >= expected_f32;
                        extracted = Some((buf, ctx_sr, 2, is_f32, 1.0));
                        break;
                    }
                }
            }
        }

        // Caso C: `push_ptr` apunta directamente a un grano PCM (256 frames estereo S16 o Float32).
        if extracted.is_none() {
            let default_bytes = (ctx_grain as usize).saturating_mul(2 * 4).min(AUDIO2_MAX_PUSH_BYTES);
            if default_bytes >= 64 && ensure_guest_range_readable(push_ptr, default_bytes) {
                let mut buf = vec![0u8; default_bytes];
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        push_ptr as usize as *const u8,
                        buf.as_mut_ptr(),
                        default_bytes,
                    );
                }
                // Heuristica segura: si los floats estan en [-2.0, 2.0] y no son NaN, tratar como float32;
                // de lo contrario S16LE.
                let looks_f32 = buf.chunks_exact(4).take(32).all(|c| {
                    let f = f32::from_le_bytes([c[0], c[1], c[2], c[3]]);
                    f.is_finite() && f.abs() <= 4.0
                });
                extracted = Some((buf, ctx_sr, 2, looks_f32, 1.0));
            }
        }

        if let Some((pcm_bytes, sample_rate, channels, is_float32, volume)) = extracted {
            pending_job = Some(AudioOut2PushJob {
                shared: Arc::clone(&audio.shared),
                pcm_bytes,
                sample_rate,
                channels,
                is_float32,
                volume,
            });
        }
    }
    (SCE_OK, pending_job)
}

/// `sceAudioOut2ContextAdvance(handle, const SceAudioOut2Data *data, uint32_t numData)`.
/// En PS5 SDK, `SceAudioOut2Data` ocupa 16 bytes: `{ SceAudioOut2PortHandle handle (u64), const void *data }`
/// (el tamano del bloque es 1 grano del puerto/contexto: `grain_samples * channels * sample_bytes`).
/// Si el puntero `data` es legible, copia el grano PCM y lo reenvia a WASAPI fuera de todo mutex.
fn audio2_context_advance_inner(audio: &mut AudioOut2State, args: &[u64]) -> (u64, Option<AudioOut2PushJob>) {
    let handle = args.first().copied().unwrap_or(0) as u32;
    audio.advances_total = audio.advances_total.saturating_add(1);
    let now = Instant::now();
    let (ctx_sr, ctx_grain) = if let Some(ctx) = audio.contexts.get_mut(&handle) {
        ctx.enqueue_grain(now);
        (ctx.sample_rate, ctx.grain_samples)
    } else {
        (48_000, 256)
    };
    let data_ptr = args.get(1).copied().unwrap_or(0);
    let num_data = (args.get(2).copied().unwrap_or(1) as usize).clamp(1, 16);
    if data_ptr >= 0x10000 && ensure_guest_range_readable(data_ptr, num_data.saturating_mul(16)) {
        // Recorremos los puertos empujados en este grano; mezclamos/elegimos el primer bloque con senal
        // (o el primero legible si todos son silencio) para reenviarlo a WASAPI.
        let mut best: Option<(Vec<u8>, u32, u32, bool, f32, bool)> = None;
        for i in 0..num_data {
            let entry_ptr = data_ptr.saturating_add((i as u64) * 16);
            let (w0, w1) = unsafe {
                let p = entry_ptr as usize as *const u64;
                (std::ptr::read_unaligned(p), std::ptr::read_unaligned(p.add(1)))
            };
            if w1 < 0x10000 || w1 >= 0x0000_8000_0000_0000 {
                continue;
            }
            let port_handle = w0 as u32;
            let (sr, channels, is_f32, grain, vol) = audio
                .ports
                .get(&port_handle)
                .map(|p| {
                    (
                        p.sample_rate.max(8_000),
                        p.channels.max(1),
                        p.is_float32,
                        p.grain_samples.max(64),
                        p.volume,
                    )
                })
                .unwrap_or((ctx_sr, 2, true, ctx_grain, 1.0));
            let sample_bytes = if is_f32 { 4usize } else { 2usize };
            let byte_len = (grain as usize)
                .saturating_mul(channels as usize)
                .saturating_mul(sample_bytes)
                .min(AUDIO2_MAX_PUSH_BYTES);
            if byte_len >= 64 && ensure_guest_range_readable(w1, byte_len) {
                let mut buf = vec![0u8; byte_len];
                unsafe {
                    std::ptr::copy_nonoverlapping(w1 as usize as *const u8, buf.as_mut_ptr(), byte_len);
                }
                let has_nz = buf.iter().any(|&b| b != 0);
                let should_take = match &best {
                    None => true,
                    Some((_, _, _, _, _, prev_nz)) => !*prev_nz && has_nz,
                };
                if should_take {
                    best = Some((buf, sr, channels, is_f32, vol, has_nz));
                    if has_nz {
                        break;
                    }
                }
            }
        }
        if let Some((pcm_bytes, sample_rate, channels, is_float32, volume, _)) = best {
            audio.mix_port_pcm(&pcm_bytes, sample_rate, channels, is_float32, volume);
        }
    }
    (SCE_OK, audio.take_mixed_grain_job())
}

/// `sceAudioOut2UserCreate(SceUserServiceUserId userId, SceAudioOut2UserHandle *outHandle)`.
fn audio2_user_create_inner(audio: &mut AudioOut2State, args: &[u64]) -> (u64, Option<AudioOut2PushJob>) {
    let handle = audio.alloc_handle();
    audio.users.insert(
        handle,
        AudioOut2User {
            handle,
            user_id: AUDIO2_INITIAL_USER_ID,
        },
    );
    let out_ptr = args.get(1).copied().unwrap_or(0);
    if ensure_guest_range_writable(out_ptr, 8) {
        unsafe {
            std::ptr::write_unaligned(out_ptr as usize as *mut u64, u64::from(handle));
        }
    } else if ensure_guest_range_writable(out_ptr, 4) {
        unsafe {
            std::ptr::write_unaligned(out_ptr as usize as *mut u32, handle);
        }
    }
    (SCE_OK, None)
}

/// `sceAudioOut2UserDestroy(SceAudioOut2UserHandle handle)`.
fn audio2_user_destroy_inner(audio: &mut AudioOut2State, args: &[u64]) -> (u64, Option<AudioOut2PushJob>) {
    let handle = args.first().copied().unwrap_or(0) as u32;
    audio.users.remove(&handle);
    (SCE_OK, None)
}

/// `sceAudioOut2PortCreate(userOrCtx, const SceAudioOut2PortParam *param, SceAudioOut2PortHandle *outHandle)`.
fn audio2_port_create_inner(audio: &mut AudioOut2State, args: &[u64]) -> (u64, Option<AudioOut2PushJob>) {
    let owner = args.first().copied().unwrap_or(0) as u32;
    let param_ptr = args.get(1).copied().unwrap_or(0);
    let handle = audio.alloc_handle();

    let mut channels = 2u32;
    let mut is_float32 = true;
    let mut sample_rate = 48_000u32;
    let mut grain_samples = 256u32;
    if param_ptr >= 0x10000 && ensure_guest_range_readable(param_ptr, 16) {
        unsafe {
            let p = param_ptr as usize as *const u32;
            let data_fmt = std::ptr::read_unaligned(p.add(1));
            let w2 = std::ptr::read_unaligned(p.add(2));
            if data_fmt <= 8 || (data_fmt >= 0x100 && data_fmt <= 0x10FF) {
                let (ch, f32_flag) = decode_audio_out2_format(data_fmt);
                channels = ch;
                is_float32 = f32_flag;
            }
            // En PS5 SDK 9.04 `w[2]` es `sampleRate` (p. ej. 48000 = 0xBB80); en tests/layouts
            // compactos antiguos puede venir `grainSamples` (64..=4096).
            if (8_000..=192_000).contains(&w2) {
                sample_rate = w2;
            } else if (64..=4096).contains(&w2) {
                grain_samples = w2;
            }
        }
    }

    audio.ports_created_total = audio.ports_created_total.saturating_add(1);
    audio.ports.insert(
        handle,
        AudioOut2Port {
            handle,
            context_or_user: owner,
            channels,
            sample_rate,
            is_float32,
            grain_samples,
            volume: 1.0,
        },
    );
    // En PS5 `PortCreate(user, param, outPort)` escribe el handle de 64 bits en `args[2]`.
    let out_ptr = args.get(2).copied().unwrap_or(0);
    if ensure_guest_range_writable(out_ptr, 8) {
        unsafe {
            std::ptr::write_unaligned(out_ptr as usize as *mut u64, u64::from(handle));
        }
    } else if ensure_guest_range_writable(out_ptr, 4) {
        unsafe {
            std::ptr::write_unaligned(out_ptr as usize as *mut u32, handle);
        }
    }
    (SCE_OK, None)
}

/// `sceAudioOut2PortDestroy(SceAudioOut2PortHandle handle)`.
fn audio2_port_destroy_inner(audio: &mut AudioOut2State, args: &[u64]) -> (u64, Option<AudioOut2PushJob>) {
    let handle = args.first().copied().unwrap_or(0) as u32;
    audio.ports.remove(&handle);
    (SCE_OK, None)
}

/// `sceAudioOut2PortSetAttributes(port, const SceAudioOut2Attribute *attrs, size_t numAttrs)`.
///
/// En PS5 SDK, `SceAudioOut2Attribute` ocupa 24 bytes: `{ u32 attrId, u32 pad, const void* value, size_t valueSize }`.
/// Los atributos de datos PCM apuntan a buffers de 256..16384 bytes (p. ej. 256 frames * 2..8 ch * 4 B).
fn audio2_port_set_attributes_inner(audio: &mut AudioOut2State, args: &[u64]) -> (u64, Option<AudioOut2PushJob>) {
    let port_handle = args.first().copied().unwrap_or(0) as u32;
    let attrs_ptr = args.get(1).copied().unwrap_or(0);
    let num_attrs = (args.get(2).copied().unwrap_or(0) as usize).min(16);
    if attrs_ptr < 0x10000 || num_attrs == 0 {
        return (SCE_OK, None);
    }
    if !ensure_guest_range_readable(attrs_ptr, num_attrs.saturating_mul(24)) {
        return (SCE_OK, None);
    }

    let (channels, sample_rate, is_float32, volume) = audio
        .ports
        .get(&port_handle)
        .map(|p| (p.channels.max(1), p.sample_rate.max(8_000), p.is_float32, p.volume))
        .unwrap_or((2, 48_000, true, 1.0));

    for i in 0..num_attrs {
        let entry_ptr = attrs_ptr.saturating_add((i as u64) * 24);
        let (attr_id, val_ptr, val_size) = unsafe {
            let p = entry_ptr as usize as *const u64;
            (
                (std::ptr::read_unaligned(p) & 0xFFFF_FFFF) as u32,
                std::ptr::read_unaligned(p.add(1)),
                std::ptr::read_unaligned(p.add(2)),
            )
        };
        // Atributos de volumen/ganancia (4 bytes float32) actualizan el volumen del puerto.
        if val_size == 4 && val_ptr >= 0x10000 && ensure_guest_range_readable(val_ptr, 4) {
            let v = unsafe { std::ptr::read_unaligned(val_ptr as usize as *const f32) };
            if v.is_finite() && (0.0..=2.0).contains(&v) && (attr_id == 0x20 || attr_id == 0x21) {
                if let Some(port) = audio.ports.get_mut(&port_handle) {
                    port.volume = v;
                }
            }
        }
        // Un bloque PCM real en `PortSetAttributes` puede venir como:
        // 1) Directo: `val_size >= 256` (buffer PCM completo)
        // 2) Indirecto 8 B (`const void*` al grano PCM del puerto)
        // 3) Indirecto 16 B (`{ const void* ptr, size_t size }` o `{ size_t size, const void* ptr }`)
        let grain_bytes = (audio
            .ports
            .get(&port_handle)
            .map(|p| p.grain_samples)
            .unwrap_or(256)
            .max(64) as usize)
            .saturating_mul(channels as usize)
            .saturating_mul(if is_float32 { 4usize } else { 2usize })
            .min(AUDIO2_MAX_PUSH_BYTES);

        let mut pcm_src: Option<(u64, usize)> = None;
        if val_ptr >= 0x10000 && val_size >= 256 && (val_size as usize) <= AUDIO2_MAX_PUSH_BYTES {
            pcm_src = Some((val_ptr, val_size as usize));
        } else if attr_id == 0 && val_ptr >= 0x10000 && val_size == 8 && ensure_guest_range_readable(val_ptr, 8) {
            let inner_ptr = unsafe { std::ptr::read_unaligned(val_ptr as usize as *const u64) };
            if inner_ptr >= 0x10000 && inner_ptr < 0x0000_8000_0000_0000 && grain_bytes >= 64 {
                pcm_src = Some((inner_ptr, grain_bytes));
            }
        } else if val_ptr >= 0x10000 && val_size == 16 && ensure_guest_range_readable(val_ptr, 16) {
            let (a, b) = unsafe {
                let p = val_ptr as usize as *const u64;
                (std::ptr::read_unaligned(p), std::ptr::read_unaligned(p.add(1)))
            };
            if a >= 0x10000 && a < 0x0000_8000_0000_0000 && b >= 64 && (b as usize) <= AUDIO2_MAX_PUSH_BYTES {
                pcm_src = Some((a, b as usize));
            } else if b >= 0x10000 && b < 0x0000_8000_0000_0000 && a >= 64 && (a as usize) <= AUDIO2_MAX_PUSH_BYTES {
                pcm_src = Some((b, a as usize));
            }
        }

        if let Some((src_ptr, len)) = pcm_src {
            if ensure_guest_range_readable(src_ptr, len) {
                let mut buf = vec![0u8; len];
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        src_ptr as usize as *const u8,
                        buf.as_mut_ptr(),
                        len,
                    );
                }
                // Si el tamano es multiplo de 4 y los valores parecen floats normalizados,
                // respetamos `is_float32`; si no, deducimos S16LE.
                let looks_f32 = is_float32
                    && len % 4 == 0
                    && buf.chunks_exact(4).take(16).all(|c| {
                        let f = f32::from_le_bytes([c[0], c[1], c[2], c[3]]);
                        f.is_finite() && f.abs() <= 4.0
                    });
                // Fase 13: acumular en el mezclador de grano en lugar de empujar 1 bloque por
                // puerto directamente a WASAPI (evita saturar 6x el ring buffer de 48 kHz).
                audio.mix_port_pcm(
                    &buf,
                    sample_rate,
                    channels,
                    looks_f32,
                    volume,
                );
                break;
            }
        }
    }
    (SCE_OK, None)
}

/// `sceAudioOut2PortGetState(port, SceAudioOut2PortState *state)`.
/// Layout PS5 verificado en `eboot.bin` (`0x344ba8..0x344bd8`):
/// - `+0x00 (u16)`: `output` (`1 = SCE_AUDIO_OUT2_STATE_OUTPUT_CONNECTED_PRIMARY`)
/// - `+0x02 (u8) `: `channel` (`2` canales estereo; `0x344bcc` hace `movzx eax, byte ptr [rbp-0x6e]`)
/// - `+0x04 (i16)`: `volume` (`100`)
/// - `+0x06 (u16)`: `flag` (`0`)
fn audio2_port_get_state_inner(_audio: &mut AudioOut2State, args: &[u64]) -> (u64, Option<AudioOut2PushJob>) {
    let out_state = args.get(1).copied().unwrap_or(0);
    if ensure_guest_range_writable(out_state, 24) {
        unsafe {
            let base = out_state as usize as *mut u8;
            std::ptr::write_bytes(base, 0, 24);
            std::ptr::write_unaligned(base.add(0) as *mut u16, 1);
            *base.add(2) = 2; // channel = 2 (stereo conectado)
            std::ptr::write_unaligned(base.add(4) as *mut i16, 100);
            std::ptr::write_unaligned(base.add(6) as *mut u16, 0);
        }
    }
    (SCE_OK, None)
}

/// `sceAudioOut2GetSpeakerInfo(user, SceAudioOut2SpeakerInfo *info)`.
fn audio2_get_speaker_info_inner(audio: &mut AudioOut2State, args: &[u64]) -> (u64, Option<AudioOut2PushJob>) {
    audio.speaker_queries_total = audio.speaker_queries_total.saturating_add(1);
    let out_info = if ensure_guest_range_writable(args.get(1).copied().unwrap_or(0), 64) {
        args[1]
    } else if ensure_guest_range_writable(args.first().copied().unwrap_or(0), 64) {
        args[0]
    } else {
        0
    };
    if out_info != 0 {
        unsafe {
            let base = out_info as usize as *mut u8;
            std::ptr::write_bytes(base, 0, 64);
            // Configuracion estereo estandar (2 canales activos, 48 kHz).
            std::ptr::write_unaligned(base.add(0) as *mut u32, 2);
            std::ptr::write_unaligned(base.add(4) as *mut u32, 48_000);
        }
    }
    (SCE_OK, None)
}

/// `sceAudioOut2ContextGetQueueLevel(ctx, uint32_t *outQueued, uint32_t *outAvailable)` (`R7d0F1g2qsU`).
fn audio2_context_get_queue_level_inner(audio: &mut AudioOut2State, args: &[u64]) -> (u64, Option<AudioOut2PushJob>) {
    let handle = args.first().copied().unwrap_or(0) as u32;
    let out_cur = args.get(1).copied().unwrap_or(0);
    let out_avail = args.get(2).copied().unwrap_or(0);

    let now = Instant::now();
    let (queued, available) = if let Some(ctx) = audio.contexts.get_mut(&handle) {
        ctx.queue_level(now)
    } else {
        (0, 1)
    };

    if ensure_guest_range_writable(out_cur, 4) {
        unsafe {
            std::ptr::write_unaligned(out_cur as usize as *mut u32, queued);
        }
    }
    if ensure_guest_range_writable(out_avail, 4) {
        unsafe {
            std::ptr::write_unaligned(out_avail as usize as *mut u32, available);
        }
    }
    (SCE_OK, None)
}

fn dispatch_audio2_locked(audio: &mut AudioOut2State, nid: &str, args: &[u64]) -> Option<(u64, Option<AudioOut2PushJob>)> {
    match nid {
        "g2tViFIohHE" => Some(audio2_initialize_inner(audio, args)),
        "XHl38ZNknbs" | "TViD1EZXkNI" | "t5YrizufpQc" => Some((SCE_OK, None)),
        "DImz2Ft9E2g" => Some(audio2_get_speaker_info_inner(audio, args)),
        "pDmme7Bgm6E" => Some(audio2_context_query_memory_inner(audio, args)),
        "0x6o1VVAYSY" => Some(audio2_context_create_inner(audio, args)),
        "on6ZH7Abo10" => Some(audio2_context_destroy_inner(audio, args)),
        "4dq2rblWlg0" => Some(audio2_context_set_attributes_inner(audio, args)),
        "PE2zHMqLSHs" => Some(audio2_context_advance_inner(audio, args)),
        "aII9h5nli9U" => Some(audio2_context_push_inner(audio, args)),
        "R7d0F1g2qsU" => Some(audio2_context_get_queue_level_inner(audio, args)),
        "JK2wamZPzwM" => Some(audio2_port_create_inner(audio, args)),
        "cd+Rtw+D1x8" => Some(audio2_port_destroy_inner(audio, args)),
        "8XTArSPyWHk" => Some(audio2_port_set_attributes_inner(audio, args)),
        "gatEUKG+Ea4" => Some(audio2_port_get_state_inner(audio, args)),
        "xywYcRB7nbQ" => Some(audio2_user_create_inner(audio, args)),
        "IaZXJ9M79uo" => Some(audio2_user_destroy_inner(audio, args)),
        _ => None,
    }
}

/// Fase 29: fast-path concurrente de `libSceAudioOut2` fuera de `Mutex<HleDispatcher>`.
/// Adquiere unicamente `Mutex<AudioOut2State>`, libera el lock antes de ejecutar el envio
/// PCM a WASAPI (`AudioOut2PushJob::execute`) y elimina la doble adquisicion de lock.
pub fn try_fast_path_audio_out2(
    audio_mutex: &Mutex<AudioOut2State>,
    nid: &str,
    args: &[u64],
) -> Option<u64> {
    let (ret, pending_job) = {
        let mut audio = audio_mutex.lock().unwrap_or_else(|e| e.into_inner());
        dispatch_audio2_locked(&mut audio, nid, args)?
    };
    if let Some(job) = pending_job {
        return Some(job.execute());
    }
    Some(ret)
}

fn run_audio2_handler(
    state: &mut HleRuntimeState,
    args: &[u64],
    func: fn(&mut AudioOut2State, &[u64]) -> (u64, Option<AudioOut2PushJob>),
) -> u64 {
    let (ret, pending_job) = {
        let mut audio = state.audio_out2.lock().unwrap_or_else(|e| e.into_inner());
        func(&mut audio, args)
    };
    if let Some(job) = pending_job {
        state.pending_blocking_op = Some(PendingBlockingOp::AudioOut2Push(job));
    }
    ret
}

fn hle_audio2_initialize(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    run_audio2_handler(state, args, audio2_initialize_inner)
}

fn hle_audio2_context_query_memory(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    run_audio2_handler(state, args, audio2_context_query_memory_inner)
}

fn hle_audio2_context_create(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    run_audio2_handler(state, args, audio2_context_create_inner)
}

fn hle_audio2_context_destroy(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    run_audio2_handler(state, args, audio2_context_destroy_inner)
}

fn hle_audio2_context_set_attributes(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    run_audio2_handler(state, args, audio2_context_set_attributes_inner)
}

fn hle_audio2_context_push(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    run_audio2_handler(state, args, audio2_context_push_inner)
}

fn hle_audio2_context_advance(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    run_audio2_handler(state, args, audio2_context_advance_inner)
}

fn hle_audio2_user_create(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    run_audio2_handler(state, args, audio2_user_create_inner)
}

fn hle_audio2_user_destroy(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    run_audio2_handler(state, args, audio2_user_destroy_inner)
}

fn hle_audio2_port_create(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    run_audio2_handler(state, args, audio2_port_create_inner)
}

fn hle_audio2_port_destroy(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    run_audio2_handler(state, args, audio2_port_destroy_inner)
}

fn hle_audio2_port_set_attributes(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    run_audio2_handler(state, args, audio2_port_set_attributes_inner)
}

fn hle_audio2_port_get_state(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    run_audio2_handler(state, args, audio2_port_get_state_inner)
}

fn hle_audio2_get_speaker_info(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    run_audio2_handler(state, args, audio2_get_speaker_info_inner)
}

fn hle_audio2_context_get_queue_level(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    run_audio2_handler(state, args, audio2_context_get_queue_level_inner)
}

/// Handlers auxiliares seguros para NIDs `libSceAudioOut2` adicionales de PS5.
fn hle_audio2_aux_safe(_state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    SCE_OK
}

const fn entry(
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

/// Los 18 NIDs reales de `libSceAudioOut2` importados por `eboot.bin`.
pub const AUDIO_OUT2_ENTRIES: &[HleStubEntry] = &[
    entry("g2tViFIohHE", "sceAudioOut2Initialize", hle_audio2_initialize),
    entry("XHl38ZNknbs", "sceAudioOut2ContextParamInit_hle", hle_audio2_aux_safe),
    entry("DImz2Ft9E2g", "sceAudioOut2GetSpeakerInfo", hle_audio2_get_speaker_info),
    entry("TViD1EZXkNI", "sceAudioOut2SpeakerInfoAux_hle", hle_audio2_aux_safe),
    entry("pDmme7Bgm6E", "sceAudioOut2ContextQueryMemory", hle_audio2_context_query_memory),
    entry("0x6o1VVAYSY", "sceAudioOut2ContextCreate", hle_audio2_context_create),
    entry("on6ZH7Abo10", "sceAudioOut2ContextDestroy", hle_audio2_context_destroy),
    entry("4dq2rblWlg0", "sceAudioOut2ContextSetAttributes", hle_audio2_context_set_attributes),
    entry("PE2zHMqLSHs", "sceAudioOut2ContextAdvance", hle_audio2_context_advance),
    entry("aII9h5nli9U", "sceAudioOut2ContextPush", hle_audio2_context_push),
    entry(
        "R7d0F1g2qsU",
        "sceAudioOut2ContextGetQueueLevel",
        hle_audio2_context_get_queue_level,
    ),
    entry("JK2wamZPzwM", "sceAudioOut2PortCreate", hle_audio2_port_create),
    entry("cd+Rtw+D1x8", "sceAudioOut2PortDestroy", hle_audio2_port_destroy),
    entry("8XTArSPyWHk", "sceAudioOut2PortSetAttributes", hle_audio2_port_set_attributes),
    entry("gatEUKG+Ea4", "sceAudioOut2PortGetState", hle_audio2_port_get_state),
    entry("xywYcRB7nbQ", "sceAudioOut2UserCreate", hle_audio2_user_create),
    entry("IaZXJ9M79uo", "sceAudioOut2UserDestroy", hle_audio2_user_destroy),
    entry("t5YrizufpQc", "sceAudioOut2PortParamInit_hle", hle_audio2_aux_safe),
];

/// Registra los 18 NIDs de `libSceAudioOut2` en el despachador HLE.
pub fn register(dispatcher: &mut HleDispatcher) {
    dispatcher.register_entries(AUDIO_OUT2_ENTRIES);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    static TEST_PUSH_BYTES: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "C" fn test_push_cb(
        _data: *const c_void,
        byte_len: usize,
        _sample_rate: u32,
        _channels: u32,
        _is_float32: u32,
        _volume: f32,
        _user_ctx: *mut c_void,
    ) {
        TEST_PUSH_BYTES.fetch_add(byte_len, Ordering::Relaxed);
    }

    #[test]
    fn fase12_audio_out2_analyze_pcm_and_push_job_telemetry() {
        // 1) Bloque Float32 estereo con senal no nula (0.5 / -0.5).
        let mut f32_bytes = Vec::with_capacity(64 * 2 * 4);
        for i in 0..64 {
            let s = if i % 2 == 0 { 0.5f32 } else { -0.5f32 };
            f32_bytes.extend_from_slice(&s.to_le_bytes());
            f32_bytes.extend_from_slice(&s.to_le_bytes());
        }
        let m_f32 = analyze_pcm_block(&f32_bytes, 2, true);
        assert_eq!(m_f32.frames, 64);
        assert_eq!(m_f32.nonzero_samples, 128);
        assert!((m_f32.peak - 0.5).abs() < 1e-4);
        assert!((m_f32.rms - 0.5).abs() < 1e-4);

        // 2) Bloque S16LE estereo en silencio.
        let s16_silence = vec![0u8; 32 * 2 * 2];
        let m_s16 = analyze_pcm_block(&s16_silence, 2, false);
        assert_eq!(m_s16.frames, 32);
        assert_eq!(m_s16.nonzero_samples, 0);
        assert_eq!(m_s16.peak, 0.0);

        // 3) Reenvio a callback host fuera de lock y actualizacion de AudioOut2Shared.
        TEST_PUSH_BYTES.store(0, Ordering::Relaxed);
        let shared = Arc::new(AudioOut2Shared::default());
        shared.set_host_hooks(AudioOut2HostHooks {
            push_pcm_fn: Some(test_push_cb),
            user_ctx: std::ptr::null_mut(),
        });
        let job = AudioOut2PushJob {
            shared: Arc::clone(&shared),
            pcm_bytes: f32_bytes.clone(),
            sample_rate: 48_000,
            channels: 2,
            is_float32: true,
            volume: 1.0,
        };
        assert_eq!(job.execute(), SCE_OK);
        assert_eq!(TEST_PUSH_BYTES.load(Ordering::Relaxed), f32_bytes.len());
        let tel = shared.telemetry();
        assert!(tel.host_wasapi_active);
        assert_eq!(tel.pcm_blocks_received, 1);
        assert_eq!(tel.pcm_frames_forwarded, 64);
        assert_eq!(tel.pcm_nonzero_blocks, 1);
        assert_eq!(tel.pcm_peak_milli, 500);
        assert_eq!(tel.last_sample_rate, 48_000);
        assert_eq!(tel.last_channels, 2);
        assert!(tel.last_is_float32);
    }

    #[test]
    fn fase14_decode_audio_out2_ps5_sdk904_formats() {
        assert_eq!(decode_audio_out2_format(0x100), (1, true));
        assert_eq!(decode_audio_out2_format(0x200), (2, true));
        assert_eq!(decode_audio_out2_format(0x800), (8, true));
        assert_eq!(decode_audio_out2_format(0x880), (8, true));
        assert_eq!(decode_audio_out2_format(0xC00), (12, true));
        assert_eq!(decode_audio_out2_format(0x201), (2, false));
        assert_eq!(decode_audio_out2_format(0x801), (8, false));
    }

    #[test]
    fn fase25_audio_out2_fifo_queue_level_pacing_is_bounded() {
        use std::time::Duration;

        let t0 = Instant::now();
        let mut ctx = AudioOut2Context {
            handle: 1,
            sample_rate: 48_000,
            grain_samples: 256,
            queue_depth: 4,
            drain_origin: t0,
            drained_from_origin: 0,
            queued_grains: 0,
            advances: 0,
        };
        // Antes del primer Advance arranca con (0, 1).
        assert_eq!(ctx.queue_level(t0), (0, 1));

        // Al empujar 4 granos consecutivos llena la cola y devuelve available=0.
        for i in 1..=4u32 {
            ctx.enqueue_grain(t0);
            assert_eq!(ctx.queue_level(t0), (i, 4 - i));
        }
        // Tras 2 granos (2 * 5334 us = 10.67 ms) se liberan exactamente 2 huecos.
        let t2 = t0 + Duration::from_micros(10_700);
        assert_eq!(ctx.queue_level(t2), (2, 2));

        // Tras 50 ms la cola se vacia pero available nunca excede queue_depth (4).
        let t3 = t0 + Duration::from_millis(50);
        assert_eq!(ctx.queue_level(t3), (0, 4));
    }
}
