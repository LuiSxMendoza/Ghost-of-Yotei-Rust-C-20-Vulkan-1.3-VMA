// Backend Vulkan 1.3 + VMA + volk para yotei-vk.
//
// Responsabilidades:
// - Inicializar volk (volkInitialize / volkLoadInstance / volkLoadDevice) sin
//   enlazar estaticamente vulkan-1.lib (VK_NO_PROTOTYPES).
// - Crear VkInstance 1.3 (validacion + debug utils solo si enable_validation
//   y la capa existe en el sistema) con extensiones WSI Win32.
// - Seleccionar la mejor GPU (prioriza discreta) exigiendo Vulkan 1.3:
//   dynamicRendering, synchronization2, bufferDeviceAddress,
//   descriptorIndexing y timelineSemaphore.
// - Habilitar dinamicamente VK_KHR_swapchain, VK_EXT_descriptor_buffer y
//   VK_EXT_memory_budget si la GPU los soporta.
// - Familias de cola dedicadas: Graphics, Async Compute (sin graphics, con
//   fallback a graphics) y Transfer DMA (con fallback a graphics).
// - Consultar VRAM total y presupuesto real (VK_EXT_memory_budget o 85%).
// - Inicializar VmaAllocator con VmaVulkanFunctions dinamicos (volk),
//   BUFFER_DEVICE_ADDRESS y EXT_MEMORY_BUDGET.
// - shutdown() destruye en orden estricto: VMA, VkDevice, debug messenger,
//   VkInstance.

#pragma once

#include <volk.h>
#include <vk_mem_alloc.h>

#include <cstdint>
#include <optional>
#include <string>
#include <vector>

namespace yotei::gpu {

struct QueueFamilies {
    std::uint32_t graphics = 0;
    std::uint32_t async_compute = 0;
    std::uint32_t transfer = 0;
    bool has_dedicated_compute = false; // cola compute sin graphics
    bool has_dedicated_transfer = false; // cola transfer sin graphics ni compute
    bool graphics_and_compute_shared = false;
    std::uint32_t graphics_family_count = 0;
    std::uint32_t compute_family_count = 0;
    std::uint32_t transfer_family_count = 0;
};

struct VkContextConfig {
    bool enable_validation = true;
    bool enable_surface = true;
    const char* application_name = "yotei_vk";
    std::uint32_t application_version = 1;
};

class VkContext {
public:
    VkContext() = default;
    ~VkContext();

    VkContext(const VkContext&) = delete;
    VkContext& operator=(const VkContext&) = delete;
    VkContext(VkContext&&) = delete;
    VkContext& operator=(VkContext&&) = delete;

    /// Inicializa volk, instancia, GPU, device, colas, VMA y presupuesto de VRAM.
    /// Devuelve true si todo el subsistema Vulkan 1.3 + VMA quedo operativo.
    bool initialize(const VkContextConfig& config);

    /// Destruye en orden estricto: VMA -> VkDevice -> debug messenger -> VkInstance.
    void shutdown() noexcept;

    /// Espera a que el dispositivo termine todo el trabajo pendiente.
    void wait_idle() const noexcept;

    /// Busca una familia de cola con soporte de presentacion para `surface`
    /// (prioriza la cola Graphics si ya soporta presentacion).
    [[nodiscard]] std::optional<std::uint32_t> find_present_queue_family(VkSurfaceKHR surface) const noexcept;

    [[nodiscard]] bool is_initialized() const noexcept { return device_ != VK_NULL_HANDLE && vma_allocator_ != nullptr; }

    // --- Handles ---
    [[nodiscard]] VkInstance instance() const noexcept { return instance_; }
    [[nodiscard]] VkPhysicalDevice physical_device() const noexcept { return physical_device_; }
    [[nodiscard]] VkDevice device() const noexcept { return device_; }
    [[nodiscard]] VmaAllocator allocator_handle() const noexcept { return vma_allocator_; }
    [[nodiscard]] VkQueue graphics_queue() const noexcept { return graphics_queue_; }
    [[nodiscard]] VkQueue compute_queue() const noexcept { return compute_queue_; }
    [[nodiscard]] VkQueue transfer_queue() const noexcept { return transfer_queue_; }
    [[nodiscard]] std::uint32_t graphics_queue_family() const noexcept { return families_.graphics; }
    [[nodiscard]] const QueueFamilies& queue_families() const noexcept { return families_; }

