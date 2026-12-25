#pragma once

// Puente de convencion de llamada System V AMD64 (PS5/FreeBSD) <-> Win64 (Microsoft x64).
//
// Diferencias ABI resueltas por este modulo:
//   - SysV pasa enteros en RDI, RSI, RDX, RCX, R8, R9 (y el 7o+ en pila).
//     Win64 pasa enteros en RCX, RDX, R8, R9 y exige un shadow space de 32 bytes.
//   - RDI y RSI son volatiles en SysV pero NO volatiles en Win64.
//   - XMM6..XMM15 son volatiles en SysV pero NO volatiles en Win64.
//   - El alineamiento de pila debe ser 16 bytes justo antes de `call`.

#include <cstddef>
#include <cstdint>
#include <string>

namespace yotei::abi {

/// Argumentos preparados para invocar una funcion con ABI System V AMD64 desde Win64.
/// Soporta los 6 argumentos en registros SysV mas 2 argumentos adicionales en pila (8 total).
struct SysvCallArgs {
    std::uint64_t rdi = 0;     // arg 0
    std::uint64_t rsi = 0;     // arg 1
    std::uint64_t rdx = 0;     // arg 2
    std::uint64_t rcx = 0;     // arg 3
    std::uint64_t r8 = 0;      // arg 4
    std::uint64_t r9 = 0;      // arg 5
    std::uint64_t stack6 = 0;  // arg 6 ([rsp + 8] al entrar al callee SysV)
    std::uint64_t stack7 = 0;  // arg 7 ([rsp + 16] al entrar al callee SysV)
};

/// Callback Win64 invocado cuando codigo PS5 (SysV) llama a un slot `JMPREL`.
/// `args6` apunta a los 6 argumentos SysV capturados (RDI, RSI, RDX, RCX, R8, R9).
/// `guest_rsp` es la direccion en la pila del invitado donde reside la direccion
/// de retorno del `call` del invitado (`[guest_rsp]` = RIP de retorno en el invitado).
using SlotBridgeFn = std::uint64_t (*)(std::uint32_t slot_index,
                                       const std::uint64_t* args6,
                                       void* user_ctx,
                                       std::uint64_t guest_rsp);

/// Pool ejecutable W^X (`PAGE_EXECUTE_READWRITE` durante emision -> `PAGE_EXECUTE_READ`)
/// que aloja:
///   1) El trampolin Win64 -> SysV AMD64 (`call_sysv`).
///   2) El despachador comun SysV AMD64 -> Win64 con shadow space de 32 bytes.
///   3) Un thunk de 16 bytes por cada slot `JMPREL` (`mov eax, slot_id; jmp common`).
class AbiTrampolinePool {
public:
    AbiTrampolinePool() = default;
    ~AbiTrampolinePool();

    AbiTrampolinePool(const AbiTrampolinePool&) = delete;
    AbiTrampolinePool& operator=(const AbiTrampolinePool&) = delete;

    /// Reserva paginas ejecutables, emite los trampolines para `slot_count` slots
    /// y sella la region con `PAGE_EXECUTE_READ` (W^X).
    bool initialize(std::uint32_t slot_count,
                    SlotBridgeFn bridge_fn,
                    void* user_ctx,
                    std::string& out_error);

    /// Libera las paginas reservadas mediante `VirtualFree(..., MEM_RELEASE)`.
    void shutdown();

    /// Omite la liberacion en el destructor cuando quedaron hilos invitados sin unir (anti-UAF).
    void set_skip_shutdown_on_destroy(bool skip) noexcept { skip_shutdown_on_destroy_ = skip; }

    /// Invoca `sysv_target` respetando la ABI System V AMD64 desde codigo Win64,
    /// preservando RDI, RSI, RBX, RBP, R12..R15 y XMM6..XMM15 del llamador Win64.
    std::uint64_t call_sysv(const void* sysv_target, const SysvCallArgs& args) const;

    /// Igual que `call_sysv`, pero ejecuta la llamada sobre una pila invitada
    /// dedicada (`stack_top` alineado a 16 B) restaurando la pila del host al retornar.
    std::uint64_t call_sysv_on_stack(const void* sysv_target,
                                     const SysvCallArgs& args,
                                     std::uint64_t stack_top) const;

    /// Devuelve la direccion ejecutable del trampolin correspondiente a `slot_index`.
    std::uint64_t slot_trampoline_addr(std::uint32_t slot_index) const noexcept;

    /// Emite una funcion sintetica SysV AMD64 de prueba que suma 8 argumentos enteros
    /// (`rdi + rsi + rdx + rcx + r8 + r9 + stack6 + stack7`), sobreescribe RDI/RSI/XMM6..15
    /// y devuelve el resultado en RAX. Util para validar los puentes en tests deterministas.
    static void* allocate_synthetic_sysv_sum8_probe(std::string& out_error);
    static void free_executable_probe(void* ptr);

    bool is_initialized() const noexcept { return exec_page_ != nullptr; }
    std::uint32_t slot_count() const noexcept { return slot_count_; }
    std::size_t allocated_bytes() const noexcept { return exec_size_; }

private:
    using Win64ToSysvThunkFn = std::uint64_t (*)(const void* target, const SysvCallArgs* args);
    using Win64ToSysvStackThunkFn = std::uint64_t (*)(const void* target,
                                                      const SysvCallArgs* args,
                                                      std::uint64_t stack_top);

    std::uint8_t* exec_page_ = nullptr;
    std::size_t exec_size_ = 0;
    std::uint32_t slot_count_ = 0;
    Win64ToSysvThunkFn win64_to_sysv_fn_ = nullptr;
    Win64ToSysvStackThunkFn win64_to_sysv_stack_fn_ = nullptr;
    std::uint8_t* slot_table_base_ = nullptr;
    bool skip_shutdown_on_destroy_ = false;
};

} // namespace yotei::abi
