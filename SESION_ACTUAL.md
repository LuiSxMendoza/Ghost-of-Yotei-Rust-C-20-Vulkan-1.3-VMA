# SESION_ACTUAL — Inicio Fase 7 (tras cierre de Fase 6)

> Memoria viva acotada (**máx. 60 líneas**). `Compactaciones: 0/4 | Ciclo: 4`.

## Propósito

Iniciar **Fase 7** tras completar Fase 6 localmente: habilitar ejecución controlada/cooperativa de los hilos solicitados por `scePthreadCreate` para superar el bucle de espera `sceKernelUsleep(1000)` en `offset 0x109c3ba`, conectar la E/S interna de `libc.prx` al VFS solo lectura `/app0/` y resolver el `exit(1)` en modo HLE puro (`0x166360e`) y los 6 stubs `[stub0]` restantes.

## Mapa de fases

- **Completadas:** Fase 0 (`pre-v0.01`), Fase 1 (`pre-v0.02`), Fase 2 (`pre-v0.03`), Fase 3 (`pre-v0.04`), Fase 4 (`pre-v0.05`), Fase 5 (`pre-v0.06`), Fase 6 (local, pendiente de aprobación para `pre-v0.07`).
- **Activa / Siguiente:** **Fase 7** (ver `SIGUIENTE_PASO.md`).

## Activo en este momento

Fase 6 cerrada limpiamente con `40/40` tests, smoke test limpio y `0` fallbacks genéricos en `--boot-probe` y `--boot-probe --lle-libc` (`--max-hle-calls 16384`). Esperando aprobación para release `pre-v0.07` o inicio de Fase 7.

## Datos clave vigentes

- **HLE:** `698` NIDs registrados / `531` handlers implementados en `25` módulos (`116/116` imports de `libc.prx` conocidos, `102` implementados, `0` fallbacks).
- **VFS `/app0/` solo lectura (`rust/hle/src/vfs.rs`):** activo en `libc` y `libkernel`; leyó `5.736.808 B` reales (`cache_ps5/playgo.pgm` + `save_icon.png`) con `writes_rejected=0`.
- **Frontera `--lle-libc --max-hle-calls 16384`:** `4.940` despachos, `577` shaders AGC creados, `24` `scePthreadCreate`, `209` `FS:` emulados y parada limpia por bucle `sceKernelUsleep(1000)` en `offset 0x109c3ba` (**0 crashes**).
- **Frontera `--boot-probe --max-hle-calls 16384` (HLE puro):** `12.011` despachos, `577` shaders AGC, `570` `fread` reales, `24` `scePthreadCreate`, parada en `exit(1)` (`offset 0x166360e`).
- **Stubs `[stub0]` restantes (6):** `libkernel::tU5e3f9gSiU`, `libSceAgc::BfBDZGbti7A`, `libSceAgc::wRbq6ZjNop4`, `libSceAgcDriver::MM4IZSEYytQ`, `libSceAgcDriver::XlNp7jzGiPo`, `libSceVideoOut::Nv8c-Kb+DUM`.

## Probado y visto

Limpio (hechos de Fase 6 migrados a `ESTADO_PROYECTO.md`, `BLOQUEOS_SUPERADOS.md` y `docs/phase6_init_main_report.md`).

## Descartado vigente

- Mantener `VehGuard`, límite `--max-hle-calls` y el VFS estrictamente solo lectura activos en todas las sondas.

## Barandillas

- Solo lectura estricta sobre `H:\PC Ports Rooms\PS5\Ghost of Yotei\Data\`, `SHA-256.txt` y `.pkg`.
- Cachés y temporales únicamente en `H:\PC Ports Rooms\PS5\Ghost of Yotei\_yotei_vk_cache\`.
- Sin `git push` ni tags sin aprobación explícita (`AGENTS.md` §5).
