# SESION_ACTUAL — punto de partida limpio (inicio de Fase 3)

> Memoria viva acotada (**máx. 60 líneas**). Fase 2 cerrada y publicada como `pre-v0.03`; sesión reiniciada desde cero para Fase 3 (`Compactaciones: 0/4 | Ciclo: 1`).

## Propósito de la sesión actual

Iniciar **Fase 3**: ampliación del **Shader lifter RDNA2 -> SPIR-V 1.6** (`rust/shader-lifter`) y conexión del **pipeline cache en 3 etapas** (`ColdPrecompile`, `LoadingScreen`, `AsyncBackground`) con pipelines Vulkan 1.3 reales.

## Mapa de fases

| Fase | Nombre | Estado |
| --- | --- | --- |
| **Fase 0** | Reconocimiento (solo lectura del árbol del juego) | Completada (`pre-v0.01`) |
| **Fase 1** | Loader SELF/ELF64 + tabla dinámica SCE/NID | Completada (`pre-v0.02`) |
| **Fase 2** | HLE inicial + swapchain Vulkan 1.3 + `volk` + mapeo virtual `eboot.bin` | Completada (`pre-v0.03`) |
| **Fase 3** | Shader lifter RDNA2 -> SPIR-V 1.6 + pipeline cache en 3 etapas | **Activa / Siguiente** (`SIGUIENTE_PASO.md`) |
| **Fase 4** | ABI SysV/Win64 + TLS + VEH + ejecución controlada | Pendiente |

## Activo en este momento

- Esperando arranque de **Fase 3** en nueva sesión limpia (`Compactaciones: 0/4 | Ciclo: 1`).

## Datos clave vigentes para Fase 3

- **GPU / Vulkan 1.3:** NVIDIA GeForce RTX 3070 Ti (`7458 MiB` budget), `volk` (`vulkan-sdk-1.4.363.0`), Dynamic Rendering, `synchronization2`, `VK_EXT_descriptor_buffer` y swapchain Win32 `1280x720` (`MAILBOX`, `VK_FORMAT_B8G8R8A8_SRGB`) operativos con `0` warnings de validación.
- **Loader / Memoria virtual:** `eboot.bin` mapeable y relocalizable en RAM (`122.355.712 B`, `5 PT_LOAD`, `209.666` `R_X86_64_RELATIVE`, `121` `R_X86_64_64`, `3` `R_X86_64_GLOB_DAT`, `715` `JMPREL`).
- **HLE y Pipeline Cache:** `HleDispatcher` con `244` NIDs registrados y `70` handlers activos; `PipelineCacheManager` (`cache/pipelines.vkcache`) inicializado con las etapas `ColdPrecompile`, `LoadingScreen` y `AsyncBackground`.

## Probado y visto

- Limpio (pendiente de iniciar Fase 3).

## Descartado vigente

- **No saltar a `e_entry` todavía:** pospuesto a Fase 4 (requiere trampolines ABI SysV/Win64, inicialización de `PT_TLS` y manejo VEH).
- **No cargar `libc.prx` en LLE todavía:** pospuesto a Fase 4 por las mismas dependencias de ABI y relocalización.
