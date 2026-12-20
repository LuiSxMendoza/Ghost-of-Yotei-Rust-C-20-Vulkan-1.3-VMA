# SESION_ACTUAL — Inicio de Fase 16 (`pre-v0.15` + commit local Fase 15)

> Memoria viva acotada (**máx. 60 líneas**). `Compactaciones: 0/4 | Ciclo: 29`.

## Punto de partida (cierre limpio de Fase 15)

- **Estado del árbol:** Fase 15 completada y commiteada en local (`master`, sin push ni tag). `73/73` tests Rust aprobados con `spirv-val.exe --target-env vulkan1.3`, 4 puertas Debug con `validation_msgs=0` y Release 120 s limpio (`EXIT_CODE=0`).
- **Hitos consolidados en Fase 15:**
  - `Set 0` de 3 bindings (`V#` 64 KiB + `T#`/`S#` + `SMEM`/SRT 4 KiB), `LIFTER_ABI_VERSION=4`, `MimgOp::SampleExt`, `IrOp::LoadSmemU32`, `VertexIndex` preservado en multi-`MUBUF`, interfaz `Location 0..=3` + single-RT `Color(0)`.
  - Colas cronológicas PM4 de 256 eventos (`blend_enable`, `cull_mode`, `cb0_cleared_before`), acumulación `LOAD_OP_LOAD`, retiro diferido `RetiredCb0Surface`, `48` slots/frame, prioridad `T# >= 16x16` y encadenamiento GPU-to-GPU `cb0_surface_cache_ -> rdna2_tex_image_`.
  - Release 120 s: `13.649` frames, `pm4_draws_vk=12.364`, `pm4_dispatches_vk=70.436`, `guest_pipes=22/95`, `pm4_desc_binds=82.800`, `AudioOut2 nonzero=3.067`, `peak=0.533`, `at9_sf_ok=4.085`, `WASAPI drops=0`.
- **Foco inmediato de Fase 16:**
  - Implementar escritura GPU (`storageImage` / `MimgOp::Store` y `MubufOp::Store*`) en Compute Shaders y enlazar las superficies intermedias (`0x5000860000`, `0x5002870000`, `0x50a70ab000`, draws con `cb0=0x0`) en el GPU Surface Cache para producir geometría/UI no uniforme visible en `CB0`.
