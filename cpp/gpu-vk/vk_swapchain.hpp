// Swapchain Vulkan 1.3 con Dynamic Rendering y synchronization2 para yotei-vk.
//
// Responsabilidades:
// - Crear VkSurfaceKHR Win32 sobre Win32Window usando los punteros cargados por volk.
// - Elegir formato (prefiere VK_FORMAT_B8G8R8A8_SRGB con fallback) y present mode
//   (MAILBOX con fallback a FIFO).
// - Gestionar 2 frames in flight, semáforos de presentacion por imagen del swapchain,
//   transiciones vkCmdPipelineBarrier2 (synchronization2), vkCmdBeginRendering /
//   vkCmdEndRendering y vkQueueSubmit2.
// - Recrear el swapchain ante redimensionado, VK_ERROR_OUT_OF_DATE_KHR o VK_SUBOPTIMAL_KHR.

#pragma once

#include <volk.h>

#include "gpu-vk/vk_cb_format.hpp"
#include "gpu-vk/vk_context.hpp"
#include "gpu-vk/vk_lifted_pipeline.hpp"
#include "gpu-vk/win32_window.hpp"

#include <array>
#include <cstdint>
#include <map>
#include <string>
#include <unordered_map>
#include <unordered_set>
#include <vector>

namespace yotei::gpu {

struct VkSwapchainConfig {
    bool prefer_mailbox = true;
    /// Solicita `VK_IMAGE_USAGE_TRANSFER_DST_BIT` para permitir `vkCmdBlitImage` desde
    /// framebuffers invitados en `--boot-window`.
    bool enable_transfer_dst = false;
};

/// Datos de un frame invitado (`libSceVideoOut` + estado PM4) a presentar en el swapchain Vulkan 1.3.
struct GuestFramePresentData {
    /// Puntero opcional a pixeles RGBA8 contiguos (`width * height * 4` bytes).
    /// Si es nulo o el framebuffer invitado no tiene pixeles no nulos, se usa `clear_rgba`.
    const std::uint8_t* rgba_pixels = nullptr;
    std::uint32_t width = 0;
    std::uint32_t height = 0;
    /// Color de limpieza de respaldo (p. ej. `CB_COLOR0_CLEAR_WORD0` capturado por PM4).
    float clear_rgba[4] = {0.03f, 0.06f, 0.11f, 1.0f};
    /// Color de limpieza exclusivo para superficies offscreen CB0 (`LOAD_OP_CLEAR`).
    float cb0_clear_rgba[4] = {0.0f, 0.0f, 0.0f, 1.0f};
    /// Direccion VRAM preferida del buffer presentable (`libSceVideoOut::buffer_addr`).
    std::uint64_t preferred_cb0_va = 0;
    /// Dibuja opcionalmente el triangulo/overlay RDNA2 cuando no hay imagen invitado no nula.
    bool draw_lifted_overlay = false;
    /// Fase 11: ejecuta en GPU un `DISPATCH_*` real capturado del stream PM4 RDNA2/Oberon.
    bool execute_pm4_compute = false;
    std::uint32_t pm4_dispatch_groups_x = 0;
    std::uint32_t pm4_dispatch_groups_y = 0;
    std::uint32_t pm4_dispatch_groups_z = 0;
    /// Fase 11: indica que el pase Dynamic Rendering responde a un `DRAW_*` PM4 real.
    bool execute_pm4_draw = false;
    std::uint32_t pm4_draw_vertex_count = 0;
    std::uint32_t pm4_draw_instance_count = 0;
    /// Fase 12: metadatos de descriptores RDNA2 (`V#`/`T#`/`S#`) decodificados del draw/dispatch PM4.
    bool has_rdna2_descriptors = false;
    std::uint32_t pm4_vsharp_count = 0;
    std::uint32_t pm4_tsharp_count = 0;
    std::uint32_t pm4_ssharp_count = 0;
    std::uint64_t pm4_vsharp_addr = 0;
    std::uint64_t pm4_vsharp_size = 0;
    std::uint64_t pm4_tsharp_addr = 0;
    std::uint32_t pm4_tsharp_width = 0;
    std::uint32_t pm4_tsharp_height = 0;
    /// Fase 13: textura T# decodificada a RGBA8 (con detiling RDNA2) y hash FNV-64 para cache VMA.
    const std::uint8_t* pm4_tsharp_rgba = nullptr;
    std::uint32_t pm4_tsharp_rgba_w = 0;
    std::uint32_t pm4_tsharp_rgba_h = 0;
    std::uint64_t pm4_tsharp_hash = 0;
    /// Fase 13/15: carga util real del buffer V# (hasta 64 KiB) para el SSBO Set 0 binding 0.
    const std::uint8_t* pm4_vsharp_bytes = nullptr;
    std::size_t pm4_vsharp_bytes_len = 0;
    /// Fase 15: constantes SMEM/SRT (hasta 4 KiB) para el SSBO Set 0 binding 2.
    const std::uint8_t* pm4_smem_bytes = nullptr;
    std::size_t pm4_smem_bytes_len = 0;
    /// Fase 14: pipelines RDNA2 invitados compilados desde `eboot.bin` y superficie CB0.
    VkPipeline pm4_guest_gfx_pipeline = VK_NULL_HANDLE;
    VkPipeline pm4_guest_cs_pipeline = VK_NULL_HANDLE;
    std::uint64_t pm4_cb0_addr = 0;
    std::uint32_t pm4_cb0_width = 0;
    std::uint32_t pm4_cb0_height = 0;
    /// Fase 14: promover la superficie CB0 renderizada al swapchain cuando no hay video/FB.
    bool present_cb0_surface = false;
    /// Fase 27: si es `false`, ejecuta el lote PM4 offscreen sin adquirir ni presentar swapchain.
    bool present_commit = true;
    /// Fase 27: VA explicita del framebuffer marcada por `IT_NOP "FLIP"` al cierre del frame.
    std::uint64_t flip_fb_va = 0;

    /// Fase 17 (ABI v6): descriptor de un slot de textura muestreada en `Set 0` binding 1 (`sampler2D[8]`).
    static constexpr std::uint32_t kMaxSampledTexSlots = 16;
    /// Fase 19 (ABI v10): numero maximo de imagenes UAV en `Set 0` binding 3 (`image2D[8]`).
    static constexpr std::uint32_t kMaxUavImageSlots = 8;
    /// Fase 19 (ABI v18): numero maximo de texturas 3D (`binding 5`) y UAVs 3D (`binding 6`).
    static constexpr std::uint32_t kMaxSampledTex3DSlots = 4;
    static constexpr std::uint32_t kMaxUav3DImageSlots = 4;
    /// Fase 29 (ABI v32): numero maximo de slots SSBO persistentes por VA en `Set 0 binding 7[0..23]`.
    static constexpr std::uint32_t kMaxSsboSlots = 32;
    struct SsboSlotBind {
        std::uint64_t addr = 0;
        std::uint64_t size = 0;
        std::uint32_t stride = 0;
        std::uint32_t format_code = 0;
        std::uint32_t attr_byte_off = 0;
        /// Fase 27: payload submit-time inmutable (bypass de RAM viva y `staged_ro_ssbo_map`).
        const std::uint8_t* snap_bytes = nullptr;
        std::size_t snap_bytes_len = 0;
        bool is_write = false;
        bool valid = false;
    };
    struct TexSlotBind {
        std::uint64_t addr = 0;
        const std::uint8_t* rgba = nullptr;
        std::uint32_t rgba_w = 0;
        std::uint32_t rgba_h = 0;
        std::uint32_t req_w = 0;
        std::uint32_t req_h = 0;
        std::uint64_t hash = 0;
        /// Fase 28: formato Vulkan nativo BCn (`BC6H`/`BC7`) y swizzle `dst_sel` (`VK_FORMAT_UNDEFINED` = RGBA8).
        VkFormat vk_format = VK_FORMAT_UNDEFINED;
        std::uint16_t dst_sel = 0;
        /// Fase 31: codigo de formato `T#` PS5 crudo (`dw1[28:20]`) para fallback acotado `<=4x4` SSBO->2D.
        std::uint16_t tsharp_fmt = 0;
        std::size_t raw_bytes_len = 0;
    };
    /// Fase 19 (ABI v18): carga util CPU->GPU de una textura 3D (`RGBA16F`) hacia `cb0_surface_cache_`.
    struct Tex3DSlotBind {
        std::uint64_t addr = 0;
        const std::uint16_t* rgba16f = nullptr;
        std::uint32_t width = 0;
        std::uint32_t height = 0;
        std::uint32_t depth = 0;
        std::uint64_t hash = 0;
    };

