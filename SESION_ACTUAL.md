# SESION_ACTUAL — Inicio limpio de Fase 10 (tras corte `pre-v0.10`)

> Memoria viva acotada (**máx. 60 líneas**). `Compactaciones: 0/4 | Ciclo: 10`.

## Propósito

Iniciar **Fase 10**: resolver e implementar `libSceVideodec2` (4 NIDs) y `libSceSystemService::3RQ5aQfnstU` detectados en el flip #11 para desbloquear la secuencia de vídeo/intro y/o los primeros `DRAW_*` reales en `--boot-window`, tras el cierre de Fase 9 (`pre-v0.10`).

## Mapa de fases

- **Completadas:** Fases `0` a `9` (`pre-v0.01` .. `pre-v0.10`).
- **Activa / siguiente:** **Fase 10** (`libSceVideodec2`, primeros `DRAW_*`/`DISPATCH_*` reales y ejecución PM4 -> Vulkan 1.3).

## Activo en este momento

Esperando arranque de **Fase 10** en nueva sesión limpia.

## Datos clave vigentes

- **HLE:** `836` NIDs registrados / `747` handlers implementados (`0` fallbacks genéricos, `0` `stub0` activos en `libSceAgc`; `libkernel::tU5e3f9gSiU` sin marcar implementado).
- **PM4 y multi-flip:** decodificador PM4 Type-3/0/2 activo (`3.782` paquetes en `5` flips estables; `10.154` paquetes en `11` flips de ráfaga extendida).
- **Puente Vulkan 1.3 (`--boot-window-smoke`):** OK (`838` frames Vulkan presentados, `5` flips vivos, `0` warnings de `VK_LAYER_KHRONOS_validation`, `53/53` tests en verde).
- **Shaders reales:** `256/256` levantados a SPIR-V 1.6 (`94.3%` ISA RDNA2: `155.169/164.487` instrucciones sobre los `1.482` shaders AGC capturados).
- **Frontera en flip #11:** `libSceSystemService::3RQ5aQfnstU` y 4 NIDs de `libSceVideodec2` (`CNNRoRYd8XI`, `RnDibcGCPKw`, `eD+X2SmxUt4`, `qqMCwlULR+E`).

## Probado y visto

Limpio (pendiente de iniciar Fase 10).

## Descartado y barandillas vigentes

- Mantener solo lectura estricta en `/app0/` (`H:\PC Ports Rooms\PS5\Ghost of Yotei\Data\`, `SHA-256.txt`, `.pkg`).
- Mantener `PendingBlockingOp` fuera de `Mutex<HleDispatcher>`, `ensure_guest_range_readable`/`writable` en todo acceso invitado y contador acumulado `pending_triggers` en `GuestEqueue`.
- Usar `VK_LOADER_LAYERS_DISABLE=VK_LAYER_RTSS` al validar `0` warnings de `VK_LAYER_KHRONOS_validation`; no hacer `git push` ni tags sin aprobación explícita.
