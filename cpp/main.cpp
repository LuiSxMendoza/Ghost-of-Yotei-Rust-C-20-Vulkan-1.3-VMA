// yotei_vk: smoke test y bootstrap grafico/virtual del runtime hibrido
// Rust/C++20 + Vulkan 1.3 + VMA + volk.
//
// Flujo de Fase 2:
//   1. Parsea argumentos CLI: ruta del juego (opcional > local_config.toml > ".")
//      y bandera opcional `--window` (mantiene la ventana abierta hasta cierre).
//   2. Inicializa VkContext (volk + Vulkan 1.3 Dynamic Rendering + synchronization2
//      + validacion activa en Debug) y VMA.
//   3. Crea la ventana nativa Win32 (1280x720) y el swapchain Vulkan 1.3.
//   4. Inicializa PipelineCacheManager sobre cache/pipelines.vkcache.
//   5. Crea YoteiRuntime (Rust FFI), inspecciona y mapea virtualmente eboot.bin
//      (VirtualAlloc + copia SELF/BSS + parcheo RELA/JMPREL + VirtualProtect),
//      sin ejecutar e_entry.
//   6. Presenta 3 frames (o bucle continuo con --window), guarda cache y cierra
//      en orden inverso estricto.

#include "abi-sys/phase4_probes.hpp"
#include "audio/wasapi_audio_out.hpp"
#include "gpu-vk/vk_context.hpp"
#include "gpu-vk/vk_lifted_pipeline.hpp"
#include "gpu-vk/vk_swapchain.hpp"
#include "gpu-vk/win32_window.hpp"
#include "input/pad_input.hpp"
#include "vk-cache/pipeline_cache.hpp"
#include "yotei_core.h"

#include <atomic>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <iostream>
#include <limits>
#include <optional>
#include <string>
#include <string_view>
#include <thread>
#include <tuple>
#include <unordered_map>
#include <vector>

