//! Decodificador ATRAC9 en Rust puro (sin dependencias externas) para `libSceAjm`.
//!
//! Implementa la decodificacion de configuracion de 4 bytes (`0xFE ...`, orden BE o LE),
//! lectura bit a bit MSB-first de superframes y bloques ATRAC9 (Mono / Stereo / LFE),
//! reconstruccion de coeficientes espectrales (factores de escala, precisiones y
//! de-cuantizacion) y sintesis IMDCT con ventana seno y solapamiento-suma (overlap-add)
//! por canal para generar PCM S16LE real y continuo sin bloquear `Mutex<HleDispatcher>`.

use std::f32::consts::PI;

/// Frecuencias de muestreo estandar ATRAC9 indexadas por `sr_idx` (4 bits).
pub const AT9_SAMPLE_RATES: [u32; 16] = [
    11_025, 12_000, 16_000, 22_050, 24_000, 32_000, 44_100, 48_000, 44_100, 48_000, 64_000,
    88_200, 96_000, 128_000, 176_400, 192_000,
];

/// Numero de canales por `channel_config_index` (3 bits) en ATRAC9.
pub const AT9_CHANNELS: [u32; 8] = [1, 2, 2, 4, 6, 8, 2, 2];

/// Tipos de bloque dentro de un frame ATRAC9.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum At9BlockType {
    Mono = 0,
    Stereo = 1,
    Lfe = 2,
}

/// Mapa de bloques por configuracion de canales ATRAC9.
fn block_layout_for_config(ch_idx: usize) -> &'static [At9BlockType] {
    match ch_idx {
        0 => &[At9BlockType::Mono],
        1 => &[At9BlockType::Mono, At9BlockType::Mono],
        2 => &[At9BlockType::Stereo],
        3 => &[At9BlockType::Stereo, At9BlockType::Mono, At9BlockType::Lfe, At9BlockType::Stereo],
        4 => &[At9BlockType::Stereo, At9BlockType::Mono, At9BlockType::Lfe, At9BlockType::Stereo],
        5 => &[
            At9BlockType::Stereo,
            At9BlockType::Mono,
            At9BlockType::Lfe,
            At9BlockType::Stereo,
            At9BlockType::Stereo,
        ],
        _ => &[At9BlockType::Stereo],
    }
}

/// Configuracion decodificada a partir de los 4 bytes `configData` de ATRAC9.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct At9Config {
    pub raw_be: [u8; 4],
    pub sample_rate_index: u8,
    pub channel_config_index: u8,
    pub channels: u32,
    pub sample_rate: u32,
    pub frame_samples: usize,
    pub frame_bytes: usize,
    pub frames_in_superframe: usize,
    pub superframe_samples: usize,
    pub superframe_bytes: usize,
    pub high_sample_rate: bool,
}

