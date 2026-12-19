//! Emulacion HLE de `libSceAjm` (Audio Job Manager de PS5).
//!
//! Implementa los 17 NIDs importados por `eboot.bin` para `NCA::DecoderManagerAjm`
//! (`ScreamWorker1/2`), permitiendo crear instancias de decodificacion (AT9, Opus,
//! AAC, MP3), inicializar lotes (`SceAjmBatchInfo`), ejecutar jobs de control y
//! decodificacion (`sceAjmBatchJobRunSplit`), rellenar los sidebands de salida
//! (`iSizeConsumed`, `iSizeProduced`, `iTotalDecodedSamples`) y producir PCM
//! S16LE valido para que el reloj de audio de SCREAM avance a tiempo real.

use std::collections::HashMap;

use crate::dispatcher::{HleDispatcher, HleRuntimeState, HleStubEntry};
use crate::guest_heap::{ensure_guest_range_readable, ensure_guest_range_writable};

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
    pub total_decoded_samples: u32,
}

/// Estado global del subsistema `libSceAjm` dentro de `HleRuntimeState`.
#[derive(Debug, Default)]
pub struct AjmState {
    pub contexts_created: u64,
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
    /// Mascara de codecs instanciados (bit 0=MP3, bit 1=AT9, bit 2=AAC, bit 3=Opus).
    pub codecs_mask: u32,
}

