# SESION_ACTUAL — punto de partida limpio (inicio de Fase 4)

> Memoria viva acotada (**máx. 60 líneas**). Fase 3 cerrada y publicada como `pre-v0.04`; sesión reiniciada desde cero para Fase 4 (`Compactaciones: 0/4 | Ciclo: 1`).

## Propósito de la sesión actual

Iniciar **Fase 4** (ABI **SysV AMD64 <-> Win64**, bloque **TLS `fs`/`gs`** para `PT_TLS` de `392 B`, manejador **VEH** y puentes ejecutables `JMPREL` -> HLE) tras el cierre de la Fase 3 (`pre-v0.04`), manteniendo la barandilla estricta de solo lectura sobre `H:\PC Ports Rooms\PS5\Ghost of Yotei\`.

## Mapa de fases

| Fase | Nombre | Estado |
| --- | --- | --- |
| **Fase 0** | Reconocimiento (solo lectura del árbol del juego) | Completada (`pre-v0.01`) |
| **Fase 1** | Loader SELF/ELF64 + tabla dinámica SCE/NID | Completada (`pre-v0.02`) |
| **Fase 2** | HLE inicial + swapchain Vulkan 1.3 + `volk` + mapeo virtual `eboot.bin` | Completada (`pre-v0.03`) |
| **Fase 3** | Traductor RDNA2 -> SPIR-V 1.6 + pipeline cache `YVKC` + primer draw | Completada (`pre-v0.04`) |
| **Fase 4** | ABI SysV/Win64 + TLS `fs`/`gs` + VEH + puentes `JMPREL` -> HLE | **Activa / Siguiente** (`SIGUIENTE_PASO.md`) |

## Activo en este momento

- Esperando arranque de **Fase 4** en nueva sesión limpia (`Compactaciones: 0/4 | Ciclo: 1`).

## Datos clave vigentes para Fase 4

- **Imagen mapeada:** `eboot.bin` en RAM (`5 PT_LOAD`, `116.6 MiB` / `122.355.712 B`, `e_entry=0x70`, `PT_TLS=392 B`, `209.666` `R_X86_64_RELATIVE`, `715` `JMPREL`).
- **HLE:** `HleDispatcher` con `244` NIDs registrados y `70` handlers activos en `libSceAgc`, `libSceAgcDriver`, `libScePsml`, `libSceVideoOut` y `libkernel`.
- **Pipeline gráfico:** RDNA2 -> SPIR-V 1.6 validado y dibujando con Vulkan 1.3 + `volk` + caché `YVKC` en 3 etapas (`22.088 B`).
- **Entorno Vulkan:** `VK_LOADER_LAYERS_DISABLE=VK_LAYER_RTSS` documentado en `BLOQUEOS_SUPERADOS.md` (`BLK-006`).

## Probado y visto

- Limpio (pendiente de iniciar Fase 4).

## Descartado vigente

- No ejecutar `e_entry` sin tener antes trampolines SysV <-> Win64, contexto TLS y VEH activos.
- No intentar LLE de `libc.prx` hasta cubrir su capa base de `libkernel` y trampolines ABI.
- Solo lectura estricta sobre `H:\PC Ports Rooms\PS5\Ghost of Yotei\`.
