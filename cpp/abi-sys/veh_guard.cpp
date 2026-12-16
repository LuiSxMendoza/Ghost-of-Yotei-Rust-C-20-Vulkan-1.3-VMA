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

#include <cstring>
#include <vector>

// RtlRestoreContext se exporta desde ntdll.dll (enlazado en CMakeLists.txt).
extern "C" __declspec(dllimport) void __stdcall RtlRestoreContext(
    PCONTEXT context_record,
    PEXCEPTION_RECORD exception_record);

namespace yotei::abi {

namespace {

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

// Codigo de excepcion `STATUS_GUARD_PAGE_VIOLATION` de Windows (0x80000001).
// En Windows x64 el opcode `syscall` (0F 05) es valido en user-mode y NO genera
// excepcion, por lo que el invitado ejecutaria una llamada al kernel real. Para
// detenernos de forma determinista ANTES de esa instruccion la armamos como trampa
// `INT3` (`VehGuard::arm_syscall_trap`), que el VEH clasifica como `VehStopReason::Syscall`.
constexpr std::uint32_t kGuardPageViolation = 0x80000001u;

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
    // Calcula cuantos bytes se pueden leer de forma segura dentro de la region comprometida.
    MEMORY_BASIC_INFORMATION mbi{};
    if (VirtualQuery(code, &mbi, sizeof(mbi)) == 0 || mbi.State != MEM_COMMIT) {
        return;
    }
    const DWORD original_protect = mbi.Protect;
    bool guard_cleared = false;
    if ((original_protect & PAGE_GUARD) != 0) {
        DWORD old_protect = 0;
        if (VirtualProtect(mbi.BaseAddress, mbi.RegionSize,
                           original_protect & ~static_cast<DWORD>(PAGE_GUARD),
                           &old_protect) != 0) {
            guard_cleared = true;
        }
    }
    const auto region_start = reinterpret_cast<std::uintptr_t>(mbi.BaseAddress);
    const auto region_end = region_start + mbi.RegionSize;
    const auto rip_addr = reinterpret_cast<std::uintptr_t>(code);

