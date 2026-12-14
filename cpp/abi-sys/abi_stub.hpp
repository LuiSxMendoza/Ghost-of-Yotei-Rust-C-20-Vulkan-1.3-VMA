// Placeholder documentado: trampolines ABI SysV AMD64 <-> Win64, TLS y VEH.
//
// Contexto de ingenieria (fases futuras, NO implementado todavia):
//
// 1. Puente ABI SysV AMD64 (PS5/FreeBSD) <-> Microsoft x64 (Windows):
//    - SysV pasa enteros en RDI, RSI, RDX, RCX, R8, R9 y flotantes en XMM0-7.
//    - Win64 pasa enteros en RCX, RDX, R8, R9 y flotantes en XMM0-3, con
//      shadow space de 32 bytes y registros XMM6-XMM15 no volatiles.
//    - Se generaran trampolines en ensamblador (NASM/ML64) o thunks JIT con
//      conmutacion de pila (16-byte alignment), guardado de XMM6-XMM15 y
//      traduccion de varargs (AL = numero de registros vectoriales usados).
//
// 2. TLS de PS5:
//    - El ejecutable usa el modelo TLS local-exec de FreeBSD/PS5; en Windows
//      hay que redirigir el acceso via GS:[0x58] (TEB) / TLS index del PE y
//      emular el bloque TCB esperado por libkernel (pthread self, stack guard,
//      errno, etc.).
//
// 3. VEH (Vectored Exception Handler):
//    - Captura de excepciones de acceso (AV) para memoria virtual mapeada de
//      PS5 (direcciones altas tipo 0x0000_0007_xxxx_xxxx), page faults para
//      demand paging de assets y breakpoints de syscalls (syscall instruction).
//    - Tambien se usara para el control de ejecucion de codigo JIT (W^X).

#pragma once

#include <cstdint>

namespace yotei::abi {

/// Tamano del shadow space Win64 (bytes).
inline constexpr std::size_t kWin64ShadowSpace = 32;

/// Numero maximo de argumentos enteros SysV que pasan por registro.
inline constexpr std::size_t kSysVIntArgRegs = 6;

/// Numero maximo de argumentos vectoriales SysV que pasan por registro.
inline constexpr std::size_t kSysVXmmArgRegs = 8;

/// Stub de Fase 0: futura instalacion del VEH de control del runtime.
/// Devuelve siempre false (no instalado).
inline bool install_veh_stub() noexcept { return false; }

/// Stub de Fase 0: futura instalacion del TLS emulado de PS5.
inline bool install_tls_stub() noexcept { return false; }

} // namespace yotei::abi