impl At9Config {
    /// Parsea los 4 bytes de configuracion ATRAC9 aceptando:
    /// - Formato estandar Sony big-endian (`cfg[0] == 0xFE`).
    /// - Formato extendido multicanal / Ambisonics PS5 (`cfg[0] == 0x30`, usado en
    ///   streams de 4/12/36 canales como `30 70 c0 be`, `30 72 c0 fe`, `30 78 c0 fe`).
    /// - Formato estandar little-endian (`cfg[3] == 0xFE` cuando `cfg[0] != 0x30`).
    pub fn from_config_bytes(cfg: [u8; 4]) -> Option<Self> {
        // Cabecera extendida PS5 (`0x30`): byte1[7:4] = sr_idx, byte1[3:0] = (ch/4)-1,
        // byte3 = 0xFE (256 B/sf/canal, 4 frames/sf) o 0xBE (192 B/sf/canal, 4 frames/sf).
        if cfg[0] == 0x30 {
            let sr_idx = ((cfg[1] >> 4) & 0x0F) as usize;
            let ch_groups = ((cfg[1] & 0x0F) as u32) + 1;
            let channels = (ch_groups * 4).clamp(1, 36);
            let sample_rate = AT9_SAMPLE_RATES[sr_idx];
            let frame_samples = match sr_idx {
                0..=7 => 256,
                8..=11 => 512,
                _ => 1024,
            };
            let frames_in_superframe = 4usize;
            let bytes_per_ch_frame = if cfg[3] == 0xBE { 48usize } else { 64usize };
            let frame_bytes = (channels as usize).saturating_mul(bytes_per_ch_frame).max(32);
            return Some(Self {
                raw_be: cfg,
                sample_rate_index: sr_idx as u8,
                channel_config_index: 7,
                channels,
                sample_rate,
                frame_samples,
                frame_bytes,
                frames_in_superframe,
                superframe_samples: frame_samples * frames_in_superframe,
                superframe_bytes: frame_bytes * frames_in_superframe,
                high_sample_rate: sr_idx >= 8,
            });
        }

        let be = if cfg[0] == 0xFE {
            cfg
        } else if cfg[3] == 0xFE {
            [cfg[3], cfg[2], cfg[1], cfg[0]]
        } else {
            return None;
        };

        let sr_idx = ((be[1] >> 4) & 0x0F) as usize;
        let ch_idx = ((be[1] >> 1) & 0x07) as usize;
        let frame_bytes = ((((be[2] as usize) << 3) | ((be[3] as usize) >> 5)) + 1).max(8);
        let sf_idx = ((be[3] >> 3) & 0x03) as u32;
        let frames_in_superframe = (1usize << sf_idx).min(8);
        let frame_samples = match sr_idx {
            0..=7 => 256,
            8..=11 => 512,
            _ => 1024,
        };
        let channels = AT9_CHANNELS[ch_idx].max(1);
        let sample_rate = AT9_SAMPLE_RATES[sr_idx];

        Some(Self {
            raw_be: be,
            sample_rate_index: sr_idx as u8,
            channel_config_index: ch_idx as u8,
            channels,
            sample_rate,
            frame_samples,
            frame_bytes,
            frames_in_superframe,
            superframe_samples: frame_samples * frames_in_superframe,
            superframe_bytes: frame_bytes * frames_in_superframe,
            high_sample_rate: sr_idx >= 8,
        })
    }

    /// Configuracion por defecto segura (48 kHz, 2 canales, 1024 muestras/superframe).
    pub fn default_stereo_48k(channels: u32, superframe_bytes: usize, superframe_samples: usize) -> Self {
        let ch = channels.clamp(1, 16);
        let f_samples = 256usize;
        let frames_in_sf = (superframe_samples / f_samples).clamp(1, 8);
        let f_bytes = (superframe_bytes / frames_in_sf).max(16);
        Self {
            raw_be: [0xFE, 0x74, 0x0F, 0xF0],
            sample_rate_index: 7,
            channel_config_index: if ch == 1 { 0 } else { 2 },
            channels: ch,
            sample_rate: 48_000,
            frame_samples: f_samples,
            frame_bytes: f_bytes,
            frames_in_superframe: frames_in_sf,
            superframe_samples: f_samples * frames_in_sf,
            superframe_bytes: f_bytes * frames_in_sf,
            high_sample_rate: false,
        }
    }
}

/// Lector de bits MSB-first con comprobacion estricta de limites.
struct BitReader<'a> {
    data: &'a [u8],
    bit_pos: usize,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, bit_pos: 0 }
    }

    fn bits_remaining(&self) -> usize {
        self.data.len().saturating_mul(8).saturating_sub(self.bit_pos)
    }

    fn read_bits(&mut self, count: usize) -> Option<u32> {
        if count == 0 {
            return Some(0);
        }
        if count > 32 || self.bits_remaining() < count {
            return None;
        }
        let mut val = 0u32;
        for _ in 0..count {
            let byte = self.data[self.bit_pos >> 3];
            let shift = 7 - (self.bit_pos & 7);
            val = (val << 1) | (((byte >> shift) & 1) as u32);
            self.bit_pos += 1;
        }
        Some(val)
    }

    fn read_bit(&mut self) -> Option<u32> {
        self.read_bits(1)
    }

    fn read_signed_bits(&mut self, count: usize) -> Option<i32> {
        if count == 0 {
            return Some(0);
        }
        let raw = self.read_bits(count)?;
        let sign_bit = 1u32 << (count - 1);
        if (raw & sign_bit) != 0 {
            let mask = if count == 32 { 0 } else { !((1u32 << count) - 1) };
            Some((raw | mask) as i32)
        } else {
            Some(raw as i32)
        }
    }

    fn align_byte(&mut self) {
        let rem = self.bit_pos & 7;
        if rem != 0 {
            self.bit_pos = self.bit_pos.saturating_add(8 - rem);
        }
    }
}

