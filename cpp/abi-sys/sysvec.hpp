#pragma once

// Tabla `sysvec` HLE de Fase 5 para emulacion en user-mode de syscalls
// PS5/FreeBSD amd64 (`syscall` -> `0F 05`, interceptadas mediante trampas INT3
// en `VehGuard`).
//
// Convencion FreeBSD/PS5 amd64:
//   - RAX = numero de syscall
//   - RDI, RSI, RDX, R10, R8, R9 = hasta 6 argumentos
//   - Retorno: RAX = valor (CF=0) o codigo errno positivo (CF=1)

#include <cstddef>
#include <cstdint>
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
constexpr std::uint64_t kIssetugid = 253;
constexpr std::uint64_t kSigprocmask = 340;
constexpr std::uint64_t kThrSelf = 432;
constexpr std::uint64_t kMmap = 477;
} // namespace ps5_syscall

/// Estado RAII de la tabla `sysvec` durante una sonda o sesion del runtime.
/// Registra todas las regiones reservadas por `SYS_mmap` para liberarlas en su
/// destructor sin fugas.
struct SysvecState {
    struct MappedRegion {
        void* base = nullptr;
        std::size_t size = 0;
    };

    std::uint64_t pid = 0x5053;
    std::uint64_t tid = 0x5053350000000001ULL;
    std::uint64_t fs_base = 0;
    std::uint64_t total_syscalls = 0;
    std::uint64_t known_syscalls = 0;
    std::uint64_t unknown_syscalls = 0;
    std::uint64_t last_num = 0;
    std::uint64_t last_ret = 0;
    std::vector<MappedRegion> mapped_regions;

    SysvecState() = default;
    ~SysvecState();

    SysvecState(const SysvecState&) = delete;
    SysvecState& operator=(const SysvecState&) = delete;

    /// Libera todas las regiones `VirtualAlloc` creadas por `SYS_mmap`.
    void release_all_mappings() noexcept;
};

/// Despachador de la tabla `sysvec` PS5/FreeBSD compatible con `VehGuard::set_syscall_dispatcher`.
bool dispatch_ps5_sysvec(const SyscallRegs& regs,
                         std::uint64_t& out_ret,
                         bool& out_carry_error,
                         void* user_ctx);

/// Nombre legible de una syscall FreeBSD/PS5 para trazas forenses.
const char* ps5_syscall_name(std::uint64_t num) noexcept;

} // namespace yotei::abi
