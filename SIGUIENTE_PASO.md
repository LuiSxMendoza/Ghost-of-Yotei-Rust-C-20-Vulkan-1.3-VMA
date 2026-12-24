# SIGUIENTE_PASO — Fase 23 Bloque 2

## Punto de partida exacto

- Fase 23 Bloque 1 completado y validado localmente sobre `pre-v0.23` (`d4b0035`, `master`, sin push ni tag).
- Informe vivo: `docs/phase23_mrt_hdr_formats_and_opseq_report.md`.
- ABI vigente: `LIFTER_ABI_VERSION=22` (`abi=0x7881d0e6f7692661`, `:uav2d-fmt-unk`, `binding 3` con `IMAGE_FORMAT_UNKNOWN` y `shaderStorageImageWriteWithoutFormat = VK_TRUE`).
- Bloqueos cerrados en Bloque 1: `BLK-071` (5 defectos de auditoria `git diff` + staging WC `u8 -> f16`).
- Validacion vigente:
  - `cargo test --workspace`: `106/106` (`8+55+16+27`), `0` warnings.
  - Debug `--run` (`p23_b1_fix_debug_run.log`): `EXIT=0`, `Validation: ON`, `[SelfCheck] cb_format=OK`, `SMOKE TEST OK`.
  - Debug `--boot-window-smoke --auto-close --timeout-ms=45000 --target-flips 20` caliente (`p23_b1_fix_debug_win_smoke.log`): `EXIT=0`, `frames=734`, `cb0_surfaces=108`, `guest_pipes=25/25+cs=87/87`, `undrained_drops=(0,0,0)`, `snap_miss=(0,0)`, `cap_drops=(0,0)`, `validation_msgs=0`.
  - Release (`p23_b1_fix_release_build.log`): `EXIT=0`, `0` warnings.
  - Release 45 s (`p23_b1_fix_release_win45s.log`): `EXIT=0`, `frames=4639`, `cb0_blits=2342`, `cb0_surfaces=117`, `guest_pipes=25/25+cs=95/95`, `WASAPI drops=0`, `underruns=212`, `undrained_drops=(0,0,0)`, `snap_miss=(0,0)`, `cap_drops=(0,0)`, `validation_msgs=0`.
  - Captura CB0 HDR (`fmt=RGBA16_SFLOAT`): `nonzero_pixels=2027177/2073600`, `linear_nonzero=2073600`, `unique_rgb=3`, `dom_rgb=(2,2,2)`, `non_dominant=96851 [4.67067%]`, `min_lin=-0.000691891`, `max_lin=0.000531197`. Los `46423` pixeles en sRGB `0` son valores lineales negativos clampeados.

## Plan exacto para Fase 23 — Bloque 2

1. Intercalado `draw <-> dispatch` por `op_seq`:
   - Preservar el orden real de emision PM4 entre draws y dispatches al reproducir el lote en Vulkan (evitar ejecutar todos los dispatches antes o despues de los draws cuando comparten superficies `CB0/MRT` o `UAV2D`).
   - Delegar el diseno inicial a `@arquitecto` (`ask_antigravity.ps1`) antes de editar.
2. Diagnostico de `DB_Z_INFO=0x0` (`DIAGNOSTICO PARCIAL`):
   - Rastrear aguas arriba por que `db_z_info` llega en `0` en los draws observados (si el titulo usa depth buffer, si se emite por otro registro RDNA2 o en otra fase del frame).
3. `CB_BLEND1..7_CONTROL` por MRT:
   - Capturar y aplicar configuracion de blend independiente para los targets `MRT1..7` en vez de replicar `CB_BLEND0_CONTROL`.
4. Higiene secundaria (si aplica en el mismo cierre):
   - Eviccion LRU en `cb0_surface_cache_` (`256u`).
   - Alineacion de reset de slots en `render_frame()`.
   - Revisar `ind_miss` aguas arriba en `0x20028ac6*`, `0x200292af*`, `0x200962af*`.

## Criterios de salida del cierre completo de Fase 23

- Las 4 puertas Debug secuenciales (`--run`, `--boot-probe`, `--boot-probe --lle-libc --threads`, `--boot-window-smoke`) con `VK_LOADER_LAYERS_DISABLE=~implicit~`, `Validation: ON`, `validation_msgs=0` y `undrained_drops=(0,0,0)`.
- Corrida Release extendida de 120 s sin traza con `--auto-close --timeout-ms=120000`: `WASAPI drops=0`, `snap_miss=(0,0)`, `undrained_drops=(0,0,0)`, `cap_drops=(0,0)`, `validation_msgs=0`, sin regresion de throughput frente a `pre-v0.23` (`frames=13561`).
- `cargo test --workspace` sin fallos ni warnings, `RESIDUAL_HITS=0` para `[SONDA` y `git ls-files` limpio.
- Documentacion final sincronizada (`ESTADO_PROYECTO.md`, `BLOQUEOS_SUPERADOS.md`, `docs/phase23_mrt_hdr_formats_and_opseq_report.md`, `SESION_ACTUAL.md`, `SIGUIENTE_PASO.md`, `Reporte fin de Fase.MD`) antes de solicitar autorizacion para corte/push (`pre-v0.24`).
