// Implementacion del puente nativo LibAtrac9 (MIT) para decodificacion ATRAC9 exacta.

#include "audio/atrac9_host_decoder.hpp"

#include <algorithm>
#include <cstdlib>
#include <cstring>

extern "C" {
#include "decinit.h"
#include "decoder.h"
#include "structures.h"
}

namespace yotei::audio {

namespace {

// Mutex global para serializar `InitDecoder` porque LibAtrac9 rellena tablas
// estaticas compartidas (Huffman/MDCT/gradientes) durante la inicializacion.
std::mutex& libatrac9_init_mutex() {
    static std::mutex m;
    return m;
}

bool normalize_at9_config(const std::uint8_t* raw, unsigned char out_be[4]) {
    if (raw == nullptr) {
        return false;
    }
    if (raw[0] == 0xFEu) {
        out_be[0] = raw[0];
        out_be[1] = raw[1];
        out_be[2] = raw[2];
        out_be[3] = raw[3];
        return true;
    }
    if (raw[3] == 0xFEu) {
        out_be[0] = raw[3];
        out_be[1] = raw[2];
        out_be[2] = raw[1];
        out_be[3] = raw[0];
        return true;
    }
    return false;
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
        }
    }
}

std::uint64_t Atrac9HostDecoderManager::create_instance(const std::uint8_t* config_bytes) {
    unsigned char cfg_be[4] = {0, 0, 0, 0};
    if (!normalize_at9_config(config_bytes, cfg_be)) {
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
    inst->channels = info.Channels;
    inst->frame_samples = info.FrameSamples;
    inst->frames_in_superframe = std::max(1, info.FramesInSuperframe);
    inst->superframe_bytes = info.SuperframeSize;
    inst->frame_bytes = std::max(1, info.SuperframeSize / inst->frames_in_superframe);
    inst->scratch_frame_pcm.resize(
        static_cast<std::size_t>(inst->frame_samples) * static_cast<std::size_t>(inst->channels));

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

    std::size_t in_off = 0;
    std::size_t total_smp_out = 0;

    // Decodificamos superframe a superframe respetando el presupuesto de entrada y salida.
    while (in_off + sf_bytes <= in_len && total_smp_out + sf_samples <= out_cap_samples) {
        const std::uint8_t* sf_ptr = in_ptr + in_off;
        std::size_t sf_pos = 0;

        // Comprobacion rapida de silencio todo-cero (ej. `silence_5sec.at9` relleno).
        bool all_zero = true;
        for (std::size_t i = 0; i < sf_bytes; ++i) {
            if (sf_ptr[i] != 0u) {
                all_zero = false;
                break;
            }
        }

        if (all_zero) {
            std::memset(out_s16 + total_smp_out * dst_ch,
                        0,
                        sf_samples * dst_ch * sizeof(std::int16_t));
            in_off += sf_bytes;
            total_smp_out += sf_samples;
            continue;
        }

        bool sf_ok = true;
        for (std::size_t f = 0; f < frames_per_sf; ++f) {
            int bytes_used = 0;
            const std::size_t rem = (sf_pos < sf_bytes) ? (sf_bytes - sf_pos) : 0u;
            if (rem == 0) {
                sf_ok = false;
                break;
            }
            const At9Status st = Decode(
                at9,
                sf_ptr + sf_pos,
                reinterpret_cast<unsigned char*>(inst->scratch_frame_pcm.data()),
                &bytes_used);
            if (st != ERR_SUCCESS || bytes_used <= 0) {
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

        if (!sf_ok) {
            // Si un superframe falla la validacion de bitstream, emitir silencio limpio
            // en ese superframe en lugar de ruido y resincronizar al inicio del siguiente.
            std::memset(out_s16 + total_smp_out * dst_ch,
                        0,
                        sf_samples * dst_ch * sizeof(std::int16_t));
            at9->Frame.IndexInSuperframe = 0;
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
