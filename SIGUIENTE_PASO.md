# SIGUIENTE_PASO: Fase 33 (diagnostico raiz Depth 1.0, VS Z-prepass/G-Buffer, aliasing 0x5063c20000 y deferred lighting)

## Base publicada (`pre-v0.33`, cierre de Fase 32)

- Consolidados `BLK-107`..`BLK-109` en `pre-v0.33` (rama `master`), cerrando Fase 32 en rama de congelamiento `LIFTER_ABI_VERSION=33` (`abi=0xd1b943c27b0b4bb2`, `G:\Ghost of Yotei\pipelines.vkcache` bit-estable en `70998783 B`).
- Bloques publicados: Bloque A (clear por frame `DepthSurface`/HTILE), Bloque B (sub-SRT PBR ABI-neutral con `slot_from_vs` / `PM4_VS_SRT_SNAP_KEY=-100`), Bloque C (`IT_SET_BASE` 32 KiB, `inline_data` 256 B, fallback CPU->SSBO acotado, clamps `262144u`, `ind_miss buf=0`, `ssbo_cache mem_ops=56222..70878`), pacing `disp_pct >= 65`, WASAPI `1000 ms` (`underruns=5..6` en `--auto-wizard`, `drops=0`) y `kMaxWait=15000 ms` en `wait_fence_pumped` (`0` timeouts post-`CROSS #8`).
- Validacion de cierre en verde: `RESIDUAL_HITS=0`, `git ls-files` limpio (`LEAKED_FILES=0`), `cargo test --workspace` 151/151 (`11+85+16+39`, 0 fallos, 0 warnings), Debug Gates 1..4 `EXIT=0` (`Validation: ON`, `validation_msgs=0`, `fallbacks=0`, `undrained_drops=(0,0,0)`, `snap_miss=(0,0)`), Release build 0 warnings, Release 160 s (`EXIT=0`, `WASAPI drops=0 underruns=1`, `disp ind_miss=1593 buf=0`, UI 4K nitida) y Release `--auto-wizard` 240 s / 280 s (`EXIT=0`, `CROSS #9`, `guest_pipes=315+399`, `WASAPI drops=0`, `underruns=5..6`, `ind_miss buf=0`, `validation_msgs=0`).

## Diagnostico confirmado de entrada (dictamen `@arquitecto` `ses_d33734445ffemyBSleRr7LSJFq`)

- La escena 3D post-`CROSS #9` (`p32_close2_wiz280_preview.png`) sigue lavada en blanco porque concurren dos bloqueos acoplados: `DepthSurface` `0x5002870000` permanece en `0.999512..1.0` tras Z-prepass y G-Buffer, y `0x5063c20000` arrastra aliasing `UAV2D dfmt=0x16 -> CB0 fmt=6/12` mientras los dispatches de iluminacion diferida `DISP #20..#28` corren con `grid=[0,0,0]`.
- Corregir unicamente el aliasing de `0x5063c20000` solo sustituiria el blanco lavado por negro mientras `0x5002870000` siga en `~1.0` y los VS del Z-prepass/G-Buffer no proyecten geometria real.

## Plan de entrada de Fase 33 (escena 3D con profundidad, G-Buffer e iluminacion reales)

1. Traza dirigida de profundidad `0x5002870000` y preservacion de `pending_db_clear_flags`:
   - Extender la traza de `cpp/gpu-vk/vk_swapchain.cpp:6547` a draws `z_only` con dump de `0x5002870000` tras `dm[0]`, tras `dm[87]` (fin del Z-prepass) y tras `dm[216]` (fin del G-Buffer).
   - Preservar `pending_db_clear_flags` frente a `undrained_drops` en `rust/hle/src/pm4.rs:6229,6260-6267` para evitar que un lote descartado consuma el clear de profundidad antes de llegar a GPU.

2. Auditoria de Vertex Shaders Z-prepass/G-Buffer y posible `LIFTER_ABI_VERSION=34`:
   - Instrumentar `VS_PROBE` temporal (marcada `// [SONDA TEMPORAL]`) sobre los VS del Z-prepass (`0x8021f97500`, `0x8025c50400`, `0x8021f51500`) y G-Buffer (`0x80323b5f00`, `0x80322ea600`, `0x8025beea00`), registrando `PA_CL_VPORT_ZSCALE` (`0xA113`), `PA_CL_VPORT_ZOFFSET` (`0xA114`) y `PA_CL_CLIP_CNTL` (`0xA204`).
   - Diagnosticar `vsh=[0;16]` en esos draws y, si se confirma defecto en la emision SPIR-V de VS/depth, elevar `LIFTER_ABI_VERSION` a `34` validando todos los modulos con `spirv-val.exe --target-env vulkan1.3`.

3. Limpieza de aliasing `0x5063c20000` y auditoria de iluminacion diferida:
   - Limpiar `cb0_surface_cache_` ante aliasing `UAV2D dfmt=0x16 -> CB0 fmt=6/12` (`0x5063c20000`) sin borrar pases de color consecutivos.
   - Separar `primary_va` de `dc.cb0_addr` en `cpp/gpu-vk/vk_swapchain.cpp:6556`.
   - Rastrear por que `DISP #20..#28` (deferred lighting) reciben `grid=[0,0,0]` y auditar `cs=0x8000417600` (`op=2787151`).

## Criterios de salida de Fase 33

- `DepthSurface` `0x5002870000` poblada con profundidad geometrica real no plana tras Z-prepass/G-Buffer (`dm[87]`/`dm[216]`) y eliminacion del lavado blanco en `0x5063c20000` -> `VideoOut` manteniendo UI 4K nitida.
- `DISP #20..#28` ejecutando con grid no nulo y aporte visible de iluminacion diferida en escena 3D post-`CROSS`.
- `RESIDUAL_HITS=0`, `git ls-files` limpio, `cargo test --workspace >= 151` (0 warnings), Debug Gates 1..4 `EXIT=0` (`Validation: ON`, `validation_msgs=0`, `undrained_drops=(0,0,0)`), Release build 0 warnings, Release 160 s y Release `--auto-wizard` con `WASAPI drops=0`, `underruns < 10`, `0` timeouts y `pipelines.vkcache` bit-estable.