impl AjmState {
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

/// Decodifica los 4 bytes de configuracion ATRAC9 (formato estandar Sony).
pub fn parse_at9_config_bytes(cfg: [u8; 4]) -> At9ConfigInfo {
    const SAMPLE_RATES: [u32; 16] = [
        11025, 12000, 16000, 22050, 24000, 32000, 44100, 48000, 44100, 48000, 64000, 88200, 96000,
        128000, 176400, 192000,
    ];
    const CHANNELS: [u32; 8] = [1, 2, 2, 4, 6, 8, 2, 2];

    if cfg[0] == 0xFE {
        let sr_idx = ((cfg[1] >> 4) & 0x0F) as usize;
        let ch_idx = ((cfg[1] >> 1) & 0x07) as usize;
        let frame_bytes = (((cfg[2] as u32) << 3) | ((cfg[3] as u32) >> 5)) + 1;
        let sf_idx = ((cfg[3] >> 3) & 0x03) as u32;
        let frames_in_sf = 1u32 << sf_idx;
        let samples_per_frame = match sr_idx {
            0..=7 => 256,
            8..=11 => 512,
            _ => 1024,
        };
        let channels = CHANNELS[ch_idx].max(1);
        let sample_rate = SAMPLE_RATES[sr_idx];
        let superframe_samples = (samples_per_frame * frames_in_sf).max(256);
        let superframe_size = (frame_bytes * frames_in_sf).max(16);
        return At9ConfigInfo {
            channels,
            channel_config: ch_idx as u32,
            sample_rate,
            superframe_samples,
            superframe_size,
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
fn hle_ajm_initialize(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let out_ctx = args.get(1).copied().unwrap_or(0);
    let handle = state.alloc_handle() as u32;
    state.ajm.contexts_created += 1;
    if ensure_guest_range_writable(out_ctx, 4) {
        unsafe {
            std::ptr::write_unaligned(out_ctx as usize as *mut u32, handle);
        }
    }
    0
}

fn hle_ajm_return_zero(_state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    0
}

/// `sceAjmInstanceCreate(uiContext, uiCodec, uiFlags, SceAjmInstanceId *pInstance)` (`AxoDrINp4J8`).
///
/// En `eboot+0x34ff43`, un valor distinto de `0` provoca `[decoder+0x1E0] = -12` (`0xF4`)
/// y aborta la decodificacion de audio de SCREAM/MoviePlayer.
fn hle_ajm_instance_create(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let context_id = args.first().copied().unwrap_or(0) as u32;
    let codec = args.get(1).copied().unwrap_or(0) as u32;
    let flags = args.get(2).copied().unwrap_or(0);
    let out_instance = args.get(3).copied().unwrap_or(0);

    let id = state.ajm.alloc_instance_id();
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
            state.ajm.codecs_mask |= 1 << 0;
            (1152, 417)
        }
        SCE_AJM_CODEC_AT9_DEC => {
            state.ajm.codecs_mask |= 1 << 1;
            (1024, 512)
        }
        SCE_AJM_CODEC_AAC_DEC => {
            state.ajm.codecs_mask |= 1 << 2;
            (1024, 512)
        }
        SCE_AJM_CODEC_OPUS_DEC => {
            state.ajm.codecs_mask |= 1 << 3;
            (960, 256)
        }
        _ => (1024, 512),
    };

    state.ajm.instances.insert(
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
            total_decoded_samples: 0,
        },
    );

    if ensure_guest_range_writable(out_instance, 4) {
        unsafe {
            std::ptr::write_unaligned(out_instance as usize as *mut u32, id);
        }
    }
    0
}

/// `sceAjmInstanceDestroy(uiContext, uiInstance)` (`RbLbuKv8zho`).
fn hle_ajm_instance_destroy(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let instance_id = args.get(1).copied().unwrap_or(0) as u32;
    state.ajm.instances.remove(&instance_id);
    0
}

/// `sceAjmDecAt9ParseConfigData(const uint8_t *pConfigData, SceAjmDecAt9CodecInfo *pInfo)` (`1t3ixYNXyuc`).
fn hle_ajm_dec_at9_parse_config_data(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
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
    0
}

/// `sceAjmDecMp3ParseFrame(pFrame, szFrame, iOffset, SceAjmDecMp3CodecInfo *pInfo)` (`eDFeTyi+G3Y`).
fn hle_ajm_dec_mp3_parse_frame(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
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
    0
}

/// `sceAjmBatchInitialize(void *pBuffer, size_t szBuffer, SceAjmBatchInfo *pBatch)` (`MmpF1XsQiHw`).
fn hle_ajm_batch_initialize(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let buf_ptr = args.first().copied().unwrap_or(0);
    let buf_sz = args.get(1).copied().unwrap_or(0);
    let batch_ptr = args.get(2).copied().unwrap_or(0);

    state.ajm.batch_inits += 1;
    if ensure_guest_range_writable(batch_ptr, 24) {
        unsafe {
            let base = batch_ptr as usize as *mut u64;
            std::ptr::write_unaligned(base, buf_ptr);
            std::ptr::write_unaligned(base.add(1), 0); // iSize = 0 inicialmente
            std::ptr::write_unaligned(base.add(2), buf_sz); // iCapacity
        }
    }
    0
}

/// `sceAjmBatchJobControl(pBatch, uiInstance, uiFlags, pInput, szInput, pOutput, szOutput)` (`7FZsbyVRM4U`).
fn hle_ajm_batch_job_control(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let batch_ptr = args.first().copied().unwrap_or(0);
    let instance_id = args.get(1).copied().unwrap_or(0) as u32;
    let input_ptr = args.get(3).copied().unwrap_or(0);
    let input_sz = args.get(4).copied().unwrap_or(0) as usize;
    let output_ptr = args.get(5).copied().unwrap_or(0);
    let output_sz = args.get(6).copied().unwrap_or(0) as usize;

    // Extraer metadatos del codec pasados desde eboot+0x350200..0x35027c.
    if let Some(inst) = state.ajm.instances.get_mut(&instance_id) {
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
                        let cfg = [raw[8], raw[9], raw[10], raw[11]];
                        let info = parse_at9_config_bytes(cfg);
                        if (inst.flags & 0x7F) == 0 {
                            inst.channels = info.channels;
                        }
                        inst.sample_rate = info.sample_rate;
                        inst.frame_samples = info.superframe_samples;
                        inst.superframe_bytes = info.superframe_size;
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
    0
}

/// `sceAjmBatchJobRunSplit(pBatch, uiInstance, uiFlags, pInBufs, numIn, pOutBufs, numOut, pSideband, szSideband)` (`Z9NVCesiP0Q`).
///
/// Consume los paquetes de entrada entregados por `NCA::DecoderManagerAjm`, escribe silencio
/// PCM S16LE en `pOutBufs` y actualiza `SceAjmSidebandResult` + `SceAjmSidebandStream`
/// (`iSizeConsumed`, `iSizeProduced`, `iTotalDecodedSamples`) para que el ring PCM y el
/// reloj de voces de SCREAM avancen de forma continua.
fn hle_ajm_batch_job_run_split(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let batch_ptr = args.first().copied().unwrap_or(0);
    let instance_id = args.get(1).copied().unwrap_or(0) as u32;
    let in_bufs_ptr = args.get(3).copied().unwrap_or(0);
    let num_in = (args.get(4).copied().unwrap_or(0) as usize).min(16);
    let out_bufs_ptr = args.get(5).copied().unwrap_or(0);
    let num_out = (args.get(6).copied().unwrap_or(0) as usize).min(16);
    let sideband_ptr = args.get(7).copied().unwrap_or(0);
    let sideband_sz = args.get(8).copied().unwrap_or(0) as usize;

    state.ajm.run_split_calls += 1;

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

    let inst = state.ajm.instances.entry(instance_id).or_insert(AjmInstance {
        id: instance_id,
        context_id: 1,
        codec: SCE_AJM_CODEC_AT9_DEC,
        flags: 0,
        channels: 2,
        sample_rate: 48_000,
        frame_samples: 1024,
        superframe_bytes: 512,
        total_decoded_samples: 0,
    });

    let bytes_per_sample_frame = (inst.channels.max(1) as usize) * 2; // PCM S16LE
    let max_out_samples = total_out / bytes_per_sample_frame;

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
            // Ruta general (AT9/AAC/MP3/Opus crudo): eboot+0x35014c ya acoto `total_in` al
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

    inst.total_decoded_samples = inst.total_decoded_samples.wrapping_add(samples_out as u32);
    let total_decoded = inst.total_decoded_samples;

    state.ajm.total_bytes_consumed += consumed as u64;
    state.ajm.total_bytes_produced += produced as u64;
    state.ajm.total_samples_produced += samples_out as u64;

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
    0
}

/// `3cAg7xN995U` (`sceAjmBatchJobStatistics` / inline status en `eboot+0x350d6d`).
/// Limpia el bloque de resultados/estadisticas (`[batch_slot+8]`) para que `eboot+0x350b90`
/// lea `iResult = 0` y carga DSP `0.0f`.
fn hle_ajm_batch_job_stats(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let stats_ptr = args.get(1).copied().unwrap_or(0);
    if stats_ptr != 0 && ensure_guest_range_writable(stats_ptr, 16) {
        unsafe {
            std::ptr::write_bytes(stats_ptr as usize as *mut u8, 0, 16);
        }
    }
    0
}

/// `sceAjmBatchStart(uiContext, pBatch, uiPriority, pBatchError, pBatchId)` (`5tOfnaClcqM`).
fn hle_ajm_batch_start(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let err_ptr = args.get(3).copied().unwrap_or(0);
    let out_batch_id = args.get(4).copied().unwrap_or(0);

    state.ajm.batch_starts += 1;
    if err_ptr != 0 && ensure_guest_range_writable(err_ptr, 16) {
        unsafe {
            std::ptr::write_bytes(err_ptr as usize as *mut u8, 0, 16);
        }
    }
    if out_batch_id != 0 && ensure_guest_range_writable(out_batch_id, 4) {
        let batch_id = state.ajm.alloc_batch_id();
        unsafe {
            std::ptr::write_unaligned(out_batch_id as usize as *mut u32, batch_id);
        }
    }
    0
}

/// `sceAjmBatchWait(uiContext, uiBatch, uiTimeout, pBatchError)` (`-qLsfDAywIY`).
fn hle_ajm_batch_wait(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let err_ptr = args.get(3).copied().unwrap_or(0);
    state.ajm.batch_waits += 1;
    if err_ptr != 0 && ensure_guest_range_writable(err_ptr, 16) {
        unsafe {
            std::ptr::write_bytes(err_ptr as usize as *mut u8, 0, 16);
        }
    }
    0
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
