// Implementacion del puente nativo LibAtrac9 (MIT) para decodificacion ATRAC9 exacta.

#include "audio/atrac9_host_decoder.hpp"

#include <algorithm>
#include <atomic>
#include <cstdlib>
#include <cstring>

extern "C" {
#include "decinit.h"
#include "decoder.h"
#include "structures.h"
}

namespace yotei::audio {

namespace {

constexpr std::size_t kAt9ScratchTailPadBytes = 16u;

// Restablece unicamente los campos escalares/dinamicos de un `Atrac9Handle` tras un
// error de decodificacion sin sobrescribir punteros internos (`Frame`, `Block`, `Config`,
// `Channels[]`, `Mdct.Bits`, `BlockType`, `ChannelCount`).
void reset_at9_dynamic_state(Atrac9Handle* at9) noexcept {
    if (at9 == nullptr) {
        return;
    }
    at9->Frame.IndexInSuperframe = 0;
    const int block_count = std::clamp(
        static_cast<int>(at9->Config.ChannelConfig.BlockCount), 0, MAX_BLOCK_COUNT);
    for (int b = 0; b < block_count; ++b) {
        Block& blk = at9->Frame.Blocks[b];
        blk.FirstInSuperframe = 0;
        blk.ReuseBandParams = 0;
        blk.BandCount = 0;
        blk.StereoBand = 0;
        blk.ExtensionBand = 0;
        blk.QuantizationUnitCount = 0;
        blk.StereoQuantizationUnit = 0;
        blk.ExtensionUnit = 0;
        blk.QuantizationUnitsPrev = 0;
        std::memset(blk.Gradient, 0, sizeof(blk.Gradient));
        blk.GradientMode = 0;
        blk.GradientStartUnit = 0;
        blk.GradientStartValue = 0;
        blk.GradientEndUnit = 0;
        blk.GradientEndValue = 0;
        blk.GradientBoundary = 0;
        blk.PrimaryChannelIndex = 0;
        blk.HasJointStereoSigns = 0;
        std::memset(blk.JointStereoSigns, 0, sizeof(blk.JointStereoSigns));
        blk.BandExtensionEnabled = 0;
        blk.HasExtensionData = 0;
        blk.BexDataLength = 0;
        blk.BexMode = 0;
        const int ch_count = std::clamp(blk.ChannelCount, 0, MAX_BLOCK_CHANNEL_COUNT);
        for (int c = 0; c < ch_count; ++c) {
            Channel& ch = blk.Channels[c];
            std::memset(ch.Mdct.ImdctPrevious, 0, sizeof(ch.Mdct.ImdctPrevious));
            std::memset(ch.Pcm, 0, sizeof(ch.Pcm));
            std::memset(ch.Spectra, 0, sizeof(ch.Spectra));
            ch.CodedQuantUnits = 0;
            ch.ScaleFactorCodingMode = 0;
            std::memset(ch.ScaleFactors, 0, sizeof(ch.ScaleFactors));
            std::memset(ch.ScaleFactorsPrev, 0, sizeof(ch.ScaleFactorsPrev));
            std::memset(ch.Precisions, 0, sizeof(ch.Precisions));
            std::memset(ch.PrecisionsFine, 0, sizeof(ch.PrecisionsFine));
            std::memset(ch.PrecisionMask, 0, sizeof(ch.PrecisionMask));
            std::memset(ch.CodebookSet, 0, sizeof(ch.CodebookSet));
            std::memset(ch.QuantizedSpectra, 0, sizeof(ch.QuantizedSpectra));
            std::memset(ch.QuantizedSpectraFine, 0, sizeof(ch.QuantizedSpectraFine));
            ch.BexMode = 0;
            ch.BexValueCount = 0;
            std::memset(ch.BexValues, 0, sizeof(ch.BexValues));
            ch.Rng.Initialized = 0;
        }
    }
}

// Mutex global para serializar `InitDecoder` porque LibAtrac9 rellena tablas
// estaticas compartidas (Huffman/MDCT/gradientes) durante la inicializacion.
std::mutex& libatrac9_init_mutex() {
    static std::mutex m;
    return m;
}

// Normaliza `configData` (4 bytes) a formato big-endian compatible con LibAtrac9.
// - Formato estandar Sony BE (`0xFE ...`) o LE (`... 0xFE` cuando byte0 != 0x30):
//   si `ch_cfg_idx == 7` (dual-mono de PS5 SDK 9.04, 2 bloques Mono por frame),
//   lo remapea de forma segura a `ch_cfg_idx = 1` ({Mono, Mono}) para evitar OOB
//   en `ChannelConfigs[6]` de LibAtrac9.
// - Formato extendido multicanal / Ambisonics PS5 (`0x30 <sr:4|grp:4> <c0> <fe|be>`):
//   configura un decodificador Mono (`ch_cfg=0`) en modo `multi_mono` y extrae
//   el numero de canales `(grp + 1) * 4` y el tamano de superframe real.
bool normalize_at9_config(const std::uint8_t* raw,
                          unsigned char out_be[4],
                          bool& out_multi_mono,
                          int& out_multi_channels,
                          int& out_multi_sf_bytes) {
    out_multi_mono = false;
    out_multi_channels = 0;
    out_multi_sf_bytes = 0;
    if (raw == nullptr) {
        return false;
    }
    if (raw[0] == 0x30u) {
        const unsigned int sr_idx = (raw[1] >> 4u) & 0x0Fu;
        const int ch = static_cast<int>(((raw[1] & 0x0Fu) + 1u) * 4u);
        const int bytes_per_ch_frame = (raw[3] == 0xBEu) ? 48 : 64;
        const int frame_bytes = std::max(32, ch * bytes_per_ch_frame);
        // Construir configData Mono valido para LibAtrac9 con `FrameBytes` suficiente
        // para cualquier bloque Mono individual dentro del superframe multicanal.
        const unsigned int mono_fb = static_cast<unsigned int>(std::min(2047, std::max(64, bytes_per_ch_frame) - 1));
        out_be[0] = 0xFEu;
        out_be[1] = static_cast<unsigned char>((sr_idx << 4u) | (0u << 1u)); // ch_cfg=0 (Mono), validation=0
        out_be[2] = static_cast<unsigned char>((mono_fb >> 3u) & 0xFFu);
        out_be[3] = static_cast<unsigned char>(((mono_fb & 0x7u) << 5u) | (2u << 3u)); // sf_idx=2 (4 frames)
        out_multi_mono = true;
        out_multi_channels = std::clamp(ch, 1, 36);
        out_multi_sf_bytes = frame_bytes * 4;
        return true;
    }
    if (raw[0] == 0xFEu) {
        out_be[0] = raw[0];
        out_be[1] = raw[1];
        out_be[2] = raw[2];
        out_be[3] = raw[3];
    } else if (raw[3] == 0xFEu) {
        out_be[0] = raw[3];
        out_be[1] = raw[2];
        out_be[2] = raw[1];
        out_be[3] = raw[0];
    } else {
        return false;
    }

    // Remapear ch_cfg_idx == 7 (PS5 dual-mono) -> ch_cfg_idx = 1 ({Mono, Mono}) y limpiar bit de validacion.
    const unsigned int ch_cfg_idx = (out_be[1] >> 1u) & 0x7u;
    if (ch_cfg_idx == 7u) {
        out_be[1] = static_cast<unsigned char>((out_be[1] & 0xF0u) | (1u << 1u));
    } else if (ch_cfg_idx == 6u) {
        out_be[1] = static_cast<unsigned char>((out_be[1] & 0xF0u) | (2u << 1u));
    }
    out_be[1] = static_cast<unsigned char>(out_be[1] & 0xFEu);
    return true;
}

} // namespace

Atrac9HostDecoderManager::~Atrac9HostDecoderManager() {
    shutdown();
}

void Atrac9HostDecoderManager::shutdown() noexcept {
    std::unordered_map<std::uint64_t, std::shared_ptr<Instance>> local;
    {
        std::lock_guard<std::mutex> lk(map_mutex_);
        local.swap(instances_);
    }
    for (auto& kv : local) {
        if (kv.second) {
            std::lock_guard<std::mutex> dlk(kv.second->decode_mutex);
            if (kv.second->at9_handle != nullptr) {
                std::free(kv.second->at9_handle);
                kv.second->at9_handle = nullptr;
            }
            for (void* mh : kv.second->mono_handles) {
                if (mh != nullptr) {
                    std::free(mh);
                }
            }
            kv.second->mono_handles.clear();
        }
    }
}

std::uint64_t Atrac9HostDecoderManager::create_instance(const std::uint8_t* config_bytes) {
    unsigned char cfg_be[4] = {0, 0, 0, 0};
    bool multi_mono = false;
    int multi_ch = 0;
    int multi_sf_bytes = 0;
    if (!normalize_at9_config(config_bytes, cfg_be, multi_mono, multi_ch, multi_sf_bytes)) {
        return 0;
    }

    // Validar ChannelConfigIndex < 6 antes de llamar a LibAtrac9 (tables.c tiene 6 entradas).
    const unsigned int ch_cfg_idx = (cfg_be[1] >> 1u) & 0x7u;
    if (ch_cfg_idx >= 6u) {
        return 0;
    }

    auto* raw_handle = static_cast<Atrac9Handle*>(std::calloc(1, sizeof(Atrac9Handle)));
    if (raw_handle == nullptr) {
        return 0;
    }

    At9Status st = ERR_BAD_CONFIG_DATA;
    CodecInfo info{};
    {
        std::lock_guard<std::mutex> init_lk(libatrac9_init_mutex());
        st = InitDecoder(raw_handle, cfg_be, 16);
        if (st == ERR_SUCCESS) {
            GetCodecInfo(raw_handle, &info);
        }
    }

    if (st != ERR_SUCCESS || info.Channels <= 0 || info.FrameSamples <= 0 || info.SuperframeSize <= 0) {
        std::free(raw_handle);
        return 0;
    }

    auto inst = std::make_shared<Instance>();
    inst->at9_handle = raw_handle;
    inst->multi_mono_mode = multi_mono;
    inst->channels = multi_mono ? multi_ch : info.Channels;
    inst->frame_samples = info.FrameSamples;
    inst->frames_in_superframe = std::max(1, info.FramesInSuperframe);
    inst->superframe_bytes = multi_mono ? multi_sf_bytes : info.SuperframeSize;
    inst->frame_bytes = std::max(1, inst->superframe_bytes / inst->frames_in_superframe);
    inst->scratch_frame_pcm.resize(
        static_cast<std::size_t>(inst->frame_samples) * static_cast<std::size_t>(info.Channels));
    inst->scratch_in_buf.resize(
        static_cast<std::size_t>(inst->superframe_bytes) + kAt9ScratchTailPadBytes, 0u);

    // En `multi_mono_mode`, crear un `Atrac9Handle` independiente por cada canal adicional
    // (el canal 0 reutiliza `at9_handle` y los canales 1..N-1 tienen su propio estado IMDCT).
    if (multi_mono && inst->channels > 1) {
        inst->mono_handles.reserve(static_cast<std::size_t>(inst->channels - 1));
        std::lock_guard<std::mutex> init_lk(libatrac9_init_mutex());
        for (int c = 1; c < inst->channels; ++c) {
            auto* ch_handle = static_cast<Atrac9Handle*>(std::calloc(1, sizeof(Atrac9Handle)));
            if (ch_handle == nullptr || InitDecoder(ch_handle, cfg_be, 16) != ERR_SUCCESS) {
                if (ch_handle != nullptr) {
                    std::free(ch_handle);
                }
                for (void* mh : inst->mono_handles) {
                    std::free(mh);
                }
                inst->mono_handles.clear();
                std::free(raw_handle);
                inst->at9_handle = nullptr;
                return 0;
            }
            inst->mono_handles.push_back(ch_handle);
        }
    }

    std::lock_guard<std::mutex> lk(map_mutex_);
    std::uint64_t h = next_handle_++;
    if (h == 0) {
        h = next_handle_++;
    }
    instances_.emplace(h, std::move(inst));
    return h;
}

void Atrac9HostDecoderManager::destroy_instance(std::uint64_t handle) {
    if (handle == 0) {
        return;
    }
    std::shared_ptr<Instance> inst;
    {
        std::lock_guard<std::mutex> lk(map_mutex_);
        auto it = instances_.find(handle);
        if (it == instances_.end()) {
            return;
        }
        inst = std::move(it->second);
        instances_.erase(it);
    }
    if (inst) {
        std::lock_guard<std::mutex> dlk(inst->decode_mutex);
        if (inst->at9_handle != nullptr) {
            std::free(inst->at9_handle);
            inst->at9_handle = nullptr;
        }
        for (void* mh : inst->mono_handles) {
            if (mh != nullptr) {
                std::free(mh);
            }
        }
        inst->mono_handles.clear();
    }
}

std::int32_t Atrac9HostDecoderManager::decode_superframes(std::uint64_t handle,
                                                          const std::uint8_t* in_ptr,
                                                          std::size_t in_len,
                                                          std::int16_t* out_s16,
                                                          std::size_t out_cap_samples,
                                                          std::uint32_t out_channels,
                                                          std::size_t* out_consumed,
                                                          std::size_t* out_samples) {
    if (out_consumed != nullptr) {
        *out_consumed = 0;
    }
    if (out_samples != nullptr) {
        *out_samples = 0;
    }
    if (handle == 0 || in_ptr == nullptr || out_s16 == nullptr || in_len == 0 || out_cap_samples == 0) {
        return -1;
    }

    std::shared_ptr<Instance> inst;
    {
        std::lock_guard<std::mutex> lk(map_mutex_);
        auto it = instances_.find(handle);
        if (it == instances_.end()) {
            return -2;
        }
        inst = it->second;
    }

    std::lock_guard<std::mutex> dlk(inst->decode_mutex);
    auto* at9 = static_cast<Atrac9Handle*>(inst->at9_handle);
    if (at9 == nullptr) {
        return -3;
    }

    const std::size_t sf_bytes = static_cast<std::size_t>(inst->superframe_bytes);
    const std::size_t frames_per_sf = static_cast<std::size_t>(inst->frames_in_superframe);
    const std::size_t frame_smp = static_cast<std::size_t>(inst->frame_samples);
    const std::size_t sf_samples = frame_smp * frames_per_sf;
    const std::size_t dec_ch = static_cast<std::size_t>(inst->channels);
    const std::size_t dst_ch = std::max<std::size_t>(1u, static_cast<std::size_t>(out_channels));

    if (sf_bytes == 0 || sf_samples == 0 || in_len < sf_bytes || out_cap_samples < sf_samples) {
        return 0;
    }

    if (inst->scratch_in_buf.size() < sf_bytes + kAt9ScratchTailPadBytes) {
        inst->scratch_in_buf.resize(sf_bytes + kAt9ScratchTailPadBytes, 0u);
    }

    std::size_t in_off = 0;
    std::size_t total_smp_out = 0;

    // Decodificamos superframe a superframe respetando el presupuesto de entrada y salida.
    while (in_off + sf_bytes <= in_len && total_smp_out + sf_samples <= out_cap_samples) {
        const std::uint8_t* raw_sf_ptr = in_ptr + in_off;
        std::size_t sf_pos = 0;

        // Comprobacion rapida de silencio todo-cero o patron de silencio PS5 `ch_cfg=7`
        // (`08 00 00 00 00 01 55 00` repetido en streams de silencio de 128 B).
        bool all_zero = true;
        for (std::size_t i = 0; i < sf_bytes; ++i) {
            if (raw_sf_ptr[i] != 0u) {
                all_zero = false;
                break;
            }
        }
        bool is_ps5_ch7_silence = false;
        if (!all_zero && !inst->multi_mono_mode && sf_bytes >= 16u &&
            raw_sf_ptr[0] == 0x08u && raw_sf_ptr[1] == 0x00u && raw_sf_ptr[2] == 0x00u && raw_sf_ptr[3] == 0x00u &&
            raw_sf_ptr[4] == 0x00u && raw_sf_ptr[5] == 0x01u && raw_sf_ptr[6] == 0x55u && raw_sf_ptr[7] == 0x00u &&
            raw_sf_ptr[8] == 0x08u && raw_sf_ptr[13] == 0x01u && raw_sf_ptr[14] == 0x55u && raw_sf_ptr[15] == 0x00u) {
            is_ps5_ch7_silence = true;
        }

        if (all_zero || is_ps5_ch7_silence) {
            std::memset(out_s16 + total_smp_out * dst_ch,
                        0,
                        sf_samples * dst_ch * sizeof(std::int16_t));
            if (is_ps5_ch7_silence) {
                superframes_ok_.fetch_add(1, std::memory_order_relaxed);
            }
            in_off += sf_bytes;
            total_smp_out += sf_samples;
            continue;
        }

        // Copiar el superframe a un buffer scratch con +16 B de relleno en cero para
        // impedir cualquier sobrelectura de `BitReaderCxt` sobre el buffer invitado.
        std::memcpy(inst->scratch_in_buf.data(), raw_sf_ptr, sf_bytes);
        std::memset(inst->scratch_in_buf.data() + sf_bytes, 0, kAt9ScratchTailPadBytes);
        const std::uint8_t* sf_ptr = inst->scratch_in_buf.data();

        bool sf_ok = true;
        if (inst->multi_mono_mode) {
            // Streams multicanal PS5 (`0x30`, p. ej. 12 canales): cada frame contiene
            // `dec_ch` bloques Mono ATRAC9 consecutivos. Cada canal usa su propio
            // `Atrac9Handle` independiente para preservar el overlap-add IMDCT y BandParams.
            std::memset(out_s16 + total_smp_out * dst_ch,
                        0,
                        sf_samples * dst_ch * sizeof(std::int16_t));
            bool any_block_ok = false;
            for (std::size_t f = 0; f < frames_per_sf && sf_pos < sf_bytes; ++f) {
                std::int16_t* dst_frame = out_s16 + (total_smp_out + f * frame_smp) * dst_ch;
                for (std::size_t c = 0; c < dec_ch && sf_pos < sf_bytes; ++c) {
                    Atrac9Handle* ch_at9 = (c == 0)
                        ? at9
                        : static_cast<Atrac9Handle*>(inst->mono_handles[c - 1]);
                    // En ATRAC9, cualquier frame `f > 0` exige `FirstInSuperframe = 0` (bit 7 = 1).
                    // En streams multicanal PS5 `0x30`, pueden aparecer bytes de relleno `0x01` antes
                    // de un bloque de `f > 0`; saltarlos ANTES de llamar a `Decode` evita corromper
                    // `BandParams` del canal en `ch_at9` antes de decodificar el bloque real.
                    if (f > 0 && sf_ptr[sf_pos] == 0x01u) {
                        std::size_t skip_pos = sf_pos;
                        while (skip_pos < sf_bytes && sf_ptr[skip_pos] == 0x01u) {
                            ++skip_pos;
                        }
                        if (skip_pos < sf_bytes && (sf_ptr[skip_pos] & 0x80u) != 0u) {
                            sf_pos = skip_pos;
                        }
                    }
                    const std::size_t rem = sf_bytes - sf_pos;
                    int bytes_used = 0;
                    ch_at9->Frame.IndexInSuperframe = static_cast<int>(f);
                    const At9Status st = DecodeBounded(
                        ch_at9,
                        sf_ptr + sf_pos,
                        static_cast<int>(rem),
                        reinterpret_cast<unsigned char*>(inst->scratch_frame_pcm.data()),
                        &bytes_used);
                    if (st != ERR_SUCCESS || bytes_used <= 0 || static_cast<std::size_t>(bytes_used) > rem) {
                        reset_at9_dynamic_state(ch_at9);
                        break;
                    }
                    sf_pos += static_cast<std::size_t>(bytes_used);
                    any_block_ok = true;
                    if (c < dst_ch) {
                        const std::int16_t* src_mono = inst->scratch_frame_pcm.data();
                        for (std::size_t s = 0; s < frame_smp; ++s) {
                            dst_frame[s * dst_ch + c] = src_mono[s];
                        }
                    }
                }
            }
            sf_ok = any_block_ok;
        } else {
            for (std::size_t f = 0; f < frames_per_sf; ++f) {
                int bytes_used = 0;
                const std::size_t rem = (sf_pos < sf_bytes) ? (sf_bytes - sf_pos) : 0u;
                if (rem == 0) {
                    sf_ok = false;
                    break;
                }
                const At9Status st = DecodeBounded(
                    at9,
                    sf_ptr + sf_pos,
                    static_cast<int>(rem),
                    reinterpret_cast<unsigned char*>(inst->scratch_frame_pcm.data()),
                    &bytes_used);
                if (st != ERR_SUCCESS || bytes_used <= 0 || static_cast<std::size_t>(bytes_used) > rem) {
                    sf_ok = false;
                    break;
                }
                sf_pos += static_cast<std::size_t>(bytes_used);

                // Escribir el frame decodificado adaptando el numero de canales a `dst_ch`.
                std::int16_t* dst_frame = out_s16 + (total_smp_out + f * frame_smp) * dst_ch;
                const std::int16_t* src_frame = inst->scratch_frame_pcm.data();
                if (dec_ch == dst_ch) {
                    std::memcpy(dst_frame, src_frame, frame_smp * dst_ch * sizeof(std::int16_t));
                } else if (dst_ch > dec_ch) {
                    std::memset(dst_frame, 0, frame_smp * dst_ch * sizeof(std::int16_t));
                    for (std::size_t s = 0; s < frame_smp; ++s) {
                        std::memcpy(dst_frame + s * dst_ch, src_frame + s * dec_ch, dec_ch * sizeof(std::int16_t));
                    }
                } else {
                    for (std::size_t s = 0; s < frame_smp; ++s) {
                        std::memcpy(dst_frame + s * dst_ch, src_frame + s * dec_ch, dst_ch * sizeof(std::int16_t));
                    }
                }
            }
        }

        if (!sf_ok) {
            // Decision Fase 20 (`h=2`, ~769 superframes residuales): streams estereo secundarios
            // con cabecera `09 xx xx xx ff fc/fd` (`ch_cfg=7` PS5 remapeado a `1`) que no superan
            // la validacion estricta de `LibAtrac9`. Se mantiene silencio limpio + resincronizacion
            // y se contabiliza de forma honesta en `superframes_failed_` (sin enmascarar como OK).
            std::memset(out_s16 + total_smp_out * dst_ch,
                        0,
                        sf_samples * dst_ch * sizeof(std::int16_t));
            reset_at9_dynamic_state(at9);
            for (void* mh : inst->mono_handles) {
                reset_at9_dynamic_state(static_cast<Atrac9Handle*>(mh));
            }
            superframes_failed_.fetch_add(1, std::memory_order_relaxed);
        } else {
            superframes_ok_.fetch_add(1, std::memory_order_relaxed);
        }

        in_off += sf_bytes;
        total_smp_out += sf_samples;
    }

    if (out_consumed != nullptr) {
        *out_consumed = in_off;
    }
    if (out_samples != nullptr) {
        *out_samples = total_smp_out;
    }
    return 0;
}

std::uint64_t Atrac9HostDecoderManager::ffi_create(const std::uint8_t* config_bytes, void* user_ctx) {
    if (user_ctx == nullptr) {
        return 0;
    }
    return static_cast<Atrac9HostDecoderManager*>(user_ctx)->create_instance(config_bytes);
}

void Atrac9HostDecoderManager::ffi_destroy(std::uint64_t handle, void* user_ctx) {
    if (user_ctx == nullptr) {
        return;
    }
    static_cast<Atrac9HostDecoderManager*>(user_ctx)->destroy_instance(handle);
}

std::int32_t Atrac9HostDecoderManager::ffi_decode(std::uint64_t handle,
                                                  const std::uint8_t* in_ptr,
                                                  std::size_t in_len,
                                                  std::int16_t* out_s16,
                                                  std::size_t out_cap_samples,
                                                  std::uint32_t out_channels,
                                                  std::size_t* out_consumed,
                                                  std::size_t* out_samples,
                                                  void* user_ctx) {
    if (user_ctx == nullptr) {
        return -1;
    }
    return static_cast<Atrac9HostDecoderManager*>(user_ctx)->decode_superframes(
        handle, in_ptr, in_len, out_s16, out_cap_samples, out_channels, out_consumed, out_samples);
}

} // namespace yotei::audio
