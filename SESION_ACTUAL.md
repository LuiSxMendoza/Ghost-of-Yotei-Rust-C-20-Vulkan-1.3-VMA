Compactaciones: 0/4 | Ciclo: 100 | Actualizado: 2026-12-24 17:42

# SESION_ACTUAL — Punto de partida de Fase 25 (`pre-v0.25`)

## 1. Proceso activo

- Fase 24 cerrada y publicada en `pre-v0.25` (Bloque 1 `c2f2cfe` + Bloque 2 y docs de cierre).
- Lista para abrir Fase 25 conforme a `SIGUIENTE_PASO.md`.

## 2. Pendientes

- Materializar Depth/Stencil Vulkan real (`VkImage` + vistas D/S + transiciones `synchronization2`) cuando `zvalid=1` (`0x5002870000`/`0x5004850000`).
- Investigar y resolver `UAV2D_IND_MISS` (`op=19016..19018`, `ind_miss=2308` en Release 120 s).
- Implementar eviccion LRU en `cb0_surface_cache_` (`256u`).
- Revisar sizing/pacing del ring de `WasapiAudioOut` (`600 ms`) frente a rafagas de audio (`drops=40256`, `underruns=799`).

## 3. Informacion recabada

- ABI vigente: `LIFTER_ABI_VERSION=23` (`abi=0x82a3d523e1a7acc0`).
- `cargo test --workspace`: `114/114` (`9+60+16+29`, `0` warnings).
- Puertas Debug 1..4 (`VK_LOADER_LAYERS_DISABLE=~implicit~`): `EXIT=0`, `Validation: ON`, `[SelfCheck] cb_format=OK`, `SMOKE TEST OK`, `BOOT PROBE OK` x2, Gate 4 caliente (`YVKC hit: 3834312 B`, `frames=714`, `guest_pipes=24/24+cs=87/87`, `undrained_drops=(0,0,0)`, `snap_miss=(0,0)`, `cap_drops=(0,0)`, `at9_sf_ok=252 at9_sf_fail=0`, `validation_msgs=0`).
- Release build: `EXIT=0`, `0` warnings (`3613184 B`).
- Release 120 s sin traza (`p24_b2_rel_notrace_120.log`): `EXIT=0`, `frames=11795`, `flips=577`, `cb0_blits=9539`, `cb0_surfaces=117/256`, `pm4_draws_vk=12494`, `pm4_dispatches_vk=86306 [ind_vk=10762, ind_miss=2308]`, `guest_pipes=24/24+cs=95/95 hits=103874`, `dbOlWdppb4o=15385`, `WASAPI drops=40256`, `underruns=799`, `peak=0.533`, `validation_msgs=0`.
- `phase21_cb0_capture.png`: `unique_rgb=3`, `dom_rgb=(2,2,2)`, `non_dominant=96851 [4.67067%]`, `min_lin=-0.000691891`, `max_lin=0.000531197` (`sha1=5796dd10d28d`).

## 4. Descartado

- Contencion de lock entre `yotei_runtime_pm4_drain_batch` y WASAPI (`ring_mutex_` y `AudioOut2Shared` no comparten `dispatcher.lock()`).
- `PS=0x80003f9b00` (`DRAW#21`) como bug de tonemap.

## 5. Confirmado

- `BLK-074` (`0xA007` Oberon `3840x2160` + guarda `zvalid`) y `BLK-075` (`yotei_runtime_pm4_drain_batch`).
- `BLK-076` (crop `T#` `req_w/h`, `active_w/h` UAV2D, clear completo en `res_changed`) elimina la saturacion blanca `~0.998`.
- `BLK-077` (`MIMG 0x37/0x4f/0x24/0x1f`, `DS 0xdf`, `LIFTER_ABI_VERSION=23`) validado con `spirv-val.exe --target-env vulkan1.3`.
- `RESIDUAL_HITS=0` para `[SONDA` en `cpp/` y `rust/`.

## 6. Cambios aplicados

- Cierre de Fase 24 y corte `pre-v0.25`: actualizados `docs/phase24_opseq_readback_depth_and_atomic_pm4_report.md`, `BLOQUEOS_SUPERADOS.md` (`BLK-074`..`BLK-077`), `CHANGELOG.md`, `ESTADO_PROYECTO.md`, `README.md`, `SIGUIENTE_PASO.md`, `SESION_ACTUAL.md` y `Reporte fin de Fase.MD` (ignorado por git).
