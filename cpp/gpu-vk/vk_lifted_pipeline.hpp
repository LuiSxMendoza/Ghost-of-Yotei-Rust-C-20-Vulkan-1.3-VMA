// Pipeline grafico y de computo Vulkan 1.3 levantado desde ISA RDNA2 via Rust FFI.
//
// Utiliza Dynamic Rendering (VkPipelineRenderingCreateInfo sobre el formato sRGB
// del swapchain, sin VkRenderPass legacy), estados dinamicos de viewport/scissor
// y un rango de PushConstants de 16 bytes mapeado a s0..s3 en el shader RDNA2.

#pragma once

#include <volk.h>

#include "yotei_core.h"

#include <array>
#include <cstdint>
#include <string>
#include <unordered_map>

namespace yotei::gpu {

/// Bloque de PushConstants de 16 bytes compartido entre Vertex y Fragment (s0..s3).
struct LiftedPushConstants {
    float pulse = 1.0f;    // s0: modulacion de brillo / pulso
    float scale_x = 1.0f;  // s1: escala horizontal (compensacion de aspecto)
    float offset_x = 0.0f; // s2: desplazamiento horizontal sutil
    float scale_y = 1.0f;  // s3: escala vertical
};
static_assert(sizeof(LiftedPushConstants) == 16, "LiftedPushConstants debe medir exactamente 16 bytes");

/// Fase 29/33 (ABI v35): metadatos de slots SSBO `Set 0 binding 7[0..31]` y regiones SMEM de VS.
struct LiftedSsboMeta {
    std::uint8_t ssbo_slot_count = 0;
    std::uint32_t ssbo_write_mask = 0;
    std::array<std::uint8_t, 32> ssbo_slot_kind{};
    std::array<std::int32_t, 32> ssbo_slot_arg0{};
    std::array<std::int32_t, 32> ssbo_slot_arg1{};
    std::array<std::int8_t, 4> vs_cbv_sbases{-1, -1, -1, -1};
    std::array<std::int8_t, 2> vs_srt_sbases{-1, -1};
};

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

    /// Fase 14/15: levanta bajo demanda un par real `(vs_addr, ps_addr)` de `eboot.bin` a
    /// SPIR-V 1.6 via FFI y compila/cachea su `VkPipeline` grafico compatible con Dynamic Rendering
    /// respetando el estado PM4 real (alpha blending, culling y topologia de primitiva).
    /// Devuelve `VK_NULL_HANDLE` si el shader no es legible o no compila (cacheando fallo negativo).
    VkPipeline get_or_compile_guest_graphics(
        YoteiRuntime* runtime,
        std::uint64_t vs_addr,
        std::uint64_t ps_addr,
        bool blend_enable = false,
        std::uint8_t cull_mode = 0,
        std::uint32_t primitive_type = 4,
        std::uint8_t* out_sampled_tex_slots = nullptr,
        std::int32_t* out_sampled_tex_srt_dwords = nullptr,
        bool front_face_cw = false,
        std::uint32_t blend_control = 0,
        std::uint8_t color_write_mask = 0xFu,
        std::int8_t* out_vs_mubuf_srsrc = nullptr,
        std::int8_t* out_vs_smem_sbase = nullptr,
        std::int32_t* out_ind_smem_srt_dwords = nullptr,
        std::int32_t* out_ind_smem_byte_offsets = nullptr,
        std::uint8_t* out_sampled_tex3d_slots = nullptr,
        std::int32_t* out_sampled_tex3d_srt_dwords = nullptr,
        std::uint32_t full_cb_target_mask = 0xFu,
        std::uint8_t color_attachment_count = 1u,
        std::uint8_t bound_mrt_mask = 0xFFu,
        std::uint8_t* out_render_att_count = nullptr,
        const VkFormat* mrt_formats = nullptr,
        const std::uint32_t* mrt_blend_controls = nullptr,
        VkFormat depth_format = VK_FORMAT_UNDEFINED,
        std::uint32_t db_depth_control = 0u,
        std::uint32_t db_stencil_control = 0u,
        LiftedSsboMeta* out_ssbo_meta = nullptr,
        std::int32_t* out_sampled_tex_parent_srt_dwords = nullptr,
        std::uint8_t* out_sampled_tex_parent_is_ud = nullptr);