    /// Fase 15/16/17/19: comando individual de dispatch drenado de la cola PM4 del frame.
    struct GuestDispatchCmd {
        VkPipeline pipeline = VK_NULL_HANDLE;
        std::uint64_t op_seq = 0;
        std::uint64_t indirect_addr = 0;
        bool is_indirect = false;
        std::array<std::uint32_t, 4> user_data_head{};
        std::uint32_t groups_x = 1;
        std::uint32_t groups_y = 1;
        std::uint32_t groups_z = 1;
        std::uint32_t threads_x = 1;
        std::uint32_t threads_y = 1;
        std::uint32_t threads_z = 1;
        /// Fase 16: superficie UAV destino principal (alias del slot 0) para logs/traza.
        std::uint64_t uav_addr = 0;
        std::uint32_t uav_width = 0;
        std::uint32_t uav_height = 0;
        /// Fase 19 (ABI v10): hasta 8 superficies UAV en `Set 0` binding 3 (`image2D[8]`).
        std::uint32_t uav_slot_count = 0;
        std::array<std::uint64_t, kMaxUavImageSlots> uav_addrs{};
        std::array<std::uint32_t, kMaxUavImageSlots> uav_widths{};
        std::array<std::uint32_t, kMaxUavImageSlots> uav_heights{};
        /// Fase 33: formato guest `T#` (`dw[1][28:20]`, ej. `0x16` = `R32_FLOAT`) de cada slot UAV.
        std::array<std::uint16_t, kMaxUavImageSlots> uav_guest_formats{};
        const std::uint8_t* vsharp_bytes = nullptr;
        std::size_t vsharp_bytes_len = 0;
        const std::uint8_t* smem_bytes = nullptr;
        std::size_t smem_bytes_len = 0;
        /// Fase 17: hasta 8 texturas `T#` ordenadas por SRT para lectura multi-textura en Compute.
        std::uint32_t tex_slot_count = 0;
        std::array<TexSlotBind, kMaxSampledTexSlots> tex_slots{};
        /// Fase 19 (ABI v18): texturas 3D (`binding 5`) y UAVs 3D (`binding 6`).
        std::uint32_t tex3d_slot_count = 0;
        std::array<std::uint64_t, kMaxSampledTex3DSlots> tex3d_addrs{};
        std::uint32_t uav3d_slot_count = 0;
        std::array<std::uint64_t, kMaxUav3DImageSlots> uav3d_addrs{};
        std::array<std::uint32_t, kMaxUav3DImageSlots> uav3d_widths{};
        std::array<std::uint32_t, kMaxUav3DImageSlots> uav3d_heights{};
        std::array<std::uint32_t, kMaxUav3DImageSlots> uav3d_depths{};
        /// Fase 29 (ABI v32): slots SSBO multi-V# persistentes por VA (`Set 0 binding 7[0..23]`).
        std::uint32_t ssbo_slot_count = 0;
        std::uint32_t ssbo_write_mask = 0;
        std::array<SsboSlotBind, kMaxSsboSlots> ssbo_slots{};
        /// Metadatos de traza (YOTEI_TRACE_FRAME=1):
        std::uint64_t trace_seq = 0;
        std::uint64_t cs_va = 0;
        std::uint64_t srt_va = 0;
    };

    /// Fase 15/17: comando individual de draw drenado de la cola PM4 para acumular sobre CB0.
    struct GuestDrawCmd {
        VkPipeline pipeline = VK_NULL_HANDLE;
        std::uint64_t cb0_addr = 0;
        std::uint32_t cb0_width = 0;
        std::uint32_t cb0_height = 0;
        std::uint32_t vertex_count = 3;
        std::uint32_t instance_count = 1;
        /// Fase 25: soporte real de `DRAW_INDEX_2` (`0x27`) / `DRAW_INDEX_OFFSET_2` (`0x35`).
        bool is_indexed = false;
        /// `0` = `VK_INDEX_TYPE_UINT16`, `1` = `VK_INDEX_TYPE_UINT32`.
        std::uint8_t index_type = 0;
        /// Fase 28: VA y numero total de indices del index buffer completo (para `0x25` y mallas >16 KiB).
        std::uint64_t index_base = 0;
        std::uint32_t index_buffer_size = 0;
        /// Fase 26/30: soporte real de `DRAW_INDIRECT` (`0x24`), `DRAW_INDEX_INDIRECT` (`0x25`)
        /// y `DRAW_INDEX_INDIRECT_MULTI` (`0x38`).
        bool is_indirect = false;
        bool is_multi_indirect = false;
        std::uint64_t indirect_addr = 0;
        std::array<std::uint32_t, 5> indirect_args{};
        std::uint32_t indirect_draw_count = 0;
        std::uint32_t indirect_stride = 0;
        bool indirect_count_indirect = false;
        std::uint64_t indirect_count_addr = 0;
        const std::uint8_t* index_bytes = nullptr;
        std::size_t index_bytes_len = 0;
        /// Fase 18: topologia PM4 `VGT_PRIMITIVE_TYPE` (`0x11` = `DI_PT_RECTLIST`).
        std::uint32_t primitive_type = 4;
        bool clear_before = false;
        const std::uint8_t* vsharp_bytes = nullptr;
        std::size_t vsharp_bytes_len = 0;
        const std::uint8_t* smem_bytes = nullptr;
        std::size_t smem_bytes_len = 0;
        /// Fase 19 (ABI v14): constantes/V# SMEM del Vertex Shader (mitad superior de Set 0 binding 2, 2048 B).
        const std::uint8_t* vs_smem_bytes = nullptr;
        std::size_t vs_smem_bytes_len = 0;
        const std::uint8_t* tsharp_rgba = nullptr;
        std::uint32_t tsharp_rgba_w = 0;
        std::uint32_t tsharp_rgba_h = 0;
        std::uint64_t tsharp_addr = 0;
        std::uint64_t tsharp_hash = 0;
        /// Fase 17: hasta 8 texturas `T#` ordenadas por SRT para `Set 0` binding 1 (`sampler2D[8]`).
        std::uint32_t tex_slot_count = 0;
        std::array<TexSlotBind, kMaxSampledTexSlots> tex_slots{};
        /// Fase 19 (ABI v18): texturas 3D muestreadas (`Set 0` binding 5, `sampler3D[4]`).
        std::uint32_t tex3d_slot_count = 0;
        std::array<std::uint64_t, kMaxSampledTex3DSlots> tex3d_addrs{};
        /// Fase 29 (ABI v32): slots SSBO multi-V# persistentes por VA (`Set 0 binding 7[0..23]`).
        std::uint32_t ssbo_slot_count = 0;
        std::uint32_t ssbo_write_mask = 0;
        std::array<SsboSlotBind, kMaxSsboSlots> ssbo_slots{};
        /// Metadatos de traza (YOTEI_TRACE_FRAME=1):
        std::uint64_t trace_seq = 0;
        /// Fase 23 (Bloque 2): secuencia PM4 compartida con `GuestDispatchCmd` y `GuestGdsOpCmd`.
        std::uint64_t op_seq = 0;
        std::uint64_t vs_va = 0;
        std::uint64_t ps_va = 0;
        std::uint64_t srt_va = 0;
        bool blend_enable = false;
        // Fase 21/23: registros crudos CB_BLEND0..7_CONTROL y constantes RGBA f32 de blending.
        std::uint32_t blend_control = 0;
        std::array<std::uint32_t, 8> blend_controls{};
        float blend_constants[4] = {0.0f, 0.0f, 0.0f, 0.0f};
        std::uint8_t cull_mode = 0;
        bool front_face_cw = false;
        bool vport_y_flip = false;
        /// Fase 27: viewport 0 (`PA_CL_VPORT_*`) y scissor (`PA_SC_*_SCISSOR`) reales del draw.
        bool has_vport = false;
        float vport_xscale = 0.0f;
        float vport_xoffset = 0.0f;
        float vport_yscale = 0.0f;
        float vport_yoffset = 0.0f;
        /// Fase 33: profundidad de viewport 0 (`PA_CL_VPORT_ZSCALE`/`ZOFFSET`) y `PA_CL_CLIP_CNTL`.
        bool has_vport_z = false;
        float vport_zscale = 0.0f;
        float vport_zoffset = 0.0f;
        std::uint32_t pa_clip_cntl = 0u;
        bool has_scissor = false;
        std::uint32_t scissor_tl_x = 0;
        std::uint32_t scissor_tl_y = 0;
        std::uint32_t scissor_br_x = 0;
        std::uint32_t scissor_br_y = 0;
        /// Fase 22 (Bloque 1): estado crudo de los productores MRT `CB_COLOR0..7` y depth `DB_Z`
        /// del draw (solo telemetria de traza; no crea attachments Vulkan). El nibble `i` de
        /// `cb_target_mask`/`cb_shader_mask` (4 bits por target) habilita el target `CBi`.
        std::array<std::uint64_t, 8> cb_bases{};
        std::array<std::uint32_t, 8> cb_infos{};
        std::array<VkFormat, 8> cb_vk_formats{
            VK_FORMAT_UNDEFINED, VK_FORMAT_UNDEFINED, VK_FORMAT_UNDEFINED, VK_FORMAT_UNDEFINED,
            VK_FORMAT_UNDEFINED, VK_FORMAT_UNDEFINED, VK_FORMAT_UNDEFINED, VK_FORMAT_UNDEFINED,
        };
        std::array<std::uint32_t, 8> cb_widths{};
        std::array<std::uint32_t, 8> cb_heights{};
        std::uint32_t cb_target_mask = 0xF;
        std::uint32_t cb_shader_mask = 0xF;
        std::uint32_t cb_color_control = 0x00CC0010u;
        std::uint8_t color_attachment_count = 1u;
        std::uint64_t db_z_read_base = 0;
        std::uint64_t db_z_write_base = 0;
        std::uint64_t db_stencil_read_base = 0;
        std::uint64_t db_stencil_write_base = 0;
        std::uint64_t db_htile_base = 0;
        std::uint32_t db_z_info = 0;
        std::uint32_t db_stencil_info = 0;
        float db_depth_clear = 0.0f;
        std::uint32_t db_stencil_clear = 0;
        std::uint32_t db_depth_control = 0;
        std::uint32_t db_stencil_control = 0;
        std::uint32_t db_stencil_ref_mask = 0x00FFFF00u;
        std::uint32_t db_stencil_ref_mask_bf = 0x00FFFF00u;
        std::uint32_t db_shader_control = 0;
        std::uint32_t db_width = 0;
        std::uint32_t db_height = 0;
        VkFormat db_vk_format = VK_FORMAT_UNDEFINED;
        /// Fase 32 (Bloque A): bit 0 = clear Depth, bit 1 = clear Stencil.
        std::uint8_t db_clear_mask = 0u;
    };

