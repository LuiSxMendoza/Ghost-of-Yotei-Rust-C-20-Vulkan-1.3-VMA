# SIGUIENTE_PASO: Fase 27 (sobre `pre-v0.27`)

## Base publicada (`pre-v0.27`, cierre de Fase 26)

- Consolidados `BLK-084`..`BLK-092`, `LIFTER_ABI_VERSION=31` (`abi=0xd6a05775919bd395`), snapshot SRT submit-time en `yotei_runtime_resolve_vs_ssbo_slot`, muestreo nativo directo de `Cb0Surface` y cache GPU HD (`hd_tex_cache_` hasta `2048x2048`).
- Baseline verificado: `RESIDUAL_HITS=0`, `cargo test --workspace` 137/137 (0 fallos, 0 warnings), Debug Gates 1..4 con `Validation: ON` y `validation_msgs=0`, Release build 0 warnings y Release 160 s (`EXIT=0`, `WASAPI drops=0`, `underruns=19`, `snap_miss=(0,0)`, `validation_msgs=0`, `CB0 unique_rgb=33173`, `non_dominant=53.65%`).

## Plan de Fase 27

1. Ajuste fino de detile y UVs del atlas SDF `2048x2048` `R8` `sw_mode=5`:
   - Revisar `PsDetileGeom` (`Standard4KB`, 1 BPP, `0x8000881000`/`0x8000dd7000`) y el muestreo de glifos en `vs=0x80003f9700`/`ps=0x80003e2700` para corregir caracteres desplazados o repetidos conservando la nitidez ya lograda en iconos `BC3` y texto fino.

2. Parpadeo, presentacion de frames a medio hornear y sincronizacion `CB0`/swapchain:
   - Evitar presentar superficies `CB0` a medio componer durante `present`, alineando la seleccion de `CB0` final y la cadencia de presentacion con los limites reales de frame/flip del invitado.

3. Viewport/resolucion `1920x1080` vs `3840x2160` y mallas 3D:
   - Alinear resolucion y viewport entre targets `1920x1080` y `3840x2160`.
   - Avanzar en el pipeline 3D: draws indirectos `0x24`/`0x25` (`ind_ssbo`/`ind_miss`), pases Null-PS Z-only (`0x5002870000`), productores G-buffer (`0x5052bd0000`/`0x5054bb0000`/`0x5056b90000`, `cs=0x80003d5e00`) y texturas/iluminacion `BC6H`.

## Criterios de salida de Fase 27

- Texto UI completamente legible (sin glifos desplazados/repetidos) y presentacion estable sin parpadeo ni frames a medio hornear.
- Progreso verificable en viewport `1920x1080`/`3840x2160` y renderizado de mallas 3D (`0x24`/`0x25`, Null-PS Z-only, `BC6H`).
- Mantener `RESIDUAL_HITS=0`, `Validation: ON`, `validation_msgs=0`, `WASAPI drops=0`, `snap_miss=(0,0)` y `cargo test --workspace >= 137`.