    /// Fase 14/16/17/18/26: levanta bajo demanda un Compute Shader real `cs_addr` de `eboot.bin` a
    /// SPIR-V 1.6 via FFI inyectando el `LocalSize` real (`threads_x/y/z`) y `COMPUTE_PGM_RSRC2`.
    /// Si `out_writes_uav != nullptr`, informa si el shader emite `OpImageWrite` (`storageImage`).
    VkPipeline get_or_compile_guest_compute(
        YoteiRuntime* runtime,
        std::uint64_t cs_addr,
        std::uint32_t threads_x = 1,
        std::uint32_t threads_y = 1,
        std::uint32_t threads_z = 1,
        std::uint32_t compute_pgm_rsrc2 = 0,
        bool* out_writes_uav = nullptr,
        std::uint8_t* out_sampled_tex_slots = nullptr,
        std::int32_t* out_sampled_tex_srt_dwords = nullptr,
        std::uint8_t* out_uav_image_slots = nullptr,
        std::int32_t* out_uav_srt_dwords = nullptr,
        std::uint8_t* out_sampled_tex3d_slots = nullptr,
        std::int32_t* out_sampled_tex3d_srt_dwords = nullptr,
        bool* out_writes_uav3d = nullptr,
        std::uint8_t* out_uav3d_image_slots = nullptr,
        std::int32_t* out_uav3d_srt_dwords = nullptr,
        LiftedSsboMeta* out_ssbo_meta = nullptr,
        std::int32_t* out_ind_smem_srt_dwords = nullptr,
        std::int32_t* out_ind_smem_byte_offsets = nullptr,
        std::int32_t* out_sampled_tex_parent_srt_dwords = nullptr,
        std::uint8_t* out_sampled_tex_parent_is_ud = nullptr);

    /// Fase 14: asigna la `VkPipelineCache` persistente principal para la compilacion
    /// bajo demanda de shaders RDNA2 invitados (evita usar handles temporales de workers).
    void set_pipeline_cache(VkPipelineCache cache) noexcept { pipeline_cache_ = cache; }

    /// Destruye VkPipeline y VkPipelineLayout (graficos, computo y cache invitada).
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
    /// Fase 12/15/16: layout de descriptor set 0 para recursos RDNA2:
    /// binding 0 = V# SSBO RW (64 KiB), binding 1 = T#+S# sampler,
    /// binding 2 = SMEM/SRT SSBO (4 KiB), binding 3 = UAV storageImage RGBA8 (Compute).
    [[nodiscard]] VkDescriptorSetLayout descriptor_set_layout() const noexcept { return descriptor_set_layout_; }
    [[nodiscard]] const YoteiLiftStats& vs_stats() const noexcept { return vs_stats_; }
    [[nodiscard]] const YoteiLiftStats& fs_stats() const noexcept { return fs_stats_; }
    [[nodiscard]] const YoteiLiftStats& cs_stats() const noexcept { return cs_stats_; }
    [[nodiscard]] std::size_t vs_spirv_words() const noexcept { return vs_spirv_words_; }
    [[nodiscard]] std::size_t fs_spirv_words() const noexcept { return fs_spirv_words_; }
    [[nodiscard]] std::size_t cs_spirv_words() const noexcept { return cs_spirv_words_; }
    [[nodiscard]] std::uint64_t guest_gfx_pipelines_compiled() const noexcept { return guest_gfx_compiled_; }
    [[nodiscard]] std::uint64_t guest_cs_pipelines_compiled() const noexcept { return guest_cs_compiled_; }
    [[nodiscard]] std::uint64_t guest_gfx_cache_entries() const noexcept { return static_cast<std::uint64_t>(guest_gfx_cache_.size()); }
    [[nodiscard]] std::uint64_t guest_cs_cache_entries() const noexcept { return static_cast<std::uint64_t>(guest_cs_cache_.size()); }
    [[nodiscard]] std::uint64_t guest_pipeline_cache_hits() const noexcept { return guest_cache_hits_; }
    [[nodiscard]] std::uint64_t guest_gfx_cap_hits() const noexcept { return guest_gfx_cap_hits_; }
    [[nodiscard]] std::uint64_t guest_cs_cap_hits() const noexcept { return guest_cs_cap_hits_; }
    [[nodiscard]] const std::string& last_error() const noexcept { return last_error_; }

private:
    struct GfxKey {
        std::uint64_t vs_addr = 0;
        std::uint64_t ps_addr = 0;
        std::array<std::uint32_t, 8> blend_controls{};
        std::uint32_t cb_target_mask = 0xFu;
        std::uint8_t color_attachment_count = 1u;
        std::uint8_t bound_mrt_mask = 0xFFu;
        std::array<VkFormat, 8> color_formats{};
        std::uint8_t cull_mode = 0;
        std::uint8_t topology_key = 0;
        bool front_face_cw = false;
        VkFormat depth_format = VK_FORMAT_UNDEFINED;
        std::uint32_t db_depth_control = 0u;
        std::uint32_t db_stencil_control = 0u;
        bool operator==(const GfxKey& o) const noexcept {
            return vs_addr == o.vs_addr && ps_addr == o.ps_addr &&
                   blend_controls == o.blend_controls &&
                   cb_target_mask == o.cb_target_mask &&
                   color_attachment_count == o.color_attachment_count &&
                   bound_mrt_mask == o.bound_mrt_mask &&
                   color_formats == o.color_formats &&
                   cull_mode == o.cull_mode &&
                   topology_key == o.topology_key && front_face_cw == o.front_face_cw &&
                   depth_format == o.depth_format &&
                   db_depth_control == o.db_depth_control &&
                   db_stencil_control == o.db_stencil_control;
        }
    };
    struct GfxKeyHash {
        std::size_t operator()(const GfxKey& k) const noexcept {
            std::uint64_t h = k.vs_addr ^ (k.ps_addr * 0x9E3779B97F4A7C15ULL);
            h ^= (static_cast<std::uint64_t>(k.cull_mode) << 3)
               | (static_cast<std::uint64_t>(k.topology_key) << 6)
               | (static_cast<std::uint64_t>(k.front_face_cw ? 1u : 0u) << 9)
               | (static_cast<std::uint64_t>(k.color_attachment_count) << 10)
               | (static_cast<std::uint64_t>(k.bound_mrt_mask) << 14)
               ^ (static_cast<std::uint64_t>(k.cb_target_mask) * 0xA24BAED4963EE407ULL);
            h ^= (static_cast<std::uint64_t>(static_cast<std::uint32_t>(k.depth_format)) * 0xBF58476D1CE4E5B9ULL);
            h ^= (static_cast<std::uint64_t>(k.db_depth_control) * 0x94D049BB133111EBULL)
               ^ (static_cast<std::uint64_t>(k.db_stencil_control) << 17);
            for (std::size_t i = 0; i < k.blend_controls.size(); ++i) {
                h ^= static_cast<std::uint64_t>(k.blend_controls[i]) +
                     0xD6E8FEB86659FD93ULL + (h << 6) + (h >> 2);
            }
            for (std::size_t i = 0; i < k.color_formats.size(); ++i) {
                h ^= static_cast<std::uint64_t>(static_cast<std::uint32_t>(k.color_formats[i])) +
                     0x9E3779B97F4A7C15ULL + (h << 6) + (h >> 2);
            }
            return static_cast<std::size_t>(h);
        }
    };