    /// Fase 19/32: operacion GDS/MEM ordenada con `GuestDispatchCmd` por `op_seq`.
    struct GuestGdsOpCmd {
        std::uint64_t op_seq = 0;
        std::uint8_t kind = 0;
        /// Fase 32 (Bloque C): bit 0 = `1` si `mem_va` pertenece a `indirect_page_hints`.
        std::uint8_t flags = 0u;
        std::uint32_t src_gds_off = 0;
        std::uint32_t dst_gds_off = 0;
        std::uint64_t src_mem_va = 0;
        std::uint64_t mem_va = 0;
        std::uint32_t size_bytes = 0;
        std::uint32_t fill_value = 0;
        std::uint32_t inline_len = 0;
        std::array<std::uint8_t, 256> inline_data{};
    };

    const GuestDispatchCmd* pm4_dispatches = nullptr;
    std::size_t pm4_dispatches_count = 0;
    const GuestGdsOpCmd* pm4_gds_ops = nullptr;
    std::size_t pm4_gds_ops_count = 0;
    const GuestDrawCmd* pm4_draws = nullptr;
    std::size_t pm4_draws_count = 0;
    /// Fase 19 (ABI v18): texturas 3D decodificadas en CPU (`RGBA16F`) a subir una vez por lote.
    const Tex3DSlotBind* pm4_tex3d_uploads = nullptr;
    std::size_t pm4_tex3d_uploads_count = 0;
    /// Fase 19 (ABI v12): snapshot GDS (64 KiB) desde `Pm4Tracker::gds_mem` para `Set 0 binding 4`.
    const std::uint8_t* pm4_gds_bytes = nullptr;
    std::size_t pm4_gds_bytes_len = 0;
    std::uint64_t pm4_gds_gen = 0;
};

/// Fase 15: metricas objetivas de la captura PNG de la superficie CB0.
struct Cb0CaptureMetrics {
    std::uint64_t total_pixels = 0;
    std::uint64_t nonzero_pixels = 0;
    std::uint64_t non_clear_pixels = 0;
    std::uint64_t unique_rgb_count = 0;
    std::uint32_t bbox_min_x = 0;
    std::uint32_t bbox_min_y = 0;
    std::uint32_t bbox_max_x = 0;
    std::uint32_t bbox_max_y = 0;
    std::uint8_t min_rgba[4] = {255, 255, 255, 255};
    std::uint8_t max_rgba[4] = {0, 0, 0, 0};
    std::uint8_t dominant_rgb[3] = {0, 0, 0};
    // Fase 23: formato real y estadisticas lineales (pre-sRGB) para evitar ocultar señal HDR/sub-8-bit.
    VkFormat surface_format = VK_FORMAT_UNDEFINED;
    std::uint64_t surface_va = 0;
    std::uint64_t linear_nonzero_pixels = 0;
    float min_linear_rgb[3] = {0.0f, 0.0f, 0.0f};
    float max_linear_rgb[3] = {0.0f, 0.0f, 0.0f};
};

class VkSwapchain {
public:
    static constexpr std::uint32_t kMaxFramesInFlight = 2;

    VkSwapchain() = default;
    ~VkSwapchain();

    VkSwapchain(const VkSwapchain&) = delete;
    VkSwapchain& operator=(const VkSwapchain&) = delete;
    VkSwapchain(VkSwapchain&&) = delete;
    VkSwapchain& operator=(VkSwapchain&&) = delete;

    /// Inicializa superficie Win32, swapchain, image views, command pools y sync.
    bool initialize(const VkContext& ctx, const Win32Window& window, const VkSwapchainConfig& config = {});

    /// Ejecuta un frame completo (acquire -> Dynamic Rendering clear + draw opcional -> barrier2 -> submit2 -> present).
    /// Recrea el swapchain automaticamente ante OUT_OF_DATE, SUBOPTIMAL o resize.
    bool render_frame(Win32Window& window, const VkLiftedPipeline* lifted_pipeline = nullptr);

    /// Presenta un frame del puente grafico vivo (`--boot-window`): si recibe pixeles RGBA8
    /// legibles del framebuffer de `libSceVideoOut` y el swapchain soporta `TRANSFER_DST`,
    /// sube mediante staging VMA y hace `vkCmdBlitImage` lineal al tamano de la ventana;
    /// en caso contrario limpia con el color PM4 / estado vivo mediante Dynamic Rendering.
    bool render_guest_frame(Win32Window& window,
                            const GuestFramePresentData& frame,
                            const VkLiftedPipeline* overlay_pipeline = nullptr);

    /// Recrea swapchain e image views preservando la superficie.
    bool recreate(const Win32Window& window);

    /// Destruye swapchain, sincronizacion, command pools y VkSurfaceKHR en orden seguro.
    void shutdown() noexcept;

