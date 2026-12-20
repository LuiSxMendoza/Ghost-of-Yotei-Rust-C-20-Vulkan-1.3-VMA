# SESION_ACTUAL — Inicio de Fase 16 (`pre-v0.16`, rumbo a `v0.1`)

> Memoria viva acotada (**máx. 60 líneas**). `Compactaciones: 0/4 | Ciclo: 29`.

## Punto de partida limpio (`pre-v0.16`)

- **Base publicada:** `pre-v0.16` en `master` (Fase 15 cerrada con `73/73` tests Rust incl. `spirv-val.exe`, 4 puertas Debug con `validation_msgs=0` y Release 120 s con `EXIT_CODE=0`, `fallbacks=0`, `writes_rejected=0`).
- **Hitos activos de Fase 15:**
  - `LIFTER_ABI_VERSION=4`, `Set 0` de 3 bindings (`V#` SSBO `64 KiB` + `T#`/`S#` + `SMEM`/SRT SSBO `4 KiB`), `MimgOp::SampleExt(33..=63)`, `IrOp::LoadSmemU32`, `VertexIndex` preservado en multi-`MUBUF`, interfaz `Output Location 0..=3` + single-RT `Color(0)` (`117` errores SPIR-V eliminados).
  - `guest_pipes=22/95` (`hits=82.683`), colas cronológicas PM4 de `256` draws/dispatches (`12.364` draws + `70.436` dispatches en 120 s Release), acumulación `LOAD_OP_LOAD` + `RetiredCb0Surface` (sin `DEVICE_LOST` ni parpadeo) y encadenamiento `cb0_surface_cache_ -> rdna2_tex_image_`.
  - Audio ATRAC9/WASAPI sin regresiones: `AudioOut2 nonzero=3.067`, `peak=0.533`, `at9_sf_ok=4.085`, `WASAPI drops=0`.

## Foco inmediato de Fase 16 (rumbo a `v0.1`)

1. Implementar escritura GPU en `rust/shader-lifter/` y `VkSwapchain`: `OpTypeImage` (`StorageImage`) + `OpImageWrite` para `MimgOp::Store` y SSBO RW para `MubufOp::Store*` en Compute Shaders.
2. Registrar y encadenar las superficies intermedias (`0x5000860000`, `0x5002870000`, `0x50a70ab000` y draws previos con `cb0=0x0`) en el GPU Surface Cache para alimentar `PS=0x80003f9b00` y renderizar el menú visible no uniforme en `CB0`.
3. Mantener `WASAPI drops=0`, `validation_msgs=0`, `fallbacks=0`, `writes_rejected=0` y revisar los superframes restantes de `inst=2` (`ch_cfg=7`) en `LibAtrac9`.
