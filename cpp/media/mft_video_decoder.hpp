// Decodificador nativo H.264/HEVC mediante Windows Media Foundation (MFT) para libSceVideodec2.
//
// Carga `mfplat.dll` y `ole32.dll` dinamicamente sin enlazar librerias externas ni FFmpeg,
// define los GUIDs de Media Foundation de forma estatica (sin depender de `mfuuid.dll`)
// y entrega planos NV12 compactos (`stride == width`, respetando `MF_MT_FRAME_SIZE` para el
// offset del plano UV y `MF_MT_MINIMUM_DISPLAY_APERTURE` para el recorte visible).

#pragma once

#include <cstddef>
#include <cstdint>
#include <mutex>

namespace yotei::media {

/// Gestor del subsistema Windows Media Foundation MFT conectado a `libSceVideodec2` por FFI.
class MftVideoDecoderManager {
public:
    MftVideoDecoderManager() = default;
    ~MftVideoDecoderManager();

    MftVideoDecoderManager(const MftVideoDecoderManager&) = delete;
    MftVideoDecoderManager& operator=(const MftVideoDecoderManager&) = delete;

    /// Inicializa `mfplat.dll` + `ole32.dll` bajo demanda. Seguro ante llamadas repetidas.
    bool ensure_initialized();

    /// Libera los recursos globales de Media Foundation (llamar tras destruir los decodificadores).
    void shutdown() noexcept;

    /// Callbacks C listos para registrar en `YoteiVideodec2Hooks`.
    static void* ffi_create(std::uint32_t codec_type,
                            std::uint32_t max_width,
                            std::uint32_t max_height,
                            void* user_ctx);

    static void ffi_destroy(void* instance, void* user_ctx);

    static void ffi_reset(void* instance, void* user_ctx);

    /// Decodifica un Access Unit Annex-B (o hace flush si `au_ptr == nullptr || au_size == 0`).
    /// Devuelve: `1` = cuadro NV12 escrito, `0` = necesita mas entrada, `< 0` = error.
    static std::int32_t ffi_decode(void* instance,
                                   const std::uint8_t* au_ptr,
                                   std::size_t au_size,
                                   std::uint64_t pts,
                                   std::uint8_t* nv12_out,
                                   std::size_t nv12_capacity,
                                   std::uint32_t* out_width,
                                   std::uint32_t* out_height,
                                   std::uint32_t* out_stride,
                                   std::size_t* out_written_bytes,
                                   void* user_ctx);

    /// Tabla interna de punteros cargados dinamicamente (definicion opaca en el .cpp).
    struct Impl;

private:
    std::mutex init_mutex_;
    Impl* impl_ = nullptr;
    bool initialized_ = false;
    bool init_failed_ = false;
};

} // namespace yotei::media