    [[nodiscard]] bool is_initialized() const noexcept { return swapchain_ != VK_NULL_HANDLE; }
    [[nodiscard]] bool supports_transfer_dst() const noexcept { return supports_transfer_dst_; }
    [[nodiscard]] VkFormat color_format() const noexcept { return format_; }
    [[nodiscard]] VkPresentModeKHR present_mode() const noexcept { return present_mode_; }
    [[nodiscard]] VkExtent2D extent() const noexcept { return extent_; }
    [[nodiscard]] std::uint32_t image_count() const noexcept { return static_cast<std::uint32_t>(images_.size()); }
    [[nodiscard]] std::uint64_t frames_presented() const noexcept { return frame_counter_; }
    [[nodiscard]] std::uint64_t swaps_presented() const noexcept { return present_counter_; }
    [[nodiscard]] std::uint64_t guest_blits_presented() const noexcept { return guest_blit_counter_; }
    [[nodiscard]] std::uint64_t pm4_draws_executed() const noexcept { return pm4_draw_counter_; }
    [[nodiscard]] std::uint64_t pm4_dispatches_executed() const noexcept { return pm4_dispatch_counter_; }
    [[nodiscard]] std::uint64_t pm4_descriptor_binds() const noexcept { return pm4_descriptor_bind_counter_; }
    [[nodiscard]] std::uint64_t pm4_tsharp_uploads() const noexcept { return pm4_tsharp_upload_counter_; }
    [[nodiscard]] std::uint64_t pm4_tsharp_cache_hits() const noexcept { return pm4_tsharp_cache_hit_counter_; }
    [[nodiscard]] std::uint64_t pm4_guest_draws_executed() const noexcept { return pm4_guest_draw_counter_; }
    [[nodiscard]] std::uint64_t pm4_guest_dispatches_executed() const noexcept { return pm4_guest_dispatch_counter_; }
    [[nodiscard]] std::uint64_t pm4_uav_writes() const noexcept { return pm4_uav_write_counter_; }
    [[nodiscard]] std::uint64_t pm4_surface_chain_hits() const noexcept { return pm4_surface_chain_hit_counter_; }
    [[nodiscard]] std::uint64_t pm4_gds_fills_vk() const noexcept { return pm4_gds_fill_counter_; }
    [[nodiscard]] std::uint64_t pm4_gds_copies_vk() const noexcept { return pm4_gds_copy_counter_; }
    [[nodiscard]] std::uint64_t pm4_dispatch_indirect_vk() const noexcept { return pm4_dispatch_indirect_vk_counter_; }
    [[nodiscard]] std::uint64_t pm4_dispatch_indirect_ssbo_vk() const noexcept { return pm4_dispatch_indirect_ssbo_counter_; }
    [[nodiscard]] std::uint64_t pm4_dispatch_indirect_misses() const noexcept { return pm4_dispatch_indirect_miss_counter_; }
    [[nodiscard]] std::uint64_t pm4_dispatch_indirect_misses_buf() const noexcept { return pm4_dispatch_indirect_miss_buf_counter_; }
    [[nodiscard]] std::uint64_t pm4_dispatch_indirect_misses_zero() const noexcept { return pm4_dispatch_indirect_miss_zero_counter_; }
    [[nodiscard]] std::uint64_t pm4_depth_clears_vk() const noexcept { return pm4_depth_clears_vk_counter_; }
    [[nodiscard]] std::uint64_t pm4_depth_clears_init_vk() const noexcept { return pm4_depth_clears_init_vk_counter_; }
    [[nodiscard]] std::uint64_t pm4_depth_clears_pm4_vk() const noexcept { return pm4_depth_clears_pm4_vk_counter_; }
    [[nodiscard]] std::uint64_t pm4_uav_alias_clears_vk() const noexcept { return pm4_uav_alias_clears_vk_counter_; }
    [[nodiscard]] std::uint64_t pm4_ssbo_buffers_cached() const noexcept { return static_cast<std::uint64_t>(ssbo_buffer_cache_.size()); }
    [[nodiscard]] std::uint64_t pm4_ssbo_mem_ops() const noexcept { return pm4_ssbo_mem_ops_counter_; }
    // Fase 22 (Bloque 1): eventos recortados por el tope de slots por frame (`128` disp / `256` total).
    [[nodiscard]] std::uint64_t pm4_dispatch_cap_drops() const noexcept { return pm4_dispatch_cap_drop_counter_; }
    [[nodiscard]] std::uint64_t pm4_draw_cap_drops() const noexcept { return pm4_draw_cap_drop_counter_; }
    [[nodiscard]] std::uint64_t pm4_depth_only_draws() const noexcept { return pm4_depth_only_draw_counter_; }
    [[nodiscard]] std::uint64_t pm4_depth_sample_convs() const noexcept { return pm4_depth_sample_conv_counter_; }
    [[nodiscard]] std::uint64_t pm4_indexed_draws_executed() const noexcept { return pm4_indexed_draw_counter_; }
    [[nodiscard]] std::uint64_t pm4_draw_indirect_vk() const noexcept { return pm4_draw_indirect_vk_counter_; }
    [[nodiscard]] std::uint64_t pm4_draw_indirect_multi_vk() const noexcept { return pm4_draw_indirect_multi_vk_counter_; }
    [[nodiscard]] std::uint64_t pm4_draw_indirect_ssbo_vk() const noexcept { return pm4_draw_indirect_ssbo_counter_; }
    [[nodiscard]] std::uint64_t pm4_draw_indirect_cpu_vk() const noexcept { return pm4_draw_indirect_cpu_counter_; }
    [[nodiscard]] std::uint64_t pm4_draw_indirect_misses() const noexcept { return pm4_draw_indirect_miss_counter_; }
    [[nodiscard]] std::uint64_t pm4_draw_indirect_misses_buf() const noexcept { return pm4_draw_indirect_miss_buf_counter_; }
    [[nodiscard]] std::uint64_t pm4_draw_indirect_misses_zero() const noexcept { return pm4_draw_indirect_miss_zero_counter_; }
    [[nodiscard]] std::uint64_t pm4_draw_indirect_misses_idx0() const noexcept { return pm4_draw_indirect_miss_idx0_counter_; }
    [[nodiscard]] std::uint64_t pm4_bcn_native_uploads() const noexcept { return pm4_bcn_native_upload_counter_; }
    [[nodiscard]] bool texture_compression_bc_enabled() const noexcept {
        return ctx_ != nullptr && ctx_->texture_compression_bc_enabled();
    }
    [[nodiscard]] std::uint64_t depth_surfaces_cached() const noexcept { return static_cast<std::uint64_t>(depth_surface_cache_.size()); }
    [[nodiscard]] VkFormat depth_surface_format_or_undefined(std::uint64_t guest_va) const noexcept {
        const auto it = depth_surface_cache_.find(guest_va);
        return (it != depth_surface_cache_.end()) ? it->second.format : VK_FORMAT_UNDEFINED;
    }
    // Fase 15/16: consulta si una direccion VRAM ya tiene una superficie renderizada o escrita
    // por GPU (CB0 o UAV) para encadenar GPU Surface Cache -> T# sin decodificar ceros desde RAM.
    [[nodiscard]] bool has_cb0_surface(std::uint64_t guest_va) const noexcept {
        auto it = cb0_surface_cache_.find(guest_va);
        return guest_va != 0 && it != cb0_surface_cache_.end() && (it->second.initialized || it->second.gpu_written);
    }
    // Fase 26 B3 / Fase 28: consulta si un atlas T# HD o BCn nativo ya reside en GPU con las mismas dimensiones, formato y hash crudo.
    [[nodiscard]] bool has_hd_tex_surface(
        std::uint64_t guest_va,
        std::uint32_t width,
        std::uint32_t height,
        std::uint64_t raw_hash,
        VkFormat vk_format = VK_FORMAT_R8G8B8A8_UNORM,
        std::uint16_t dst_sel = 0) const noexcept {
        if (guest_va < 0x10000ULL || width == 0 || height == 0 || raw_hash == 0) {
            return false;
        }
        const VkFormat eff_fmt = (vk_format == VK_FORMAT_UNDEFINED) ? VK_FORMAT_R8G8B8A8_UNORM : vk_format;
        const auto it = hd_tex_cache_.find(guest_va);
        return it != hd_tex_cache_.end() && it->second.initialized &&
               it->second.view != VK_NULL_HANDLE &&
               it->second.width == width && it->second.height == height &&
               it->second.format == eff_fmt && it->second.dst_sel == dst_sel &&
               it->second.cpu_hash == raw_hash;
    }
    [[nodiscard]] bool has_hd_tex_va(std::uint64_t guest_va) const noexcept {
        if (guest_va < 0x10000ULL || depth_surface_cache_.find(guest_va) != depth_surface_cache_.end()) {
            return false;
        }
        const auto it = hd_tex_cache_.find(guest_va);
        return it != hd_tex_cache_.end() && it->second.initialized &&
               it->second.view != VK_NULL_HANDLE;
    }
    [[nodiscard]] std::uint64_t cb0_surfaces_cached() const noexcept { return static_cast<std::uint64_t>(cb0_surface_cache_.size()); }
    [[nodiscard]] const CbFormatCaps& cb_format_caps() const noexcept { return cb_format_caps_; }
    [[nodiscard]] VkFormat surface_format_or_undefined(std::uint64_t guest_va) const noexcept {
        const auto it = cb0_surface_cache_.find(guest_va);
        return (it != cb0_surface_cache_.end() && !it->second.is_3d) ? it->second.format : VK_FORMAT_UNDEFINED;
    }
    [[nodiscard]] std::uint64_t cb0_blits_presented() const noexcept { return cb0_blit_counter_; }
    /// Fase 14/15: captura la ultima superficie CB0 renderizada en un PNG RGBA8 y reporta
    /// estadisticas de pixeles no nulos y metricas detalladas de variacion/bounding box.
    bool capture_last_cb0_to_png(const std::string& png_path,
                                 std::uint64_t* out_nonzero_pixels = nullptr,
                                 std::uint64_t* out_total_pixels = nullptr,
                                 Cb0CaptureMetrics* out_metrics = nullptr);
    [[nodiscard]] const std::string& last_error() const noexcept { return last_error_; }

private:
    struct UploadSlot {
        VkBuffer staging_buffer = VK_NULL_HANDLE;
        VmaAllocation staging_alloc = nullptr;
        void* staging_mapped = nullptr;
        std::size_t staging_bytes = 0;
        VkImage image = VK_NULL_HANDLE;
        VmaAllocation image_alloc = nullptr;
        std::uint32_t width = 0;
        std::uint32_t height = 0;
    };

    bool create_swapchain_resources(const Win32Window& window, VkSwapchainKHR old_swapchain);
    void destroy_swapchain_resources() noexcept;
    bool create_frame_sync_and_commands();
    void destroy_frame_sync_and_commands() noexcept;
    bool ensure_upload_slot(std::uint32_t slot_index, std::uint32_t width, std::uint32_t height);
    void destroy_upload_resources() noexcept;
    /// Fase 12: inicializa bajo demanda el descriptor pool/sets y recursos VMA (SSBO V# + textura T# + sampler S#).
    bool ensure_rdna2_descriptors(VkDescriptorSetLayout set_layout);
    void destroy_rdna2_descriptors() noexcept;

