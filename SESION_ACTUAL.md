# SESION_ACTUAL — Arranque de Fase 8

> Memoria viva acotada (**máx. 60 líneas**). `Compactaciones: 0/4 | Ciclo: 6`.

## Propósito

Iniciar **Fase 8** tras el cierre y publicación de Fase 7 (`pre-v0.08`): superar la frontera `offset=0x16c2884` (`R9=0xffffffff`) resolviendo los 39 fallbacks reales de `libSceVideoOut`, `libSceAudioOut2`, `libSceRtc`, `libSceNet`, `libSceGameUpdate` y `libSceAgc` para despertar el registro de framebuffers reales y los primeros comandos/flips gráficos.

## Mapa de fases

- **Completadas y publicadas:** Fases 0 a 7 (`pre-v0.01` .. `pre-v0.08`).
- **Activa / siguiente:** **Fase 8** (frontera `0x16c2884`, subsistemas `VideoOut`/`AudioOut2`/`Rtc`/`Net`/`GameUpdate`/`Agc` y captura de framebuffers/flips).

## Activo en este momento

Esperando arranque de **Fase 8** en nueva sesión limpia.

## Datos clave vigentes (`pre-v0.08`)

- **Multihilo real Win32:** `33` workers creados (`34` hilos activos con `main`, `fallos=0`), `12.014` despachos HLE, `4.294` mutex locks, `47` cond waits, `133` sema waits.
- **Shaders y VFS/APR solo lectura:** `1.482` shaders AGC creados; `14` archivos / `26.905.706 B` (~25,7 MiB) leídos vía PS5 APR / `libSceAmpr` (`all_shaders.xpps`, `all_shaders.texmeshman`, `lang_english_audio.xpps`, `pulse.sprig.*`, `/app0/sounds/scream/_generated/buss_config.bus`; `writes_rejected=0`).
- **Memoria y ABI:** `841` accesos `FS:`, `1.368` `demand_commits`, `330,5 MB` en `GuestAllocator` (`727` NIDs registrados / `577` handlers en `26` módulos).
- **Frontera actual:** parada limpia en `offset=0x16c2884` (lectura `RDI+R9*4` con `R9=0xffffffff`, `addr=0x1edc25f21a4`) tras `39` fallbacks nuevos en `libSceVideoOut`, `libSceAudioOut2`, `libSceNet`, `libSceRtc`, `libSceGameUpdate` y `libSceAgc`.

## Probado y visto

Limpio (pendiente de iniciar Fase 8).

## Descartado vigente

- Nunca sostener `Mutex<HleDispatcher>` durante esperas bloqueantes (usar siempre `PendingBlockingOp` fuera de lock).
- Nunca tocar memoria invitada bajo lock sin validar/comprometer antes con `ensure_guest_range_writable` (`BLK-015`).
- Mantener `/app0/` estrictamente solo lectura (`H:\PC Ports Rooms\PS5\Ghost of Yotei\Data\`, `SHA-256.txt` y `.pkg` intactos; cachés solo en `_yotei_vk_cache\`).