    // --- Capacidades detectadas ---
    [[nodiscard]] const std::string& gpu_name() const noexcept { return gpu_name_; }
    [[nodiscard]] bool is_discrete_gpu() const noexcept { return discrete_gpu_; }
    [[nodiscard]] std::uint32_t api_version_major() const noexcept { return api_major_; }
    [[nodiscard]] std::uint32_t api_version_minor() const noexcept { return api_minor_; }
    [[nodiscard]] VkDeviceSize non_coherent_atom_size() const noexcept { return non_coherent_atom_size_; }
    [[nodiscard]] bool validation_enabled() const noexcept { return validation_enabled_; }
    [[nodiscard]] std::uint32_t validation_message_count() const noexcept { return validation_message_count_; }
    [[nodiscard]] bool surface_enabled() const noexcept { return surface_enabled_; }
    [[nodiscard]] bool swapchain_enabled() const noexcept { return swapchain_enabled_; }
    [[nodiscard]] bool descriptor_buffer_enabled() const noexcept { return descriptor_buffer_enabled_; }
    [[nodiscard]] bool memory_budget_enabled() const noexcept { return memory_budget_enabled_; }
    [[nodiscard]] bool dynamic_rendering_enabled() const noexcept { return dynamic_rendering_enabled_; }
    [[nodiscard]] bool synchronization2_enabled() const noexcept { return synchronization2_enabled_; }
    [[nodiscard]] bool buffer_device_address_enabled() const noexcept { return buffer_device_address_enabled_; }
    [[nodiscard]] bool timeline_semaphore_enabled() const noexcept { return timeline_semaphore_enabled_; }
    [[nodiscard]] bool descriptor_indexing_enabled() const noexcept { return descriptor_indexing_enabled_; }
    [[nodiscard]] bool texture_compression_bc_enabled() const noexcept { return texture_compression_bc_enabled_; }
    [[nodiscard]] bool multi_draw_indirect_enabled() const noexcept { return multi_draw_indirect_enabled_; }
    [[nodiscard]] bool draw_indirect_count_enabled() const noexcept { return draw_indirect_count_enabled_; }

    // --- Memoria ---
    [[nodiscard]] std::uint64_t vram_total_mb() const noexcept { return vram_total_mb_; }
    [[nodiscard]] std::uint64_t vram_budget_mb() const noexcept { return vram_budget_mb_; }
    [[nodiscard]] std::uint64_t vram_usage_mb() const noexcept { return vram_usage_mb_; }

    /// Ultimo error legible (vacio si no hubo).
    [[nodiscard]] const std::string& last_error() const noexcept { return last_error_; }

private:
    bool create_instance(const VkContextConfig& config);
    bool pick_physical_device();
    bool create_device_and_queues();
    bool create_allocator();
    bool query_memory_budget();
    void setup_debug_messenger();
    void destroy_debug_messenger() noexcept;

    static VKAPI_ATTR VkBool32 VKAPI_CALL debug_callback(
        VkDebugUtilsMessageSeverityFlagBitsEXT severity,
        VkDebugUtilsMessageTypeFlagsEXT type,
        const VkDebugUtilsMessengerCallbackDataEXT* data,
        void* user_data);

    VkInstance instance_ = VK_NULL_HANDLE;
    VkDebugUtilsMessengerEXT debug_messenger_ = VK_NULL_HANDLE;
    VkPhysicalDevice physical_device_ = VK_NULL_HANDLE;
    VkDevice device_ = VK_NULL_HANDLE;
    VmaAllocator vma_allocator_ = nullptr;

    VkQueue graphics_queue_ = VK_NULL_HANDLE;
    VkQueue compute_queue_ = VK_NULL_HANDLE;
    VkQueue transfer_queue_ = VK_NULL_HANDLE;
    QueueFamilies families_{};

    PFN_vkSetDebugUtilsObjectNameEXT set_debug_name_ = nullptr;
    PFN_vkGetPhysicalDeviceMemoryProperties2 get_memory_properties2_ = nullptr;

    std::string gpu_name_;
    std::string last_error_;
    bool discrete_gpu_ = false;
    std::uint32_t api_major_ = 1;
    std::uint32_t api_minor_ = 0;
    VkDeviceSize non_coherent_atom_size_ = 1;

    bool validation_enabled_ = false;
    bool surface_enabled_ = false;
    bool swapchain_enabled_ = false;
    bool descriptor_buffer_enabled_ = false;
    bool memory_budget_enabled_ = false;
    bool dynamic_rendering_enabled_ = false;
    bool synchronization2_enabled_ = false;
    bool buffer_device_address_enabled_ = false;
    bool timeline_semaphore_enabled_ = false;
    bool descriptor_indexing_enabled_ = false;
    bool texture_compression_bc_enabled_ = false;
    bool multi_draw_indirect_enabled_ = false;
    bool draw_indirect_count_enabled_ = false;

    std::uint64_t vram_total_mb_ = 0;
    std::uint64_t vram_budget_mb_ = 0;
    std::uint64_t vram_usage_mb_ = 0;

    std::uint32_t validation_message_count_ = 0;
};

} // namespace yotei::gpu