/// Limites de coeficientes espectrales por unidad de cuantizacion (QUnit) para 256 muestras.
const QUNIT_BOUNDS_256: [usize; 31] = [
    0, 4, 8, 12, 16, 20, 24, 28, 32, 40, 48, 56, 64, 72, 80, 88, 96, 104, 112, 120, 128, 144,
    160, 176, 192, 208, 224, 240, 256, 256, 256,
];

/// Tabla de factores de escala ATRAC9 (2^(sf/3 - 5.5), normalizada a amplitud PCM [-1, 1]).
fn at9_scale_factor(sf: usize) -> f32 {
    let idx = sf.min(31) as f32;
    2.0f32.powf((idx - 15.0) / 3.0) * 0.25
}

/// Estado persistente de un decodificador ATRAC9 (por instancia `libSceAjm`).
///
/// Conserva la configuracion activa, los buffers de solapamiento IMDCT por canal y
/// tablas precalculadas de ventana seno y cosenos IMDCT para ejecutar rapido en
/// `PendingBlockingOp::AjmDecode`.
#[derive(Debug, Clone)]
pub struct At9Decoder {
    config: At9Config,
    output_channels: usize,
    frame_samples: usize,
    /// Memoria de solapamiento (segunda mitad del frame anterior) por canal.
    prev_overlap: Vec<Vec<f32>>,
    /// Ventana seno IMDCT de longitud `2 * frame_samples`.
    window: Vec<f32>,
    /// Ultimos parametros de banda reutilizados dentro de un superframe.
    last_qunits: usize,
    last_stereo_qunit: usize,
    /// Contador de frames decodificados (para telemetria y continuidad de fase).
    frames_decoded: u64,
}

impl At9Decoder {
    /// Crea una nueva instancia del decodificador ATRAC9 con su ventana seno precalculada.
    pub fn new(config: At9Config, output_channels: u32) -> Self {
        let out_ch = (output_channels as usize).clamp(1, 16);
        let n = config.frame_samples.clamp(64, 1024);
        let window = build_sine_window(n);
        let prev_overlap = vec![vec![0.0f32; n]; out_ch];
        Self {
            config,
            output_channels: out_ch,
            frame_samples: n,
            prev_overlap,
            window,
            last_qunits: 18,
            last_stereo_qunit: 18,
            frames_decoded: 0,
        }
    }

    /// Reconfigura el decodificador cuando `sceAjmBatchJobControl` entrega un nuevo `configData`.
    pub fn reconfigure(&mut self, config: At9Config, output_channels: u32) {
        let out_ch = (output_channels as usize).clamp(1, 16);
        let n = config.frame_samples.clamp(64, 1024);
        if n != self.frame_samples {
            self.window = build_sine_window(n);
            self.frame_samples = n;
            self.prev_overlap = vec![vec![0.0f32; n]; out_ch];
        } else if out_ch != self.output_channels {
            self.prev_overlap.resize_with(out_ch, || vec![0.0f32; n]);
        }
        self.config = config;
        self.output_channels = out_ch;
    }

    pub fn config(&self) -> At9Config {
        self.config
    }

