# SIGUIENTE_PASO — Fase 4: ABI SysV/Win64, TLS, VEH y ejecución controlada

## Objetivo

Preparar el entorno de ejecución controlada en Windows x64 para los stubs HLE y el código PS5 mapeado en memoria virtual (`eboot.bin`): puentes de convención de llamada **System V AMD64 <-> Microsoft x64 (Win64)**, bloque **TLS** compatible con `PT_TLS` (`392 B`), manejador **VEH** (*Vectored Exception Handler*) para diagnosticar instrucciones/accesos no soportados y resolución de imports clave de `libkernel` / `libc` / `libSceAgc`.

## Pasos concretos

1. **Trampolines ABI SysV AMD64 <-> Win64 y despacho dinámico (`rust/hle` + `rust/loader`):**
   - Generar thunks ejecutables en páginas `VirtualAlloc` (`PAGE_EXECUTE_READWRITE` -> `PAGE_EXECUTE_READ`) para convertir registros de argumentos (`RDI, RSI, RDX, RCX, R8, R9` -> `RCX, RDX, R8, R9` + pila) y preservar callee-saved según SysV/Win64 al invocar handlers Rust/HLE desde código invitado.
   - Conectar las entradas `JMPREL` (`715`) del `eboot.bin` mapeado a thunks reales de `HleDispatcher` (y registro de stubs faltantes con traza ordenada de NID no resuelto).

2. **Inicialización de `PT_TLS` y manejador VEH (`rust/loader` + `cpp/`):**
   - Reservar y poblar el bloque TLS inicial desde `PT_TLS` (`memsz=392 B`) e investigar el manejo de `%fs`/`%gs` en Windows x64 (incluyendo trampas VEH ante accesos a `FS:` o `syscall` Linux/Orbis).
   - Instalar un *Vectored Exception Handler* acotado que capture `ACCESS_VIOLATION` / `ILLEGAL_INSTRUCTION` / `PRIV_INSTRUCTION` dentro del rango `[mapped_base, mapped_base + reserved_bytes)` para volcar RIP relativo, registro y causa sin colgar el proceso.

3. **Consolidación de `libkernel` / `libSceVideoOut` / `libSceAgc` y pruebas:**
   - Ampliar handlers HLE necesarios para arranque temprano (hilos básicos, memoria, relojes, flip/queue de vídeo) y verificar con tests unitarios + smoke controlado sin romper el ciclo Vulkan 1.3.

## Criterios de salida de Fase 4

- Thunks SysV <-> Win64 probados con tests unitarios verificando paso de 6+ argumentos enteros y retorno correcto.
- `PT_TLS` inicializado y VEH validado ante un fallo controlado dentro de una página de prueba mapeada.
- `cargo test --workspace` y `scripts\build.cmd --run` en verde con código de salida `0`, `SMOKE TEST OK` y 0 warnings/errores de `VK_LAYER_KHRONOS_validation`.
