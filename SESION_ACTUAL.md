Compactaciones: 0/4 | Ciclo: 141 | Actualizado: 2026-12-30 18:32

# SESION_ACTUAL: Arranque de Fase 32 sobre `pre-v0.32` (DepthSurface clear, G-Buffer 3D e ind_miss)

## 1. Proceso activo

- Fase 31 publicada como `pre-v0.32` en Rama B (`LIFTER_ABI_VERSION=33`, `abi=0xd1b943c27b0b4bb2`, `BLK-104`..`BLK-106`).
- Punto de partida listo para Fase 32 segun `SIGUIENTE_PASO.md`: clear por frame de `DepthSurface` `0x5002870000` (`DB_RENDER_CONTROL` / `HTILE`), desbloqueo de `D#0..D#119` en G-Buffer `0x5052bd0000` y reduccion de `draw`/`disp ind_miss` + `WASAPI underruns` en picos de 10 `CROSS`.

## 2. Pendientes

- Consultar a `@arquitecto` al iniciar Fase 32 sobre como el motor limpia `0x5002870000` / `HTILE` `0x50050c0000` antes de `op=2667554` (`DMA_FILL`, `DB_RENDER_CONTROL` `0xA000`, `CS` `0x29545698200` o `C#5` `0x80003dc400`).
- Investigar por que `D#0..D#119` dejan `0x5052bd0000` en `lin_nz=52`, `uniq=3`, `ZERO_ADDR=1190` y rastrear los productores de `draw ind_miss=1206` y `C#0`/`C#12` (`grid=[1,1,1]`).
- Bajar `WASAPI underruns` en picos de 10 `CROSS` (`23 -> < 10`) manteniendo `drops=0`.

## 3. Informacion recabada

- Traza valida de referencia `p31_v4_idle_3d_trace/trace.jsonl` (`FRAME=7121`, `op_seq=2667554..2668436`, 120 draws, 108 dispatches): `ds_clr=False` en todos los draws (`vk_swapchain.cpp:5620`), `C#5` (`0x80003dc400`) bloqueado por `pick_ds` (`vk_swapchain.cpp:2434`), `C#4` (`0x8000407f00`) y `C#6` (`0x8000413c00`) leyendo `0x5002870000=1.0` -> `0x5063c20000=[1,1,1,1]` -> fondo lavado `dom_rgb=(245,247,248)`.
- `C#0` (`cs=0x80003b2200`, `ind_va=0x200a3adbe0`) y `C#12` (`cs=0x8000268900`, `ind_va=0x500085d0e0`) colapsan a `grid=[1,1,1]`.
- `G:\Ghost of Yotei\pipelines.vkcache`: `70950661 B` bit-estable (`0 B` de deriva).

## 4. Descartado

- Parche menor ABI-neutral en Fase 31 (Rama A): el fondo blanco `(245,247,248)` combina falta de clear `DepthSurface`/`HTILE`, G-Buffer `D#0..D#119` y `ind_miss` multi-modulo.
- `THREAD_PRIORITY_BELOW_NORMAL` en `JobWorkerLow*` (`cpp/abi-sys/guest_threads.cpp` limpio).

## 5. Confirmado

- Base `pre-v0.32` validada: `RESIDUAL_HITS=0`, `cargo test --workspace` 149/149 (0 warnings), Debug Gates 1..4 `EXIT=0` (`Validation: ON`, `validation_msgs=0`, `undrained_drops=(0,0,0)`), Release build 0 warnings, Release 160 s (`WASAPI drops=0 underruns=1`, `undrained_drops=(0,37010,0)`, `unique_rgb=826`), Release `--auto-wizard` 240 s (`EXIT=0`, 10 `CROSS`, `724+408` pipelines, `cap_hits=(0,0)`, `disp ind_miss=574`, `undrained_drops=(166018,285558,0)`, `WASAPI drops=0`).

## 6. Cambios aplicados

- Corte `pre-v0.32` (Fase 31) sincronizado en `CHANGELOG.md`, `ESTADO_PROYECTO.md`, `README.md`, `BLOQUEOS_SUPERADOS.md`, `docs/phase31_abi_v33_fragment_ssbo_uav3d_lighting_report.md`, `SIGUIENTE_PASO.md` y `SESION_ACTUAL.md`.
