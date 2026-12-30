Compactaciones: 0/4 | Ciclo: 139 | Actualizado: 2026-12-30 06:42

# SESION_ACTUAL: Punto de partida Fase 31 (sobre `pre-v0.31`)

## 1. Proceso activo

- Corte `pre-v0.31` (Fase 30 cerrada) listo para abrir Fase 31 sobre `LIFTER_ABI_VERSION=32` (`abi=0x55dcca089c7bea75`), rumbo a `LIFTER_ABI_VERSION=33` (iluminacion diferida y tonemap 3D visibles).

## 2. Pendientes

- Ejecutar 1 captura focalizada de dispatches lighting/tonemap filtrando por VA destino `{0x5063c20000, 0x505cb30000, 0x5062be0000, 0x5062bf0000, 0x5062cf0000, 0x50426e0000}` o `cs_va` clave.
- Habilitar Fragment SSBO `binding 7` (`ir.rs:923-970`) con particion disjunta VS/FS (`spirv_emit.rs:653-674`, `vk_lifted_pipeline.cpp:990`) bajo `LIFTER_ABI_VERSION=33` y `spirv-val.exe --target-env vulkan1.3`.
- Resolver enlace `UAV3D` en Fragment (`DRAW #48`/`#66`), blanco plano `(1,1,1)` de `0x5063c20000`, anulamiento pre-dither de `ps=0x80003b0a00`, `disp ind_miss` (`0x500085d540`) y `WASAPI underruns` bajo `--auto-wizard`.

## 3. Informacion recabada

- Baseline `pre-v0.31`: `cargo test --workspace` 147/147 (`11+83+16+37`, 0 warnings), Debug Gates 1..4 `EXIT=0` (`Validation: ON`, `validation_msgs=0`, `undrained_drops=(0,0,0)`).
- Release 160 s limpio (`p30_close_rel_160s.log`): `EXIT=0`, `WASAPI drops=0 underruns=1`, `draw ind_miss=0`, `disp ind_miss=2592`, `ssbo_cache mem_ops=6121` (-95.1%), `undrained_drops.draw=390` (-99.95%), `cap_hits=(0,0)`, `fallbacks=0`.
- Release `--auto-wizard` 240 s (`p30_close_rel_autowiz_240s.log`): 8 pulsos `CROSS` desde `flip=2831` (`gfx_pipes=112`), `guest_pipes=293/293+cs=385/385`, `cap_hits=(0,0)`, `ind_multi=1409`, `draw ind_miss=33`, `disp ind_miss=772`, `WASAPI drops=0`, `underruns=15`, `validation_msgs=0`.
- Dictamen `@arquitecto` (`ses_d392bee92ffe9QyWw8fWsn9W0f`): `ir.rs:923-970` devuelve `None` para `MUBUF` en Fragment; `DRAW #48` pierde `UAV3D` `0x50a67ab000`/`0x50a5eab000`; `DRAW #66` (`ps=0x80003b0a00`) anula a `0.0` pre-dither.

## 4. Descartado

- No intentar iluminacion/tonemap sin subir `LIFTER_ABI_VERSION` a 33 (requiere particion VS/FS de `binding 7`).
- Descartado fallo de lifting en `cs=0x80003c1700`/`0x8000381a00` (escriben `UAV3D` con `unk=0`).

## 5. Confirmado

- `MAX_SHADER_LIFT_BYTES=131072` en `rust/ffi/src/lib.rs` levanta los 7 PS 3D >16 KiB completos (`unk=0`, `exp=0x1f/0x3f`) y puebla `0x5052bd0000` (`max=(228,220,200)`) y `MRT1..4`.
- `BLK-100`..`BLK-103` consolidados en `pre-v0.31`; `RESIDUAL_HITS=0` y `git ls-files` limpio.

## 6. Cambios aplicados

- Publicacion `pre-v0.31`: migrados `CHANGELOG.md`, `ESTADO_PROYECTO.md`, `README.md`, `BLOQUEOS_SUPERADOS.md`, `docs/phase30_auto_wizard_3d_scene_throughput_report.md`, `SIGUIENTE_PASO.md` y `SESION_ACTUAL.md`.
