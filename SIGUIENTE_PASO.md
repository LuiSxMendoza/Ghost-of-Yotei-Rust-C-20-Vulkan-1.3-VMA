# SIGUIENTE_PASO — Arranque limpio de Fase 24

## Punto de partida exacto

- Ultima version cortada: `pre-v0.24` (cierre completo de Fase 23; Bloque 1 en `518922f` y Bloque 2 + docs de cierre en el commit de release `pre-v0.24`).
- Informe de fase anterior: `docs/phase23_mrt_hdr_formats_and_opseq_report.md`.
- ABI vigente: `LIFTER_ABI_VERSION=22` (`abi=0x7881d0e6f7692661`, `:uav2d-fmt-unk`).
- Bloqueos cerrados en Fase 23: `BLK-071` (HDR `FP16` / formatos MRT / staging WC), `BLK-072` (`dbOlWdppb4o` / `DB_Z_INFO zvalid=1`) y `BLK-073` (intercalado `op_seq`, `CB_BLEND0..7_CONTROL` y contra-auditoria Bloque 2).
- Baseline validado (`pre-v0.24`):
  - `cargo test --workspace`: `109/109` (`8+58+16+27`), `0` warnings.
  - 4 puertas Debug secuenciales (`VK_LOADER_LAYERS_DISABLE=~implicit~`): `EXIT=0`, `Validation: ON`, `[SelfCheck] cb_format=OK`, `validation_msgs=0`, Gate 4 `frames=720`, `guest_pipes=23/23+cs=87/87`, `snap_miss=(0,0)`, `undrained_drops=(0,0,0)`, `cap_drops=(0,0)`, `at9_sf_ok=246`, `at9_sf_fail=0`.
  - Release build: `EXIT=0`, `0` warnings.
  - Release 120 s sin traza (`p23_b2_final_rel_notrace_120.log`): `EXIT=0`, `frames=11478`, `guest_blits=2290`, `cb0_blits=8973`, `cb0_surfaces=117/256`, `pm4_draws_vk=9952`, `pm4_dispatches_vk=67840 [ind_vk=8560, ind_miss=1852]`, `gds_vk=(fill=2238, copy=8097)`, `guest_pipes=23/23+cs=95/95 hits=81841`, `flips=463`, `frames_decoded=582`, `WASAPI drops=0`, `underruns=1138`, `peak=0.533`, `at9_sf_ok=3969`, `at9_sf_fail=769`, `snap_miss=(0,0)`, `undrained_drops=(0,0,0)`, `cap_drops=(0,0)`, `fallbacks=0`, `writes_rejected=0`, `validation_msgs=0`, `dbOlWdppb4o=12268`.
  - Captura CB0 HDR final (`RGBA16_SFLOAT`): blanco uniforme `unique_rgb=1`, `dom_rgb=(255,255,255)`, `min_lin=0.997559`, `max_lin=0.999023` (con cortes de geometria dinamica observados en vivo tras los logos).
- Higiene: `RESIDUAL_HITS=0` para `[SONDA` en `cpp/` y `rust/`.

## Plan de Fase 24 (en orden de prioridad)

1. Abrir `docs/phase24_<tema>_report.md` y aislar el pase que satura `CB0` a `~0.998`:
   - Ejecutar una captura corta con readback por evento `op_seq` alrededor del frame `2353` (`YOTEI_TRACE_MAX_DRAWS=24`, `YOTEI_TRACE_MAX_DISPS=20`, `YOTEI_TRACE_MAX_FRAMES=1`).
   - Identificar exactamente que draw o dispatch lleva `0x5000860000`, `0x5005160000` u otra superficie intermedia a `~1.0` y tapa la geometria dinamica observada tras los logos.
2. Mapeo del registro Oberon real de dimensiones de depth (`db_width`/`db_height`):
   - Localizar en los registros Oberon V11 que campo entrega el tamano real del depth buffer (`0xA00F` no existe en `AGC_V11_BANK0_REGS`).
   - Evaluar y disenar el soporte de depth attachment Vulkan real cuando `zvalid=1`.
3. Drenado atomico unico FFI PM4 (`yotei_runtime_pm4_drain_batch`):
   - Reemplazar los 3 locks consecutivos (`drain_dispatches`, `drain_gds_ops`, `drain_draws`) por una unica llamada bajo `dispatcher.lock()` para cerrar la ventana teorica de torn snapshot.
4. Higiene secundaria:
   - Implementar eviccion LRU en `cb0_surface_cache_` (`256u`).
   - Investigar aguas arriba el origen de `ind_miss` (`1852` en Release 120 s).

## Criterios de salida de Fase 24

- Causa raiz confirmada (y fix validado) del pase que lleva `CB0` a `~0.998` y tapa la geometria tras los logos.
- Dimensiones reales `db_width`/`db_height` Oberon mapeadas (y contrato de depth definido o implementado).
- Drenado atomico FFI PM4 validado sin regresiones (`snap_miss=(0,0)`, `undrained_drops=(0,0,0)`, `cap_drops=(0,0)`).
- `cargo test --workspace` (`>=109`, `0` warnings), 4 puertas Debug secuenciales (`VK_LOADER_LAYERS_DISABLE=~implicit~`, `Validation: ON`, `validation_msgs=0`), Release 120 s sin traza (`WASAPI drops=0`), `RESIDUAL_HITS=0` y `git ls-files` limpio.
