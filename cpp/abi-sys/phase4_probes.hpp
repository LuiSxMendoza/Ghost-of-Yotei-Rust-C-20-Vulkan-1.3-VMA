#pragma once

// Pruebas deterministas y sonda de arranque controlada de Fases 4 y 5:
//   - AbiTrampolinePool (Win64 <-> SysV AMD64, preservacion RDI/RSI/XMM6..15)
//   - TlsContext (PT_TLS 392 B de eboot.bin + DTV multimodulo en fs:[0x08])
//   - VehGuard (emulacion FS:, recuperacion determinista y tabla sysvec PS5/FreeBSD)
//   - Enlace vivo de los 715 slots JMPREL de eboot.bin -> HLE Rust o LLE libc.prx
//   - Carga LLE de sce_module/libc.prx (module_id=2, DTPMOD64, 114 slots JMPREL)

#include <atomic>
#include <cstdint>
#include <string>

#include "yotei_core.h"

namespace yotei::abi {

class GuestThreadManager;

/// Contexto compartido (thread-safe) entre el despachador SysV -> Win64 y el runtime Rust.
struct SlotBridgeContext {
    YoteiRuntime* runtime = nullptr;
    GuestThreadManager* thread_manager = nullptr;
    std::atomic<std::uint64_t> dispatch_count{0};
    std::atomic<std::uint64_t> last_value{0};
    /// Si es true, al alcanzar `max_hle_calls`, bucle sin progreso o timeout cooperativo
    /// se solicita una parada controlada de `VehGuard` en el call-site del hilo actual.
    std::atomic<bool> stop_on_hle_limit{false};
};

/// Callback Win64 invocado por el despachador comun SysV -> Win64 cuando el
/// codigo invitado llama a un slot `JMPREL` de `eboot.bin`.
std::uint64_t __cdecl jmprel_slot_bridge(std::uint32_t slot_index,
                                         const std::uint64_t* args6,
                                         void* user_ctx,
                                         std::uint64_t guest_rsp);

/// Callback Win64 equivalente para los 114 slots `JMPREL` propios de `libc.prx`
/// en modo `--lle-libc` (despachados con indice +1_000_000 hacia HLE Rust).
std::uint64_t __cdecl libc_jmprel_slot_bridge(std::uint32_t slot_index,
                                              const std::uint64_t* args6,
                                              void* user_ctx,
                                              std::uint64_t guest_rsp);

/// Ejecuta las pruebas deterministas de ABI/TLS/DTV/VEH/sysvec. Devuelve true si pasan todas.
bool run_phase4_abi_self_tests();

/// Hooks opcionales para el puente grafico vivo (`--boot-window` / `--boot-window-smoke`):
/// cuando se suministran, `e_entry` corre en un hilo Win32 dedicado bajo `VehGuard` mientras
/// el hilo principal del host bombea eventos Win32 y presenta frames en el swapchain Vulkan 1.3.
struct BootWindowHooks {
    /// Invocado en el hilo principal del host en cada iteracion del bucle de ventana.
    /// Debe devolver `true` para continuar o `false` para solicitar apagado cooperativo limpio.
    bool (*tick_fn)(YoteiRuntime* runtime, void* user_ctx) = nullptr;
    void* user_ctx = nullptr;
};

/// Ejecuta la sonda de arranque controlada sobre el runtime ya mapeado:
/// instala TLS + DTV multimodulo + VEH unico + sysvec + GuestThreadManager,
/// enlaza los slots JMPREL (HLE o LLE `libc.prx` si `lle_libc == true`) y
/// ejecuta `e_entry` con limite `max_hle_calls`, hilos reales (`enable_threads`),
/// timeout cooperativo (`timeout_ms`), objetivo de flips (`target_flips`) y
/// opcionalmente el puente grafico vivo (`window_hooks`).
bool run_boot_probe(YoteiRuntime* runtime,
                    bool verbose,
                    bool lle_libc = false,
                    std::uint64_t max_hle_calls = 1024,
                    bool enable_threads = true,
                    std::uint64_t timeout_ms = 3000,
                    std::uint64_t target_flips = 0,
                    const BootWindowHooks* window_hooks = nullptr);

} // namespace yotei::abi
