# SIGUIENTE_PASO: Fase 30 (sobre `pre-v0.30`)

## Base publicada (`pre-v0.30`, cierre de Fase 29)

- Consolidados `BLK-097`..`BLK-099` en `pre-v0.30` con `LIFTER_ABI_VERSION=32` (`abi=0x55dcca089c7bea75`, emision SPIR-V bit-determinista con `BTreeMap` y validacion `spirv-val.exe --target-env vulkan1.3`).
- Validacion final limpia en verde: `RESIDUAL_HITS=0`, `git ls-files` limpio (0 protegidos), `cargo test --workspace` 146/146 (`11+82+16+37`, 0 fallos, 0 warnings), Debug Gates 1..4 `EXIT=0` (`Validation: ON`, `validation_msgs=0`, `undrained_drops=(0,0,0)`), Release build 0 warnings, 2 pasadas Release 160 s (`EXIT=0`, `WASAPI drops=0`, `underruns=1` y `5`, `fallbacks=0`, `snap_miss=(0,0)`, `cap_drops=(0,0)`, `validation_msgs=0`) y validacion extendida 240 s (`EXIT=0`, `WASAPI drops=0`, `underruns=4`).
- Avances A/B medidos en Release 160 s caliente (`p29_close_rel_160s_pass2.log` vs `p28_close_rel_160s_pass2.log`): `WASAPI underruns` -86.1% (`36 -> 5`, `4` en 240 s), `tsharp_uploads` -71.1% (`44467 -> 12839`), `undrained_drops` compute -65.6% (`668201 -> 229527`) y GDS `45604 -> 0`, `draw ind_vk` +39.9% (`13170 -> 18420`), `pm4_draws_vk` +10.7% (`243130 -> 269185`), `pipelines.vkcache` estable en `38.11 MiB` (vs `130.78 MiB` crecientes), eliminacion del "No responde" (`max_poll_gap_ms` `3552 ms -> 223 ms`) y eliminacion del mosaico `(0,0)` y la saturacion fucsia HDR en `CB0`.

## Plan de Fase 30 (Fidelidad visual 3D, eliminacion de `ind_miss` y throughput CPU/GPU)

1. Eliminacion de `draw ind_miss` (`3700`) y `disp ind_miss` (`3829`) en escena 3D caliente:
   - Trazar los productores de buffers de argumentos indirectos que aun caen en `ind_miss` (resolucion en `ssbo_buffer_cache_` y/o copias DMA/GDS) para completar el culling GPU y eliminar el destello residual de geometria transitoria al arrancar la escena.

2. Reduccion de `undrained_drops` de draws (`789684`) y coste por lote (`build_batch_ms` / `ssbo_cache mem_ops=125575`):
   - Perfilar `build_batch_ms` y las operaciones `mem_ops` sobre `ssbo_buffer_cache_` para reducir la latencia de drenaje PM4 y aumentar la cadencia de frames 3D manteniendo `WASAPI underruns < 10` y `drops=0`.

3. Auditoria visual 3D sobre capturas y escena en vivo:
   - Inspeccionar materiales G-Buffer, iluminacion/sombras y postproceso en `0x5000860000` -> `VideoOut` tras reducir `ind_miss`, identificando cualquier opcode RDNA2 o descriptor faltante para el siguiente ciclo de `shader-lifter`.

## Criterios de salida de Fase 30

- Reduccion verificada de `draw ind_miss` y `disp ind_miss` en Release 160 s caliente sin regresar `pm4_draws_vk`, `z_only`, `bcn_native` ni legibilidad UI SDF 4K.
- Reduccion de `undrained_drops.draw` y mejora neta en `frames`/`swaps` en escena 3D caliente.
- `RESIDUAL_HITS=0`, `Validation: ON`, `validation_msgs=0`, `WASAPI drops=0`, `underruns < 15` (meta `< 10`), `snap_miss=(0,0)`, `cap_drops=(0,0)`, `fallbacks=0` y `cargo test --workspace >= 146`.
