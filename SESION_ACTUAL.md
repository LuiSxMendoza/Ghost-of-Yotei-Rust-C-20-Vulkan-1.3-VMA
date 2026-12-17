# SESION_ACTUAL — Inicio limpio de Fase 10 (tras cierre de Fase 9)

> Memoria viva acotada (**máx. 60 líneas**). `Compactaciones: 0/4 | Ciclo: 10`.

## Punto de partida vigente

- **Fase 9 cerrada localmente** (pendiente de aprobación explícita para corte/push `pre-v0.10`).
- **Puertas en verde:** `cargo test --workspace` (`53/53`), `scripts\build.cmd --run` (`SMOKE TEST OK`, `0` warnings con `VK_LOADER_LAYERS_DISABLE=VK_LAYER_RTSS`), `--boot-probe` (`BOOT PROBE OK`), `--target-flips 5` (`flips=5`, `3.782` PM4, `0` fallbacks, `fallos=0`) y `--boot-window-smoke` (`flips=5`, `838` frames Vulkan, `0` warnings, `BOOT WINDOW OK`).
- **Cobertura HLE:** `836` NIDs registrados / `747` handlers implementados (`0` stubs activos en `libSceAgc`; `libkernel::tU5e3f9gSiU` sigue sin marcar implementado).
- **Auditoría real de shaders:** `1.482` shaders AGC (`100%` cabecera `"1234"`), `256/256` levantados a SPIR-V 1.6 (`94.3%` ISA RDNA2 decodificada).
- **Frontera siguiente (flips 6..11 en `--target-flips 12`):** `flips=11`, `10.154` PM4, FB aún todo ceros (`DRAWS=0`, `DISPATCHES=0`) y 5 fallbacks nuevos: `libSceSystemService::3RQ5aQfnstU` y `libSceVideodec2` (`CNNRoRYd8XI`, `RnDibcGCPKw`, `eD+X2SmxUt4`, `qqMCwlULR+E`).

## Siguiente foco (Fase 10)

1. Implementar `libSceSystemService::3RQ5aQfnstU` y los 4 NIDs de `libSceVideodec2` para avanzar más allá del flip #11.
2. Capturar los primeros `DRAW_*` / `DISPATCH_*` y `CB_COLOR0_BASE` reales del motor.
3. Traducir los primeros comandos PM4 + shaders RDNA2 hacia Vulkan 1.3 para lograr `nonzero=si` / `guest_blits > 0` en `--boot-window`.

## Barandillas vigentes

- Solo lectura estricta en `H:\PC Ports Rooms\PS5\Ghost of Yotei\Data\`, `SHA-256.txt` y `.pkg`.
- Cachés/temporales solo en `H:\PC Ports Rooms\PS5\Ghost of Yotei\_yotei_vk_cache\`.
- Nunca sostener `Mutex<HleDispatcher>` en esperas; validar memoria invitada con `ensure_guest_range_*`.
- Usar `VK_LOADER_LAYERS_DISABLE=VK_LAYER_RTSS` al verificar `0` warnings de validación Vulkan.
- Ningún `git push` ni tag sin aprobación explícita (§5 de `AGENTS.md`).
