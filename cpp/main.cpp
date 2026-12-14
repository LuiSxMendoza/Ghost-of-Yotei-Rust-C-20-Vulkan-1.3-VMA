// yotei_vk: smoke test de bootstrap del runtime hibrido Rust/C++20 + Vulkan 1.3 + VMA.
//
// Flujo:
//   1. Resuelve la ruta del juego: argv[1] > local_config.toml > ".".
//   2. Inicializa VkContext (validacion activa en Debug) y VMA.
//   3. Crea PipelineCacheManager sobre cache/pipelines.vkcache.
//   4. Crea YoteiRuntime (Rust FFI), ejecuta yotei_runtime_probe_data.
//   5. Smoke test FFI: yotei_lift_shader con s_endpgm -> valida magic/version,
//      libera el blob con yotei_free_spirv_blob.
//   6. yotei_runtime_step, guarda la cache de pipelines y cierra limpiamente.

#include "gpu-vk/vk_context.hpp"
#include "vk-cache/pipeline_cache.hpp"
#include "yotei_core.h"

#include <cstdint>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <iostream>
#include <optional>
#include <string>
#include <vector>

namespace {

std::optional<std::string> read_game_data_dir_from_local_config(const std::filesystem::path& config_path) {
    std::ifstream in(config_path);
    if (!in) return std::nullopt;

    std::string line;
    while (std::getline(in, line)) {
        // Ignora comentarios y espacios.
        const auto first = line.find_first_not_of(" \t\r\n");
        if (first == std::string::npos || line[first] == '#') continue;

        const auto eq = line.find('=');
        if (eq == std::string::npos) continue;

        std::string key = line.substr(0, eq);
        while (!key.empty() && (key.back() == ' ' || key.back() == '\t')) key.pop_back();
        if (key != "game_data_dir") continue;

        std::string value = line.substr(eq + 1);
        const auto vfirst = value.find_first_not_of(" \t\r\n");
        if (vfirst == std::string::npos) continue;
        value.erase(0, vfirst);
        while (!value.empty() && (value.back() == ' ' || value.back() == '\t' || value.back() == '\r' || value.back() == '\n')) {
            value.pop_back();
        }
        // Quita comentario inline no entrecomillado.
        const auto hash = value.find('#');
        if (hash != std::string::npos) {
            value = value.substr(0, hash);
            while (!value.empty() && (value.back() == ' ' || value.back() == '\t')) value.pop_back();
        }
        if (value.size() >= 2 && ((value.front() == '"' && value.back() == '"') || (value.front() == '\'' && value.back() == '\''))) {
            value = value.substr(1, value.size() - 2);
        }
        if (!value.empty()) return value;
    }
    return std::nullopt;
}

} // namespace

