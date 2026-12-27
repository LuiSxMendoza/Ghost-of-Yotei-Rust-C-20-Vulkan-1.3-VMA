Compactaciones: 0/4 | Ciclo: 121 | Actualizado: 2026-12-27 19:25

# SESION_ACTUAL: Punto de partida Fase 27 (sobre `pre-v0.27`)

## 1. Proceso activo

- Fase 26 (B1 + B2 + B3) cerrada y publicada como `pre-v0.27` en `master`; arbol listo para iniciar Fase 27 en limpio.

## 2. Pendientes

- Fase 27A: revisar detile/UVs del atlas SDF `2048x2048` `R8` `sw_mode=5` (`PsDetileGeom` `Standard4KB`, 1 BPP, `0x8000881000`/`0x8000dd7000`) para eliminar glifos desplazados o repetidos en `vs=0x80003f9700`/`ps=0x80003e2700`.
- Fase 27B: corregir parpadeo y presentacion de frames a medio hornear sincronizando `CB0` y swapchain con limites reales de frame/flip del invitado.
- Fase 27C: alinear viewport/resolucion `1920x1080` vs `3840x2160` y destrabar mallas 3D (draws indirectos `0x24`/`0x25`, Null-PS Z-only `0x5002870000`, G-buffer `0x5052bd0000`/`0x5054bb0000`/`0x5056b90000` / `cs=0x80003d5e00` y `BC6H`).

## 3. Informacion recabada

- Baseline `pre-v0.27`: `LIFTER_ABI_VERSION=31` (`abi=0xd6a05775919bd395`), 137/137 tests Rust (`11+75+16+35`), 4 puertas Debug limpias (`Validation: ON`, `validation_msgs=0`) y Release 160 s (`p26_close_rel_160s.log`, `EXIT=0`) con `flips=5950`, `frames=5654`, `WASAPI drops=0`, `underruns=19`, `snap_miss=(0,0)`, `ind_ssbo=9422`, `ind_miss=6374`, `ssbo_cache=(bufs=246, mem_ops=3808)`, `guest_pipes=115/115+cs=227/227` y `CB0` `va=0x5007190000` en `unique_rgb=33173` (`non_dominant=53.65%`).

## 4. Descartado

- Todas las sondas temporales de Fase 26 fueron retiradas (`RESIDUAL_HITS=0`); no repetir trabajo cerrado de `BLK-084`..`BLK-092`.

## 5. Confirmado

- Iconos UI `BC3` nitidos, texto fino y primeros poligonos 3D con sombreado confirmados en `CB0` manteniendo `WASAPI drops=0`, `snap_miss=(0,0)` y `validation_msgs=0`.

## 6. Cambios aplicados

- Cierre documental completo y corte gobernado `pre-v0.27` en `CHANGELOG.md`, `ESTADO_PROYECTO.md`, `README.md`, `BLOQUEOS_SUPERADOS.md`, `SIGUIENTE_PASO.md`, `SESION_ACTUAL.md` y `docs/phase26_menu_3d_lifter_v25_and_lru_report.md`.
