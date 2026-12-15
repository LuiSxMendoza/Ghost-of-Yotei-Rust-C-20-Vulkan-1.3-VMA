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

    /// Recrea swapchain e image views preservando la superficie.
    bool recreate(const Win32Window& window);

    /// Destruye swapchain, sincronizacion, command pools y VkSurfaceKHR en orden seguro.
    void shutdown() noexcept;

    [[nodiscard]] bool is_initialized() const noexcept { return swapchain_ != VK_NULL_HANDLE; }
    [[nodiscard]] VkFormat color_format() const noexcept { return format_; }
    [[nodiscard]] VkPresentModeKHR present_mode() const noexcept { return present_mode_; }
    [[nodiscard]] VkExtent2D extent() const noexcept { return extent_; }
    [[nodiscard]] std::uint32_t image_count() const noexcept { return static_cast<std::uint32_t>(images_.size()); }
    [[nodiscard]] std::uint64_t frames_presented() const noexcept { return frame_counter_; }
    [[nodiscard]] const std::string& last_error() const noexcept { return last_error_; }

private:
    bool create_swapchain_resources(const Win32Window& window, VkSwapchainKHR old_swapchain);
    void destroy_swapchain_resources() noexcept;
    bool create_frame_sync_and_commands();
    void destroy_frame_sync_and_commands() noexcept;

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

    std::uint32_t current_frame_ = 0;
    std::uint64_t frame_counter_ = 0;
    bool needs_recreate_ = false;
    std::string last_error_;
};

} // namespace yotei::gpu