    /// Fase 14/15/16: GPU Surface Cache unificado (`guest_va -> VkImage/VkImageView`)
    /// para render targets CB0 (`format_`) y superficies UAV escritas por Compute (`R8G8B8A8_UNORM`).
    struct Cb0Surface {
        VkImage image = VK_NULL_HANDLE;
        VmaAllocation alloc = nullptr;
        /// Vista RT (`R8G8B8A8_SRGB`, sin `STORAGE_BIT`).
        VkImageView view = VK_NULL_HANDLE;
        /// Vista UAV (`R8G8B8A8_UNORM`, con `STORAGE_BIT`, layout `GENERAL`).
        VkImageView uav_view = VK_NULL_HANDLE;
        std::uint32_t width = 0;
        std::uint32_t height = 0;
        VkFormat format = VK_FORMAT_R8G8B8A8_UNORM;
        /// Fase 22 (Bloque 2): sub-rectangulo activo escrito por el ultimo draw con VA explicita.
        std::uint32_t active_w = 0;
        std::uint32_t active_h = 0;
        /// Fase 30: resolucion logica reportada por el guest (sin clamp 1080p) para evitar `res_changed` espurio.
        std::uint32_t guest_active_w = 0;
        std::uint32_t guest_active_h = 0;
        std::uint32_t depth = 1;
        VkImageLayout current_layout = VK_IMAGE_LAYOUT_UNDEFINED;
        /// Fase 15: `false` solo antes del primer clear inicial; luego preserva contenido con LOAD_OP_LOAD.
        bool initialized = false;
        /// Fase 16: `true` cuando la imagen soporta `VK_IMAGE_USAGE_STORAGE_BIT` (`R8G8B8A8_UNORM`).
        bool is_storage_uav = false;
        /// Fase 19 (ABI v18): `true` para superficies 3D (`VK_IMAGE_TYPE_3D`, `R16G16B16A16_SFLOAT`).
        bool is_3d = false;
        /// Fase 16: `true` una vez que un Compute Shader (`OpImageWrite`) o Draw escribio en GPU.
        bool gpu_written = false;
        /// Fase 30: `true` cuando la superficie recibio al menos un draw grafico como Color Attachment (`CB0/MRT`).
        bool cb_written = false;
        /// Fase 17: generacion monotona de escritura GPU para omitir blits GPU->T# redundantes.
        std::uint64_t write_gen = 0;
        /// Fase 30: generacion de la ultima escritura grafica real (`CB0/MRT`, excluyendo `UAV2D`).
        std::uint64_t cb_write_gen = 0;
        /// Fase 19: hash FNV-64 de la ultima subida CPU->GPU (usado en texturas 3D `RGBA16F`).
        std::uint64_t cpu_hash = 0;
        /// Fase 17: conteo acumulado de draws graficos para elegir el CB0 principal estable.
        std::uint64_t draw_count = 0;
        /// Fase 26: ultimo `frame_counter_` en que esta superficie fue consultada o escrita (LRU seguro).
        std::uint64_t last_used_frame = 0;
        /// Fase 27: huella VRAM estimada en bytes para control de presupuesto al escalar a 3840x2160.
        VkDeviceSize est_bytes = 0;
        /// Fase 33: rol y formato del ultimo escritor (`0=none, 1=CB, 2=UAV`) para detectar aliasing
        /// destructivo UAV `R32_FLOAT` (`0x16`) -> CB `COLOR_10_11_11`/`16_16_16_16`/`8_8_8_8` (`0x5063c20000`).
        std::uint8_t last_writer_role = 0u;
        std::uint16_t last_uav_dfmt = 0u;
        std::uint8_t last_cb_fmt = 0u;
    };
    struct RetiredCb0Surface {
        Cb0Surface surface{};
        std::uint64_t retire_after_frame = 0;
    };
    /// Fase 25: cache separada de superficies Depth/Stencil (`D32_SFLOAT`, `D32_SFLOAT_S8_UINT`, `D16_UNORM`).
    /// Sin `STORAGE_BIT` ni `COLOR_ATTACHMENT_BIT` (prohibidos por Vulkan sobre formatos D/S).
    struct DepthSurface {
        VkImage image = VK_NULL_HANDLE;
        VmaAllocation alloc = nullptr;
        /// Vista attachment D/S (`DEPTH | STENCIL` si `has_stencil`, si no solo `DEPTH`).
        VkImageView ds_view = VK_NULL_HANDLE;
        /// Vista sampled solo-depth (`VK_IMAGE_ASPECT_DEPTH_BIT`).
        VkImageView depth_view = VK_NULL_HANDLE;
        /// Vista sampled solo-stencil (`VK_IMAGE_ASPECT_STENCIL_BIT`, solo si `has_stencil`).
        VkImageView stencil_view = VK_NULL_HANDLE;
        std::uint32_t width = 0;
        std::uint32_t height = 0;
        std::uint32_t active_w = 0;
        std::uint32_t active_h = 0;
        /// Fase 33: resolucion logica del guest (`db_width x db_height`) para evitar ping-pong
        /// `ds_res_changed` (`1920x1080 <-> 3840x2160`) cuando solo cambia `any_att_4k`.
        std::uint32_t guest_active_w = 0;
        std::uint32_t guest_active_h = 0;
        VkFormat format = VK_FORMAT_UNDEFINED;
        bool has_stencil = false;
        VkImageLayout current_layout = VK_IMAGE_LAYOUT_UNDEFINED;
        bool initialized = false;
        bool gpu_written = false;
        std::uint64_t write_gen = 0;
        std::uint64_t stencil_write_gen = 0;
        std::uint64_t draw_count = 0;
        /// Fase 27: LRU seguro y huella VRAM estimada en `depth_surface_cache_`.
        std::uint64_t last_used_frame = 0;
        VkDeviceSize est_bytes = 0;
    };
    struct RetiredDepthSurface {
        DepthSurface surface{};
        std::uint64_t retire_after_frame = 0;
    };
    /// Fase 26 (ABI v26): cache persistente de SSBOs RAW indexada por `base_va` para `Set 0 binding 7[0..7]`
    /// y `vkCmdDispatchIndirect` directo desde GPU sin pasar por CPU.
    struct GpuSsboBuffer {
        VkBuffer buffer = VK_NULL_HANDLE;
        VmaAllocation alloc = nullptr;
        std::uint64_t base_va = 0;
        VkDeviceSize size_bytes = 0;
        bool gpu_written = false;
        bool from_compute = false;
        bool indirect_eligible = false;
        std::uint64_t write_gen = 0;
        std::uint64_t cpu_hash = 0;
        std::uint64_t last_used_frame = 0;
        bool initialized = false;
    };
    struct RetiredSsboBuffer {
        VkBuffer buffer = VK_NULL_HANDLE;
        VmaAllocation alloc = nullptr;
        std::uint64_t retire_after_frame = 0;
    };
    static constexpr std::size_t kMaxSsboCacheBuffers = 2048;
    static constexpr VkDeviceSize kMaxSsboCacheTotalBytes = 512ULL * 1024ULL * 1024ULL;
    static constexpr VkDeviceSize kMaxSsboSingleBytes = 16ULL * 1024ULL * 1024ULL;
    static constexpr VkDeviceSize kMinSsboSingleBytes = 4096ULL;
    static constexpr std::uint32_t kMaxIndSanSetsPerFrame = 1536;
    static constexpr std::uint32_t kMaxMultiIndDrawsPerCmd = 256;
    static constexpr std::uint32_t kMaxMultiIndCmdsPerFrame = 256;
    static constexpr std::size_t kMaxKnownIndirectPages = 8192;
    GpuSsboBuffer* find_ssbo_containing(std::uint64_t guest_va) noexcept;
    GpuSsboBuffer* ensure_ssbo_buffer(
        VkCommandBuffer cmd,
        std::uint64_t guest_va,
        std::uint64_t requested_bytes,
        bool is_write,
        VkDeviceSize& io_staging_cursor,
        bool& io_uploaded_any,
        std::unordered_set<std::uint64_t>& checked_this_frame,
        std::uint64_t* out_raw_offset);
    bool evict_one_lru_ssbo_buffer(std::uint64_t protected_va) noexcept;
    void collect_retired_ssbo_buffers(bool force_all) noexcept;
    void destroy_ssbo_buffers() noexcept;
    bool ensure_indirect_sanitize_pipeline();
    void destroy_indirect_sanitize_pipeline() noexcept;
    VkResult wait_fence_pumped(VkDevice dev, VkFence fence, Win32Window& window, const char* stage_label) noexcept;
    VkResult acquire_next_image_pumped(VkDevice dev, Win32Window& window, std::uint32_t* out_image_index) noexcept;
    static constexpr std::size_t kMaxCb0Surfaces = 768;
    static constexpr VkDeviceSize kMaxCb0CacheTotalBytes = 2560ULL * 1024ULL * 1024ULL;
    static constexpr std::size_t kMaxDepthSurfaces = 64;
    static constexpr VkDeviceSize kMaxDepthCacheTotalBytes = 512ULL * 1024ULL * 1024ULL;
    static constexpr std::uint32_t kMaxDepthConvSetsPerFrame = 128;
    bool evict_one_lru_depth_surface(std::uint64_t protected_va) noexcept;
    DepthSurface* ensure_depth_surface(
        std::uint64_t depth_va,
        std::uint32_t width,
        std::uint32_t height,
        VkFormat requested_format);
    bool ensure_depth_conv_pipelines();
    void destroy_depth_conv_pipelines() noexcept;
    void collect_retired_depth_surfaces(bool force_all) noexcept;
    void destroy_depth_surfaces() noexcept;
    Cb0Surface* ensure_cb0_surface(
        std::uint64_t guest_va,
        std::uint32_t width,
        std::uint32_t height,
        VkFormat requested_format = VK_FORMAT_UNDEFINED);
    /// Fase 16/23: obtiene o crea una superficie UAV (`STORAGE_BIT`, por defecto HDR FP16 si es nueva).
    Cb0Surface* ensure_uav_surface(
        std::uint64_t guest_va,
        std::uint32_t width,
        std::uint32_t height,
        VkFormat requested_format = VK_FORMAT_UNDEFINED);
    /// Fase 19 (ABI v18): obtiene o crea una superficie UAV 3D (`VK_IMAGE_TYPE_3D`, `R16G16B16A16_SFLOAT`).
    Cb0Surface* ensure_uav3d_surface(
        std::uint64_t guest_va,
        std::uint32_t width,
        std::uint32_t height,
        std::uint32_t depth);
    /// Fase 26 B3 / Fase 28: cache GPU persistente para atlas T# HD (`RGBA8`) y texturas BCn nativas (`BC6H`/`BC7`).
    struct HdTexSurface {
        VkImage image = VK_NULL_HANDLE;
        VmaAllocation alloc = nullptr;
        VkImageView view = VK_NULL_HANDLE;
        std::uint32_t width = 0;
        std::uint32_t height = 0;
        VkFormat format = VK_FORMAT_R8G8B8A8_UNORM;
        std::uint16_t dst_sel = 0;
        VkDeviceSize est_bytes = 0;
        std::uint64_t cpu_hash = 0;
        std::uint64_t last_used_frame = 0;
        bool initialized = false;
    };
    struct RetiredHdTexSurface {
        HdTexSurface surface{};
        std::uint64_t retire_after_frame = 0;
    };
    static constexpr std::size_t kMaxHdTexSurfaces = 512;
    static constexpr std::uint32_t kMaxHdTexDim = 2048;
    static constexpr VkDeviceSize kMaxHdTexCacheTotalBytes = 512ULL * 1024ULL * 1024ULL;
    static constexpr VkDeviceSize kRdna2HdTexStagingBytes = 24ULL * 1024ULL * 1024ULL;
    bool ensure_hd_tex_staging() noexcept;
    bool evict_one_lru_hd_tex_surface() noexcept;
    HdTexSurface* ensure_hd_tex_surface(
        std::uint64_t guest_va,
        std::uint32_t width,
        std::uint32_t height,
        VkFormat format = VK_FORMAT_R8G8B8A8_UNORM,
        std::uint16_t dst_sel = 0);
    void collect_retired_hd_tex_surfaces(bool force_all) noexcept;
    void destroy_hd_tex_surfaces() noexcept;
    bool evict_one_lru_cb0_surface() noexcept;
    void reset_custom_rdna2_slots() noexcept;
    void collect_retired_cb0_surfaces(bool force_all) noexcept;
    void destroy_cb0_surfaces() noexcept;

