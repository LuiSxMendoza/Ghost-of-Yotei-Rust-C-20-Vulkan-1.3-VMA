#include "veh_guard.hpp"
#include "tls_context.hpp"

#ifndef NOMINMAX
#define NOMINMAX
#endif
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <windows.h>
#include <winternl.h>
#include <intrin.h>

#include <array>
#include <cstring>
#include <vector>

// RtlRestoreContext se exporta desde ntdll.dll (enlazado en CMakeLists.txt).
extern "C" __declspec(dllimport) void __stdcall RtlRestoreContext(
    PCONTEXT context_record,
    PEXCEPTION_RECORD exception_record);

namespace yotei::abi {

// Bloque de estado de recuperacion compatible con el thunk x64 emitido en tiempo de carga.
// Offsets fijos (verificados con static_assert) para restaurar registros no volatiles Win64
// directamente sobre `PCONTEXT` dentro del VEH.
struct alignas(16) VehGuard::RecoveryState {
    std::uint64_t active = 0;       // +0x00
    std::uint64_t rip = 0;          // +0x08
    std::uint64_t rsp = 0;          // +0x10
    std::uint64_t rbp = 0;          // +0x18
    std::uint64_t rbx = 0;          // +0x20
    std::uint64_t rdi = 0;          // +0x28
    std::uint64_t rsi = 0;          // +0x30
    std::uint64_t r12 = 0;          // +0x38
    std::uint64_t r13 = 0;          // +0x40
    std::uint64_t r14 = 0;          // +0x48
    std::uint64_t r15 = 0;          // +0x50
    std::uint64_t out_result = 0;   // +0x58
};

static_assert(offsetof(VehGuard::RecoveryState, active) == 0x00);
static_assert(offsetof(VehGuard::RecoveryState, rip) == 0x08);
static_assert(offsetof(VehGuard::RecoveryState, rsp) == 0x10);
static_assert(offsetof(VehGuard::RecoveryState, rbp) == 0x18);
static_assert(offsetof(VehGuard::RecoveryState, rbx) == 0x20);
static_assert(offsetof(VehGuard::RecoveryState, rdi) == 0x28);
static_assert(offsetof(VehGuard::RecoveryState, rsi) == 0x30);
static_assert(offsetof(VehGuard::RecoveryState, r12) == 0x38);
static_assert(offsetof(VehGuard::RecoveryState, r13) == 0x40);
static_assert(offsetof(VehGuard::RecoveryState, r14) == 0x48);
static_assert(offsetof(VehGuard::RecoveryState, r15) == 0x50);
static_assert(offsetof(VehGuard::RecoveryState, out_result) == 0x58);

// Estado privado por hilo invitado vinculado a una variable `thread_local`.
// Permite compartir un UNICO `AddVectoredExceptionHandler` para todo el proceso
// aislando completamente el `TlsContext`, el `RecoveryState`, el `guest_tid` y el
// `VehFaultReport` de cada hilo (principal y trabajadores).
struct alignas(16) VehGuard::GuestThreadVehState {
    VehGuard* guard = nullptr;
    TlsContext* tls = nullptr;
    std::uint64_t guest_tid = 0;
    std::uint32_t win32_tid = 0;
    bool is_worker = false;
    bool pending_guest_args_valid = false;
    std::uint16_t flags_pad = 0;
    RecoveryState recovery{};
    VehFaultReport report{};
    std::uint64_t pending_guest_return_addr = 0;
    std::uint64_t pending_guest_args[6] = {};
    std::uint64_t pending_guest_rsp = 0;
    std::uint64_t pending_thread_exit_value = 0;
    // Limite anti-bucle por hilo al reintentar un #PF concurrente sobre pagina ya MEM_COMMIT.
    std::uint64_t last_commit_retry_rip = 0;
    std::uint64_t last_commit_retry_addr = 0;
    // Limite anti-bucle por hilo al ignorar `int 0x41` (SCE_BREAK) en modo PS5 retail.
    std::uint64_t last_debug_trap_rip = 0;
    std::uint64_t last_debug_trap_ms = 0;
    std::uint32_t debug_trap_same_rip_streak = 0;
    std::uint32_t debug_trap_pad = 0;
};

namespace {

// Estado `thread_local` del hilo invitado actual.
// Los hilos ajenos (driver Vulkan, hilos Win32 del SO) mantienen `nullptr`,
// por lo que el VEH devuelve `EXCEPTION_CONTINUE_SEARCH` de inmediato sin interferir.
thread_local VehGuard::GuestThreadVehState* g_thread_veh_state = nullptr;

// Comprueba con VirtualQuery que `addr` cae en una pagina legible (no PAGE_NOACCESS
// ni PAGE_GUARD) antes de intentar leer los 16 bytes de la instruccion en RIP.
bool is_range_readable(const void* addr, std::size_t len) noexcept {
    if (addr == nullptr || len == 0) {
        return false;
    }
    const auto start = reinterpret_cast<std::uintptr_t>(addr);
    if (start + len < start) {
        return false;
    }
    MEMORY_BASIC_INFORMATION mbi{};
    if (VirtualQuery(addr, &mbi, sizeof(mbi)) == 0) {
        return false;
    }
    if (mbi.State != MEM_COMMIT) {
        return false;
    }
    const DWORD prot = mbi.Protect & 0xFF;
    if (prot == PAGE_NOACCESS || (mbi.Protect & PAGE_GUARD) != 0) {
        return false;
    }
    if (prot != PAGE_READONLY && prot != PAGE_READWRITE && prot != PAGE_WRITECOPY &&
        prot != PAGE_EXECUTE_READ && prot != PAGE_EXECUTE_READWRITE &&
        prot != PAGE_EXECUTE_WRITECOPY) {
        return false;
    }
    const auto region_end = reinterpret_cast<std::uintptr_t>(mbi.BaseAddress) + mbi.RegionSize;
    return start + len <= region_end;
}

// Copia hasta `max_bytes` bytes legibles desde `raw_code` usando 1 `VirtualQuery`
// (o 2 solo si `raw_code` cae en el limite exacto de una pagina `MEM_COMMIT`).
std::size_t copy_readable_code_bytes(const std::uint8_t* raw_code,
                                     std::uint8_t* out,
                                     std::size_t max_bytes) noexcept {
    if (raw_code == nullptr || out == nullptr || max_bytes == 0) {
        return 0;
    }
    std::size_t copied = 0;
    for (int pass = 0; pass < 2 && copied < max_bytes; ++pass) {
        const auto* cur = raw_code + copied;
        MEMORY_BASIC_INFORMATION mbi{};
        if (VirtualQuery(cur, &mbi, sizeof(mbi)) == 0 || mbi.State != MEM_COMMIT) {
            break;
        }
        const DWORD prot = mbi.Protect & 0xFF;
        if (prot == PAGE_NOACCESS || (mbi.Protect & PAGE_GUARD) != 0) {
            break;
        }
        if (prot != PAGE_READONLY && prot != PAGE_READWRITE && prot != PAGE_WRITECOPY &&
            prot != PAGE_EXECUTE_READ && prot != PAGE_EXECUTE_READWRITE &&
            prot != PAGE_EXECUTE_WRITECOPY) {
            break;
        }
        const auto cur_addr = reinterpret_cast<std::uintptr_t>(cur);
        const auto region_end = reinterpret_cast<std::uintptr_t>(mbi.BaseAddress) + mbi.RegionSize;
        if (cur_addr >= region_end) {
            break;
        }
        const std::size_t avail = static_cast<std::size_t>(region_end - cur_addr);
        const std::size_t want = max_bytes - copied;
        const std::size_t n = avail < want ? avail : want;
        std::memcpy(out + copied, cur, n);
        copied += n;
    }
    return copied;
}

// Copia hasta 32 bytes legibles anteriores a `rip` y hasta 16 bytes desde `rip`,
// detectando el prefijo `syscall` (0F 05). Valida cada rango con `VirtualQuery`
// para nunca disparar una excepcion anidada dentro del manejador VEH.
void capture_instruction_bytes(std::uint64_t rip, VehFaultReport& out) noexcept {
    out.pre_rip_bytes_valid = 0;
    out.instruction_bytes_valid = 0;
    out.is_syscall = false;
    if (rip == 0) {
        return;
    }
    const auto* code = reinterpret_cast<const std::uint8_t*>(rip);
    if (!is_range_readable(code, 1)) {
        return;
    }
    MEMORY_BASIC_INFORMATION mbi{};
    if (VirtualQuery(code, &mbi, sizeof(mbi)) == 0 || mbi.State != MEM_COMMIT) {
        return;
    }
    const auto region_start = reinterpret_cast<std::uintptr_t>(mbi.BaseAddress);
    const auto region_end = region_start + mbi.RegionSize;
    const auto rip_addr = reinterpret_cast<std::uintptr_t>(code);

    const std::size_t pre_avail = static_cast<std::size_t>(rip_addr - region_start);
    const std::size_t pre_copy = pre_avail < sizeof(out.pre_rip_bytes)
                                     ? pre_avail
                                     : sizeof(out.pre_rip_bytes);
    if (pre_copy > 0) {
        std::memcpy(out.pre_rip_bytes, code - pre_copy, pre_copy);
        out.pre_rip_bytes_valid = static_cast<std::uint8_t>(pre_copy);
    }

    const auto avail = region_end - rip_addr;
    const std::size_t to_copy = avail < sizeof(out.instruction_bytes)
                                    ? static_cast<std::size_t>(avail)
                                    : sizeof(out.instruction_bytes);
    if (to_copy > 0) {
        std::memcpy(out.instruction_bytes, code, to_copy);
        out.instruction_bytes_valid = static_cast<std::uint8_t>(to_copy);
        out.is_syscall = (to_copy >= 2 && out.instruction_bytes[0] == 0x0F && out.instruction_bytes[1] == 0x05);
    }
}

void fill_fault_report(const EXCEPTION_RECORD* record,
                       const CONTEXT* ctx,
                       std::uint64_t guest_base,
                       std::uint32_t win32_tid,
                       std::uint64_t guest_tid,
                       VehFaultReport& out) noexcept {
    out.win32_tid = win32_tid;
    out.guest_tid = guest_tid;
    out.fault_rip = ctx->Rip;
    out.guest_base = guest_base;
    out.fault_rip_offset = (guest_base != 0 && ctx->Rip >= guest_base) ? (ctx->Rip - guest_base) : 0;
    out.rax = ctx->Rax;
    out.rcx = ctx->Rcx;
    out.rdx = ctx->Rdx;
    out.rdi = ctx->Rdi;
    out.rsi = ctx->Rsi;
    out.r8 = ctx->R8;
    out.r9 = ctx->R9;
    out.rbp = ctx->Rbp;
    out.rsp = ctx->Rsp;
    out.caller_rip = 0;
    out.caller_rip_offset = 0;
    if (ctx->Rbp != 0) {
        MEMORY_BASIC_INFORMATION mbi{};
        const auto ret_slot = ctx->Rbp + 8;
        if (VirtualQuery(reinterpret_cast<const void*>(ret_slot), &mbi, sizeof(mbi)) != 0 &&
            mbi.State == MEM_COMMIT &&
            (mbi.Protect & (PAGE_NOACCESS | PAGE_GUARD)) == 0) {
            const auto region_end =
                reinterpret_cast<std::uintptr_t>(mbi.BaseAddress) + mbi.RegionSize;
            if (ret_slot + sizeof(std::uint64_t) <= region_end) {
                std::memcpy(&out.caller_rip, reinterpret_cast<const void*>(ret_slot),
                            sizeof(out.caller_rip));
                if (guest_base != 0 && out.caller_rip >= guest_base) {
                    out.caller_rip_offset = out.caller_rip - guest_base;
                }
            }
        }
    }
    capture_instruction_bytes(ctx->Rip, out);
    out.fault_mbi_state = 0;
    out.fault_mbi_protect = 0;
    out.fault_mbi_alloc_protect = 0;
    out.fault_mbi_type = 0;
    out.fault_mbi_region_size = 0;
    if (record != nullptr) {
        out.fault_code = record->ExceptionCode;
        if (record->ExceptionCode == EXCEPTION_ACCESS_VIOLATION && record->NumberParameters >= 2) {
            out.access_type = record->ExceptionInformation[0];
            out.fault_address = record->ExceptionInformation[1];
            MEMORY_BASIC_INFORMATION fmbi{};
            if (VirtualQuery(reinterpret_cast<const void*>(out.fault_address), &fmbi, sizeof(fmbi)) != 0) {
                out.fault_mbi_state = fmbi.State;
                out.fault_mbi_protect = fmbi.Protect;
                out.fault_mbi_alloc_protect = fmbi.AllocationProtect;
                out.fault_mbi_type = fmbi.Type;
                out.fault_mbi_region_size = static_cast<std::uint64_t>(fmbi.RegionSize);
            }
        } else {
            out.access_type = 0;
            out.fault_address = 0;
        }
    }
}

std::uint64_t get_gpr(const CONTEXT* ctx, std::uint8_t idx) noexcept {
    switch (idx & 0xF) {
        case 0: return ctx->Rax;
        case 1: return ctx->Rcx;
        case 2: return ctx->Rdx;
        case 3: return ctx->Rbx;
        case 4: return ctx->Rsp;
        case 5: return ctx->Rbp;
        case 6: return ctx->Rsi;
        case 7: return ctx->Rdi;
        case 8: return ctx->R8;
        case 9: return ctx->R9;
        case 10: return ctx->R10;
        case 11: return ctx->R11;
        case 12: return ctx->R12;
        case 13: return ctx->R13;
        case 14: return ctx->R14;
        case 15: return ctx->R15;
        default: return 0;
    }
}

void set_gpr(CONTEXT* ctx, std::uint8_t idx, std::uint64_t val) noexcept {
    switch (idx & 0xF) {
        case 0: ctx->Rax = val; break;
        case 1: ctx->Rcx = val; break;
        case 2: ctx->Rdx = val; break;
        case 3: ctx->Rbx = val; break;
        case 4: ctx->Rsp = val; break;
        case 5: ctx->Rbp = val; break;
        case 6: ctx->Rsi = val; break;
        case 7: ctx->Rdi = val; break;
        case 8: ctx->R8 = val; break;
        case 9: ctx->R9 = val; break;
        case 10: ctx->R10 = val; break;
        case 11: ctx->R11 = val; break;
        case 12: ctx->R12 = val; break;
        case 13: ctx->R13 = val; break;
        case 14: ctx->R14 = val; break;
        case 15: ctx->R15 = val; break;
        default: break;
    }
}

void update_rflags_arith(CONTEXT* ctx, std::uint64_t res, std::size_t width, bool cf, bool of) noexcept {
    const std::uint64_t mask = (width == 8) ? ~0ULL : ((1ULL << (width * 8)) - 1);
    const std::uint64_t sign_bit = 1ULL << (width * 8 - 1);
    const std::uint64_t masked = res & mask;

    constexpr std::uint32_t kCf = 1u << 0;
    constexpr std::uint32_t kZf = 1u << 6;
    constexpr std::uint32_t kSf = 1u << 7;
    constexpr std::uint32_t kOf = 1u << 11;

    ctx->EFlags &= ~(kCf | kZf | kSf | kOf);
    if (masked == 0) ctx->EFlags |= kZf;
    if ((masked & sign_bit) != 0) ctx->EFlags |= kSf;
    if (cf) ctx->EFlags |= kCf;
    if (of) ctx->EFlags |= kOf;
}

// Decodifica y emula instrucciones de memoria con prefijo `FS:` (0x64) en x86-64
// usando el `TlsContext` privado del hilo actual (`thread_local`).
bool try_emulate_fs_instruction(CONTEXT* ctx,
                                TlsContext* tls,
                                VehFaultReport& report,
                                bool& out_is_tls_negative) noexcept {
    out_is_tls_negative = false;
    if (tls == nullptr || !tls->is_initialized() || ctx == nullptr || ctx->Rip == 0) {
        return false;
    }

    // Validamos legibilidad de la pagina de codigo antes de leer `ctx->Rip` para evitar
    // una excepcion anidada dentro del VEH si el invitado salta a un RIP no mapeado.
    const auto* raw_code = reinterpret_cast<const std::uint8_t*>(ctx->Rip);
    constexpr std::size_t kMaxInstrBytes = 15;
    std::uint8_t code[kMaxInstrBytes]{};
    const std::size_t avail_bytes = copy_readable_code_bytes(raw_code, code, kMaxInstrBytes);
    if (avail_bytes < 2) {
        return false;
    }
    std::size_t pos = 0;

    bool has_fs = false;
    bool has_66 = false;
    bool has_67 = false;
    std::uint8_t rex = 0;

    while (pos < avail_bytes) {
        const std::uint8_t b = code[pos];
        if (b == 0x64) {
            has_fs = true;
            ++pos;
        } else if (b == 0x66) {
            has_66 = true;
            ++pos;
        } else if (b == 0x67) {
            has_67 = true;
            ++pos;
        } else if (b == 0x26 || b == 0x2E || b == 0x36 || b == 0x3E || b == 0x65 ||
                   b == 0xF0 || b == 0xF2 || b == 0xF3) {
            ++pos;
        } else {
            break;
        }
    }

    if (!has_fs || has_67 || pos >= avail_bytes) {
        return false;
    }

    if ((code[pos] & 0xF0) == 0x40) {
        rex = code[pos];
        ++pos;
        if (pos >= avail_bytes) {
            return false;
        }
    }

    const bool rex_w = (rex & 0x08) != 0;
    const bool rex_r = (rex & 0x04) != 0;
    const bool rex_x = (rex & 0x02) != 0;
    const bool rex_b = (rex & 0x01) != 0;

    const std::uint8_t opcode = code[pos++];
    if (pos >= avail_bytes) {
        return false;
    }

    const bool supported_opcode =
        (opcode == 0x8B || opcode == 0x89 || opcode == 0x33 || opcode == 0x3B ||
         opcode == 0x39 || opcode == 0x03 || opcode == 0x2B || opcode == 0xC7 ||
         opcode == 0x83 || opcode == 0x81 || opcode == 0x8A || opcode == 0x88 ||
         opcode == 0xC6 || opcode == 0x80);
    if (!supported_opcode) {
        return false;
    }

    const std::uint8_t modrm = code[pos++];
    const std::uint8_t mod = (modrm >> 6) & 0x3;
    const std::uint8_t reg_field = ((modrm >> 3) & 0x7) | (rex_r ? 8 : 0);
    const std::uint8_t rm_raw = modrm & 0x7;

    if (mod == 3) {
        return false;
    }

    std::int64_t fs_ea = 0;

    if (rm_raw == 4) {
        if (pos >= avail_bytes) {
            return false;
        }
        const std::uint8_t sib = code[pos++];
        const std::uint8_t scale = 1u << ((sib >> 6) & 0x3);
        const std::uint8_t index_raw = (sib >> 3) & 0x7;
        const std::uint8_t base_raw = sib & 0x7;
        const std::uint8_t index_reg = index_raw | (rex_x ? 8 : 0);
        const std::uint8_t base_reg = base_raw | (rex_b ? 8 : 0);

        if (index_reg != 4) {
            fs_ea += static_cast<std::int64_t>(get_gpr(ctx, index_reg)) * scale;
        }
        if (base_raw == 5 && mod == 0) {
            if (pos + 4 > avail_bytes) return false;
            std::int32_t disp32 = 0;
            std::memcpy(&disp32, code + pos, 4);
            pos += 4;
            fs_ea += disp32;
        } else {
            fs_ea += static_cast<std::int64_t>(get_gpr(ctx, base_reg));
        }
    } else if (rm_raw == 5 && mod == 0) {
        return false;
    } else {
        const std::uint8_t base_reg = rm_raw | (rex_b ? 8 : 0);
        fs_ea += static_cast<std::int64_t>(get_gpr(ctx, base_reg));
    }

    if (mod == 1) {
        if (pos + 1 > avail_bytes) return false;
        const auto disp8 = static_cast<std::int8_t>(code[pos++]);
        fs_ea += disp8;
    } else if (mod == 2) {
        if (pos + 4 > avail_bytes) return false;
        std::int32_t disp32 = 0;
        std::memcpy(&disp32, code + pos, 4);
        pos += 4;
        fs_ea += disp32;
    }

    const bool is_byte_op = (opcode == 0x8A || opcode == 0x88 || opcode == 0xC6 || opcode == 0x80);
    const std::size_t op_bytes = is_byte_op ? 1 : (rex_w ? 8 : (has_66 ? 2 : 4));
    std::int64_t imm_val = 0;
    if (opcode == 0xC7) {
        if ((modrm & 0x38) != 0) return false;
        if (pos + 4 > avail_bytes) return false;
        std::int32_t imm32 = 0;
        std::memcpy(&imm32, code + pos, 4);
        pos += 4;
        imm_val = imm32;
    } else if (opcode == 0xC6) {
        if ((modrm & 0x38) != 0) return false;
        if (pos + 1 > avail_bytes) return false;
        imm_val = static_cast<std::int8_t>(code[pos++]);
    } else if (opcode == 0x83 || opcode == 0x80) {
        if (((modrm >> 3) & 0x7) != 7) return false;
        if (pos + 1 > avail_bytes) return false;
        imm_val = static_cast<std::int8_t>(code[pos++]);
    } else if (opcode == 0x81) {
        if (((modrm >> 3) & 0x7) != 7) return false;
        if (pos + 4 > avail_bytes) return false;
        std::int32_t imm32 = 0;
        std::memcpy(&imm32, code + pos, 4);
        pos += 4;
        imm_val = imm32;
    }

    void* tls_slot = tls->resolve_fs_offset(fs_ea, op_bytes);
    if (tls_slot == nullptr) {
        return false;
    }

    auto read_mem = [&]() -> std::uint64_t {
        std::uint64_t v = 0;
        std::memcpy(&v, tls_slot, op_bytes);
        return v;
    };
    auto write_mem = [&](std::uint64_t v) {
        std::memcpy(tls_slot, &v, op_bytes);
    };
    auto write_reg = [&](std::uint64_t v) {
        if (op_bytes == 8) {
            set_gpr(ctx, reg_field, v);
        } else if (op_bytes == 4) {
            set_gpr(ctx, reg_field, v & 0xFFFF'FFFFULL);
        } else if (op_bytes == 2) {
            const std::uint64_t old = get_gpr(ctx, reg_field);
            set_gpr(ctx, reg_field, (old & ~0xFFFFULL) | (v & 0xFFFFULL));
        } else {
            // 8-bit sin REX para reg_field 4..7 seria AH/CH/DH/BH; nos limitamos a registros bajos o con REX.
            if (rex == 0 && reg_field >= 4 && reg_field <= 7) {
                const std::uint8_t base = static_cast<std::uint8_t>(reg_field - 4);
                const std::uint64_t old = get_gpr(ctx, base);
                set_gpr(ctx, base, (old & ~0xFF00ULL) | ((v & 0xFFULL) << 8));
            } else {
                const std::uint64_t old = get_gpr(ctx, reg_field);
                set_gpr(ctx, reg_field, (old & ~0xFFULL) | (v & 0xFFULL));
            }
        }
    };
    const std::uint64_t width_mask = (op_bytes == 8) ? ~0ULL : ((1ULL << (op_bytes * 8)) - 1);
    auto read_reg = [&]() -> std::uint64_t {
        if (op_bytes == 1 && rex == 0 && reg_field >= 4 && reg_field <= 7) {
            const std::uint8_t base = static_cast<std::uint8_t>(reg_field - 4);
            return (get_gpr(ctx, base) >> 8) & 0xFFULL;
        }
        return get_gpr(ctx, reg_field) & width_mask;
    };
    const std::uint64_t reg_val = read_reg();

    switch (opcode) {
        case 0x8B: // mov r, fs:[m]
        case 0x8A: // mov r8, fs:[m]
            write_reg(read_mem());
            break;
        case 0x89: // mov fs:[m], r
        case 0x88: // mov fs:[m], r8
            write_mem(reg_val);
            break;
        case 0xC7: // mov fs:[m], imm32
        case 0xC6: // mov byte ptr fs:[m], imm8
            write_mem(static_cast<std::uint64_t>(imm_val) & width_mask);
            break;
        case 0x33: { // xor r, fs:[m]
            const std::uint64_t res = (reg_val ^ read_mem()) & width_mask;
            write_reg(res);
            update_rflags_arith(ctx, res, op_bytes, false, false);
            break;
        }
        case 0x03: { // add r, fs:[m]
            const std::uint64_t m = read_mem() & width_mask;
            const std::uint64_t res = (reg_val + m) & width_mask;
            const bool cf = (op_bytes == 8) ? (res < reg_val) : ((reg_val + m) > width_mask);
            const std::uint64_t sb = 1ULL << (op_bytes * 8 - 1);
            const bool of = (((reg_val ^ ~m) & (reg_val ^ res)) & sb) != 0;
            write_reg(res);
            update_rflags_arith(ctx, res, op_bytes, cf, of);
            break;
        }
        case 0x2B: { // sub r, fs:[m]
            const std::uint64_t m = read_mem() & width_mask;
            const std::uint64_t res = (reg_val - m) & width_mask;
            const bool cf = reg_val < m;
            const std::uint64_t sb = 1ULL << (op_bytes * 8 - 1);
            const bool of = (((reg_val ^ m) & (reg_val ^ res)) & sb) != 0;
            write_reg(res);
            update_rflags_arith(ctx, res, op_bytes, cf, of);
            break;
        }
        case 0x3B: { // cmp r, fs:[m]
            const std::uint64_t m = read_mem() & width_mask;
            const std::uint64_t res = (reg_val - m) & width_mask;
            const bool cf = reg_val < m;
            const std::uint64_t sb = 1ULL << (op_bytes * 8 - 1);
            const bool of = (((reg_val ^ m) & (reg_val ^ res)) & sb) != 0;
            update_rflags_arith(ctx, res, op_bytes, cf, of);
            break;
        }
        case 0x39: { // cmp fs:[m], r
            const std::uint64_t m = read_mem() & width_mask;
            const std::uint64_t res = (m - reg_val) & width_mask;
            const bool cf = m < reg_val;
            const std::uint64_t sb = 1ULL << (op_bytes * 8 - 1);
            const bool of = (((m ^ reg_val) & (m ^ res)) & sb) != 0;
            update_rflags_arith(ctx, res, op_bytes, cf, of);
            break;
        }
        case 0x83: // cmp fs:[m], imm8
        case 0x81: // cmp fs:[m], imm32
        case 0x80: { // cmp byte ptr fs:[m], imm8
            const std::uint64_t m = read_mem() & width_mask;
            const std::uint64_t rhs = static_cast<std::uint64_t>(imm_val) & width_mask;
            const std::uint64_t res = (m - rhs) & width_mask;
            const bool cf = m < rhs;
            const std::uint64_t sb = 1ULL << (op_bytes * 8 - 1);
            const bool of = (((m ^ rhs) & (m ^ res)) & sb) != 0;
            update_rflags_arith(ctx, res, op_bytes, cf, of);
            break;
        }
        default:
            return false;
    }

    ctx->Rip += pos;
    report.fs_emulated_count += 1;
    report.last_fs_offset = static_cast<std::uint64_t>(fs_ea);
    report.last_fs_signed_offset = fs_ea;
    out_is_tls_negative = (fs_ea < 0);
    if (out_is_tls_negative) {
        report.fs_emulated_tls_count += 1;
    } else {
        report.fs_emulated_tcb_count += 1;
    }
    return true;
}

// Emite el thunk Win64 de recuperacion (inmutable `PAGE_EXECUTE_READ`, 100% reentrante entre hilos):
//   uint64_t guarded_entry(RCX=fn, RDX=user_ctx, R8=RecoveryState*)
void* build_recovery_stub_page(std::string& out_error) {
    std::vector<std::uint8_t> code;
    code.reserve(256);

    code.push_back(0x55);                         // push rbp
    code.insert(code.end(), {0x48, 0x89, 0xE5});  // mov rbp, rsp
    code.push_back(0x53);                         // push rbx
    code.push_back(0x56);                         // push rsi
    code.push_back(0x57);                         // push rdi
    code.insert(code.end(), {0x41, 0x54});        // push r12
    code.insert(code.end(), {0x41, 0x55});        // push r13
    code.insert(code.end(), {0x41, 0x56});        // push r14
    code.insert(code.end(), {0x41, 0x57});        // push r15
    code.insert(code.end(), {0x48, 0x83, 0xEC, 0x28}); // sub rsp, 40

    // Guardamos los registros no volatiles actuales en RecoveryState* (R8).
    code.insert(code.end(), {0x49, 0x89, 0x60, 0x10}); // mov [r8+0x10], rsp
    code.insert(code.end(), {0x49, 0x89, 0x68, 0x18}); // mov [r8+0x18], rbp
    code.insert(code.end(), {0x49, 0x89, 0x58, 0x20}); // mov [r8+0x20], rbx
    code.insert(code.end(), {0x49, 0x89, 0x78, 0x28}); // mov [r8+0x28], rdi
    code.insert(code.end(), {0x49, 0x89, 0x70, 0x30}); // mov [r8+0x30], rsi
    code.insert(code.end(), {0x4D, 0x89, 0x60, 0x38}); // mov [r8+0x38], r12
    code.insert(code.end(), {0x4D, 0x89, 0x68, 0x40}); // mov [r8+0x40], r13
    code.insert(code.end(), {0x4D, 0x89, 0x70, 0x48}); // mov [r8+0x48], r14
    code.insert(code.end(), {0x4D, 0x89, 0x78, 0x50}); // mov [r8+0x50], r15

    code.insert(code.end(), {0x4C, 0x89, 0xC3}); // mov rbx, r8

    // lea rax, [rip + disp32] -> direccion de recovery_point
    const std::size_t lea_pos = code.size();
    code.insert(code.end(), {0x48, 0x8D, 0x05, 0x00, 0x00, 0x00, 0x00});
    const std::size_t lea_next = code.size();
    code.insert(code.end(), {0x48, 0x89, 0x43, 0x08}); // mov [rbx+0x08], rax (rip)

    // state->active = 1
    code.insert(code.end(), {0x48, 0xC7, 0x03, 0x01, 0x00, 0x00, 0x00}); // mov qword ptr [rbx], 1

    // Llamada Win64: fn(user_ctx)
    code.insert(code.end(), {0x48, 0x89, 0xC8}); // mov rax, rcx
    code.insert(code.end(), {0x48, 0x89, 0xD1}); // mov rcx, rdx
    code.insert(code.end(), {0xFF, 0xD0});       // call rax

    // Retorno normal: state->active = 0; state->out_result = rax; return 1
    code.insert(code.end(), {0x48, 0xC7, 0x03, 0x00, 0x00, 0x00, 0x00}); // mov qword ptr [rbx], 0
    code.insert(code.end(), {0x48, 0x89, 0x43, 0x58});                   // mov [rbx+0x58], rax
    code.insert(code.end(), {0xB8, 0x01, 0x00, 0x00, 0x00});             // mov eax, 1
    const std::size_t jmp_epilogue_pos = code.size();
    code.insert(code.end(), {0xEB, 0x00});                               // jmp short epilogue

    // recovery_point: VEH salto aqui tras restaurar RSP/RBP/RBX..R15.
    const std::size_t recovery_off = code.size();
    code.insert(code.end(), {0x31, 0xC0});                               // xor eax, eax (return 0)

    // epilogue:
    const std::size_t epilogue_off = code.size();
    code.insert(code.end(), {0x48, 0x83, 0xC4, 0x28}); // add rsp, 40
    code.insert(code.end(), {0x41, 0x5F}); // pop r15
    code.insert(code.end(), {0x41, 0x5E}); // pop r14
    code.insert(code.end(), {0x41, 0x5D}); // pop r13
    code.insert(code.end(), {0x41, 0x5C}); // pop r12
    code.push_back(0x5F);                  // pop rdi
    code.push_back(0x5E);                  // pop rsi
    code.push_back(0x5B);                  // pop rbx
    code.push_back(0x5D);                  // pop rbp
    code.push_back(0xC3);                  // ret

    const auto lea_disp = static_cast<std::int32_t>(recovery_off - lea_next);
    std::memcpy(code.data() + lea_pos + 3, &lea_disp, sizeof(lea_disp));
    code[jmp_epilogue_pos + 1] =
        static_cast<std::uint8_t>(epilogue_off - (jmp_epilogue_pos + 2));

    void* page = VirtualAlloc(nullptr, 4096, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE);
    if (page == nullptr) {
        out_error = "VirtualAlloc fallo al crear recovery stub de VehGuard";
        return nullptr;
    }
    std::memcpy(page, code.data(), code.size());
    DWORD old_protect = 0;
    if (VirtualProtect(page, 4096, PAGE_EXECUTE_READ, &old_protect) == 0) {
        VirtualFree(page, 0, MEM_RELEASE);
        out_error = "VirtualProtect(PAGE_EXECUTE_READ) fallo en VehGuard";
        return nullptr;
    }
    FlushInstructionCache(GetCurrentProcess(), page, code.size());
    return page;
}

using GuardedEntryThunkFn = std::uint64_t (*)(
    GuardedCallbackFn fn,
    void* user_ctx,
    VehGuard::RecoveryState* state);

void restore_to_host(EXCEPTION_POINTERS* ep, const VehGuard::RecoveryState* rs) noexcept {
    alignas(16) CONTEXT restore = *ep->ContextRecord;
    restore.ContextFlags = CONTEXT_FULL;
    restore.Rip = rs->rip;
    restore.Rsp = rs->rsp;
    restore.Rbp = rs->rbp;
    restore.Rbx = rs->rbx;
    restore.Rdi = rs->rdi;
    restore.Rsi = rs->rsi;
    restore.R12 = rs->r12;
    restore.R13 = rs->r13;
    restore.R14 = rs->r14;
    restore.R15 = rs->r15;
    RtlRestoreContext(&restore, nullptr);
}

const VehFaultReport kEmptyReport{};

// Fase 25: patron LLVM/PS5 TLS de 12 bytes (`data16 data16 data16 mov rax, qword ptr fs:[0]`).
constexpr std::uint8_t kFsZeroLoadPattern[12] = {
    0x66, 0x66, 0x66, 0x64, 0x48, 0x8B, 0x04, 0x25, 0x00, 0x00, 0x00, 0x00,
};
constexpr std::uint32_t kWin64TebTlsSlotsOffset = 0x1480u;

// Reserva una unica vez un slot TLS nativo de Windows (`idx < 64`) y verifica en runtime
// mediante `__readgsqword(0x1480 + idx * 8)` que el TEB x64 refleja el valor exacto.
DWORD get_verified_win_tls_slot() noexcept {
    static std::once_flag init_flag;
    static DWORD verified_slot = TLS_OUT_OF_INDEXES;
    std::call_once(init_flag, []() {
        const DWORD idx = TlsAlloc();
        if (idx == TLS_OUT_OF_INDEXES || idx >= 64u) {
            if (idx != TLS_OUT_OF_INDEXES) {
                TlsFree(idx);
            }
            return;
        }
        constexpr std::uint64_t kSentinel = 0x594F544549544C53ULL; // "YOTEITLS"
        void* prev = TlsGetValue(idx);
        if (TlsSetValue(idx, reinterpret_cast<void*>(kSentinel)) != 0) {
            const std::uint64_t observed = __readgsqword(kWin64TebTlsSlotsOffset + idx * 8u);
            TlsSetValue(idx, prev);
            if (observed == kSentinel) {
                verified_slot = idx;
                return;
            }
        }
        TlsFree(idx);
    });
    return verified_slot;
}

} // namespace

VehGuard::~VehGuard() {
    if (!skip_uninstall_on_destroy_) {
        uninstall();
    }
}

bool VehGuard::install(TlsContext* tls, std::string& out_error) {
    uninstall();

    main_thread_state_ = new GuestThreadVehState{};
    main_thread_state_->guard = this;
    main_thread_state_->tls = tls;
    main_thread_state_->guest_tid =
        (tls != nullptr && tls->guest_tid() != 0) ? tls->guest_tid() : TlsContext::kDefaultThreadSelf;
    main_thread_state_->win32_tid = GetCurrentThreadId();
    main_thread_state_->is_worker = false;

    recovery_stub_page_ = build_recovery_stub_page(out_error);
    if (recovery_stub_page_ == nullptr) {
        delete main_thread_state_;
        main_thread_state_ = nullptr;
        return false;
    }

    total_fs_emulated_.store(0, std::memory_order_relaxed);
    total_fs_tcb_.store(0, std::memory_order_relaxed);
    total_fs_tls_.store(0, std::memory_order_relaxed);
    total_syscalls_emulated_.store(0, std::memory_order_relaxed);
    total_demand_commits_.store(0, std::memory_order_relaxed);
    total_debug_traps_ignored_.store(0, std::memory_order_relaxed);
    clear_worker_fault_reports();
    reset_report();

    // Un UNICO Vectored Exception Handler para todo el proceso; cada hilo invitado
    // despacha usando su propio `GuestThreadVehState` en `thread_local`.
    veh_handle_ = AddVectoredExceptionHandler(
        1,
        reinterpret_cast<PVECTORED_EXCEPTION_HANDLER>(&VehGuard::vectored_handler));
    if (veh_handle_ == nullptr) {
        VirtualFree(recovery_stub_page_, 0, MEM_RELEASE);
        recovery_stub_page_ = nullptr;
        delete main_thread_state_;
        main_thread_state_ = nullptr;
        out_error = "AddVectoredExceptionHandler fallo en VehGuard::install";
        return false;
    }
    g_thread_veh_state = main_thread_state_;
    return true;
}

void VehGuard::uninstall() {
    {
        std::unique_lock<std::shared_mutex> lock(traps_mutex_);
        // Restaura los bytes originales `0F 05` de las trampas `INT3` que sigan
        // mapeadas en memoria comprometida para dejar la imagen invitada limpia.
        for (const auto& trap : syscall_traps_) {
            auto* code = reinterpret_cast<std::uint8_t*>(trap.first);
            MEMORY_BASIC_INFORMATION mbi{};
            if (VirtualQuery(code, &mbi, sizeof(mbi)) != 0 && mbi.State == MEM_COMMIT) {
                const auto region_end = reinterpret_cast<std::uintptr_t>(mbi.BaseAddress) + mbi.RegionSize;
                if (trap.first + 2 <= region_end && code[0] == 0xCC) {
                    DWORD old_protect = 0;
                    if (VirtualProtect(mbi.BaseAddress, mbi.RegionSize, PAGE_EXECUTE_READWRITE,
                                       &old_protect) != 0) {
                        code[0] = 0x0F;
                        code[1] = 0x05;
                        FlushInstructionCache(GetCurrentProcess(), code, 2);
                        DWORD restored = 0;
                        VirtualProtect(mbi.BaseAddress, mbi.RegionSize, old_protect, &restored);
                    }
                }
            }
        }
        syscall_traps_.clear();
        // Restaura los 12 bytes originales de los parches `fs:[0] -> gs:[...]` que sigan mapeados.
        for (const std::uint64_t patch_addr : fs_zero_patches_) {
            auto* code = reinterpret_cast<std::uint8_t*>(patch_addr);
            MEMORY_BASIC_INFORMATION mbi{};
            if (VirtualQuery(code, &mbi, sizeof(mbi)) != 0 && mbi.State == MEM_COMMIT) {
                const auto region_end = reinterpret_cast<std::uintptr_t>(mbi.BaseAddress) + mbi.RegionSize;
                if (patch_addr + sizeof(kFsZeroLoadPattern) <= region_end &&
                    code[0] == 0x65 && code[1] == 0x48 && code[2] == 0x8B &&
                    code[3] == 0x04 && code[4] == 0x25) {
                    DWORD old_protect = 0;
                    if (VirtualProtect(mbi.BaseAddress, mbi.RegionSize, PAGE_EXECUTE_READWRITE,
                                       &old_protect) != 0) {
                        std::memcpy(code, kFsZeroLoadPattern, sizeof(kFsZeroLoadPattern));
                        FlushInstructionCache(GetCurrentProcess(), code, sizeof(kFsZeroLoadPattern));
                        DWORD restored = 0;
                        VirtualProtect(mbi.BaseAddress, mbi.RegionSize, old_protect, &restored);
                    }
                }
            }
        }
        fs_zero_patches_.clear();
        syscall_dispatcher_ = nullptr;
        syscall_user_ctx_ = nullptr;
    }

    {
        std::lock_guard<std::mutex> lock(active_threads_mutex_);
        active_threads_.clear();
    }
    {
        std::unique_lock<std::shared_mutex> lock(guest_code_ranges_mutex_);
        guest_code_ranges_.clear();
    }
    if (g_thread_veh_state != nullptr && g_thread_veh_state->guard == this) {
        g_thread_veh_state = nullptr;
    }
    if (veh_handle_ != nullptr) {
        RemoveVectoredExceptionHandler(veh_handle_);
        veh_handle_ = nullptr;
    }
    if (recovery_stub_page_ != nullptr) {
        VirtualFree(recovery_stub_page_, 0, MEM_RELEASE);
        recovery_stub_page_ = nullptr;
    }
    delete main_thread_state_;
    main_thread_state_ = nullptr;
}

bool VehGuard::execute_guarded(GuardedCallbackFn fn, void* user_ctx, std::uint64_t& out_result) {
    out_result = 0;
    if (veh_handle_ == nullptr || recovery_stub_page_ == nullptr ||
        main_thread_state_ == nullptr || fn == nullptr) {
        return false;
    }

    main_thread_state_->win32_tid = GetCurrentThreadId();
    if (main_thread_state_->tls != nullptr && main_thread_state_->tls->guest_tid() != 0) {
        main_thread_state_->guest_tid = main_thread_state_->tls->guest_tid();
    }

    const DWORD win_tls_slot = get_verified_win_tls_slot();
    void* prev_win_tls = nullptr;
    const bool bind_win_tls = (win_tls_slot != TLS_OUT_OF_INDEXES &&
                               main_thread_state_->tls != nullptr &&
                               main_thread_state_->tls->is_initialized());
    if (bind_win_tls) {
        prev_win_tls = TlsGetValue(win_tls_slot);
        TlsSetValue(win_tls_slot, reinterpret_cast<void*>(main_thread_state_->tls->tcb_address()));
    }

    GuestThreadVehState* previous = g_thread_veh_state;
    g_thread_veh_state = main_thread_state_;
    main_thread_state_->recovery.active = 0;
    main_thread_state_->recovery.out_result = 0;
    register_active_thread(main_thread_state_->win32_tid, main_thread_state_);

    auto thunk = reinterpret_cast<GuardedEntryThunkFn>(recovery_stub_page_);
    const std::uint64_t completed = thunk(fn, user_ctx, &main_thread_state_->recovery);
    unregister_active_thread(main_thread_state_->win32_tid);
    main_thread_state_->recovery.active = 0;
    main_thread_state_->pending_guest_return_addr = 0;
    main_thread_state_->pending_guest_args_valid = false;
    main_thread_state_->pending_guest_rsp = 0;

    g_thread_veh_state = previous;
    if (bind_win_tls) {
        TlsSetValue(win_tls_slot, prev_win_tls);
    }
    if (completed != 0) {
        out_result = main_thread_state_->recovery.out_result;
        main_thread_state_->report.win32_tid = main_thread_state_->win32_tid;
        main_thread_state_->report.guest_tid = main_thread_state_->guest_tid;
        main_thread_state_->report.stop_reason = VehStopReason::NormalReturn;
        return true;
    }
    if (main_thread_state_->report.stop_reason == VehStopReason::ThreadExit) {
        out_result = main_thread_state_->report.thread_exit_value;
    }
    return false;
}

bool VehGuard::execute_guarded_on_thread(TlsContext* thread_tls,
                                         std::uint64_t guest_tid,
                                         GuardedCallbackFn fn,
                                         void* user_ctx,
                                         std::uint64_t& out_result,
                                         VehFaultReport& out_report) {
    out_result = 0;
    out_report = VehFaultReport{};
    if (veh_handle_ == nullptr || recovery_stub_page_ == nullptr || fn == nullptr) {
        return false;
    }

    // Cada hilo trabajador instala un `GuestThreadVehState` propio en su pila y lo
    // enlaza a `thread_local`, compartiendo el unico VEH del proceso sin colisiones.
    GuestThreadVehState local_state{};
    local_state.guard = this;
    local_state.tls = thread_tls;
    local_state.guest_tid = guest_tid;
    local_state.win32_tid = GetCurrentThreadId();
    local_state.is_worker = true;
    local_state.report.win32_tid = local_state.win32_tid;
    local_state.report.guest_tid = guest_tid;

    const DWORD win_tls_slot = get_verified_win_tls_slot();
    void* prev_win_tls = nullptr;
    const bool bind_win_tls = (win_tls_slot != TLS_OUT_OF_INDEXES &&
                               thread_tls != nullptr &&
                               thread_tls->is_initialized());
    if (bind_win_tls) {
        prev_win_tls = TlsGetValue(win_tls_slot);
        TlsSetValue(win_tls_slot, reinterpret_cast<void*>(thread_tls->tcb_address()));
    }

    GuestThreadVehState* previous = g_thread_veh_state;
    g_thread_veh_state = &local_state;
    register_active_thread(local_state.win32_tid, &local_state);

    auto thunk = reinterpret_cast<GuardedEntryThunkFn>(recovery_stub_page_);
    const std::uint64_t completed = thunk(fn, user_ctx, &local_state.recovery);
    unregister_active_thread(local_state.win32_tid);
    local_state.recovery.active = 0;

    g_thread_veh_state = previous;
    if (bind_win_tls) {
        TlsSetValue(win_tls_slot, prev_win_tls);
    }

    if (completed != 0) {
        out_result = local_state.recovery.out_result;
        local_state.report.stop_reason = VehStopReason::NormalReturn;
        out_report = local_state.report;
        return true;
    }

    out_report = local_state.report;
    if (local_state.report.stop_reason == VehStopReason::ThreadExit) {
        out_result = local_state.report.thread_exit_value;
        return true;
    }

    // Aislamiento de fallos en trabajadores: se registra fuera del contexto VEH
    // (sin tocar el heap dentro del handler) en un vector protegido por mutex.
    if (local_state.report.stop_reason == VehStopReason::Fault ||
        local_state.report.stop_reason == VehStopReason::Syscall) {
        record_worker_fault(local_state.report);
    }
    return false;
}

VehGuard* VehGuard::current() noexcept {
    return (g_thread_veh_state != nullptr) ? g_thread_veh_state->guard : nullptr;
}

TlsContext* VehGuard::current_thread_tls() noexcept {
    return (g_thread_veh_state != nullptr) ? g_thread_veh_state->tls : nullptr;
}

std::uint64_t VehGuard::current_guest_tid() noexcept {
    return (g_thread_veh_state != nullptr) ? g_thread_veh_state->guest_tid : 0ULL;
}

std::uint64_t VehGuard::current_errno_address() noexcept {
    TlsContext* tls = current_thread_tls();
    return (tls != nullptr) ? tls->errno_address() : 0ULL;
}

std::uint64_t VehGuard::current_dtv_entry(std::uint64_t module_id) noexcept {
    TlsContext* tls = current_thread_tls();
    return (tls != nullptr) ? tls->dtv_entry(module_id) : 0ULL;
}

void VehGuard::set_tls_context(TlsContext* tls) noexcept {
    if (main_thread_state_ != nullptr) {
        main_thread_state_->tls = tls;
        if (tls != nullptr && tls->guest_tid() != 0) {
            main_thread_state_->guest_tid = tls->guest_tid();
        }
        if (g_thread_veh_state == main_thread_state_ && tls != nullptr && tls->is_initialized()) {
            const DWORD win_tls_slot = get_verified_win_tls_slot();
            if (win_tls_slot != TLS_OUT_OF_INDEXES) {
                TlsSetValue(win_tls_slot, reinterpret_cast<void*>(tls->tcb_address()));
            }
        }
    }
}

void VehGuard::reset_report() noexcept {
    if (main_thread_state_ != nullptr) {
        main_thread_state_->report = VehFaultReport{};
        main_thread_state_->report.win32_tid = main_thread_state_->win32_tid;
        main_thread_state_->report.guest_tid = main_thread_state_->guest_tid;
        main_thread_state_->pending_guest_return_addr = 0;
        main_thread_state_->pending_guest_args_valid = false;
        main_thread_state_->pending_guest_rsp = 0;
        main_thread_state_->pending_thread_exit_value = 0;
    }
}

const VehFaultReport& VehGuard::report() const noexcept {
    return (main_thread_state_ != nullptr) ? main_thread_state_->report : kEmptyReport;
}

std::vector<VehFaultReport> VehGuard::worker_fault_reports() const {
    std::lock_guard<std::mutex> lock(worker_faults_mutex_);
    return worker_faults_;
}

void VehGuard::clear_worker_fault_reports() {
    std::lock_guard<std::mutex> lock(worker_faults_mutex_);
    worker_faults_.clear();
}

void VehGuard::record_worker_fault(const VehFaultReport& rep) {
    std::lock_guard<std::mutex> lock(worker_faults_mutex_);
    worker_faults_.push_back(rep);
}

void VehGuard::add_guest_code_range(std::uint64_t base, std::uint64_t size) {
    if (base == 0 || size == 0) {
        return;
    }
    std::unique_lock<std::shared_mutex> lock(guest_code_ranges_mutex_);
    guest_code_ranges_.emplace_back(base, base + size);
}

void VehGuard::clear_guest_code_ranges() {
    std::unique_lock<std::shared_mutex> lock(guest_code_ranges_mutex_);
    guest_code_ranges_.clear();
}

void VehGuard::register_active_thread(std::uint32_t win32_tid, GuestThreadVehState* state) {
    std::lock_guard<std::mutex> lock(active_threads_mutex_);
    for (auto& kv : active_threads_) {
        if (kv.first == win32_tid) {
            kv.second = state;
            return;
        }
    }
    active_threads_.emplace_back(win32_tid, state);
}

void VehGuard::unregister_active_thread(std::uint32_t win32_tid) {
    std::lock_guard<std::mutex> lock(active_threads_mutex_);
    for (auto it = active_threads_.begin(); it != active_threads_.end(); ++it) {
        if (it->first == win32_tid) {
            active_threads_.erase(it);
            return;
        }
    }
}

bool VehGuard::is_in_guest_code_range_locked(std::uint64_t rip) const noexcept {
    for (const auto& r : guest_code_ranges_) {
        if (rip >= r.first && rip < r.second) {
            return true;
        }
    }
    return false;
}

bool VehGuard::is_in_guest_code_range(std::uint64_t rip) const noexcept {
    std::shared_lock<std::shared_mutex> lock(guest_code_ranges_mutex_);
    return is_in_guest_code_range_locked(rip);
}

bool VehGuard::try_force_cooperative_stop_thread(void* os_thread_handle, std::uint32_t win32_tid) {
    if (os_thread_handle == nullptr || win32_tid == 0 || win32_tid == GetCurrentThreadId()) {
        return false;
    }

    // Regla anti-deadlock: NUNCA adquirir `active_threads_mutex_` (ni ningun otro lock o heap)
    // mientras el hilo destino este suspendido con `SuspendThread`. Copiamos primero el puntero
    // `target` y los rangos de codigo invitado a un arreglo fijo en pila antes de suspender.
    GuestThreadVehState* target = nullptr;
    std::pair<std::uint64_t, std::uint64_t> local_ranges[16]{};
    std::size_t local_range_count = 0;
    {
        std::lock_guard<std::mutex> lock(active_threads_mutex_);
        for (const auto& kv : active_threads_) {
            if (kv.first == win32_tid) {
                target = kv.second;
                break;
            }
        }
        if (target == nullptr) {
            return false;
        }
    }
    {
        std::shared_lock<std::shared_mutex> lock(guest_code_ranges_mutex_);
        const std::size_t n = guest_code_ranges_.size() < 16 ? guest_code_ranges_.size() : 16;
        for (std::size_t i = 0; i < n; ++i) {
            local_ranges[i] = guest_code_ranges_[i];
        }
        local_range_count = n;
    }

    auto in_local_guest_range = [&](std::uint64_t rip) noexcept -> bool {
        for (std::size_t i = 0; i < local_range_count; ++i) {
            if (rip >= local_ranges[i].first && rip < local_ranges[i].second) {
                return true;
            }
        }
        return false;
    };

    HANDLE h = static_cast<HANDLE>(os_thread_handle);
    if (SuspendThread(h) == static_cast<DWORD>(-1)) {
        return false;
    }

    bool redirected = false;
    // Si el hilo ya termino justo antes de `SuspendThread`, no tocamos `target` (vive en su pila).
    if (WaitForSingleObject(h, 0) != WAIT_OBJECT_0) {
        alignas(16) CONTEXT ctx{};
        ctx.ContextFlags = CONTEXT_FULL;
        // Solo redirigimos si el hilo sigue en codigo invitado puro: garantiza que sigue dentro
        // de `run_protected_guest_call` (su `GuestThreadVehState` esta vivo y sin locks del host).
        if (GetThreadContext(h, &ctx) != 0 && in_local_guest_range(ctx.Rip) &&
            target->recovery.active != 0) {
            const std::uint64_t guest_base = guest_base_.load(std::memory_order_acquire);
            VehFaultReport& rep = target->report;
            rep.fault_recovered = true;
            rep.fault_code = kCooperativeStopCode;
            rep.stop_reason = VehStopReason::StopRequested;
            rep.recovered_count += 1;
            fill_fault_report(nullptr, &ctx, guest_base, target->win32_tid, target->guest_tid, rep);
            target->recovery.active = 0;

            ctx.Rip = target->recovery.rip;
            ctx.Rsp = target->recovery.rsp;
            ctx.Rbp = target->recovery.rbp;
            ctx.Rbx = target->recovery.rbx;
            ctx.Rdi = target->recovery.rdi;
            ctx.Rsi = target->recovery.rsi;
            ctx.R12 = target->recovery.r12;
            ctx.R13 = target->recovery.r13;
            ctx.R14 = target->recovery.r14;
            ctx.R15 = target->recovery.r15;
            if (SetThreadContext(h, &ctx) != 0) {
                redirected = true;
            }
        }
    }

    ResumeThread(h);
    return redirected;
}

void VehGuard::set_pending_guest_context(const std::uint64_t* args6, std::uint64_t guest_rsp) noexcept {
    GuestThreadVehState* state = g_thread_veh_state;
    if (state == nullptr) {
        state = main_thread_state_;
    }
    if (state == nullptr) {
        return;
    }
    if (args6 != nullptr) {
        for (int i = 0; i < 6; ++i) {
            state->pending_guest_args[i] = args6[i];
        }
        state->pending_guest_args_valid = true;
    }
    state->pending_guest_rsp = guest_rsp;
}

void VehGuard::request_hle_limit_stop(std::uint64_t guest_return_addr) {
    GuestThreadVehState* state = g_thread_veh_state;
    if (state != nullptr) {
        state->pending_guest_return_addr = guest_return_addr;
    }
    RaiseException(kControlledStopCode, 0, 0, nullptr);
}

void VehGuard::request_cooperative_stop(std::uint64_t guest_return_addr) {
    GuestThreadVehState* state = g_thread_veh_state;
    if (state != nullptr) {
        state->pending_guest_return_addr = guest_return_addr;
    }
    RaiseException(kCooperativeStopCode, 0, 0, nullptr);
}

void VehGuard::request_thread_exit(std::uint64_t retval) {
    GuestThreadVehState* state = g_thread_veh_state;
    if (state != nullptr) {
        state->pending_thread_exit_value = retval;
    }
    RaiseException(kThreadExitCode, 0, 0, nullptr);
}

std::size_t VehGuard::syscall_trap_count() const noexcept {
    std::shared_lock<std::shared_mutex> lock(traps_mutex_);
    return syscall_traps_.size();
}

std::size_t VehGuard::fs_zero_patch_count() const noexcept {
    std::shared_lock<std::shared_mutex> lock(traps_mutex_);
    return fs_zero_patches_.size();
}

std::size_t VehGuard::patch_fs_zero_loads(std::uint64_t code_base, std::size_t code_size) {
    if (code_base == 0 || code_size < sizeof(kFsZeroLoadPattern)) {
        return 0;
    }
    const DWORD win_tls_slot = get_verified_win_tls_slot();
    if (win_tls_slot == TLS_OUT_OF_INDEXES || win_tls_slot >= 64u) {
        return 0;
    }
    const std::uint32_t gs_disp = kWin64TebTlsSlotsOffset + win_tls_slot * 8u;
    std::uint8_t replacement[12] = {
        0x65, 0x48, 0x8B, 0x04, 0x25, // mov rax, qword ptr gs:[disp32]
        static_cast<std::uint8_t>(gs_disp & 0xFFu),
        static_cast<std::uint8_t>((gs_disp >> 8) & 0xFFu),
        static_cast<std::uint8_t>((gs_disp >> 16) & 0xFFu),
        static_cast<std::uint8_t>((gs_disp >> 24) & 0xFFu),
        0x90, 0x90, 0x90, // nop; nop; nop
    };

    const std::uint64_t range_end = code_base + static_cast<std::uint64_t>(code_size);
    if (range_end < code_base) {
        return 0;
    }

    std::unique_lock<std::shared_mutex> lock(traps_mutex_);
    std::size_t patched_here = 0;
    std::uint64_t cursor = code_base;
    while (cursor < range_end) {
        MEMORY_BASIC_INFORMATION mbi{};
        if (VirtualQuery(reinterpret_cast<const void*>(cursor), &mbi, sizeof(mbi)) == 0 ||
            mbi.RegionSize == 0) {
            break;
        }
        const std::uint64_t reg_start = reinterpret_cast<std::uint64_t>(mbi.BaseAddress);
        const std::uint64_t reg_end = reg_start + static_cast<std::uint64_t>(mbi.RegionSize);
        const std::uint64_t scan_end = reg_end < range_end ? reg_end : range_end;
        const DWORD prot = mbi.Protect & 0xFFu;
        const bool is_exec_readable =
            mbi.State == MEM_COMMIT && (mbi.Protect & PAGE_GUARD) == 0 &&
            (prot == PAGE_EXECUTE_READ || prot == PAGE_EXECUTE_READWRITE ||
             prot == PAGE_EXECUTE_WRITECOPY);

        if (is_exec_readable && scan_end > cursor &&
            (scan_end - cursor) >= sizeof(kFsZeroLoadPattern)) {
            auto* base_ptr = reinterpret_cast<std::uint8_t*>(cursor);
            const std::size_t scan_len = static_cast<std::size_t>(scan_end - cursor);
            std::vector<std::size_t> match_offsets;
            for (std::size_t i = 0; i + sizeof(kFsZeroLoadPattern) <= scan_len;) {
                if (base_ptr[i] == kFsZeroLoadPattern[0] &&
                    std::memcmp(base_ptr + i, kFsZeroLoadPattern, sizeof(kFsZeroLoadPattern)) == 0) {
                    match_offsets.push_back(i);
                    i += sizeof(kFsZeroLoadPattern);
                } else {
                    ++i;
                }
            }
            if (!match_offsets.empty()) {
                DWORD old_protect = 0;
                if (VirtualProtect(mbi.BaseAddress, mbi.RegionSize, PAGE_EXECUTE_READWRITE,
                                   &old_protect) != 0) {
                    for (const std::size_t off : match_offsets) {
                        std::memcpy(base_ptr + off, replacement, sizeof(replacement));
                        fs_zero_patches_.push_back(cursor + static_cast<std::uint64_t>(off));
                        ++patched_here;
                    }
                    FlushInstructionCache(GetCurrentProcess(), base_ptr, scan_len);
                    DWORD restored = 0;
                    VirtualProtect(mbi.BaseAddress, mbi.RegionSize, old_protect, &restored);
                }
            }
        }

        if (reg_end <= cursor) {
            break;
        }
        cursor = reg_end;
    }
    return patched_here;
}

bool VehGuard::is_syscall_trap_locked(std::uint64_t addr) const noexcept {
    for (const auto& trap : syscall_traps_) {
        if (trap.first == addr) {
            return true;
        }
    }
    return false;
}

bool VehGuard::arm_syscall_trap(std::uint64_t addr, std::string& out_error) {
    if (addr == 0) {
        out_error = "arm_syscall_trap: direccion nula";
        return false;
    }
    std::unique_lock<std::shared_mutex> lock(traps_mutex_);
    if (is_syscall_trap_locked(addr)) {
        return true;
    }

    auto* code = reinterpret_cast<std::uint8_t*>(addr);
    MEMORY_BASIC_INFORMATION mbi{};
    if (VirtualQuery(code, &mbi, sizeof(mbi)) == 0 || mbi.State != MEM_COMMIT) {
        out_error = "arm_syscall_trap: pagina no comprometida";
        return false;
    }
    const auto page = reinterpret_cast<std::uintptr_t>(mbi.BaseAddress);
    const auto region_end = page + mbi.RegionSize;
    if (addr + 2 > region_end) {
        out_error = "arm_syscall_trap: la instruccion cruza el limite de la region";
        return false;
    }
    if (code[0] != 0x0F || code[1] != 0x05) {
        out_error = "arm_syscall_trap: los bytes no son `syscall` (0F 05)";
        return false;
    }

    DWORD old_protect = 0;
    if (VirtualProtect(mbi.BaseAddress, mbi.RegionSize, PAGE_EXECUTE_READWRITE,
                       &old_protect) == 0) {
        out_error = "arm_syscall_trap: VirtualProtect(PAGE_EXECUTE_READWRITE) fallo";
        return false;
    }
    code[0] = 0xCC; // INT3 -> excepcion determinista antes de la llamada al kernel
    code[1] = 0x90; // NOP de relleno
    FlushInstructionCache(GetCurrentProcess(), code, 2);
    DWORD restored = 0;
    VirtualProtect(mbi.BaseAddress, mbi.RegionSize, old_protect, &restored);

    syscall_traps_.emplace_back(addr, static_cast<std::uint8_t>(0x0F));
    return true;
}

long __stdcall VehGuard::vectored_handler(void* exception_pointers) {
    auto* ep = static_cast<EXCEPTION_POINTERS*>(exception_pointers);
    if (ep == nullptr || ep->ExceptionRecord == nullptr || ep->ContextRecord == nullptr) {
        return EXCEPTION_CONTINUE_SEARCH;
    }

    // Despacho multihilo via `thread_local`: los hilos ajenos al invitado no tienen
    // `GuestThreadVehState` vinculado y salen inmediatamente.
    GuestThreadVehState* state = g_thread_veh_state;
    if (state == nullptr || state->guard == nullptr || GetCurrentThreadId() != state->win32_tid) {
        return EXCEPTION_CONTINUE_SEARCH;
    }

    VehGuard* guard = state->guard;
    const DWORD code = ep->ExceptionRecord->ExceptionCode;
    const std::uint64_t guest_base = guard->guest_base_.load(std::memory_order_acquire);

    // 0. Parada controlada: limite HLE, apagado cooperativo (`stop_requested`) o `scePthreadExit`.
    if ((code == kControlledStopCode || code == kCooperativeStopCode || code == kThreadExitCode) &&
        state->recovery.active != 0) {
        state->recovery.active = 0;
        VehFaultReport& rep = state->report;
        rep.fault_recovered = true;
        rep.win32_tid = state->win32_tid;
        rep.guest_tid = state->guest_tid;
        rep.fault_code = code;
        rep.guest_base = guest_base;
        if (code == kThreadExitCode) {
            rep.stop_reason = VehStopReason::ThreadExit;
            rep.thread_exit_value = state->pending_thread_exit_value;
        } else if (code == kCooperativeStopCode) {
            rep.stop_reason = VehStopReason::StopRequested;
        } else {
            rep.stop_reason = VehStopReason::HleCallLimit;
        }
        const std::uint64_t guest_rip = state->pending_guest_return_addr;
        rep.fault_rip = guest_rip;
        rep.fault_rip_offset = (guest_base != 0 && guest_rip >= guest_base)
                                   ? (guest_rip - guest_base)
                                   : 0;
        rep.fault_address = 0;
        rep.access_type = 0;
        if (guest_rip != 0) {
            capture_instruction_bytes(guest_rip, rep);
        }
        if (state->pending_guest_args_valid) {
            rep.rdi = state->pending_guest_args[0];
            rep.rsi = state->pending_guest_args[1];
            rep.rdx = state->pending_guest_args[2];
            rep.rcx = state->pending_guest_args[3];
            rep.r8 = state->pending_guest_args[4];
            rep.r9 = state->pending_guest_args[5];
        } else {
            rep.rax = ep->ContextRecord->Rax;
            rep.rcx = ep->ContextRecord->Rcx;
            rep.rdx = ep->ContextRecord->Rdx;
            rep.rdi = ep->ContextRecord->Rdi;
            rep.rsi = ep->ContextRecord->Rsi;
            rep.r8 = ep->ContextRecord->R8;
            rep.r9 = ep->ContextRecord->R9;
        }
        rep.rsp = state->pending_guest_rsp;
        rep.recovered_count += 1;
        restore_to_host(ep, &state->recovery);
        return EXCEPTION_CONTINUE_EXECUTION;
    }

    const bool is_hardware_fault =
        (code == EXCEPTION_ACCESS_VIOLATION ||
         code == EXCEPTION_PRIV_INSTRUCTION ||
         code == EXCEPTION_ILLEGAL_INSTRUCTION ||
         code == EXCEPTION_INT_DIVIDE_BY_ZERO ||
         code == EXCEPTION_STACK_OVERFLOW);

    // 0.b. Trampa `INT3` sobre `syscall` (`0F 05`) del invitado (thread-safe via shared_lock).
    if (code == EXCEPTION_BREAKPOINT) {
        bool is_trap = false;
        SyscallDispatchFn dispatcher = nullptr;
        void* user_ctx = nullptr;
        {
            std::shared_lock<std::shared_mutex> lock(guard->traps_mutex_);
            is_trap = guard->is_syscall_trap_locked(ep->ContextRecord->Rip);
            if (is_trap) {
                dispatcher = guard->syscall_dispatcher_;
                user_ctx = guard->syscall_user_ctx_;
            }
        }
        if (is_trap) {
            if (dispatcher != nullptr) {
                SyscallRegs regs{};
                regs.num = ep->ContextRecord->Rax;
                regs.args[0] = ep->ContextRecord->Rdi;
                regs.args[1] = ep->ContextRecord->Rsi;
                regs.args[2] = ep->ContextRecord->Rdx;
                regs.args[3] = ep->ContextRecord->R10;
                regs.args[4] = ep->ContextRecord->R8;
                regs.args[5] = ep->ContextRecord->R9;
                regs.rip = ep->ContextRecord->Rip;
                regs.rsp = ep->ContextRecord->Rsp;

                std::uint64_t ret = 0;
                bool carry_error = false;
                if (dispatcher(regs, ret, carry_error, user_ctx)) {
                    ep->ContextRecord->Rax = ret;
                    if (carry_error) {
                        ep->ContextRecord->EFlags |= 0x1u;
                    } else {
                        ep->ContextRecord->EFlags &= ~0x1u;
                    }
                    ep->ContextRecord->Rip += 2;
                    state->report.syscalls_emulated += 1;
                    state->report.last_syscall_num = regs.num;
                    state->report.last_syscall_ret = ret;
                    guard->total_syscalls_emulated_.fetch_add(1, std::memory_order_relaxed);
                    return EXCEPTION_CONTINUE_EXECUTION;
                }
            }
            if (state->recovery.active != 0) {
                state->recovery.active = 0;
                VehFaultReport& rep = state->report;
                rep.fault_recovered = true;
                rep.fault_code = code;
                rep.recovered_count += 1;
                fill_fault_report(ep->ExceptionRecord, ep->ContextRecord, guest_base,
                                  state->win32_tid, state->guest_tid, rep);
                rep.instruction_bytes[0] = 0x0F;
                rep.instruction_bytes[1] = 0x05;
                rep.instruction_bytes_valid = 2;
                rep.is_syscall = true;
                rep.stop_reason = VehStopReason::Syscall;
                restore_to_host(ep, &state->recovery);
                return EXCEPTION_CONTINUE_EXECUTION;
            }
        }
    }

    if (!is_hardware_fault) {
        return EXCEPTION_CONTINUE_SEARCH;
    }

    // 1. Emulacion transparente de `FS:` usando el `TlsContext` privado del hilo actual.
    bool is_tls_neg = false;
    if (code == EXCEPTION_ACCESS_VIOLATION &&
        try_emulate_fs_instruction(ep->ContextRecord, state->tls, state->report, is_tls_neg)) {
        guard->total_fs_emulated_.fetch_add(1, std::memory_order_relaxed);
        if (is_tls_neg) {
            guard->total_fs_tls_.fetch_add(1, std::memory_order_relaxed);
        } else {
            guard->total_fs_tcb_.fetch_add(1, std::memory_order_relaxed);
        }
        return EXCEPTION_CONTINUE_EXECUTION;
    }

    // 1.a. Emulacion fiel de `int 0x41` (`cd 41`, __builtin_debugtrap / SCE_BREAK) en modo PS5 retail:
    //      sin debugger conectado, el kernel PS5 lo ignora reanudando en `RIP + 2`. `int 0x42` (`cd 42`)
    //      y `ud2` (`0f 0b`) NO se ignoran y siguen cayendo en `VehStopReason::Fault`.
    if (code == EXCEPTION_ACCESS_VIOLATION && ep->ExceptionRecord->NumberParameters >= 2 &&
        ep->ContextRecord != nullptr) {
        const std::uint64_t access_type = ep->ExceptionRecord->ExceptionInformation[0];
        const std::uint64_t fault_addr = ep->ExceptionRecord->ExceptionInformation[1];
        const std::uint64_t cur_rip = ep->ContextRecord->Rip;
        if (access_type == 0 && fault_addr == ~0ULL && cur_rip != 0 &&
            guard->is_in_guest_code_range(cur_rip)) {
            std::uint8_t instr[2]{};
            if (copy_readable_code_bytes(reinterpret_cast<const std::uint8_t*>(cur_rip), instr, 2) == 2 &&
                instr[0] == 0xCD && instr[1] == 0x41) {
                constexpr std::uint32_t kMaxBurstSameRip = 1024;
                const std::uint64_t now_ms = GetTickCount64();
                if (cur_rip == state->last_debug_trap_rip &&
                    now_ms >= state->last_debug_trap_ms &&
                    (now_ms - state->last_debug_trap_ms) < 50ULL) {
                    state->debug_trap_same_rip_streak += 1;
                } else {
                    state->last_debug_trap_rip = cur_rip;
                    state->last_debug_trap_ms = now_ms;
                    state->debug_trap_same_rip_streak = 1;
                }
                if (state->debug_trap_same_rip_streak <= kMaxBurstSameRip) {
                    ep->ContextRecord->Rip = cur_rip + 2;
                    state->report.debug_traps_ignored += 1;
                    state->report.last_debug_trap_offset =
                        (guest_base != 0 && cur_rip >= guest_base) ? (cur_rip - guest_base) : 0;
                    guard->total_debug_traps_ignored_.fetch_add(1, std::memory_order_relaxed);
                    return EXCEPTION_CONTINUE_EXECUTION;
                }
            }
        }
    }

    // 1.b. Paginado bajo demanda (demand-commit) thread-safe sobre rangos `MEM_RESERVE` privados
    //      `PAGE_READWRITE` creados por `sceKernelBatchMap` (>= 4 GiB).
    std::uint32_t demand_commit_last_error = 0;
    if (code == EXCEPTION_ACCESS_VIOLATION && ep->ExceptionRecord->NumberParameters >= 2) {
        const std::uint64_t access_type = ep->ExceptionRecord->ExceptionInformation[0];
        const std::uint64_t fault_addr = ep->ExceptionRecord->ExceptionInformation[1];
        if (fault_addr >= 0x100000000ULL && (access_type == 0 || access_type == 1)) {
            std::lock_guard<std::mutex> lock(guard->demand_commit_mutex_);
            MEMORY_BASIC_INFORMATION mbi{};
            if (VirtualQuery(reinterpret_cast<const void*>(fault_addr), &mbi, sizeof(mbi)) != 0) {
                const std::uintptr_t chunk_base_aligned =
                    static_cast<std::uintptr_t>(fault_addr) & ~std::uintptr_t(0xFFFF);
                const std::uintptr_t chunk_end_aligned = chunk_base_aligned + (64 * 1024);
                if (mbi.State == MEM_RESERVE && mbi.Type == MEM_PRIVATE &&
                    (mbi.AllocationProtect & 0xFF) == PAGE_READWRITE) {
                    const std::uintptr_t region_start = reinterpret_cast<std::uintptr_t>(mbi.BaseAddress);
                    const std::uintptr_t region_end = region_start + mbi.RegionSize;
                    const std::uintptr_t chunk_base =
                        (chunk_base_aligned < region_start) ? region_start : chunk_base_aligned;
                    const std::uintptr_t commit_end =
                        (chunk_end_aligned < region_end) ? chunk_end_aligned : region_end;
                    const std::size_t commit_len =
                        (commit_end > chunk_base) ? static_cast<std::size_t>(commit_end - chunk_base) : 0;
                    if (commit_len > 0) {
                        if (VirtualAlloc(reinterpret_cast<void*>(chunk_base), commit_len, MEM_COMMIT,
                                         PAGE_READWRITE) != nullptr) {
                            state->last_commit_retry_rip = 0;
                            state->last_commit_retry_addr = 0;
                            state->report.demand_commits += 1;
                            guard->total_demand_commits_.fetch_add(1, std::memory_order_relaxed);
                            return EXCEPTION_CONTINUE_EXECUTION;
                        }
                        demand_commit_last_error = GetLastError();
                    }
                } else if (mbi.State == MEM_COMMIT && mbi.Type == MEM_PRIVATE &&
                           (mbi.Protect & PAGE_GUARD) == 0) {
                    const DWORD prot = mbi.Protect & 0xFFu;
                    const bool writable_ok =
                        (prot == PAGE_READWRITE || prot == PAGE_EXECUTE_READWRITE);
                    const bool readable_ok =
                        writable_ok || prot == PAGE_READONLY || prot == PAGE_EXECUTE_READ;
                    const bool access_ok = (access_type == 1) ? writable_ok : readable_ok;
                    if (access_ok) {
                        // Otro hilo (VEH o Rust) comprometio la pagina concurrentemente.
                        // Reintentar como maximo 1 vez consecutiva por par (rip, fault_addr).
                        const std::uint64_t cur_rip =
                            (ep->ContextRecord != nullptr) ? ep->ContextRecord->Rip : 0ULL;
                        if (cur_rip != state->last_commit_retry_rip ||
                            fault_addr != state->last_commit_retry_addr) {
                            state->last_commit_retry_rip = cur_rip;
                            state->last_commit_retry_addr = fault_addr;
                            return EXCEPTION_CONTINUE_EXECUTION;
                        }
                    }
                }
            }
        }
    }

    // 2. Recuperacion determinista en el hilo actual sin tumbar el proceso ni otros hilos.
    if (state->recovery.active != 0) {
        state->recovery.active = 0;
        VehFaultReport& rep = state->report;
        rep.fault_recovered = true;
        rep.fault_code = code;
        rep.recovered_count += 1;
        fill_fault_report(ep->ExceptionRecord, ep->ContextRecord, guest_base,
                          state->win32_tid, state->guest_tid, rep);
        rep.fault_last_error = demand_commit_last_error;
        const std::uint64_t sentinel = guard->return_sentinel_addr_.load(std::memory_order_acquire);
        if (rep.is_syscall ||
            ((code == EXCEPTION_ILLEGAL_INSTRUCTION || code == EXCEPTION_PRIV_INSTRUCTION) &&
             rep.instruction_bytes_valid >= 2 &&
             rep.instruction_bytes[0] == 0x0F && rep.instruction_bytes[1] == 0x05)) {
            rep.is_syscall = true;
            rep.stop_reason = VehStopReason::Syscall;
        } else if (sentinel != 0 && rep.fault_rip == sentinel) {
            rep.stop_reason = VehStopReason::NormalReturn;
        } else {
            rep.stop_reason = VehStopReason::Fault;
        }
        restore_to_host(ep, &state->recovery);
        return EXCEPTION_CONTINUE_EXECUTION;
    }

    return EXCEPTION_CONTINUE_SEARCH;
}

} // namespace yotei::abi
