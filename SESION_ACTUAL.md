# SESION_ACTUAL — Punto de partida para Fase 8

> Memoria viva acotada (**máx. 60 líneas**). `Compactaciones: 0/4 | Ciclo: 6`.

## Propósito

Fase 7 completada localmente (multihilo real Win32 + TLS/DTV/VEH por hilo + sincronización real + lectura solo lectura PS5 APR/`libSceAmpr`). Punto de partida limpio para iniciar **Fase 8** (o corte `pre-v0.08` tras aprobación explícita).

## Mapa de fases

- **Publicadas:** Fase 0 (`pre-v0.01`) .. Fase 6 (`pre-v0.07`).
- **Completada localmente (pendiente de push/tag gobernado):** **Fase 7** (`docs/phase7_multithread_report.md`).
- **Siguiente:** **Fase 8** (frontera `0x16c2884` + subsistemas `AudioOut2`/`Net`/`Rtc`/`GameUpdate`/`VideoOut`/`Agc`).

## Estado verificado al cierre de Fase 7

- `cargo test --workspace`: **43/43** pasando sin warnings.
- `scripts\build.cmd --run` (con `VK_LOADER_LAYERS_DISABLE=~implicit~`): `MT: Win32 GuestThreads OK`, `SMOKE TEST OK`, exit code `0`, **0 warnings/errores de `VK_LAYER_KHRONOS_validation`**.
- `--boot-probe --lle-libc --threads --max-hle-calls 16384 --timeout-ms 3000`: **`12.014` despachos**, **`33` hilos Win32 reales (`fallos=0`)**, **`1.482` shaders AGC**, **`14` archivos / `26.905.706 B` leídos** en modo solo lectura (`/app0/sounds/scream/_generated/buss_config.bus`, `writes_rejected=0`), nueva frontera limpia `offset=0x16c2884`, `BOOT PROBE OK`.
- Línea base `--no-threads` preservada (`4.941` despachos, `0` fallbacks, `577` shaders AGC, `0x109c3ba`).

## Barandillas

- Solo lectura estricta sobre `H:\PC Ports Rooms\PS5\Ghost of Yotei\Data\`, `SHA-256.txt` y `.pkg` (`EROFS` en escrituras `/app0/`).
- Cachés únicamente en `H:\PC Ports Rooms\PS5\Ghost of Yotei\_yotei_vk_cache\`.
- Sin `git push` ni tags sin aprobación explícita (`AGENTS.md` §5).