    bool ensure_descriptor_set_layout();

    VkDevice device_ = VK_NULL_HANDLE;
    VkFormat color_format_ = VK_FORMAT_B8G8R8A8_SRGB;
    VkFormat offscreen_color_format_ = VK_FORMAT_R8G8B8A8_UNORM;
    VkPipelineCache pipeline_cache_ = VK_NULL_HANDLE;
    VkDescriptorSetLayout descriptor_set_layout_ = VK_NULL_HANDLE;
    VkPipelineLayout layout_ = VK_NULL_HANDLE;
    VkPipeline pipeline_ = VK_NULL_HANDLE;
    VkPipelineLayout compute_layout_ = VK_NULL_HANDLE;
    VkPipeline compute_pipeline_ = VK_NULL_HANDLE;
    struct CsKey {
        std::uint64_t cs_addr = 0;
        std::uint32_t wg_x = 1;
        std::uint32_t wg_y = 1;
        std::uint32_t wg_z = 1;
        std::uint32_t rsrc2 = 0;
        bool operator==(const CsKey& o) const noexcept {
            return cs_addr == o.cs_addr && wg_x == o.wg_x && wg_y == o.wg_y &&
                   wg_z == o.wg_z && rsrc2 == o.rsrc2;
        }
    };
    struct CsKeyHash {
        std::size_t operator()(const CsKey& k) const noexcept {
            std::uint64_t h = k.cs_addr;
            h ^= (static_cast<std::uint64_t>(k.wg_x) * 0x9E3779B97F4A7C15ULL);
            h ^= (static_cast<std::uint64_t>(k.wg_y) << 17) ^ (static_cast<std::uint64_t>(k.wg_z) << 29);
            h ^= (static_cast<std::uint64_t>(k.rsrc2) * 0xBF58476D1CE4E5B9ULL);
            return static_cast<std::size_t>(h);
        }
    };
    struct CachedGfxEntry {
        VkPipeline pipeline = VK_NULL_HANDLE;
        std::uint8_t sampled_tex_slots = 0;
        std::uint8_t render_att_count = 1u;
        /// Fase 19 (ABI v17): offset exacto de dword SRT por cada slot `sampler2D[0..15]` (`-1` si no aplica).
        std::array<std::int32_t, 16> sampled_tex_srt_dwords{
            -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1};
        /// Fase 32 (Bloque B, ABI-neutral): metadatos sub-SRT para `T#` muestreados (`-1` = SRT raiz).
        std::array<std::int32_t, 16> sampled_tex_parent_srt_dwords{
            -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1};
        std::array<std::uint8_t, 16> sampled_tex_parent_is_ud{};
        /// Fase 19 (ABI v14): `srsrc`/`sbase` SGPR reales del Vertex Shader (`-1` si no aplica).
        std::int8_t vs_mubuf_srsrc = -1;
        std::int8_t vs_smem_sbase = -1;
        /// Fase 19/26 (ABI v26): hasta 16 slots `s_buffer_load*` indirectos/inline de Fragment.
        std::array<std::int32_t, 16> ind_smem_srt_dwords{
            -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1};
        std::array<std::int32_t, 16> ind_smem_byte_offsets{};
        /// Fase 19 (ABI v18): texturas 3D muestreadas (`Set 0` binding 5, `sampler3D[4]`).
        std::uint8_t sampled_tex3d_slots = 0;
        std::array<std::int32_t, 4> sampled_tex3d_srt_dwords{-1, -1, -1, -1};
        /// Fase 26 (ABI v26): slots SSBO multi-V# (`binding 7[0..7]`) y CBVs/SRTs de VS.
        LiftedSsboMeta ssbo_meta{};
    };
    struct CachedCsEntry {
        VkPipeline pipeline = VK_NULL_HANDLE;
        bool writes_storage_image = false;
        std::uint8_t sampled_tex_slots = 0;
        /// Fase 19 (ABI v17): offset exacto de dword SRT por cada slot `sampler2D[0..15]` (`-1` si no aplica).
        std::array<std::int32_t, 16> sampled_tex_srt_dwords{
            -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1};
        /// Fase 32 (Bloque B, ABI-neutral): metadatos sub-SRT para `T#` muestreados (`-1` = SRT raiz).
        std::array<std::int32_t, 16> sampled_tex_parent_srt_dwords{
            -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1};
        std::array<std::uint8_t, 16> sampled_tex_parent_is_ud{};
        /// Fase 19 (ABI v10): slots UAV y offsets SRT para `image2D[8]` en binding 3.
        std::uint8_t uav_image_slots = 0;
        std::array<std::int32_t, 8> uav_srt_dwords{-1, -1, -1, -1, -1, -1, -1, -1};
        /// Fase 19 (ABI v18): texturas 3D (`binding 5`) y UAVs 3D (`binding 6`).
        std::uint8_t sampled_tex3d_slots = 0;
        std::array<std::int32_t, 4> sampled_tex3d_srt_dwords{-1, -1, -1, -1};
        bool writes_storage_image_3d = false;
        std::uint8_t uav3d_image_slots = 0;
        std::array<std::int32_t, 4> uav3d_srt_dwords{-1, -1, -1, -1};
        /// Fase 29 (ABI v32): slots SSBO multi-V# (`binding 7[0..23]`) y SMEM indirectos para Compute.
        LiftedSsboMeta ssbo_meta{};
        std::array<std::int32_t, 16> ind_smem_srt_dwords{
            -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1};
        std::array<std::int32_t, 16> ind_smem_byte_offsets{};
    };

    std::unordered_map<GfxKey, CachedGfxEntry, GfxKeyHash> guest_gfx_cache_;
    std::unordered_map<CsKey, CachedCsEntry, CsKeyHash> guest_cs_cache_;
    std::uint64_t guest_gfx_compiled_ = 0;
    std::uint64_t guest_cs_compiled_ = 0;
    std::uint64_t guest_cache_hits_ = 0;
    std::uint64_t guest_gfx_cap_hits_ = 0;
    std::uint64_t guest_cs_cap_hits_ = 0;
    YoteiLiftStats vs_stats_{};
    YoteiLiftStats fs_stats_{};
    YoteiLiftStats cs_stats_{};
    std::size_t vs_spirv_words_ = 0;
    std::size_t fs_spirv_words_ = 0;
    std::size_t cs_spirv_words_ = 0;
    std::string last_error_;
};

} // namespace yotei::gpu
