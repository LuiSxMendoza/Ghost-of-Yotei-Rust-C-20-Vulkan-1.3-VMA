# SIGUIENTE_PASO — Fase 25

## Punto de partida exacto

- Version publicada: `pre-v0.25` (Fase 24 cerrada; Bloque 1 en `c2f2cfe`, Bloque 2 y docs de cierre en el commit de corte `pre-v0.25`).
- Informe de fase cerrado: `docs/phase24_opseq_readback_depth_and_atomic_pm4_report.md`.
- ABI vigente: `LIFTER_ABI_VERSION=23` (`abi=0x82a3d523e1a7acc0`).
- Bloqueos cerrados en Fase 24: `BLK-074` (`0xA007` + guarda `zvalid`), `BLK-075` (`yotei_runtime_pm4_drain_batch`), `BLK-076` (crop `T#` `req_w`/`req_h` + `active_w/h` + clear completo en `res_changed`) y `BLK-077` (`MIMG 0x37/0x4f/0x24/0x1f`, `DS 0xdf`).
- Baseline validado en `pre-v0.25`:
  - `cargo test --workspace`: `114/114` (`9+60+16+29`), `0` warnings.
  - Debug Gates 1..3 (`VK_LOADER_LAYERS_DISABLE=~implicit~`): `EXIT=0`, `Validation: ON`, `[SelfCheck] cb_format=OK`, `SMOKE TEST OK`, `BOOT PROBE OK`, `fallbacks=0`, `writes_rejected=0`.
  - Debug Gate 4 caliente (`p24_b2_gate4_warm.log`): `EXIT=0`, `YVKC hit: 3834312 bytes`, `frames=714`, `guest_pipes=24/24+cs=87/87`, `undrained_drops=(0,0,0)`, `snap_miss=(0,0)`, `cap_drops=(0,0)`, `at9_sf_ok=252 at9_sf_fail=0`, `validation_msgs=0`.
  - Release build: `EXIT=0`, `0` warnings (`build-release\yotei_vk.exe`, `3613184 B`).
  - Release 120 s sin traza (`p24_b2_rel_notrace_120.log`): `EXIT=0`, `frames=11795`, `flips=577`, `cb0_blits=9539`, `cb0_surfaces=117/256`, `pm4_draws_vk=12494`, `pm4_dispatches_vk=86306 [ind_vk=10762, ind_miss=2308]`, `guest_pipes=24/24+cs=95/95 hits=103874`, `uav_writes=73029`, `chain_hits=139638`, `dbOlWdppb4o=15385`, `undrained_drops=(0,0,0)`, `snap_miss=(0,0)`, `cap_drops=(0,0)`, `fallbacks=0`, `writes_rejected=0`, `validation_msgs=0`, `WASAPI drops=40256` (`underruns=799`, `peak=0.533`, sin contencion en `yotei_runtime_pm4_drain_batch`).
  - Captura `phase21_cb0_capture.png`: eliminada saturacion blanca `~0.998` (`unique_rgb=1`, `dom_rgb=(255,255,255)` -> `unique_rgb=3`, `dom_rgb=(2,2,2)`, `non_dominant=96851 [4.67067%]`, `min_lin=-0.000691891`, `max_lin=0.000531197`).
  - Higiene: `RESIDUAL_HITS=0` (`cpp=0`, `rust=0`) para `[SONDA`; `git ls-files` limpio.

## Plan de Fase 25 (en orden de prioridad)

1. Materializar Depth/Stencil Vulkan real (`VkImage` + vistas D/S + transiciones `synchronization2`) cuando `zvalid=1` (`0x5002870000` / `0x5004850000`, dimensiones Oberon `3840x2160` acotadas al tamaño de render real).
2. Investigar y resolver `UAV2D_IND_MISS` (`op=19016..19018` en pase de `AO`; `ind_miss=2308` en Release 120 s) para recuperar la señal de `AO` y avanzar la salida de `CB0` mas alla de `unique_rgb=3`.
3. Implementar eviccion LRU en `cb0_surface_cache_` (`256u`) para sostener escenas largas sin agotar el techo de superficies.
4. Revisar pacing y dimensionamiento del ring de `WasapiAudioOut` (`600 ms`) frente a rafagas de audio producidas por mayor throughput invitado (`flips=463 -> 577`, `drops=40256`, `underruns=1138 -> 799`).
5. Opcional segun traza de Fase 25: comparacion real (`sampler2DShadow`) para `MIMG 0x4f` (`IMAGE_GATHER4_C_LZ`) y atomic float (`VK_EXT_shader_atomic_float`) para `MIMG 0x1f` (`IMAGE_ATOMIC_FMAX`) si inciden en el sombreado.

## Criterios de salida de Fase 25

- Depth/Stencil Vulkan activo con `zvalid=1` sin errores de validacion ni `DEVICE_LOST`.
- Reduccion verificada de `ind_miss` y avance visual medible en `phase21_cb0_capture.png` (mas alla de `unique_rgb=3`).
- Eviccion LRU en `cb0_surface_cache_` verificada sin `UAF` ni regresiones.
- `cargo test --workspace` (`>=114`, `0` warnings), 4 puertas Debug secuenciales (`VK_LOADER_LAYERS_DISABLE=~implicit~`, `Validation: ON`, `validation_msgs=0`), Release build (`0` warnings), Release 120 s sin traza (`snap_miss=(0,0)`, `undrained_drops=(0,0,0)`, `cap_drops=(0,0)`), `RESIDUAL_HITS=0` y `git ls-files` limpio.
