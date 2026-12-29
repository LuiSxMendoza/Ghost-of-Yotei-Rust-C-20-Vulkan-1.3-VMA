# SIGUIENTE_PASO: Fase 29 (sobre `pre-v0.29`)

## Base publicada (`pre-v0.29`, cierre de Fase 28)

- Consolidado `BLK-096` en `pre-v0.29`, manteniendo `LIFTER_ABI_VERSION=31` (`abi=0xd6a05775919bd395`, `rust/shader-lifter/` intacto).
- Validacion final en verde: `RESIDUAL_HITS=0`, `git ls-files` limpio, `cargo test --workspace` 141/141 (`0` warnings), Debug Gates 1..4 `EXIT=0` (`Validation: ON`, `validation_msgs=0`), Release build `0` warnings y 2 pasadas Release 160 s (`EXIT=0`, `WASAPI drops=0`, `snap_miss=(0,0)`, `cap_drops=(0,0)`, `validation_msgs=0`).
- Avances medidos en Release 160 s caliente (`p28_close_rel_160s_pass2.log`): `pm4_draws_vk=243130` (+125.8%, `z_only=105580`, `ds_conv=34623`, `ind_vk=13170`, `ind_ssbo=11256`), `pm4_dispatches_vk=562103` (+30.4%), `undrained_drops` compute reducido -59.2% (1639724 -> 668201) y `bcn_native=145` (429 en pasada 1).

## Plan de Fase 29 (Shaders 3D/postproceso `ABI v32`, fidelidad visual y estabilidad audio 3D)

1. Correccion de shaders 3D G-Buffer, postproceso y mosaico en `(0,0)` (`rust/shader-lifter/`, `LIFTER_ABI_VERSION=32` + `spirv-val.exe --target-env vulkan1.3`):
   - Auditar `cs=0x800036ed00` (`grid=480x270x1`, `threads=[8,8,1]`, `uav2=0x5000860000`, `is_indirect=0`): productor confirmado del recuadro cuadriculado en la esquina superior izquierda al muestrear `GPU_SNAP_UAV` / fallback `256x256`.
   - Auditar los productores G-Buffer 3D sobre `cb0_va=0x5052bd0000` / `MRT3=0x5000860000` (`1920x1080`, `pa_vport0=(1920, 1920, -1080, 1080)`, `is_indirect=0`): `(vs=0x803fa57100, ps=0x803e620b00)`, `(vs=0x803f5a2500, ps=0x803f9df900)`, `(vs=0x803fad8400, ps=0x803f7b9400)` y `(vs=0x803fae4800, ps=0x803faedb00)` responsables de los cuadrantes/triangulos azul-magenta-rojo irradiando desde el centro.
   - Auditar el pase de composicion `(vs=0x8000416a00, ps=0x80003b0a00)` sobre `cb0_va=0x5000860000` (`pa_vport0=(1920, 1920, -1080, 1080)`, `bl=0`, `tm=0x7`, `is_indirect=0`) para determinar por que deja `0x5000860000` sin sobreescribir en parte de los frames mientras `ps=0x80003f9b00` presenta a `VideoOut` (`0x5005160000`/`0x5007190000`).

2. Reduccion de overhead por draw 3D y estabilizacion de `WASAPI underruns < 15` en escena 3D completa:
   - Perfilar `ssbo_cache mem_ops=62543` y el volumen de `pm4_draws_vk=243130` (`undrained_drops.draw=709433`) que elevaron `WASAPI underruns` a 36 en la pasada 2 caliente frente a `underruns=1` en pasada 1.
   - Evaluar ampliacion de `kMaxTexUploadsPerFrame` o deduplicacion de `tsharp_uploads` (`44467`) para eliminar cualquier riesgo residual de `UPLOAD_CAP` en frames densos.

3. Higiene HLE menor:
   - Registrar handler limpio para `libSceNpUniversalDataSystem::YE4dbtbz6OE` (2 llamadas en `fallback` observadas en escena 3D avanzada) para devolver `fallbacks=0`.

## Criterios de salida de Fase 29

- Eliminacion verificada del mosaico en `(0,0)` (`cs=0x800036ed00`) y de los triangulos 3D corruptos sobre `MRT3=0x5000860000`, manteniendo intacta la legibilidad UI SDF 4K (`ps=0x80003e2700` -> `ps=0x80003f9b00`).
- Todos los shaders levantados bajo `LIFTER_ABI_VERSION=32` validados con `spirv-val.exe --target-env vulkan1.3`.
- `RESIDUAL_HITS=0`, `Validation: ON`, `validation_msgs=0`, `WASAPI drops=0`, `underruns < 15` en Release 160 s caliente, `snap_miss=(0,0)`, `fallbacks=0` y `cargo test --workspace >= 141`.
