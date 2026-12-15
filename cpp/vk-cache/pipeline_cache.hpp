// Gestion de VkPipelineCache en disco (cache/pipelines.vkcache) y arquitectura
// de compilacion de shaders en tres etapas.
//
// - ColdPrecompile: precompilacion en frio antes de crear la ventana.
// - LoadingScreen: compilacion durante la pantalla de carga.
// - AsyncBackground: compilacion asincrona no bloqueante en segundo plano.

#pragma once

// Usamos volk en lugar de <vulkan/vulkan.h> para respetar VK_NO_PROTOTYPES.
#include <volk.h>

#include <cstdint>
#include <filesystem>
#include <string>
#include <vector>

namespace yotei::vk_cache {

/// Etapas de la arquitectura de compilacion de shaders.
enum class CompileStage : std::uint8_t {
    ColdPrecompile = 0,  // Antes de ventana: maximiza hits de cache en disco.
    LoadingScreen = 1,   // Pantalla de carga: compilacion controlada y sincronizada.
    AsyncBackground = 2, // Segundo plano no bloqueante (pipeline cache control).
};

/// Nombre legible de una etapa de compilacion.
[[nodiscard]] const char* compile_stage_name(CompileStage stage) noexcept;

class PipelineCacheManager {
public:
    PipelineCacheManager() = default;
    ~PipelineCacheManager();

    PipelineCacheManager(const PipelineCacheManager&) = delete;
    PipelineCacheManager& operator=(const PipelineCacheManager&) = delete;

    /// Crea el VkPipelineCache cargando `cache_file` si existe y es valido.
    /// Crea la carpeta padre si no existe.
    bool initialize(VkDevice device, const std::filesystem::path& cache_file);

    /// Guarda el contenido binario actual del VkPipelineCache en `cache_file`.
    bool save() const;

    /// Destruye el VkPipelineCache.
    void shutdown() noexcept;

    [[nodiscard]] bool is_initialized() const noexcept { return cache_ != VK_NULL_HANDLE; }
    [[nodiscard]] VkPipelineCache handle() const noexcept { return cache_; }
    [[nodiscard]] const std::filesystem::path& cache_file() const noexcept { return cache_file_; }
    [[nodiscard]] bool loaded_from_disk() const noexcept { return loaded_from_disk_; }
    [[nodiscard]] std::size_t loaded_bytes() const noexcept { return loaded_bytes_; }
    [[nodiscard]] std::size_t saved_bytes() const noexcept { return saved_bytes_; }
    [[nodiscard]] const std::string& last_error() const noexcept { return last_error_; }

private:
    VkDevice device_ = VK_NULL_HANDLE;
    VkPipelineCache cache_ = VK_NULL_HANDLE;
    std::filesystem::path cache_file_;
    bool loaded_from_disk_ = false;
    std::size_t loaded_bytes_ = 0;
    mutable std::size_t saved_bytes_ = 0;
    mutable std::string last_error_;
};

} // namespace yotei::vk_cache