    const VkContext* ctx_ = nullptr;
    VkSwapchainConfig config_{};

    VkSurfaceKHR surface_ = VK_NULL_HANDLE;
    VkSwapchainKHR swapchain_ = VK_NULL_HANDLE;
    VkQueue present_queue_ = VK_NULL_HANDLE;
    std::uint32_t present_queue_family_ = 0;

    VkFormat format_ = VK_FORMAT_B8G8R8A8_SRGB;
    VkColorSpaceKHR color_space_ = VK_COLOR_SPACE_SRGB_NONLINEAR_KHR;
    VkPresentModeKHR present_mode_ = VK_PRESENT_MODE_FIFO_KHR;
    VkExtent2D extent_{};

    std::vector<VkImage> images_;
    std::vector<VkImageView> image_views_;
    // Un semaforo render_finished por imagen del swapchain evita que la validacion
    // detecte reutilizacion prematura mientras el motor de presentacion lo retiene.
    std::vector<VkSemaphore> render_finished_semaphores_;
    std::vector<VkFence> images_in_flight_;

    std::array<VkCommandPool, kMaxFramesInFlight> command_pools_{};
    std::array<VkCommandBuffer, kMaxFramesInFlight> command_buffers_{};
    std::array<VkSemaphore, kMaxFramesInFlight> image_available_semaphores_{};
    std::array<VkFence, kMaxFramesInFlight> in_flight_fences_{};
    std::array<UploadSlot, kMaxFramesInFlight> upload_slots_{};

