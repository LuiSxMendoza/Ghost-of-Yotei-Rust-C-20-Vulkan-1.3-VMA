// Salida de audio nativa de Windows via WASAPI (modo compartido) para libSceAudioOut2.
//
// Diseno (Fase 12):
// - Inicializa WASAPI en modo compartido (AUDCLNT_SHAREMODE_SHARED) a la frecuencia de mezcla
//   del sistema (tipicamente 48 kHz estereo float32) desde un hilo dedicado con COM MTA.
// - Mantiene un ring buffer acotado thread-safe (~150 ms de holgura) completamente desacoplado
//   de Rust/Mutex<HleDispatcher> (BLK-015): si el buffer se llena, descarta/sobrescribe sin
//   bloquear nunca al hilo invitado; si se vacia (underrun), emite silencio limpio sin chasquidos.
// - Convierte automaticamente PCM S16LE o Float32 de PS5 (1/2/6/8/12 canales) con downmix
//   estereo ITU-R y remuestreo lineal si la frecuencia de mezcla del host difiere de 48 kHz.
// - Tolerante a ausencia de hardware de audio o modo silenciado (--mute / --boot-probe / smoke).

#pragma once

#include <atomic>
#include <cstddef>
#include <cstdint>
#include <mutex>
#include <string>
#include <vector>

namespace yotei::audio {

/// Estadisticas atomicas del sink WASAPI para telemetria y diagnostico.
struct WasapiAudioStats {
    bool initialized = false;
    bool muted = false;
    std::uint32_t mix_sample_rate = 0;
    std::uint32_t mix_channels = 0;
    std::uint64_t frames_pushed = 0;
    std::uint64_t frames_played = 0;
    std::uint64_t drops = 0;
    std::uint64_t underruns = 0;
};

/// Sink de audio WASAPI en modo compartido con ring buffer acotado y cierre anti-UAF.
class WasapiAudioOut {
public:
    WasapiAudioOut() = default;
    ~WasapiAudioOut();

    WasapiAudioOut(const WasapiAudioOut&) = delete;
    WasapiAudioOut& operator=(const WasapiAudioOut&) = delete;

    /// Inicializa el dispositivo de salida WASAPI y arranca el hilo de reproduccion.
    /// Si `muted == true` o no hay dispositivo de audio disponible, retorna `false` de forma
    /// segura y el sink queda en modo silencioso no bloqueante.
    bool initialize(bool muted = false);

    /// Detiene el hilo de reproduccion, espera su salida (anti-UAF) y libera WASAPI/COM.
    void shutdown() noexcept;

    /// Encola bloques PCM reales (int16 o float32, N canales) en el ring buffer estereo.
    /// Nunca bloquea al hilo invocador: si no hay espacio, descarta el excedente.
    void push_pcm(const void* data,
                  std::size_t byte_len,
                  std::uint32_t sample_rate,
                  std::uint32_t channels,
                  bool is_float32,
                  float volume = 1.0f);

    /// Callback FFI C compatible con `YoteiAudioOut2Hooks::push_pcm_fn`.
    static void ffi_push_pcm(const void* data,
                             std::size_t byte_len,
                             std::uint32_t sample_rate,
                             std::uint32_t channels,
                             std::uint32_t is_float32,
                             float volume,
                             void* user_ctx);

    [[nodiscard]] bool is_active() const noexcept {
        return active_.load(std::memory_order_acquire);
    }
    [[nodiscard]] bool is_muted() const noexcept {
        return muted_.load(std::memory_order_acquire);
    }
    [[nodiscard]] WasapiAudioStats stats() const noexcept;
    [[nodiscard]] const std::string& last_error() const noexcept { return last_error_; }

private:
    void playback_thread_proc();

    // Ring buffer circular acotado de muestras estereo float32 intercaladas (L, R).
    // Fase 29: capacidad de ~600 ms a 48 kHz (28800 frames estereo) con pre-buffering inicial
    // de ~85 ms (4096 frames) y re-buffering de 64 ms (3072 frames, superior al buffer WASAPI
    // de 40 ms) para evitar cascadas de vaciado bajo carga 3D sostenida.
    // Fase 31: subir pre-buffering a ~128 ms (6144 frames) y re-buffering a ~85 ms (4096 frames)
    // para absorber pausas de compilacion cold de pipelines sin cascadas de underruns WASAPI.
    static constexpr std::size_t kRingCapacityFrames = 28800;
    static constexpr std::size_t kPrebufferFrames = 6144;
    static constexpr std::size_t kRebufferFrames = 4096;

    mutable std::mutex ring_mutex_;
    std::vector<float> ring_stereo_;
    std::size_t ring_read_frame_ = 0;
    std::size_t ring_write_frame_ = 0;
    std::size_t ring_count_frames_ = 0;
    bool prebuffering_ = true;
    bool initial_prebuffer_ = true;
    bool need_fade_in_ = true;
    float last_out_l_ = 0.0f;
    float last_out_r_ = 0.0f;

    void* thread_handle_ = nullptr;
    std::atomic<bool> stop_requested_{false};
    std::atomic<bool> active_{false};
    std::atomic<bool> muted_{true};
    std::atomic<bool> thread_ready_{false};
    std::atomic<bool> thread_init_ok_{false};

    std::atomic<std::uint32_t> mix_sample_rate_{48000};
    std::atomic<std::uint32_t> mix_channels_{2};
    std::atomic<std::uint64_t> frames_pushed_{0};
    std::atomic<std::uint64_t> frames_played_{0};
    std::atomic<std::uint64_t> drops_{0};
    std::atomic<std::uint64_t> underruns_{0};
    std::string last_error_;
};

} // namespace yotei::audio
