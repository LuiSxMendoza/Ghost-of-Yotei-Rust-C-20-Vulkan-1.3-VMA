// Gestion de VkPipelineCache en disco (cache/pipelines.vkcache) con cabecera
// versionada por ABI ("YVKC") y arquitectura de compilacion en tres etapas:
//
// - ColdPrecompile: precompilacion en frio antes de crear la ventana.
// - LoadingScreen: compilacion controlada con progreso atomico completed/total.
// - AsyncBackground: cola asincrona no bloqueante en pool acotado de workers
//   con merge seguro mediante vkMergePipelineCaches.

#pragma once

// Usamos volk en lugar de <vulkan/vulkan.h> para respetar VK_NO_PROTOTYPES.
#include <volk.h>

#include <atomic>
#include <condition_variable>
#include <cstdint>
#include <deque>
#include <filesystem>
#include <functional>
#include <future>
#include <mutex>
#include <string>
#include <thread>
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

/// Cabecera binaria de `pipelines.vkcache` para invalidar ante cambios de GPU,
/// driver o ABI del shader lifter RDNA2 -> SPIR-V 1.6.
#pragma pack(push, 1)
struct YvkcHeader {
    char magic[4];                 // "YVKC"
    std::uint32_t version;         // 1
    std::uint64_t lifter_abi_hash; // Hash ABI del traductor RDNA2 -> SPIR-V
    std::uint32_t vendor_id;       // VkPhysicalDeviceProperties::vendorID
    std::uint32_t device_id;       // VkPhysicalDeviceProperties::deviceID
    std::uint8_t uuid[VK_UUID_SIZE]; // VkPhysicalDeviceProperties::pipelineCacheUUID
    std::uint64_t payload_size;    // Tamano en bytes del blob VkPipelineCache
};
#pragma pack(pop)
static_assert(sizeof(YvkcHeader) == 48, "YvkcHeader debe medir exactamente 48 bytes");

class PipelineCacheManager {
public:
    using CompileTask = std::function<bool(VkPipelineCache worker_cache, std::string& out_error)>;

    PipelineCacheManager() = default;
    ~PipelineCacheManager();

    PipelineCacheManager(const PipelineCacheManager&) = delete;
    PipelineCacheManager& operator=(const PipelineCacheManager&) = delete;

    /// Inicializa VkPipelineCache validando la cabecera YVKC contra GPU y `lifter_abi_hash`,
    /// y arranca el pool acotado de hilos worker (hasta 4 hilos).
    bool initialize(
        VkPhysicalDevice physical_device,
        VkDevice device,
        const std::filesystem::path& cache_file,
        std::uint64_t lifter_abi_hash,
        std::uint32_t max_workers = 4);

    /// Ejecuta trabajos en frio (etapa ColdPrecompile) sobre el pool y espera su fin,
    /// fusionando sus caches temporales en la cache principal con vkMergePipelineCaches.
    bool run_cold_precompile(std::vector<CompileTask> tasks);

    /// Reinicia el contador atomico de progreso para la etapa LoadingScreen.
    void begin_loading_screen(std::uint32_t total_jobs) noexcept;

    /// Encola un trabajo de etapa LoadingScreen en el pool; actualiza loading_completed al concluir.
    [[nodiscard]] std::future<bool> submit_loading_job(CompileTask task);

    /// Encola un trabajo no bloqueante de etapa AsyncBackground en el pool de workers.
    void submit_async_background(CompileTask task);

    /// Espera a que terminen todos los trabajos pendientes del pool (incluido AsyncBackground).
    void flush_async();

    /// Fusiona de forma segura una cache temporal de worker en la cache principal.
    bool merge_cache(VkPipelineCache src_cache);

    /// Espera trabajos pendientes y guarda `pipelines.vkcache` con cabecera YVKC (> 36 bytes).
    bool save();

    /// Detiene el pool de workers y destruye VkPipelineCache.
    void shutdown() noexcept;

    [[nodiscard]] bool is_initialized() const noexcept { return cache_ != VK_NULL_HANDLE; }
    [[nodiscard]] VkPipelineCache handle() const noexcept { return cache_; }
    [[nodiscard]] const std::filesystem::path& cache_file() const noexcept { return cache_file_; }
    [[nodiscard]] bool loaded_from_disk() const noexcept { return loaded_from_disk_; }
    [[nodiscard]] bool invalidated_by_abi() const noexcept { return invalidated_by_abi_; }
    [[nodiscard]] std::size_t loaded_bytes() const noexcept { return loaded_bytes_; }
    [[nodiscard]] std::size_t saved_bytes() const noexcept { return saved_bytes_; }
    [[nodiscard]] std::uint32_t worker_count() const noexcept { return static_cast<std::uint32_t>(workers_.size()); }

    [[nodiscard]] std::uint32_t loading_completed() const noexcept {
        return loading_completed_.load(std::memory_order_acquire);
    }
    [[nodiscard]] std::uint32_t loading_total() const noexcept {
        return loading_total_.load(std::memory_order_acquire);
    }
    [[nodiscard]] std::uint32_t pending_async_jobs() const noexcept {
        return pending_async_jobs_.load(std::memory_order_acquire);
    }
    [[nodiscard]] std::uint32_t completed_async_jobs() const noexcept {
        return completed_async_jobs_.load(std::memory_order_acquire);
    }
    [[nodiscard]] const std::string& last_error() const noexcept { return last_error_; }

private:
    struct QueuedJob {
        CompileStage stage = CompileStage::AsyncBackground;
        CompileTask task;
        std::shared_ptr<std::promise<bool>> promise;
    };

    void start_workers(std::uint32_t count);
    void stop_workers() noexcept;
    void worker_loop();
    bool execute_job_with_temp_cache(const QueuedJob& job);

    VkPhysicalDevice physical_device_ = VK_NULL_HANDLE;
    VkDevice device_ = VK_NULL_HANDLE;
    VkPipelineCache cache_ = VK_NULL_HANDLE;
    std::filesystem::path cache_file_;

    std::uint64_t lifter_abi_hash_ = 0;
    std::uint32_t vendor_id_ = 0;
    std::uint32_t device_id_ = 0;
    std::uint8_t pipeline_uuid_[VK_UUID_SIZE]{};

    bool loaded_from_disk_ = false;
    bool invalidated_by_abi_ = false;
    std::size_t loaded_bytes_ = 0;
    std::size_t saved_bytes_ = 0;
    std::string last_error_;

    // Sincronizacion de VkPipelineCache principal y cola del pool de workers.
    mutable std::mutex cache_mutex_;
    std::mutex queue_mutex_;
    std::condition_variable queue_cv_;
    std::condition_variable idle_cv_;
    std::deque<QueuedJob> queue_;
    std::vector<std::thread> workers_;
    std::uint32_t active_workers_ = 0;
    bool stop_requested_ = false;

    std::atomic<std::uint32_t> loading_completed_{0};
    std::atomic<std::uint32_t> loading_total_{0};
    std::atomic<std::uint32_t> pending_async_jobs_{0};
    std::atomic<std::uint32_t> completed_async_jobs_{0};
};

} // namespace yotei::vk_cache
