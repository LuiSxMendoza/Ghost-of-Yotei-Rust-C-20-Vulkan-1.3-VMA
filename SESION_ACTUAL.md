# SESION_ACTUAL — Inicio de Fase 17 (base `pre-v0.17`, rumbo a `v0.1`)

> Memoria viva acotada (**máx. 60 líneas**). `Compactaciones: 0/4 | Ciclo: 31`.

## Punto de partida (`pre-v0.17` publicado)

- **Fase 16 cerrada y publicada en `pre-v0.17`:** escritura GPU UAV en Compute (`LIFTER_ABI_VERSION=5`, `MimgOp::Store`/`storageImage` `RGBA8` + `OpImageWrite` y `MubufOp::Store*`/SSBO RW), cobertura `100%` (`guest_pipes=22/22+cs=95/95` validados con `spirv-val.exe`), GPU Surface Cache unificado de 64 entradas (`uav_writes=12.229`, `chain_hits=3.693`), primera salida no uniforme real en `CB0=0x5056b90000` (`unique_rgb=295`, `non_dominant=99.05%`), `75/75` tests Rust, `validation_msgs=0` y audio ATRAC9/WASAPI intacto (`drops=0`, `peak=0.533`, `at9_sf_ok=4.458`).
- **Diagnóstico de cierre:** `CB0` aún refleja el *blue-noise/dithering* `0x9000020000` por el embudo de una única textura `T#` en `Set 0` binding 1 y el `LocalSize(1,1,1)` fijo en Compute Shaders.

## Foco inmediato de Fase 17 (rumbo a `v0.1`)

1. **Multi-textura `T#`/`S#` real por índice SRT/SGPR:** sustituir el embudo de 1 textura en `Set 0` para separar el *dithering* `0x9000020000` de la escena/UI.
2. **`LocalSize` real desde `compute_num_threads`:** inyectar `threads_x/y/z` reales de PM4 como `WorkgroupSize` en SPIR-V de Compute Shaders invitados.
3. **Auditoría de `CB0` intermedios (`0x5067be0000` / `0x506e8f0000`):** trazar su contenido y encadenado hacia `CB0=0x5056b90000` para pintar el menú/UI real y validar interacción `libScePad`.
