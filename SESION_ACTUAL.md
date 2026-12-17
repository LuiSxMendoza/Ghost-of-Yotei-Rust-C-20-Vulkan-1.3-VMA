# SESION_ACTUAL — Fase 11 (Reproducción Continua del Splash y Primeros `DRAW_*`/`DISPATCH_*` PM4)

> Memoria viva acotada (**máx. 60 líneas**). `Compactaciones: 0/4 | Ciclo: 11`.

## Propósito

Iniciar **Fase 11** tras el cierre y publicación de **Fase 10 (`pre-v0.11`)**: diagnosticar por qué `frames_decoded` se estabiliza en `10` cuadros en `v_splash_america.bsf` y por qué `DRAWS`/`DISPATCHES` siguen en `0` tras `37` flips y `33.958` paquetes PM4, desbloquear la reproducción continua del splash y localizar/ejecutar los primeros `DRAW_*`/`DISPATCH_*` reales hacia Vulkan 1.3 (`[LIVE]`).

## Mapa de fases

- **Completadas:** Fases `0` a `10` (`pre-v0.01` .. `pre-v0.11`).
- **Activa / siguiente:** **Fase 11** (reproducción continua de vídeo, auditoría PM4 y primeros `DRAW_*`/`DISPATCH_*` en Vulkan 1.3).

## Activo en este momento

Esperando arranque de **Fase 11** en nueva sesión limpia.

## Datos clave vigentes

- **HLE / ABI / Multihilo:** `847` NIDs registrados / `759` handlers implementados (`0` fallbacks), `34` hilos Win32 reales (`fallos=0`), `55/55` tests Rust en verde.
- **VFS/APR solo lectura:** `13` archivos únicos / `53.545.122 B` leídos desde `/app0/` (incluyendo `/app0/movies/cutscene/v_splash_america.bsf`; `writes_rejected=0`).
- **Vídeo real:** `libSceVideodec2` 9/9 + Windows Media Foundation MFT (`mfplat.dll` dinámico, sin FFmpeg) decodificando H.264 `1920x1080` real (`NV12 -> RGBA8 BT.709`).
- **Puente visual Vulkan 1.3:** `--boot-window-smoke` OK (`2.642` frames Vulkan, `1.797` blits `[VIDEO]`, `0` warnings de `VK_LAYER_KHRONOS_validation`); modo interactivo con pausa `[PAUSED - ESC/X]`.
- **Frontera actual:** `37` flips / `33.958` paquetes PM4 en sonda extendida con `frames_decoded=10` y `DRAWS=0` / `DISPATCHES=0` (`VideoOut` `nonzero=no`).

## Probado y visto

Limpio (pendiente de iniciar Fase 11).

## Descartado y barandillas vigentes

- Mantener **solo lectura estricta** en `H:\PC Ports Rooms\PS5\Ghost of Yotei\Data\`, `SHA-256.txt` y `.pkg`; cachés solo en `_yotei_vk_cache\`.
- Ejecutar siempre `PendingBlockingOp` fuera de `Mutex<HleDispatcher>` (incluyendo `Videodec2Decode`) y validar rangos invitados con `ensure_guest_range_readable`/`writable`.
- Mantener carga dinámica de `mfplat.dll`/`ole32.dll` con GUIDs estáticos (sin `mfuuid.dll` ni dependencias externas).
- Validar Vulkan con `VK_LOADER_LAYERS_DISABLE=VK_LAYER_RTSS`; prohibido `git push`/tags sin aprobación explícita.