    // Fase 12/15/16/17 (ABI v6): recursos Vulkan 1.3 para enlazar descriptores RDNA2 por slot de draw/dispatch
    // (Set 0: binding 0 = V# SSBO RW 64 KiB, binding 1 = `sampler2D[8]` T#/S# multi-textura,
    //  binding 2 = SMEM/SRT SSBO 4 KiB, binding 3 = UAV storageImage RGBA8).
    // Fase 28: ampliar a 1024 slots/frame y 1024 slots indirectos para reducir drops e `ind_miss`.
    static constexpr std::uint32_t kMaxRdna2SlotsPerFrame = 1024;
    static constexpr std::uint32_t kMaxSampledTexSlots = GuestFramePresentData::kMaxSampledTexSlots;
    static constexpr std::uint32_t kMaxUavImageSlots = GuestFramePresentData::kMaxUavImageSlots;
    static constexpr std::uint32_t kMaxSampledTex3DSlots = GuestFramePresentData::kMaxSampledTex3DSlots;
    static constexpr std::uint32_t kMaxUav3DImageSlots = GuestFramePresentData::kMaxUav3DImageSlots;
    static constexpr std::uint32_t kMaxSsboSlots = GuestFramePresentData::kMaxSsboSlots;
    static constexpr std::uint32_t kMaxTexUploadsPerFrame = 24;
    static constexpr std::uint32_t kRdna2TexWidth = 256;
    static constexpr std::uint32_t kRdna2TexHeight = 256;
    static constexpr VkDeviceSize kRdna2SsboBytes = 16384;
    static constexpr VkDeviceSize kRdna2SmemBytes = 8192;
    static constexpr VkDeviceSize kRdna2DummySsboBytes = 4096;
    static constexpr VkDeviceSize kRdna2SsboStagingBytes = 32u * 1024u * 1024u;
    static constexpr VkDeviceSize kRdna2GdsBytes = 65536;
    static constexpr std::uint32_t kRdna2IndirectSlots = 1024;
    static constexpr VkDeviceSize kRdna2IndirectStride = 16;
    static constexpr VkDeviceSize kRdna2IndirectBytes = kRdna2IndirectSlots * kRdna2IndirectStride;
    VkDescriptorPool rdna2_desc_pool_ = VK_NULL_HANDLE;
    VkDescriptorSetLayout rdna2_desc_layout_cached_ = VK_NULL_HANDLE;
    std::array<std::array<VkDescriptorSet, kMaxRdna2SlotsPerFrame>, kMaxFramesInFlight> rdna2_desc_sets_{};
    std::array<VkBuffer, kMaxFramesInFlight> rdna2_ssbo_buffers_{};
    std::array<VmaAllocation, kMaxFramesInFlight> rdna2_ssbo_allocs_{};
    std::array<void*, kMaxFramesInFlight> rdna2_ssbo_mapped_{};
    std::array<VkBuffer, kMaxFramesInFlight> rdna2_smem_buffers_{};
    std::array<VmaAllocation, kMaxFramesInFlight> rdna2_smem_allocs_{};
    std::array<void*, kMaxFramesInFlight> rdna2_smem_mapped_{};
    VkBuffer rdna2_gds_buffer_ = VK_NULL_HANDLE;
    VmaAllocation rdna2_gds_alloc_ = nullptr;
    void* rdna2_gds_mapped_ = nullptr;
    std::uint64_t rdna2_gds_synced_gen_ = 0;
    VkBuffer rdna2_indirect_buffer_ = VK_NULL_HANDLE;
    VmaAllocation rdna2_indirect_alloc_ = nullptr;
    std::unordered_map<std::uint64_t, std::uint32_t> rdna2_indirect_va_to_off_{};
    std::unordered_map<std::uint64_t, std::uint64_t> rdna2_indirect_va_write_gen_{};
    std::array<std::uint64_t, kRdna2IndirectSlots> rdna2_indirect_slot_va_{};
    std::uint32_t rdna2_indirect_next_slot_ = 0;
    /// Fase 26 (ABI v26/v29): buffer dummy 4 KiB en ceros y staging 16 MiB/frame para `Set 0 binding 7[0..7]` y V# RO de draw.
    VkBuffer rdna2_dummy_ssbo_buffer_ = VK_NULL_HANDLE;
    VmaAllocation rdna2_dummy_ssbo_alloc_ = nullptr;
    std::array<VkBuffer, kMaxFramesInFlight> rdna2_ssbo_staging_buffers_{};
    std::array<VmaAllocation, kMaxFramesInFlight> rdna2_ssbo_staging_allocs_{};
    std::array<void*, kMaxFramesInFlight> rdna2_ssbo_staging_mapped_{};
    VkDeviceSize min_ssbo_offset_align_ = 256;
    /// Fase 17/23: banco residente de 16 texturas `256x256` (`Set 0` binding 1 `[0..15]`) en
    /// `RGBA16_SFLOAT` (cuando la GPU lo soporta) para no re-cuantizar snapshots HDR GPU->T#.
    std::array<VkImage, kMaxSampledTexSlots> rdna2_tex_images_{};
    std::array<VmaAllocation, kMaxSampledTexSlots> rdna2_tex_allocs_{};
    std::array<VkImageView, kMaxSampledTexSlots> rdna2_tex_views_{};
    /// Fase 29 (Bloque B): pool acotado de texturas scratch a resolucion nativa (hasta 1920x1080)
    /// en `rdna2_tex_format_` (`RGBA16F`) para `GPU_SNAP_UAV`/`GPU_CONV_STENCIL` sin recorte 256x256.
    struct NativeScratchTex {
        VkImage image = VK_NULL_HANDLE;
        VmaAllocation alloc = nullptr;
        VkImageView view = VK_NULL_HANDLE;
        std::uint32_t width = 0;
        std::uint32_t height = 0;
        VkImageLayout current_layout = VK_IMAGE_LAYOUT_UNDEFINED;
        std::uint64_t cached_va = 0;
        std::uint64_t cached_gen = 0;
        std::uint32_t cached_src_w = 0;
        std::uint32_t cached_src_h = 0;
        std::uint8_t cached_kind = 0;
        std::uint64_t last_used_seq = 0;
    };
    static constexpr std::size_t kMaxNativeScratchTex = 16;
    static constexpr std::uint32_t kMaxNativeScratchW = 1920;
    static constexpr std::uint32_t kMaxNativeScratchH = 1080;
    std::array<NativeScratchTex, kMaxNativeScratchTex> native_scratch_pool_{};
    std::uint64_t native_scratch_use_seq_ = 0;
    NativeScratchTex* acquire_native_scratch_tex(
        std::uint64_t guest_va,
        std::uint64_t gen,
        std::uint32_t src_w,
        std::uint32_t src_h,
        std::uint8_t kind,
        std::uint32_t& io_in_use_mask,
        bool& out_cache_hit) noexcept;
    void invalidate_native_scratch_va(std::uint64_t guest_va) noexcept;
    void destroy_native_scratch_pool() noexcept;
    VkFormat rdna2_tex_format_ = VK_FORMAT_R8G8B8A8_UNORM;
    CbFormatCaps cb_format_caps_{};
    /// Fase 16: imagen UAV de respaldo (`R8G8B8A8_UNORM`, `STORAGE_BIT`) para Set 0 binding 3.
    VkImage rdna2_uav_image_ = VK_NULL_HANDLE;
    VmaAllocation rdna2_uav_alloc_ = nullptr;
    VkImageView rdna2_uav_view_ = VK_NULL_HANDLE;
    /// Fase 19 (ABI v18): imagenes 3D dummy (`R16G16B16A16_SFLOAT`, 4x4x4) para Set 0 binding 5/6.
    std::array<VkImage, kMaxSampledTex3DSlots> rdna2_tex3d_images_{};
    std::array<VmaAllocation, kMaxSampledTex3DSlots> rdna2_tex3d_allocs_{};
    std::array<VkImageView, kMaxSampledTex3DSlots> rdna2_tex3d_views_{};
    VkImage rdna2_uav3d_image_ = VK_NULL_HANDLE;
    VmaAllocation rdna2_uav3d_alloc_ = nullptr;
    VkImageView rdna2_uav3d_view_ = VK_NULL_HANDLE;
    bool rdna2_3d_format_ok_ = false;
    std::array<std::array<bool, kMaxRdna2SlotsPerFrame>, kMaxFramesInFlight> rdna2_slot_has_custom_tex2d_{};
    std::array<std::array<bool, kMaxRdna2SlotsPerFrame>, kMaxFramesInFlight> rdna2_slot_has_custom_3d_{};
    std::array<std::array<bool, kMaxRdna2SlotsPerFrame>, kMaxFramesInFlight> rdna2_slot_has_custom_uav2d_{};
    std::array<std::array<std::uint8_t, kMaxRdna2SlotsPerFrame>, kMaxFramesInFlight> rdna2_slot_has_custom_ssbo_{};
    std::array<std::uint32_t, kMaxFramesInFlight> rdna2_used_slots_{};
    VkSampler rdna2_sampler_ = VK_NULL_HANDLE;
    std::array<VkBuffer, kMaxFramesInFlight> rdna2_tex_staging_buffers_{};
    std::array<VmaAllocation, kMaxFramesInFlight> rdna2_tex_staging_allocs_{};
    std::array<void*, kMaxFramesInFlight> rdna2_tex_staging_mapped_{};
    /// Fase 26 B3: staging lazy por frame (16 MiB) para subida CPU->GPU de atlas T# HD (`RGBA8`).
    std::array<VkBuffer, kMaxFramesInFlight> rdna2_hd_tex_staging_buffers_{};
    std::array<VmaAllocation, kMaxFramesInFlight> rdna2_hd_tex_staging_allocs_{};
    std::array<void*, kMaxFramesInFlight> rdna2_hd_tex_staging_mapped_{};
    /// Fase 19 (ABI v18): staging buffers de subida CPU->GPU para texturas 3D (`RGBA16F`, hasta 4 MiB/frame).
    static constexpr VkDeviceSize kRdna2Tex3DStagingBytes = 4u * 1024u * 1024u;
    std::array<VkBuffer, kMaxFramesInFlight> rdna2_tex3d_staging_buffers_{};
    std::array<VmaAllocation, kMaxFramesInFlight> rdna2_tex3d_staging_allocs_{};
    std::array<void*, kMaxFramesInFlight> rdna2_tex3d_staging_mapped_{};
    /// Fase 25/26 (ABI v29): index buffer dinamico por frame para `DRAW_INDEX_2` / `DRAW_INDEX_OFFSET_2` (`2 MiB`/frame).
    static constexpr VkDeviceSize kRdna2IndexBufferBytes = 2u * 1024u * 1024u;
    std::array<VkBuffer, kMaxFramesInFlight> rdna2_index_buffers_{};
    std::array<VmaAllocation, kMaxFramesInFlight> rdna2_index_allocs_{};
    std::array<void*, kMaxFramesInFlight> rdna2_index_mapped_{};
    bool rdna2_tex_layout_ready_ = false;
    std::array<std::uint64_t, kMaxSampledTexSlots> rdna2_tex_cached_addrs_{};
    std::array<std::uint64_t, kMaxSampledTexSlots> rdna2_tex_cached_hashes_{};
    std::array<std::uint64_t, kMaxSampledTexSlots> rdna2_tex_cached_gens_{};
    std::array<std::uint32_t, kMaxSampledTexSlots> rdna2_tex_cached_src_w_{};
    std::array<std::uint32_t, kMaxSampledTexSlots> rdna2_tex_cached_src_h_{};
    /// Fase 25: 0=color/UAV, 1=depth, 2=stencil.
    std::array<std::uint8_t, kMaxSampledTexSlots> rdna2_tex_cached_kind_{};
    /// Fase 25: mini-compute interno para convertir Depth/Stencil a `rdna2_tex_images_[t]` (`RGBA16F`).
    VkDescriptorSetLayout ds_conv_desc_layout_ = VK_NULL_HANDLE;
    VkPipelineLayout ds_conv_layout_ = VK_NULL_HANDLE;
    VkPipeline ds_conv_depth_pipe_ = VK_NULL_HANDLE;
    VkPipeline ds_conv_stencil_pipe_ = VK_NULL_HANDLE;
    VkSampler ds_conv_sampler_ = VK_NULL_HANDLE;
    VkDescriptorPool ds_conv_desc_pool_ = VK_NULL_HANDLE;
    std::array<std::array<VkDescriptorSet, kMaxDepthConvSetsPerFrame>, kMaxFramesInFlight> ds_conv_desc_sets_{};
    std::uint32_t ds_conv_next_slot_ = 0;
    bool ds_conv_init_attempted_ = false;
    /// Fase 26/30: micro-compute sanitizadores anti-TDR para indirect dispatch, draw y multi-draw (`0x38`).
    VkDescriptorSetLayout ind_san_desc_layout_ = VK_NULL_HANDLE;
    VkPipelineLayout ind_san_layout_ = VK_NULL_HANDLE;
    VkPipeline ind_san_pipe_ = VK_NULL_HANDLE;
    VkPipeline ind_draw_san_pipe_ = VK_NULL_HANDLE;
    VkPipeline ind_multi_draw_san_pipe_ = VK_NULL_HANDLE;
    VkPipeline ind_count_san_pipe_ = VK_NULL_HANDLE;
    VkDescriptorPool ind_san_desc_pool_ = VK_NULL_HANDLE;
    VkBuffer ind_san_dst_buffer_ = VK_NULL_HANDLE;
    VmaAllocation ind_san_dst_alloc_ = nullptr;
    VkBuffer ind_draw_san_dst_buffer_ = VK_NULL_HANDLE;
    VmaAllocation ind_draw_san_dst_alloc_ = nullptr;
    VkBuffer ind_multi_draw_san_dst_buffer_ = VK_NULL_HANDLE;
    VmaAllocation ind_multi_draw_san_dst_alloc_ = nullptr;
    VkBuffer ind_count_san_dst_buffer_ = VK_NULL_HANDLE;
    VmaAllocation ind_count_san_dst_alloc_ = nullptr;
    std::array<std::array<VkDescriptorSet, kMaxIndSanSetsPerFrame>, kMaxFramesInFlight> ind_san_desc_sets_{};
    std::array<std::uint32_t, kMaxFramesInFlight> ind_san_used_count_{};
    /// Fase 29 (Bloque C): cache de estado enlazado por slot sanitizador para deduplicar `vkUpdateDescriptorSets`.
    struct IndSanBoundState {
        VkBuffer src_buf = VK_NULL_HANDLE;
        VkDeviceSize src_range = 0;
        VkBuffer dst_buf = VK_NULL_HANDLE;
    };
    std::array<std::array<IndSanBoundState, kMaxIndSanSetsPerFrame>, kMaxFramesInFlight> ind_san_bound_state_{};
    std::array<bool, kMaxFramesInFlight> ind_san_dirty_{};
    std::uint32_t ind_san_next_slot_ = 0;
    std::uint32_t ind_multi_draw_next_cmd_ = 0;
    bool ind_san_init_attempted_ = false;
    /// Fase 30: paginas de 4 KiB (`va >> 12`) vistas como destino/origen de comandos indirectos.
    std::unordered_set<std::uint64_t> known_indirect_pages_;

