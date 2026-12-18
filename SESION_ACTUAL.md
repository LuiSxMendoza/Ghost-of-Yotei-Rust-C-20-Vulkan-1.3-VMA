# SESION_ACTUAL — Arranque de Fase 12 (`pre-v0.12` publicado)

> Memoria viva acotada (**máx. 60 líneas**). `Compactaciones: 0/4 | Ciclo: 25`.

## Propósito

Iniciar **Fase 12**: vincular descriptores/recursos reales (`USER_DATA` SGPRs, `V#`/`T#`/`S#`) en los `DRAW_*`/`DISPATCH_*` PM4 -> Vulkan 1.3 para lograr render **`[LIVE]`** real sobre el framebuffer 4K y cruzar el final de `/app0/movies/cutscene/v_splash_america.bsf` hacia las primeras pantallas de UI/título, tras el cierre y publicación de Fase 11 (`pre-v0.12`).

## Mapa de fases

- **Completadas:** Fases `0` a `11` (`pre-v0.01` .. `pre-v0.12` publicadas en GitHub).
- **Activa / siguiente:** **Fase 12** (ver `SIGUIENTE_PASO.md`).

## Activo en este momento

- Esperando arranque de Fase 12 en nueva sesión limpia.

## Datos clave vigentes

- **HLE:** `847` NIDs registrados / `770` handlers implementados (`fallbacks=0`), `58/58` tests Rust en verde.
- **Multihilo y rendimiento:** `35` hilos Win32 sin fallos (`388.752` despachos en 15 s Debug con fast-path lock-free `RwLock`), `14` archivos `/app0/` / `53.538.082 B` leídos en solo lectura (`writes_rejected=0`).
- **Vídeo y audio:** `v_splash_america.bsf` animado continuo (Windows MFT `CODECAPI_AVLowLatencyMode` + `NO_PTS`, `DPB=2 AUs`, `26` frames `1920x1080` en 15 s Debug y >120 continuos), `libSceAjm` (17 NIDs), `AudioOut2`/SCREAM/AIO/APR ordenado sin crashes.
- **PM4 Oberon y Vulkan 1.3:** `20.668` pkts en `19` opcodes (`CB0=0xA04B` -> `0x5056b90000 3840x2160`), `DRAWS=261 (sh_match=261)`, `DISPATCHES=1.396 (sh_match=1.396)` y primeros `pm4_draws_vk=8` / `pm4_dispatches_vk=32` en `--boot-window-smoke` (`1.647` frames, `guest_blits=209`, `validation_msgs=0`).

## Probado y visto

- Limpio (pendiente de iniciar Fase 12).

## Descartado vigente (barandillas obligatorias)

- Mantener solo lectura estricta en `H:\PC Ports Rooms\PS5\Ghost of Yotei\Data\`, `SHA-256.txt` y `.pkg` (cachés solo en `_yotei_vk_cache\`).
- Mantener `PendingBlockingOp` fuera de `Mutex<HleDispatcher>`, `ensure_guest_range_readable`/`writable`, filtro canónico `mov r10, rcx; syscall` (`BLK-031`) y blindaje `SuspendThread`/UAF (`BLK-028`).
