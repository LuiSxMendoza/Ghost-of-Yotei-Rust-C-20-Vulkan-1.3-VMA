// Pipeline grafico y de computo Vulkan 1.3 levantado desde ISA RDNA2 via Rust FFI.
//
// Utiliza Dynamic Rendering (VkPipelineRenderingCreateInfo sobre el formato sRGB
// del swapchain, sin VkRenderPass legacy), estados dinamicos de viewport/scissor
// y un rango de PushConstants de 16 bytes mapeado a s0..s3 en el shader RDNA2.

#pragma once

#include <volk.h>

#include "yotei_core.h"

#include <cstdint>
#include <string>

namespace yotei::gpu {

/// Bloque de PushConstants de 16 bytes compartido entre Vertex y Fragment (s0..s3).
struct LiftedPushConstants {
    float pulse = 1.0f;    // s0: modulacion de brillo / pulso
    float scale_x = 1.0f;  // s1: escala horizontal (compensacion de aspecto)
    float offset_x = 0.0f; // s2: desplazamiento horizontal sutil
    float scale_y = 1.0f;  // s3: escala vertical
};
static_assert(sizeof(LiftedPushConstants) == 16, "LiftedPushConstants debe medir exactamente 16 bytes");

class VkLiftedPipeline {
public:
    VkLiftedPipeline() = default;
    ~VkLiftedPipeline();

    VkLiftedPipeline(const VkLiftedPipeline&) = delete;
    VkLiftedPipeline& operator=(const VkLiftedPipeline&) = delete;
    VkLiftedPipeline(VkLiftedPipeline&&) = delete;
    VkLiftedPipeline& operator=(VkLiftedPipeline&&) = delete;

    /// Levanta los shaders RDNA2 de muestra (Vertex + Fragment) a SPIR-V 1.6 via FFI
    /// y compila un VkPipeline grafico compatible con Dynamic Rendering usando `cache`.
    bool initialize_triangle_from_rdna2(
        VkDevice device,
        VkFormat color_format,
        VkPipelineCache cache,
        YoteiLiftStats* out_vs_stats = nullptr,
        YoteiLiftStats* out_fs_stats = nullptr);

    /// Precompila el Compute Shader RDNA2 de muestra contra `cache` (usado en
    /// ColdPrecompile y AsyncBackground) y libera los objetos temporales tras
    /// poblar la VkPipelineCache.
    static bool precompile_sample_compute(
        VkDevice device,
        VkPipelineCache cache,
        YoteiLiftStats* out_stats,
        std::string& out_error);

    /// Fase 11: compila y retiene el Compute Pipeline RDNA2 levantado para despachar
    /// `DISPATCH_*` reales capturados en PM4 dentro del puente Vulkan 1.3.
    bool initialize_compute_from_rdna2(
        VkDevice device,
        VkPipelineCache cache,
        YoteiLiftStats* out_cs_stats = nullptr);

    /// Destruye VkPipeline y VkPipelineLayout (graficos y computo).
    void shutdown() noexcept;

    [[nodiscard]] bool is_initialized() const noexcept {
        return pipeline_ != VK_NULL_HANDLE && layout_ != VK_NULL_HANDLE;
    }
    [[nodiscard]] bool is_compute_initialized() const noexcept {
        return compute_pipeline_ != VK_NULL_HANDLE && compute_layout_ != VK_NULL_HANDLE;
    }
    [[nodiscard]] VkPipeline handle() const noexcept { return pipeline_; }
    [[nodiscard]] VkPipelineLayout layout() const noexcept { return layout_; }
    [[nodiscard]] VkPipeline compute_handle() const noexcept { return compute_pipeline_; }
    [[nodiscard]] VkPipelineLayout compute_layout() const noexcept { return compute_layout_; }
    /// Fase 12: layout de descriptor set 0 para enlazar recursos RDNA2 (binding 0 = V# SSBO, binding 1 = T#+S#).
    [[nodiscard]] VkDescriptorSetLayout descriptor_set_layout() const noexcept { return descriptor_set_layout_; }
    [[nodiscard]] const YoteiLiftStats& vs_stats() const noexcept { return vs_stats_; }
    [[nodiscard]] const YoteiLiftStats& fs_stats() const noexcept { return fs_stats_; }
    [[nodiscard]] const YoteiLiftStats& cs_stats() const noexcept { return cs_stats_; }
    [[nodiscard]] std::size_t vs_spirv_words() const noexcept { return vs_spirv_words_; }
    [[nodiscard]] std::size_t fs_spirv_words() const noexcept { return fs_spirv_words_; }
    [[nodiscard]] std::size_t cs_spirv_words() const noexcept { return cs_spirv_words_; }
    [[nodiscard]] const std::string& last_error() const noexcept { return last_error_; }

private:
    bool ensure_descriptor_set_layout();

    VkDevice device_ = VK_NULL_HANDLE;
    VkDescriptorSetLayout descriptor_set_layout_ = VK_NULL_HANDLE;
    VkPipelineLayout layout_ = VK_NULL_HANDLE;
    VkPipeline pipeline_ = VK_NULL_HANDLE;
    VkPipelineLayout compute_layout_ = VK_NULL_HANDLE;
    VkPipeline compute_pipeline_ = VK_NULL_HANDLE;
    YoteiLiftStats vs_stats_{};
    YoteiLiftStats fs_stats_{};
    YoteiLiftStats cs_stats_{};
    std::size_t vs_spirv_words_ = 0;
    std::size_t fs_spirv_words_ = 0;
    std::size_t cs_spirv_words_ = 0;
    std::string last_error_;
};

} // namespace yotei::gpu