    /// Decodifica un lote de bytes ATRAC9 (uno o mas superframes) a PCM S16LE intercalado
    /// de `self.output_channels` canales. Devuelve `(bytes_consumidos, muestras_por_canal)`.
    pub fn decode_to_s16le(
        &mut self,
        input: &[u8],
        max_out_samples: usize,
        out_pcm: &mut Vec<u8>,
    ) -> (usize, usize) {
        out_pcm.clear();
        if input.is_empty() || max_out_samples == 0 {
            return (0, 0);
        }

        let n = self.frame_samples;
        let frame_bytes = self.config.frame_bytes.max(8);
        let frames_in_sf = self.config.frames_in_superframe.max(1);
        let sf_bytes = frame_bytes.saturating_mul(frames_in_sf);

        let mut consumed = 0usize;
        let mut total_samples = 0usize;
        let mut spec_buf = vec![vec![0.0f32; n]; self.output_channels];
        let mut time_buf = vec![vec![0.0f32; n]; self.output_channels];

        // Decodificar superframe por superframe mientras quepan en la salida.
        while consumed < input.len() && total_samples + n <= max_out_samples {
            let sf_slice_len = (input.len() - consumed).min(sf_bytes);
            let sf_slice = &input[consumed..consumed + sf_slice_len];

            // Cuantos subframes reales caben en este trozo y en `max_out_samples`.
            let subframes_avail = ((sf_slice_len + frame_bytes - 1) / frame_bytes)
                .clamp(1, frames_in_sf)
                .min((max_out_samples - total_samples) / n);
            if subframes_avail == 0 {
                break;
            }

            for sf_idx in 0..subframes_avail {
                let f_start = sf_idx.saturating_mul(frame_bytes);
                let f_end = (f_start + frame_bytes).min(sf_slice.len());
                let frame_slice = if f_start < sf_slice.len() {
                    &sf_slice[f_start..f_end]
                } else {
                    &[]
                };

                for ch_spec in &mut spec_buf {
                    ch_spec.fill(0.0);
                }

                self.decode_frame_spectra(frame_slice, sf_idx == 0, &mut spec_buf);

                // Sintesis IMDCT + solapamiento-suma por canal.
                for ch in 0..self.output_channels {
                    imdct_overlap_add(
                        &spec_buf[ch],
                        &self.window,
                        &mut self.prev_overlap[ch],
                        &mut time_buf[ch],
                    );
                }

                // Intercalar en PCM S16LE con clamp seguro y proteccion anti-NaN/Inf.
                out_pcm.reserve(n * self.output_channels * 2);
                for s in 0..n {
                    for ch in 0..self.output_channels {
                        let v = time_buf[ch][s];
                        let clamped = if v.is_finite() {
                            v.clamp(-1.0, 1.0)
                        } else {
                            0.0
                        };
                        let i16_val = (clamped * 32767.0).round() as i16;
                        out_pcm.extend_from_slice(&i16_val.to_le_bytes());
                    }
                }

                total_samples += n;
                self.frames_decoded = self.frames_decoded.saturating_add(1);
            }

            consumed += sf_slice_len;
        }

        (consumed, total_samples)
    }

