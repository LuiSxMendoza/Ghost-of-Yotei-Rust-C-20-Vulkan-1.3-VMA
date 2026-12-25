#include "abi_trampoline.hpp"

#ifndef NOMINMAX
#define NOMINMAX
#endif
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <windows.h>

#include <cstring>
#include <vector>

namespace yotei::abi {
namespace {

constexpr std::size_t kSlotThunkStride = 16;

void emit_u8(std::vector<std::uint8_t>& out, std::uint8_t v) {
    out.push_back(v);
}

void emit_u32(std::vector<std::uint8_t>& out, std::uint32_t v) {
    for (int i = 0; i < 4; ++i) {
        out.push_back(static_cast<std::uint8_t>((v >> (i * 8)) & 0xFF));
    }
}

void emit_i32(std::vector<std::uint8_t>& out, std::int32_t v) {
    emit_u32(out, static_cast<std::uint32_t>(v));
}

void emit_u64(std::vector<std::uint8_t>& out, std::uint64_t v) {
    for (int i = 0; i < 8; ++i) {
        out.push_back(static_cast<std::uint8_t>((v >> (i * 8)) & 0xFF));
    }
}

// Emite `movdqu [rsp + offset], xmmN` (store=true) o `movdqu xmmN, [rsp + offset]` (store=false).
// Necesario porque Win64 exige preservar XMM6..XMM15 y SysV los trata como volatiles.
void emit_movdqu_rsp(std::vector<std::uint8_t>& out, int xmm_idx, std::uint32_t rsp_offset, bool store) {
    emit_u8(out, 0xF3);
    if (xmm_idx >= 8) {
        emit_u8(out, 0x44); // REX.R para XMM8..XMM15
    }
    emit_u8(out, 0x0F);
    emit_u8(out, store ? 0x7F : 0x6F);

    const std::uint8_t reg_field = static_cast<std::uint8_t>(xmm_idx & 7);
    if (rsp_offset < 128) {
        // Mod=01 (disp8), RM=100 (SIB)
        emit_u8(out, static_cast<std::uint8_t>(0x44 | (reg_field << 3)));
        emit_u8(out, 0x24); // SIB: base=RSP, no index
        emit_u8(out, static_cast<std::uint8_t>(rsp_offset));
    } else {
        // Mod=10 (disp32), RM=100 (SIB)
        emit_u8(out, static_cast<std::uint8_t>(0x84 | (reg_field << 3)));
        emit_u8(out, 0x24);
        emit_u32(out, rsp_offset);
    }
}

// Emite el thunk Win64 -> SysV AMD64:
//   uint64_t call_sysv(const void* rcx_target, const SysvCallArgs* rdx_args)
std::size_t emit_win64_to_sysv_thunk(std::vector<std::uint8_t>& out) {
    const std::size_t start = out.size();

    // Al entrar: RSP % 16 == 8. Guardamos los 8 GPRs no volatiles de Win64 (incl. RDI y RSI!).
    emit_u8(out, 0x55);                         // push rbp (RSP%16 == 0)
    out.insert(out.end(), {0x48, 0x89, 0xE5});  // mov rbp, rsp
    emit_u8(out, 0x53);                         // push rbx
    emit_u8(out, 0x56);                         // push rsi
    emit_u8(out, 0x57);                         // push rdi
    out.insert(out.end(), {0x41, 0x54});        // push r12
    out.insert(out.end(), {0x41, 0x55});        // push r13
    out.insert(out.end(), {0x41, 0x56});        // push r14
    out.insert(out.end(), {0x41, 0x57});        // push r15 (7 pushes -> RSP%16 == 8)

    // Reservamos 168 bytes (160B para XMM6..XMM15 + 8B de alineamiento) -> RSP%16 == 0.
    out.insert(out.end(), {0x48, 0x81, 0xEC, 0xA8, 0x00, 0x00, 0x00}); // sub rsp, 168
    for (int xmm = 6; xmm <= 15; ++xmm) {
        emit_movdqu_rsp(out, xmm, static_cast<std::uint32_t>((xmm - 6) * 16), true);
    }

    // Copiamos target (RCX) -> R10 y args (RDX) -> R11 antes de pisar RCX/RDX.
    out.insert(out.end(), {0x49, 0x89, 0xCA}); // mov r10, rcx
    out.insert(out.end(), {0x49, 0x89, 0xD3}); // mov r11, rdx

    // Empujamos arg7 ([r11+56]) y arg6 ([r11+48]) en orden inverso SysV (16 bytes -> RSP%16 == 0).
    out.insert(out.end(), {0x41, 0xFF, 0x73, 0x38}); // push qword ptr [r11 + 56]
    out.insert(out.end(), {0x41, 0xFF, 0x73, 0x30}); // push qword ptr [r11 + 48]

    // Cargamos los 6 registros de argumentos de System V AMD64: RDI, RSI, RDX, RCX, R8, R9.
    out.insert(out.end(), {0x49, 0x8B, 0x3B});       // mov rdi, [r11 + 0]
    out.insert(out.end(), {0x49, 0x8B, 0x73, 0x08}); // mov rsi, [r11 + 8]
    out.insert(out.end(), {0x49, 0x8B, 0x53, 0x10}); // mov rdx, [r11 + 16]
    out.insert(out.end(), {0x49, 0x8B, 0x4B, 0x18}); // mov rcx, [r11 + 24]
    out.insert(out.end(), {0x4D, 0x8B, 0x43, 0x20}); // mov r8,  [r11 + 32]
    out.insert(out.end(), {0x4D, 0x8B, 0x4B, 0x28}); // mov r9,  [r11 + 40]

    // En SysV varargs, AL indica el numero de registros XMM usados (0 para llamadas enteras).
    out.insert(out.end(), {0x31, 0xC0});       // xor eax, eax
    out.insert(out.end(), {0x41, 0xFF, 0xD2}); // call r10

    // Limpiamos los 2 argumentos de pila SysV (stack6, stack7).
    out.insert(out.end(), {0x48, 0x83, 0xC4, 0x10}); // add rsp, 16

    // Restauramos XMM6..XMM15 y registros callee-saved de Win64; RAX ya contiene el retorno SysV.
    for (int xmm = 6; xmm <= 15; ++xmm) {
        emit_movdqu_rsp(out, xmm, static_cast<std::uint32_t>((xmm - 6) * 16), false);
    }
    out.insert(out.end(), {0x48, 0x81, 0xC4, 0xA8, 0x00, 0x00, 0x00}); // add rsp, 168
    out.insert(out.end(), {0x41, 0x5F}); // pop r15
    out.insert(out.end(), {0x41, 0x5E}); // pop r14
    out.insert(out.end(), {0x41, 0x5D}); // pop r13
    out.insert(out.end(), {0x41, 0x5C}); // pop r12
    emit_u8(out, 0x5F);                  // pop rdi
    emit_u8(out, 0x5E);                  // pop rsi
    emit_u8(out, 0x5B);                  // pop rbx
    emit_u8(out, 0x5D);                  // pop rbp
    emit_u8(out, 0xC3);                  // ret

    return start;
}

// Emite el thunk Win64 -> SysV AMD64 sobre pila invitada dedicada:
//   uint64_t call_sysv_on_stack(const void* rcx_target,
//                               const SysvCallArgs* rdx_args,
//                               uint64_t r8_guest_stack_top)
// `r8_guest_stack_top` debe estar alineado a 16 B; el thunk empuja los dos
// argumentos de pila SysV y ejecuta `call`, de modo que el invitado entra con
// RSP % 16 == 8 (convencion SysV AMD64). Al retornar el invitado se recupera la
// pila del host y los registros no volatiles de Win64 antes de volver al llamador.
std::size_t emit_win64_to_sysv_stack_thunk(std::vector<std::uint8_t>& out) {
    const std::size_t start = out.size();

    emit_u8(out, 0x55);                         // push rbp (RSP%16 == 0)
    out.insert(out.end(), {0x48, 0x89, 0xE5});  // mov rbp, rsp
    emit_u8(out, 0x53);                         // push rbx
    emit_u8(out, 0x56);                         // push rsi
    emit_u8(out, 0x57);                         // push rdi
    out.insert(out.end(), {0x41, 0x54});        // push r12
    out.insert(out.end(), {0x41, 0x55});        // push r13
    out.insert(out.end(), {0x41, 0x56});        // push r14
    out.insert(out.end(), {0x41, 0x57});        // push r15 (7 pushes -> RSP%16 == 8)
    out.insert(out.end(), {0x48, 0x81, 0xEC, 0xA8, 0x00, 0x00, 0x00}); // sub rsp, 168
    for (int xmm = 6; xmm <= 15; ++xmm) {
        emit_movdqu_rsp(out, xmm, static_cast<std::uint32_t>((xmm - 6) * 16), true);
    }

    // Guardamos la pila del host en R15 (callee-saved en SysV y Win64) para
    // recuperarla cuando el invitado retorne. R10=target, R11=args, R8=stack_top.
    out.insert(out.end(), {0x49, 0x89, 0xE7}); // mov r15, rsp
    out.insert(out.end(), {0x49, 0x89, 0xCA}); // mov r10, rcx
    out.insert(out.end(), {0x49, 0x89, 0xD3}); // mov r11, rdx
    out.insert(out.end(), {0x4C, 0x89, 0xC4}); // mov rsp, r8 (pila invitada)

    // Argumentos de pila SysV: arg7 ([r11+56]) y arg6 ([r11+48]).
    out.insert(out.end(), {0x41, 0xFF, 0x73, 0x38}); // push qword ptr [r11 + 56]
    out.insert(out.end(), {0x41, 0xFF, 0x73, 0x30}); // push qword ptr [r11 + 48]

    // Registros de argumentos System V AMD64.
    out.insert(out.end(), {0x49, 0x8B, 0x3B});       // mov rdi, [r11 + 0]
    out.insert(out.end(), {0x49, 0x8B, 0x73, 0x08}); // mov rsi, [r11 + 8]
    out.insert(out.end(), {0x49, 0x8B, 0x53, 0x10}); // mov rdx, [r11 + 16]
    out.insert(out.end(), {0x49, 0x8B, 0x4B, 0x18}); // mov rcx, [r11 + 24]
    out.insert(out.end(), {0x4D, 0x8B, 0x43, 0x20}); // mov r8,  [r11 + 32]
    out.insert(out.end(), {0x4D, 0x8B, 0x4B, 0x28}); // mov r9,  [r11 + 40]

    out.insert(out.end(), {0x31, 0xC0});       // xor eax, eax
    out.insert(out.end(), {0x41, 0xFF, 0xD2}); // call r10

    // Retorno del invitado: volvemos a la pila del host y restauramos Win64.
    out.insert(out.end(), {0x4C, 0x89, 0xFC}); // mov rsp, r15
    for (int xmm = 6; xmm <= 15; ++xmm) {
        emit_movdqu_rsp(out, xmm, static_cast<std::uint32_t>((xmm - 6) * 16), false);
    }
    out.insert(out.end(), {0x48, 0x81, 0xC4, 0xA8, 0x00, 0x00, 0x00}); // add rsp, 168
    out.insert(out.end(), {0x41, 0x5F}); // pop r15
    out.insert(out.end(), {0x41, 0x5E}); // pop r14
    out.insert(out.end(), {0x41, 0x5D}); // pop r13
    out.insert(out.end(), {0x41, 0x5C}); // pop r12
    emit_u8(out, 0x5F);                  // pop rdi
    emit_u8(out, 0x5E);                  // pop rsi
    emit_u8(out, 0x5B);                  // pop rbx
    emit_u8(out, 0x5D);                  // pop rbp
    emit_u8(out, 0xC3);                  // ret

    return start;
}

// Emite el despachador comun SysV AMD64 -> Win64 para todos los slots JMPREL.
// Al entrar desde el thunk del slot: EAX = slot_index, RSP % 16 == 8.
// Reserva 88 bytes = 32B shadow space Win64 + 48B array args6 + 8B alineamiento -> RSP % 16 == 0.
std::size_t emit_common_sysv_to_win64_dispatcher(
    std::vector<std::uint8_t>& out,
    SlotBridgeFn bridge_fn,
    void* user_ctx) {
    const std::size_t start = out.size();

    out.insert(out.end(), {0x48, 0x83, 0xEC, 0x58}); // sub rsp, 88

    // Empaquetamos los 6 registros de argumentos SysV en [rsp + 32 .. rsp + 72].
    out.insert(out.end(), {0x48, 0x89, 0x7C, 0x24, 0x20}); // mov [rsp + 32], rdi
    out.insert(out.end(), {0x48, 0x89, 0x74, 0x24, 0x28}); // mov [rsp + 40], rsi
    out.insert(out.end(), {0x48, 0x89, 0x54, 0x24, 0x30}); // mov [rsp + 48], rdx
    out.insert(out.end(), {0x48, 0x89, 0x4C, 0x24, 0x38}); // mov [rsp + 56], rcx
    out.insert(out.end(), {0x4C, 0x89, 0x44, 0x24, 0x40}); // mov [rsp + 64], r8
    out.insert(out.end(), {0x4C, 0x89, 0x4C, 0x24, 0x48}); // mov [rsp + 72], r9

    // Preparamos llamada Win64: bridge_fn(ECX=slot_id, RDX=&args[0], R8=user_ctx).
    // [rsp + 0..31] queda intacto como shadow space obligatorio de 32 bytes de Win64.
    out.insert(out.end(), {0x89, 0xC1});                   // mov ecx, eax
    out.insert(out.end(), {0x48, 0x8D, 0x54, 0x24, 0x20}); // lea rdx, [rsp + 32]
    out.insert(out.end(), {0x49, 0xB8});                   // mov r8, imm64 (user_ctx)
    emit_u64(out, reinterpret_cast<std::uint64_t>(user_ctx));
    // R9 = puntero a la ranura de la pila del invitado con su direccion de retorno.
    // Tras `sub rsp, 88`, esa ranura esta en `[rsp + 88]` (0x58).
    out.insert(out.end(), {0x4C, 0x8D, 0x4C, 0x24, 0x58}); // lea r9, [rsp + 0x58]
    out.insert(out.end(), {0x48, 0xB8});                   // mov rax, imm64
    emit_u64(out, reinterpret_cast<std::uint64_t>(bridge_fn));
    out.insert(out.end(), {0xFF, 0xD0});                   // call rax

    // El valor de retorno queda en RAX (identico en Win64 y SysV).
    out.insert(out.end(), {0x48, 0x83, 0xC4, 0x58}); // add rsp, 88
    emit_u8(out, 0xC3);                              // ret

    return start;
}

} // namespace

AbiTrampolinePool::~AbiTrampolinePool() {
    if (!skip_shutdown_on_destroy_) {
        shutdown();
    }
}

bool AbiTrampolinePool::initialize(
    std::uint32_t slot_count,
    SlotBridgeFn bridge_fn,
    void* user_ctx,
    std::string& out_error) {
    shutdown();

    if (bridge_fn == nullptr) {
        out_error = "SlotBridgeFn nulo al inicializar AbiTrampolinePool";
        return false;
    }

    std::vector<std::uint8_t> code;
    code.reserve(256 + static_cast<std::size_t>(slot_count) * kSlotThunkStride);

    const std::size_t win64_to_sysv_off = emit_win64_to_sysv_thunk(code);
    while ((code.size() & 0xF) != 0) emit_u8(code, 0xCC);

    const std::size_t win64_to_sysv_stack_off = emit_win64_to_sysv_stack_thunk(code);
    while ((code.size() & 0xF) != 0) emit_u8(code, 0xCC);

    const std::size_t common_off = emit_common_sysv_to_win64_dispatcher(code, bridge_fn, user_ctx);
    while ((code.size() & 0xF) != 0) emit_u8(code, 0xCC);

    const std::size_t slots_off = code.size();
    for (std::uint32_t i = 0; i < slot_count; ++i) {
        const std::size_t entry_off = code.size();
        // mov eax, imm32 (5 bytes)
        emit_u8(code, 0xB8);
        emit_u32(code, i);
        // jmp rel32 common_off (5 bytes)
        emit_u8(code, 0xE9);
        const std::int64_t next_ip = static_cast<std::int64_t>(entry_off + 10);
        const std::int64_t rel = static_cast<std::int64_t>(common_off) - next_ip;
        emit_i32(code, static_cast<std::int32_t>(rel));
        // Relleno hasta 16 bytes
        while (code.size() - entry_off < kSlotThunkStride) {
            emit_u8(code, 0xCC);
        }
    }

    // Asignacion W^X: primero RW para copiar, luego VirtualProtect a PAGE_EXECUTE_READ.
    const std::size_t alloc_bytes = (code.size() + 0xFFF) & ~std::size_t(0xFFF);
    auto* mem = static_cast<std::uint8_t*>(
        VirtualAlloc(nullptr, alloc_bytes, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE));
    if (mem == nullptr) {
        out_error = "VirtualAlloc fallo al reservar AbiTrampolinePool";
        return false;
    }

    std::memcpy(mem, code.data(), code.size());

    DWORD old_protect = 0;
    if (VirtualProtect(mem, alloc_bytes, PAGE_EXECUTE_READ, &old_protect) == 0) {
        VirtualFree(mem, 0, MEM_RELEASE);
        out_error = "VirtualProtect(PAGE_EXECUTE_READ) fallo en AbiTrampolinePool";
        return false;
    }
    FlushInstructionCache(GetCurrentProcess(), mem, code.size());

    exec_page_ = mem;
    exec_size_ = alloc_bytes;
    slot_count_ = slot_count;
    win64_to_sysv_fn_ = reinterpret_cast<Win64ToSysvThunkFn>(mem + win64_to_sysv_off);
    win64_to_sysv_stack_fn_ =
        reinterpret_cast<Win64ToSysvStackThunkFn>(mem + win64_to_sysv_stack_off);
    slot_table_base_ = mem + slots_off;
    return true;
}

void AbiTrampolinePool::shutdown() {
    if (exec_page_ != nullptr) {
        VirtualFree(exec_page_, 0, MEM_RELEASE);
        exec_page_ = nullptr;
    }
    exec_size_ = 0;
    slot_count_ = 0;
    win64_to_sysv_fn_ = nullptr;
    win64_to_sysv_stack_fn_ = nullptr;
    slot_table_base_ = nullptr;
}

std::uint64_t AbiTrampolinePool::call_sysv(
    const void* sysv_target,
    const SysvCallArgs& args) const {
    if (win64_to_sysv_fn_ == nullptr || sysv_target == nullptr) {
        return 0;
    }
    return win64_to_sysv_fn_(sysv_target, &args);
}

std::uint64_t AbiTrampolinePool::call_sysv_on_stack(
    const void* sysv_target,
    const SysvCallArgs& args,
    std::uint64_t stack_top) const {
    if (win64_to_sysv_stack_fn_ == nullptr || sysv_target == nullptr || stack_top == 0) {
        return 0;
    }
    return win64_to_sysv_stack_fn_(sysv_target, &args, stack_top);
}

std::uint64_t AbiTrampolinePool::slot_trampoline_addr(std::uint32_t slot_index) const noexcept {
    if (slot_table_base_ == nullptr || slot_index >= slot_count_) {
        return 0;
    }
    return reinterpret_cast<std::uint64_t>(slot_table_base_ + static_cast<std::size_t>(slot_index) * kSlotThunkStride);
}

void* AbiTrampolinePool::allocate_synthetic_sysv_sum8_probe(std::string& out_error) {
    // Funcion SysV AMD64 sintetica:
    //   rax = rdi + rsi + rdx + rcx + r8 + r9 + [rsp+8] + [rsp+16]
    //   Ademas ensucia intencionalmente RDI, RSI, XMM6 y XMM15 (volatiles en SysV)
    //   para demostrar que call_sysv los preserva en el lado Win64.
    const std::uint8_t code[] = {
        // rax = rdi + rsi
        0x48, 0x89, 0xF8,                   // mov rax, rdi
        0x48, 0x01, 0xF0,                   // add rax, rsi
        0x48, 0x01, 0xD0,                   // add rax, rdx
        0x48, 0x01, 0xC8,                   // add rax, rcx
        0x4C, 0x01, 0xC0,                   // add rax, r8
        0x4C, 0x01, 0xC8,                   // add rax, r9
        0x48, 0x03, 0x44, 0x24, 0x08,       // add rax, [rsp + 8]  (stack6)
        0x48, 0x03, 0x44, 0x24, 0x10,       // add rax, [rsp + 16] (stack7)
        // Ensuciar RDI, RSI, XMM6, XMM15
        0x48, 0xBF, 0xEF, 0xBE, 0xAD, 0xDE, 0x00, 0x00, 0x00, 0x00, // mov rdi, 0xdeadbeef
        0x48, 0xBE, 0xFE, 0xCA, 0x0D, 0xF0, 0x00, 0x00, 0x00, 0x00, // mov rsi, 0xf00dcafe
        0x66, 0x0F, 0xEF, 0xF6,             // pxor xmm6, xmm6
        0x66, 0x45, 0x0F, 0xEF, 0xFF,       // pxor xmm15, xmm15
        0xC3                                // ret
    };

    void* mem = VirtualAlloc(nullptr, 4096, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE);
    if (mem == nullptr) {
        out_error = "VirtualAlloc fallo en allocate_synthetic_sysv_sum8_probe";
        return nullptr;
    }
    std::memcpy(mem, code, sizeof(code));
    DWORD old_protect = 0;
    if (VirtualProtect(mem, 4096, PAGE_EXECUTE_READ, &old_protect) == 0) {
        VirtualFree(mem, 0, MEM_RELEASE);
        out_error = "VirtualProtect fallo en allocate_synthetic_sysv_sum8_probe";
        return nullptr;
    }
    FlushInstructionCache(GetCurrentProcess(), mem, sizeof(code));
    return mem;
}

void AbiTrampolinePool::free_executable_probe(void* ptr) {
    if (ptr != nullptr) {
        VirtualFree(ptr, 0, MEM_RELEASE);
    }
}

} // namespace yotei::abi
