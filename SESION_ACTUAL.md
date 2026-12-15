# SESION_ACTUAL — punto de partida limpio (inicio de Fase 4)

> Memoria viva acotada (**máx. 60 líneas**). Fase 3 cerrada en local (pendiente revisión para corte `pre-v0.04`); sesión reiniciada desde cero para Fase 4 (`Compactaciones: 0/4 | Ciclo: 1`).

## Propósito de la sesión actual

Iniciar **Fase 4**: trampolines **ABI SysV AMD64 <-> Win64**, inicialización de **`PT_TLS` (`%fs:0` / `GS`/`FS` según PS5)**, manejo de excepciones **VEH** y primeros pasos hacia la **ejecución controlada** del binario mapeado, manteniendo la barandilla de solo lectura sobre `H:\PC Ports Rooms\PS5\Ghost of Yotei\`.

## Mapa de fases

| Fase | Nombre | Estado |
| --- | --- | --- |
| **Fase 0** | Reconocimiento (solo lectura del árbol del juego) | Completada (`pre-v0.01`) |
| **Fase 1** | Loader SELF/ELF64 + tabla dinámica SCE/NID | Completada (`pre-v0.02`) |
| **Fase 2** | HLE inicial + swapchain Vulkan 1.3 + `volk` + mapeo virtual `eboot.bin` | Completada (`pre-v0.03`) |
| **Fase 3** | Shader lifter RDNA2 -> SPIR-V 1.6 + pipeline cache 3 etapas + primer draw | Completada (local) |
| **Fase 4** | ABI SysV/Win64 + TLS + VEH + ejecución controlada | **Activa / Siguiente** (`SIGUIENTE_PASO.md`) |

## Activo en este momento

- Esperando aprobación de usuario para corte `pre-v0.04` (si aplica) y arranque de **Fase 4** en sesión limpia (`Compactaciones: 0/4 | Ciclo: 1`).

## Datos clave vigentes para Fase 4

- **Loader / Memoria virtual:** `eboot.bin` mapeable y relocalizable en Windows (`122.355.712 B`, `5 PT_LOAD`, `PT_TLS memsz=392 B`, `209.666` `R_X86_64_RELATIVE`, `715` `JMPREL`, `e_entry=0x70`).
- **HLE:** `HleDispatcher` con `244` NIDs registrados (`70` handlers activos) en `libSceAgc`, `libSceAgcDriver`, `libScePsml`, `libSceVideoOut` y `libkernel`.
- **Shaders y GPU:** lifter RDNA2 -> SPIR-V 1.6 (`yotei-shader-lifter`) + `VkLiftedPipeline` + `PipelineCacheManager` `"YVKC"` (`22.088 B`, 3 etapas) operativos.

## Probado y visto

- Limpio (Fase 3 verificada con 30 tests Rust y smoke/window en verde; ver `Reporte fin de Fase.MD`).

## Descartado vigente

- **No modificar nada en `H:\PC Ports Rooms\PS5\Ghost of Yotei\`:** barandilla estricta de solo lectura.
- **Nota de validación local:** deshabilitar `VK_LAYER_RTSS` (`VK_LOADER_LAYERS_DISABLE=VK_LAYER_RTSS`) si RivaTuner está activo en el sistema para obtener 0 errores en `VK_LAYER_KHRONOS_validation`.