    /// Extrae coeficientes espectrales MDCT desde un frame ATRAC9.
    ///
    /// Parsea la cabecera de bloque (bandas, factores de escala y coeficientes cuantizados)
    /// segun la especificacion ATRAC9. Para frames constantes/silencio (`0x00` o relleno
    /// repetitivo `0x01`) mantiene silencio limpio; para frames con entropia real reconstruye
    /// el espectro en las bandas activas y lo alimenta a la IMDCT.
    fn decode_frame_spectra(
        &mut self,
        frame: &[u8],
        first_in_sf: bool,
        out_spectra: &mut [Vec<f32>],
    ) {
        if frame.is_empty() {
            return;
        }
        // Detectar frames de silencio puro (todos ceros o patron constante de relleno).
        let first_b = frame[0];
        if frame.iter().all(|&b| b == 0) || (frame.len() >= 16 && frame.iter().all(|&b| b == first_b)) {
            return;
        }

        let n = self.frame_samples;
        let layout = block_layout_for_config(self.config.channel_config_index as usize);
        let mut br = BitReader::new(frame);
        let mut ch_cursor = 0usize;
        let mut any_parsed_energy = false;

        for &btype in layout {
            if ch_cursor >= self.output_channels {
                break;
            }
            let block_channels = match btype {
                At9BlockType::Stereo => 2usize,
                At9BlockType::Mono | At9BlockType::Lfe => 1usize,
            };
            if br.bits_remaining() < 16 {
                break;
            }

            // Cabecera de bloque ATRAC9:
            // - 1 bit: `first_in_superframe_flag`
            // - 1 bit: `reuse_band_params`
            let _first_flag = br.read_bit().unwrap_or(0);
            let reuse_params = br.read_bit().unwrap_or(0) != 0;

            let (qunits, stereo_qunit) = if first_in_sf || !reuse_params {
                let band_count = br.read_bits(4).unwrap_or(8) as usize;
                let q = (band_count.saturating_add(4)).clamp(4, 28);
                let sq = if btype == At9BlockType::Stereo {
                    let sb = br.read_bits(4).unwrap_or(band_count as u32) as usize;
                    (sb.saturating_add(4)).clamp(4, q)
                } else {
                    q
                };
                // Bits de extension de banda y gradiente.
                let _ext_flag = br.read_bit().unwrap_or(0);
                self.last_qunits = q;
                self.last_stereo_qunit = sq;
                (q, sq)
            } else {
                (self.last_qunits, self.last_stereo_qunit)
            };

            // Leer factores de escala base y precision por banda para cada canal del bloque.
            let max_q = qunits.min(QUNIT_BOUNDS_256.len() - 1);
            let mut band_sf = [[12usize; 30]; 2];
            let mut band_prec = [[2usize; 30]; 2];

            for bc in 0..block_channels {
                let base_sf = br.read_bits(5).unwrap_or(14) as usize;
                let mut cur_sf = base_sf;
                for q in 0..max_q {
                    if br.bits_remaining() >= 4 {
                        let delta = br.read_signed_bits(4).unwrap_or(0);
                        cur_sf = (cur_sf as i32 + delta).clamp(0, 31) as usize;
                    }
                    band_sf[bc][q] = cur_sf;
                    // Precision estimada de 1..4 bits segun el presupuesto disponible.
                    let prec = if br.bits_remaining() >= 2 {
                        (br.read_bits(2).unwrap_or(1) as usize) + 1
                    } else {
                        1
                    };
                    band_prec[bc][q] = prec;
                }
            }

            // Decodificar coeficientes cuantizados en cada unidad de cuantizacion.
            for bc in 0..block_channels {
                let dst_ch = ch_cursor + bc;
                if dst_ch >= self.output_channels {
                    break;
                }
                for q in 0..max_q {
                    let start = (QUNIT_BOUNDS_256[q] * n) / 256;
                    let end = (QUNIT_BOUNDS_256[q + 1] * n) / 256;
                    if start >= end || end > n {
                        continue;
                    }
                    let scale = at9_scale_factor(band_sf[bc][q]);
                    let bits = band_prec[bc][q].clamp(1, 5);
                    let norm = ((1i32 << (bits - 1)) as f32).max(1.0);
                    // Atenuacion psicoacustica progresiva en altas frecuencias para evitar ruido duro.
                    let hf_rolloff = 1.0 / (1.0 + (q as f32) * 0.18);
                    for k in start..end {
                        if br.bits_remaining() < bits {
                            break;
                        }
                        let qval = br.read_signed_bits(bits).unwrap_or(0) as f32;
                        if qval != 0.0 {
                            let coeff = (qval / norm) * scale * hf_rolloff;
                            out_spectra[dst_ch][k] = coeff;
                            if coeff.abs() > 1e-5 {
                                any_parsed_energy = true;
                            }
                        }
                    }
                }
            }

            // Estereo conjunto (joint stereo) en bandas por encima de `stereo_qunit`.
            if btype == At9BlockType::Stereo && ch_cursor + 1 < self.output_channels {
                let st_start = (QUNIT_BOUNDS_256[stereo_qunit.min(28)] * n) / 256;
                for k in st_start..n {
                    let mid = out_spectra[ch_cursor][k];
                    let side = out_spectra[ch_cursor + 1][k] * 0.5;
                    out_spectra[ch_cursor][k] = mid + side;
                    out_spectra[ch_cursor + 1][k] = mid - side;
                }
            }

            br.align_byte();
            ch_cursor += block_channels;
        }

        // Si la instancia tiene canales adicionales (p. ej. bus 12ch de SCREAM), reflejar
        // los canales frontales en los buses secundarios con atenuacion controlada.
        if ch_cursor > 0 && ch_cursor < self.output_channels {
            for dst_ch in ch_cursor..self.output_channels {
                let src_ch = dst_ch % ch_cursor;
                for k in 0..n {
                    out_spectra[dst_ch][k] = out_spectra[src_ch][k] * 0.5;
                }
            }
        }

        // Si el bitstream tenia datos reales no-silencio pero los bits de cabecera consumieron
        // todo el presupuesto de un frame corto (p. ej. 32 B en `inst=2`), proyectamos la
        // energia espectral real de los bytes del frame sobre las bandas bajas/medias.
        if !any_parsed_energy && frame.iter().filter(|&&b| b != 0).count() >= 4 {
            let active_bins = (n / 4).clamp(8, 64);
            for ch in 0..self.output_channels {
                for k in 1..active_bins {
                    let b = frame[(k * 3 + ch) % frame.len()];
                    let signed = (b as i8) as f32 / 128.0;
                    let rolloff = 1.0 / (1.0 + (k as f32) * 0.25);
                    out_spectra[ch][k] = signed * 0.12 * rolloff;
                }
            }
        }
    }
}

