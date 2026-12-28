# SIGUIENTE_PASO: Fase 28 (sobre `pre-v0.28`)

## Base publicada (`pre-v0.28`, cierre de Fase 27)

- Consolidados `BLK-093`..`BLK-095` en `pre-v0.28`, manteniendo `LIFTER_ABI_VERSION=31` (`abi=0xd6a05775919bd395`).
- Validacion final en verde: `RESIDUAL_HITS=0`, `git ls-files` limpio (145 archivos), `cargo test --workspace` 139/139 (0 fallos, 0 warnings), Debug Gates 1..4 con `Validation: ON` y `validation_msgs=0`, Release build 0 warnings y Release 160 s en caliente (`EXIT=0`, `WASAPI drops=0`, `underruns=9`, `flips=8267`, `snap_miss=(0,0)`, `validation_msgs=0`, `CB0` `3840x2160` con texto UI SDF 100% legible e icono X con transparencia limpia).

## Plan de Fase 28 (Pipeline 3D pesado, G-Buffer y compute backlog)

1. Draws indirectos `0x24`/`0x25` y reduccion de `ind_miss` / `undrained_drops` compute:
   - Implementar ejecucion real de `DRAW_INDEX_INDIRECT` / `DRAW_INDIRECT` (`0x24`/`0x25`) enlazando los buffers indirectos producidos por `CS -> V# SSBO` (`ind_ssbo=5180`, `ind_miss=5420`).
   - Reducir `undrained_drops` de compute en corridas largas calientes (`1639724` en 160 s) optimizando el presupuesto de despacho y las colas PM4 sin degradar `WASAPI underruns`.

2. Pases Null-PS Z-only (`ps_pgm == 0`) y productores G-Buffer:
   - Habilitar y validar pases de profundidad `ps_pgm == 0` sobre `0x5002870000` respetando reversed-Z (`db_depth_clear=0.0f`) y el escalado proporcional de viewport/scissor.
   - Trazar y materializar los productores G-Buffer (`0x5052bd0000`, `0x5054bb0000`, `0x5056b90000`) y el consumidor compute `cs=0x80003d5e00`.

3. Iluminacion HDR y texturas `BC6H` / `BC7`:
   - Verificar muestreo y composicion de luces/entornos HDR `BC6H` (`0xB3`/`0xB4`) en la escena 3D del menu vivo.
   - Auditar el offset `mip0_byte_offset` en atlas `BC7` (`atlas_91e72c0000`, `fmt=181`) para confirmar si existen variaciones de layout o swizzle respecto a `BC1`/`BC3`/`BC4`/`R8`.

## Criterios de salida de Fase 28

- Progreso verificable en renderizado 3D del menu vivo (`0x24`/`0x25`, Null-PS Z-only, G-Buffer/`cs=0x80003d5e00`, `BC6H`) sin romper la legibilidad UI SDF ni la sincronizacion Ruta 1B de Fase 27.
- Reduccion medible de `ind_miss` y `undrained_drops` compute en Release 160 s caliente.
- Mantener `RESIDUAL_HITS=0`, `Validation: ON`, `validation_msgs=0`, `WASAPI drops=0`, `underruns < 15`, `snap_miss=(0,0)` y `cargo test --workspace >= 139`.
