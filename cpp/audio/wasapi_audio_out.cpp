// Implementacion del sink de audio WASAPI en modo compartido (Windows SDK nativo).
//
// Flujo del pipeline:
//   libSceAudioOut2 (Rust, fuera de Mutex<HleDispatcher>) -> ffi_push_pcm()
//     -> downmix a estereo float32 + resampleo lineal si difiere de mix_sample_rate_
//     -> ring buffer acotado (~150 ms, descarta sin bloquear si se llena)
//     -> hilo dedicado WASAPI (AUDCLNT_SHAREMODE_SHARED, event-driven o polling 5 ms)
//     -> IAudioRenderClient::GetBuffer / ReleaseBuffer (silencio suave en underrun).

#include "audio/wasapi_audio_out.hpp"

#include <windows.h>
#include <audioclient.h>
#include <mmdeviceapi.h>
#include <ksmedia.h>

#include <algorithm>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <cstring>

namespace yotei::audio {

namespace {

// GUIDs estaticos de WASAPI para evitar dependencias externas adicionales.
const CLSID kClsidMMDeviceEnumerator = {
    0xBCDE0395, 0xE52F, 0x467C, {0x8E, 0x3D, 0xC4, 0x57, 0x92, 0x91, 0x69, 0x2E}
};
const IID kIidIMMDeviceEnumerator = {
    0xA95664D2, 0x9614, 0x4F35, {0xA7, 0x46, 0xDE, 0x8D, 0xB6, 0x36, 0x17, 0xE6}
};
const IID kIidIAudioClient = {
    0x1CB9AD4C, 0xDBFA, 0x4C32, {0xB1, 0x78, 0xC2, 0xF5, 0x68, 0xA7, 0x03, 0xB2}
};
const IID kIidIAudioRenderClient = {
    0xF294ACFC, 0x3146, 0x4483, {0xA7, 0xBF, 0xAD, 0xDC, 0xA7, 0xC2, 0x60, 0xE2}
};

inline float clamp_sample(float v) noexcept {
    if (!std::isfinite(v)) return 0.0f;
    if (v > 1.0f) return 1.0f;
    if (v < -1.0f) return -1.0f;
    return v;
}

// Convierte una muestra de 1..N canales a par estereo (L, R) aplicando downmix ITU-R BS.775.
inline void downmix_frame_to_stereo(const float* frame_ch, std::uint32_t ch, float& out_l, float& out_r) noexcept {
    if (ch == 0) {
        out_l = 0.0f;
        out_r = 0.0f;
    } else if (ch == 1) {
        out_l = frame_ch[0];
        out_r = frame_ch[0];
    } else if (ch == 2) {
        out_l = frame_ch[0];
        out_r = frame_ch[1];
    } else if (ch == 6) {
        // 5.1 estandar: FL, FR, FC, LFE, BL, BR
        constexpr float kCenter = 0.70710678f;
        constexpr float kSurround = 0.70710678f;
        out_l = frame_ch[0] + kCenter * frame_ch[2] + kSurround * frame_ch[4];
        out_r = frame_ch[1] + kCenter * frame_ch[2] + kSurround * frame_ch[5];
    } else if (ch >= 8) {
        // 7.1 / 7.1.4 (incluyendo 12 canales PS5): mezcla FL/FR + FC + surrounds + traseros.
        constexpr float kCenter = 0.70710678f;
        constexpr float kSurround = 0.5f;
        out_l = frame_ch[0] + kCenter * frame_ch[2] + kSurround * (frame_ch[4] + frame_ch[6]);
        out_r = frame_ch[1] + kCenter * frame_ch[2] + kSurround * (frame_ch[5] + frame_ch[7]);
    } else {
        // 3..5 canales: mezcla pares/impares.
        float l = frame_ch[0];
        float r = frame_ch[1];
        for (std::uint32_t c = 2; c < ch; ++c) {
            if ((c & 1u) == 0u) {
                l += 0.5f * frame_ch[c];
            } else {
                r += 0.5f * frame_ch[c];
            }
        }
        out_l = l;
        out_r = r;
    }
    out_l = clamp_sample(out_l);
    out_r = clamp_sample(out_r);
}

bool is_mix_format_float32(const WAVEFORMATEX* fmt) noexcept {
    if (fmt == nullptr) return false;
    if (fmt->wFormatTag == WAVE_FORMAT_IEEE_FLOAT && fmt->wBitsPerSample == 32) {
        return true;
    }
    if (fmt->wFormatTag == WAVE_FORMAT_EXTENSIBLE && fmt->cbSize >= 22) {
        const auto* ext = reinterpret_cast<const WAVEFORMATEXTENSIBLE*>(fmt);
        return IsEqualGUID(ext->SubFormat, KSDATAFORMAT_SUBTYPE_IEEE_FLOAT) && fmt->wBitsPerSample == 32;
    }
    return false;
}

bool is_mix_format_pcm16(const WAVEFORMATEX* fmt) noexcept {
    if (fmt == nullptr) return false;
    if (fmt->wFormatTag == WAVE_FORMAT_PCM && fmt->wBitsPerSample == 16) {
        return true;
    }
    if (fmt->wFormatTag == WAVE_FORMAT_EXTENSIBLE && fmt->cbSize >= 22) {
        const auto* ext = reinterpret_cast<const WAVEFORMATEXTENSIBLE*>(fmt);
        return IsEqualGUID(ext->SubFormat, KSDATAFORMAT_SUBTYPE_PCM) && fmt->wBitsPerSample == 16;
    }
    return false;
}

} // namespace

WasapiAudioOut::~WasapiAudioOut() {
    shutdown();
}

bool WasapiAudioOut::initialize(bool muted) {
    shutdown();
    last_error_.clear();
    muted_.store(muted, std::memory_order_release);
    if (muted) {
        return false;
    }

    {
        std::lock_guard<std::mutex> lk(ring_mutex_);
        ring_stereo_.assign(kRingCapacityFrames * 2u, 0.0f);
        ring_read_frame_ = 0;
        ring_write_frame_ = 0;
        ring_count_frames_ = 0;
        prebuffering_ = true;
        last_out_l_ = 0.0f;
        last_out_r_ = 0.0f;
    }

    stop_requested_.store(false, std::memory_order_release);
    thread_ready_.store(false, std::memory_order_release);
    thread_init_ok_.store(false, std::memory_order_release);

    auto proc = [](LPVOID param) -> DWORD {
        auto* self = static_cast<WasapiAudioOut*>(param);
        self->playback_thread_proc();
        return 0;
    };

    HANDLE h = CreateThread(nullptr, 0, proc, this, 0, nullptr);
    if (h == nullptr) {
        last_error_ = "CreateThread fallo al iniciar hilo WASAPI";
        return false;
    }
    // Fase 31: priorizar el hilo de drenaje WASAPI sobre los workers de compilacion/CPU.
    SetThreadPriority(h, THREAD_PRIORITY_HIGHEST);
    thread_handle_ = h;

    // Esperar brevemente a que el hilo WASAPI termine la inicializacion COM/dispositivo.
    for (int i = 0; i < 100 && !thread_ready_.load(std::memory_order_acquire); ++i) {
        Sleep(5);
    }

    if (!thread_init_ok_.load(std::memory_order_acquire)) {
        shutdown();
        return false;
    }
    return true;
}

void WasapiAudioOut::shutdown() noexcept {
    stop_requested_.store(true, std::memory_order_release);
    active_.store(false, std::memory_order_release);
    if (thread_handle_ != nullptr) {
        HANDLE h = static_cast<HANDLE>(thread_handle_);
        WaitForSingleObject(h, 2000);
        CloseHandle(h);
        thread_handle_ = nullptr;
    }
}

void WasapiAudioOut::push_pcm(const void* data,
                              std::size_t byte_len,
                              std::uint32_t sample_rate,
                              std::uint32_t channels,
                              bool is_float32,
                              float volume) {
    if (data == nullptr || byte_len == 0 || channels == 0) {
        return;
    }
    if (muted_.load(std::memory_order_acquire) || !active_.load(std::memory_order_acquire)) {
        return;
    }

    const std::uint32_t clamped_ch = (channels > 16u) ? 16u : channels;
    const std::size_t bytes_per_sample = is_float32 ? sizeof(float) : sizeof(std::int16_t);
    const std::size_t frame_bytes = static_cast<std::size_t>(channels) * bytes_per_sample;
    if (frame_bytes == 0 || byte_len < frame_bytes) {
        return;
    }
    const std::size_t src_frames = byte_len / frame_bytes;
    if (src_frames == 0) {
        return;
    }

    const std::uint32_t src_sr = (sample_rate >= 8000u && sample_rate <= 192000u) ? sample_rate : 48000u;
    const std::uint32_t dst_sr = mix_sample_rate_.load(std::memory_order_acquire);
    const float vol = (std::isfinite(volume) && volume >= 0.0f) ? (volume > 2.0f ? 2.0f : volume) : 1.0f;

    // Convertimos y hacemos downmix a estereo en un vector temporal local (fuera del lock).
    std::vector<float> tmp_stereo;
    tmp_stereo.reserve(src_frames * 2u);
    float ch_buf[16]{};

    const auto* raw_bytes = static_cast<const std::uint8_t*>(data);
    for (std::size_t f = 0; f < src_frames; ++f) {
        const std::uint8_t* fptr = raw_bytes + f * frame_bytes;
        if (is_float32) {
            for (std::uint32_t c = 0; c < clamped_ch; ++c) {
                float s = 0.0f;
                std::memcpy(&s, fptr + static_cast<std::size_t>(c) * 4u, 4u);
                ch_buf[c] = s * vol;
            }
        } else {
            for (std::uint32_t c = 0; c < clamped_ch; ++c) {
                std::int16_t s16 = 0;
                std::memcpy(&s16, fptr + static_cast<std::size_t>(c) * 2u, 2u);
                ch_buf[c] = (static_cast<float>(s16) / 32768.0f) * vol;
            }
        }
        float l = 0.0f;
        float r = 0.0f;
        downmix_frame_to_stereo(ch_buf, clamped_ch, l, r);
        tmp_stereo.push_back(l);
        tmp_stereo.push_back(r);
    }

    // Remuestreo lineal ligero si el endpoint WASAPI no corre exactamente a `src_sr`.
    const float* push_ptr = tmp_stereo.data();
    std::size_t push_frames = src_frames;
    std::vector<float> resampled;
    if (dst_sr != 0 && dst_sr != src_sr && src_frames >= 2) {
        const double ratio = static_cast<double>(src_sr) / static_cast<double>(dst_sr);
        const std::size_t out_frames = std::max<std::size_t>(
            1u, static_cast<std::size_t>(std::llround(static_cast<double>(src_frames) / ratio)));
        resampled.resize(out_frames * 2u);
        for (std::size_t i = 0; i < out_frames; ++i) {
            const double pos = static_cast<double>(i) * ratio;
            const std::size_t i0 = std::min<std::size_t>(static_cast<std::size_t>(pos), src_frames - 1u);
            const std::size_t i1 = std::min<std::size_t>(i0 + 1u, src_frames - 1u);
            const float frac = static_cast<float>(pos - static_cast<double>(i0));
            resampled[i * 2u] = tmp_stereo[i0 * 2u] * (1.0f - frac) + tmp_stereo[i1 * 2u] * frac;
            resampled[i * 2u + 1u] = tmp_stereo[i0 * 2u + 1u] * (1.0f - frac) + tmp_stereo[i1 * 2u + 1u] * frac;
        }
        push_ptr = resampled.data();
        push_frames = out_frames;
    }

    // Insercion acotada en el ring buffer: si no hay espacio, descartamos las muestras
    // mas antiguas para mantener baja latencia sin bloquear nunca al hilo de audio invitado.
    std::lock_guard<std::mutex> lk(ring_mutex_);
    if (ring_stereo_.empty()) {
        return;
    }
    if (push_frames >= kRingCapacityFrames) {
        // Bloque mas grande que el anillo: conservar los ultimos frames.
        const std::size_t skip = push_frames - kRingCapacityFrames;
        drops_.fetch_add(skip + ring_count_frames_, std::memory_order_relaxed);
        std::memcpy(ring_stereo_.data(), push_ptr + skip * 2u, kRingCapacityFrames * 2u * sizeof(float));
        ring_read_frame_ = 0;
        ring_write_frame_ = 0;
        ring_count_frames_ = kRingCapacityFrames;
        frames_pushed_.fetch_add(kRingCapacityFrames, std::memory_order_relaxed);
        return;
    }

    const std::size_t free_frames = kRingCapacityFrames - ring_count_frames_;
    if (push_frames > free_frames) {
        const std::size_t overflow = push_frames - free_frames;
        ring_read_frame_ = (ring_read_frame_ + overflow) % kRingCapacityFrames;
        ring_count_frames_ -= overflow;
        drops_.fetch_add(overflow, std::memory_order_relaxed);
    }

    const std::size_t first_chunk = std::min(push_frames, kRingCapacityFrames - ring_write_frame_);
    std::memcpy(ring_stereo_.data() + ring_write_frame_ * 2u, push_ptr, first_chunk * 2u * sizeof(float));
    if (push_frames > first_chunk) {
        const std::size_t second_chunk = push_frames - first_chunk;
        std::memcpy(ring_stereo_.data(), push_ptr + first_chunk * 2u, second_chunk * 2u * sizeof(float));
    }
    ring_write_frame_ = (ring_write_frame_ + push_frames) % kRingCapacityFrames;
    ring_count_frames_ += push_frames;
    frames_pushed_.fetch_add(push_frames, std::memory_order_relaxed);
}

void WasapiAudioOut::ffi_push_pcm(const void* data,
                                  std::size_t byte_len,
                                  std::uint32_t sample_rate,
                                  std::uint32_t channels,
                                  std::uint32_t is_float32,
                                  float volume,
                                  void* user_ctx) {
    if (user_ctx == nullptr) {
        return;
    }
    auto* self = static_cast<WasapiAudioOut*>(user_ctx);
    self->push_pcm(data, byte_len, sample_rate, channels, is_float32 != 0u, volume);
}

WasapiAudioStats WasapiAudioOut::stats() const noexcept {
    WasapiAudioStats s{};
    s.initialized = active_.load(std::memory_order_acquire) || thread_init_ok_.load(std::memory_order_acquire);
    s.muted = muted_.load(std::memory_order_acquire);
    s.mix_sample_rate = mix_sample_rate_.load(std::memory_order_acquire);
    s.mix_channels = mix_channels_.load(std::memory_order_acquire);
    s.frames_pushed = frames_pushed_.load(std::memory_order_relaxed);
    s.frames_played = frames_played_.load(std::memory_order_relaxed);
    s.drops = drops_.load(std::memory_order_relaxed);
    s.underruns = underruns_.load(std::memory_order_relaxed);
    return s;
}

void WasapiAudioOut::playback_thread_proc() {
    SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
    const HRESULT hr_com = CoInitializeEx(nullptr, COINIT_MULTITHREADED);
    const bool com_owned = (hr_com == S_OK || hr_com == S_FALSE);

    IMMDeviceEnumerator* enumerator = nullptr;
    IMMDevice* device = nullptr;
    IAudioClient* audio_client = nullptr;
    IAudioRenderClient* render_client = nullptr;
    WAVEFORMATEX* mix_fmt = nullptr;
    HANDLE buffer_event = nullptr;

    auto cleanup = [&]() {
        active_.store(false, std::memory_order_release);
        if (audio_client != nullptr) {
            audio_client->Stop();
        }
        if (buffer_event != nullptr) {
            CloseHandle(buffer_event);
            buffer_event = nullptr;
        }
        if (mix_fmt != nullptr) {
            CoTaskMemFree(mix_fmt);
            mix_fmt = nullptr;
        }
        if (render_client != nullptr) {
            render_client->Release();
            render_client = nullptr;
        }
        if (audio_client != nullptr) {
            audio_client->Release();
            audio_client = nullptr;
        }
        if (device != nullptr) {
            device->Release();
            device = nullptr;
        }
        if (enumerator != nullptr) {
            enumerator->Release();
            enumerator = nullptr;
        }
        if (com_owned) {
            CoUninitialize();
        }
    };

    HRESULT hr = CoCreateInstance(
        kClsidMMDeviceEnumerator, nullptr, CLSCTX_ALL, kIidIMMDeviceEnumerator, reinterpret_cast<void**>(&enumerator));
    if (FAILED(hr) || enumerator == nullptr) {
        last_error_ = "WASAPI: CoCreateInstance(MMDeviceEnumerator) fallo";
        thread_ready_.store(true, std::memory_order_release);
        cleanup();
        return;
    }

    hr = enumerator->GetDefaultAudioEndpoint(eRender, eConsole, &device);
    if (FAILED(hr) || device == nullptr) {
        last_error_ = "WASAPI: sin dispositivo de salida de audio conectado";
        thread_ready_.store(true, std::memory_order_release);
        cleanup();
        return;
    }

    hr = device->Activate(kIidIAudioClient, CLSCTX_ALL, nullptr, reinterpret_cast<void**>(&audio_client));
    if (FAILED(hr) || audio_client == nullptr) {
        last_error_ = "WASAPI: IMMDevice::Activate(IAudioClient) fallo";
        thread_ready_.store(true, std::memory_order_release);
        cleanup();
        return;
    }

    hr = audio_client->GetMixFormat(&mix_fmt);
    if (FAILED(hr) || mix_fmt == nullptr) {
        last_error_ = "WASAPI: IAudioClient::GetMixFormat fallo";
        thread_ready_.store(true, std::memory_order_release);
        cleanup();
        return;
    }

    const bool out_is_f32 = is_mix_format_float32(mix_fmt);
    const bool out_is_s16 = !out_is_f32 && is_mix_format_pcm16(mix_fmt);
    if (!out_is_f32 && !out_is_s16) {
        last_error_ = "WASAPI: formato de mezcla no soportado (requiere float32 o PCM16)";
        thread_ready_.store(true, std::memory_order_release);
        cleanup();
        return;
    }

    const std::uint32_t out_channels = std::max<std::uint32_t>(1u, mix_fmt->nChannels);
    mix_sample_rate_.store(mix_fmt->nSamplesPerSec, std::memory_order_release);
    mix_channels_.store(out_channels, std::memory_order_release);

    // Buffer de 40 ms en modo compartido manejado por evento para minimizar `avail` por callback y underruns.
    constexpr REFERENCE_TIME kBufferDuration100ns = 40 * 10000;
    buffer_event = CreateEventW(nullptr, FALSE, FALSE, nullptr);
    DWORD stream_flags = (buffer_event != nullptr) ? AUDCLNT_STREAMFLAGS_EVENTCALLBACK : 0;

    hr = audio_client->Initialize(
        AUDCLNT_SHAREMODE_SHARED, stream_flags, kBufferDuration100ns, 0, mix_fmt, nullptr);
    if (FAILED(hr) && stream_flags != 0) {
        // Fallback sin EVENTCALLBACK si el driver no lo soporta en modo compartido.
        stream_flags = 0;
        hr = audio_client->Initialize(
            AUDCLNT_SHAREMODE_SHARED, 0, kBufferDuration100ns, 0, mix_fmt, nullptr);
    }
    if (FAILED(hr)) {
        last_error_ = "WASAPI: IAudioClient::Initialize (SHARED) fallo";
        thread_ready_.store(true, std::memory_order_release);
        cleanup();
        return;
    }

    if (stream_flags != 0 && buffer_event != nullptr) {
        hr = audio_client->SetEventHandle(buffer_event);
        if (FAILED(hr)) {
            stream_flags = 0;
        }
    }

    UINT32 buffer_frame_count = 0;
    hr = audio_client->GetBufferSize(&buffer_frame_count);
    if (FAILED(hr) || buffer_frame_count == 0) {
        last_error_ = "WASAPI: IAudioClient::GetBufferSize fallo";
        thread_ready_.store(true, std::memory_order_release);
        cleanup();
        return;
    }

    hr = audio_client->GetService(kIidIAudioRenderClient, reinterpret_cast<void**>(&render_client));
    if (FAILED(hr) || render_client == nullptr) {
        last_error_ = "WASAPI: GetService(IAudioRenderClient) fallo";
        thread_ready_.store(true, std::memory_order_release);
        cleanup();
        return;
    }

    // Pre-rellenar con silencio antes de Start() para evitar ruido inicial.
    BYTE* init_buf = nullptr;
    if (SUCCEEDED(render_client->GetBuffer(buffer_frame_count, &init_buf)) && init_buf != nullptr) {
        render_client->ReleaseBuffer(buffer_frame_count, AUDCLNT_BUFFERFLAGS_SILENT);
    }

    hr = audio_client->Start();
    if (FAILED(hr)) {
        last_error_ = "WASAPI: IAudioClient::Start fallo";
        thread_ready_.store(true, std::memory_order_release);
        cleanup();
        return;
    }

    active_.store(true, std::memory_order_release);
    thread_init_ok_.store(true, std::memory_order_release);
    thread_ready_.store(true, std::memory_order_release);

    std::vector<float> pull_stereo;
    pull_stereo.reserve(static_cast<std::size_t>(buffer_frame_count) * 2u);

    while (!stop_requested_.load(std::memory_order_acquire)) {
        if (stream_flags != 0 && buffer_event != nullptr) {
            WaitForSingleObject(buffer_event, 20);
        } else {
            Sleep(5);
        }
        if (stop_requested_.load(std::memory_order_acquire)) {
            break;
        }

        UINT32 padding = 0;
        hr = audio_client->GetCurrentPadding(&padding);
        if (FAILED(hr)) {
            break;
        }
        if (padding >= buffer_frame_count) {
            continue;
        }
        const UINT32 avail = buffer_frame_count - padding;
        if (avail == 0) {
            continue;
        }

        BYTE* dst_raw = nullptr;
        hr = render_client->GetBuffer(avail, &dst_raw);
        if (FAILED(hr) || dst_raw == nullptr) {
            break;
        }

        std::size_t got_frames = 0;
        bool had_underrun = false;
        bool apply_fade_in = false;
        float fade_l = 0.0f;
        float fade_r = 0.0f;
        pull_stereo.resize(static_cast<std::size_t>(avail) * 2u);

        {
            std::lock_guard<std::mutex> lk(ring_mutex_);
            // Pre-buffering inicial (~64 ms) y re-buffering corto (~21 ms) tras un vaciado.
            if (prebuffering_) {
                const std::size_t target_prebuf = initial_prebuffer_ ? kPrebufferFrames : kRebufferFrames;
                if (ring_count_frames_ >= target_prebuf) {
                    prebuffering_ = false;
                    initial_prebuffer_ = false;
                    need_fade_in_ = true;
                }
            }
            got_frames = prebuffering_ ? 0u : std::min<std::size_t>(avail, ring_count_frames_);
            if (got_frames > 0) {
                const std::size_t first_chunk = std::min(got_frames, kRingCapacityFrames - ring_read_frame_);
                std::memcpy(pull_stereo.data(), ring_stereo_.data() + ring_read_frame_ * 2u, first_chunk * 2u * sizeof(float));
                if (got_frames > first_chunk) {
                    const std::size_t second_chunk = got_frames - first_chunk;
                    std::memcpy(pull_stereo.data() + first_chunk * 2u, ring_stereo_.data(), second_chunk * 2u * sizeof(float));
                }
                ring_read_frame_ = (ring_read_frame_ + got_frames) % kRingCapacityFrames;
                ring_count_frames_ -= got_frames;
                if (need_fade_in_) {
                    apply_fade_in = true;
                    need_fade_in_ = false;
                }
                last_out_l_ = pull_stereo[(got_frames - 1u) * 2u];
                last_out_r_ = pull_stereo[(got_frames - 1u) * 2u + 1u];
            }
            if (got_frames < avail) {
                had_underrun = true;
                fade_l = last_out_l_;
                fade_r = last_out_r_;
                last_out_l_ = 0.0f;
                last_out_r_ = 0.0f;
                if (!prebuffering_ && ring_count_frames_ == 0u) {
                    // Re-activar pre-buffering suave tras un vaciado real del anillo.
                    prebuffering_ = true;
                    need_fade_in_ = true;
                }
            }
        }

        if (apply_fade_in && got_frames > 0) {
            const std::size_t ramp = std::min<std::size_t>(got_frames, 32u);
            for (std::size_t i = 0; i < ramp; ++i) {
                const float t = static_cast<float>(i + 1u) / static_cast<float>(ramp + 1u);
                pull_stereo[i * 2u] *= t;
                pull_stereo[i * 2u + 1u] *= t;
            }
        }

        if (got_frames == 0 && std::fabs(fade_l) < 1e-5f && std::fabs(fade_r) < 1e-5f) {
            // Silencio limpio sin chasquidos cuando no hay audio en el ring o esta pre-buffereando.
            // No contamos como underrun las iteraciones mientras se re-acumula el prebuffer.
            render_client->ReleaseBuffer(avail, AUDCLNT_BUFFERFLAGS_SILENT);
            continue;
        }

        if (had_underrun) {
            // Rampa exponencial corta en las primeras 32 muestras faltantes para evitar clics.
            const std::size_t missing = static_cast<std::size_t>(avail) - got_frames;
            const std::size_t fade_len = std::min<std::size_t>(missing, 32u);
            for (std::size_t i = 0; i < fade_len; ++i) {
                const float t = 1.0f - static_cast<float>(i + 1u) / static_cast<float>(fade_len + 1u);
                pull_stereo[(got_frames + i) * 2u] = fade_l * t;
                pull_stereo[(got_frames + i) * 2u + 1u] = fade_r * t;
            }
            for (std::size_t i = fade_len; i < missing; ++i) {
                pull_stereo[(got_frames + i) * 2u] = 0.0f;
                pull_stereo[(got_frames + i) * 2u + 1u] = 0.0f;
            }
            if (frames_pushed_.load(std::memory_order_relaxed) > 0) {
                underruns_.fetch_add(1, std::memory_order_relaxed);
            }
        }

        // Volcar al buffer del mezclador WASAPI respetando `out_channels` y formato (float32 / PCM16).
        if (out_is_f32) {
            auto* out_f = reinterpret_cast<float*>(dst_raw);
            for (UINT32 f = 0; f < avail; ++f) {
                const float l = pull_stereo[static_cast<std::size_t>(f) * 2u];
                const float r = pull_stereo[static_cast<std::size_t>(f) * 2u + 1u];
                if (out_channels == 1u) {
                    out_f[f] = 0.5f * (l + r);
                } else {
                    float* dst_frame = out_f + static_cast<std::size_t>(f) * out_channels;
                    dst_frame[0] = l;
                    dst_frame[1] = r;
                    for (std::uint32_t c = 2u; c < out_channels; ++c) {
                        dst_frame[c] = 0.0f;
                    }
                }
            }
        } else {
            auto* out_s16 = reinterpret_cast<std::int16_t*>(dst_raw);
            for (UINT32 f = 0; f < avail; ++f) {
                const float l = clamp_sample(pull_stereo[static_cast<std::size_t>(f) * 2u]);
                const float r = clamp_sample(pull_stereo[static_cast<std::size_t>(f) * 2u + 1u]);
                if (out_channels == 1u) {
                    out_s16[f] = static_cast<std::int16_t>(0.5f * (l + r) * 32767.0f);
                } else {
                    std::int16_t* dst_frame = out_s16 + static_cast<std::size_t>(f) * out_channels;
                    dst_frame[0] = static_cast<std::int16_t>(l * 32767.0f);
                    dst_frame[1] = static_cast<std::int16_t>(r * 32767.0f);
                    for (std::uint32_t c = 2u; c < out_channels; ++c) {
                        dst_frame[c] = 0;
                    }
                }
            }
        }

        render_client->ReleaseBuffer(avail, 0);
        frames_played_.fetch_add(got_frames, std::memory_order_relaxed);
    }

    cleanup();
}

} // namespace yotei::audio