int main(int argc, char** argv) {
    std::string game_root;
    if (argc > 1 && argv[1] != nullptr && argv[1][0] != '\0') {
        game_root = argv[1];
    } else if (const auto from_cfg = read_game_data_dir_from_local_config("local_config.toml")) {
        game_root = *from_cfg;
    } else {
        game_root = ".";
    }

    std::cout << "=== yotei_vk bootstrap smoke test ===\n";
    std::cout << "Game root: " << game_root << "\n";

#ifdef NDEBUG
    constexpr bool kEnableValidation = false;
#else
    constexpr bool kEnableValidation = true;
#endif

    // 1) Vulkan 1.3 + VMA.
    yotei::gpu::VkContext vk;
    yotei::gpu::VkContextConfig vk_cfg{};
    vk_cfg.enable_validation = kEnableValidation;
    vk_cfg.application_name = "yotei_vk";
    vk_cfg.application_version = 1;

    if (!vk.initialize(vk_cfg)) {
        std::cerr << "[ERROR] VkContext::initialize: " << vk.last_error() << "\n";
        return 1;
    }

    std::cout << "GPU: " << vk.gpu_name()
              << (vk.is_discrete_gpu() ? " (discrete)" : " (non-discrete)") << "\n";
    std::cout << "Vulkan API: " << vk.api_version_major() << "." << vk.api_version_minor() << "\n";
    std::cout << "Validation: " << (vk.validation_enabled() ? "ON (VK_LAYER_KHRONOS_validation)" : "OFF") << "\n";
    std::cout << "VRAM total: " << vk.vram_total_mb() << " MiB\n";
    std::cout << "VRAM budget: " << vk.vram_budget_mb() << " MiB"
              << (vk.memory_budget_enabled() ? " (VK_EXT_memory_budget)" : " (85% fallback)") << "\n";
    std::cout << "VRAM usage: " << vk.vram_usage_mb() << " MiB\n";
    std::cout << "VK_EXT_descriptor_buffer: " << (vk.descriptor_buffer_enabled() ? "supported+enabled" : "not supported") << "\n";
    std::cout << "VK_EXT_memory_budget: " << (vk.memory_budget_enabled() ? "supported+enabled" : "not supported") << "\n";
    std::cout << "Vulkan 1.3 core: dynamicRendering=" << (vk.dynamic_rendering_enabled() ? "yes" : "no")
              << " synchronization2=" << (vk.synchronization2_enabled() ? "yes" : "no")
              << " bufferDeviceAddress=" << (vk.buffer_device_address_enabled() ? "yes" : "no")
              << " descriptorIndexing=" << (vk.descriptor_indexing_enabled() ? "yes" : "no")
              << " timelineSemaphore=" << (vk.timeline_semaphore_enabled() ? "yes" : "no") << "\n";
    const auto& qf = vk.queue_families();
    std::cout << "Queue families: graphics=" << qf.graphics
              << " async_compute=" << qf.async_compute
              << (qf.has_dedicated_compute ? " (dedicated)" : " (fallback: graphics)")
              << " transfer=" << qf.transfer
              << (qf.has_dedicated_transfer ? " (dedicated DMA)" : " (fallback: graphics)")
              << "\n";
    std::cout << "VMA: initialized (BUFFER_DEVICE_ADDRESS"
              << (vk.memory_budget_enabled() ? " + EXT_MEMORY_BUDGET" : "") << ")\n";

    // 2) Pipeline cache en disco.
    yotei::vk_cache::PipelineCacheManager pipeline_cache;
    if (!pipeline_cache.initialize(vk.device(), std::filesystem::path("cache") / "pipelines.vkcache")) {
        std::cerr << "[ERROR] PipelineCacheManager::initialize: " << pipeline_cache.last_error() << "\n";
        vk.shutdown();
        return 1;
    }
    std::cout << "Pipeline cache: cache/pipelines.vkcache"
              << (pipeline_cache.loaded_from_disk() ? " (loaded " + std::to_string(pipeline_cache.loaded_bytes()) + " bytes)" : " (new)")
              << "\n";
    std::cout << "Compile stages: "
              << yotei::vk_cache::compile_stage_name(yotei::vk_cache::CompileStage::ColdPrecompile) << ", "
              << yotei::vk_cache::compile_stage_name(yotei::vk_cache::CompileStage::LoadingScreen) << ", "
              << yotei::vk_cache::compile_stage_name(yotei::vk_cache::CompileStage::AsyncBackground) << "\n";

    // 3) Runtime Rust FFI.
    YoteiConfig cfg{};
    cfg.game_root_utf8 = game_root.c_str();
    cfg.vram_budget_mb = vk.vram_budget_mb();
    cfg.enable_async_shader_compile = true;

    YoteiRuntime* runtime = yotei_runtime_create(&cfg);
    if (runtime == nullptr) {
        std::cerr << "[ERROR] yotei_runtime_create devolvio NULL\n";
        pipeline_cache.shutdown();
        vk.shutdown();
        return 1;
    }

    YoteiProbeResult probe{};
    const YoteiStatus probe_status = yotei_runtime_probe_data(runtime, &probe);
    std::cout << "Probe status: " << static_cast<int>(probe_status) << " (0=Ok, 1=InvalidArg, 2=NotFound)\n";
    std::cout << "Data root exists: " << (probe.root_exists ? "yes" : "no") << "\n";
    std::cout << "eboot.bin found: " << (probe.eboot_found ? "yes" : "no");
    if (probe.eboot_found) {
        std::cout << " (" << probe.eboot_size_bytes << " bytes)";
    }
    std::cout << "\n";
    std::cout << "PRX/SPRX modules found: " << probe.prx_count << "\n";

    // Fase 1: resumen real de eboot.bin (SELF + ELF64 + dinamico SCE)
    // devuelto por Rust via FFI gruesa. Conserva intacta la salida anterior.
    {
        YoteiImageSummary img{};
        const YoteiStatus inspect_status = yotei_runtime_inspect_eboot(runtime, &img);
        if (inspect_status == YoteiStatus::Ok) {
            std::cout << "--- Fase 1: eboot.bin image summary (FFI) ---\n";
            std::cout << "  is_self: " << (img.is_self ? "yes" : "no")
                      << " self_entries: " << img.self_entry_count << "\n";
            std::cout << "  PT_LOAD segments: " << img.pt_load_count
                      << " virtual_span: " << img.total_virtual_span_bytes << " bytes\n";
            std::cout << "  e_entry: 0x" << std::hex << img.entry_point << std::dec
                      << " PT_TLS memsz: " << img.tls_memsz << " bytes\n";
            std::cout << "  PT_DYNAMIC entries: " << img.dynamic_entry_count
                      << " needed_modules: " << img.needed_module_count
                      << " import_libs: " << img.import_lib_count << "\n";
            std::cout << "  undefined_symbols (imports): " << img.undefined_symbol_count
                      << " RELA: " << img.rela_count
                      << " JMPREL: " << img.jmprel_count << "\n";
            std::cout << "  PT_SCE_PROC_PARAM: entry_count=" << img.proc_param_entry_count
                      << " sdk_version=0x" << std::hex << img.sdk_version << std::dec << "\n";
        } else {
            std::cout << "--- Fase 1: eboot.bin image summary: no disponible (status "
                      << static_cast<int>(inspect_status) << ") ---\n";
        }
    }

    if (probe_status != YoteiStatus::Ok || !probe.root_exists) {
        std::cerr << "[ERROR] yotei_runtime_probe_data no pudo leer la carpeta de datos del juego\n";
        yotei_runtime_destroy(runtime);
        pipeline_cache.shutdown();
        vk.shutdown();
        return 1;
    }

    // 4) Smoke test FFI: s_endpgm (0x00, 0x00, 0x81, 0xBF) -> SPIR-V 1.6.
    constexpr std::uint8_t kSEndpgm[4] = {0x00, 0x00, 0x81, 0xBF};
    YoteiSpirvBlob blob{};
    const YoteiStatus lift_status = yotei_lift_shader(kSEndpgm, sizeof(kSEndpgm), &blob);
    if (lift_status != YoteiStatus::Ok) {
        std::cerr << "[ERROR] yotei_lift_shader devolvio estado " << static_cast<int>(lift_status) << "\n";
        yotei_runtime_destroy(runtime);
        pipeline_cache.shutdown();
        vk.shutdown();
        return 1;
    }
    if (blob.words == nullptr || blob.word_count < 2) {
        std::cerr << "[ERROR] yotei_lift_shader devolvio un blob invalido\n";
        yotei_free_spirv_blob(&blob);
        yotei_runtime_destroy(runtime);
        pipeline_cache.shutdown();
        vk.shutdown();
        return 1;
    }
    const std::uint32_t magic = blob.words[0];
    const std::uint32_t version = blob.words[1];
    std::cout << "SPIR-V lift: status=Ok words=" << blob.word_count
              << " magic=0x" << std::hex << magic << std::dec
              << " version=0x" << std::hex << version << std::dec << "\n";
    const bool magic_ok = (magic == 0x0723'0203u);
    const bool version_ok = (version == 0x0001'0600u);
    yotei_free_spirv_blob(&blob);
    if (!magic_ok || !version_ok) {
        std::cerr << "[ERROR] SPIR-V invalido: magic=0x" << std::hex << magic
                  << " version=0x" << version << std::dec << "\n";
        yotei_runtime_destroy(runtime);
        pipeline_cache.shutdown();
        vk.shutdown();
        return 1;
    }

    // 5) Step del runtime.
    const YoteiStatus step_status = yotei_runtime_step(runtime);
    std::cout << "Runtime step: " << (step_status == YoteiStatus::Ok ? "Ok" : "Failed") << "\n";
    if (step_status != YoteiStatus::Ok) {
        yotei_runtime_destroy(runtime);
        pipeline_cache.shutdown();
        vk.shutdown();
        return 1;
    }

    // 6) Guarda la cache de pipelines y cierra en orden.
    const bool cache_saved = pipeline_cache.save();
    std::cout << "Pipeline cache saved: " << (cache_saved ? "yes" : "no")
              << " (" << pipeline_cache.saved_bytes() << " bytes)\n";
    if (!cache_saved) {
        std::cerr << "[ERROR] PipelineCacheManager::save: " << pipeline_cache.last_error() << "\n";
        yotei_runtime_destroy(runtime);
        pipeline_cache.shutdown();
        vk.shutdown();
        return 1;
    }

    yotei_runtime_destroy(runtime);
    pipeline_cache.shutdown();
    vk.shutdown();

    std::cout << "Shutdown: clean (VMA -> VkDevice -> debug messenger -> VkInstance)\n";
    std::cout << "SMOKE TEST OK\n";
    return 0;
}
