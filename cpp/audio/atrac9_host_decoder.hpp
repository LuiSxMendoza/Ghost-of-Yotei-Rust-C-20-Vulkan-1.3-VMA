// Decodificador ATRAC9 nativo (LibAtrac9, licencia MIT) para `libSceAjm`.
//
// Diseno (Fase 13):
// - Encapsula instancias `Atrac9Handle` exactas bit a bit (tablas Huffman,
//   band extension, bit allocation e IMDCT estandar Sony ATRAC9) accesibles
//   desde Rust via hooks FFI fuera de `Mutex<HleDispatcher>` (BLK-015).
// - Protege la inicializacion de tablas globales de LibAtrac9 con un mutex
//   estatico y cada instancia con su propio mutex para uso seguro desde
//   multiples hilos `ScreamWorker1/2`.
// - Libera todas las instancias activas en `shutdown()` (anti-UAF).

#pragma once

#include <atomic>
#include <cstddef>
#include <cstdint>
#include <memory>
#include <mutex>
#include <unordered_map>
#include <vector>

namespace yotei::audio {

class Atrac9HostDecoderManager {
public:
    Atrac9HostDecoderManager() = default;
    ~Atrac9HostDecoderManager();

    Atrac9HostDecoderManager(const Atrac9HostDecoderManager&) = delete;
    Atrac9HostDecoderManager& operator=(const Atrac9HostDecoderManager&) = delete;

    /// Libera todas las instancias activas de LibAtrac9 de forma segura (anti-UAF).
    void shutdown() noexcept;

    /// Crea una instancia LibAtrac9 a partir de los 4 bytes de `configData` (BE o LE).
    /// Devuelve un handle opaco (> 0) o 0 si el `configData` no es valido.
    std::uint64_t create_instance(const std::uint8_t* config_bytes);

    /// Destruye una instancia LibAtrac9 previamente creada.
    void destroy_instance(std::uint64_t handle);

    /// Decodifica uno o mas superframes ATRAC9 desde `in_ptr` hacia `out_s16`
    /// (PCM S16LE intercalado con `out_channels` canales, remapeando desde los
    /// canales reales del bitstream ATRAC9 si difieren de `out_channels`).
    /// Devuelve 0 en exito o < 0 en error.
    std::int32_t decode_superframes(std::uint64_t handle,
                                    const std::uint8_t* in_ptr,
                                    std::size_t in_len,
                                    std::int16_t* out_s16,
                                    std::size_t out_cap_samples,
                                    std::uint32_t out_channels,
                                    std::size_t* out_consumed,
                                    std::size_t* out_samples);

    // Callbacks FFI C compatibles con `YoteiAjmAt9Hooks`.
    static std::uint64_t ffi_create(const std::uint8_t* config_bytes, void* user_ctx);
    static void ffi_destroy(std::uint64_t handle, void* user_ctx);
    static std::int32_t ffi_decode(std::uint64_t handle,
                                   const std::uint8_t* in_ptr,
                                   std::size_t in_len,
                                   std::int16_t* out_s16,
                                   std::size_t out_cap_samples,
                                   std::uint32_t out_channels,
                                   std::size_t* out_consumed,
                                   std::size_t* out_samples,
                                   void* user_ctx);

    [[nodiscard]] std::uint64_t superframes_decoded_ok() const noexcept {
        return superframes_ok_.load(std::memory_order_relaxed);
    }
    [[nodiscard]] std::uint64_t superframes_failed() const noexcept {
        return superframes_failed_.load(std::memory_order_relaxed);
    }

private:
    struct Instance {
        std::mutex decode_mutex;
        void* at9_handle = nullptr;
        /// En streams multicanal PS5 (`0x30`, 4/12/36 canales), `multi_mono_mode` mantiene
        /// un `Atrac9Handle` Mono (`ch_cfg=0`) independiente por cada canal para preservar
        /// su propio estado IMDCT overlap-add y `BandParams` entre frames y superframes.
        bool multi_mono_mode = false;
        std::vector<void*> mono_handles;
        int channels = 2;
        int frame_samples = 256;
        int frames_in_superframe = 4;
        int superframe_bytes = 512;
        int frame_bytes = 128;
        std::vector<std::int16_t> scratch_frame_pcm;
        std::vector<std::uint8_t> scratch_in_buf;
    };

    std::mutex map_mutex_;
    std::uint64_t next_handle_ = 1;
    std::unordered_map<std::uint64_t, std::shared_ptr<Instance>> instances_;
    std::atomic<std::uint64_t> superframes_ok_{0};
    std::atomic<std::uint64_t> superframes_failed_{0};
};

} // namespace yotei::audio
