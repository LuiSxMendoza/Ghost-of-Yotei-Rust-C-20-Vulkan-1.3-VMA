# SESION_ACTUAL — Cierre de Fase 11 y punto de partida de Fase 12

> Memoria viva acotada (**máx. 60 líneas**). `Compactaciones: 0/4 | Ciclo: 25`.

## Estado al cierre limpio de Fase 11

- **Fases completadas:** Fases `0` a `11` (`pre-v0.01` .. `pre-v0.11` publicadas; Fase 11 commiteada localmente, pendiente de aprobación para corte `pre-v0.12` y push gobernado).
- **Hitos consolidados en Fase 11 (`BLK-026`..`BLK-031`):**
  - Reproducción continua de `/app0/movies/cutscene/v_splash_america.bsf` desbloqueada: **`frames_decoded=26`** (`1920x1080`, `aus=28`) en Debug 15 s con reloj SCREAM/AudioOut2 activo (`pushes=419, advances=419`), `libSceAjm` (`ajm.rs`, 17 NIDs), `libkernel` AIO y `libSceAmpr::j0+3uJMxYJY` ordenado.
  - Auditoría completa de **19 opcodes PM4 RDNA2/Oberon** (`20.668` paquetes): **`DRAWS=261 (sh_match=261)`**, **`DISPATCHES=1.396 (sh_match=1.396)`**, **`CB0=0x5056b90000 (3840x2160)`**, `VS=0x80003f9b00`, `PS=0x8000416a00`, `CS=0x142c7acad00`.
  - Puente Vulkan 1.3 conectado a `DRAW_*`/`DISPATCH_*` reales (`VkLiftedPipeline::initialize_compute_from_rdna2`, `yotei_runtime_pm4_last_draw`/`last_dispatch`): `--boot-window-smoke` presenta **`1.647` frames** (`guest_blits=209`, `pm4_draws_vk=8`, `pm4_dispatches_vk=32`, **`validation_msgs=0`**).
  - Todas las sondas temporales retiradas y **58/58 tests** en `cargo test --workspace`.

## Siguiente foco (Fase 12)

1. Levantar y enlazar los shaders RDNA2 reales (`VS`/`PS`/`CS`) y descriptores `CB0` capturados en `DRAW_*`/`DISPATCH_*` hacia render targets Vulkan 1.3 para lograr composición `[LIVE]` real (`nonzero=si`).
2. Conectar salida de audio PCM real (WASAPI) desde `AudioOut2`/`AJM` y habilitar entrada interactiva `libScePad` para saltar la intro y avanzar hacia el menú principal.

## Barandillas vigentes

- Solo lectura estricta en `H:\PC Ports Rooms\PS5\Ghost of Yotei\Data\`, `SHA-256.txt` y `.pkg`; cachés solo en `_yotei_vk_cache\`.
- `PendingBlockingOp` fuera de `Mutex<HleDispatcher>`, validación de rangos invitados, `0` warnings Vulkan (`VK_LOADER_LAYERS_DISABLE=~implicit~`), sin `git push` ni tags sin aprobación explícita.