namespace {
// Lee una clave tipo TOML simple (`clave = "valor"`) desde local_config.toml.
// Compartido entre game_data_dir y cache_dir para evitar duplicar el parser.
std::optional<std::string> read_value_from_local_config(
    const std::filesystem::path& config_path,
    std::string_view target_key) {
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
        if (key != target_key) continue;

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

// Resuelve el directorio de cache en tiempo de ejecucion con prioridad:
//   1) Variable de entorno YOTEI_CACHE_DIR (permite override en CI/scripts).
//   2) Clave `cache_dir` en local_config.toml (ej. carpeta aislada en disco H:).
//   3) Fallback local `"cache"`.
std::filesystem::path resolve_cache_dir() {
#if defined(_MSC_VER)
    char* env_buf = nullptr;
    std::size_t env_len = 0;
    if (_dupenv_s(&env_buf, &env_len, "YOTEI_CACHE_DIR") == 0 && env_buf != nullptr) {
        std::string env_val(env_buf);
        std::free(env_buf);
        if (!env_val.empty()) {
            return std::filesystem::path(env_val);
        }
    }
#else
    if (const char* env_val = std::getenv("YOTEI_CACHE_DIR"); env_val != nullptr && env_val[0] != '\0') {
        return std::filesystem::path(env_val);
    }
#endif
    if (const auto from_cfg = read_value_from_local_config("local_config.toml", "cache_dir")) {
        return std::filesystem::path(*from_cfg);
    }
    return std::filesystem::path("cache");
}

const char* vk_format_label(VkFormat format) noexcept {
    switch (format) {
        case VK_FORMAT_B8G8R8A8_SRGB:
            return "VK_FORMAT_B8G8R8A8_SRGB";
        case VK_FORMAT_R8G8B8A8_SRGB:
            return "VK_FORMAT_R8G8B8A8_SRGB";
        case VK_FORMAT_B8G8R8A8_UNORM:
            return "VK_FORMAT_B8G8R8A8_UNORM";
        case VK_FORMAT_R8G8B8A8_UNORM:
            return "VK_FORMAT_R8G8B8A8_UNORM";
        default:
            return "VK_FORMAT_OTHER";
    }
}

const char* vk_present_mode_label(VkPresentModeKHR mode) noexcept {
    switch (mode) {
        case VK_PRESENT_MODE_MAILBOX_KHR:
            return "MAILBOX";
        case VK_PRESENT_MODE_FIFO_KHR:
            return "FIFO";
        case VK_PRESENT_MODE_IMMEDIATE_KHR:
            return "IMMEDIATE";
        default:
            return "OTHER";
    }
}

} // namespace

int main(int argc, char** argv) {
    std::optional<std::string> cli_game_root;
    bool keep_window_open = false;
    bool boot_probe_mode = false;
    bool boot_window_mode = false;
    bool boot_window_smoke_mode = false;
    bool auto_close_mode = false;
    bool auto_wizard_mode = false;
    bool lle_libc_mode = false;
    bool enable_threads = true;
    bool mute_audio = false;
    bool timeout_overridden = false;
    bool max_hle_overridden = false;
    std::uint64_t max_hle_calls = 1024;
    std::uint64_t timeout_ms = 3000;
    std::uint64_t target_flips = 0;
    std::uint64_t max_flips = 0;

    for (int i = 1; i < argc; ++i) {
        if (argv[i] == nullptr || argv[i][0] == '\0') continue;
        const std::string_view arg(argv[i]);
        if (arg == "--window") {
            keep_window_open = true;
        } else if (arg == "--boot-probe") {
            boot_probe_mode = true;
        } else if (arg == "--boot-window") {
            boot_window_mode = true;
        } else if (arg == "--boot-window-smoke") {
            boot_window_mode = true;
            boot_window_smoke_mode = true;
            auto_close_mode = true;
        } else if (arg == "--auto-close") {
            auto_close_mode = true;
        } else if (arg == "--auto-wizard") {
            auto_wizard_mode = true;
        } else if (arg == "--mute") {
            mute_audio = true;
        } else if (arg == "--lle-libc") {
            lle_libc_mode = true;
        } else if (arg == "--threads") {
            enable_threads = true;
        } else if (arg == "--no-threads") {
            enable_threads = false;
            if (!timeout_overridden) {
                timeout_ms = 0;
            }
        } else if (arg == "--timeout-ms" && i + 1 < argc) {
            try {
                timeout_ms = std::stoull(argv[++i]);
                timeout_overridden = true;
            } catch (...) {
                std::cerr << "[WARN] --timeout-ms invalido, usando " << timeout_ms << "\n";
            }
        } else if (arg.starts_with("--timeout-ms=")) {
            try {
                timeout_ms = std::stoull(std::string(arg.substr(13)));
                timeout_overridden = true;
            } catch (...) {
                std::cerr << "[WARN] --timeout-ms invalido, usando " << timeout_ms << "\n";
            }
        } else if (arg == "--max-hle-calls" && i + 1 < argc) {
            try {
                max_hle_calls = std::stoull(argv[++i]);
                max_hle_overridden = true;
            } catch (...) {
                std::cerr << "[WARN] --max-hle-calls invalido, usando " << max_hle_calls << "\n";
            }
        } else if (arg.starts_with("--max-hle-calls=")) {
            try {
                max_hle_calls = std::stoull(std::string(arg.substr(16)));
                max_hle_overridden = true;
            } catch (...) {
                std::cerr << "[WARN] --max-hle-calls invalido, usando " << max_hle_calls << "\n";
            }
        } else if (arg == "--target-flips" && i + 1 < argc) {
            try {
                target_flips = std::stoull(argv[++i]);
            } catch (...) {
                std::cerr << "[WARN] --target-flips invalido, usando " << target_flips << "\n";
            }
        } else if (arg.starts_with("--target-flips=")) {
            try {
                target_flips = std::stoull(std::string(arg.substr(15)));
            } catch (...) {
                std::cerr << "[WARN] --target-flips invalido, usando " << target_flips << "\n";
            }
        } else if (arg == "--max-flips" && i + 1 < argc) {
            try {
                max_flips = std::stoull(argv[++i]);
            } catch (...) {
                std::cerr << "[WARN] --max-flips invalido, usando " << max_flips << "\n";
            }
        } else if (arg.starts_with("--max-flips=")) {
            try {
                max_flips = std::stoull(std::string(arg.substr(12)));
            } catch (...) {
                std::cerr << "[WARN] --max-flips invalido, usando " << max_flips << "\n";
            }
        } else if (!cli_game_root.has_value()) {
            cli_game_root = std::string(arg);
        }
    }
    if (target_flips == 0 && max_flips > 0) {
        target_flips = max_flips;
    }

    std::string game_root;
    if (cli_game_root.has_value()) {
        game_root = *cli_game_root;
    } else if (const auto from_cfg = read_value_from_local_config("local_config.toml", "game_data_dir")) {
        game_root = *from_cfg;
    } else {
        game_root = ".";
    }

    const std::filesystem::path cache_dir = resolve_cache_dir();
    const std::filesystem::path pipeline_cache_path = (cache_dir / "pipelines.vkcache").lexically_normal();

    std::cout << "=== yotei_vk bootstrap "
              << (boot_window_mode ? (boot_window_smoke_mode ? "boot-window-smoke" : "boot-window")
                                   : (boot_probe_mode ? "boot-probe" : "smoke test"))
              << " ===\n";
    std::cout << "Game root: " << game_root << "\n";
    std::cout << "Cache dir: " << cache_dir.lexically_normal().string() << "\n";

    // Verificacion determinista de la capa ABI/TLS/VEH de Fase 4 antes de inicializar GPU/runtime.
    if (!yotei::abi::run_phase4_abi_self_tests()) {
        std::cerr << "[ERROR] Autotests ABI/TLS/VEH de Fase 4 fallaron\n";
        return 1;
    }

    // Modo --boot-probe: mapea eboot.bin, instala TLS+VEH, enlaza los 715 slots JMPREL
    // a thunks W^X vivos y ejecuta la sonda controlada HLE + diagnostico libc.prx.
    if (boot_probe_mode) {
        YoteiConfig cfg{};
        cfg.game_root_utf8 = game_root.c_str();
        cfg.vram_budget_mb = 4096;
        cfg.enable_async_shader_compile = false;

        YoteiRuntime* runtime = yotei_runtime_create(&cfg);
        if (runtime == nullptr) {
            std::cerr << "[ERROR] yotei_runtime_create devolvio NULL en --boot-probe\n";
            return 1;
        }

        YoteiProbeResult probe{};
        const YoteiStatus probe_st = yotei_runtime_probe_data(runtime, &probe);
        if (probe_st != YoteiStatus::Ok || !probe.root_exists || !probe.eboot_found) {
            std::cerr << "[ERROR] --boot-probe no encontro eboot.bin en " << game_root << "\n";
            yotei_runtime_destroy(runtime);
            return 1;
        }

        const bool ok = yotei::abi::run_boot_probe(
            runtime, true, lle_libc_mode, max_hle_calls, enable_threads, timeout_ms, target_flips);
        yotei_runtime_destroy(runtime);
        return ok ? 0 : 1;
    }

    std::cout << "Window mode: "
              << (boot_window_mode
                      ? (boot_window_smoke_mode ? "live guest boot-window-smoke (--boot-window-smoke)"
                                                : "live guest boot-window (--boot-window)")
                      : (keep_window_open ? "interactive (--window)" : "smoke (3 frames)"))
              << "\n";

#ifdef NDEBUG
    constexpr bool kEnableValidation = false;
#else
    constexpr bool kEnableValidation = true;
#endif

    // 1) Vulkan 1.3 + volk + VMA.
    yotei::gpu::VkContext vk;
    yotei::gpu::VkContextConfig vk_cfg{};
    vk_cfg.enable_validation = kEnableValidation;
    vk_cfg.application_name = "yotei_vk";
    vk_cfg.application_version = 3;

    if (!vk.initialize(vk_cfg)) {
        std::cerr << "[ERROR] VkContext::initialize: " << vk.last_error() << "\n";
        return 1;
    }

    std::cout << "GPU: " << vk.gpu_name()
              << (vk.is_discrete_gpu() ? " (discrete)" : " (non-discrete)") << "\n";
    std::cout << "Vulkan API: " << vk.api_version_major() << "." << vk.api_version_minor()
              << " (loader: volk dynamic dispatch)\n";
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

    // 2) Pipeline cache versionada por ABI ("YVKC") y Etapa 1: ColdPrecompile
    //    ANTES de crear la ventana Win32 para maximizar hits de disco.
    //    Garantizamos que existan los directorios padres antes de inicializar.
    std::error_code cache_dir_ec;
    if (!pipeline_cache_path.parent_path().empty()) {
        std::filesystem::create_directories(pipeline_cache_path.parent_path(), cache_dir_ec);
        if (cache_dir_ec) {
            std::cerr << "[ERROR] No se pudo crear el directorio de cache ("
                      << pipeline_cache_path.parent_path().string() << "): "
                      << cache_dir_ec.message() << "\n";
            vk.shutdown();
            return 1;
        }
    }
    const std::uint64_t lifter_abi = yotei_lifter_abi_hash();
    yotei::vk_cache::PipelineCacheManager pipeline_cache;
    if (!pipeline_cache.initialize(
            vk.physical_device(),
            vk.device(),
            pipeline_cache_path,
            lifter_abi,
            4)) {
        std::cerr << "[ERROR] PipelineCacheManager::initialize: " << pipeline_cache.last_error() << "\n";
        vk.shutdown();
        return 1;
    }
    std::cout << "Pipeline cache: " << pipeline_cache.cache_file().string()
              << (pipeline_cache.loaded_from_disk()
                      ? " (YVKC hit: " + std::to_string(pipeline_cache.loaded_bytes()) + " bytes)"
                      : (pipeline_cache.invalidated_by_abi() ? " (invalidated by ABI/GPU -> rebuilt)" : " (new)"))
              << " abi=0x" << std::hex << lifter_abi << std::dec
              << " workers=" << pipeline_cache.worker_count() << "\n";
    std::cout << "Compile stages: "
              << yotei::vk_cache::compile_stage_name(yotei::vk_cache::CompileStage::ColdPrecompile) << ", "
              << yotei::vk_cache::compile_stage_name(yotei::vk_cache::CompileStage::LoadingScreen) << ", "
              << yotei::vk_cache::compile_stage_name(yotei::vk_cache::CompileStage::AsyncBackground) << "\n";

    YoteiLiftStats cold_cs_stats{};
    {
        std::vector<yotei::vk_cache::PipelineCacheManager::CompileTask> cold_tasks;
        cold_tasks.emplace_back([&](VkPipelineCache worker_cache, std::string& err) {
            return yotei::gpu::VkLiftedPipeline::precompile_sample_compute(
                vk.device(), worker_cache, &cold_cs_stats, err);
        });
        if (!pipeline_cache.run_cold_precompile(std::move(cold_tasks))) {
            std::cerr << "[ERROR] Etapa ColdPrecompile fallo: " << pipeline_cache.last_error() << "\n";
            pipeline_cache.shutdown();
            vk.shutdown();
            return 1;
        }
        std::cout << "[Stage 1: ColdPrecompile] Compute RDNA2 -> SPIR-V 1.6 ok"
                  << " (insts=" << cold_cs_stats.decoded_instructions << "/" << cold_cs_stats.total_instructions
                  << " unknown=" << cold_cs_stats.unknown_opcodes
                  << " key=0x" << std::hex << cold_cs_stats.shader_key << std::dec << ")\n";
        std::cout.flush();
    }

    // 3) Ventana Win32 + Swapchain Vulkan 1.3 (Dynamic Rendering + synchronization2).
    yotei::gpu::Win32Window window;
    yotei::gpu::Win32WindowConfig win_cfg{};
    win_cfg.width = 1280;
    win_cfg.height = 720;
    win_cfg.title = "yotei-vk | Ghost of Yotei (PPSA26344) - Phase 3 RDNA2->SPIR-V";
    win_cfg.visible = true;

    if (!window.create(win_cfg)) {
        std::cerr << "[ERROR] Win32Window::create: " << window.last_error() << "\n";
        pipeline_cache.shutdown();
        vk.shutdown();
        return 1;
    }

    yotei::gpu::VkSwapchain swapchain;
    yotei::gpu::VkSwapchainConfig sc_cfg{};
    sc_cfg.prefer_mailbox = true;
    sc_cfg.enable_transfer_dst = boot_window_mode;

    if (!swapchain.initialize(vk, window, sc_cfg)) {
        std::cerr << "[ERROR] VkSwapchain::initialize: " << swapchain.last_error() << "\n";
        window.destroy();
        pipeline_cache.shutdown();
        vk.shutdown();
        return 1;
    }
#if !defined(NDEBUG)
    {
        std::string cb_fmt_err;
        if (!yotei::gpu::run_cb_format_self_check(swapchain.cb_format_caps(), cb_fmt_err)) {
            std::cerr << "[ERROR] " << cb_fmt_err << "\n";
            swapchain.shutdown();
            window.destroy();
            pipeline_cache.shutdown();
            vk.shutdown();
            return 1;
        }
        std::cout << "[SelfCheck] cb_format=OK (hdr_f16="
                  << yotei::gpu::vk_format_short_name(swapchain.cb_format_caps().hdr_f16)
                  << " b10g11r11=" << (swapchain.cb_format_caps().supports_b10g11r11_ufloat ? "yes" : "no")
                  << " r16f=" << (swapchain.cb_format_caps().supports_r16_sfloat ? "yes" : "no")
                  << " rg16f=" << (swapchain.cb_format_caps().supports_r16g16_sfloat ? "yes" : "no")
                  << ")\n";
    }
#endif

    std::cout << "Swapchain: " << swapchain.extent().width << "x" << swapchain.extent().height
              << " images=" << swapchain.image_count()
              << " format=" << vk_format_label(swapchain.color_format())
              << " (" << static_cast<int>(swapchain.color_format()) << ")"
              << " present_mode=" << vk_present_mode_label(swapchain.present_mode()) << "\n";
    std::cout.flush();

    // 4) Etapa 2: LoadingScreen (compilacion sincronizada del pipeline grafico RDNA2
    //    con seguimiento atomico de progreso completed/total).
    yotei::gpu::VkLiftedPipeline lifted_pipeline;
    YoteiLiftStats vs_stats{};
    YoteiLiftStats fs_stats{};
    YoteiLiftStats cs_stats{};
    {
        pipeline_cache.begin_loading_screen(1);
        auto fut = pipeline_cache.submit_loading_job([&](VkPipelineCache worker_cache, std::string& err) {
            if (!lifted_pipeline.initialize_triangle_from_rdna2(
                    vk.device(), swapchain.color_format(), worker_cache, &vs_stats, &fs_stats)) {
                err = lifted_pipeline.last_error();
                return false;
            }
            if (!lifted_pipeline.initialize_compute_from_rdna2(
                    vk.device(), worker_cache, &cs_stats)) {
                err = lifted_pipeline.last_error();
                return false;
            }
            return true;
        });
        if (!fut.get()) {
            std::cerr << "[ERROR] Etapa LoadingScreen fallo: " << lifted_pipeline.last_error() << "\n";
            lifted_pipeline.shutdown();
            swapchain.shutdown();
            window.destroy();
            pipeline_cache.shutdown();
            vk.shutdown();
            return 1;
        }
        std::cout << "[Stage 2: LoadingScreen] progress="
                  << pipeline_cache.loading_completed() << "/" << pipeline_cache.loading_total()
                  << " | VS words=" << lifted_pipeline.vs_spirv_words()
                  << " (insts=" << vs_stats.decoded_instructions << "/" << vs_stats.total_instructions
                  << " exp=" << vs_stats.export_count << " pc=" << (vs_stats.uses_push_constants ? "16B" : "0")
                  << " unk=" << vs_stats.unknown_opcodes << ")"
                  << " | FS words=" << lifted_pipeline.fs_spirv_words()
                  << " (insts=" << fs_stats.decoded_instructions << "/" << fs_stats.total_instructions
                  << " exp=" << fs_stats.export_count << " pc=" << (fs_stats.uses_push_constants ? "16B" : "0")
                  << " unk=" << fs_stats.unknown_opcodes << ")\n";
        std::cout.flush();
    }

    // 5) Runtime Rust FFI.
    YoteiConfig cfg{};
    cfg.game_root_utf8 = game_root.c_str();
    cfg.vram_budget_mb = vk.vram_budget_mb();
    cfg.enable_async_shader_compile = !boot_window_mode;

    YoteiRuntime* runtime = yotei_runtime_create(&cfg);
    auto cleanup_all = [&]() {
        vk.wait_idle();
        lifted_pipeline.shutdown();
        if (runtime != nullptr) {
            yotei_runtime_destroy(runtime);
            runtime = nullptr;
        }
        pipeline_cache.shutdown();
        swapchain.shutdown();
        window.destroy();
        vk.shutdown();
    };

    if (runtime == nullptr) {
        std::cerr << "[ERROR] yotei_runtime_create devolvio NULL\n";
        cleanup_all();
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
    std::cout.flush();

    // Modo --boot-window / --boot-window-smoke (Fase 9): puente grafico vivo que ejecuta
    // eboot.bin con LLE libc.prx + hilos reales en un hilo dedicado bajo VEH mientras el hilo
    // principal bombea Win32 y presenta en Vulkan 1.3 los flips de libSceVideoOut + estado PM4.
    if (boot_window_mode) {
        if (probe_status != YoteiStatus::Ok || !probe.root_exists || !probe.eboot_found) {
            std::cerr << "[ERROR] --boot-window no encontro eboot.bin en " << game_root << "\n";
            cleanup_all();
            return 1;
        }

        const bool live_lle = true;
        const std::uint64_t live_max_hle = max_hle_overridden ? max_hle_calls : (boot_window_smoke_mode ? 500000ULL : 0ULL);
        const std::uint64_t live_target_flips = (target_flips > 0) ? target_flips : (boot_window_smoke_mode ? 5ULL : 0ULL);
        const std::uint64_t live_timeout_ms = timeout_overridden ? timeout_ms : (boot_window_smoke_mode ? 15000ULL : 0ULL);

        std::cout << "[BootWindow] transfer_dst=" << (swapchain.supports_transfer_dst() ? "yes" : "no")
                  << " target_flips=" << live_target_flips
                  << " timeout_ms=" << live_timeout_ms
                  << " max_hle_calls=" << live_max_hle << "\n";

        // Fase 13: poller XInput (Steam Input) + teclado Win32 solo en `--boot-window` interactivo.
        yotei::input::PadInputPoller pad_poller;
        if (!boot_window_smoke_mode) {
            pad_poller.initialize();
        }

        struct LiveBridgeState {
            yotei::gpu::Win32Window* window = nullptr;
            yotei::gpu::VkSwapchain* swapchain = nullptr;
            yotei::gpu::VkLiftedPipeline* overlay = nullptr;
            const yotei::input::PadInputPoller* pad_poller = nullptr;
            bool interactive_pad = false;
            // Fase 30: maquina de estados opt-in `--auto-wizard` (solo pulsos CROSS, deja QUALITY por defecto).
            enum class AutoWizardStage : std::uint8_t {
                Idle = 0,
                WaitingPostSplash,
                Warmup,
                HoldCross,
                ReleaseCooldown,
                Done,
            };
            bool auto_wizard_enabled = false;
            AutoWizardStage auto_wizard_stage = AutoWizardStage::Idle;
            std::uint64_t auto_wizard_stage_start_flip = 0;
            std::uint64_t auto_wizard_stage_start_ms = 0;
            std::uint32_t auto_wizard_pulses_sent = 0;
            enum : std::uint64_t {
                kAutoWizardMaxPulses = 20ULL,
                kAutoWizardWarmupFlips = 180ULL,
                kAutoWizardHoldFlips = 8ULL,
                kAutoWizardHoldMs = 150ULL,
                kAutoWizardCooldownFlips = 120ULL,
                kAutoWizardCooldownMs = 3000ULL,
                kAutoWizardMinGfxPipes = 96ULL,
                kAutoWizardMinDraws = 50000ULL,
                kScePadCrossMask = 0x00004000ULL,
            };
            std::uint32_t upload_w = 1280;
            std::uint32_t upload_h = 720;
            std::vector<std::uint8_t> rgba_buf;
            std::uint64_t last_copied_flip = 0;
            bool has_valid_guest_rgba = false;
            // Fase 10: buffer RGBA8 del ultimo cuadro decodificado por `libSceVideodec2` (MFT -> NV12 -> BT.709).
            std::uint32_t video_w = 0;
            std::uint32_t video_h = 0;
            std::vector<std::uint8_t> video_rgba_buf;
            std::uint64_t last_copied_video_seq = 0;
            std::uint64_t last_video_frame_tick_ms = 0;
            bool has_valid_video_rgba = false;
            // Fase 13/15: buffers de trabajo para textura T# (256x256 RGBA8), carga util V# (hasta 8 KiB en CPU
            // sobre SSBO de 64 KiB en GPU) y lotes drenados de dispatches/draws PM4 con SMEM/SRT (4 KiB).
            enum : std::uint32_t {
                kTSharpW = 256,
                kTSharpH = 256,
                kMaxBatchDispatches = 512,
                kMaxBatchGdsOps = 1024,
                kMaxBatchDraws = 512,
                kMaxBatchTex = 24,
                kMaxBatchBcn = 4,
                kMaxBatchTex3D = 8,
                kMaxVSharpPayload = 8192,
                kMaxSmemBytes = 8192,
                kMaxIndexPayload = 16384,
                kMaxDrawExtraSnap = 4096,
                kMaxVsSrtVbSnap = 32768
            };
            std::vector<std::uint8_t> tsharp_rgba_buf;
            YoteiTSharpDecodedInfo last_tsharp_info{};
            bool has_valid_tsharp = false;
            std::vector<std::uint8_t> vsharp_payload_buf;
            std::size_t last_vsharp_payload_len = 0;
            // Fase 20/28: buffers planos contiguos para drenar eventos+snapshots de dispatch bajo un unico lock.
            std::vector<std::uint8_t> batch_disp_vsharp_flat;
            std::vector<std::uint8_t> batch_disp_smem_flat;
            // Fase 21: vectores en heap para drenar lotes de 128 eventos sin presionar el stack.
            std::vector<YoteiPm4DispatchEvent> drained_disps_buf;
            std::vector<std::size_t> disp_srt_lens_buf;
            std::vector<std::size_t> disp_vsharp_lens_buf;
            std::vector<std::uint8_t> disp_snap_ok_buf;
            std::vector<YoteiPm4GdsOp> drained_gds_buf;
            std::vector<YoteiPm4DrawEvent> drained_draws_buf;
            std::vector<std::uint8_t> batch_draw_smem_flat;
            std::vector<std::uint8_t> batch_draw_vsharp_flat;
            std::vector<std::uint8_t> batch_draw_vs_vsharps_flat;
            std::vector<std::uint8_t> batch_draw_index_flat;
            std::vector<std::uint8_t> batch_draw_extra_flat;
            std::vector<std::uint8_t> batch_draw_vs_srt_vb_flat;
            std::vector<std::size_t> draw_srt_lens_buf;
            std::vector<std::size_t> draw_vsharp_lens_buf;
            std::vector<std::size_t> draw_vs_vsharp_lens_buf;
            std::vector<std::size_t> draw_index_lens_buf;
            std::vector<std::size_t> draw_extra_lens_buf;
            std::vector<std::uint64_t> draw_vs_srt_vb_vas_buf;
            std::vector<std::size_t> draw_vs_srt_vb_lens_buf;
            std::vector<std::uint8_t> draw_snap_ok_buf;
            bool pm4_batch_has_more = false;
            bool seen_pm4_flip_marker = false;
            std::uint64_t last_present_tick_ms = 0;
            std::uint64_t disp_snap_misses = 0;
            std::uint64_t draw_snap_misses = 0;
            std::array<std::vector<std::uint8_t>, kMaxBatchTex> batch_draw_tsharp;
            std::vector<std::uint8_t> hd_tsharp_buf;
            std::array<std::vector<std::uint8_t>, kMaxBatchBcn> batch_bcn_bufs;
            std::array<std::vector<std::uint16_t>, kMaxBatchTex3D> batch_tex3d_bufs;
            std::vector<yotei::gpu::GuestFramePresentData::Tex3DSlotBind> batch_tex3d_uploads;
            std::vector<yotei::gpu::GuestFramePresentData::GuestDispatchCmd> batch_disp_cmds;
            std::vector<yotei::gpu::GuestFramePresentData::GuestGdsOpCmd> batch_gds_ops;
            std::vector<yotei::gpu::GuestFramePresentData::GuestDrawCmd> batch_draw_cmds;
            std::array<std::uint8_t, 65536> gds_buf{};
            std::size_t gds_len = 0;
            std::uint64_t gds_gen = 0;
            std::uint64_t last_pm4_gds_op_seq = 0;
            std::uint64_t last_pm4_dma_total = 0;
            float last_clear_rgba[4] = {0.02f, 0.05f, 0.10f, 1.0f};
            std::string last_title = "yotei-vk | Ghost of Yotei";
            std::uint64_t last_title_tick_ms = 0;
            std::uint64_t last_title_flip = (std::numeric_limits<std::uint64_t>::max)();
            std::uint64_t last_title_video_seq = (std::numeric_limits<std::uint64_t>::max)();
            std::uint64_t last_pm4_draw_seq = 0;
            std::uint64_t last_pm4_dispatch_seq = 0;
            std::uint64_t max_flips_limit = 0;
            // Fase 19/30: cache O(1) persistente de intentos T# fallidos o todo-cero (TTL 500 ms)
            // y cache TTL de hashes HD/BCn ya residentes en GPU (`hd_tex_cache_`).
            struct TickDecodedTex {
                std::uint64_t addr = 0;
                const std::uint8_t* rgba = nullptr;
                std::uint32_t w = 0;
                std::uint32_t h = 0;
                std::uint64_t hash = 0;
                VkFormat vk_format = VK_FORMAT_UNDEFINED;
                std::uint16_t dst_sel = 0;
                std::size_t raw_bytes_len = 0;
                bool attempted_exact = false;
                bool gpu_hd_hit = false;
            };
            struct NegTexCacheEntry {
                std::uint64_t expire_ms = 0;
                bool attempted_exact = false;
            };
            struct HdTexHashCacheEntry {
                std::uint64_t hash = 0;
                std::uint32_t w = 0;
                std::uint32_t h = 0;
                VkFormat vk_format = VK_FORMAT_UNDEFINED;
                std::uint16_t dst_sel = 0;
                std::uint64_t expire_ms = 0;
            };
            enum : std::uint32_t {
                kMaxNegTexCache = 512u,
                kNegTexCacheTtlMs = 500u,
                kMaxHdHashCache = 512u,
                kHdHashCacheTtlMs = 350u
            };
            std::unordered_map<std::uint64_t, TickDecodedTex> tick_tex_map;
            std::unordered_map<std::uint64_t, NegTexCacheEntry> neg_tex_cache;
            std::unordered_map<std::uint64_t, HdTexHashCacheEntry> hd_tex_hash_cache;
            // Fase 19 (ABI v18): cache negativa para texturas 3D con sw_mode/formato no decodificable en CPU.
            struct NegTex3DCacheEntry {
                std::uint64_t addr = 0;
                std::uint64_t expire_ms = 0;
            };
            std::array<NegTex3DCacheEntry, 64> neg_tex3d_cache{};
            std::uint32_t neg_tex3d_cursor = 0;
            // Cache de ultima decodificacion exitosa 3D grande (>4096 texels) para no saturar CPU.
            struct OkTex3DCacheEntry {
                std::uint64_t addr = 0;
                std::uint64_t expire_ms = 0;
            };
            std::array<OkTex3DCacheEntry, 32> ok_tex3d_cache{};
            std::uint32_t ok_tex3d_cursor = 0;
            bool render_error = false;
        };

        LiveBridgeState live{};
        lifted_pipeline.set_pipeline_cache(pipeline_cache.handle());
        live.window = &window;
        live.swapchain = &swapchain;
        live.overlay = &lifted_pipeline;
        live.pad_poller = &pad_poller;
        live.interactive_pad = !boot_window_smoke_mode;
        live.auto_wizard_enabled = (auto_wizard_mode && !boot_window_smoke_mode);
        if (live.auto_wizard_enabled) {
            live.auto_wizard_stage = LiveBridgeState::AutoWizardStage::WaitingPostSplash;
            std::cout << "[AutoWizard] Habilitado (opt-in): esperara fin de splash y emitira pulsos CROSS "
                      << "(max=" << LiveBridgeState::kAutoWizardMaxPulses << ", QUALITY por defecto)\n";
        }
        live.tick_tex_map.reserve(256);
        live.neg_tex_cache.reserve(LiveBridgeState::kMaxNegTexCache);
        live.hd_tex_hash_cache.reserve(LiveBridgeState::kMaxHdHashCache);
        live.rgba_buf.resize(static_cast<std::size_t>(live.upload_w) * live.upload_h * 4u, 0u);
        live.tsharp_rgba_buf.resize(static_cast<std::size_t>(LiveBridgeState::kTSharpW) * LiveBridgeState::kTSharpH * 4u, 0u);
        live.vsharp_payload_buf.resize(LiveBridgeState::kMaxVSharpPayload, 0u);
        live.batch_disp_vsharp_flat.resize(
            static_cast<std::size_t>(LiveBridgeState::kMaxBatchDispatches) * LiveBridgeState::kMaxVSharpPayload, 0u);
        live.batch_disp_smem_flat.resize(
            static_cast<std::size_t>(LiveBridgeState::kMaxBatchDispatches) * LiveBridgeState::kMaxSmemBytes, 0u);
        live.drained_disps_buf.resize(LiveBridgeState::kMaxBatchDispatches);
        live.disp_srt_lens_buf.resize(LiveBridgeState::kMaxBatchDispatches, 0u);
        live.disp_vsharp_lens_buf.resize(LiveBridgeState::kMaxBatchDispatches, 0u);
        live.disp_snap_ok_buf.resize(LiveBridgeState::kMaxBatchDispatches, std::uint8_t{0});
        live.drained_gds_buf.resize(LiveBridgeState::kMaxBatchGdsOps);
        live.drained_draws_buf.resize(LiveBridgeState::kMaxBatchDraws);
        live.batch_draw_smem_flat.resize(
            static_cast<std::size_t>(LiveBridgeState::kMaxBatchDraws) * LiveBridgeState::kMaxSmemBytes, 0u);
        live.batch_draw_vsharp_flat.resize(
            static_cast<std::size_t>(LiveBridgeState::kMaxBatchDraws) * LiveBridgeState::kMaxVSharpPayload, 0u);
        live.batch_draw_vs_vsharps_flat.resize(
            static_cast<std::size_t>(LiveBridgeState::kMaxBatchDraws) * 4u * LiveBridgeState::kMaxVSharpPayload, 0u);
        live.batch_draw_index_flat.resize(
            static_cast<std::size_t>(LiveBridgeState::kMaxBatchDraws) * LiveBridgeState::kMaxIndexPayload, 0u);
        live.batch_draw_extra_flat.resize(
            static_cast<std::size_t>(LiveBridgeState::kMaxBatchDraws) * LiveBridgeState::kMaxDrawExtraSnap, 0u);
        live.batch_draw_vs_srt_vb_flat.resize(
            static_cast<std::size_t>(LiveBridgeState::kMaxBatchDraws) * LiveBridgeState::kMaxVsSrtVbSnap, 0u);
        live.draw_srt_lens_buf.resize(LiveBridgeState::kMaxBatchDraws, 0u);
        live.draw_vsharp_lens_buf.resize(LiveBridgeState::kMaxBatchDraws, 0u);
        live.draw_vs_vsharp_lens_buf.resize(static_cast<std::size_t>(LiveBridgeState::kMaxBatchDraws) * 4u, 0u);
        live.draw_index_lens_buf.resize(LiveBridgeState::kMaxBatchDraws, 0u);
        live.draw_extra_lens_buf.resize(LiveBridgeState::kMaxBatchDraws, 0u);
        live.draw_vs_srt_vb_vas_buf.resize(LiveBridgeState::kMaxBatchDraws, 0u);
        live.draw_vs_srt_vb_lens_buf.resize(LiveBridgeState::kMaxBatchDraws, 0u);
        live.draw_snap_ok_buf.resize(LiveBridgeState::kMaxBatchDraws, std::uint8_t{0});
        for (auto& b : live.batch_draw_tsharp) {
            b.resize(static_cast<std::size_t>(LiveBridgeState::kTSharpW) * LiveBridgeState::kTSharpH * 4u, 0u);
        }
        live.batch_disp_cmds.reserve(LiveBridgeState::kMaxBatchDispatches);
        live.batch_draw_cmds.reserve(LiveBridgeState::kMaxBatchDraws);
        live.max_flips_limit = live_target_flips;

        // Construye el payload visual respetando la prioridad estricta de Fase 10:
        // 1) [LIVE] framebuffer `libSceVideoOut` no nulo
        // 2) [VIDEO] cuadro decodificado `libSceVideodec2` (NV12 -> RGBA8 BT.709) con blit lineal
        // 3) [CLEAR] fallback Dynamic Rendering + clear color PM4 + overlay RDNA2
        auto build_present_frame = [](const LiveBridgeState& st,
                                      bool have_pm4,
                                      const YoteiPm4Report& pm4,
                                      std::uint64_t flip_seq) -> yotei::gpu::GuestFramePresentData {
            yotei::gpu::GuestFramePresentData frame{};
            if (st.has_valid_guest_rgba) {
                frame.rgba_pixels = st.rgba_buf.data();
                frame.width = st.upload_w;
                frame.height = st.upload_h;
            } else if (st.has_valid_video_rgba && st.video_w > 0 && st.video_h > 0 &&
                       st.video_rgba_buf.size() >= static_cast<std::size_t>(st.video_w) * st.video_h * 4u) {
                frame.rgba_pixels = st.video_rgba_buf.data();
                frame.width = st.video_w;
                frame.height = st.video_h;
            } else {
                if (have_pm4 && pm4.has_clear_color) {
                    frame.clear_rgba[0] = pm4.clear_rgba[0];
                    frame.clear_rgba[1] = pm4.clear_rgba[1];
                    frame.clear_rgba[2] = pm4.clear_rgba[2];
                    frame.clear_rgba[3] = 1.0f;
                } else {
                    const float phase = static_cast<float>(flip_seq % 16ULL) / 16.0f;
                    frame.clear_rgba[0] = 0.02f + 0.04f * phase;
                    frame.clear_rgba[1] = 0.05f + 0.10f * phase;
                    frame.clear_rgba[2] = 0.10f + 0.14f * phase;
                    frame.clear_rgba[3] = 1.0f;
                }
                frame.draw_lifted_overlay = true;
            }
            return frame;
        };

        yotei::abi::BootWindowHooks hooks{};
        hooks.user_ctx = &live;
        hooks.tick_fn = [](YoteiRuntime* rt, void* user_ctx) -> bool {
            auto* st = static_cast<LiveBridgeState*>(user_ctx);
            st->window->poll_events();
            if (st->window->should_close()) {
                return false;
            }

            YoteiVideoOutSnapshot vo{};
            YoteiPm4Report pm4{};
            YoteiVideodec2Report vd2{};
            const bool have_vo = (yotei_runtime_video_out_snapshot(rt, &vo) == YoteiStatus::Ok);
            const bool have_pm4 = (yotei_runtime_pm4_report(rt, &pm4) == YoteiStatus::Ok);
            const bool have_vd2 = (yotei_runtime_videodec2_report(rt, &vd2) == YoteiStatus::Ok);

            if (have_vo && vo.flip_seq > st->last_copied_flip) {
                st->last_copied_flip = vo.flip_seq;
                if (vo.readable && vo.has_nonzero_pixels) {
                    bool copied = false;
                    if (yotei_runtime_copy_last_frame_rgba8(
                            rt, st->rgba_buf.data(), st->upload_w, st->upload_h, &copied) == YoteiStatus::Ok &&
                        copied) {
                        st->has_valid_guest_rgba = true;
                    }
                } else {
                    st->has_valid_guest_rgba = false;
                }
            }

            // Si llego un nuevo cuadro decodificado de `libSceVideodec2`, lo copiamos en su resolucion nativa.
            if (have_vd2 && vd2.last_frame_seq > st->last_copied_video_seq &&
                vd2.last_width >= 16 && vd2.last_height >= 16) {
                const std::uint32_t vw = vd2.last_width;
                const std::uint32_t vh = vd2.last_height;
                const std::size_t needed = static_cast<std::size_t>(vw) * static_cast<std::size_t>(vh) * 4u;
                if (st->video_rgba_buf.size() < needed) {
                    st->video_rgba_buf.resize(needed, 0u);
                }
                std::uint64_t seq = 0;
                std::uint32_t sw = 0;
                std::uint32_t sh = 0;
                bool copied = false;
                if (yotei_runtime_copy_last_video_frame_rgba8(
                        rt, st->video_rgba_buf.data(), vw, vh, &seq, &sw, &sh, &copied) == YoteiStatus::Ok &&
                    copied) {
                    st->video_w = vw;
                    st->video_h = vh;
                    st->last_copied_video_seq = seq;
                    st->last_video_frame_tick_ms = GetTickCount64();
                    st->has_valid_video_rgba = true;
                }
            } else if (st->has_valid_video_rgba && have_vd2 && vd2.flush_calls > 0 &&
                       st->last_video_frame_tick_ms != 0 &&
                       (GetTickCount64() - st->last_video_frame_tick_ms) >= 1500ULL) {
                // Fase 13/26: al finalizar el video del splash (flush + 1.5 s sin nuevos cuadros),
                // liberar el ultimo frame negro y avanzar cursores PM4 acumulados en el borde.
                st->has_valid_video_rgba = false;
                std::uint64_t adv_d = st->last_pm4_dispatch_seq;
                std::uint64_t adv_g = st->last_pm4_gds_op_seq;
                std::uint64_t adv_dr = st->last_pm4_draw_seq;
                std::uint64_t adv_dma = st->last_pm4_dma_total;
                if (yotei_runtime_pm4_advance_all_drained(
                        rt, &adv_d, &adv_g, &adv_dr, &adv_dma) == YoteiStatus::Ok) {
                    st->last_pm4_dispatch_seq = adv_d;
                    st->last_pm4_gds_op_seq = adv_g;
                    st->last_pm4_draw_seq = adv_dr;
                    st->last_pm4_dma_total = adv_dma;
                }
                st->pm4_batch_has_more = false;
            }

            const std::uint64_t flips = have_vo ? vo.flip_seq : 0ULL;
            // Fase 13/30: sondear XInput/Steam Input + teclado Win32 y publicar estado atomico a libScePad.
            // Si `--auto-wizard` esta activo, inyecta pulsos deterministas de CROSS sin tocar D-Pad/sticks
            // y cede inmediatamente ante cualquier entrada manual del usuario.
            if (st->interactive_pad && st->pad_poller != nullptr) {
                auto pad = st->pad_poller->poll(st->window->hwnd());
                if (st->auto_wizard_enabled && st->auto_wizard_stage != LiveBridgeState::AutoWizardStage::Done) {
                    const std::uint64_t aw_now_ms = GetTickCount64();
                    if (pad.buttons != 0u) {
                        st->auto_wizard_stage = LiveBridgeState::AutoWizardStage::Done;
                        std::cout << "[AutoWizard] Entrada manual detectada (buttons=0x"
                                  << std::hex << pad.buttons << std::dec << ") en flip=" << flips
                                  << ": deteniendo secuencia automatica\n";
                    } else {
                        switch (st->auto_wizard_stage) {
                            case LiveBridgeState::AutoWizardStage::WaitingPostSplash: {
                                const std::uint64_t gfx_p = (st->overlay != nullptr)
                                    ? st->overlay->guest_gfx_pipelines_compiled() : 0ULL;
                                const std::uint64_t dr_exec = st->swapchain->pm4_guest_draws_executed();
                                if (have_vd2 && vd2.flush_calls > 0u && !st->has_valid_video_rgba &&
                                    st->seen_pm4_flip_marker && st->swapchain->cb0_surfaces_cached() > 0u &&
                                    gfx_p >= LiveBridgeState::kAutoWizardMinGfxPipes &&
                                    dr_exec >= LiveBridgeState::kAutoWizardMinDraws) {
                                    st->auto_wizard_stage = LiveBridgeState::AutoWizardStage::Warmup;
                                    st->auto_wizard_stage_start_flip = flips;
                                    st->auto_wizard_stage_start_ms = aw_now_ms;
                                    std::cout << "[AutoWizard] Escena UI wizard lista en flip=" << flips
                                              << " (cb0=" << st->swapchain->cb0_surfaces_cached()
                                              << ", gfx_pipes=" << gfx_p
                                              << ", draws=" << dr_exec
                                              << "): iniciando warmup de "
                                              << LiveBridgeState::kAutoWizardWarmupFlips << " flips\n";
                                }
                                break;
                            }
                            case LiveBridgeState::AutoWizardStage::Warmup: {
                                if (flips >= st->auto_wizard_stage_start_flip + LiveBridgeState::kAutoWizardWarmupFlips) {
                                    st->auto_wizard_stage = LiveBridgeState::AutoWizardStage::HoldCross;
                                    st->auto_wizard_stage_start_flip = flips;
                                    st->auto_wizard_stage_start_ms = aw_now_ms;
                                    ++st->auto_wizard_pulses_sent;
                                    pad.buttons |= LiveBridgeState::kScePadCrossMask;
                                    std::cout << "[AutoWizard] Pulso CROSS #" << st->auto_wizard_pulses_sent
                                              << "/" << LiveBridgeState::kAutoWizardMaxPulses
                                              << " PRESS en flip=" << flips
                                              << " (gfx=" << (st->overlay ? st->overlay->guest_gfx_pipelines_compiled() : 0ULL)
                                              << ", cs=" << (st->overlay ? st->overlay->guest_cs_pipelines_compiled() : 0ULL)
                                              << ", draws=" << st->swapchain->pm4_guest_draws_executed()
                                              << ", d_ind_miss=" << st->swapchain->pm4_draw_indirect_misses()
                                              << ", c_ind_miss=" << st->swapchain->pm4_dispatch_indirect_misses() << ")\n";
                                }
                                break;
                            }
                            case LiveBridgeState::AutoWizardStage::HoldCross: {
                                if (flips >= st->auto_wizard_stage_start_flip + LiveBridgeState::kAutoWizardHoldFlips &&
                                    (aw_now_ms - st->auto_wizard_stage_start_ms) >= LiveBridgeState::kAutoWizardHoldMs) {
                                    if (st->auto_wizard_pulses_sent >= LiveBridgeState::kAutoWizardMaxPulses) {
                                        st->auto_wizard_stage = LiveBridgeState::AutoWizardStage::Done;
                                        std::cout << "[AutoWizard] Secuencia completada ("
                                                  << st->auto_wizard_pulses_sent << " pulsos CROSS) en flip="
                                                  << flips << "\n";
                                    } else {
                                        st->auto_wizard_stage = LiveBridgeState::AutoWizardStage::ReleaseCooldown;
                                        st->auto_wizard_stage_start_flip = flips;
                                        st->auto_wizard_stage_start_ms = aw_now_ms;
                                    }
                                } else {
                                    pad.buttons |= LiveBridgeState::kScePadCrossMask;
                                }
                                break;
                            }
                            case LiveBridgeState::AutoWizardStage::ReleaseCooldown: {
                                if (flips >= st->auto_wizard_stage_start_flip + LiveBridgeState::kAutoWizardCooldownFlips &&
                                    (aw_now_ms - st->auto_wizard_stage_start_ms) >= LiveBridgeState::kAutoWizardCooldownMs) {
                                    st->auto_wizard_stage = LiveBridgeState::AutoWizardStage::HoldCross;
                                    st->auto_wizard_stage_start_flip = flips;
                                    st->auto_wizard_stage_start_ms = aw_now_ms;
                                    ++st->auto_wizard_pulses_sent;
                                    pad.buttons |= LiveBridgeState::kScePadCrossMask;
                                    std::cout << "[AutoWizard] Pulso CROSS #" << st->auto_wizard_pulses_sent
                                              << "/" << LiveBridgeState::kAutoWizardMaxPulses
                                              << " PRESS en flip=" << flips
                                              << " (gfx=" << (st->overlay ? st->overlay->guest_gfx_pipelines_compiled() : 0ULL)
                                              << ", cs=" << (st->overlay ? st->overlay->guest_cs_pipelines_compiled() : 0ULL)
                                              << ", draws=" << st->swapchain->pm4_guest_draws_executed()
                                              << ", d_ind_miss=" << st->swapchain->pm4_draw_indirect_misses()
                                              << ", c_ind_miss=" << st->swapchain->pm4_dispatch_indirect_misses() << ")\n";
                                }
                                break;
                            }
                            case LiveBridgeState::AutoWizardStage::Idle:
                            case LiveBridgeState::AutoWizardStage::Done:
                                break;
                        }
                    }
                }
                yotei_runtime_set_pad_state(
                    rt,
                    pad.buttons,
                    pad.left_x,
                    pad.left_y,
                    pad.right_x,
                    pad.right_y,
                    pad.l2_analog,
                    pad.r2_analog,
                    pad.connected,
                    pad.xinput_connected);
            }
            yotei::gpu::GuestFramePresentData frame{};
            if (have_vo && vo.buffer_addr >= 0x10000ULL) {
                frame.preferred_cb0_va = vo.buffer_addr;
            }
            if (have_pm4 && pm4.has_clear_color) {
                frame.cb0_clear_rgba[0] = pm4.clear_rgba[0];
                frame.cb0_clear_rgba[1] = pm4.clear_rgba[1];
                frame.cb0_clear_rgba[2] = pm4.clear_rgba[2];
                frame.cb0_clear_rgba[3] = 1.0f;
            } else {
                frame.cb0_clear_rgba[0] = 0.0f;
                frame.cb0_clear_rgba[1] = 0.0f;
                frame.cb0_clear_rgba[2] = 0.0f;
                frame.cb0_clear_rgba[3] = 1.0f;
            }
            if (st->has_valid_guest_rgba) {
                frame.rgba_pixels = st->rgba_buf.data();
                frame.width = st->upload_w;
                frame.height = st->upload_h;
            } else if (st->has_valid_video_rgba && st->video_w > 0 && st->video_h > 0 &&
                       st->video_rgba_buf.size() >= static_cast<std::size_t>(st->video_w) * st->video_h * 4u) {
                frame.rgba_pixels = st->video_rgba_buf.data();
                frame.width = st->video_w;
                frame.height = st->video_h;
            } else {
                if (have_pm4 && pm4.has_clear_color) {
                    frame.clear_rgba[0] = pm4.clear_rgba[0];
                    frame.clear_rgba[1] = pm4.clear_rgba[1];
                    frame.clear_rgba[2] = pm4.clear_rgba[2];
                    frame.clear_rgba[3] = 1.0f;
                } else {
                    const float phase = static_cast<float>(flips % 16ULL) / 16.0f;
                    frame.clear_rgba[0] = 0.02f + 0.04f * phase;
                    frame.clear_rgba[1] = 0.05f + 0.10f * phase;
                    frame.clear_rgba[2] = 0.10f + 0.14f * phase;
                    frame.clear_rgba[3] = 1.0f;
                }
                std::memcpy(st->last_clear_rgba, frame.clear_rgba, sizeof(frame.clear_rgba));
                frame.draw_lifted_overlay = true;
            }

            // Fase 11/12/14/15: drenar en orden cronologico los lotes completos de `DISPATCH_*` y
            // `DRAW_*` pendientes desde PM4, enlazando sus constantes SMEM/SRT (Set 0 binding 2),
            // buffers V# (binding 0, hasta 64 KiB) y texturas T# (binding 1) para encadenar
            // CS -> GPU Surface Cache -> VS/PS -> acumulacion en CB0 con LOAD_OP_LOAD.
            st->batch_disp_cmds.clear();
            st->batch_gds_ops.clear();
            st->batch_draw_cmds.clear();
            st->batch_tex3d_uploads.clear();
            // Fase 17/19/30: cache O(1) por tick de intentos T# (`st->tick_tex_map`) separado del
            // cupo de texturas validas decodificadas en CPU (`kMaxBatchTex = 24`).
            st->tick_tex_map.clear();
            std::uint32_t tex_used = 0;
            std::uint32_t hd_decoded_this_tick = 0;
            std::uint32_t bcn_decoded_this_tick = 0;
            const std::uint64_t tick_tex_now_ms = GetTickCount64();
            auto is_neg_tex_cached = [&](std::uint64_t addr, bool require_exact) -> bool {
                const auto it = st->neg_tex_cache.find(addr);
                if (it == st->neg_tex_cache.end()) {
                    return false;
                }
                return tick_tex_now_ms < it->second.expire_ms &&
                       (it->second.attempted_exact || !require_exact);
            };
            auto mark_neg_tex_cached = [&](std::uint64_t addr, bool exact) {
                if (st->neg_tex_cache.size() >= LiveBridgeState::kMaxNegTexCache &&
                    st->neg_tex_cache.find(addr) == st->neg_tex_cache.end()) {
                    for (auto it = st->neg_tex_cache.begin(); it != st->neg_tex_cache.end();) {
                        if (tick_tex_now_ms >= it->second.expire_ms) {
                            it = st->neg_tex_cache.erase(it);
                        } else {
                            ++it;
                        }
                    }
                    if (st->neg_tex_cache.size() >= LiveBridgeState::kMaxNegTexCache) {
                        st->neg_tex_cache.clear();
                    }
                }
                auto& ne = st->neg_tex_cache[addr];
                ne.expire_ms = tick_tex_now_ms + LiveBridgeState::kNegTexCacheTtlMs;
                ne.attempted_exact = ne.attempted_exact || exact;
            };
            auto cache_hd_hash_hit = [&](std::uint64_t addr,
                                         std::uint32_t w,
                                         std::uint32_t h,
                                         std::uint64_t hash,
                                         VkFormat vk_fmt,
                                         std::uint16_t dst_sel) {
                if (st->hd_tex_hash_cache.size() >= LiveBridgeState::kMaxHdHashCache &&
                    st->hd_tex_hash_cache.find(addr) == st->hd_tex_hash_cache.end()) {
                    st->hd_tex_hash_cache.clear();
                }
                st->hd_tex_hash_cache[addr] = LiveBridgeState::HdTexHashCacheEntry{
                    hash, w, h, vk_fmt, dst_sel, tick_tex_now_ms + LiveBridgeState::kHdHashCacheTtlMs};
            };
            // Fase 19 (ABI v18): encola una textura 3D lineal en RAM (`SQ_RSRC_IMG_3D`, `RGBA16F`)
            // para subirse una sola vez por lote hacia `cb0_surface_cache_`.
            auto queue_tex3d_upload = [&](const std::uint8_t* srt_bytes,
                                          std::size_t srt_len,
                                          std::int32_t dword_off,
                                          std::uint64_t taddr,
                                          std::uint32_t tw,
                                          std::uint32_t th,
                                          std::uint32_t td,
                                          std::uint8_t img_type) {
                if (srt_bytes == nullptr || srt_len < 32 || img_type != 10u || taddr < 0x10000ULL ||
                    tw == 0 || th == 0 || td == 0 ||
                    tw > 64u || th > 64u || td > 64u) {
                    return;
                }
                const std::uint64_t texels = static_cast<std::uint64_t>(tw) * th * td;
                if (texels == 0 || texels > 64ULL * 64ULL * 64ULL) {
                    return;
                }
                for (const auto& ex : st->batch_tex3d_uploads) {
                    if (ex.addr == taddr) {
                        return;
                    }
                }
                if (st->batch_tex3d_uploads.size() >= LiveBridgeState::kMaxBatchTex3D) {
                    return;
                }
                for (const auto& ne : st->neg_tex3d_cache) {
                    if (ne.addr == taddr && tick_tex_now_ms < ne.expire_ms) {
                        return;
                    }
                }
                if (texels > 4096ULL) {
                    for (const auto& oe : st->ok_tex3d_cache) {
                        if (oe.addr == taddr && tick_tex_now_ms < oe.expire_ms) {
                            return;
                        }
                    }
                }
                const std::size_t slot_idx = st->batch_tex3d_uploads.size();
                auto& buf = st->batch_tex3d_bufs[slot_idx];
                const std::size_t needed_u16 = static_cast<std::size_t>(texels) * 4u;
                if (buf.size() < needed_u16) {
                    buf.resize(needed_u16);
                }
                YoteiTSharpDecodedInfo info3{};
                const YoteiStatus st3 = yotei_runtime_copy_srt_bytes_tsharp3d_rgba16f(
                    srt_bytes, srt_len, dword_off, buf.data(), needed_u16, &info3);
                if (st3 != YoteiStatus::Ok) {
                    auto& ne = st->neg_tex3d_cache[st->neg_tex3d_cursor % st->neg_tex3d_cache.size()];
                    ++st->neg_tex3d_cursor;
                    ne.addr = taddr;
                    ne.expire_ms = tick_tex_now_ms + 500ULL;
                    return;
                }
                if (texels > 4096ULL) {
                    auto& oe = st->ok_tex3d_cache[st->ok_tex3d_cursor % st->ok_tex3d_cache.size()];
                    ++st->ok_tex3d_cursor;
                    oe.addr = taddr;
                    oe.expire_ms = tick_tex_now_ms + 250ULL;
                }
                yotei::gpu::GuestFramePresentData::Tex3DSlotBind bind{};
                bind.addr = taddr;
                bind.rgba16f = buf.data();
                bind.width = tw;
                bind.height = th;
                bind.depth = td;
                bind.hash = info3.fnv64;
                st->batch_tex3d_uploads.push_back(bind);
            };
            // Fase 18: resuelve cada slot `sampler2D[slot_idx]` priorizando el descriptor `T#`
            // ubicado exactamente en `srt_ptr + srt_dword_offset * 4` (emparejado 1:1 con
            // `shader-lifter`) y cayendo al escaneo PM4 `tsharps[slot_idx]` cuando no hay offset SRT.
            auto resolve_tsharp_slot = [&](std::uint64_t event_seq,
                                           bool is_dispatch,
                                           std::uint32_t slot_idx,
                                           const std::uint8_t* srt_bytes,
                                           std::size_t srt_len,
                                           std::uint64_t root_srt_ptr,
                                           std::int32_t srt_dword_offset,
                                           std::int32_t parent_srt_dword,
                                           std::uint8_t parent_is_ud,
                                           const std::uint32_t* stage_ud,
                                           std::size_t stage_ud_len,
                                           std::uint64_t fallback_addr,
                                           std::uint32_t fallback_w,
                                           std::uint32_t fallback_h,
                                           const std::uint64_t* exclude_vas,
                                           std::size_t exclude_count,
                                           yotei::gpu::GuestFramePresentData::TexSlotBind& out_bind) {
                std::uint64_t taddr = fallback_addr;
                std::uint32_t tw = fallback_w;
                std::uint32_t th = fallback_h;
                bool use_exact_srt = false;
                std::array<std::uint8_t, 32> sub_tsharp_bytes{};
                const std::uint8_t parent_mode = parent_is_ud & 0x7Fu;
                if (parent_srt_dword >= 0 && srt_dword_offset >= 0) {
                    std::uint64_t sub_srt_va = 0;
                    bool use_root_snap = false;
                    if (parent_mode == 0u) {
                        const std::size_t p_off = static_cast<std::size_t>(parent_srt_dword) * 4u;
                        if (srt_bytes != nullptr && p_off + 8u <= srt_len) {
                            std::memcpy(&sub_srt_va, srt_bytes + p_off, sizeof(sub_srt_va));
                        }
                    } else if (parent_mode == 1u) {
                        const std::size_t u_idx = static_cast<std::size_t>(parent_srt_dword);
                        if (stage_ud != nullptr && u_idx + 1u < stage_ud_len) {
                            sub_srt_va = static_cast<std::uint64_t>(stage_ud[u_idx]) |
                                         (static_cast<std::uint64_t>(stage_ud[u_idx + 1u]) << 32u);
                        }
                        const std::size_t req_off = static_cast<std::size_t>(srt_dword_offset) * 4u;
                        if (sub_srt_va != 0ULL && sub_srt_va == root_srt_ptr &&
                            srt_bytes != nullptr && req_off + 32u <= srt_len) {
                            // El puntero UD coincide con el SRT raiz ya capturado en el snapshot inmutable.
                            use_root_snap = true;
                        }
                    } else if (parent_mode == 2u) {
                        const std::size_t u_idx = static_cast<std::size_t>((parent_srt_dword >> 16) & 0xFF);
                        const std::uint64_t p_off_b = static_cast<std::uint64_t>(parent_srt_dword & 0xFFFF) * 4ULL;
                        if (stage_ud != nullptr && u_idx + 1u < stage_ud_len) {
                            const std::uint64_t ud_va = static_cast<std::uint64_t>(stage_ud[u_idx]) |
                                                        (static_cast<std::uint64_t>(stage_ud[u_idx + 1u]) << 32u);
                            if (ud_va != 0ULL && ud_va == root_srt_ptr &&
                                srt_bytes != nullptr && p_off_b + 8ULL <= srt_len) {
                                std::memcpy(&sub_srt_va, srt_bytes + p_off_b, sizeof(sub_srt_va));
                            } else if (ud_va >= 0x10000ULL && (ud_va & 3ULL) == 0ULL && ud_va < 0x0001000000000000ULL) {
                                std::size_t cp = 0;
                                if (yotei_runtime_copy_guest_buffer_bytes(
                                        ud_va + p_off_b, 8ULL, reinterpret_cast<std::uint8_t*>(&sub_srt_va), 8u, &cp) !=
                                        YoteiStatus::Ok ||
                                    cp < 8u) {
                                    sub_srt_va = 0;
                                }
                            }
                        }
                    }
                    if (!use_root_snap) {
                        bool resolved_sub = false;
                        if (sub_srt_va >= 0x10000ULL && (sub_srt_va & 3ULL) == 0ULL && sub_srt_va < 0x0001000000000000ULL) {
                            const std::uint64_t desc_va = sub_srt_va + static_cast<std::uint64_t>(srt_dword_offset) * 4ULL;
                            std::size_t cp = 0;
                            if (yotei_runtime_copy_guest_buffer_bytes(
                                    desc_va, 32ULL, sub_tsharp_bytes.data(), 32u, &cp) == YoteiStatus::Ok &&
                                cp >= 32u) {
                                std::uint64_t chk_addr = 0;
                                std::uint32_t chk_w = 0, chk_h = 0, chk_d = 0;
                                std::uint8_t chk_type = 0;
                                const YoteiStatus cst = yotei_runtime_peek_srt_bytes_tsharp_ext(
                                    sub_tsharp_bytes.data(), 32u, 0,
                                    &chk_addr, &chk_w, &chk_h, &chk_d, &chk_type);
                                if (cst == YoteiStatus::Ok && chk_type == 10u) {
                                    out_bind.addr = 0;
                                    return;
                                }
                                if (cst == YoteiStatus::Ok &&
                                    chk_addr >= 0x10000ULL && chk_w >= 1u && chk_h >= 1u) {
                                    srt_bytes = sub_tsharp_bytes.data();
                                    srt_len = 32u;
                                    srt_dword_offset = 0;
                                    resolved_sub = true;
                                }
                            }
                        }
                        if (!resolved_sub) {
                            // Si el puntero sub-SRT (en SRT o UD) fue reciclado en el anillo dinamico,
                            // caer siempre al fallback PM4 submit-time (`ev.tsharp_addrs[t]`).
                            srt_bytes = nullptr;
                            srt_len = 0;
                        }
                    }
                }
                if (srt_bytes != nullptr && srt_len >= 32 && srt_dword_offset >= 0) {
                    const std::size_t off_bytes = static_cast<std::size_t>(srt_dword_offset) * 4u;
                    if (off_bytes + 32u <= srt_len) {
                        std::uint64_t exact_addr = 0;
                        std::uint32_t exact_w = 0;
                        std::uint32_t exact_h = 0;
                        std::uint32_t exact_d = 0;
                        std::uint8_t exact_type = 0;
                        const YoteiStatus pst = yotei_runtime_peek_srt_bytes_tsharp_ext(
                            srt_bytes, srt_len, srt_dword_offset,
                            &exact_addr, &exact_w, &exact_h, &exact_d, &exact_type);
                        if (pst == YoteiStatus::Ok && exact_type == 10u) {
                            // Fase 31: no contaminar `tex_slots` 2D con un descriptor `SQ_RSRC_IMG_3D`.
                            out_bind.addr = 0;
                            return;
                        }
                        if (pst == YoteiStatus::Ok &&
                            exact_addr >= 0x10000ULL && exact_w >= 1u && exact_h >= 1u) {
                            taddr = exact_addr;
                            tw = exact_w;
                            th = exact_h;
                            use_exact_srt = true;
                        } else {
                            // Descriptor exacto dentro del snapshot SRT pero invalido/nulo: no caer a fallback aleatorio.
                            out_bind.addr = 0;
                            return;
                        }
                    }
                }
                bool is_excluded = false;
                if (exclude_vas != nullptr) {
                    for (std::size_t ex = 0; ex < exclude_count; ++ex) {
                        if (exclude_vas[ex] != 0 && exclude_vas[ex] == taddr) {
                            is_excluded = true;
                            break;
                        }
                    }
                }
                out_bind.addr = taddr;
                out_bind.req_w = use_exact_srt ? std::min(tw, 3840u) : 0u;
                out_bind.req_h = use_exact_srt ? std::min(th, 2160u) : 0u;
                if (use_exact_srt && tw >= 1u && tw <= 4u && th >= 1u && th <= 4u) {
                    std::uint16_t small_fmt = 0;
                    std::uint16_t small_dst_sel = 0;
                    if (yotei_runtime_peek_srt_bytes_tsharp_format(
                            srt_bytes, srt_len, srt_dword_offset, &small_fmt, &small_dst_sel) == YoteiStatus::Ok) {
                        out_bind.tsharp_fmt = small_fmt;
                        out_bind.dst_sel = small_dst_sel;
                    }
                }
                if (taddr < 0x10000ULL || is_excluded || tw < 1u || th < 1u) {
                    return;
                }
                if (st->swapchain != nullptr && st->swapchain->has_cb0_surface(taddr)) {
                    return;
                }
                if (const auto tit = st->tick_tex_map.find(taddr); tit != st->tick_tex_map.end()) {
                    const auto& cs = tit->second;
                    if (cs.gpu_hd_hit) {
                        out_bind.hash = cs.hash;
                        out_bind.vk_format = cs.vk_format;
                        out_bind.dst_sel = cs.dst_sel;
                        return;
                    }
                    if (cs.rgba != nullptr) {
                        if (!use_exact_srt || cs.attempted_exact || cs.vk_format != VK_FORMAT_UNDEFINED) {
                            out_bind.rgba = cs.rgba;
                            out_bind.rgba_w = cs.w;
                            out_bind.rgba_h = cs.h;
                            out_bind.hash = cs.hash;
                            out_bind.vk_format = cs.vk_format;
                            out_bind.dst_sel = cs.dst_sel;
                            out_bind.raw_bytes_len = cs.raw_bytes_len;
                            return;
                        }
                    } else if (cs.attempted_exact || !use_exact_srt) {
                        return;
                    }
                }
                // Fase 30: fast-path TTL (350 ms) para texturas estaticas BCn/HD ya confirmadas en GPU
                // (`hd_tex_cache_`, nunca superficies `cb0_surface_cache_`), evitando re-hashear RAM por FFI.
                if (use_exact_srt && st->swapchain != nullptr) {
                    if (const auto hit = st->hd_tex_hash_cache.find(taddr); hit != st->hd_tex_hash_cache.end()) {
                        const auto& he = hit->second;
                        if (tick_tex_now_ms < he.expire_ms && he.w == tw && he.h == th &&
                            st->swapchain->has_hd_tex_surface(taddr, tw, th, he.hash, he.vk_format, he.dst_sel)) {
                            auto& cs = st->tick_tex_map[taddr];
                            cs.addr = taddr;
                            cs.hash = he.hash;
                            cs.vk_format = he.vk_format;
                            cs.dst_sel = he.dst_sel;
                            cs.attempted_exact = true;
                            cs.gpu_hd_hit = true;
                            out_bind.hash = he.hash;
                            out_bind.vk_format = he.vk_format;
                            out_bind.dst_sel = he.dst_sel;
                            return;
                        }
                    }
                }
                // Fase 28: ruta nativa Vulkan BCn (`BC6H` 0xB3/0xB4 y `BC7` 0xB5/0xB6) con detiling
                // por bloques 4x4 sin decodificacion CPU lossy (habilitada en draws y compute, >= 4x4).
                if (use_exact_srt && tw >= 4u && th >= 4u && tw <= 2048u && th <= 2048u &&
                    st->swapchain != nullptr && st->swapchain->texture_compression_bc_enabled()) {
                    std::uint16_t tsharp_fmt = 0;
                    std::uint16_t tsharp_dst_sel = 0;
                    if (yotei_runtime_peek_srt_bytes_tsharp_format(
                            srt_bytes, srt_len, srt_dword_offset, &tsharp_fmt, &tsharp_dst_sel) == YoteiStatus::Ok) {
                        const VkFormat bcn_vk_fmt = yotei::gpu::map_tsharp_bcn_to_vk_format(
                            tsharp_fmt, st->swapchain->cb_format_caps(), true);
                        if (bcn_vk_fmt != VK_FORMAT_UNDEFINED) {
                            std::uint64_t raw_hash = 0;
                            if (yotei_runtime_hash_srt_bytes_tsharp(
                                    srt_bytes, srt_len, srt_dword_offset, &raw_hash) == YoteiStatus::Ok &&
                                raw_hash != 0) {
                                if (st->swapchain->has_hd_tex_surface(
                                        taddr, tw, th, raw_hash, bcn_vk_fmt, tsharp_dst_sel)) {
                                    auto& cs = st->tick_tex_map[taddr];
                                    cs.addr = taddr;
                                    cs.hash = raw_hash;
                                    cs.vk_format = bcn_vk_fmt;
                                    cs.dst_sel = tsharp_dst_sel;
                                    cs.attempted_exact = true;
                                    cs.gpu_hd_hit = true;
                                    cache_hd_hash_hit(taddr, tw, th, raw_hash, bcn_vk_fmt, tsharp_dst_sel);
                                    out_bind.hash = raw_hash;
                                    out_bind.vk_format = bcn_vk_fmt;
                                    out_bind.dst_sel = tsharp_dst_sel;
                                    return;
                                }
                                if (bcn_decoded_this_tick < LiveBridgeState::kMaxBatchBcn) {
                                    if (is_neg_tex_cached(taddr, true)) {
                                        return;
                                    }
                                    const std::uint32_t bcn_blk_bytes = yotei::gpu::vk_format_bcn_block_bytes(bcn_vk_fmt);
                                    const std::size_t bcn_bytes =
                                        static_cast<std::size_t>((tw + 3u) / 4u) *
                                        static_cast<std::size_t>((th + 3u) / 4u) * static_cast<std::size_t>(bcn_blk_bytes);
                                    auto& bcn_buf = st->batch_bcn_bufs[bcn_decoded_this_tick];
                                    if (bcn_buf.size() < bcn_bytes) {
                                        bcn_buf.resize(bcn_bytes, 0u);
                                    }
                                    YoteiTSharpBcnInfo binfo{};
                                    const YoteiStatus b_st = yotei_runtime_copy_srt_bytes_tsharp_bcn(
                                        srt_bytes,
                                        srt_len,
                                        srt_dword_offset,
                                        bcn_buf.data(),
                                        bcn_bytes,
                                        &binfo);
                                    if (b_st == YoteiStatus::Ok) {
                                        if (binfo.has_nonzero_blocks) {
                                            st->neg_tex_cache.erase(taddr);
                                            auto& cs = st->tick_tex_map[taddr];
                                            cs.addr = binfo.base_addr;
                                            cs.rgba = bcn_buf.data();
                                            cs.w = binfo.width;
                                            cs.h = binfo.height;
                                            cs.hash = raw_hash;
                                            cs.vk_format = bcn_vk_fmt;
                                            cs.dst_sel = binfo.dst_sel;
                                            cs.raw_bytes_len = bcn_bytes;
                                            cs.attempted_exact = true;
                                            cs.gpu_hd_hit = false;
                                            out_bind.rgba = bcn_buf.data();
                                            out_bind.rgba_w = binfo.width;
                                            out_bind.rgba_h = binfo.height;
                                            out_bind.addr = binfo.base_addr;
                                            out_bind.hash = raw_hash;
                                            out_bind.vk_format = bcn_vk_fmt;
                                            out_bind.dst_sel = binfo.dst_sel;
                                            out_bind.raw_bytes_len = bcn_bytes;
                                            ++bcn_decoded_this_tick;
                                            return;
                                        }
                                        mark_neg_tex_cached(taddr, true);
                                        return;
                                    }
                                } else {
                                    return;
                                }
                            }
                        }
                    }
                }
                // Fase 26 B3 / Fase 29: ruta persistente `hd_tex_cache_` para texturas `use_exact_srt`
                // (`<=2048x2048`, draws y compute). Valida por hash crudo rapido si ya reside en GPU;
                // si falta, decodifica como maximo 1 atlas grande (`>256`) en `hd_tsharp_buf` o usa
                // `batch_draw_tsharp[tex_used]` para texturas `<=256x256` sin re-decodificar en ticks futuros.
                const bool is_large_hd = (tw > LiveBridgeState::kTSharpW || th > LiveBridgeState::kTSharpH);
                const bool want_hd = use_exact_srt &&
                                     (!is_dispatch || !is_large_hd) &&
                                     tw <= 2048u && th <= 2048u &&
                                     st->swapchain != nullptr;
                if (want_hd) {
                    std::uint64_t raw_hash = 0;
                    if (yotei_runtime_hash_srt_bytes_tsharp(srt_bytes, srt_len, srt_dword_offset, &raw_hash) == YoteiStatus::Ok &&
                        raw_hash != 0) {
                        if (st->swapchain->has_hd_tex_surface(taddr, tw, th, raw_hash, VK_FORMAT_R8G8B8A8_UNORM, 0u)) {
                            auto& cs = st->tick_tex_map[taddr];
                            cs.addr = taddr;
                            cs.hash = raw_hash;
                            cs.vk_format = VK_FORMAT_R8G8B8A8_UNORM;
                            cs.attempted_exact = true;
                            cs.gpu_hd_hit = true;
                            if (is_large_hd) {
                                cache_hd_hash_hit(taddr, tw, th, raw_hash, VK_FORMAT_R8G8B8A8_UNORM, 0u);
                            }
                            out_bind.hash = raw_hash;
                            out_bind.vk_format = VK_FORMAT_R8G8B8A8_UNORM;
                            return;
                        }
                        const std::uint32_t small_tex_cap = is_dispatch
                            ? (LiveBridgeState::kMaxBatchTex - 8u)
                            : LiveBridgeState::kMaxBatchTex;
                        const bool can_decode_hd = is_large_hd
                            ? (hd_decoded_this_tick == 0u)
                            : (tex_used < small_tex_cap);
                        if (can_decode_hd) {
                            if (is_neg_tex_cached(taddr, true)) {
                                return;
                            }
                            const std::size_t hd_bytes = static_cast<std::size_t>(tw) * th * 4u;
                            std::uint8_t* dst_rgba_ptr = nullptr;
                            if (is_large_hd) {
                                if (st->hd_tsharp_buf.size() < hd_bytes) {
                                    st->hd_tsharp_buf.resize(hd_bytes, 0u);
                                }
                                dst_rgba_ptr = st->hd_tsharp_buf.data();
                            } else {
                                dst_rgba_ptr = st->batch_draw_tsharp[tex_used].data();
                            }
                            YoteiTSharpDecodedInfo hd_info{};
                            const YoteiStatus hd_st = yotei_runtime_copy_srt_bytes_tsharp_rgba8(
                                srt_bytes,
                                srt_len,
                                srt_dword_offset,
                                dst_rgba_ptr,
                                tw,
                                th,
                                &hd_info);
                            if (hd_st == YoteiStatus::Ok && hd_info.has_nonzero_pixels) {
                                st->neg_tex_cache.erase(taddr);
                                auto& cs = st->tick_tex_map[taddr];
                                cs.addr = hd_info.base_addr;
                                cs.rgba = dst_rgba_ptr;
                                cs.w = tw;
                                cs.h = th;
                                cs.hash = raw_hash;
                                cs.vk_format = VK_FORMAT_R8G8B8A8_UNORM;
                                cs.attempted_exact = true;
                                cs.gpu_hd_hit = false;
                                out_bind.rgba = dst_rgba_ptr;
                                out_bind.rgba_w = tw;
                                out_bind.rgba_h = th;
                                out_bind.addr = hd_info.base_addr;
                                out_bind.hash = raw_hash;
                                out_bind.vk_format = VK_FORMAT_R8G8B8A8_UNORM;
                                st->last_tsharp_info = hd_info;
                                st->has_valid_tsharp = true;
                                if (is_large_hd) {
                                    ++hd_decoded_this_tick;
                                } else {
                                    ++tex_used;
                                }
                                return;
                            }
                            mark_neg_tex_cached(taddr, true);
                            return;
                        } else {
                            return;
                        }
                    }
                }
                if (!use_exact_srt && st->swapchain != nullptr && st->swapchain->has_hd_tex_va(taddr)) {
                    auto& cs = st->tick_tex_map[taddr];
                    cs.addr = taddr;
                    cs.rgba = nullptr;
                    cs.hash = 0;
                    cs.vk_format = VK_FORMAT_UNDEFINED;
                    cs.dst_sel = 0;
                    cs.gpu_hd_hit = true;
                    return;
                }
                // Fase 26 B3: reservar 8 slots de `kMaxBatchTex = 24` para draws, evitando que
                // dispatches posteriores del mismo lote dejen `STALE_UNBOUND` a texturas UI (`0x90228a0000`).
                const std::uint32_t tex_cap = is_dispatch
                    ? (LiveBridgeState::kMaxBatchTex - 8u)
                    : LiveBridgeState::kMaxBatchTex;
                if (tex_used >= tex_cap) {
                    return;
                }
                // Fase 19/30: consultar cache negativo O(1) persistente entre ticks antes de decodificar.
                if (is_neg_tex_cached(taddr, use_exact_srt)) {
                    return;
                }
                YoteiTSharpDecodedInfo dinfo{};
                auto& cache_slot = st->tick_tex_map[taddr];
                cache_slot.addr = taddr;
                cache_slot.attempted_exact = cache_slot.attempted_exact || use_exact_srt;
                const YoteiStatus copy_st = use_exact_srt
                    ? yotei_runtime_copy_srt_bytes_tsharp_rgba8(
                          srt_bytes,
                          srt_len,
                          srt_dword_offset,
                          st->batch_draw_tsharp[tex_used].data(),
                          LiveBridgeState::kTSharpW,
                          LiveBridgeState::kTSharpH,
                          &dinfo)
                    : yotei_runtime_copy_event_tsharp_slot_rgba8(
                          rt,
                          event_seq,
                          is_dispatch,
                          slot_idx,
                          st->batch_draw_tsharp[tex_used].data(),
                          LiveBridgeState::kTSharpW,
                          LiveBridgeState::kTSharpH,
                          &dinfo);
                if (copy_st == YoteiStatus::Ok && dinfo.has_nonzero_pixels) {
                    st->neg_tex_cache.erase(taddr);
                    cache_slot.rgba = st->batch_draw_tsharp[tex_used].data();
                    cache_slot.w = LiveBridgeState::kTSharpW;
                    cache_slot.h = LiveBridgeState::kTSharpH;
                    cache_slot.hash = dinfo.fnv64;
                    out_bind.rgba = cache_slot.rgba;
                    out_bind.rgba_w = LiveBridgeState::kTSharpW;
                    out_bind.rgba_h = LiveBridgeState::kTSharpH;
                    out_bind.addr = dinfo.base_addr;
                    out_bind.hash = dinfo.fnv64;
                    st->last_tsharp_info = dinfo;
                    st->has_valid_tsharp = true;
                    ++tex_used;
                } else {
                    mark_neg_tex_cached(taddr, use_exact_srt);
                }
            };

            // Fase 24 (Bloque 1): drenar las 3 colas PM4 (`dispatch` + snapshots, `gds`, `draw`)
            // bajo un unico lock con corte coherente `cutoff_op_seq` antes de compilar shaders o
            // decodificar `T#`.
            auto& drained_disps = st->drained_disps_buf;
            auto& disp_srt_lens = st->disp_srt_lens_buf;
            auto& disp_vsharp_lens = st->disp_vsharp_lens_buf;
            auto& disp_snap_ok = st->disp_snap_ok_buf;
            auto& drained_gds = st->drained_gds_buf;
            auto& drained_draws = st->drained_draws_buf;
            std::uint32_t d_count = 0;
            std::uint32_t g_count = 0;
            std::uint32_t dr_count = 0;
            bool batch_flip_reached = false;
            std::uint64_t batch_flip_fb_va = 0;
            if (have_pm4 && (pm4.dispatch_count > st->last_pm4_dispatch_seq ||
                             pm4.draw_count > st->last_pm4_draw_seq ||
                             (pm4.dma_fill_pkts + pm4.dma_copy_pkts) > st->last_pm4_dma_total ||
                             st->pm4_batch_has_more)) {
                if (st->has_valid_video_rgba && !st->has_valid_guest_rgba) {
                    std::uint64_t adv_d = st->last_pm4_dispatch_seq;
                    std::uint64_t adv_g = st->last_pm4_gds_op_seq;
                    std::uint64_t adv_dr = st->last_pm4_draw_seq;
                    std::uint64_t adv_dma = st->last_pm4_dma_total;
                    if (yotei_runtime_pm4_advance_all_drained(
                            rt, &adv_d, &adv_g, &adv_dr, &adv_dma) == YoteiStatus::Ok) {
                        st->last_pm4_dispatch_seq = adv_d;
                        st->last_pm4_gds_op_seq = adv_g;
                        st->last_pm4_draw_seq = adv_dr;
                        st->last_pm4_dma_total = adv_dma;
                    }
                    st->pm4_batch_has_more = false;
                } else {
                std::fill(disp_srt_lens.begin(), disp_srt_lens.end(), 0u);
                std::fill(disp_vsharp_lens.begin(), disp_vsharp_lens.end(), 0u);
                std::fill(disp_snap_ok.begin(), disp_snap_ok.end(), std::uint8_t{0});
                std::fill(st->draw_srt_lens_buf.begin(), st->draw_srt_lens_buf.end(), 0u);
                std::fill(st->draw_vsharp_lens_buf.begin(), st->draw_vsharp_lens_buf.end(), 0u);
                std::fill(st->draw_vs_vsharp_lens_buf.begin(), st->draw_vs_vsharp_lens_buf.end(), 0u);
                std::fill(st->draw_index_lens_buf.begin(), st->draw_index_lens_buf.end(), 0u);
                std::fill(st->draw_extra_lens_buf.begin(), st->draw_extra_lens_buf.end(), 0u);
                std::fill(st->draw_vs_srt_vb_vas_buf.begin(), st->draw_vs_srt_vb_vas_buf.end(), 0u);
                std::fill(st->draw_vs_srt_vb_lens_buf.begin(), st->draw_vs_srt_vb_lens_buf.end(), 0u);
                std::fill(st->draw_snap_ok_buf.begin(), st->draw_snap_ok_buf.end(), std::uint8_t{0});
                YoteiPm4DrainBatchBuffers batch_req{};
                batch_req.after_dispatch_seq = st->last_pm4_dispatch_seq;
                batch_req.after_gds_op_seq = st->last_pm4_gds_op_seq;
                batch_req.after_draw_seq = st->last_pm4_draw_seq;
                batch_req.out_dispatches = drained_disps.data();
                batch_req.max_dispatches = static_cast<std::uint32_t>(drained_disps.size());
                batch_req.dst_disp_srt_flat = st->batch_disp_smem_flat.data();
                batch_req.disp_srt_stride = LiveBridgeState::kMaxSmemBytes;
                batch_req.out_disp_srt_lens = disp_srt_lens.data();
                batch_req.dst_disp_vsharp_flat = st->batch_disp_vsharp_flat.data();
                batch_req.disp_vsharp_stride = LiveBridgeState::kMaxVSharpPayload;
                batch_req.out_disp_vsharp_lens = disp_vsharp_lens.data();
                batch_req.out_disp_snap_ok = disp_snap_ok.data();
                batch_req.out_gds_ops = drained_gds.data();
                batch_req.max_gds_ops = static_cast<std::uint32_t>(drained_gds.size());
                batch_req.out_draws = drained_draws.data();
                batch_req.max_draws = static_cast<std::uint32_t>(drained_draws.size());
                batch_req.dst_draw_srt_flat = st->batch_draw_smem_flat.data();
                batch_req.draw_srt_stride = LiveBridgeState::kMaxSmemBytes;
                batch_req.out_draw_srt_lens = st->draw_srt_lens_buf.data();
                batch_req.dst_draw_vsharp_flat = st->batch_draw_vsharp_flat.data();
                batch_req.draw_vsharp_stride = LiveBridgeState::kMaxVSharpPayload;
                batch_req.out_draw_vsharp_lens = st->draw_vsharp_lens_buf.data();
                batch_req.dst_draw_vs_vsharps_flat = st->batch_draw_vs_vsharps_flat.data();
                batch_req.draw_vs_vsharp_stride = LiveBridgeState::kMaxVSharpPayload;
                batch_req.out_draw_vs_vsharp_lens = st->draw_vs_vsharp_lens_buf.data();
                batch_req.dst_draw_index_flat = st->batch_draw_index_flat.data();
                batch_req.draw_index_stride = LiveBridgeState::kMaxIndexPayload;
                batch_req.out_draw_index_lens = st->draw_index_lens_buf.data();
                batch_req.dst_draw_extra_flat = st->batch_draw_extra_flat.data();
                batch_req.draw_extra_stride = LiveBridgeState::kMaxDrawExtraSnap;
                batch_req.out_draw_extra_lens = st->draw_extra_lens_buf.data();
                batch_req.dst_draw_vs_srt_vb_flat = st->batch_draw_vs_srt_vb_flat.data();
                batch_req.draw_vs_srt_vb_stride = LiveBridgeState::kMaxVsSrtVbSnap;
                batch_req.out_draw_vs_srt_vb_vas = st->draw_vs_srt_vb_vas_buf.data();
                batch_req.out_draw_vs_srt_vb_lens = st->draw_vs_srt_vb_lens_buf.data();
                batch_req.out_draw_snap_ok = st->draw_snap_ok_buf.data();
                YoteiPm4DrainBatchResult batch_res{};
                const YoteiStatus drain_st = yotei_runtime_pm4_drain_batch(rt, &batch_req, &batch_res);
                if (drain_st == YoteiStatus::Ok) {
                    st->last_pm4_dispatch_seq = batch_res.last_dispatch_seq;
                    st->last_pm4_gds_op_seq = batch_res.last_gds_op_seq;
                    st->last_pm4_draw_seq = batch_res.last_draw_seq;
                    st->disp_snap_misses += batch_res.disp_snap_misses;
                    st->draw_snap_misses += batch_res.draw_snap_misses;
                    st->pm4_batch_has_more = batch_res.has_more;
                    batch_flip_reached = batch_res.flip_reached;
                    batch_flip_fb_va = batch_res.flip_fb_va;
                    if (batch_res.flip_reached) {
                        st->seen_pm4_flip_marker = true;
                    }
                    if (!batch_res.has_more) {
                        st->last_pm4_dma_total = batch_res.dma_total_pkts;
                    }
                    d_count = batch_res.dispatch_count;
                    g_count = batch_res.gds_count;
                    dr_count = batch_res.draw_count;
                    if (g_count > 0) {
                        for (std::uint32_t i = 0; i < g_count; ++i) {
                            const auto& op = drained_gds[i];
                            yotei::gpu::GuestFramePresentData::GuestGdsOpCmd gcmd{};
                            gcmd.op_seq = op.op_seq;
                            gcmd.kind = op.kind;
                            gcmd.flags = op.flags;
                            gcmd.src_gds_off = op.src_gds_off;
                            gcmd.dst_gds_off = op.dst_gds_off;
                            gcmd.src_mem_va = op.src_mem_va;
                            gcmd.mem_va = op.mem_va;
                            gcmd.size_bytes = op.size_bytes;
                            gcmd.fill_value = op.fill_value;
                            gcmd.inline_len = op.inline_len;
                            std::memcpy(gcmd.inline_data.data(), op.inline_data, sizeof(gcmd.inline_data));
                            st->batch_gds_ops.push_back(gcmd);
                        }
                        frame.pm4_gds_ops = st->batch_gds_ops.data();
                        frame.pm4_gds_ops_count = st->batch_gds_ops.size();
                    }
                }
                }
            }

            if (d_count > 0) {
                {
                    for (std::uint32_t i = 0; i < d_count; ++i) {
                        if ((i & 31u) == 31u && st->window != nullptr) {
                            st->window->poll_events();
                        }
                        const auto& ev = drained_disps[i];
                        yotei::gpu::GuestFramePresentData::GuestDispatchCmd cmd_item{};
                        cmd_item.op_seq = ev.op_seq;
                        cmd_item.indirect_addr = ev.indirect_addr;
                        cmd_item.is_indirect = ev.is_indirect;
                        for (std::size_t k = 0; k < 4; ++k) {
                            cmd_item.user_data_head[k] = ev.user_data_head[k];
                        }
                        cmd_item.trace_seq = ev.dispatch_seq;
                        cmd_item.cs_va = ev.cs_pgm;
                        cmd_item.srt_va = ev.cs_srt_ptr;
                        cmd_item.groups_x = ev.groups_x;
                        cmd_item.groups_y = ev.groups_y;
                        cmd_item.groups_z = ev.groups_z;
                        cmd_item.threads_x = ev.threads_x;
                        cmd_item.threads_y = ev.threads_y;
                        cmd_item.threads_z = ev.threads_z;
                        bool cs_writes_uav = false;
                        std::uint8_t cs_sampled_slots = 0;
                        std::array<std::int32_t, 16> cs_srt_dwords{
                            -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1};
                        std::array<std::int32_t, 16> cs_srt_parent_dwords{
                            -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1};
                        std::array<std::uint8_t, 16> cs_srt_parent_is_ud{};
                        std::uint8_t cs_uav_slots = 0;
                        std::array<std::int32_t, 8> cs_uav_srt_dwords{-1, -1, -1, -1, -1, -1, -1, -1};
                        std::uint8_t cs_sampled3d_slots = 0;
                        std::array<std::int32_t, 4> cs_srt3d_dwords{-1, -1, -1, -1};
                        bool cs_writes_uav3d = false;
                        std::uint8_t cs_uav3d_slots = 0;
                        std::array<std::int32_t, 4> cs_uav3d_srt_dwords{-1, -1, -1, -1};
                        yotei::gpu::LiftedSsboMeta cs_ssbo_meta{};
                        std::array<std::int32_t, 16> cs_ind_smem_srt_dwords{
                            -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1};
                        std::array<std::int32_t, 16> cs_ind_smem_byte_offsets{};
                        if (st->overlay != nullptr && ev.cs_pgm != 0) {
                            const std::uint64_t prev_cs = st->overlay->guest_cs_pipelines_compiled();
                            cmd_item.pipeline = st->overlay->get_or_compile_guest_compute(
                                rt,
                                ev.cs_pgm,
                                ev.threads_x,
                                ev.threads_y,
                                ev.threads_z,
                                ev.compute_pgm_rsrc2,
                                &cs_writes_uav,
                                &cs_sampled_slots,
                                cs_srt_dwords.data(),
                                &cs_uav_slots,
                                cs_uav_srt_dwords.data(),
                                &cs_sampled3d_slots,
                                cs_srt3d_dwords.data(),
                                &cs_writes_uav3d,
                                &cs_uav3d_slots,
                                cs_uav3d_srt_dwords.data(),
                                &cs_ssbo_meta,
                                cs_ind_smem_srt_dwords.data(),
                                cs_ind_smem_byte_offsets.data(),
                                cs_srt_parent_dwords.data(),
                                cs_srt_parent_is_ud.data());
                            if (st->overlay->guest_cs_pipelines_compiled() != prev_cs) {
                                if (st->window != nullptr) {
                                    st->window->poll_events();
                                }
                                static std::uint32_t cs_pipe_yield_ctr = 0u;
                                if ((++cs_pipe_yield_ctr & 3u) == 0u) {
                                    Sleep(1);
                                }
                            }
                        }
                        // Fase 19/20: snapshot inmutable SRT/V# ya copiado bajo el mismo lock que el drenaje.
                        const std::size_t slen = disp_srt_lens[i];
                        const std::size_t vlen = disp_vsharp_lens[i];
                        const bool has_disp_snap = (disp_snap_ok[i] != 0);
                        std::uint8_t* disp_srt_buf =
                            st->batch_disp_smem_flat.data() + static_cast<std::size_t>(i) * LiveBridgeState::kMaxSmemBytes;
                        std::uint8_t* disp_vsharp_buf =
                            st->batch_disp_vsharp_flat.data() + static_cast<std::size_t>(i) * LiveBridgeState::kMaxVSharpPayload;
                        const std::uint8_t* disp_srt_bytes =
                            (has_disp_snap && slen >= 32) ? disp_srt_buf : nullptr;
                        // Fase 19 (ABI v18): resolver hasta 4 imagenes UAV 3D (`image3D[4]` RGBA16F)
                        // en Set 0 binding 6 y hasta 4 texturas 3D (`sampler3D[4]`) en binding 5.
                        if (cs_writes_uav3d && disp_srt_bytes != nullptr) {
                            const std::uint32_t u3_cap = std::min<std::uint32_t>(
                                static_cast<std::uint32_t>(cs_uav3d_slots),
                                yotei::gpu::GuestFramePresentData::kMaxUav3DImageSlots);
                            std::uint32_t active_u3 = 0u;
                            for (std::uint32_t u = 0; u < u3_cap; ++u) {
                                if (cs_uav3d_srt_dwords[u] < 0) {
                                    continue;
                                }
                                std::uint64_t uaddr = 0;
                                std::uint32_t uw = 0, uh = 0, ud = 0;
                                std::uint8_t img_type = 0;
                                if (yotei_runtime_peek_srt_bytes_tsharp_ext(
                                        disp_srt_bytes, slen, cs_uav3d_srt_dwords[u],
                                        &uaddr, &uw, &uh, &ud, &img_type) == YoteiStatus::Ok &&
                                    uaddr >= 0x10000ULL && uw >= 1u && uh >= 1u && ud >= 1u) {
                                    cmd_item.uav3d_addrs[u] = uaddr;
                                    cmd_item.uav3d_widths[u] = uw;
                                    cmd_item.uav3d_heights[u] = uh;
                                    cmd_item.uav3d_depths[u] = ud;
                                    active_u3 = u + 1u;
                                }
                            }
                            cmd_item.uav3d_slot_count = active_u3;
                        }
                        if (cs_sampled3d_slots > 0 && disp_srt_bytes != nullptr) {
                            const std::uint32_t t3_cap = std::min<std::uint32_t>(
                                static_cast<std::uint32_t>(cs_sampled3d_slots),
                                yotei::gpu::GuestFramePresentData::kMaxSampledTex3DSlots);
                            std::uint32_t active_t3 = 0u;
                            for (std::uint32_t t = 0; t < t3_cap; ++t) {
                                if (cs_srt3d_dwords[t] < 0) {
                                    continue;
                                }
                                std::uint64_t taddr = 0;
                                std::uint32_t tw = 0, th = 0, td = 0;
                                std::uint8_t img_type = 0;
                                if (yotei_runtime_peek_srt_bytes_tsharp_ext(
                                        disp_srt_bytes, slen, cs_srt3d_dwords[t],
                                        &taddr, &tw, &th, &td, &img_type) == YoteiStatus::Ok &&
                                    taddr >= 0x10000ULL) {
                                    cmd_item.tex3d_addrs[t] = taddr;
                                    active_t3 = t + 1u;
                                    queue_tex3d_upload(disp_srt_bytes, slen, cs_srt3d_dwords[t], taddr, tw, th, td, img_type);
                                }
                            }
                            cmd_item.tex3d_slot_count = active_t3;
                        }
                        // Fase 16/19/21 (ABI v10): resolver hasta 8 superficies UAV 2D en Set 0 binding 3 (`image2D[8]`)
                        // directamente desde `ev.cs_srt_ptr` + `cs_uav_srt_dwords[u]`. Para UAVs pequeños (<16x16, p. ej. 1x1
                        // auto-exposure), solo enlazarlos si la RAM del invitado en esa direccion sigue en cero.
                        auto is_small_uav_ram_zero = [](std::uint64_t addr, std::uint32_t w, std::uint32_t h) -> bool {
                            const std::uint64_t approx_bytes =
                                std::min<std::uint64_t>(4096u, static_cast<std::uint64_t>(w) * static_cast<std::uint64_t>(h) * 4u);
                            if (approx_bytes == 0u) {
                                return true;
                            }
                            std::array<std::uint8_t, 4096> probe{};
                            std::size_t copied = 0;
                            if (yotei_runtime_copy_guest_buffer_bytes(addr, approx_bytes, probe.data(), probe.size(), &copied) != YoteiStatus::Ok ||
                                copied == 0) {
                                return true;
                            }
                            for (std::size_t bi = 0; bi < copied; ++bi) {
                                if (probe[bi] != 0u) {
                                    return false;
                                }
                            }
                            return true;
                        };
                        if (cs_writes_uav) {
                            const std::uint32_t uav_cap = std::min<std::uint32_t>(
                                std::max<std::uint32_t>(1u, static_cast<std::uint32_t>(cs_uav_slots)),
                                yotei::gpu::GuestFramePresentData::kMaxUavImageSlots);
                            std::uint32_t active_uav_count = 0u;
                            for (std::uint32_t u = 0; u < uav_cap; ++u) {
                                std::uint64_t uaddr = 0;
                                std::uint32_t uw = 0;
                                std::uint32_t uh = 0;
                                std::uint16_t ufmt = 0;
                                if (disp_srt_bytes != nullptr && cs_uav_srt_dwords[u] >= 0) {
                                    std::uint64_t exact_addr = 0;
                                    std::uint32_t exact_w = 0;
                                    std::uint32_t exact_h = 0;
                                    std::uint32_t exact_d = 0;
                                    std::uint8_t exact_type = 0;
                                    if (yotei_runtime_peek_srt_bytes_tsharp_ext(
                                            disp_srt_bytes, slen, cs_uav_srt_dwords[u],
                                            &exact_addr, &exact_w, &exact_h, &exact_d, &exact_type) == YoteiStatus::Ok &&
                                        exact_addr >= 0x10000ULL && exact_w >= 1u && exact_h >= 1u) {
                                        // Fase 30: los UAVs pequenos (<16x16) con offset SRT exacto (p. ej. auto-exposure
                                        // `0x50091c0400`/`0x50091c0800`) se enlazan directamente; la guarda `BLK-040`
                                        // (`is_small_uav_ram_zero`) se mantiene unicamente para el fallback `primary_tsharp`.
                                        uaddr = exact_addr;
                                        uw = exact_w;
                                        uh = exact_h;
                                        std::uint16_t u_dst_sel = 0;
                                        if (yotei_runtime_peek_srt_bytes_tsharp_format(
                                                disp_srt_bytes, slen, cs_uav_srt_dwords[u],
                                                &ufmt, &u_dst_sel) != YoteiStatus::Ok) {
                                            ufmt = 0;
                                        }
                                    }
                                }
                                if (uaddr >= 0x10000ULL) {
                                    cmd_item.uav_addrs[u] = uaddr;
                                    cmd_item.uav_widths[u] = uw;
                                    cmd_item.uav_heights[u] = uh;
                                    cmd_item.uav_guest_formats[u] = ufmt;
                                    active_uav_count = u + 1u;
                                }
                            }
                            if (cmd_item.uav_addrs[0] == 0 && ev.primary_tsharp_addr >= 0x10000ULL &&
                                ev.primary_tsharp_width >= 1u && ev.primary_tsharp_height >= 1u) {
                                const bool prim_small = (ev.primary_tsharp_width < 16u || ev.primary_tsharp_height < 16u);
                                if (!prim_small || is_small_uav_ram_zero(ev.primary_tsharp_addr, ev.primary_tsharp_width, ev.primary_tsharp_height)) {
                                    bool already_bound = false;
                                    for (std::uint32_t u = 1; u < active_uav_count; ++u) {
                                        if (cmd_item.uav_addrs[u] == ev.primary_tsharp_addr) {
                                            already_bound = true;
                                            break;
                                        }
                                    }
                                    if (!already_bound) {
                                        cmd_item.uav_addrs[0] = ev.primary_tsharp_addr;
                                        cmd_item.uav_widths[0] = ev.primary_tsharp_width;
                                        cmd_item.uav_heights[0] = ev.primary_tsharp_height;
                                        std::uint16_t prim_fmt = 0u;
                                        const std::uint32_t ts_lim = std::min<std::uint32_t>(ev.tsharp_slot_count, 8u);
                                        for (std::uint32_t k = 0; k < ts_lim; ++k) {
                                            if (ev.tsharp_addrs[k] == ev.primary_tsharp_addr) {
                                                prim_fmt = ev.tsharp_formats[k];
                                                break;
                                            }
                                        }
                                        cmd_item.uav_guest_formats[0] = prim_fmt;
                                        if (active_uav_count == 0u) {
                                            active_uav_count = 1u;
                                        }
                                    }
                                }
                            }
                            cmd_item.uav_slot_count = active_uav_count;
                            for (std::uint32_t u = 0; u < active_uav_count; ++u) {
                                if (cmd_item.uav_addrs[u] != 0) {
                                    cmd_item.uav_addr = cmd_item.uav_addrs[u];
                                    cmd_item.uav_width = cmd_item.uav_widths[u];
                                    cmd_item.uav_height = cmd_item.uav_heights[u];
                                    break;
                                }
                            }
                        }
                        // Fase 17/18: poblar los slots `T#` que el Compute Shader muestrea/lee
                        // (`cs_sampled_slots`) emparejando cada slot por su offset exacto en la SRT.
                        const std::uint32_t cs_slot_cap = std::min<std::uint32_t>(
                            static_cast<std::uint32_t>(cs_sampled_slots),
                            yotei::gpu::GuestFramePresentData::kMaxSampledTexSlots);
                        cmd_item.tex_slot_count = (disp_srt_bytes != nullptr)
                            ? cs_slot_cap
                            : std::min(ev.tsharp_slot_count, cs_slot_cap);
                        for (std::uint32_t t = 0; t < cmd_item.tex_slot_count; ++t) {
                            const bool has_fb = (t < ev.tsharp_slot_count);
                            resolve_tsharp_slot(
                                ev.dispatch_seq,
                                true,
                                t,
                                disp_srt_bytes,
                                slen,
                                ev.cs_srt_ptr,
                                cs_srt_dwords[t],
                                cs_srt_parent_dwords[t],
                                cs_srt_parent_is_ud[t],
                                ev.cs_ud,
                                16u,
                                has_fb ? ev.tsharp_addrs[t] : 0ULL,
                                has_fb ? ev.tsharp_widths[t] : 0u,
                                has_fb ? ev.tsharp_heights[t] : 0u,
                                cmd_item.uav_addrs.data(),
                                cmd_item.uav_slot_count,
                                cmd_item.tex_slots[t]);
                        }
                        if (has_disp_snap && vlen > 0) {
                            cmd_item.vsharp_bytes = disp_vsharp_buf;
                            cmd_item.vsharp_bytes_len = vlen;
                        }
                        bool any_cs_ind_smem = false;
                        for (std::int32_t dw : cs_ind_smem_srt_dwords) {
                            if (dw != -1) {
                                any_cs_ind_smem = true;
                                break;
                            }
                        }
                        if (any_cs_ind_smem && LiveBridgeState::kMaxSmemBytes >= 2048u) {
                            const std::size_t valid_head = (disp_srt_bytes != nullptr) ? std::min<std::size_t>(slen, 1024u) : 0u;
                            std::array<std::uint8_t, 1024> cs_srt_copy{};
                            if (valid_head > 0) {
                                std::memcpy(cs_srt_copy.data(), disp_srt_bytes, valid_head);
                            }
                            if (valid_head < 2048u) {
                                std::memset(disp_srt_buf + valid_head, 0, 2048u - valid_head);
                            }
                            std::size_t out_cs_smem_len = valid_head;
                            if (yotei_runtime_fill_indirect_smem_table_from_bytes(
                                    valid_head > 0 ? cs_srt_copy.data() : nullptr,
                                    valid_head,
                                    ev.cs_ud,
                                    nullptr,
                                    0u,
                                    cs_ind_smem_srt_dwords.data(),
                                    cs_ind_smem_byte_offsets.data(),
                                    disp_srt_buf,
                                    LiveBridgeState::kMaxSmemBytes) == YoteiStatus::Ok) {
                                out_cs_smem_len = std::max<std::size_t>(out_cs_smem_len, 2048u);
                            }
                            if (out_cs_smem_len > 0) {
                                cmd_item.smem_bytes = disp_srt_buf;
                                cmd_item.smem_bytes_len = out_cs_smem_len;
                            }
                        } else if (has_disp_snap && slen > 0) {
                            cmd_item.smem_bytes = disp_srt_buf;
                            cmd_item.smem_bytes_len = slen;
                        }
                        // Fase 26/28 (ABI v26): resolver slots SSBO `Set 0 binding 7[0..7]` de Compute (SRT, inline UD y sub-SRT).
                        if (cs_ssbo_meta.ssbo_slot_count > 0) {
                            const std::uint32_t s_cap = std::min<std::uint32_t>(
                                static_cast<std::uint32_t>(cs_ssbo_meta.ssbo_slot_count),
                                yotei::gpu::GuestFramePresentData::kMaxSsboSlots);
                            std::uint32_t active_ssbo = 0u;
                            for (std::uint32_t k = 0; k < s_cap; ++k) {
                                const std::uint8_t kind = cs_ssbo_meta.ssbo_slot_kind[k];
                                YoteiVSharpInfo vinfo{};
                                bool resolved = false;
                                const std::int32_t a0 = cs_ssbo_meta.ssbo_slot_arg0[k];
                                if (kind == 1u && ((a0 >> 16) & 0xFF) == 0 && disp_srt_bytes != nullptr && a0 >= 0) {
                                    resolved = (yotei_runtime_peek_srt_bytes_vsharp(
                                        disp_srt_bytes, slen, a0, &vinfo) == YoteiStatus::Ok);
                                }
                                if (!resolved && (kind == 1u || kind == 2u || kind == 4u)) {
                                    resolved = (yotei_runtime_resolve_cs_ssbo_slot(
                                        ev.cs_ud,
                                        ev.cs_srt_ptr,
                                        kind,
                                        a0,
                                        cs_ssbo_meta.ssbo_slot_arg1[k],
                                        &vinfo) == YoteiStatus::Ok);
                                }
                                if (resolved && vinfo.base_addr >= 0x10000ULL) {
                                    auto& sb = cmd_item.ssbo_slots[k];
                                    sb.addr = vinfo.base_addr;
                                    sb.size = vinfo.byte_size;
                                    sb.stride = vinfo.stride;
                                    sb.format_code = vinfo.format_code;
                                    sb.attr_byte_off = vinfo.attr_byte_off;
                                    sb.is_write = ((cs_ssbo_meta.ssbo_write_mask >> k) & 1u) != 0u;
                                    sb.valid = true;
                                    active_ssbo = k + 1u;
                                }
                            }
                            cmd_item.ssbo_slot_count = active_ssbo;
                            cmd_item.ssbo_write_mask = cs_ssbo_meta.ssbo_write_mask;
                        }
                        st->batch_disp_cmds.push_back(cmd_item);
                        if (ev.vsharp_count > 0 || ev.tsharp_count > 0 || ev.ssharp_count > 0) {
                            frame.has_rdna2_descriptors = true;
                            frame.pm4_vsharp_count = ev.vsharp_count;
                            frame.pm4_tsharp_count = ev.tsharp_count;
                            frame.pm4_ssharp_count = ev.ssharp_count;
                            frame.pm4_vsharp_addr = ev.primary_vsharp_addr;
                            frame.pm4_vsharp_size = ev.primary_vsharp_size;
                            frame.pm4_tsharp_addr = ev.primary_tsharp_addr;
                            frame.pm4_tsharp_width = ev.primary_tsharp_width;
                            frame.pm4_tsharp_height = ev.primary_tsharp_height;
                        }
                    }
                    frame.execute_pm4_compute = true;
                    frame.pm4_dispatches = st->batch_disp_cmds.data();
                    frame.pm4_dispatches_count = st->batch_disp_cmds.size();
                }
            }
            if (dr_count > 0) {
                {
                    // Fase 23: pre-pass de formatos por VA en todo el lote unido con el formato
                    // residente en `cb0_surface_cache_` para evitar mismatch pipeline<->attachment.
                    std::unordered_map<std::uint64_t, VkFormat> batch_va_fmt;
                    std::unordered_map<std::uint64_t, VkFormat> batch_depth_fmt;
                    const yotei::gpu::CbFormatCaps fmt_caps =
                        (st->swapchain != nullptr) ? st->swapchain->cb_format_caps() : yotei::gpu::CbFormatCaps{};
                    for (std::uint32_t i = 0; i < dr_count; ++i) {
                        const auto& ev = drained_draws[i];
                        if (ev.vs_pgm == 0) {
                            continue;
                        }
                        {
                            const bool z_en = (ev.db_depth_control & 0x2u) != 0u;
                            const bool s_en = (ev.db_depth_control & 0x1u) != 0u;
                            const bool z_valid = (ev.db_z_info & 0x7u) != 0u;
                            const bool s_valid = (ev.db_stencil_info & 0x7u) != 0u;
                            const std::uint64_t dva = (ev.db_z_write_base >= 0x10000ULL) ? ev.db_z_write_base : ev.db_z_read_base;
                            if (dva >= 0x10000ULL && ((z_valid && z_en) || (s_valid && s_en))) {
                                const VkFormat cur_d = (st->swapchain != nullptr)
                                    ? st->swapchain->depth_surface_format_or_undefined(dva)
                                    : VK_FORMAT_UNDEFINED;
                                const VkFormat req_d =
                                    yotei::gpu::map_db_info_to_vk_format(ev.db_z_info, ev.db_stencil_info, fmt_caps);
                                auto& ddst = batch_depth_fmt[dva];
                                auto merge_d = [](VkFormat a, VkFormat b) noexcept -> VkFormat {
                                    if (a == VK_FORMAT_UNDEFINED) return b;
                                    if (b == VK_FORMAT_UNDEFINED) return a;
                                    if (yotei::gpu::vk_format_has_stencil(a)) return a;
                                    if (yotei::gpu::vk_format_has_stencil(b)) return b;
                                    return a;
                                };
                                ddst = merge_d(ddst, cur_d);
                                ddst = merge_d(ddst, req_d);
                            }
                        }
                        const bool dims_match =
                            (ev.cb0_width < 16u || ev.cb0_height < 16u) ||
                            (ev.cb0_width == pm4.last_cb0_width && ev.cb0_height == pm4.last_cb0_height);
                        const bool cb0_en =
                            ((ev.cb_target_mask & 0xFu) != 0u) &&
                            ((ev.cb_shader_mask & 0xFu) != 0u) &&
                            (((ev.cb_color_control >> 4u) & 7u) != 0u);
                        const std::uint64_t eff_cb0 = (ev.cb0_base != 0)
                            ? ev.cb0_base
                            : ((dims_match && cb0_en) ? pm4.last_cb0_base : 0);
                        if (ev.ps_pgm == 0 || ((ev.cb_color_control >> 4u) & 7u) == 0u) {
                            continue;
                        }
                        std::array<std::uint64_t, 8> bound_vas{};
                        for (std::uint8_t t = 0u; t < 8u; ++t) {
                            const bool t_on = ((ev.cb_target_mask >> (4u * t)) & 0xFu) != 0u;
                            const bool s_on = ((ev.cb_shader_mask >> (4u * t)) & 0xFu) != 0u;
                            const std::uint64_t va = (t == 0u)
                                ? ((ev.cb_bases[0] >= 0x10000ULL) ? ev.cb_bases[0] : eff_cb0)
                                : ev.cb_bases[t];
                            if (!t_on || !s_on || va < 0x10000ULL) {
                                continue;
                            }
                            bool dup_va = false;
                            for (std::uint8_t prev = 0u; prev < t; ++prev) {
                                if (bound_vas[prev] == va) {
                                    dup_va = true;
                                    break;
                                }
                            }
                            if (dup_va) {
                                continue;
                            }
                            bound_vas[t] = va;
                            const VkFormat cur_fmt = (st->swapchain != nullptr)
                                ? st->swapchain->surface_format_or_undefined(va)
                                : VK_FORMAT_UNDEFINED;
                            const VkFormat req_fmt =
                                yotei::gpu::map_cb_color_info_to_vk_format(ev.cb_infos[t], fmt_caps);
                            auto& dst = batch_va_fmt[va];
                            dst = yotei::gpu::join_surface_vk_format(dst, cur_fmt, fmt_caps);
                            dst = yotei::gpu::join_surface_vk_format(dst, req_fmt, fmt_caps);
                        }
                    }
                    st->batch_draw_cmds.reserve(dr_count);
                    for (std::uint32_t i = 0; i < dr_count; ++i) {
                        if ((i & 31u) == 31u && st->window != nullptr) {
                            st->window->poll_events();
                        }
                        const auto& ev = drained_draws[i];
                        yotei::gpu::GuestFramePresentData::GuestDrawCmd cmd_item{};
                        cmd_item.trace_seq = ev.draw_seq;
                        cmd_item.op_seq = ev.op_seq;
                        cmd_item.vs_va = ev.vs_pgm;
                        cmd_item.ps_va = ev.ps_pgm;
                        cmd_item.srt_va = (ev.ps_srt_ptr != 0) ? ev.ps_srt_ptr : ev.vs_srt_ptr;
                        cmd_item.blend_enable = ev.blend_enable;
                        cmd_item.blend_control = ev.cb0_blend_control;
                        std::array<std::uint32_t, 8> eff_blend_controls{};
                        for (std::uint8_t t = 0u; t < 8u; ++t) {
                            const bool bypass = (ev.cb_infos[t] & 0x10000u) != 0u;
                            eff_blend_controls[t] = bypass ? 0u : ev.cb_blend_controls[t];
                        }
                        cmd_item.blend_controls = eff_blend_controls;
                        std::memcpy(cmd_item.blend_constants, ev.cb_blend_constants, sizeof(cmd_item.blend_constants));
                        cmd_item.cull_mode = ev.cull_mode;
                        cmd_item.front_face_cw = ev.front_face_cw;
                        cmd_item.vport_y_flip = ev.vport_y_flip;
                        cmd_item.has_vport = ev.has_vport;
                        cmd_item.vport_xscale = ev.vport_xscale;
                        cmd_item.vport_xoffset = ev.vport_xoffset;
                        cmd_item.vport_yscale = ev.vport_yscale;
                        cmd_item.vport_yoffset = ev.vport_yoffset;
                        cmd_item.has_vport_z = ev.has_vport_z;
                        cmd_item.vport_zscale = ev.vport_zscale;
                        cmd_item.vport_zoffset = ev.vport_zoffset;
                        cmd_item.pa_clip_cntl = ev.pa_clip_cntl;
                        cmd_item.has_scissor = ev.has_scissor;
                        cmd_item.scissor_tl_x = ev.scissor_tl_x;
                        cmd_item.scissor_tl_y = ev.scissor_tl_y;
                        cmd_item.scissor_br_x = ev.scissor_br_x;
                        cmd_item.scissor_br_y = ev.scissor_br_y;
                        cmd_item.vertex_count = ev.count;
                        cmd_item.instance_count = ev.instance_count;
                        cmd_item.is_indexed = ev.is_indexed;
                        cmd_item.index_type = ev.index_type;
                        cmd_item.index_base = ev.index_base;
                        cmd_item.index_buffer_size = ev.index_buffer_size;
                        cmd_item.is_indirect = ev.is_indirect;
                        cmd_item.is_multi_indirect = ev.is_multi_indirect;
                        cmd_item.indirect_addr = ev.indirect_addr;
                        std::memcpy(cmd_item.indirect_args.data(), ev.indirect_args, sizeof(cmd_item.indirect_args));
                        cmd_item.indirect_draw_count = ev.indirect_draw_count;
                        cmd_item.indirect_stride = ev.indirect_stride;
                        cmd_item.indirect_count_indirect = ev.indirect_count_indirect;
                        cmd_item.indirect_count_addr = ev.indirect_count_addr;
                        cmd_item.primitive_type = ev.primitive_type;
                        const bool dims_match_last_cb0 =
                            (ev.cb0_width < 16u || ev.cb0_height < 16u) ||
                            (ev.cb0_width == pm4.last_cb0_width && ev.cb0_height == pm4.last_cb0_height);
                        const bool cb0_color_enabled =
                            ((ev.cb_target_mask & 0xFu) != 0u) &&
                            ((ev.cb_shader_mask & 0xFu) != 0u) &&
                            (((ev.cb_color_control >> 4u) & 7u) != 0u);
                        cmd_item.cb0_addr = (ev.cb0_base != 0)
                            ? ev.cb0_base
                            : ((dims_match_last_cb0 && cb0_color_enabled) ? pm4.last_cb0_base : 0);
                        cmd_item.cb0_width = (ev.cb0_width >= 16u) ? ev.cb0_width : pm4.last_cb0_width;
                        cmd_item.cb0_height = (ev.cb0_height >= 16u) ? ev.cb0_height : pm4.last_cb0_height;
                        // Fase 22 (Bloque 1/2): estado MRT `CB_COLOR0..7` / `DB_Z` y `CB_COLOR_CONTROL`.
                        std::memcpy(cmd_item.cb_bases.data(), ev.cb_bases, sizeof(cmd_item.cb_bases));
                        std::memcpy(cmd_item.cb_infos.data(), ev.cb_infos, sizeof(cmd_item.cb_infos));
                        std::memcpy(cmd_item.cb_widths.data(), ev.cb_widths, sizeof(cmd_item.cb_widths));
                        std::memcpy(cmd_item.cb_heights.data(), ev.cb_heights, sizeof(cmd_item.cb_heights));
                        cmd_item.cb_target_mask = ev.cb_target_mask;
                        cmd_item.cb_shader_mask = ev.cb_shader_mask;
                        cmd_item.cb_color_control = ev.cb_color_control;
                        std::uint8_t att_count = 0u;
                        std::uint8_t bound_mrt_mask = 0u;
                        std::array<VkFormat, 8> cb_vk_formats{};
                        cb_vk_formats.fill(VK_FORMAT_UNDEFINED);
                        if (ev.ps_pgm != 0 && ((ev.cb_color_control >> 4u) & 7u) != 0u) {
                            std::array<std::uint64_t, 8> bound_vas{};
                            for (std::uint8_t t = 0u; t < 8u; ++t) {
                                const bool t_on = ((ev.cb_target_mask >> (4u * t)) & 0xFu) != 0u;
                                const bool s_on = ((ev.cb_shader_mask >> (4u * t)) & 0xFu) != 0u;
                                const std::uint64_t va = (t == 0u)
                                    ? ((ev.cb_bases[0] >= 0x10000ULL) ? ev.cb_bases[0] : cmd_item.cb0_addr)
                                    : ev.cb_bases[t];
                                if (!t_on || !s_on || va < 0x10000ULL) {
                                    continue;
                                }
                                bool dup_va = false;
                                for (std::uint8_t prev = 0u; prev < t; ++prev) {
                                    if (bound_vas[prev] == va) {
                                        dup_va = true;
                                        break;
                                    }
                                }
                                if (dup_va) {
                                    continue;
                                }
                                bound_vas[t] = va;
                                bound_mrt_mask = static_cast<std::uint8_t>(bound_mrt_mask | (1u << t));
                                att_count = static_cast<std::uint8_t>(t + 1u);
                                const auto fit = batch_va_fmt.find(va);
                                const VkFormat joined = (fit != batch_va_fmt.end()) ? fit->second : VK_FORMAT_UNDEFINED;
                                cb_vk_formats[t] = (joined != VK_FORMAT_UNDEFINED) ? joined : fmt_caps.hdr_f16;
                            }
                        }
                        cmd_item.cb_vk_formats = cb_vk_formats;
                        cmd_item.db_z_read_base = ev.db_z_read_base;
                        cmd_item.db_z_write_base = ev.db_z_write_base;
                        cmd_item.db_stencil_read_base = ev.db_stencil_read_base;
                        cmd_item.db_stencil_write_base = ev.db_stencil_write_base;
                        cmd_item.db_htile_base = ev.db_htile_base;
                        cmd_item.db_z_info = ev.db_z_info;
                        cmd_item.db_stencil_info = ev.db_stencil_info;
                        cmd_item.db_depth_clear = ev.db_depth_clear;
                        cmd_item.db_stencil_clear = ev.db_stencil_clear;
                        cmd_item.db_depth_control = ev.db_depth_control;
                        cmd_item.db_stencil_control = ev.db_stencil_control;
                        cmd_item.db_stencil_ref_mask = ev.db_stencil_ref_mask;
                        cmd_item.db_stencil_ref_mask_bf = ev.db_stencil_ref_mask_bf;
                        cmd_item.db_shader_control = ev.db_shader_control;
                        cmd_item.db_width = ev.db_width;
                        cmd_item.db_height = ev.db_height;
                        const bool z_en = (ev.db_depth_control & 0x2u) != 0u;
                        const bool s_en = (ev.db_depth_control & 0x1u) != 0u;
                        const bool z_valid = (ev.db_z_info & 0x7u) != 0u;
                        const bool s_valid = (ev.db_stencil_info & 0x7u) != 0u;
                        const std::uint64_t eff_depth_va = (ev.db_z_write_base >= 0x10000ULL) ? ev.db_z_write_base : ev.db_z_read_base;
                        VkFormat pipe_depth_fmt = VK_FORMAT_UNDEFINED;
                        if (eff_depth_va >= 0x10000ULL && ((z_valid && z_en) || (s_valid && s_en))) {
                            const auto dfit = batch_depth_fmt.find(eff_depth_va);
                            pipe_depth_fmt = (dfit != batch_depth_fmt.end())
                                ? dfit->second
                                : yotei::gpu::map_db_info_to_vk_format(ev.db_z_info, ev.db_stencil_info, fmt_caps);
                        }
                        if (bound_mrt_mask == 0u && pipe_depth_fmt == VK_FORMAT_UNDEFINED) {
                            att_count = 1u;
                        }
                        cmd_item.color_attachment_count = att_count;
                        cmd_item.db_vk_format = pipe_depth_fmt;
                        cmd_item.db_clear_mask = ev.db_clear_mask;
                        cmd_item.clear_before = ev.cb0_cleared_before;
                        std::uint8_t gfx_sampled_slots = 0;
                        std::array<std::int32_t, 16> gfx_srt_dwords{
                            -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1};
                        std::array<std::int32_t, 16> gfx_srt_parent_dwords{
                            -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1};
                        std::array<std::uint8_t, 16> gfx_srt_parent_is_ud{};
                        std::array<std::int32_t, 16> gfx_ind_smem_srt_dwords{
                            -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1};
                        std::array<std::int32_t, 16> gfx_ind_smem_byte_offsets{
                            0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0};
                        std::uint8_t gfx_sampled3d_slots = 0;
                        std::array<std::int32_t, 4> gfx_srt3d_dwords{-1, -1, -1, -1};
                        std::int8_t vs_mubuf_srsrc = -1;
                        std::int8_t vs_smem_sbase = -1;
                        std::uint8_t render_att_count = att_count;
                        yotei::gpu::LiftedSsboMeta gfx_ssbo_meta{};
                        if (st->overlay != nullptr && ev.vs_pgm != 0 &&
                            (ev.ps_pgm != 0 || pipe_depth_fmt != VK_FORMAT_UNDEFINED)) {
                            const std::uint64_t prev_gfx = st->overlay->guest_gfx_pipelines_compiled();
                            cmd_item.pipeline = st->overlay->get_or_compile_guest_graphics(
                                rt,
                                ev.vs_pgm,
                                ev.ps_pgm,
                                ev.blend_enable,
                                ev.cull_mode,
                                ev.primitive_type,
                                &gfx_sampled_slots,
                                gfx_srt_dwords.data(),
                                ev.front_face_cw,
                                ev.cb0_blend_control,
                                ev.cb0_color_write_mask,
                                &vs_mubuf_srsrc,
                                &vs_smem_sbase,
                                gfx_ind_smem_srt_dwords.data(),
                                gfx_ind_smem_byte_offsets.data(),
                                &gfx_sampled3d_slots,
                                gfx_srt3d_dwords.data(),
                                ev.cb_target_mask,
                                att_count,
                                bound_mrt_mask,
                                &render_att_count,
                                cb_vk_formats.data(),
                                eff_blend_controls.data(),
                                pipe_depth_fmt,
                                ev.db_depth_control,
                                ev.db_stencil_control,
                                &gfx_ssbo_meta,
                                gfx_srt_parent_dwords.data(),
                                gfx_srt_parent_is_ud.data());
                            if (st->overlay->guest_gfx_pipelines_compiled() != prev_gfx) {
                                if (st->window != nullptr) {
                                    st->window->poll_events();
                                }
                                static std::uint32_t gfx_pipe_yield_ctr = 0u;
                                if ((++gfx_pipe_yield_ctr & 3u) == 0u) {
                                    Sleep(1);
                                }
                            }
                            cmd_item.color_attachment_count = (att_count == 0u && pipe_depth_fmt != VK_FORMAT_UNDEFINED)
                                ? 0u
                                : std::max(att_count, render_att_count);
                        }
                        // Fase 19/25: snapshot inmutable SRT/V#/vs_smem/index ya copiado bajo el mismo
                        // lock de `yotei_runtime_pm4_drain_batch` (evita `snap_miss` durante compilacion).
                        std::int32_t vs_mubuf_slot = -1;
                        if (vs_mubuf_srsrc >= 8 && vs_mubuf_srsrc <= 20 && (vs_mubuf_srsrc & 3) == 0) {
                            const std::size_t vs_slot = static_cast<std::size_t>((vs_mubuf_srsrc - 8) / 4);
                            if (ev.vs_vsharp_addrs[vs_slot] >= 0x10000ULL && ev.vs_vsharp_sizes[vs_slot] > 0) {
                                vs_mubuf_slot = static_cast<std::int32_t>(vs_slot);
                            }
                        }
                        std::int32_t vs_smem_slot = -1;
                        if (vs_smem_sbase >= 8 && vs_smem_sbase <= 20 && (vs_smem_sbase & 3) == 0) {
                            const std::size_t sslot = static_cast<std::size_t>((vs_smem_sbase - 8) / 4);
                            if (ev.vs_vsharp_addrs[sslot] >= 0x10000ULL && ev.vs_vsharp_sizes[sslot] > 0) {
                                vs_smem_slot = static_cast<std::int32_t>(sslot);
                            }
                        }
                        const bool has_draw_snap = (st->draw_snap_ok_buf[i] != 0);
                        const std::size_t slen = has_draw_snap ? st->draw_srt_lens_buf[i] : 0u;
                        const std::size_t pvlen = has_draw_snap ? st->draw_vsharp_lens_buf[i] : 0u;
                        const std::size_t ilen = has_draw_snap ? st->draw_index_lens_buf[i] : 0u;
                        std::uint8_t* draw_srt_buf =
                            st->batch_draw_smem_flat.data() + static_cast<std::size_t>(i) * LiveBridgeState::kMaxSmemBytes;
                        std::uint8_t* draw_pv_buf =
                            st->batch_draw_vsharp_flat.data() + static_cast<std::size_t>(i) * LiveBridgeState::kMaxVSharpPayload;
                        std::uint8_t* draw_vs_base =
                            st->batch_draw_vs_vsharps_flat.data() + static_cast<std::size_t>(i) * 4u * LiveBridgeState::kMaxVSharpPayload;
                        const std::size_t* draw_vs_lens =
                            st->draw_vs_vsharp_lens_buf.data() + static_cast<std::size_t>(i) * 4u;
                        std::uint8_t* draw_idx_buf =
                            st->batch_draw_index_flat.data() + static_cast<std::size_t>(i) * LiveBridgeState::kMaxIndexPayload;
                        const std::uint8_t* draw_extra_buf =
                            st->batch_draw_extra_flat.data() + static_cast<std::size_t>(i) * LiveBridgeState::kMaxDrawExtraSnap;
                        const std::size_t elen = has_draw_snap ? st->draw_extra_lens_buf[i] : 0u;
                        const std::uint8_t* draw_srt_bytes =
                            (has_draw_snap && slen >= 32) ? draw_srt_buf : nullptr;
                        if (gfx_sampled3d_slots > 0 && draw_srt_bytes != nullptr) {
                            const std::uint32_t t3_cap = std::min<std::uint32_t>(
                                static_cast<std::uint32_t>(gfx_sampled3d_slots),
                                yotei::gpu::GuestFramePresentData::kMaxSampledTex3DSlots);
                            std::uint32_t active_t3 = 0u;
                            for (std::uint32_t t = 0; t < t3_cap; ++t) {
                                if (gfx_srt3d_dwords[t] < 0) {
                                    continue;
                                }
                                std::uint64_t taddr = 0;
                                std::uint32_t tw = 0, th = 0, td = 0;
                                std::uint8_t img_type = 0;
                                if (yotei_runtime_peek_srt_bytes_tsharp_ext(
                                        draw_srt_bytes, slen, gfx_srt3d_dwords[t],
                                        &taddr, &tw, &th, &td, &img_type) == YoteiStatus::Ok &&
                                    taddr >= 0x10000ULL) {
                                    cmd_item.tex3d_addrs[t] = taddr;
                                    active_t3 = t + 1u;
                                    queue_tex3d_upload(draw_srt_bytes, slen, gfx_srt3d_dwords[t], taddr, tw, th, td, img_type);
                                }
                            }
                            cmd_item.tex3d_slot_count = active_t3;
                        }
                        if (has_draw_snap) {
                            if (vs_mubuf_slot >= 0 && vs_mubuf_slot < 4 && draw_vs_lens[vs_mubuf_slot] > 0) {
                                cmd_item.vsharp_bytes = draw_vs_base + static_cast<std::size_t>(vs_mubuf_slot) * LiveBridgeState::kMaxVSharpPayload;
                                cmd_item.vsharp_bytes_len = draw_vs_lens[vs_mubuf_slot];
                            } else if (pvlen > 0) {
                                cmd_item.vsharp_bytes = draw_pv_buf;
                                cmd_item.vsharp_bytes_len = pvlen;
                            }
                            if (vs_smem_slot >= 0 && vs_smem_slot < 4 && draw_vs_lens[vs_smem_slot] > 0) {
                                cmd_item.vs_smem_bytes = draw_vs_base + static_cast<std::size_t>(vs_smem_slot) * LiveBridgeState::kMaxVSharpPayload;
                                cmd_item.vs_smem_bytes_len = std::min<std::size_t>(
                                    draw_vs_lens[vs_smem_slot], LiveBridgeState::kMaxSmemBytes / 2u);
                            }
                            if (slen > 0) {
                                cmd_item.smem_bytes = draw_srt_buf;
                                cmd_item.smem_bytes_len = slen;
                            }
                            if (ev.is_indexed && ilen > 0) {
                                cmd_item.index_bytes = draw_idx_buf;
                                cmd_item.index_bytes_len = ilen;
                            }
                        }
                        // Fase 17/18: enlazar los slots `T#` leidos/muestreados por el shader grafico
                        // (`gfx_sampled_slots`) emparejando cada slot con su offset exacto de dword SRT.
                        cmd_item.tsharp_addr = ev.primary_tsharp_addr;
                        const std::uint32_t gfx_slot_cap = std::min<std::uint32_t>(
                            static_cast<std::uint32_t>(gfx_sampled_slots),
                            yotei::gpu::GuestFramePresentData::kMaxSampledTexSlots);
                        const std::uint8_t* vs_srt_snap_bytes = nullptr;
                        std::size_t vs_srt_snap_len = 0u;
                        if (draw_extra_buf != nullptr && elen >= 8u) {
                            std::size_t off = 0u;
                            while (off + 8u <= elen) {
                                std::int32_t ekey = 0;
                                std::uint16_t elen16 = 0;
                                std::memcpy(&ekey, draw_extra_buf + off, sizeof(ekey));
                                std::memcpy(&elen16, draw_extra_buf + off + 4u, sizeof(elen16));
                                if (elen16 == 0u && ekey == 0) {
                                    break;
                                }
                                const std::size_t payload_off = off + 8u;
                                const std::size_t payload_end = payload_off + static_cast<std::size_t>(elen16);
                                if (payload_end > elen) {
                                    break;
                                }
                                if (ekey == -100) {
                                    vs_srt_snap_bytes = draw_extra_buf + payload_off;
                                    vs_srt_snap_len = static_cast<std::size_t>(elen16);
                                    break;
                                }
                                const std::size_t aligned = (static_cast<std::size_t>(elen16) + 3u) & ~static_cast<std::size_t>(3u);
                                off = payload_off + aligned;
                            }
                        }
                        cmd_item.tex_slot_count = (draw_srt_bytes != nullptr || vs_srt_snap_bytes != nullptr)
                            ? gfx_slot_cap
                            : std::min(ev.tsharp_slot_count, gfx_slot_cap);
                        for (std::uint32_t t = 0; t < cmd_item.tex_slot_count; ++t) {
                            const bool has_fb = (t < ev.tsharp_slot_count);
                            const bool slot_from_vs = (gfx_srt_parent_is_ud[t] & 0x80u) != 0u;
                            const std::uint8_t* stage_srt_bytes =
                                (slot_from_vs && vs_srt_snap_bytes != nullptr) ? vs_srt_snap_bytes : draw_srt_bytes;
                            const std::size_t stage_srt_len =
                                (slot_from_vs && vs_srt_snap_bytes != nullptr) ? vs_srt_snap_len : slen;
                            resolve_tsharp_slot(
                                ev.draw_seq,
                                false,
                                t,
                                stage_srt_bytes,
                                stage_srt_len,
                                slot_from_vs ? ev.vs_srt_ptr : ((ev.ps_srt_ptr != 0) ? ev.ps_srt_ptr : ev.vs_srt_ptr),
                                gfx_srt_dwords[t],
                                gfx_srt_parent_dwords[t],
                                gfx_srt_parent_is_ud[t],
                                slot_from_vs ? ev.vs_ud : ((ev.ps_pgm != 0) ? ev.ps_ud : ev.vs_ud),
                                32u,
                                has_fb ? ev.tsharp_addrs[t] : 0ULL,
                                has_fb ? ev.tsharp_widths[t] : 0u,
                                has_fb ? ev.tsharp_heights[t] : 0u,
                                &cmd_item.cb0_addr,
                                1u,
                                cmd_item.tex_slots[t]);
                        }
                        // Fase 26 (ABI v26): resolver slots SSBO `Set 0 binding 7[0..7]` de VS/PS (SRT, inline, fetch-table, sub-SRT).
                        if (gfx_ssbo_meta.ssbo_slot_count > 0) {
                            const std::uint32_t s_cap = std::min<std::uint32_t>(
                                static_cast<std::uint32_t>(gfx_ssbo_meta.ssbo_slot_count),
                                yotei::gpu::GuestFramePresentData::kMaxSsboSlots);
                            std::uint32_t active_ssbo = 0u;
                            for (std::uint32_t k = 0; k < s_cap; ++k) {
                                const std::uint8_t kind = gfx_ssbo_meta.ssbo_slot_kind[k];
                                if (kind == 0u) {
                                    continue;
                                }
                                YoteiVSharpInfo vinfo{};
                                const bool is_fs_slot = (k >= 20u);
                                const YoteiStatus res_st = is_fs_slot
                                    ? yotei_runtime_resolve_ps_ssbo_slot(
                                        ev.ps_ud,
                                        ev.ps_srt_ptr,
                                        draw_srt_bytes,
                                        slen,
                                        kind,
                                        gfx_ssbo_meta.ssbo_slot_arg0[k],
                                        gfx_ssbo_meta.ssbo_slot_arg1[k],
                                        &vinfo)
                                    : yotei_runtime_resolve_vs_ssbo_slot(
                                        ev.vs_ud,
                                        ev.vs_srt_ptr,
                                        ev.ps_srt_ptr,
                                        draw_srt_bytes,
                                        slen,
                                        elen > 0 ? draw_extra_buf : nullptr,
                                        elen,
                                        kind,
                                        gfx_ssbo_meta.ssbo_slot_arg0[k],
                                        gfx_ssbo_meta.ssbo_slot_arg1[k],
                                        &vinfo);
                                if (res_st == YoteiStatus::Ok && vinfo.base_addr >= 0x10000ULL) {
                                    auto& sb = cmd_item.ssbo_slots[k];
                                    sb.addr = vinfo.base_addr;
                                    sb.size = vinfo.byte_size;
                                    sb.stride = vinfo.stride;
                                    sb.format_code = vinfo.format_code;
                                    sb.attr_byte_off = vinfo.attr_byte_off;
                                    sb.is_write = false;
                                    if (!is_fs_slot) {
                                        // Fase 27: enlazar snapshot submit-time `VS_SRT` `V#` (hasta 32 KiB)
                                        // para que los vertices de texto UI SDF no lean el ring sobreescrito.
                                        const std::uint64_t vb_snap_va = st->draw_vs_srt_vb_vas_buf[i];
                                        const std::size_t vb_snap_len = st->draw_vs_srt_vb_lens_buf[i];
                                        if (vb_snap_va >= 0x10000ULL && vb_snap_len > 0 &&
                                            sb.addr >= vb_snap_va &&
                                            (sb.addr - vb_snap_va) < static_cast<std::uint64_t>(vb_snap_len)) {
                                            const std::size_t vb_off = static_cast<std::size_t>(sb.addr - vb_snap_va);
                                            sb.snap_bytes = st->batch_draw_vs_srt_vb_flat.data() +
                                                            static_cast<std::size_t>(i) * LiveBridgeState::kMaxVsSrtVbSnap +
                                                            vb_off;
                                            sb.snap_bytes_len = vb_snap_len - vb_off;
                                        }
                                        // Fase 29 (Bloque B): para `SSBO_SLOT_KIND_INLINE_UD` (`kind == 2`,
                                        // ej. compositor `vs=0x8000416a00` con `arg0=8`), propagar el snapshot
                                        // inmutable `draw_vs_base` capturado en submit-time para evitar RAM reciclada.
                                        if (sb.snap_bytes == nullptr && has_draw_snap && kind == 2u) {
                                            const int arg0 = gfx_ssbo_meta.ssbo_slot_arg0[k];
                                            const int ud_idx = (arg0 >= 8) ? (arg0 - 8) : arg0;
                                            if (ud_idx >= 0 && ud_idx < 16 && ((ud_idx & 1) == 0)) {
                                                const std::size_t vs_slot = static_cast<std::size_t>(ud_idx / 4);
                                                if (vs_slot < 4u && draw_vs_lens[vs_slot] > 0 &&
                                                    ev.vs_vsharp_addrs[vs_slot] == sb.addr) {
                                                    sb.snap_bytes = draw_vs_base +
                                                                    vs_slot * LiveBridgeState::kMaxVSharpPayload;
                                                    sb.snap_bytes_len = draw_vs_lens[vs_slot];
                                                }
                                            }
                                        }
                                    }
                                    sb.valid = true;
                                    active_ssbo = k + 1u;
                                }
                            }
                            cmd_item.ssbo_slot_count = active_ssbo;
                            cmd_item.ssbo_write_mask = gfx_ssbo_meta.ssbo_write_mask;
                        }
                        // Pre-resolver tablas SMEM (16 slots PS indirectos/inline `[256..511]` + multi-CBV/SRT VS
                        // `[512..1791]`) despues de leer T# 2D/3D y V# para no pisar el snapshot SRT antes de tiempo.
                        bool any_ind_smem = false;
                        for (std::int32_t dw : gfx_ind_smem_srt_dwords) {
                            if (dw != -1) {
                                any_ind_smem = true;
                                break;
                            }
                        }
                        bool any_vs_smem_reg = false;
                        for (std::int8_t sb : gfx_ssbo_meta.vs_cbv_sbases) {
                            if (sb >= 0) {
                                any_vs_smem_reg = true;
                                break;
                            }
                        }
                        if (!any_vs_smem_reg) {
                            for (std::int8_t sb : gfx_ssbo_meta.vs_srt_sbases) {
                                if (sb >= 0) {
                                    any_vs_smem_reg = true;
                                    break;
                                }
                            }
                        }
                        if ((any_ind_smem || any_vs_smem_reg) && LiveBridgeState::kMaxSmemBytes >= 7168u) {
                            const std::size_t valid_head = (draw_srt_bytes != nullptr) ? std::min<std::size_t>(slen, 1024u) : 0u;
                            std::array<std::uint8_t, 1024> srt_copy{};
                            if (valid_head > 0) {
                                std::memcpy(srt_copy.data(), draw_srt_bytes, valid_head);
                            }
                            if (valid_head < LiveBridgeState::kMaxSmemBytes) {
                                std::memset(draw_srt_buf + valid_head, 0, LiveBridgeState::kMaxSmemBytes - valid_head);
                            }
                            std::size_t out_smem_len = valid_head;
                            if (any_ind_smem) {
                                if (yotei_runtime_fill_indirect_smem_table_from_bytes(
                                        valid_head > 0 ? srt_copy.data() : nullptr,
                                        valid_head,
                                        ev.ps_ud,
                                        elen > 0 ? draw_extra_buf : nullptr,
                                        elen,
                                        gfx_ind_smem_srt_dwords.data(),
                                        gfx_ind_smem_byte_offsets.data(),
                                        draw_srt_buf,
                                        LiveBridgeState::kMaxSmemBytes) == YoteiStatus::Ok) {
                                    out_smem_len = std::max<std::size_t>(out_smem_len, 2048u);
                                }
                            }
                            if (any_vs_smem_reg) {
                                if (yotei_runtime_fill_vs_smem_regions(
                                        ev.vs_ud,
                                        ev.vs_srt_ptr,
                                        gfx_ssbo_meta.vs_cbv_sbases.data(),
                                        gfx_ssbo_meta.vs_srt_sbases.data(),
                                        has_draw_snap ? draw_vs_base : nullptr,
                                        LiveBridgeState::kMaxVSharpPayload,
                                        has_draw_snap ? draw_vs_lens : nullptr,
                                        elen > 0 ? draw_extra_buf : nullptr,
                                        elen,
                                        draw_srt_buf,
                                        LiveBridgeState::kMaxSmemBytes) == YoteiStatus::Ok) {
                                    out_smem_len = std::max<std::size_t>(out_smem_len, 7168u);
                                    // Evitar que la ruta legacy `vs_smem_bytes` sobreescriba `[512..1023]`.
                                    cmd_item.vs_smem_bytes = nullptr;
                                    cmd_item.vs_smem_bytes_len = 0;
                                }
                            }
                            if (out_smem_len > 0) {
                                cmd_item.smem_bytes = draw_srt_buf;
                                cmd_item.smem_bytes_len = out_smem_len;
                            }
                        }
                        if (cmd_item.tex_slot_count > 0 && cmd_item.tex_slots[0].rgba != nullptr) {
                            cmd_item.tsharp_rgba = cmd_item.tex_slots[0].rgba;
                            cmd_item.tsharp_rgba_w = cmd_item.tex_slots[0].rgba_w;
                            cmd_item.tsharp_rgba_h = cmd_item.tex_slots[0].rgba_h;
                            cmd_item.tsharp_addr = cmd_item.tex_slots[0].addr;
                            cmd_item.tsharp_hash = cmd_item.tex_slots[0].hash;
                        }
                        st->batch_draw_cmds.push_back(cmd_item);
                        if (ev.vsharp_count > 0 || ev.tsharp_count > 0 || ev.ssharp_count > 0) {
                            frame.has_rdna2_descriptors = true;
                            frame.pm4_vsharp_count = ev.vsharp_count;
                            frame.pm4_tsharp_count = ev.tsharp_count;
                            frame.pm4_ssharp_count = ev.ssharp_count;
                            frame.pm4_vsharp_addr = ev.primary_vsharp_addr;
                            frame.pm4_vsharp_size = ev.primary_vsharp_size;
                            frame.pm4_tsharp_addr = ev.primary_tsharp_addr;
                            frame.pm4_tsharp_width = ev.primary_tsharp_width;
                            frame.pm4_tsharp_height = ev.primary_tsharp_height;
                        }
                    }
                    frame.execute_pm4_draw = true;
                    frame.pm4_draws = st->batch_draw_cmds.data();
                    frame.pm4_draws_count = st->batch_draw_cmds.size();
                }
            }

            // Fase 13/15: mantener sincronizada la ultima textura T# global como respaldo para
            // compute shaders y preview cuando aun no hay superficie CB0 renderizada, evitando
            // pisar `rdna2_tex_image_` con texturas 1x1 o buffers en ceros.
            if (frame.has_rdna2_descriptors && st->batch_draw_cmds.empty()) {
                YoteiTSharpDecodedInfo tinfo{};
                if (yotei_runtime_copy_last_tsharp_rgba8(
                        rt,
                        st->tsharp_rgba_buf.data(),
                        LiveBridgeState::kTSharpW,
                        LiveBridgeState::kTSharpH,
                        &tinfo) == YoteiStatus::Ok &&
                    tinfo.has_nonzero_pixels &&
                    tinfo.src_width >= 16u && tinfo.src_height >= 16u) {
                    st->last_tsharp_info = tinfo;
                    st->has_valid_tsharp = true;
                }
                std::size_t vcopied = 0;
                if (yotei_runtime_copy_last_vsharp_bytes(
                        rt,
                        st->vsharp_payload_buf.data(),
                        st->vsharp_payload_buf.size(),
                        &vcopied) == YoteiStatus::Ok) {
                    st->last_vsharp_payload_len = vcopied;
                }
                if (st->has_valid_tsharp && st->last_tsharp_info.has_nonzero_pixels) {
                    frame.pm4_tsharp_rgba = st->tsharp_rgba_buf.data();
                    frame.pm4_tsharp_rgba_w = LiveBridgeState::kTSharpW;
                    frame.pm4_tsharp_rgba_h = LiveBridgeState::kTSharpH;
                    frame.pm4_tsharp_hash = st->last_tsharp_info.fnv64;
                }
                if (st->last_vsharp_payload_len > 0) {
                    frame.pm4_vsharp_bytes = st->vsharp_payload_buf.data();
                    frame.pm4_vsharp_bytes_len = st->last_vsharp_payload_len;
                }
            }

            // Fase 14/15: prioridad post-splash [LIVE] > [VIDEO] > [LIVE-CB0] > [LIVE-T#] > [CLEAR].
            const bool has_cb0_draw_or_surface =
                (st->swapchain->cb0_surfaces_cached() > 0 || !st->batch_draw_cmds.empty());
            if (!st->has_valid_guest_rgba && !st->has_valid_video_rgba && frame.rgba_pixels == nullptr) {
                if (has_cb0_draw_or_surface) {
                    frame.present_cb0_surface = true;
                    frame.draw_lifted_overlay = false;
                } else if (st->has_valid_tsharp && st->last_tsharp_info.has_nonzero_pixels &&
                           st->last_tsharp_info.src_width >= 16 && st->last_tsharp_info.src_height >= 16) {
                    frame.rgba_pixels = st->tsharp_rgba_buf.data();
                    frame.width = LiveBridgeState::kTSharpW;
                    frame.height = LiveBridgeState::kTSharpH;
                    frame.draw_lifted_overlay = false;
                }
            }

            if (!st->batch_tex3d_uploads.empty()) {
                frame.pm4_tex3d_uploads = st->batch_tex3d_uploads.data();
                frame.pm4_tex3d_uploads_count = st->batch_tex3d_uploads.size();
            }
            // Fase 27: sincronizar presentacion Ruta 1B al marcador `IT_NOP "FLIP"`.
            // Lotes PM4 intermedios se ejecutan offscreen (`present_commit = false`) sin mostrar
            // pases parciales ni pantallas negras; al alcanzar FLIP se presenta el buffer completo.
            const std::uint64_t pre_tick_ms = GetTickCount64();
            const bool has_direct_pixels = (frame.rgba_pixels != nullptr);
            const bool has_pm4_work =
                !st->batch_draw_cmds.empty() || !st->batch_disp_cmds.empty() || !st->batch_gds_ops.empty();
            if (batch_flip_reached && batch_flip_fb_va >= 0x10000ULL) {
                frame.flip_fb_va = batch_flip_fb_va;
            }
            if (has_direct_pixels) {
                frame.present_commit = true;
            } else if (batch_flip_reached) {
                frame.present_commit = true;
            } else if (st->pm4_batch_has_more) {
                frame.present_commit = false;
            } else if (st->seen_pm4_flip_marker) {
                // Con marcadores FLIP activos, los lotes sin FLIP corren offscreen; si no hay trabajo
                // PM4 pendiente, refrescar el ultimo buffer completo solo por resize o heartbeat.
                if (has_pm4_work) {
                    frame.present_commit = false;
                } else {
                    frame.present_commit =
                        st->window->was_resized() || (pre_tick_ms - st->last_present_tick_ms) >= 100ULL;
                }
            } else {
                frame.present_commit = true;
            }
            if (frame.present_commit || has_pm4_work) {
                st->window->poll_events();
                if (!st->swapchain->render_guest_frame(*st->window, frame, st->overlay)) {
                    std::cerr << "[ERROR] VkSwapchain::render_guest_frame: "
                              << st->swapchain->last_error() << "\n";
                    st->render_error = true;
                    return false;
                }
                st->window->poll_events();
                if (frame.present_commit) {
                    st->last_present_tick_ms = pre_tick_ms;
                }
            }

            const std::uint64_t now_ms = GetTickCount64();
            const std::uint64_t vid_seq = have_vd2 ? vd2.last_frame_seq : 0ULL;
            if (flips != st->last_title_flip ||
                vid_seq != st->last_title_video_seq ||
                (now_ms - st->last_title_tick_ms) >= 120ULL) {
                st->last_title_flip = flips;
                st->last_title_video_seq = vid_seq;
                st->last_title_tick_ms = now_ms;
                const char* mode_tag = st->has_valid_guest_rgba
                    ? " [LIVE]"
                    : (st->has_valid_video_rgba
                           ? " [VIDEO]"
                           : (st->swapchain->cb0_surfaces_cached() > 0
                                  ? " [LIVE-CB0]"
                                  : ((st->has_valid_tsharp && st->last_tsharp_info.has_nonzero_pixels)
                                         ? " [LIVE-T#]"
                                         : " [CLEAR]")));
                std::string title = "yotei-vk | Ghost of Yotei | Flips: " + std::to_string(flips);
                if (have_pm4) {
                    title += " | PM4: " + std::to_string(pm4.total_packets);
                    title += " | Draws/Disp: " + std::to_string(pm4.draw_count) + "/" + std::to_string(pm4.dispatch_count);
                }
                if (have_vd2 && vd2.frames_decoded > 0) {
                    title += " | Vid: " + std::to_string(vd2.frames_decoded) + " (" +
                             std::to_string(vd2.last_width) + "x" + std::to_string(vd2.last_height) + ")";
                }
                if (have_vo && vo.width > 0 && vo.height > 0) {
                    title += " | FB: " + std::to_string(vo.width) + "x" + std::to_string(vo.height);
                }
                title += mode_tag;
                title += " | VK: " + std::to_string(st->swapchain->frames_presented());
                st->last_title = title;
                st->window->set_title(title);
            }

            if (st->max_flips_limit > 0 && flips >= st->max_flips_limit) {
                return false;
            }
            // Fase 26/27/29/30: bajo backlog PM4 (`pm4_batch_has_more`), ceder 1 ms real (`Sleep(1)`)
            // para evitar starvation sobre `ScreamWorker1/2` (WASAPI audio) y el scheduler.
            if (st->pm4_batch_has_more) {
                Sleep(1);
            } else {
                Sleep(4);
            }
            return true;
        };

        // Fase 12: activar salida real WASAPI solo en `--boot-window` interactivo
        // (silenciada por defecto en `--boot-window-smoke`, `--boot-probe` o con `--mute`).
        yotei::audio::WasapiAudioOut wasapi_audio;
        const bool want_wasapi = (!boot_window_smoke_mode && !mute_audio);
        bool wasapi_active = false;
        if (want_wasapi) {
            if (wasapi_audio.initialize(false)) {
                YoteiAudioOut2Hooks audio_hooks{};
                audio_hooks.user_ctx = &wasapi_audio;
                audio_hooks.push_pcm_fn = &yotei::audio::WasapiAudioOut::ffi_push_pcm;
                yotei_runtime_set_audio_out2_hooks(runtime, &audio_hooks);
                wasapi_active = true;
                const auto init_stats = wasapi_audio.stats();
                std::cout << "[BootWindow] WASAPI audio activo ("
                          << init_stats.mix_sample_rate << " Hz, "
                          << init_stats.mix_channels << " ch, ring=1000 ms)\n";
            } else {
                std::cerr << "[WARN] WASAPI no disponible (continuando silenciado): "
                          << wasapi_audio.last_error() << "\n";
            }
        } else {
            std::cout << "[BootWindow] WASAPI audio silenciado ("
                      << (mute_audio ? "--mute" : "--boot-window-smoke") << ")\n";
        }

        // Fase 26: pacing cooperativo VSync (62.5 Hz) activo en `--boot-window` interactivo
        // (desactivado en `--boot-window-smoke` y automaticamente durante decodificacion activa de video).
        yotei_runtime_set_interactive_vsync_pacing(runtime, !boot_window_smoke_mode);

        const bool probe_ok = yotei::abi::run_boot_probe(
            runtime, false, live_lle, live_max_hle, enable_threads, live_timeout_ms, live_target_flips, &hooks);

        // Desregistrar hooks WASAPI ANTES de detener el hilo de render y destruir `wasapi_audio` (anti-UAF).
        if (wasapi_active) {
            yotei_runtime_set_audio_out2_hooks(runtime, nullptr);
            const auto astats = wasapi_audio.stats();
            wasapi_audio.shutdown();
            std::cout << "[BootWindow] WASAPI stats: pushed_frames=" << astats.frames_pushed
                      << " played_frames=" << astats.frames_played
                      << " drops=" << astats.drops
                      << " underruns=" << astats.underruns << "\n";
        }

        // Fase 10 UX interactiva: en `--boot-window` sin `--boot-window-smoke` ni `--auto-close`,
        // mantenemos la ventana abierta con el ultimo cuadro fijo y `[PAUSED - ESC/X]` en el titulo
        // hasta que el usuario pulse ESC o cierre la ventana con X.
        if (!auto_close_mode && !boot_window_smoke_mode && !live.render_error && !window.should_close()) {
            YoteiPm4Report final_pm4{};
            const bool have_final_pm4 = (yotei_runtime_pm4_report(runtime, &final_pm4) == YoteiStatus::Ok);
            const yotei::gpu::GuestFramePresentData paused_frame =
                build_present_frame(live, have_final_pm4, final_pm4, live.last_copied_flip);
            window.set_title(live.last_title + " [PAUSED - ESC/X]");
            std::cout << "[BootWindow] Hilo invitado finalizado; ventana en pausa ([PAUSED - ESC/X]). "
                         "Pulsa ESC o cierra la ventana para salir.\n";
            while (!window.should_close()) {
                window.poll_events();
                if (window.should_close()) {
                    break;
                }
                if (!swapchain.render_guest_frame(window, paused_frame, &lifted_pipeline)) {
                    std::cerr << "[ERROR] VkSwapchain::render_guest_frame (pausa): "
                              << swapchain.last_error() << "\n";
                    live.render_error = true;
                    break;
                }
                Sleep(16);
            }
        }

        YoteiPadReport pad_rep{};
        YoteiGuestRangeCacheStats cache_rep{};
        const bool have_pad_rep = (yotei_runtime_pad_report(runtime, &pad_rep) == YoteiStatus::Ok);
        const bool have_cache_rep = (yotei_guest_range_cache_report(&cache_rep) == YoteiStatus::Ok);
        YoteiPm4Report summary_pm4{};
        (void)yotei_runtime_pm4_report(runtime, &summary_pm4);
        std::uint64_t pm4_draws_dropped = 0, pm4_disps_dropped = 0, pm4_gds_dropped = 0;
        std::uint64_t pm4_undrained_draws = 0, pm4_undrained_disps = 0, pm4_undrained_gds = 0;
        yotei_runtime_pm4_drop_counts(runtime, &pm4_draws_dropped, &pm4_disps_dropped, &pm4_gds_dropped);
        yotei_runtime_pm4_undrained_drop_counts(
            runtime, &pm4_undrained_draws, &pm4_undrained_disps, &pm4_undrained_gds);
        std::cout << "[BootWindow] Vulkan frames presented: " << swapchain.frames_presented()
                  << " (swaps=" << swapchain.swaps_presented()
                  << ", guest_blits=" << swapchain.guest_blits_presented()
                  << ", cb0_blits=" << swapchain.cb0_blits_presented()
                  << ", cb0_surfaces=" << swapchain.cb0_surfaces_cached()
                  << ", ds_surfaces=" << swapchain.depth_surfaces_cached()
                  << ", pm4_draws_vk=" << swapchain.pm4_draws_executed()
                  << " [guest=" << swapchain.pm4_guest_draws_executed()
                  << ", z_only=" << swapchain.pm4_depth_only_draws()
                  << ", ds_conv=" << swapchain.pm4_depth_sample_convs()
                  << ", idx=" << swapchain.pm4_indexed_draws_executed()
                  << ", ind_vk=" << swapchain.pm4_draw_indirect_vk()
                  << ", ind_multi=" << swapchain.pm4_draw_indirect_multi_vk()
                  << ", ind_ssbo=" << swapchain.pm4_draw_indirect_ssbo_vk()
                  << ", ind_cpu=" << swapchain.pm4_draw_indirect_cpu_vk()
                  << ", ds_clr=" << swapchain.pm4_depth_clears_vk()
                  << "(init=" << swapchain.pm4_depth_clears_init_vk()
                  << ",pm4=" << swapchain.pm4_depth_clears_pm4_vk()
                  << ",uav_alias=" << swapchain.pm4_uav_alias_clears_vk()
                  << ",hits=[" << summary_pm4.db_clear_hits[0]
                  << "," << summary_pm4.db_clear_hits[1]
                  << "," << summary_pm4.db_clear_hits[2] << "])"
                  << ", ind_miss=" << swapchain.pm4_draw_indirect_misses()
                  << "(buf=" << swapchain.pm4_draw_indirect_misses_buf()
                  << ",zero=" << swapchain.pm4_draw_indirect_misses_zero()
                  << ",idx0=" << swapchain.pm4_draw_indirect_misses_idx0() << ")]"
                  << ", pm4_dispatches_vk=" << swapchain.pm4_dispatches_executed()
                  << " [guest=" << swapchain.pm4_guest_dispatches_executed()
                  << ", ind_vk=" << swapchain.pm4_dispatch_indirect_vk()
                  << ", ind_ssbo=" << swapchain.pm4_dispatch_indirect_ssbo_vk()
                  << ", ind_miss=" << swapchain.pm4_dispatch_indirect_misses()
                  << "(buf=" << swapchain.pm4_dispatch_indirect_misses_buf()
                  << ",zero=" << swapchain.pm4_dispatch_indirect_misses_zero() << ")]"
                  << ", ssbo_cache=(bufs=" << swapchain.pm4_ssbo_buffers_cached()
                  << ", mem_ops=" << swapchain.pm4_ssbo_mem_ops() << ")"
                  << ", pm4_drops=(draw=" << pm4_draws_dropped
                  << ",disp=" << pm4_disps_dropped
                  << ",gds=" << pm4_gds_dropped << ")"
                  << ", undrained_drops=(draw=" << pm4_undrained_draws
                  << ",disp=" << pm4_undrained_disps
                  << ",gds=" << pm4_undrained_gds << ")"
                  << ", snap_miss=(disp=" << live.disp_snap_misses
                  << ",draw=" << live.draw_snap_misses << ")"
                  << ", cap_drops=(disp=" << swapchain.pm4_dispatch_cap_drops()
                  << ",draw=" << swapchain.pm4_draw_cap_drops() << ")"
                  << ", gds_vk=(fill=" << swapchain.pm4_gds_fills_vk()
                  << ", copy=" << swapchain.pm4_gds_copies_vk() << ")"
                  << ", guest_pipes=" << lifted_pipeline.guest_gfx_pipelines_compiled()
                  << "/" << lifted_pipeline.guest_gfx_cache_entries()
                  << "+cs=" << lifted_pipeline.guest_cs_pipelines_compiled()
                  << "/" << lifted_pipeline.guest_cs_cache_entries()
                  << " hits=" << lifted_pipeline.guest_pipeline_cache_hits()
                  << " cap_hits=(" << lifted_pipeline.guest_gfx_cap_hits()
                  << "," << lifted_pipeline.guest_cs_cap_hits() << ")"
                  << ", pm4_desc_binds=" << swapchain.pm4_descriptor_binds()
                  << ", uav_writes=" << swapchain.pm4_uav_writes()
                  << ", chain_hits=" << swapchain.pm4_surface_chain_hits()
                  << ", tsharp_uploads=" << swapchain.pm4_tsharp_uploads()
                  << ", bcn_native=" << swapchain.pm4_bcn_native_uploads()
                  << ", tsharp_cache_hits=" << swapchain.pm4_tsharp_cache_hits() << ")"
                  << " | validation_msgs=" << vk.validation_message_count() << "\n";
        if (!boot_window_smoke_mode && swapchain.cb0_surfaces_cached() > 0) {
            const std::filesystem::path cap_path = cache_dir / "phase21_cb0_capture.png";
            std::uint64_t nz_px = 0;
            std::uint64_t tot_px = 0;
            yotei::gpu::Cb0CaptureMetrics cm{};
            if (swapchain.capture_last_cb0_to_png(cap_path.string(), &nz_px, &tot_px, &cm)) {
                const double non_dom_pct = (cm.total_pixels > 0)
                    ? (100.0 * static_cast<double>(cm.non_clear_pixels) / static_cast<double>(cm.total_pixels))
                    : 0.0;
                std::cout << "[BootWindow] Captura CB0 guardada: " << cap_path.string()
                          << " (va=0x" << std::hex << cm.surface_va << std::dec
                          << ", fmt=" << yotei::gpu::vk_format_short_name(cm.surface_format)
                          << ", nonzero_pixels=" << nz_px << "/" << tot_px
                          << ", linear_nonzero=" << cm.linear_nonzero_pixels
                          << ", non_dominant=" << cm.non_clear_pixels << " [" << non_dom_pct << "%]"
                          << ", unique_rgb=" << cm.unique_rgb_count
                          << ", dom_rgb=(" << static_cast<int>(cm.dominant_rgb[0]) << ","
                          << static_cast<int>(cm.dominant_rgb[1]) << ","
                          << static_cast<int>(cm.dominant_rgb[2]) << ")"
                          << ", min_rgba=(" << static_cast<int>(cm.min_rgba[0]) << ","
                          << static_cast<int>(cm.min_rgba[1]) << ","
                          << static_cast<int>(cm.min_rgba[2]) << ","
                          << static_cast<int>(cm.min_rgba[3]) << ")"
                          << ", max_rgba=(" << static_cast<int>(cm.max_rgba[0]) << ","
                          << static_cast<int>(cm.max_rgba[1]) << ","
                          << static_cast<int>(cm.max_rgba[2]) << ","
                          << static_cast<int>(cm.max_rgba[3]) << ")"
                          << ", min_lin=(" << cm.min_linear_rgb[0] << ","
                          << cm.min_linear_rgb[1] << "," << cm.min_linear_rgb[2] << ")"
                          << ", max_lin=(" << cm.max_linear_rgb[0] << ","
                          << cm.max_linear_rgb[1] << "," << cm.max_linear_rgb[2] << ")"
                          << ", bbox=[" << cm.bbox_min_x << "," << cm.bbox_min_y
                          << ".." << cm.bbox_max_x << "," << cm.bbox_max_y << "])\n";
            }
        }
        if (have_pad_rep) {
            std::cout << "[BootWindow] libScePad: reads=" << pad_rep.read_count
                      << " xinput=" << (pad_rep.xinput_connected ? "yes" : "no")
                      << " buttons=0x" << std::hex << pad_rep.buttons << std::dec << "\n";
        }
        if (have_cache_rep) {
            std::cout << "[BootWindow] GuestRangeCache: hits=" << cache_rep.hits
                      << " misses=" << cache_rep.misses << "\n";
        }

        const bool cache_saved = pipeline_cache.save();
        std::cout << "Pipeline cache saved: " << (cache_saved ? "yes" : "no")
                  << " (" << pipeline_cache.saved_bytes() << " bytes)\n";

        const std::uint32_t val_msgs = vk.validation_message_count();
        cleanup_all();

        if (!probe_ok || live.render_error || val_msgs != 0) {
            std::cerr << "[ERROR] --boot-window termino con errores (probe_ok=" << probe_ok
                      << ", render_error=" << live.render_error
                      << ", validation_msgs=" << val_msgs << ")\n";
            return 1;
        }
        std::cout << "BOOT WINDOW OK\n";
        return 0;
    }

    // Fase 1: resumen real de eboot.bin (SELF + ELF64 + dinamico SCE).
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

    // Fase 2: mapeo virtual en Windows (VirtualAlloc), relocalizacion RELA/JMPREL
    // y enlace de stubs HLE por NID (sin ejecutar e_entry).
    {
        YoteiMapReport map_report{};
        const YoteiStatus map_status = yotei_runtime_map_and_relocate_eboot(runtime, &map_report);
        if (map_status == YoteiStatus::Ok) {
            std::cout << "--- Fase 2: eboot.bin virtual map & relocations (FFI) ---\n";
            std::cout << "  mapped_base: 0x" << std::hex << map_report.mapped_base << std::dec
                      << " reserved: " << map_report.reserved_bytes << " bytes (64 KiB aligned)\n";
            std::cout << "  PT_LOAD copied: " << map_report.pt_load_copied
                      << " VirtualProtect segments: " << map_report.protected_segments << "\n";
            std::cout << "  RELA applied: relative=" << map_report.rela_relative_applied
                      << " r64=" << map_report.rela_64_applied
                      << " glob_dat=" << map_report.rela_glob_dat_applied << "\n";
            std::cout << "  JMPREL bound: " << map_report.jmprel_bound
                      << " (known in HLE: " << map_report.jmprel_known_nids << ")\n";
            std::cout << "  HLE dispatcher: " << map_report.hle_registered_nids
                      << " NIDs registered (" << map_report.hle_implemented_nids
                      << " implemented handlers)\n";
            // Fase 4: diagnostico LLE resumido de sce_module/libc.prx.
            YoteiLleDiagnostic libc_diag{};
            if (yotei_runtime_diagnose_module(runtime, "sce_module/libc.prx", &libc_diag) == YoteiStatus::Ok) {
                std::cout << "--- Fase 4: sce_module/libc.prx LLE diagnostic ---\n";
                std::cout << "  PT_LOAD=" << libc_diag.pt_load_count
                          << " e_entry=0x" << std::hex << libc_diag.entry_point << std::dec
                          << " PT_TLS(filesz=" << libc_diag.tls_filesz << ",memsz=" << libc_diag.tls_memsz
                          << ",align=" << libc_diag.tls_align << ")\n";
                std::cout << "  RELA=" << libc_diag.rela_count
                          << " (rel=" << libc_diag.rela_relative
                          << ", glob=" << libc_diag.rela_glob_dat
                          << ", dtpmod64=" << libc_diag.rela_tls_dtpmod << ")"
                          << " | imports=" << libc_diag.undefined_symbols
                          << " (HLE conocidos=" << libc_diag.imports_known_nids
                          << ", impl=" << libc_diag.imports_implemented_nids << ")\n";
            }
        } else {
            std::cout << "--- Fase 2: eboot.bin virtual map: no disponible (status "
                      << static_cast<int>(map_status) << ") ---\n";
        }
    }

    if (probe_status != YoteiStatus::Ok || !probe.root_exists) {
        std::cerr << "[ERROR] yotei_runtime_probe_data no pudo leer la carpeta de datos del juego\n";
        cleanup_all();
        return 1;
    }

    // 6) Smoke test FFI: s_endpgm (0x00, 0x00, 0x81, 0xBF) -> SPIR-V 1.6 completo (> 5 words).
    constexpr std::uint8_t kSEndpgm[4] = {0x00, 0x00, 0x81, 0xBF};
    YoteiSpirvBlob blob{};
    const YoteiStatus lift_status = yotei_lift_shader(kSEndpgm, sizeof(kSEndpgm), &blob);
    if (lift_status != YoteiStatus::Ok) {
        std::cerr << "[ERROR] yotei_lift_shader devolvio estado " << static_cast<int>(lift_status) << "\n";
        cleanup_all();
        return 1;
    }
    if (blob.words == nullptr || blob.word_count <= 5) {
        std::cerr << "[ERROR] yotei_lift_shader devolvio un blob invalido (words=" << blob.word_count << ")\n";
        yotei_free_spirv_blob(&blob);
        cleanup_all();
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
        cleanup_all();
        return 1;
    }

    // 7) Etapa 3: AsyncBackground (cola no bloqueante en segundo plano mientras se renderiza).
    YoteiLiftStats async_cs_stats{};
    pipeline_cache.submit_async_background([&](VkPipelineCache worker_cache, std::string& err) {
        return yotei::gpu::VkLiftedPipeline::precompile_sample_compute(
            vk.device(), worker_cache, &async_cs_stats, err);
    });

    // 8) Bucle de presentacion Vulkan 1.3 (Dynamic Rendering + triangulo RDNA2) + paso HLE.
    constexpr std::uint64_t kSmokeTargetFrames = 3;
    while (!window.should_close()) {
        window.poll_events();
        if (window.should_close()) break;

        if (!swapchain.render_frame(window, &lifted_pipeline)) {
            std::cerr << "[ERROR] VkSwapchain::render_frame: " << swapchain.last_error() << "\n";
            cleanup_all();
            return 1;
        }

        const YoteiStatus step_status = yotei_runtime_step(runtime);
        if (step_status != YoteiStatus::Ok) {
            std::cerr << "[ERROR] yotei_runtime_step fallo\n";
            cleanup_all();
            return 1;
        }

        if (!keep_window_open && swapchain.frames_presented() >= kSmokeTargetFrames) {
            break;
        }
    }

    std::cout << "Frames presented (Vulkan 1.3 Dynamic Rendering + RDNA2 draw): "
              << swapchain.frames_presented() << "\n";
    std::cout << "Runtime step: Ok\n";

    // 9) Sincroniza trabajos asincronos, guarda cache YVKC (> 36 bytes) y cierra en orden estricto.
    const bool cache_saved = pipeline_cache.save();
    std::cout << "[Stage 3: AsyncBackground] completed=" << pipeline_cache.completed_async_jobs()
              << " pending=" << pipeline_cache.pending_async_jobs() << "\n";
    std::cout << "Pipeline cache saved: " << (cache_saved ? "yes" : "no")
              << " (" << pipeline_cache.saved_bytes() << " bytes) -> "
              << pipeline_cache.cache_file().string() << "\n";
    if (!cache_saved || pipeline_cache.saved_bytes() <= 36) {
        std::cerr << "[ERROR] PipelineCacheManager::save: " << pipeline_cache.last_error() << "\n";
        cleanup_all();
        return 1;
    }

    cleanup_all();

    std::cout << "Shutdown: clean (lifted_pipeline -> VirtualFree -> pipeline_cache -> swapchain -> window -> VMA -> VkDevice -> VkInstance)\n";
    std::cout << "SMOKE TEST OK\n";
    return 0;
}
