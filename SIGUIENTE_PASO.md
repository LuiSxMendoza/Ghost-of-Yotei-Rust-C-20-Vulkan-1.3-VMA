# SIGUIENTE_PASO: Fase 32 (clear por frame de DepthSurface/HTILE, G-Buffer 3D activo y draw/disp ind_miss)

## Base publicada (`pre-v0.32`, cierre de Fase 31)

- Consolidados `BLK-104`..`BLK-106` en `pre-v0.32` (rama `master`), cerrando Fase 31 en Rama B sobre `LIFTER_ABI_VERSION=33`.
- ABI vigente: `LIFTER_ABI_VERSION=33` (`abi=0xd1b943c27b0b4bb2`) con Fragment SSBO disjunto (`binding 7`, `NonWritable`), decodificacion Thick 3D (`decode_3d_to_rgba16f`), enlace `UAV3D`/3D en Fragment, `indirect_page_hints` y pacing cooperativo por `pending_disps`.
- Validacion de cierre en verde: `RESIDUAL_HITS=0`, `git ls-files` limpio (0 protegidos), `cargo test --workspace` 149/149 (`11+84+16+38`, 0 fallos, 0 warnings), Debug Gates 1..4 `EXIT=0` (`Validation: ON`, `validation_msgs=0`, `fallbacks=0`, `undrained_drops=(0,0,0)`, `snap_miss=(0,0)`, `cap_drops=(0,0)`, `cap_hits=(0,0)`), Release build 0 warnings, `G:\Ghost of Yotei\pipelines.vkcache` bit-estable en `70950661 B`, Release 160 s (`EXIT=0`, `WASAPI drops=0 underruns=1`, `undrained_drops=(0,37010,0)`, `unique_rgb=826`) y Release `--auto-wizard` 240 s (`EXIT=0`, 10 pulsos `CROSS`, `guest_pipes=724/724+cs=408/408`, `disp ind_miss=574`, `undrained_drops=(166018,285558,0)`, `WASAPI drops=0`, `validation_msgs=0`).

## Diagnostico confirmado de entrada (`p31_v4_idle_3d_trace`, `FRAME=7121`)

- `DepthSurface` `0x5002870000` nunca se limpia por frame (`ds_clr=False` en los 120 draws, `vk_swapchain.cpp:5620` solo limpia en `!initialized || ds_res_changed || ds_cb_aliased`) y llega plano en `1.0` a `C#4` (`cs=0x8000407f00`) y `C#6` (`cs=0x8000413c00`), sembrando `0x5063c20000` en blanco plano `[1.0, 1.0, 1.0, 1.0]` -> fondo lavado `dom_rgb=(245,247,248)` en `VideoOut`.
- `C#5` (`op=2667808`, `cs=0x80003dc400`) escribe `0.0` en `UAV2D:0x5002870000`, bloqueado frente a `DepthSurface` por la guarda `pick_ds` (`vk_swapchain.cpp:2434`), mientras `DB_RENDER_CONTROL` (`0xA000`) / `HTILE` (`0x50050c0000`) no disparan clear de profundidad en `rust/hle/src/pm4.rs`.
- El Z-prepass (`op=2667554..2667616`, `dc=0x66` reversed-Z `GEQUAL`) y `D#0..D#119` (`cb0=0x5052bd0000`, `dc=0x767`/`0x723`) dejan `0x5052bd0000` sin cambios (`lin_nz=52`, `uniq=3`, `ZERO_ADDR=1190` en slots muestreados), acompañados por `draw ind_miss=1206`, `disp ind_miss=574` y colapso a `grid=[1,1,1]` en `C#0` (`0x200a3adbe0`) y `C#12` (`0x500085d0e0`).

## Plan de Fase 32 (Escena 3D iluminada real sin fondo blanco plano)

1. Clear de profundidad por frame (`DB_RENDER_CONTROL` / `HTILE` `0x50050c0000` y convivencia `DepthSurface` <-> `UAV2D`):
   - Auditar via `@arquitecto` como el motor limpia `0x5002870000` / `0x50050c0000` antes de `op=2667554` (paquetes `DMA_FILL`, `DB_RENDER_CONTROL` `0xA000`, `CS` `0x29545698200` o `C#5` `cs=0x80003dc400`) y propagar `db_cleared_before` hacia `ds_need_clear` respetando reversed-Z (`0.0f`).
   - Verificar que `0x5002870000` deje de ser plano `1.0` en `C#4` y `C#6` y que `0x5063c20000` recupere iluminacion/profundidad no trivial.

2. Desbloqueo del Z-prepass y G-Buffer `D#0..D#119` (`0x5052bd0000` y `ZERO_ADDR=1190`):
   - Inspeccionar los VS/PS del Z-prepass (`vs=0x8025c50400`/`ps=0x8025ebf200`) y G-Buffer (`vs=0x80323b5f00`/`0x80258d1500`) para aislar por que `D#0..D#119` no escriben geometria visible y por que 1190 slots de textura llegan como `ZERO_ADDR`.
   - Verificar el enlace de sub-SRT/constantes de instancia en VS/PS y, solo si es estrictamente necesario, planificar `LIFTER_ABI_VERSION=34`.

3. Reduccion de `draw ind_miss` (`1206`), `disp ind_miss` (`574`) y `WASAPI underruns` en picos de 10 `CROSS`:
   - Rastrear los productores reales de `0x200a3adbe0` (`C#0`), `0x500085d0e0` (`C#12`) y las direcciones de `draw ind_miss` en `CROSS #5..#9` (`flip=3165..3677`).
   - Reducir los picos de `WASAPI underruns` (`23` en 10 `CROSS`) a `< 10` sin sacrificar el throughput de drenaje ni reintroducir bloqueos de ventana.

## Criterios de salida de Fase 32

- Escena 3D post-`CROSS` con profundidad y geometria/iluminacion visibles en `0x5002870000` -> `0x5063c20000` -> `0x5007190000`/`VideoOut` (eliminado el fondo blanco plano `(245,247,248)`), manteniendo texto UI 4K intacto.
- Caida verificada de `draw ind_miss` y `disp ind_miss` en `--auto-wizard` 240 s (10 `CROSS`), con `WASAPI drops=0` y `underruns < 10`.
- `RESIDUAL_HITS=0`, `git ls-files` limpio, `cargo test --workspace >= 149` (0 warnings), Debug Gates 1..4 `EXIT=0` (`Validation: ON`, `validation_msgs=0`, `undrained_drops=(0,0,0)`), Release build 0 warnings y `pipelines.vkcache` bit-estable.
