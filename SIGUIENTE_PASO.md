# SIGUIENTE_PASO — Fase 3: Trampolines ABI SysV -> Win64, TLS/arranque controlado y pipeline AGC -> Vulkan

## Objetivo

Conectar los 715 slots `JMPREL` mapeados en Fase 2 con trampolines individuales por `(módulo, nid)` que traduzcan la ABI System V AMD64 (PS5) a Windows x64, preparar el bloque TLS (`PT_TLS`) y dar los primeros pasos de ejecución controlada de `eboot.bin` junto con la ampliación del lifter RDNA2 -> SPIR-V.

## Pasos concretos

1. **Trampolines SysV AMD64 -> Windows x64 por slot `JMPREL` (`rust/loader` + `rust/hle`):**
   - Generar una página ejecutable (`VirtualAlloc` + `VirtualProtect(..., PAGE_EXECUTE_READ)`) con stubs de código máquina x86-64 individuales (uno por cada una de las `715` entradas `JMPREL`) que guarden los 6 argumentos SysV (`rdi, rsi, rdx, rcx, r8, r9`), reserven los 32 bytes de shadow space de Windows x64 e invoquen un callback central Rust con el índice de slot `(módulo, nid)`.
   - Conectar ese callback directamente a `HleDispatcher::dispatch_nid` y registrar traza estructurada de las primeras llamadas HLE emitidas por el binario.

2. **Inicialización de TLS (`PT_TLS`) y entorno de arranque (`rust/loader`):**
   - Reservar el bloque TLS (`392 B`, alineado a `0x10`) copiando los `0x5C` bytes iniciales desde `PT_TLS` y dejando a cero el resto, configurando el puntero TLS esperado por `__tls_get_addr` (`vNe1w4diLCs`).
   - Preparar invocación acotada de constructores estáticos (`DT_INIT_ARRAY`) y entrada `e_entry` (`0x70`) con captura de excepciones/fallos de página para diagnosticar las primeras llamadas de inicialización del motor.

3. **Expansión de HLE (`libkernel`, `libScePsml`, `libSceVideoOut`, `libSceAgcDriver`) y RDNA2 -> SPIR-V:**
   - Implementar manejo real de memoria directa (`sceKernelAllocateDirectMemory`, `sceKernelMapNamedDirectMemory`, `sceKernelBatchMap2`), semáforos/equeues y registro de framebuffers en `libSceVideoOut`.
   - Ampliar `rust/shader-lifter` con instrucciones escalares/vectoriales RDNA2 adicionales y validar compilación de shaders en Vulkan 1.3.

## Criterios de salida de Fase 3

- Cada una de las 715 entradas `JMPREL` apunta a su propio trampoline SysV -> Win64 enlazado al `(módulo, nid)` real en `HleDispatcher`.
- `PT_TLS` inicializado y primeras llamadas de arranque trazadas sin corrupciones de memoria ni violaciones sobre la carpeta de solo lectura del juego.
- `cargo test --workspace` y `scripts\build.cmd --run` en verde con código de salida `0`, `0` warnings de `VK_LAYER_KHRONOS_validation` y `SMOKE TEST OK`.
