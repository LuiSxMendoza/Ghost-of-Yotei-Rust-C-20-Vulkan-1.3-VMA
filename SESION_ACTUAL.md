# SESION_ACTUAL — Inicio Fase 7 (tras release `pre-v0.07`)

> Memoria viva acotada (**máx. 60 líneas**). `Compactaciones: 0/4 | Ciclo: 4`.

## Propósito

Iniciar **Fase 7** (multihilo real `scePthreadCreate` con TLS/DTV/VEH por hilo y sincronización real para cruzar la espera en `sceKernelUsleep(1000)` a `0x109c3ba`) tras el cierre y publicación de Fase 6 (`pre-v0.07`).

## Mapa de fases

- **Completadas:** Fase 0 (`pre-v0.01`), Fase 1 (`pre-v0.02`), Fase 2 (`pre-v0.03`), Fase 3 (`pre-v0.04`), Fase 4 (`pre-v0.05`), Fase 5 (`pre-v0.06`), Fase 6 (`pre-v0.07`).
- **Activa / Siguiente:** **Fase 7** (ver `SIGUIENTE_PASO.md`).

## Activo en este momento

Esperando arranque de Fase 7 en nueva sesión limpia.

## Datos clave vigentes

- **HLE / LLE:** `698` NIDs registrados / `531` handlers implementados en `25` módulos (`0` fallbacks en arranque; `libc.prx` LLE `116/116` conocidos, `102` implementados).
- **Arranque real (`eboot.bin`):** completa `.init_array`, entra a `main()`, registra `577` shaders AGC y solicita `24` hilos en `scePthreadCreate`.
- **VFS solo lectura `/app0/`:** lee `5.736.808 B` reales (`playgo.pgm`, `save_icon.png`) con `writes_rejected=0`.
- **Frontera vigente (`--lle-libc --max-hle-calls 16384`):** espera cooperativa sin crashes en `sceKernelUsleep(1000)` (`offset 0x109c3ba`, `209` accesos `FS:` emulados, `4.940` despachos).

## Probado y visto

Limpio (pendiente de iniciar Fase 7).

## Descartado vigente

- Mantener solo lectura estricta en `/app0/`, `VehGuard` y límites acotados durante pruebas multihilo iniciales.

## Barandillas

- Solo lectura estricta sobre `H:\PC Ports Rooms\PS5\Ghost of Yotei\Data\`, `SHA-256.txt` y `.pkg`.
- Cachés y temporales únicamente en `H:\PC Ports Rooms\PS5\Ghost of Yotei\_yotei_vk_cache\`.
- Sin `git push` ni tags sin aprobación explícita (`AGENTS.md` §5).
