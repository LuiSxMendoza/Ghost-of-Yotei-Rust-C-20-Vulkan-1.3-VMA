Compactaciones: 0/4 | Ciclo: 99 | Actualizado: 2026-12-24 15:54

# SESION_ACTUAL — Arranque limpio de Fase 24 (post pre-v0.24)

## 1. Proceso activo

- Fase 23 cerrada y publicada en `pre-v0.24` (Bloque 1 en `518922f` y Bloque 2 + docs de cierre en el commit de release).
- Listo para iniciar Fase 24 sobre un arbol limpio siguiendo `SIGUIENTE_PASO.md`.

## 2. Pendientes

- Abrir `docs/phase24_<tema>_report.md` y capturar traza con readback por evento `op_seq` alrededor del frame `2353` para aislar el pase que satura `CB0` a `~0.998`.
- Localizar registro Oberon de dimensiones de depth (`db_width`/`db_height`) y disenar depth attachment cuando `zvalid=1`.
- Implementar drenado atomico FFI `yotei_runtime_pm4_drain_batch` (cierre de ventana teorica entre 3 locks PM4).
- Higiene secundaria: eviccion LRU en `cb0_surface_cache_` (`256u`) e investigacion `ind_miss` (`1852` en 120 s).

## 3. Informacion recabada

- ABI vigente: `LIFTER_ABI_VERSION=22` (`abi=0x7881d0e6f7692661`, `:uav2d-fmt-unk`).
- Baseline `pre-v0.24`: `cargo test --workspace` `109/109` (`8+58+16+27`, `0` warnings); 4 puertas Debug secuenciales exit `0` (`Validation: ON`, `validation_msgs=0`, Gate 4 `frames=720`, `guest_pipes=23/23+cs=87/87`, `at9_sf_ok=246`, `at9_sf_fail=0`).
- Release 120 s sin traza (`p23_b2_final_rel_notrace_120.log`): `frames=11478`, `cb0_blits=8973`, `cb0_surfaces=117/256`, `pm4_draws_vk=9952`, `pm4_dispatches_vk=67840 [ind_vk=8560, ind_miss=1852]`, `gds_vk=(fill=2238, copy=8097)`, `guest_pipes=23/23+cs=95/95 hits=81841`, `flips=463`, `WASAPI drops=0`, `underruns=1138`, `peak=0.533`, `snap_miss=(0,0)`, `undrained_drops=(0,0,0)`, `cap_drops=(0,0)`, `fallbacks=0`, `writes_rejected=0`, `validation_msgs=0`, `dbOlWdppb4o=12268`.
- Captura CB0 HDR (`RGBA16_SFLOAT`): blanco uniforme `unique_rgb=1`, `dom_rgb=(255,255,255)`, `min_lin=0.997559`, `max_lin=0.999023`; cortes de geometria dinamica observados en vivo tras los logos.
- `p23_b2_meta`: frames `2353` y `2365` con `129` eventos (`24` draws + `105` disps), `mono_op_seq=True`, `26` transiciones, `DB_Z_INFO=0xa0000183`/`0x80000183` (`zvalid=1`), `db_width=0`/`db_height=0`.

## 4. Descartado

- `dbOlWdppb4o` escribiendo `SPI_PS_INPUT_CNTL_0..31=0` o `BLEND_BYPASS` como causas del frame blanco `~0.998`.
- Agregar `REG_DB_DEPTH_SIZE_OBERON = 0xA007` sin evidencia en `AGC_V11_BANK0_REGS` (`0xA00F` ausente).
- Re-abrir `BLK-071` (WC staging T#), `BLK-072` (`dbOlWdppb4o`) o `BLK-073` (fixes de contra-auditoria Bloque 2) salvo regresion nueva.

## 5. Confirmado

- Fase 23 cerrada con `BLK-071`, `BLK-072` y `BLK-073` registrados en `BLOQUEOS_SUPERADOS.md`.
- `RESIDUAL_HITS=0` para `[SONDA` en `cpp/` y `rust/`.
- `pipelines.vkcache`: `4094853 B` tras Release 120 s.

## 6. Cambios aplicados

- Cierre documental de Fase 23 y corte `pre-v0.24`: actualizados `CHANGELOG.md`, `ESTADO_PROYECTO.md`, `README.md`, `docs/phase23_mrt_hdr_formats_and_opseq_report.md`, `BLOQUEOS_SUPERADOS.md`, `SIGUIENTE_PASO.md`, `SESION_ACTUAL.md` y `Reporte fin de Fase.MD` (ignorado por git).
- Codigo de Fase 23 ya validado sin cambios adicionales en el cierre documental.
