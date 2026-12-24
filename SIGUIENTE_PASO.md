# SIGUIENTE_PASO — Fase 23 (arranque limpio desde `pre-v0.23`)

## Punto de partida exacto

- Fase 22 completada y publicada como corte anotado `pre-v0.23` en `master` (`BLK-066`..`BLK-070`, informe completo en `docs/phase22_frame_trace_producers_and_cb0_uav_report.md`).
- Estado validado en `LIFTER_ABI_VERSION=21` (`abi=0x42520ef70fb02461`):
  - `cargo test --workspace`: `104/104` (`8+54+16+26`), 0 warnings.
  - Debug 1–4 (`VK_LOADER_LAYERS_DISABLE=~implicit~`): `SMOKE TEST OK`, `--boot-probe` OK, `--boot-probe --lle-libc --threads` OK, `--boot-window-smoke --target-flips 20` OK (`frames=718`, `guest_pipes=24/24+cs=87/87`, `validation_msgs=0`).
  - Release 120 s sin traza (`p22_b2_rel_notrace_120.log`): `frames=13561`, `cb0_surfaces=117/256`, `guest_pipes=26/26+cs=95/95`, `WASAPI drops=0`, `underruns=839`, `peak=0.533`, `snap_miss=(0,0)`, `undrained_drops=(0,0,0)`, `cap_drops=(0,0)`, `fallbacks=0`, `writes_rejected=0`, `validation_msgs=0`.
  - Traza `p22_b2_meta2`: `1563` JSON (`0` inválidas), `UAV2D_BLOCKED_CB0=0`, `CB0_INH=0`, 5 `MRT1..3` materializados con `flags=1`.
- Sin sondas en el árbol (`RESIDUAL_HITS=0` para `[SONDA` / `SONDA2A`). `Reporte fin de Fase.MD` ignorado en `.gitignore:25`.

## Plan de Fase 23

Al abrir Fase 23, crear `docs/phase23_<tema>_report.md` siguiendo la convención de fases previas.

1. Formatos reales / HDR (`FP16`) por MRT: preservar valores lineales `< 0.5/255` sin perder detalle por cuantización de 8 bits `UNORM` (captura CB0 actual `(0,0,0)` frente a `{0,1,2}` sRGB de Bloque 1) ni reintroducir doble codificación sRGB.
2. Intercalado draw↔dispatch por `op_seq`: con `UAV2D_BLOCKED_CB0=0` y `CB0_INH=0`, diseñar y validar el orden temporal exacto entre draws MRT y dispatches UAV dentro del mismo frame.
3. `CB_BLEND1..7_CONTROL` por MRT: respetar configuración de blending independiente por target en lugar de reutilizar solo `CB_BLEND0_CONTROL`.
4. Cierre de `DB_Z_INFO=0x0` (`DIAGNÓSTICO PARCIAL`): rastrear aguas arriba si existe escritura a `0xA000..0xA080` fuera de PM4 o por paquetes aún no interceptados.
5. Higiene secundaria: evicción LRU en `cb0_surface_cache_` (`256u`), alineación de reset de slots en `render_frame()`, y revisión de `ind_miss` aguas arriba en `0x20028ac6*`, `0x200292af*`, `0x200962af*`.

## No tocar sin evidencia nueva

- `BLK-063`, `BLK-064`, `BLK-066..070`, `ps_8000417b00`, `ps_80003f9b00`, `ps_80003b0a00`, `ps_8000417e00` (`aw=0` fiel al hardware).
- Split-lock APR, decisión `LibAtrac9 h=2`, rutas 3D `b5/b6`, `REG_CB_COLOR0_BASE_EXT`, `trace_producers.txt` y cadena GDS GPU-only.

## Criterios de salida de Fase 23

- Delegar diseño/causa raíz de bajo nivel a `@arquitecto` (`ask_antigravity.ps1`) antes de editar GPU/PM4/Vulkan.
- `cargo test --workspace` en verde (`>=104` tests, 0 warnings), 4 puertas Debug secuenciales con `VK_LOADER_LAYERS_DISABLE=~implicit~` (`validation_msgs=0`), Release 120 s con `--auto-close` (`WASAPI drops=0`, `snap_miss=(0,0)`, `undrained_drops=(0,0,0)`), `RESIDUAL_HITS=0` para `[SONDA` y `git ls-files` limpio.
- Actualizar `docs/phase23_<tema>_report.md`, `BLOQUEOS_SUPERADOS.md`, `ESTADO_PROYECTO.md`, `SIGUIENTE_PASO.md`, `SESION_ACTUAL.md` y `Reporte fin de Fase.MD`.
