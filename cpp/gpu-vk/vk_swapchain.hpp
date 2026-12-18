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

#include "gpu-vk/vk_context.hpp"
#include "gpu-vk/vk_lifted_pipeline.hpp"
#include "gpu-vk/win32_window.hpp"

#include <array>
#include <cstdint>
#include <string>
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
    [[nodiscard]] std::uint64_t guest_blits_presented() const noexcept { return guest_blit_counter_; }
    [[nodiscard]] std::uint64_t pm4_draws_executed() const noexcept { return pm4_draw_counter_; }
    [[nodiscard]] std::uint64_t pm4_dispatches_executed() const noexcept { return pm4_dispatch_counter_; }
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

    std::uint32_t current_frame_ = 0;
    std::uint64_t frame_counter_ = 0;
    std::uint64_t guest_blit_counter_ = 0;
    std::uint64_t pm4_draw_counter_ = 0;
    std::uint64_t pm4_dispatch_counter_ = 0;
    bool supports_transfer_dst_ = false;
    bool needs_recreate_ = false;
    std::string last_error_;
};

} // namespace yotei::gpu
