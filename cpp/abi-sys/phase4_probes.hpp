#pragma once

// Pruebas deterministas y sonda de arranque controlada de Fase 4:
//   - AbiTrampolinePool (Win64 <-> SysV AMD64, preservacion RDI/RSI/XMM6..15)
//   - TlsContext (PT_TLS 392 B de eboot.bin + TCB fs:[0x28] canario)
//   - VehGuard (emulacion FS: y recuperacion determinista ante fallo)
//   - Enlace vivo de los 715 slots JMPREL de eboot.bin -> HLE Rust
//   - Diagnostico LLE de sce_module/libc.prx

#include <cstdint>
#include <string>

#include "yotei_core.h"

namespace yotei::abi {

/// Contexto compartido entre el despachador SysV -> Win64 y el runtime Rust.
struct SlotBridgeContext {
    YoteiRuntime* runtime = nullptr;
    std::uint64_t dispatch_count = 0;
    std::uint64_t last_value = 0;
    /// Si es true, al alcanzar `max_hle_calls` se solicita una parada controlada
    /// de `VehGuard` (en lugar de devolver 0 y continuar en el invitado).
    bool stop_on_hle_limit = false;
};

/// Callback Win64 invocado por el despachador comun SysV -> Win64 cuando el
/// codigo invitado llama a un slot `JMPREL` (via thunk W^X del pool).
/// `guest_rsp` es la direccion en la pila del invitado donde reside la direccion
/// de retorno del `call` del invitado (`[guest_rsp]` = RIP de retorno).
std::uint64_t __cdecl jmprel_slot_bridge(std::uint32_t slot_index,
                                         const std::uint64_t* args6,
                                         void* user_ctx,
                                         std::uint64_t guest_rsp);

/// Ejecuta las pruebas deterministas de ABI/TLS/VEH. Devuelve true si pasan todas.
bool run_phase4_abi_self_tests();

/// Ejecuta la sonda de arranque controlada sobre el runtime ya mapeado:
/// instala TLS + VEH, publica los thunks W^X en los 715 slots JMPREL y
/// despacha una secuencia acotada de llamadas HLE (sin ejecutar codigo PS5
/// nativo en disco mas alla del mapeo de solo lectura).
bool run_boot_probe(YoteiRuntime* runtime, bool verbose);

} // namespace yotei::abi
