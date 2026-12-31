Compactaciones: 0/4 | Ciclo: 144 | Actualizado: 2026-12-31 12:38

# SESION_ACTUAL: Corte `pre-v0.33` (Fase 32 cerrada) -> punto de partida Fase 33

## 1. Proceso activo

- Fase 32 cerrada y cortada como `pre-v0.33` sobre `master` en `LIFTER_ABI_VERSION=33` (`abi=0xd1b943c27b0b4bb2`), lista para iniciar Fase 33 segun `SIGUIENTE_PASO.md`.

## 2. Pendientes

- Ejecutar Fase 33: traza `z_only` de `0x5002870000` (`dm[0]`/`dm[87]`/`dm[216]`), preservar `pending_db_clear_flags` ante `undrained_drops` (`rust/hle/src/pm4.rs:6229,6260-6267`), auditar VS Z-prepass/G-Buffer (`VS_PROBE` + `PA_CL_VPORT_ZSCALE`/`ZOFFSET`/`PA_CL_CLIP_CNTL`, evaluar `LIFTER_ABI_VERSION=34`), limpiar aliasing `0x5063c20000` (`primary_va` vs `dc.cb0_addr`) y auditar `DISP #20..#28` / `cs=0x8000417600`.

## 3. Informacion recabada

- Baseline `pre-v0.33`: `cargo test --workspace` `151/151` (`11+85+16+39`, 0 warnings), Debug Gates 1..4 `EXIT=0` (`Validation: ON`, `validation_msgs=0`, `fallbacks=0`, `undrained_drops=(0,0,0)`, `snap_miss=(0,0)`), Release build 0 warnings, `G:\Ghost of Yotei\pipelines.vkcache` bit-estable en `70998783 B` (`abi=0xd1b943c27b0b4bb2`).
- Release 160 s (`p32_close_rel_160s.log`): `EXIT=0`, `WASAPI drops=0`, `underruns=1`, `disp ind_miss=1593(buf=0)`, UI 4K nitida. Release `--auto-wizard` 240/280 s (`p32_close2_wizard_240s.log`, `p32_close2_wizard_280s.log`): `EXIT=0`, `0` timeouts, `CROSS #9`, `guest_pipes=315+399`, `WASAPI drops=0`, `underruns=5..6`, `ind_miss buf=0`, `ssbo_cache mem_ops=56222..70878`.
- 5 auditorias `@arquitecto` de Fase 32: `ses_d36743099ffe4NiktWzegABeei`, `ses_d3607917cffefsb65wHp2Pl9wy`, `ses_d33fee9bdffdpBAkXA2XEPJOXi`, `ses_d33fee9bdffek4PqYzHkfrvjNd`, `ses_d33734445ffemyBSleRr7LSJFq`.

## 4. Descartado

- Parchear solo el aliasing `0x5063c20000` antes de resolver `0x5002870000` en `0.999512..1.0` y `DISP #20..#28` `grid=[0,0,0]` (solo cambiaria blanco lavado por negro).
- Modificar `cpp/abi-sys/guest_threads.cpp`, `kDepthToRgba16fSpv`, `ds_conv_sampler_` o `REG_DB_DEPTH_CLEAR` (`0.0f`) sin nueva evidencia.

## 5. Confirmado

- `BLK-107`..`BLK-109` consolidados en `pre-v0.33`: clear por frame `DepthSurface`/HTILE, sub-SRT PBR ABI-neutral (`slot_from_vs`), endurecimiento indirecto (`ind_miss buf=0`), pacing `disp_pct >= 65`, WASAPI `1000 ms` (`underruns` `23 -> 5..6`) y `kMaxWait=15000 ms` (`0` timeouts post-`CROSS #8`).

## 6. Cambios aplicados

- Corte documental y codigo de Fase 32 listo para commit y tag `pre-v0.33` (19 archivos versionados, `RESIDUAL_HITS=0`, `LEAKED_FILES=0`).
