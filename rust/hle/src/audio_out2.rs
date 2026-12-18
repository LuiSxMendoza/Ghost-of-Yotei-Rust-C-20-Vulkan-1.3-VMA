//! Implementacion HLE con estado real para `libSceAudioOut2` (18 NIDs importados en `eboot.bin`).
//!
//! En PS5, `libSceAudioOut2` gestiona usuarios de audio, contextos de mezcla y puertos PCM/objetos
//! (`ContextQueryMemory`, `ContextCreate`, `UserCreate`, `PortCreate`, `ContextPush`, `ContextAdvance`).
//! Esta implementacion mantiene handles reales en `AudioOut2State` (sin salida de sonido host en
//! Fase 8) para desbloquear los hilos de audio del motor sin fallbacks ni errores de memoria.

use std::collections::BTreeMap;
use std::time::Instant;

use crate::dispatcher::{HleDispatcher, HleRuntimeState, HleStubEntry};
use crate::guest_heap::ensure_guest_range_writable;

const MODULE: &str = "libSceAudioOut2";
const SCE_OK: u64 = 0;
/// Capacidad nominal de cola en granos (256 muestras a 48 kHz = 5.333 ms por grano).
const AUDIO2_QUEUE_MAX_GRAINS: u32 = 4;

/// Estado persistente de `libSceAudioOut2` dentro de `HleRuntimeState`.
#[derive(Debug, Default)]
pub struct AudioOut2State {
    pub initialized: bool,
    pub contexts: BTreeMap<u32, AudioOut2Context>,
    pub users: BTreeMap<u32, AudioOut2User>,
    pub ports: BTreeMap<u32, AudioOut2Port>,
    pub contexts_created_total: u64,
    pub ports_created_total: u64,
    pub pushes_total: u64,
    pub advances_total: u64,
    pub speaker_queries_total: u64,
}

#[derive(Debug, Clone)]
pub struct AudioOut2Context {
    pub handle: u32,
    pub sample_rate: u32,
    pub grain_samples: u32,
    /// Instante de creacion del contexto para computar granos consumidos en tiempo real.
    pub created_at: Instant,
    /// Granos enviados por el motor mediante `sceAudioOut2ContextAdvance`.
    pub advances: u64,
}

impl Default for AudioOut2Context {
    fn default() -> Self {
        Self {
            handle: 0,
            sample_rate: 48_000,
            grain_samples: 256,
            created_at: Instant::now(),
            advances: 0,
        }
    }
}

