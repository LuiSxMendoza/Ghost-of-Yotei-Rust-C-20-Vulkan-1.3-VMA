#include "sysvec.hpp"
#include "tls_context.hpp"

#ifndef NOMINMAX
#define NOMINMAX
#endif
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <windows.h>

#include <cstring>

namespace yotei::abi {
namespace {

constexpr std::uint64_t kProtRead = 0x1;
constexpr std::uint64_t kProtWrite = 0x2;
constexpr std::uint64_t kProtExec = 0x4;

constexpr std::uint64_t kAmd64GetFsbase = 128;
constexpr std::uint64_t kAmd64SetFsbase = 129;

constexpr std::uint64_t kErrInval = 22;
constexpr std::uint64_t kErrNomem = 12;

// Override por hilo para `sysarch(AMD64_SET_FSBASE)` cuando no existe `TlsContext`.
thread_local std::uint64_t g_thread_fs_base_override = 0;

DWORD prot_to_win32(std::uint64_t prot) noexcept {
    const bool r = (prot & kProtRead) != 0;
    const bool w = (prot & kProtWrite) != 0;
    const bool x = (prot & kProtExec) != 0;
    if (x && w) return PAGE_EXECUTE_READWRITE;
    if (x) return PAGE_EXECUTE_READ;
    if (w) return PAGE_READWRITE;
    if (r) return PAGE_READONLY;
    return PAGE_NOACCESS;
}

bool is_writable_range(std::uint64_t addr, std::size_t bytes) noexcept {
    if (addr == 0 || bytes == 0) {
        return false;
    }
    MEMORY_BASIC_INFORMATION mbi{};
    if (VirtualQuery(reinterpret_cast<const void*>(addr), &mbi, sizeof(mbi)) == 0) {
        return false;
    }
    if (mbi.State != MEM_COMMIT) {
        return false;
    }
    const DWORD p = mbi.Protect & 0xFF;
    const bool writable = (p == PAGE_READWRITE || p == PAGE_WRITECOPY ||
                           p == PAGE_EXECUTE_READWRITE || p == PAGE_EXECUTE_WRITECOPY);
    if (!writable || (mbi.Protect & PAGE_GUARD) != 0) {
        return false;
    }
    const auto region_end = reinterpret_cast<std::uintptr_t>(mbi.BaseAddress) + mbi.RegionSize;
    return addr + bytes <= region_end;
}

} // namespace

SysvecState::~SysvecState() {
    release_all_mappings();
}

void SysvecState::release_all_mappings() noexcept {
    std::lock_guard<std::mutex> lock(mappings_mutex);
    for (auto& reg : mapped_regions) {
        if (reg.base != nullptr) {
            VirtualFree(reg.base, 0, MEM_RELEASE);
            reg.base = nullptr;
        }
    }
    mapped_regions.clear();
}

const char* ps5_syscall_name(std::uint64_t num) noexcept {
    switch (num) {
        case ps5_syscall::kGetpid: return "getpid";
        case ps5_syscall::kMunmap: return "munmap";
        case ps5_syscall::kMprotect: return "mprotect";
        case ps5_syscall::kSysarch: return "sysarch";
        case ps5_syscall::kClockGettime: return "clock_gettime";
        case ps5_syscall::kNanosleep: return "nanosleep";
        case ps5_syscall::kIssetugid: return "issetugid";
        case ps5_syscall::kSchedYield: return "sched_yield";
        case ps5_syscall::kSigprocmask: return "sigprocmask";
        case ps5_syscall::kThrSelf: return "thr_self";
        case ps5_syscall::kMmap: return "mmap";
        default: return "unknown";
    }
}

bool dispatch_ps5_sysvec(
    const SyscallRegs& regs,
    std::uint64_t& out_ret,
    bool& out_carry_error,
    void* user_ctx) {
    auto* state = static_cast<SysvecState*>(user_ctx);
    out_ret = 0;
    out_carry_error = false;

    if (state != nullptr) {
        state->total_syscalls.fetch_add(1, std::memory_order_relaxed);
        state->last_num.store(regs.num, std::memory_order_relaxed);
    }

    bool known = true;
    switch (regs.num) {
        case ps5_syscall::kGetpid: {
            out_ret = (state != nullptr) ? state->pid : 0x5053;
            break;
        }

        case ps5_syscall::kIssetugid: {
            out_ret = 0;
            break;
        }

        case ps5_syscall::kSchedYield: {
            SwitchToThread();
            out_ret = 0;
            break;
        }

        case ps5_syscall::kNanosleep: {
            // Sleep acotado para no bloquear hilos en sysvec.
            const std::uint64_t rqtp = regs.args[0];
            DWORD sleep_ms = 1;
            if (rqtp != 0 && is_writable_range(rqtp, 16)) {
                const auto* ts = reinterpret_cast<const std::int64_t*>(rqtp);
                const std::int64_t sec = ts[0] > 0 ? ts[0] : 0;
                const std::int64_t nsec = ts[1] > 0 ? ts[1] : 0;
                const std::uint64_t total_ms =
                    static_cast<std::uint64_t>(sec) * 1000ULL +
                    static_cast<std::uint64_t>(nsec) / 1000000ULL;
                sleep_ms = static_cast<DWORD>(total_ms > 10 ? 10 : total_ms);
            }
            if (sleep_ms > 0) {
                Sleep(sleep_ms);
            } else {
                SwitchToThread();
            }
            out_ret = 0;
            break;
        }

        case ps5_syscall::kThrSelf: {
            // int thr_self(long* id) -> prioriza el `guest_tid` del hilo actual en `VehGuard`.
            const std::uint64_t out_ptr = regs.args[0];
            std::uint64_t tid = VehGuard::current_guest_tid();
            if (tid == 0) {
                tid = (state != nullptr) ? state->tid : TlsContext::kDefaultThreadSelf;
            }
            if (out_ptr != 0 && is_writable_range(out_ptr, sizeof(std::uint64_t))) {
                std::memcpy(reinterpret_cast<void*>(out_ptr), &tid, sizeof(tid));
            }
            out_ret = 0;
            break;
        }

        case ps5_syscall::kClockGettime: {
            const std::uint64_t clock_id = regs.args[0];
            const std::uint64_t tp_addr = regs.args[1];
            if (tp_addr != 0 && is_writable_range(tp_addr, 16)) {
                std::int64_t sec = 0;
                std::int64_t nsec = 0;
                if (clock_id == 0) {
                    FILETIME ft{};
                    GetSystemTimeAsFileTime(&ft);
                    const std::uint64_t ticks =
                        (static_cast<std::uint64_t>(ft.dwHighDateTime) << 32) | ft.dwLowDateTime;
                    constexpr std::uint64_t kUnixEpochDiff100ns = 116444736000000000ULL;
                    const std::uint64_t unix100ns =
                        (ticks >= kUnixEpochDiff100ns) ? (ticks - kUnixEpochDiff100ns) : 0;
                    sec = static_cast<std::int64_t>(unix100ns / 10000000ULL);
                    nsec = static_cast<std::int64_t>((unix100ns % 10000000ULL) * 100ULL);
                } else {
                    LARGE_INTEGER freq{};
                    LARGE_INTEGER counter{};
                    QueryPerformanceFrequency(&freq);
                    QueryPerformanceCounter(&counter);
                    if (freq.QuadPart > 0) {
                        sec = counter.QuadPart / freq.QuadPart;
                        const std::int64_t rem = counter.QuadPart % freq.QuadPart;
                        nsec = (rem * 1000000000LL) / freq.QuadPart;
                    }
                }
                auto* dst = reinterpret_cast<std::int64_t*>(tp_addr);
                dst[0] = sec;
                dst[1] = nsec;
            }
            out_ret = 0;
            break;
        }

        case ps5_syscall::kSysarch: {
            // int sysarch(int op, void* parms): usa `TlsContext` del hilo actual para FSBASE.
            const std::uint64_t op = regs.args[0];
            const std::uint64_t parm_ptr = regs.args[1];
            if (op == kAmd64GetFsbase) {
                std::uint64_t base = 0;
                if (g_thread_fs_base_override != 0) {
                    base = g_thread_fs_base_override;
                } else if (TlsContext* tls = VehGuard::current_thread_tls(); tls != nullptr && tls->is_initialized()) {
                    base = tls->tcb_address();
                } else if (state != nullptr) {
                    base = state->fs_base;
                }
                if (parm_ptr != 0 && is_writable_range(parm_ptr, sizeof(std::uint64_t))) {
                    std::memcpy(reinterpret_cast<void*>(parm_ptr), &base, sizeof(base));
                }
                out_ret = 0;
            } else if (op == kAmd64SetFsbase) {
                if (parm_ptr != 0 && is_writable_range(parm_ptr, sizeof(std::uint64_t))) {
                    std::uint64_t new_base = 0;
                    std::memcpy(&new_base, reinterpret_cast<const void*>(parm_ptr), sizeof(new_base));
                    g_thread_fs_base_override = new_base;
                    if (state != nullptr && VehGuard::current_thread_tls() == nullptr) {
                        state->fs_base = new_base;
                    }
                }
                out_ret = 0;
            } else {
                out_ret = 0;
            }
            break;
        }

        case ps5_syscall::kMmap: {
            const std::uint64_t raw_len = regs.args[1];
            const std::uint64_t prot = regs.args[2];
            if (raw_len == 0) {
                out_ret = kErrInval;
                out_carry_error = true;
                break;
            }
            const std::size_t aligned_len =
                static_cast<std::size_t>((raw_len + 0xFFFULL) & ~0xFFFULL);
            const DWORD win_prot = prot_to_win32(prot == 0 ? (kProtRead | kProtWrite) : prot);
            void* mem = VirtualAlloc(nullptr, aligned_len, MEM_COMMIT | MEM_RESERVE, win_prot);
            if (mem == nullptr) {
                out_ret = kErrNomem;
                out_carry_error = true;
                break;
            }
            if (state != nullptr) {
                std::lock_guard<std::mutex> lock(state->mappings_mutex);
                state->mapped_regions.push_back(SysvecState::MappedRegion{mem, aligned_len});
            }
            out_ret = reinterpret_cast<std::uint64_t>(mem);
            break;
        }

        case ps5_syscall::kMunmap: {
            void* addr = reinterpret_cast<void*>(regs.args[0]);
            if (state != nullptr && addr != nullptr) {
                std::lock_guard<std::mutex> lock(state->mappings_mutex);
                for (auto it = state->mapped_regions.begin(); it != state->mapped_regions.end(); ++it) {
                    if (it->base == addr) {
                        VirtualFree(it->base, 0, MEM_RELEASE);
                        state->mapped_regions.erase(it);
                        break;
                    }
                }
            }
            out_ret = 0;
            break;
        }

        case ps5_syscall::kMprotect: {
            void* addr = reinterpret_cast<void*>(regs.args[0]);
            const std::size_t len = static_cast<std::size_t>(regs.args[1]);
            const std::uint64_t prot = regs.args[2];
            if (addr != nullptr && len > 0) {
                MEMORY_BASIC_INFORMATION mbi{};
                if (VirtualQuery(addr, &mbi, sizeof(mbi)) != 0 && mbi.State == MEM_COMMIT) {
                    DWORD old_protect = 0;
                    VirtualProtect(addr, len, prot_to_win32(prot), &old_protect);
                }
            }
            out_ret = 0;
            break;
        }

        case ps5_syscall::kSigprocmask: {
            const std::uint64_t oset_addr = regs.args[2];
            if (oset_addr != 0 && is_writable_range(oset_addr, 16)) {
                std::memset(reinterpret_cast<void*>(oset_addr), 0, 16);
            }
            out_ret = 0;
            break;
        }

        default: {
            known = false;
            out_ret = 0;
            break;
        }
    }

    if (state != nullptr) {
        if (known) {
            state->known_syscalls.fetch_add(1, std::memory_order_relaxed);
        } else {
            state->unknown_syscalls.fetch_add(1, std::memory_order_relaxed);
        }
        state->last_ret.store(out_ret, std::memory_order_relaxed);
    }
    return true;
}

} // namespace yotei::abi