    std::uint32_t current_frame_ = 0;
    std::uint64_t frame_counter_ = 0;
    std::uint64_t present_counter_ = 0;
    std::uint64_t last_presented_cb0_va_ = 0;
    VkDeviceSize cb0_cache_total_bytes_ = 0;
    VkDeviceSize depth_cache_total_bytes_ = 0;
    std::uint64_t guest_blit_counter_ = 0;
    std::uint64_t pm4_draw_counter_ = 0;
    std::uint64_t pm4_dispatch_counter_ = 0;
    std::uint64_t pm4_descriptor_bind_counter_ = 0;
    std::uint64_t pm4_tsharp_upload_counter_ = 0;
    std::uint64_t pm4_tsharp_cache_hit_counter_ = 0;
    std::uint64_t pm4_guest_draw_counter_ = 0;
    std::uint64_t pm4_guest_dispatch_counter_ = 0;
    std::uint64_t pm4_uav_write_counter_ = 0;
    std::uint64_t pm4_gds_fill_counter_ = 0;
    std::uint64_t pm4_gds_copy_counter_ = 0;
    std::uint64_t pm4_dispatch_indirect_vk_counter_ = 0;
    std::uint64_t pm4_dispatch_indirect_ssbo_counter_ = 0;
    std::uint64_t pm4_dispatch_indirect_miss_counter_ = 0;
    std::uint64_t pm4_dispatch_indirect_miss_buf_counter_ = 0;
    std::uint64_t pm4_dispatch_indirect_miss_zero_counter_ = 0;
    std::uint64_t pm4_depth_clears_vk_counter_ = 0;
    std::uint64_t pm4_depth_clears_init_vk_counter_ = 0;
    std::uint64_t pm4_depth_clears_pm4_vk_counter_ = 0;
    std::unordered_map<std::uint64_t, std::uint8_t> pending_vk_db_clear_;
    std::uint64_t pm4_uav_alias_clears_vk_counter_ = 0;
    std::uint64_t pm4_ssbo_mem_ops_counter_ = 0;
    std::uint64_t pm4_dispatch_cap_drop_counter_ = 0;
    std::uint64_t pm4_draw_cap_drop_counter_ = 0;
    std::uint64_t pm4_depth_only_draw_counter_ = 0;
    std::uint64_t pm4_depth_sample_conv_counter_ = 0;
    std::uint64_t pm4_indexed_draw_counter_ = 0;
    std::uint64_t pm4_draw_indirect_vk_counter_ = 0;
    std::uint64_t pm4_draw_indirect_multi_vk_counter_ = 0;
    std::uint64_t pm4_draw_indirect_ssbo_counter_ = 0;
    std::uint64_t pm4_draw_indirect_cpu_counter_ = 0;
    std::uint64_t pm4_draw_indirect_miss_counter_ = 0;
    std::uint64_t pm4_draw_indirect_miss_buf_counter_ = 0;
    std::uint64_t pm4_draw_indirect_miss_zero_counter_ = 0;
    std::uint64_t pm4_draw_indirect_miss_idx0_counter_ = 0;
    std::uint64_t pm4_bcn_native_upload_counter_ = 0;
    std::uint64_t pm4_surface_chain_hit_counter_ = 0;
    /// Fase 25: generador monotono compartido entre `Cb0Surface::write_gen` y `DepthSurface::write_gen`
    /// para desempatar VAs aliased (`0x5002870000`, `0x505c830000`).
    std::uint64_t global_gpu_write_gen_ = 0;
    std::uint64_t cb0_blit_counter_ = 0;
    std::unordered_map<std::uint64_t, Cb0Surface> cb0_surface_cache_;
    std::vector<RetiredCb0Surface> retired_cb0_surfaces_;
    std::unordered_map<std::uint64_t, HdTexSurface> hd_tex_cache_;
    std::vector<RetiredHdTexSurface> retired_hd_tex_surfaces_;
    VkDeviceSize hd_tex_cache_total_bytes_ = 0;
    std::unordered_map<std::uint64_t, DepthSurface> depth_surface_cache_;
    std::unordered_map<std::uint64_t, std::uint64_t> stencil_va_to_depth_va_;
    std::vector<RetiredDepthSurface> retired_depth_surfaces_;
    std::map<std::uint64_t, GpuSsboBuffer> ssbo_buffer_cache_;
    std::vector<RetiredSsboBuffer> retired_ssbo_buffers_;
    VkDeviceSize ssbo_cache_total_bytes_ = 0;
    std::uint64_t last_cb0_rendered_va_ = 0;
    std::uint64_t active_preferred_cb0_va_ = 0;
    std::array<std::uint64_t, 8> known_videoout_vas_{};
    std::uint32_t known_videoout_va_count_ = 0;
    bool is_known_videoout_va(std::uint64_t va) const noexcept {
        if (va == 0) {
            return false;
        }
        for (std::uint32_t i = 0; i < known_videoout_va_count_; ++i) {
            if (known_videoout_vas_[i] == va) {
                return true;
            }
        }
        return false;
    }
    std::uint64_t primary_cb0_pixels_ = 0;
    std::uint64_t primary_cb0_draws_ = 0;
    bool supports_transfer_dst_ = false;
    bool needs_recreate_ = false;
    std::string last_error_;

    // Mini-RenderDoc nativo (`YOTEI_TRACE_FRAME=1`): volcado por pase de CB0, UAV y slots T#.
    struct TraceSlotInfo {
        const char* status = "UNUSED";
        std::uint64_t addr = 0;
        std::uint64_t actual_addr = 0;
        std::uint64_t gen = 0;
        std::uint32_t w = 0;
        std::uint32_t h = 0;
        VkImage actual_image = VK_NULL_HANDLE;
        VkFormat actual_format = VK_FORMAT_UNDEFINED;
        std::uint32_t actual_w = 0;
        std::uint32_t actual_h = 0;
        bool can_trace_dump = false;
    };
    bool trace_init_done_ = false;
    bool trace_enabled_ = false;
    std::string trace_dir_;
    std::uint64_t trace_after_draw_ = 0;
    std::uint64_t trace_max_draws_ = 64;
    std::uint64_t trace_max_disps_ = 48;
    std::uint64_t trace_draws_dumped_ = 0;
    std::uint64_t trace_disps_dumped_ = 0;
    std::unordered_map<std::uint64_t, std::uint64_t> trace_dumped_tex_keys_;
    std::array<TraceSlotInfo, kMaxSampledTexSlots> trace_last_slots_{};

    // Fase 22 (Bloque 1): ventana de traza por frame (draws y dispatches del MISMO frame) y tabla
    // de productores por VA invitada (`CB0`, `MRT1..7`, `DB_Z_*`, `UAV2D*`, `UAV3D`). Con
    // `trace_max_frames_ == 0` rige el modo legado (sin ventana ni tabla). Con la traza apagada el
    // costo es un unico `if (trace_enabled_)` por frame; con ventana explicita la tabla se puebla
    // en RAM desde el frame 1 (`trace_producers_active_`) y solo se escribe a disco dentro de la
    // ventana (`trace_meta_active_`).
    struct TraceProducerInfo {
        const char* kind = "NONE";        // primer productor registrado para la VA
        const char* last_kind = "NONE";   // ultimo productor registrado
        std::uint64_t shader_va = 0;      // `ps_va`/`cs_va` del PRIMER productor
        std::uint64_t last_shader_va = 0; // `ps_va`/`cs_va` del ULTIMO productor
        std::uint64_t seq = 0;
        std::uint64_t op_seq = 0;
        std::uint64_t frame = 0;
        std::uint64_t last_seq = 0;
        std::uint64_t last_op_seq = 0;
        std::uint64_t last_frame = 0;
        // Productor anterior al ultimo: permite describir la VA sin atribuirle al evento lector su
        // propia escritura (`describe_producer` con `self_seq`/`self_frame`).
        const char* prev_kind = "NONE";
        std::uint64_t prev_shader_va = 0;
        std::uint64_t prev_seq = 0;
        std::uint64_t prev_op_seq = 0;
        std::uint64_t prev_frame = 0;
        std::uint32_t w = 0;
        std::uint32_t h = 0;
        std::uint32_t fmt = 0;
        // bit0 escritura activa/despachado, bit2 bloqueado por CB0 (o por una superficie 2D en
        // UAV3D), bit3 ind_miss, bit4 sin superficie (cap 128 o no creada), bit5 UAV2D bloqueado por 3D.
        std::uint32_t flags = 0;
        std::uint32_t writes = 0;
    };
    static constexpr std::size_t kTraceMaxProducerVas = 4096;
    std::uint64_t trace_max_frames_ = 0;
    bool trace_window_opened_ = false;
    bool trace_window_closed_ = false;
    std::uint64_t trace_frames_captured_ = 0;
    bool trace_frame_active_ = false;      // draws/dispatches del frame dentro de la ventana
    bool trace_meta_active_ = false;       // ventana explicita: metadatos a disco + descripcion de slots
    bool trace_producers_active_ = false;  // ventana explicita: tabla de productores en RAM desde el frame 1
    bool trace_dump_producers_ = false;    // ventana cerrada en este frame: volcar la tabla una sola vez
    std::unordered_map<std::uint64_t, TraceProducerInfo> trace_va_producers_;
};

} // namespace yotei::gpu