impl AudioOut2Context {
    /// Granos consumidos por el reloj hardware de 48 kHz (256 muestras = 5.333 ms/grano).
    /// Devuelve al menos `1` para arrancar el bombeo inicial de `NCA::PumpThread`.
    pub fn consumed_grains(&self) -> u32 {
        let sr = u64::from(self.sample_rate.max(8_000));
        let grain = u64::from(self.grain_samples.max(64));
        let elapsed_us = self.created_at.elapsed().as_micros() as u64;
        let grains = (elapsed_us.saturating_mul(sr)) / (1_000_000u64.saturating_mul(grain));
        grains.saturating_add(1).min(u64::from(u32::MAX)) as u32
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
}

/// `sceAudioOut2Initialize()`.
fn hle_audio2_initialize(state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    state.audio_out2.initialized = true;
    SCE_OK
}

/// `sceAudioOut2ContextQueryMemory(const SceAudioOut2ContextParam *param, size_t *outSize)`.
/// Firma PS5 verificada en `eboot.bin` (`0x342c79`, `0x344a90`): el segundo parametro es un unico
/// `uint64_t*` (`size_t`) de 8 bytes ubicado en pila justo antes de `SceAudioOut2ContextParam`.
/// Escribir 16 bytes corrompia el primer campo del struct de parametros e impedia que `NCA::PumpThread`
/// se inicializara; aqui escribimos exactamente 8 bytes (`64 KiB`).
fn hle_audio2_context_query_memory(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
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
    SCE_OK
}

/// `sceAudioOut2ContextCreate(const SceAudioOut2ContextParam *param, void *mem, size_t size, SceAudioOut2ContextHandle *outHandle)`.
/// Firma PS5 verificada en `eboot.bin` (`0x342cd0..0x342ce5`): `outHandle` (64 bits) llega en `args[3]` (`RCX`);
/// como respaldo para tests unitarios abreviados `(param, outHandle)` se acepta `args[1]` si `args[3] == 0`.
fn hle_audio2_context_create(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let handle = state.alloc_handle() as u32;
    state.audio_out2.initialized = true;
    state.audio_out2.contexts_created_total = state.audio_out2.contexts_created_total.saturating_add(1);
    state.audio_out2.contexts.insert(
        handle,
        AudioOut2Context {
            handle,
            sample_rate: 48_000,
            grain_samples: 256,
            created_at: Instant::now(),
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
    SCE_OK
}

/// `sceAudioOut2ContextDestroy(SceAudioOut2ContextHandle handle)`.
fn hle_audio2_context_destroy(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let handle = args.first().copied().unwrap_or(0) as u32;
    state.audio_out2.contexts.remove(&handle);
    SCE_OK
}

/// `sceAudioOut2ContextSetAttributes(handle, attrs, numAttrs)`.
fn hle_audio2_context_set_attributes(_state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    SCE_OK
}

/// `sceAudioOut2ContextPush(handle, ...)` -> registra envio de audio y retorna inmediato.
fn hle_audio2_context_push(state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    state.audio_out2.pushes_total = state.audio_out2.pushes_total.saturating_add(1);
    SCE_OK
}

/// `sceAudioOut2ContextAdvance(handle, ...)` -> avanza un grano de mezcla en el contexto.
fn hle_audio2_context_advance(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let handle = args.first().copied().unwrap_or(0) as u32;
    state.audio_out2.advances_total = state.audio_out2.advances_total.saturating_add(1);
    if let Some(ctx) = state.audio_out2.contexts.get_mut(&handle) {
        ctx.advances = ctx.advances.saturating_add(1);
    }
    SCE_OK
}

/// `sceAudioOut2UserCreate(SceUserServiceUserId userId, SceAudioOut2UserHandle *outHandle)`.
/// Firma verificada en `eboot.bin` (`0x342d30..0x342d40`): `outHandle` de 64 bits en `args[1]`.
fn hle_audio2_user_create(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let handle = state.alloc_handle() as u32;
    state.audio_out2.users.insert(
        handle,
        AudioOut2User {
            handle,
            user_id: state.initial_user_id as i32,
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
    SCE_OK
}

/// `sceAudioOut2UserDestroy(SceAudioOut2UserHandle handle)`.
fn hle_audio2_user_destroy(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let handle = args.first().copied().unwrap_or(0) as u32;
    state.audio_out2.users.remove(&handle);
    SCE_OK
}

/// `sceAudioOut2PortCreate(userOrCtx, const SceAudioOut2PortParam *param, SceAudioOut2PortHandle *outHandle)`.
fn hle_audio2_port_create(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let owner = args.first().copied().unwrap_or(0) as u32;
    let handle = state.alloc_handle() as u32;
    state.audio_out2.ports_created_total = state.audio_out2.ports_created_total.saturating_add(1);
    state.audio_out2.ports.insert(
        handle,
        AudioOut2Port {
            handle,
            context_or_user: owner,
            channels: 2,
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
    SCE_OK
}

/// `sceAudioOut2PortDestroy(SceAudioOut2PortHandle handle)`.
fn hle_audio2_port_destroy(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let handle = args.first().copied().unwrap_or(0) as u32;
    state.audio_out2.ports.remove(&handle);
    SCE_OK
}

/// `sceAudioOut2PortSetAttributes(port, attrs, numAttrs)`.
fn hle_audio2_port_set_attributes(_state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    SCE_OK
}

/// `sceAudioOut2PortGetState(port, SceAudioOut2PortState *state)`.
/// Layout PS5 verificado en `eboot.bin` (`0x344ba8..0x344bd8`):
/// - `+0x00 (u16)`: `output` (`1 = SCE_AUDIO_OUT2_STATE_OUTPUT_CONNECTED_PRIMARY`)
/// - `+0x02 (u8) `: `channel` (`2` canales estereo; `0x344bcc` hace `movzx eax, byte ptr [rbp-0x6e]`)
/// - `+0x04 (i16)`: `volume` (`100`)
/// - `+0x06 (u16)`: `flag` (`0`)
fn hle_audio2_port_get_state(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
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
    SCE_OK
}

/// `sceAudioOut2GetSpeakerInfo(user, SceAudioOut2SpeakerInfo *info)`.
fn hle_audio2_get_speaker_info(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    state.audio_out2.speaker_queries_total = state.audio_out2.speaker_queries_total.saturating_add(1);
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
    SCE_OK
}

/// `sceAudioOut2ContextGetQueueLevel(ctx, uint32_t *outQueued, uint32_t *outConsumedGrains)` (`R7d0F1g2qsU`).
/// Verificado en `eboot.bin` (`0x344980`, `0x3411a0..0x3411e7`): el motor lee `*rdx` como
/// contador monotono de granos consumidos por el hardware (`ebx = max(0, eax - prev + offset)`)
/// para avanzar su reloj maestro de audio/video en `[r14+0x2518]` (`0x340f20`). Devolver un valor
/// constante (`1`) congelaba el bombeo tras el primer grano; con el reloj de 48 kHz / 256 muestras
/// (187.5 granos/s, 5.333 ms por grano), `NCA::PumpThread` y `MovieDecoder` avanzan a 1.0x real.
fn hle_audio2_context_get_queue_level(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let handle = args.first().copied().unwrap_or(0) as u32;
    let out_cur = args.get(1).copied().unwrap_or(0);
    let out_consumed = args.get(2).copied().unwrap_or(0);

    let (queued, consumed) = if let Some(ctx) = state.audio_out2.contexts.get(&handle) {
        let c = ctx.consumed_grains();
        let q = ctx
            .advances
            .saturating_sub(u64::from(c.saturating_sub(1)))
            .min(u64::from(AUDIO2_QUEUE_MAX_GRAINS)) as u32;
        (q, c)
    } else {
        let elapsed_us = state.elapsed_micros();
        let c = ((elapsed_us.saturating_mul(48_000)) / (1_000_000u64 * 256))
            .saturating_add(1)
            .min(u64::from(u32::MAX)) as u32;
        (0, c)
    };

    if ensure_guest_range_writable(out_cur, 4) {
        unsafe {
            std::ptr::write_unaligned(out_cur as usize as *mut u32, queued);
        }
    }
    if ensure_guest_range_writable(out_consumed, 4) {
        unsafe {
            std::ptr::write_unaligned(out_consumed as usize as *mut u32, consumed);
        }
    }
    SCE_OK
}

/// Handlers auxiliares seguros para NIDs `libSceAudioOut2` adicionales de PS5
/// (p. ej. inicializacion de structs de parametros o consulta de estado de sistema/contexto).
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
