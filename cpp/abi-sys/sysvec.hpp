#pragma once

// Tabla `sysvec` HLE para emulacion en user-mode de syscalls PS5/FreeBSD amd64
// (`syscall` -> `0F 05`, interceptadas mediante trampas INT3 en `VehGuard`).
//
// Fase 7 (thread-safe y consciente del hilo actual):
//   - `thr_self` (432) devuelve el `guest_tid` del hilo actual (`VehGuard::current_guest_tid()`).
//   - `sysarch(AMD64_GET_FSBASE)` devuelve `tcb_address()` del `TlsContext` del hilo actual.
//   - `mmap`/`munmap` y estadisticas protegen su estado compartido con mutex/atomicos.

#include <atomic>
#include <cstddef>
#include <cstdint>
#include <mutex>
#include <vector>

#include "veh_guard.hpp"

namespace yotei::abi {

/// Numeros de syscall FreeBSD/PS5 amd64 soportados por la tabla `sysvec`.
namespace ps5_syscall {
constexpr std::uint64_t kGetpid = 20;
constexpr std::uint64_t kMunmap = 73;
constexpr std::uint64_t kMprotect = 74;
constexpr std::uint64_t kSysarch = 165;
constexpr std::uint64_t kClockGettime = 232;
constexpr std::uint64_t kNanosleep = 240;
constexpr std::uint64_t kIssetugid = 253;
constexpr std::uint64_t kSchedYield = 331;
constexpr std::uint64_t kSigprocmask = 340;
constexpr std::uint64_t kThrSelf = 432;
constexpr std::uint64_t kMmap = 477;
} // namespace ps5_syscall

/// Estado RAII thread-safe de la tabla `sysvec` durante una sonda o sesion del runtime.
struct SysvecState {
    struct MappedRegion {
        void* base = nullptr;
        std::size_t size = 0;
    };

    std::uint64_t pid = 0x5053;
    std::uint64_t tid = 0x5053350000000001ULL;
    std::uint64_t fs_base = 0;
    std::atomic<std::uint64_t> total_syscalls{0};
    std::atomic<std::uint64_t> known_syscalls{0};
    std::atomic<std::uint64_t> unknown_syscalls{0};
    std::atomic<std::uint64_t> last_num{0};
    std::atomic<std::uint64_t> last_ret{0};
    mutable std::mutex mappings_mutex;
    std::vector<MappedRegion> mapped_regions;

    SysvecState() = default;
    ~SysvecState();

    SysvecState(const SysvecState&) = delete;
    SysvecState& operator=(const SysvecState&) = delete;

    /// Libera todas las regiones `VirtualAlloc` creadas por `SYS_mmap`.
    void release_all_mappings() noexcept;
};

/// Despachador thread-safe de la tabla `sysvec` PS5/FreeBSD compatible con `VehGuard`.
bool dispatch_ps5_sysvec(const SyscallRegs& regs,
                         std::uint64_t& out_ret,
                         bool& out_carry_error,
                         void* user_ctx);

/// Nombre legible de una syscall FreeBSD/PS5 para trazas forenses.
const char* ps5_syscall_name(std::uint64_t num) noexcept;

} // namespace yotei::abi
