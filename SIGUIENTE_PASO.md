# SIGUIENTE_PASO: Fase 31 (iluminacion 3D / tonemap ABI v33, UAV3D en Fragment y `disp ind_miss`)

## Base publicada (`pre-v0.31`, cierre de Fase 30)

- Consolidados `BLK-100`..`BLK-103` en `pre-v0.31`, manteniendo `LIFTER_ABI_VERSION=32` (`abi=0x55dcca089c7bea75`) sin tocar `rust/shader-lifter/`.
- Validacion de cierre en verde: `RESIDUAL_HITS=0`, `git ls-files` limpio (0 protegidos), `cargo test --workspace` 147/147 (`11+83+16+37`, 0 fallos, 0 warnings), Debug Gates 1..4 `EXIT=0` (`Validation: ON`, `validation_msgs=0`, `undrained_drops=(0,0,0)`), Release build 0 warnings, Release 160 s limpio (`EXIT=0`, `WASAPI drops=0 underruns=1`, `draw ind_miss=0`, `ssbo_cache mem_ops=6121`, `undrained_drops.draw=390`) y Release `--auto-wizard` 240 s (`EXIT=0`, 8 pulsos `CROSS`, `guest_pipes=293/293+cs=385/385`, `cap_hits=(0,0)`, `draw ind_miss=33`, `disp ind_miss=772`, `WASAPI drops=0`, `fallbacks=0`, `validation_msgs=0`).
- G-Buffer 3D (`0x5052bd0000` y `MRT1..4`) ya produce pixeles 3D reales tras subir `MAX_SHADER_LIFT_BYTES` a `131072` B.

## Plan de Fase 31 (Visible 3D lighting/tonemap con `LIFTER_ABI_VERSION=33`)

1. Captura diagnostica inicial (1 sola corrida focalizada antes de subir ABI):
   - Filtrar el volcado de dispatches por VA destino en `{0x5063c20000, 0x505cb30000, 0x5062be0000, 0x5062bf0000, 0x5062cf0000, 0x50426e0000}` o `cs_va` en `{0x8000413c00, 0x80003ce300, 0x8000403100, 0x80003c7b00, 0x800031ff00, 0x8000245a00}` para superar el cap `trace_max_disps_=80`.
   - Inspeccionar en una sonda deduplicada por `(shader_va, va)` los opcodes `Mubuf`, `Flat`, `MimgOp::AtomicFmax/Other`, `sampled_tex3d_slots`, `uav3d_image_slots` y `uses_ssbo` en `ps=0x80003b0a00`, `ps=0x8000223b00`, `ps=0x8000353700`, `ps=0x80316cb600` y los CS de histograma/auto-exposicion/LUTs, mas los primeros 16 B en RAM de `0x50091c0800`.

2. Habilitar SSBO `binding 7` en Fragment Shaders (`LIFTER_ABI_VERSION=33`):
   - Levantar `MUBUF` en Fragment (`rust/shader-lifter/src/ir.rs:923-970`) particionando de forma disjunta los indices de `binding 7` entre Vertex y Fragment en `rust/shader-lifter/src/spirv_emit.rs:653-674` y `cpp/gpu-vk/vk_lifted_pipeline.cpp:990` para desbloquear `ps=0x80316cb600` (`0x503d280000`) y `ps=0x8000353700` (`0x505cb30000`).
   - Validar todos los modulos con `spirv-val.exe --target-env vulkan1.3` y ejecutar 2 pasadas Release para regenerar `pipelines.vkcache`.

3. Enlace `UAV3D` en Fragment y cadena de iluminacion/tonemap (`0x5063c20000` -> `0x5000860000`):
   - Resolver el enlace de `UAV3D` (`0x50a67ab000`, `0x50a5eab000` en `DRAW #48`, y LUTs 3D `0x5062bf0000`/`0x5062cf0000` en `DRAW #66`) hacia los slots 3D de Fragment sin caer en `STALE_UNBOUND` por filtro `!is_3d`.
   - Corregir el colapso de color pre-dither a `0.0` en `ps=0x80003b0a00` y el blanco plano `(1,1,1)` de `0x5063c20000` hasta obtener escena 3D iluminada visible en `0x5000860000 -> VideoOut` (y lobo visible en `ADJUST BRIGHTNESS`).

4. Reduccion de `disp ind_miss` (`772..2592`) y `WASAPI underruns` en modo `--auto-wizard`:
   - Atacar el productor `0x500085d540` (`cs=0x80003a6300`) y mantener `WASAPI underruns < 10` incluso durante las transiciones 3D pesadas con `--auto-wizard`.

## Criterios de salida de Fase 31

- Escena 3D post-`QUALITY` con pixeles iluminados no triviales en `0x5000860000 -> VideoOut` y texto UI 4K intacto sin `UPLOAD_CAP`.
- `LIFTER_ABI_VERSION=33` validado con `spirv-val.exe --target-env vulkan1.3` y 2 pasadas Release estables en `pipelines.vkcache`.
- `RESIDUAL_HITS=0`, `Validation: ON`, `validation_msgs=0`, `WASAPI drops=0`, `underruns < 10`, `snap_miss=(0,0)`, `cap_drops=(0,0)`, `cap_hits=(0,0)`, `fallbacks=0` y `cargo test --workspace >= 147`.
