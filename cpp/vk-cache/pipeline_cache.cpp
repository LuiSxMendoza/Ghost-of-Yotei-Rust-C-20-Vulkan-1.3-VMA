#include "vk-cache/pipeline_cache.hpp"

#include <algorithm>
#include <cstring>
#include <fstream>
#include <iterator>

#ifdef _WIN32
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <windows.h>
#endif

namespace yotei::vk_cache {

namespace {
constexpr std::uint32_t kYvkcVersion = 1;
constexpr char kYvkcMagic[4] = {'Y', 'V', 'K', 'C'};
} // namespace

const char* compile_stage_name(CompileStage stage) noexcept {
    switch (stage) {
        case CompileStage::ColdPrecompile: return "ColdPrecompile";
        case CompileStage::LoadingScreen: return "LoadingScreen";
        case CompileStage::AsyncBackground: return "AsyncBackground";
        default: return "Unknown";
    }
}

PipelineCacheManager::~PipelineCacheManager() {
    shutdown();
}

bool PipelineCacheManager::initialize(
    VkPhysicalDevice physical_device,
    VkDevice device,
    const std::filesystem::path& cache_file,
    std::uint64_t lifter_abi_hash,
    std::uint32_t max_workers) {
    shutdown();
    last_error_.clear();
    physical_device_ = physical_device;
    device_ = device;
    cache_file_ = cache_file;
    lifter_abi_hash_ = lifter_abi_hash;
    loaded_from_disk_ = false;
    invalidated_by_abi_ = false;
    loaded_bytes_ = 0;
    saved_bytes_ = 0;
    loading_completed_.store(0, std::memory_order_release);
    loading_total_.store(0, std::memory_order_release);
    pending_async_jobs_.store(0, std::memory_order_release);
    completed_async_jobs_.store(0, std::memory_order_release);

    if (device_ == VK_NULL_HANDLE) {
        last_error_ = "VkDevice nulo al inicializar PipelineCacheManager";
        return false;
    }

    // Consulta identidad de GPU y UUID de cache del driver para la cabecera YVKC.
    if (physical_device_ != VK_NULL_HANDLE) {
        VkPhysicalDeviceProperties props{};
        vkGetPhysicalDeviceProperties(physical_device_, &props);
        vendor_id_ = props.vendorID;
        device_id_ = props.deviceID;
        std::memcpy(pipeline_uuid_, props.pipelineCacheUUID, VK_UUID_SIZE);
    } else {
        vendor_id_ = 0;
        device_id_ = 0;
        std::memset(pipeline_uuid_, 0, VK_UUID_SIZE);
    }

    // Crea la carpeta cache/ si no existe.
    std::error_code ec;
    const auto parent = cache_file_.parent_path();
    if (!parent.empty()) {
        std::filesystem::create_directories(parent, ec);
        if (ec) {
            last_error_ = "No se pudo crear la carpeta de cache: " + ec.message();
            return false;
        }
    }

    // Carga y valida cabecera YVKC antes de entregar el payload a Vulkan.
    std::vector<std::uint8_t> initial_data;
    std::ifstream in(cache_file_, std::ios::binary);
    if (in) {
        std::vector<std::uint8_t> file_bytes(
            (std::istreambuf_iterator<char>(in)), std::istreambuf_iterator<char>());
        in.close();
        loaded_bytes_ = file_bytes.size();

        if (file_bytes.size() >= sizeof(YvkcHeader)) {
            YvkcHeader hdr{};
            std::memcpy(&hdr, file_bytes.data(), sizeof(YvkcHeader));
            const bool magic_ok = std::memcmp(hdr.magic, kYvkcMagic, 4) == 0;
            const bool version_ok = hdr.version == kYvkcVersion;
            const bool abi_ok = hdr.lifter_abi_hash == lifter_abi_hash_;
            const bool gpu_ok = hdr.vendor_id == vendor_id_ &&
                                hdr.device_id == device_id_ &&
                                std::memcmp(hdr.uuid, pipeline_uuid_, VK_UUID_SIZE) == 0;
            const bool size_ok =
                hdr.payload_size <= file_bytes.size() - sizeof(YvkcHeader);

            if (magic_ok && version_ok && abi_ok && gpu_ok && size_ok) {
                if (hdr.payload_size > 0) {
                    initial_data.assign(
                        file_bytes.begin() + static_cast<std::ptrdiff_t>(sizeof(YvkcHeader)),
                        file_bytes.begin() + static_cast<std::ptrdiff_t>(sizeof(YvkcHeader) + hdr.payload_size));
                }
                loaded_from_disk_ = !initial_data.empty();
            } else if (magic_ok && version_ok && !abi_ok) {
                // Cambio de ABI del lifter: se descarta el payload anterior limpiamente.
                invalidated_by_abi_ = true;
            }
        } else if (!file_bytes.empty()) {
            // Archivo legado (< 36 bytes o sin cabecera YVKC): se ignora y se recrea.
            invalidated_by_abi_ = true;
        }
    }

    VkPipelineCacheCreateInfo ci{};
    ci.sType = VK_STRUCTURE_TYPE_PIPELINE_CACHE_CREATE_INFO;
    ci.initialDataSize = initial_data.size();
    ci.pInitialData = initial_data.empty() ? nullptr : initial_data.data();

    const VkResult r = vkCreatePipelineCache(device_, &ci, nullptr, &cache_);
    if (r != VK_SUCCESS) {
        last_error_ = "vkCreatePipelineCache fallo con codigo " + std::to_string(static_cast<int>(r));
        cache_ = VK_NULL_HANDLE;
        return false;
    }

    const std::uint32_t hw_threads = std::thread::hardware_concurrency();
    const std::uint32_t capped = std::clamp<std::uint32_t>(max_workers, 1, 4);
    const std::uint32_t workers = hw_threads == 0 ? capped : std::min(hw_threads, capped);
    start_workers(workers);
    return true;
}

void PipelineCacheManager::start_workers(std::uint32_t count) {
    stop_requested_ = false;
    workers_.reserve(count);
    for (std::uint32_t i = 0; i < count; ++i) {
        workers_.emplace_back([this]() { worker_loop(); });
    }
}

void PipelineCacheManager::stop_workers() noexcept {
    {
        std::lock_guard<std::mutex> lk(queue_mutex_);
        stop_requested_ = true;
    }
    queue_cv_.notify_all();
    for (auto& t : workers_) {
        if (t.joinable()) {
            t.join();
        }
    }
    workers_.clear();
    // Resuelve promesas pendientes como fallidas si quedo alguna en cola.
    std::deque<QueuedJob> leftover;
    {
        std::lock_guard<std::mutex> lk(queue_mutex_);
        leftover.swap(queue_);
    }
    for (auto& job : leftover) {
        if (job.promise) {
            job.promise->set_value(false);
        }
    }
}

void PipelineCacheManager::worker_loop() {
#ifdef _WIN32
    // Fase 30: prioridad por debajo de normal en compilacion de shaders para evitar
    // contencion de CPU con `ScreamWorker1/2` (WASAPI audio) durante picos post-wizard.
    SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
#endif
    for (;;) {
        QueuedJob job;
        {
            std::unique_lock<std::mutex> lk(queue_mutex_);
            queue_cv_.wait(lk, [this]() { return stop_requested_ || !queue_.empty(); });
            if (stop_requested_ && queue_.empty()) {
                return;
            }
            job = std::move(queue_.front());
            queue_.pop_front();
            ++active_workers_;
        }

        const bool ok = execute_job_with_temp_cache(job);

        if (job.stage == CompileStage::LoadingScreen) {
            loading_completed_.fetch_add(1, std::memory_order_acq_rel);
        } else if (job.stage == CompileStage::AsyncBackground) {
            completed_async_jobs_.fetch_add(1, std::memory_order_acq_rel);
            pending_async_jobs_.fetch_sub(1, std::memory_order_acq_rel);
        }
        if (job.promise) {
            job.promise->set_value(ok);
        }

        {
            std::lock_guard<std::mutex> lk(queue_mutex_);
            --active_workers_;
            if (active_workers_ == 0 && queue_.empty()) {
                idle_cv_.notify_all();
            }
        }
    }
}

bool PipelineCacheManager::execute_job_with_temp_cache(const QueuedJob& job) {
    if (device_ == VK_NULL_HANDLE || !job.task) {
        return false;
    }

    // Cada worker usa una VkPipelineCache temporal aislada y luego se fusiona via
    // vkMergePipelineCaches en la cache principal bajo exclusion mutua.
    VkPipelineCache worker_cache = VK_NULL_HANDLE;
    VkPipelineCacheCreateInfo ci{};
    ci.sType = VK_STRUCTURE_TYPE_PIPELINE_CACHE_CREATE_INFO;
    if (vkCreatePipelineCache(device_, &ci, nullptr, &worker_cache) != VK_SUCCESS) {
        return false;
    }

    std::string err;
    const bool ok = job.task(worker_cache, err);
    if (!ok || !err.empty()) {
        std::lock_guard<std::mutex> lk(cache_mutex_);
        if (last_error_.empty()) {
            last_error_ = err.empty() ? "Trabajo de compilacion fallo" : err;
        }
    }

    if (ok) {
        merge_cache(worker_cache);
    }
    vkDestroyPipelineCache(device_, worker_cache, nullptr);
    return ok;
}

bool PipelineCacheManager::merge_cache(VkPipelineCache src_cache) {
    if (device_ == VK_NULL_HANDLE || cache_ == VK_NULL_HANDLE ||
        src_cache == VK_NULL_HANDLE || src_cache == cache_) {
        return false;
    }
    std::lock_guard<std::mutex> lk(cache_mutex_);
    const VkResult r = vkMergePipelineCaches(device_, cache_, 1, &src_cache);
    if (r != VK_SUCCESS) {
        last_error_ = "vkMergePipelineCaches fallo con codigo " + std::to_string(static_cast<int>(r));
        return false;
    }
    return true;
}

bool PipelineCacheManager::run_cold_precompile(std::vector<CompileTask> tasks) {
    std::vector<std::future<bool>> futures;
    futures.reserve(tasks.size());
    for (auto& task : tasks) {
        auto promise = std::make_shared<std::promise<bool>>();
        futures.push_back(promise->get_future());
        QueuedJob job{};
        job.stage = CompileStage::ColdPrecompile;
        job.task = std::move(task);
        job.promise = std::move(promise);
        {
            std::lock_guard<std::mutex> lk(queue_mutex_);
            queue_.push_back(std::move(job));
        }
        queue_cv_.notify_one();
    }
    bool all_ok = true;
    for (auto& fut : futures) {
        if (!fut.get()) {
            all_ok = false;
        }
    }
    return all_ok;
}

void PipelineCacheManager::begin_loading_screen(std::uint32_t total_jobs) noexcept {
    loading_completed_.store(0, std::memory_order_release);
    loading_total_.store(total_jobs, std::memory_order_release);
}

std::future<bool> PipelineCacheManager::submit_loading_job(CompileTask task) {
    auto promise = std::make_shared<std::promise<bool>>();
    auto fut = promise->get_future();
    QueuedJob job{};
    job.stage = CompileStage::LoadingScreen;
    job.task = std::move(task);
    job.promise = std::move(promise);
    {
        std::lock_guard<std::mutex> lk(queue_mutex_);
        queue_.push_back(std::move(job));
    }
    queue_cv_.notify_one();
    return fut;
}

void PipelineCacheManager::submit_async_background(CompileTask task) {
    pending_async_jobs_.fetch_add(1, std::memory_order_acq_rel);
    QueuedJob job{};
    job.stage = CompileStage::AsyncBackground;
    job.task = std::move(task);
    {
        std::lock_guard<std::mutex> lk(queue_mutex_);
        queue_.push_back(std::move(job));
    }
    queue_cv_.notify_one();
}

void PipelineCacheManager::flush_async() {
    std::unique_lock<std::mutex> lk(queue_mutex_);
    idle_cv_.wait(lk, [this]() {
        return queue_.empty() && active_workers_ == 0;
    });
}

bool PipelineCacheManager::save() {
    // Espera a que cualquier trabajo asincrono pendiente se fusione antes de serializar.
    flush_async();

    if (cache_ == VK_NULL_HANDLE || device_ == VK_NULL_HANDLE) {
        last_error_ = "PipelineCacheManager sin VkPipelineCache inicializado";
        return false;
    }

    std::size_t size = 0;
    VkResult r = VK_SUCCESS;
    {
        std::lock_guard<std::mutex> lk(cache_mutex_);
        r = vkGetPipelineCacheData(device_, cache_, &size, nullptr);
    }
    if (r != VK_SUCCESS) {
        last_error_ = "vkGetPipelineCacheData (tamano) fallo con codigo " + std::to_string(static_cast<int>(r));
        return false;
    }

    std::vector<std::uint8_t> payload;
    if (size > 0) {
        payload.resize(size);
        {
            std::lock_guard<std::mutex> lk(cache_mutex_);
            r = vkGetPipelineCacheData(device_, cache_, &size, payload.data());
        }
        if (r != VK_SUCCESS) {
            last_error_ = "vkGetPipelineCacheData fallo con codigo " + std::to_string(static_cast<int>(r));
            return false;
        }
        payload.resize(size);
    }

    YvkcHeader hdr{};
    std::memcpy(hdr.magic, kYvkcMagic, 4);
    hdr.version = kYvkcVersion;
    hdr.lifter_abi_hash = lifter_abi_hash_;
    hdr.vendor_id = vendor_id_;
    hdr.device_id = device_id_;
    std::memcpy(hdr.uuid, pipeline_uuid_, VK_UUID_SIZE);
    hdr.payload_size = static_cast<std::uint64_t>(payload.size());

    std::error_code ec;
    const auto parent = cache_file_.parent_path();
    if (!parent.empty()) {
        std::filesystem::create_directories(parent, ec);
    }

    std::ofstream out(cache_file_, std::ios::binary | std::ios::trunc);
    if (!out) {
        last_error_ = "No se pudo abrir para escritura: " + cache_file_.string();
        return false;
    }
    out.write(reinterpret_cast<const char*>(&hdr), sizeof(YvkcHeader));
    if (!payload.empty()) {
        out.write(reinterpret_cast<const char*>(payload.data()), static_cast<std::streamsize>(payload.size()));
    }
    out.flush();
    if (!out) {
        last_error_ = "Error escribiendo: " + cache_file_.string();
        return false;
    }
    saved_bytes_ = sizeof(YvkcHeader) + payload.size();
    return true;
}

void PipelineCacheManager::shutdown() noexcept {
    stop_workers();
    if (cache_ != VK_NULL_HANDLE && device_ != VK_NULL_HANDLE) {
        vkDestroyPipelineCache(device_, cache_, nullptr);
    }
    cache_ = VK_NULL_HANDLE;
    device_ = VK_NULL_HANDLE;
    physical_device_ = VK_NULL_HANDLE;
}

} // namespace yotei::vk_cache