    // Ventana previa: hasta 32 bytes antes de RIP sin cruzar la frontera inferior de la region.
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
    if (guard_cleared) {
        DWORD restored = 0;
        VirtualProtect(mbi.BaseAddress, mbi.RegionSize, original_protect, &restored);
    }
}

// Rellena el bloque forense comun a partir del CONTEXT/EXCEPTION_RECORD en el punto de parada.
void fill_fault_report(const EXCEPTION_RECORD* record,
                       const CONTEXT* ctx,
                       std::uint64_t guest_base,
                       VehFaultReport& out) noexcept {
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
    out.rsp = ctx->Rsp;
    capture_instruction_bytes(ctx->Rip, out);
    if (record != nullptr) {
        out.fault_code = record->ExceptionCode;
        if (record->ExceptionCode == EXCEPTION_ACCESS_VIOLATION && record->NumberParameters >= 2) {
            out.access_type = record->ExceptionInformation[0];
            out.fault_address = record->ExceptionInformation[1];
        } else {
            out.access_type = 0;
            out.fault_address = 0;
        }
    }
}

// Rellena el bloque forense comun a partir del CONTEXT/EXCEPTION_RECORD en el punto de parada.

// Puntero por hilo al `VehGuard` activo para aislar por completo otros hilos (driver Vulkan, etc.).
thread_local VehGuard* g_active_veh_guard = nullptr;

// Lee un registro GPR de 64 bits de `CONTEXT` usando el indice de codificacion x86-64 (0..15).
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

// Actualiza los flags ZF/SF/CF/OF basicos tras una operacion entera (CMP/SUB/XOR/ADD).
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

// Decodifica y emula instrucciones de memoria con prefijo `FS:` (0x64) en x86-64.
// En Windows x64 la base de `FS` es 0, por lo que `mov rax, fs:[0x28]` dispara AV en 0x28.
// Esta funcion traduce el operando de memoria al bloque `TlsContext` del invitado.
bool try_emulate_fs_instruction(CONTEXT* ctx, TlsContext* tls, VehFaultReport& report) noexcept {
    if (tls == nullptr || !tls->is_initialized() || ctx == nullptr || ctx->Rip == 0) {
        return false;
    }

    const auto* code = reinterpret_cast<const std::uint8_t*>(ctx->Rip);
    constexpr std::size_t kMaxInstrBytes = 15;
    std::size_t pos = 0;

    bool has_fs = false;
    bool has_66 = false;
    bool has_67 = false;
    std::uint8_t rex = 0;

    // 1. Prefijos legacy (hasta 4-5 bytes)
    while (pos < kMaxInstrBytes) {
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

    if (!has_fs || has_67 || pos >= kMaxInstrBytes) {
        return false;
    }

    // 2. Prefijo REX opcional (0x40..0x4F)
    if ((code[pos] & 0xF0) == 0x40) {
        rex = code[pos];
        ++pos;
        if (pos >= kMaxInstrBytes) {
            return false;
        }
    }

    const bool rex_w = (rex & 0x08) != 0;
    const bool rex_r = (rex & 0x04) != 0;
    const bool rex_x = (rex & 0x02) != 0;
    const bool rex_b = (rex & 0x01) != 0;

    const std::uint8_t opcode = code[pos++];
    if (pos >= kMaxInstrBytes) {
        return false;
    }

    // Solo opcodes de 1 byte de memoria/registro de uso comun en TLS/canary PS5.
    const bool supported_opcode =
        (opcode == 0x8B || opcode == 0x89 || opcode == 0x33 || opcode == 0x3B ||
         opcode == 0x39 || opcode == 0x03 || opcode == 0x2B || opcode == 0xC7 ||
         opcode == 0x83);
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

    // 3. Calculo del desplazamiento efectivo relativo a FS:[ea].
    std::int64_t fs_ea = 0;

    if (rm_raw == 4) {
        if (pos >= kMaxInstrBytes) {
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
            // [disp32] absoluto relativo a FS (patron clasico `fs:[0x28]` en x86-64: SIB=0x25).
            if (pos + 4 > kMaxInstrBytes) return false;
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
        if (pos + 1 > kMaxInstrBytes) return false;
        const auto disp8 = static_cast<std::int8_t>(code[pos++]);
        fs_ea += disp8;
    } else if (mod == 2) {
        if (pos + 4 > kMaxInstrBytes) return false;
        std::int32_t disp32 = 0;
        std::memcpy(&disp32, code + pos, 4);
        pos += 4;
        fs_ea += disp32;
    }

    const std::size_t op_bytes = rex_w ? 8 : (has_66 ? 2 : 4);
    std::int64_t imm_val = 0;
    if (opcode == 0xC7) {
        if ((modrm & 0x38) != 0) return false;
        if (pos + 4 > kMaxInstrBytes) return false;
        std::int32_t imm32 = 0;
        std::memcpy(&imm32, code + pos, 4);
        pos += 4;
        imm_val = imm32;
    } else if (opcode == 0x83) {
        if (((modrm >> 3) & 0x7) != 7) return false;
        if (pos + 1 > kMaxInstrBytes) return false;
        imm_val = static_cast<std::int8_t>(code[pos++]);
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
        } else {
            const std::uint64_t old = get_gpr(ctx, reg_field);
            set_gpr(ctx, reg_field, (old & ~0xFFFFULL) | (v & 0xFFFFULL));
        }
    };
    const std::uint64_t width_mask = (op_bytes == 8) ? ~0ULL : ((1ULL << (op_bytes * 8)) - 1);
    const std::uint64_t reg_val = get_gpr(ctx, reg_field) & width_mask;

    switch (opcode) {
        case 0x8B: // mov r, fs:[m]
            write_reg(read_mem());
            break;
        case 0x89: // mov fs:[m], r
            write_mem(reg_val);
            break;
        case 0xC7: // mov fs:[m], imm32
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
        case 0x83: { // cmp fs:[m], imm8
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
    // Separacion forense: offsets negativos = .tdata/.tbss (PT_TLS, Variante II);
    // offsets positivos = campos del TCB (self, DTV, canario, errno).
    if (fs_ea < 0) {
        report.fs_emulated_tls_count += 1;
    } else {
        report.fs_emulated_tcb_count += 1;
    }
    return true;
}

// Emite el thunk Win64 de recuperacion:
//   uint64_t guarded_entry(RCX=fn, RDX=user_ctx, R8=RecoveryState*)
// Retorna 1 si `fn(user_ctx)` termino normalmente (escribiendo el retorno en `state->out_result`),
// o 0 si el VEH salto directamente a la etiqueta `recovery_point`.
void* build_recovery_stub_page(std::string& out_error) {
    std::vector<std::uint8_t> code;
    code.reserve(256);

    // Prologo: 8 pushes -> RSP%16 == 0? Veamos:
    // Al entrar al thunk: RSP%16 == 8 (return address).
    // 8 pushes (rbp, rbx, rsi, rdi, r12, r13, r14, r15) -> 8 * 8 = 64B -> RSP%16 == 8.
    // sub rsp, 40 (32B shadow space + 8B alineamiento) -> RSP%16 == 0!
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

    // Guardamos los registros actuales en RecoveryState* (R8).
    code.insert(code.end(), {0x49, 0x89, 0x60, 0x10}); // mov [r8+0x10], rsp
    code.insert(code.end(), {0x49, 0x89, 0x68, 0x18}); // mov [r8+0x18], rbp
    code.insert(code.end(), {0x49, 0x89, 0x58, 0x20}); // mov [r8+0x20], rbx
    code.insert(code.end(), {0x49, 0x89, 0x78, 0x28}); // mov [r8+0x28], rdi
    code.insert(code.end(), {0x49, 0x89, 0x70, 0x30}); // mov [r8+0x30], rsi
    code.insert(code.end(), {0x4D, 0x89, 0x60, 0x38}); // mov [r8+0x38], r12
    code.insert(code.end(), {0x4D, 0x89, 0x68, 0x40}); // mov [r8+0x40], r13
    code.insert(code.end(), {0x4D, 0x89, 0x70, 0x48}); // mov [r8+0x48], r14
    code.insert(code.end(), {0x4D, 0x89, 0x78, 0x50}); // mov [r8+0x50], r15

    // Guardamos R8 en RBX (callee-saved y ya respaldado en pila y en state->rbx).
    code.insert(code.end(), {0x4C, 0x89, 0xC3}); // mov rbx, r8

    // lea rax, [rip + disp32] -> direccion de recovery_point
    const std::size_t lea_pos = code.size();
    code.insert(code.end(), {0x48, 0x8D, 0x05, 0x00, 0x00, 0x00, 0x00});
    const std::size_t lea_next = code.size();
    code.insert(code.end(), {0x48, 0x89, 0x43, 0x08}); // mov [rbx+0x08], rax (rip)

    // state->active = 1
    code.insert(code.end(), {0x48, 0xC7, 0x03, 0x01, 0x00, 0x00, 0x00}); // mov qword ptr [rbx], 1

    // Llamada Win64: fn(user_ctx) -> RCX estaba con fn, RDX con user_ctx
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

} // namespace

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

using GuardedEntryThunkFn = std::uint64_t (*)(
    GuardedCallbackFn fn,
    void* user_ctx,
    VehGuard::RecoveryState* state);

// Restaura el flujo al thunk de recuperacion del host usando `RtlRestoreContext`
// (no retorna: salta directamente a la etiqueta `recovery_point` del stub con la
// pila y los registros no volatiles capturados antes de invocar al invitado).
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

VehGuard::~VehGuard() {
    uninstall();
}

bool VehGuard::install(TlsContext* tls, std::string& out_error) {
    uninstall();

    recovery_state_ = new RecoveryState{};
    recovery_stub_page_ = build_recovery_stub_page(out_error);
    if (recovery_stub_page_ == nullptr) {
        delete recovery_state_;
        recovery_state_ = nullptr;
        return false;
    }

    tls_ = tls;
    owner_thread_id_ = GetCurrentThreadId();
    reset_report();

    veh_handle_ = AddVectoredExceptionHandler(
        1,
        reinterpret_cast<PVECTORED_EXCEPTION_HANDLER>(&VehGuard::vectored_handler));
    if (veh_handle_ == nullptr) {
        VirtualFree(recovery_stub_page_, 0, MEM_RELEASE);
        recovery_stub_page_ = nullptr;
        delete recovery_state_;
        recovery_state_ = nullptr;
        out_error = "AddVectoredExceptionHandler fallo en VehGuard::install";
        return false;
    }
    g_active_veh_guard = this;
    return true;
}

void VehGuard::uninstall() {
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
    syscall_dispatcher_ = nullptr;
    syscall_user_ctx_ = nullptr;

    if (g_active_veh_guard == this) {
        g_active_veh_guard = nullptr;
    }
    if (veh_handle_ != nullptr) {
        RemoveVectoredExceptionHandler(veh_handle_);
        veh_handle_ = nullptr;
    }
    if (recovery_stub_page_ != nullptr) {
        VirtualFree(recovery_stub_page_, 0, MEM_RELEASE);
        recovery_stub_page_ = nullptr;
    }
    delete recovery_state_;
    recovery_state_ = nullptr;
    tls_ = nullptr;
    owner_thread_id_ = 0;
}

bool VehGuard::execute_guarded(GuardedCallbackFn fn, void* user_ctx, std::uint64_t& out_result) {
    out_result = 0;
    if (veh_handle_ == nullptr || recovery_stub_page_ == nullptr || recovery_state_ == nullptr || fn == nullptr) {
        return false;
    }

    VehGuard* previous = g_active_veh_guard;
    g_active_veh_guard = this;
    recovery_state_->active = 0;
    recovery_state_->out_result = 0;

    auto thunk = reinterpret_cast<GuardedEntryThunkFn>(recovery_stub_page_);
    const std::uint64_t completed = thunk(fn, user_ctx, recovery_state_);
    recovery_state_->active = 0;
    pending_guest_return_addr_ = 0;
    pending_guest_args_valid_ = false;
    pending_guest_rsp_ = 0;

    g_active_veh_guard = previous;
    if (completed != 0) {
        out_result = recovery_state_->out_result;
        report_.stop_reason = VehStopReason::NormalReturn;
        return true;
    }
    return false;
}

VehGuard* VehGuard::current() noexcept {
    return g_active_veh_guard;
}

void VehGuard::reset_report() noexcept {
    report_ = VehFaultReport{};
    pending_guest_return_addr_ = 0;
    pending_guest_args_valid_ = false;
    pending_guest_rsp_ = 0;
}

void VehGuard::set_pending_guest_context(const std::uint64_t* args6, std::uint64_t guest_rsp) noexcept {
    if (args6 != nullptr) {
        for (int i = 0; i < 6; ++i) {
            pending_guest_args_[i] = args6[i];
        }
        pending_guest_args_valid_ = true;
    }
    pending_guest_rsp_ = guest_rsp;
}

void VehGuard::request_hle_limit_stop(std::uint64_t guest_return_addr) {
    // Parada controlada: el puente HLE ya agoto `max_hle_calls`. Se lanza una
    // excepcion de software que el VEH captura, registra evidencia forense del
    // call-site del invitado y recupera al host via RtlRestoreContext.
    pending_guest_return_addr_ = guest_return_addr;
    RaiseException(kControlledStopCode, 0, 0, nullptr);
}

bool VehGuard::arm_syscall_trap(std::uint64_t addr, std::string& out_error) {
    if (addr == 0) {
        out_error = "arm_syscall_trap: direccion nula";
        return false;
    }
    // Idempotente: si la direccion ya estaba armada como trampa, aceptarla.
    for (const auto& trap : syscall_traps_) {
        if (trap.first == addr) {
            return true;
        }
    }
    // Localizamos la pagina que contiene la instruccion y verificamos que sea
    // legible y escribible (el invitado esta en PAGE_EXECUTE_READ normalmente).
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
    code[1] = 0x90; // NOP de relleno (byte original del segundo opcode)
    FlushInstructionCache(GetCurrentProcess(), code, 2);
    DWORD restored = 0;
    VirtualProtect(mbi.BaseAddress, mbi.RegionSize, old_protect, &restored);

    syscall_traps_.emplace_back(addr, 0x0F);
    return true;
}

long __stdcall VehGuard::vectored_handler(void* exception_pointers) {
    auto* ep = static_cast<EXCEPTION_POINTERS*>(exception_pointers);
    if (ep == nullptr || ep->ExceptionRecord == nullptr || ep->ContextRecord == nullptr) {
        return EXCEPTION_CONTINUE_SEARCH;
    }

    VehGuard* guard = g_active_veh_guard;
    if (guard == nullptr || GetCurrentThreadId() != guard->owner_thread_id_) {
        return EXCEPTION_CONTINUE_SEARCH;
    }

    const DWORD code = ep->ExceptionRecord->ExceptionCode;

    // 0. Parada controlada solicitada por el puente HLE (limite max_hle_calls).
    if (code == kControlledStopCode && guard->recovery_state_ != nullptr &&
        guard->recovery_state_->active != 0) {
        guard->recovery_state_->active = 0;
        VehFaultReport& rep = guard->report_;
        rep.fault_recovered = true;
        rep.stop_reason = VehStopReason::HleCallLimit;
        rep.fault_code = code;
        rep.guest_base = guard->guest_base_;
        // El RIP forense es el call-site del invitado (direccion de retorno de la
        // llamada HLE), que es donde el codigo PS5 continuaria tras el thunk.
        const std::uint64_t guest_rip = guard->pending_guest_return_addr_;
        rep.fault_rip = guest_rip;
        rep.fault_rip_offset = (guard->guest_base_ != 0 && guest_rip >= guard->guest_base_)
                                   ? (guest_rip - guard->guest_base_)
                                   : 0;
        rep.fault_address = 0;
        rep.access_type = 0;
        capture_instruction_bytes(guest_rip, rep);
        if (guard->pending_guest_args_valid_) {
            rep.rdi = guard->pending_guest_args_[0];
            rep.rsi = guard->pending_guest_args_[1];
            rep.rdx = guard->pending_guest_args_[2];
            rep.rcx = guard->pending_guest_args_[3];
            rep.r8 = guard->pending_guest_args_[4];
            rep.r9 = guard->pending_guest_args_[5];
        } else {
            rep.rax = ep->ContextRecord->Rax;
            rep.rcx = ep->ContextRecord->Rcx;
            rep.rdx = ep->ContextRecord->Rdx;
            rep.rdi = ep->ContextRecord->Rdi;
            rep.rsi = ep->ContextRecord->Rsi;
            rep.r8 = ep->ContextRecord->R8;
            rep.r9 = ep->ContextRecord->R9;
        }
        rep.rsp = guard->pending_guest_rsp_;
        rep.recovered_count += 1;
        restore_to_host(ep, guard->recovery_state_);
        return EXCEPTION_CONTINUE_EXECUTION;
    }

    const bool is_hardware_fault =
        (code == EXCEPTION_ACCESS_VIOLATION ||
         code == EXCEPTION_PRIV_INSTRUCTION ||
         code == EXCEPTION_ILLEGAL_INSTRUCTION ||
         code == EXCEPTION_INT_DIVIDE_BY_ZERO ||
         code == EXCEPTION_STACK_OVERFLOW);

    // 0.b. Trampa `INT3` sobre una instruccion `syscall` (`0F 05`) del invitado:
    //      en Windows x64 `0F 05` no lanza excepcion en user-mode, por lo que
    //      la sustituimos por `0xCC 0x90`. Si existe un despachador `sysvec`
    //      registrado (Fase 5) y emula la llamada, actualizamos RAX/CF, avanzamos
    //      RIP + 2 y reanudamos; si no, aplicamos la parada controlada `Syscall`.
    if (code == EXCEPTION_BREAKPOINT) {
        for (const auto& trap : guard->syscall_traps_) {
            if (trap.first == ep->ContextRecord->Rip) {
                if (guard->syscall_dispatcher_ != nullptr) {
                    SyscallRegs regs{};
                    regs.num = ep->ContextRecord->Rax;
                    // Convencion FreeBSD/PS5 amd64 para `syscall`: RDI, RSI, RDX, R10, R8, R9.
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
                    if (guard->syscall_dispatcher_(regs, ret, carry_error, guard->syscall_user_ctx_)) {
                        ep->ContextRecord->Rax = ret;
                        if (carry_error) {
                            ep->ContextRecord->EFlags |= 0x1u;  // CF = 1 (errno FreeBSD)
                        } else {
                            ep->ContextRecord->EFlags &= ~0x1u; // CF = 0 (exito)
                        }
                        ep->ContextRecord->Rip += 2; // salta la trampa `CC 90` (2 bytes de `0F 05`)
                        guard->report_.syscalls_emulated += 1;
                        guard->report_.last_syscall_num = regs.num;
                        guard->report_.last_syscall_ret = ret;
                        return EXCEPTION_CONTINUE_EXECUTION;
                    }
                }
                if (guard->recovery_state_ != nullptr && guard->recovery_state_->active != 0) {
                    guard->recovery_state_->active = 0;
                    VehFaultReport& rep = guard->report_;
                    rep.fault_recovered = true;
                    rep.fault_code = code;
                    rep.recovered_count += 1;
                    rep.guest_base = guard->guest_base_;
                    fill_fault_report(ep->ExceptionRecord, ep->ContextRecord,
                                      guard->guest_base_, rep);
                    // Los bytes en RIP son la trampa `INT3`; para el informe forense
                    // publicamos los bytes ORIGINALES de la instruccion `syscall`.
                    rep.instruction_bytes[0] = 0x0F;
                    rep.instruction_bytes[1] = 0x05;
                    rep.instruction_bytes_valid = 2;
                    rep.is_syscall = true;
                    rep.stop_reason = VehStopReason::Syscall;
                    restore_to_host(ep, guard->recovery_state_);
                    return EXCEPTION_CONTINUE_EXECUTION;
                }
                break;
            }
        }
    }

    if (!is_hardware_fault) {
        return EXCEPTION_CONTINUE_SEARCH;
    }

    // 1. Emulacion transparente de `FS:` si fue Access Violation sobre el TLS invitado.
    if (code == EXCEPTION_ACCESS_VIOLATION &&
        try_emulate_fs_instruction(ep->ContextRecord, guard->tls_, guard->report_)) {
        return EXCEPTION_CONTINUE_EXECUTION;
    }

    // 1.b. Paginado bajo demanda (demand-commit) sobre rangos `MEM_RESERVE` privados
    //      con `AllocationProtect == PAGE_READWRITE` creados por `sceKernelBatchMap`
    //      (p. ej. el espacio DirectMemory de 12 GiB en `0x10_0000_0000` usado por
    //      `sceLibcMspaceCreate` en modo `--lle-libc`). No afecta a direcciones bajas
    //      nulas (`MEM_FREE`) ni a paginas de guarda de pila (`MEM_COMMIT` + `PAGE_NOACCESS`).
    if (code == EXCEPTION_ACCESS_VIOLATION && ep->ExceptionRecord->NumberParameters >= 2) {
        const std::uint64_t fault_addr = ep->ExceptionRecord->ExceptionInformation[1];
        if (fault_addr >= 0x100000000ULL) {
            MEMORY_BASIC_INFORMATION mbi{};
            if (VirtualQuery(reinterpret_cast<const void*>(fault_addr), &mbi, sizeof(mbi)) != 0 &&
                mbi.State == MEM_RESERVE && mbi.Type == MEM_PRIVATE &&
                mbi.AllocationProtect == PAGE_READWRITE) {
                const std::uintptr_t region_start = reinterpret_cast<std::uintptr_t>(mbi.BaseAddress);
                const std::uintptr_t region_end = region_start + mbi.RegionSize;
                std::uintptr_t chunk_base = static_cast<std::uintptr_t>(fault_addr) & ~std::uintptr_t(0xFFFF);
                if (chunk_base < region_start) {
                    chunk_base = region_start;
                }
                std::size_t commit_len = 64 * 1024;
                if (chunk_base + commit_len > region_end) {
                    commit_len = region_end - chunk_base;
                }
                if (commit_len > 0 &&
                    VirtualAlloc(reinterpret_cast<void*>(chunk_base), commit_len, MEM_COMMIT,
                                 PAGE_READWRITE) != nullptr) {
                    guard->report_.demand_commits += 1;
                    return EXCEPTION_CONTINUE_EXECUTION;
                }
            }
        }
    }

        // 2. Recuperacion determinista si estamos dentro de `execute_guarded(...)`.
    if (guard->recovery_state_ != nullptr && guard->recovery_state_->active != 0) {
        guard->recovery_state_->active = 0;
        VehFaultReport& rep = guard->report_;
        rep.fault_recovered = true;
        rep.fault_code = code;
        rep.recovered_count += 1;
        fill_fault_report(ep->ExceptionRecord, ep->ContextRecord, guard->guest_base_, rep);
        // En Windows x64 `syscall` (0F 05) no esta permitido en user-mode: el
        // hardware lanza #UD/#GP (ILLEGAL_INSTRUCTION/PRIV_INSTRUCTION). Si los
        // bytes en RIP son 0F 05 lo clasificamos explicitamente como Syscall.
        if (rep.is_syscall ||
            ((code == EXCEPTION_ILLEGAL_INSTRUCTION || code == EXCEPTION_PRIV_INSTRUCTION) &&
             rep.instruction_bytes_valid >= 2 &&
             rep.instruction_bytes[0] == 0x0F && rep.instruction_bytes[1] == 0x05)) {
            rep.is_syscall = true;
            rep.stop_reason = VehStopReason::Syscall;
        } else if (guard->return_sentinel_addr_ != 0 &&
                   rep.fault_rip == guard->return_sentinel_addr_) {
            rep.stop_reason = VehStopReason::NormalReturn;
        } else {
            rep.stop_reason = VehStopReason::Fault;
        }
        restore_to_host(ep, guard->recovery_state_);
        return EXCEPTION_CONTINUE_EXECUTION;
    }

    return EXCEPTION_CONTINUE_SEARCH;
}

} // namespace yotei::abi