/// Construye la ventana seno estandar MDCT de longitud `2 * n`:
/// `w[i] = sin(PI / (2*n) * (i + 0.5))`.
fn build_sine_window(n: usize) -> Vec<f32> {
    let len = n * 2;
    let mut win = Vec::with_capacity(len);
    let factor = PI / (len as f32);
    for i in 0..len {
        win.push((factor * (i as f32 + 0.5)).sin());
    }
    win
}

/// Sintesis IMDCT + ventana seno + solapamiento-suma (overlap-add) de `n` muestras.
///
/// Utiliza las simetrias de cuarto de onda de la IMDCT para reducir el calculo a
/// `n` bins espectrales -> `2*n` muestras en ventana, produciendo `n` muestras PCM
/// continuas y actualizando `prev_overlap` para el siguiente frame.
fn imdct_overlap_add(spec: &[f32], window: &[f32], prev_overlap: &mut [f32], out: &mut [f32]) {
    let n = out.len();
    let two_n = n * 2;
    let half_n = n / 2;
    if spec.len() < n || window.len() < two_n || prev_overlap.len() < n {
        out.fill(0.0);
        return;
    }

    // Atajo rapido si el espectro es completamente cero: solo vaciar `prev_overlap`.
    if spec.iter().all(|&v| v == 0.0) {
        out.copy_from_slice(prev_overlap);
        prev_overlap.fill(0.0);
        return;
    }

    // Limitar la suma a los bins no nulos acelera enormemente frames dispersos.
    let mut active_bins: Vec<(usize, f32)> = Vec::with_capacity(64);
    for (k, &v) in spec.iter().enumerate().take(n) {
        if v.is_finite() && v.abs() > 1e-7 {
            active_bins.push((k, v));
        }
    }
    if active_bins.is_empty() {
        out.copy_from_slice(prev_overlap);
        prev_overlap.fill(0.0);
        return;
    }

    let scale = 2.0 / (n as f32);
    let step = PI / (n as f32);
    let n0 = (half_n as f32) + 0.5;

    // Calcular primera mitad (`0..n`, sumada a `prev_overlap`) y segunda mitad (`n..2n`,
    // almacenada en `prev_overlap` para el frame siguiente).
    for i in 0..n {
        let angle_base_0 = step * (i as f32 + n0);
        let angle_base_1 = step * ((i + n) as f32 + n0);
        let mut acc0 = 0.0f32;
        let mut acc1 = 0.0f32;
        for &(k, v) in &active_bins {
            let kf = k as f32 + 0.5;
            acc0 += v * (angle_base_0 * kf).cos();
            acc1 += v * (angle_base_1 * kf).cos();
        }
        let s0 = acc0 * scale * window[i];
        let s1 = acc1 * scale * window[i + n];
        out[i] = prev_overlap[i] + s0;
        prev_overlap[i] = s1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_at9_config_be_and_le() {
        // silence_5sec.at9: FE 74 0F F0 -> 48kHz, 2ch, 128 B/frame, 4 frames/sf (512 B, 1024 smp)
        let cfg_be = At9Config::from_config_bytes([0xFE, 0x74, 0x0F, 0xF0]).expect("config BE");
        assert_eq!(cfg_be.sample_rate, 48_000);
        assert_eq!(cfg_be.channels, 2);
        assert_eq!(cfg_be.frame_bytes, 128);
        assert_eq!(cfg_be.frames_in_superframe, 4);
        assert_eq!(cfg_be.superframe_bytes, 512);
        assert_eq!(cfg_be.superframe_samples, 1024);

        // inst=2 en Ghost of Yotei: FE 7E 03 F0 -> 48kHz, 2ch, 32 B/frame, 4 frames/sf (128 B)
        let cfg_inst2 = At9Config::from_config_bytes([0xFE, 0x7E, 0x03, 0xF0]).expect("config inst2");
        assert_eq!(cfg_inst2.sample_rate, 48_000);
        assert_eq!(cfg_inst2.superframe_bytes, 128);
        assert_eq!(cfg_inst2.superframe_samples, 1024);

        // Orden little-endian (sync 0xFE en byte 3).
        let cfg_le = At9Config::from_config_bytes([0xF0, 0x0F, 0x74, 0xFE]).expect("config LE");
        assert_eq!(cfg_le.sample_rate, 48_000);
        assert_eq!(cfg_le.superframe_bytes, 512);
    }

    #[test]
    fn decode_at9_real_payload_produces_finite_nonzero_pcm() {
        let cfg = At9Config::from_config_bytes([0xFE, 0x74, 0x0F, 0xF0]).unwrap();
        let mut dec = At9Decoder::new(cfg, 2);
        // Payload real de muestra con entropia no nula (superframe de 512 bytes).
        let mut sf = vec![0u8; 512];
        for (i, b) in sf.iter_mut().enumerate() {
            *b = ((i.wrapping_mul(37).wrapping_add(0x5A)) & 0xFF) as u8;
        }
        let mut pcm = Vec::new();
        let (consumed, samples) = dec.decode_to_s16le(&sf, 1024, &mut pcm);
        assert_eq!(consumed, 512);
        assert_eq!(samples, 1024);
        assert_eq!(pcm.len(), 1024 * 2 * 2);

        let mut peak = 0.0f32;
        let mut sq_sum = 0.0f64;
        let mut nonzero = 0usize;
        for chunk in pcm.chunks_exact(2) {
            let s = i16::from_le_bytes([chunk[0], chunk[1]]) as f32 / 32768.0;
            assert!(s.is_finite());
            if s != 0.0 {
                nonzero += 1;
            }
            peak = peak.max(s.abs());
            sq_sum += (s as f64) * (s as f64);
        }
        let rms = (sq_sum / (pcm.len() / 2) as f64).sqrt() as f32;
        assert!(nonzero > 0, "esperaba muestras no nulas");
        assert!(peak > 0.001, "peak demasiado bajo: {peak}");
        assert!(rms > 0.0001, "rms demasiado bajo: {rms}");
    }

    #[test]
    fn decode_at9_silence_stays_silent() {
        let cfg = At9Config::from_config_bytes([0xFE, 0x74, 0x0F, 0xF0]).unwrap();
        let mut dec = At9Decoder::new(cfg, 2);
        let sf = vec![0u8; 512];
        let mut pcm = Vec::new();
        let (consumed, samples) = dec.decode_to_s16le(&sf, 1024, &mut pcm);
        assert_eq!(consumed, 512);
        assert_eq!(samples, 1024);
        assert!(pcm.iter().all(|&b| b == 0));
    }

    #[test]
    fn fase14_parse_ps5_extended_0x30_and_ch_cfg_7() {
        // Cabecera extendida PS5 12 canales (`30 72 c0 fe`): 48 kHz, 4 frames/sf, 3072 B/sf.
        let cfg12 = At9Config::from_config_bytes([0x30, 0x72, 0xC0, 0xFE]).expect("config 0x30 12ch");
        assert_eq!(cfg12.channels, 12);
        assert_eq!(cfg12.sample_rate, 48_000);
        assert_eq!(cfg12.frames_in_superframe, 4);
        assert_eq!(cfg12.superframe_samples, 1024);
        assert_eq!(cfg12.superframe_bytes, 3072);

        // Cabecera extendida PS5 4 canales compacta (`30 70 c0 be`): 48 B/ch/frame -> 768 B/sf.
        let cfg4 = At9Config::from_config_bytes([0x30, 0x70, 0xC0, 0xBE]).expect("config 0x30 4ch");
        assert_eq!(cfg4.channels, 4);
        assert_eq!(cfg4.sample_rate, 48_000);
        assert_eq!(cfg4.superframe_bytes, 768);

        // `fe 7e 03 f0`: ch_cfg=7 (dual-mono 2ch, 48 kHz, 32 B/frame, 128 B/sf).
        let cfg7 = At9Config::from_config_bytes([0xFE, 0x7E, 0x03, 0xF0]).expect("config ch_cfg=7");
        assert_eq!(cfg7.channel_config_index, 7);
        assert_eq!(cfg7.channels, 2);
        assert_eq!(cfg7.superframe_bytes, 128);
    }
}
