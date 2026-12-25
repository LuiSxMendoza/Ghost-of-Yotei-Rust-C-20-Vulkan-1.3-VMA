# SIGUIENTE_PASO — Fase 26 (Salida visual 3D/UI en `CB0`, `LIFTER_ABI_VERSION=25` y contencion PM4)

## Punto de partida tras Fase 25 (corte `pre-v0.26`, rama `master`)

- Fase 25 completada, publicada en `pre-v0.26` y documentada con `BLK-078..083`.
- Estado estable confirmado (`p25_fix2_*`): `126/126` tests Rust (`9+71+16+30`, `0` warnings), Debug Gates 1..4 con `Validation: ON` y `validation_msgs=0`, `RESIDUAL_HITS=0`, `LibAtrac9` vendoreado y endurecido sin crashes `0xC0000409`/`0xC0000374`, `demand-commit` y `unmap_range` parciales corregidos, `int 0x41` emulado en modo PS5 retail, `scripts/build.cmd` portable (`YOTEI_CACHE_DIR` via `local_config.toml` o entorno), split-lock VFS, skip PM4 en video y snapshots de draw atomicos dentro de `yotei_runtime_pm4_drain_batch`.
- Resultado Release 120 s (`p25_fix2_rel_120.log`, `122.8 s`, `EXIT=0`): `flips=5023` (`VideoOut flips=7670`), `guest_blits=3040` (`Videodec2 582` cuadros 1080p), `cb0_blits=1955`, `cb0_surfaces=256`, `ds_surfaces=9`, `VFS opens_ok=14913 unique=6418 not_found=1 writes_rejected=0` (`6410396135` B), `AudioOut2 nonzero=17361` (`peak=0.533`, `rms=0.004`, `at9_sf_ok=89707`, `at9_sf_fail=21468`), `WASAPI drops=0 underruns=2`, `pm4_draws_vk=68626` (`z_only=28616`, `ds_conv=18736`, `idx=21381`), `pm4_dispatches_vk=240471` (`ind_vk=11304`, `ind_miss=3442`), `guest_pipes=122/122+cs=168/168`, `snap_miss=(disp=0,draw=0)`, `HLE fallbacks=2` (`libSceNpUniversalDataSystem::YE4dbtbz6OE`), `fallos=0`, `unjoined=0`, `int41_traps=0`, `validation_msgs=0`.
- Frontera visual actual: el `CB0` final (`RGBA16_SFLOAT`) sigue saliendo casi negro (`unique_rgb=2`, `dom_rgb=(1,1,1)`, rango lineal `[-0.000349..0.000395]`).

## Objetivos de la Fase 26

1. Cerrar la brecha de shaders en `rust/shader-lifter/` (`LIFTER_ABI_VERSION=25`, validado con `spirv-val.exe --target-env vulkan1.3`):
   - Implementar `MUBUF raw_op 0..7` y Compute con `idxen=1` usados por productores reales de geometria, iluminacion y UI del menu.
   - Auditar con traza acotada `YOTEI_TRACE_FRAME` que shaders productores de `CB0` y G-Buffer siguen devolviendo cero o fallando por opcodes/bindings faltantes.

2. Reducir `ind_miss`, `pm4_drops` y `undrained_drops` en el drenado PM4 -> Vulkan (`cpp/main.cpp`, `cpp/gpu-vk/vk_swapchain.cpp`, `rust/hle/src/pm4.rs`):
   - Clasificar y resolver los dispatches indirectos omitidos (`ind_miss=3442` en `p25_fix2_rel_120.log`) que alimentan culling/iluminacion/AO.
   - Ajustar el balanceo de colas y lotes PM4 al salir de la cinematica para reducir `pm4_drops=(draw=997513,disp=3199287,gds=245400)` y `undrained_drops=(draw=825424,disp=1176659,gds=55932)`.

3. Higiene diferida (si aporta evidencia directa en la traza):
   - Evaluar politica LRU para `cb0_surface_cache_` (actualmente techo `256u`).
   - Evaluar dimensionamiento del anillo `WasapiAudioOut` si aparecen underruns en picos de carga.

## Criterios de salida de la Fase 26

- Superar `unique_rgb=2..3` con geometria 3D o elementos de UI reales visibles en `G:\Ghost of Yotei\phase21_cb0_capture.png` durante el menu.
- Mantener fluidez de la cinematica inicial (`guest_blits` ~2900..3050+) y `snap_miss=(disp=0,draw=0)`.
- `cargo test --workspace` sin regresiones (`>= 126` tests, `0` warnings), Debug Gates 1..4 con `Validation: ON` y `validation_msgs=0`, Release 120 s con `EXIT=0`, `fallos=0`, `unjoined=0`, `int41_traps=0`, `WASAPI drops=0`, `RESIDUAL_HITS=0` y reduccion medible de `ind_miss` y `undrained_drops`.
