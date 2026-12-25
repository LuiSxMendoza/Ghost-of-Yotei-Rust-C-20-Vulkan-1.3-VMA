Compactaciones: 0/4 | Ciclo: 107 | Actualizado: 2026-12-25 10:51

# SESION_ACTUAL — Arranque limpio de Fase 26 (base `pre-v0.26`)

## 1. Proceso activo

- Fase 25 cerrada y publicada en `pre-v0.26` (rama `master`, tag anotado `pre-v0.26`, push a `origin`).
- Siguiente fase activa: Fase 26 (`SIGUIENTE_PASO.md`), orientada a salida visual 3D/UI en `CB0` tras la cinematica, `LIFTER_ABI_VERSION=25` y contencion PM4.

## 2. Pendientes

- Capturar traza acotada `YOTEI_TRACE_FRAME` del menu vivo para aislar que productores de `CB0` y G-Buffer devuelven cero o fallan por opcodes/bindings faltantes.
- Implementar `MUBUF raw_op 0..7` y Compute `idxen=1` en `rust/shader-lifter/` (`LIFTER_ABI_VERSION=25`, validado con `spirv-val.exe --target-env vulkan1.3`).
- Reducir `ind_miss=3442`, `pm4_drops` y `undrained_drops` al salir de la cinematica; evaluar LRU para `cb0_surface_cache_` (`256/256`) y dimensionamiento del anillo `WasapiAudioOut`.

## 3. Informacion recabada

- Base publicada `pre-v0.26` (`LIFTER_ABI_VERSION=24`, `abi=0xfd1e998f6932ac8c`, `126/126` tests Rust `9+71+16+30`, `0` warnings).
- Release 120 s (`p25_fix2_rel_120.log`, `122.8 s`, `EXIT=0`): `flips=5023` (`VideoOut flips=7670`), `guest_blits=3040`, `cb0_blits=1955`, `cb0_surfaces=256`, `ds_surfaces=9`, `VFS opens_ok=14913 unique=6418 not_found=1 writes_rejected=0` (`6410396135` B), `Videodec2 frames_decoded=582` (`1920x1080`), `AudioOut2 nonzero=17361` (`peak=0.533`, `rms=0.004`, `at9_sf_ok=89707`, `at9_sf_fail=21468`), `WASAPI drops=0 underruns=2`, `pm4_draws_vk=68626` (`z_only=28616`, `ds_conv=18736`, `idx=21381`), `pm4_dispatches_vk=240471` (`ind_vk=11304`, `ind_miss=3442`), `guest_pipes=122/122+cs=168/168`, `snap_miss=(disp=0,draw=0)`, `HLE fallbacks=2` (`libSceNpUniversalDataSystem::YE4dbtbz6OE`), `fallos=0`, `unjoined=0`, `int41_traps=0`, `validation_msgs=0`.
- `CB0` final (`RGBA16_SFLOAT`): `unique_rgb=2`, `dom_rgb=(1,1,1)`, rango lineal `[-0.000348568..0.000394583]`, `non_dominant=77094 [3.71788%]`.
- `H:` es HDD SMR 5400 RPM (`ST2000LM007-1R8174`); `scripts/build.cmd` queda portable sin ruta hardcodeada a `G:\Ghost of Yotei` (`YOTEI_CACHE_DIR` por `local_config.toml` o entorno).

## 4. Descartado

- No re-investigar los crashes `0xC0000409`/`0xC0000374` de `LibAtrac9`, la carrera `demand-commit` ni la regresion `snap_miss.draw=221218` (todos cerrados en `BLK-078..083`).
- No hardcodear rutas locales a `G:\Ghost of Yotei` o `C:\Users\` en archivos versionados.

## 5. Confirmado

- `BLK-078..083` registrados en `BLOQUEOS_SUPERADOS.md`; informe completo en `docs/phase25_depth_stencil_ind_miss_and_3d_report.md`.
- Debug Gates 1..4 (`p25_fix2_debug_gate{1..4}.log`): `EXIT=0`, `Validation: ON`, `INT41/INT42: OK`, `snap_miss=(disp=0,draw=0)`, `undrained_drops=(0,0,0)`, `validation_msgs=0`; Release build `3,767,296` B (`0` warnings).
- `RESIDUAL_HITS=0` para `[SONDA` y `YOTEI_DISABLE_`; `third_party/libatrac9/` contiene solo 28 `.c`/`.h` + `LICENSE`.

## 6. Cambios aplicados

- Cierre documental de Fase 25 y corte `pre-v0.26`: `scripts/build.cmd` revertido a forma portable, `CHANGELOG.md`, `ESTADO_PROYECTO.md`, `README.md`, `SIGUIENTE_PASO.md`, `SESION_ACTUAL.md`, `docs/phase25_depth_stencil_ind_miss_and_3d_report.md` y `Reporte fin de Fase.MD`.
- Commit/tag/push `pre-v0.26` sobre base `2f97e7f` (`pre-v0.25`).
