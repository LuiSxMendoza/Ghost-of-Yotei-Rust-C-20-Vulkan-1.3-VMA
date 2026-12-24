Compactaciones: 0/4 | Ciclo: 97 | Actualizado: 2026-12-24 12:45

# SESION_ACTUAL — Fase 23 (arranque limpio desde `pre-v0.23`)

## 1. Proceso activo

- Fase 22 cerrada y publicada en `pre-v0.23` (`master`, base previa `ad58dee` sobre `pre-v0.22 940f5e5`).
- Punto de arranque limpio para Fase 23 (formatos reales / HDR `FP16` por MRT, intercalado `op_seq` y cierre de `DB_Z_INFO=0x0`).

## 2. Pendientes

- Abrir Fase 23 creando `docs/phase23_<tema>_report.md` y delegando el diseño inicial a `@arquitecto` (`ask_antigravity.ps1`).
- Prioridades: formatos reales / HDR (`FP16`) por MRT, intercalado draw↔dispatch por `op_seq`, `CB_BLEND1..7_CONTROL` por MRT y cierre de `DB_Z_INFO=0x0`.
- Secundarios: evicción LRU en `cb0_surface_cache_` (`256u`), alineación de reset de slots en `render_frame()` y `ind_miss` aguas arriba en `0x20028ac6*`, `0x200292af*`, `0x200962af*`.

## 3. Información recabada

- ABI vigente: `LIFTER_ABI_VERSION=21` (`abi=0x42520ef70fb02461`).
- Release 120 s sin traza (`p22_b2_rel_notrace_120.log`): `frames=13561`, `cb0_surfaces=117/256`, `pm4_draws_vk=11961`, `pm4_dispatches_vk=82441 [ind_vk=10300, ind_miss=2212]`, `guest_pipes=26/26+cs=95/95 hits=99258`, `uav_writes=69759`, `chain_hits=132879`, `gds_vk=(fill=2558, copy=9747)`, `WASAPI drops=0`, `underruns=839`, `peak=0.533`, `at9_sf_ok=4542`, `at9_sf_fail=769`.
- Traza `p22_b2_meta2`: `1563` JSON válidas (`0` inválidas), `UAV2D_BLOCKED_CB0=0`, `CB0_INH=0`, 5 `MRT1..3` con `flags=1`, `0x505c8b0000` `writes=30 flags=1`.
- Captura CB0 `UNORM` lineal: `(0,0,0)` por cuantización de `{0,1,2}` sRGB (`<= 0.000607` lineal `< 0.5/255`).

## 4. Descartado

- No reabrir: `BLK-063`, `BLK-064`, `BLK-066..070`, `ps_8000417b00`, `ps_80003f9b00`, `ps_80003b0a00`, `ps_8000417e00` (`aw=0`), rutas 3D `b5/b6`, `REG_CB_COLOR0_BASE_EXT`, `trace_producers.txt`.
- Mantener sin cambio: split-lock APR, `LibAtrac9 h=2` y cadena GDS GPU-only.

## 5. Confirmado

- `cargo test --workspace`: `104/104` (`8+54+16+26`), 0 warnings.
- 4 puertas Debug secuenciales (`VK_LOADER_LAYERS_DISABLE=~implicit~`): exit `0`, `validation_msgs=0`.
- `snap_miss=(0,0)`, `undrained_drops=(0,0,0)`, `cap_drops=(0,0)`, `fallbacks=0`, `writes_rejected=0`, `RESIDUAL_HITS=0` para `[SONDA` / `SONDA2A`.
- `DB_Z_INFO=0x0` permanece en `DIAGNÓSTICO PARCIAL` (`0xA000..0xA080` llegan a cero en `draw=312` y `draw=318`, sin pérdida PM4→GPU).

## 6. Cambios aplicados

- Cierre de Fase 22 y corte `pre-v0.23`: actualizados `CHANGELOG.md`, `ESTADO_PROYECTO.md`, `README.md`, `BLOQUEOS_SUPERADOS.md` (`BLK-066..BLK-070`), `docs/phase22_frame_trace_producers_and_cb0_uav_report.md`, `SIGUIENTE_PASO.md`, `SESION_ACTUAL.md` y `Reporte fin de Fase.MD` (ignorado).
- Sin cambios de código fuente ni compilaciones adicionales en el paso de release; `git ls-files` auditado con `BAD_FILES=0`.
