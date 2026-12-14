#include "vk-cache/pipeline_cache.hpp"

#include <fstream>
#include <iterator>

namespace yotei::vk_cache {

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

bool PipelineCacheManager::initialize(VkDevice device, const std::filesystem::path& cache_file) {
    shutdown();
    last_error_.clear();
    device_ = device;
    cache_file_ = cache_file;
    loaded_from_disk_ = false;
    loaded_bytes_ = 0;
    saved_bytes_ = 0;

    if (device_ == VK_NULL_HANDLE) {
        last_error_ = "VkDevice nulo al inicializar PipelineCacheManager";
        return false;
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

    // Carga datos previos si el archivo existe.
    std::vector<std::uint8_t> initial_data;
    std::ifstream in(cache_file_, std::ios::binary);
    if (in) {
        initial_data.assign(std::istreambuf_iterator<char>(in), std::istreambuf_iterator<char>());
        in.close();
        loaded_bytes_ = initial_data.size();
        loaded_from_disk_ = !initial_data.empty();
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
    return true;
}

bool PipelineCacheManager::save() const {
    if (cache_ == VK_NULL_HANDLE || device_ == VK_NULL_HANDLE) {
        last_error_ = "PipelineCacheManager sin VkPipelineCache inicializado";
        return false;
    }

    std::size_t size = 0;
    VkResult r = vkGetPipelineCacheData(device_, cache_, &size, nullptr);
    if (r != VK_SUCCESS) {
        last_error_ = "vkGetPipelineCacheData (tamano) fallo con codigo " + std::to_string(static_cast<int>(r));
        return false;
    }
    if (size == 0) {
        // Cache vacio: escribe igualmente un archivo valido de 0 bytes.
        std::ofstream out(cache_file_, std::ios::binary | std::ios::trunc);
        if (!out) {
            last_error_ = "No se pudo abrir para escritura: " + cache_file_.string();
            return false;
        }
        saved_bytes_ = 0;
        return true;
    }

    std::vector<std::uint8_t> data(size);
    r = vkGetPipelineCacheData(device_, cache_, &size, data.data());
    if (r != VK_SUCCESS) {
        last_error_ = "vkGetPipelineCacheData fallo con codigo " + std::to_string(static_cast<int>(r));
        return false;
    }
    data.resize(size);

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
    out.write(reinterpret_cast<const char*>(data.data()), static_cast<std::streamsize>(data.size()));
    out.flush();
    if (!out) {
        last_error_ = "Error escribiendo: " + cache_file_.string();
        return false;
    }
    saved_bytes_ = data.size();
    return true;
}

void PipelineCacheManager::shutdown() noexcept {
    if (cache_ != VK_NULL_HANDLE && device_ != VK_NULL_HANDLE) {
        vkDestroyPipelineCache(device_, cache_, nullptr);
    }
    cache_ = VK_NULL_HANDLE;
    device_ = VK_NULL_HANDLE;
}

} // namespace yotei::vk_cache
