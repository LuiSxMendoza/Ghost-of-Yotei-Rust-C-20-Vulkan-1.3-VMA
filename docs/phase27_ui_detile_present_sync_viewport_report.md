# Fase 27: Detile UI SDF (`mip 0`), sincronizacion de presentacion Ruta 1B y viewport 4K/1080p

- Base de trabajo: `pre-v0.27` (`0240d49`, rama `master`, cambios locales sin commitear pendientes de revision)
- ABI de shaders vigente: `LIFTER_ABI_VERSION=31` (`abi=0xd6a05775919bd395`, sin cambios en `rust/shader-lifter/`)
- Tests Rust: 139/139 (11 `yotei-ffi` + 77 `yotei-hle` + 16 `yotei-loader` + 35 `yotei-shader-lifter`, 0 fallos, 0 warnings)
- Estado de cierre: todas las puertas secuenciales en verde (`RESIDUAL_HITS=0`, `git ls-files` limpio con 145 archivos rastreados, Debug Gates 1..4 `EXIT=0` con `Validation: ON` y `validation_msgs=0`, Release build 0 warnings y Release 160 s calentamiento + caliente `EXIT=0` con `WASAPI drops=0`, `underruns=9`, `snap_miss=(0,0)` y `validation_msgs=0`)
- Ultima actualizacion: 2026-12-28

## 1. Resumen ejecutivo

La Fase 27 resuelve tres frentes de estabilidad y legibilidad sobre `CB0` sin modificar `rust/shader-lifter/` ni invadir el alcance 3D pesado reservado para la Fase 28:

- Objetivo 1 (texto UI SDF e icono inferior 100% legibles): se corrigieron la lectura de la tabla PC-relativa post-`catalog_size`, la captura submit-time del vertex buffer dinamico en `VS_SRT` (`dw_off=84`, pool compacto de 256 slots = 8 MiB sin deduplicacion `staged_ro_ssbo_map`), el desplazamiento de `mip 0` en texturas GFX10/PS5 con `max_mip > 0` (`dw5[7:4]`) y la preservacion del canal alfa real en `BC1`/`BC2`/`BC3`/`BC7`.
- Objetivo 2 (sincronizacion de drenaje PM4 y presentacion Ruta 1B): `hle_agc_set_flip` ahora marca `IT_NOP` `0x464C_4950` incluyendo `flip_fb_va` (lo, hi) sin saltar `maybe_schedule_vsync_pacing`; `compute_drain_batch_cutoff` alinea el corte al ultimo `FLIP <= cutoff` cuando hay backlog; y los lotes intermedios (`!present_commit`) se ejecutan offscreen sin adquirir ni presentar swapchain.
- Objetivo 3 (viewport/resolucion `1920x1080` vs `3840x2160`): se aplica `3840x2160` selectivamente a superficies presentables (`VideoOut`, `active_preferred_cb0_va_`, `flip_fb_va`), manteniendo superficies intermedias 3D/UAV/depth en `1920x1080` con escalado proporcional de `PA_CL_VPORT_*` y `PA_SC_*_SCISSOR` y preservando `vport_y_flip` (winding `CCW` + `-H`), ademas de LRU en `ensure_depth_surface`.

Resultado visual final en `G:\Ghost of Yotei\phase21_cb0_capture.png` (`3840x2160`, `RGBA16_SFLOAT`, `va=0x5007190000`): el cuadro `DIGITAL DELUXE BONUS` con sus 7 items aparece centrado (`bright_bbox=(1369, 624, 2469, 1519)`), nitido y completamente legible, y el icono del boton X presenta transparencia alfa limpia sin recuadro blanco.

## 2. Diagnostico y causas raiz confirmadas

### 2.1 Objetivo 1: glifos multi-glifo/desplazados e icono partido (`vs=0x80003f9700`/`ps=0x80003e2700`)

- Causa 1 (tabla PC-relativa y `V#` dinamico): `rust/ffi/src/lib.rs` truncaba `raw_bytes` en `catalog_size=0x22c` cortando la tabla `[0,1,2,0,2,3]` en `+0x230..+0x248`; ademas el `V#` de vertices en `VS_SRT` (`dw_off=84`, `stride=28`, hasta 22960 B en `seq=338220`) se leia sobre un ring CPU sobreescrito y colisionaba con `staged_ro_ssbo_map`.
- Causa 2 (offset de `mip 0` en GFX10/PS5): la inspeccion temporal de los atlas BMP (`T#0` `2048x2048` `R8` `sw_mode=5` `dw5=0xb0` y `T#1` `1024x1024` `BC3` `sw_mode=5` `dw5=0xa0`) probo que el layout PS5 almacena `mip_tail..mip1` al inicio de `base_addr` y desplaza `mip 0` en bloques completos de `geom.block_bytes`.
- Correlacion MAE(`mip1`, `downsample(mip0)`) medida sobre los 7 atlas volcados (antes de retirar la sonda):
  - `atlas_8000881000_2048x2048_fmt1_sw5.bmp` (`R8`, tile 64x64): predicho 342 tiles (`0x156000` B), MAE `50.44 / 0.26 / 50.72` (en `mip2` vs `mip1`, tile 22/86: `46.27 / 0.22 / 56.50`).
  - `atlas_8000dd7000_2048x2048_fmt1_sw5.bmp` (`R8`, tile 64x64): predicho 342 tiles (`0x156000` B), MAE `56.99 / 0.22 / 57.52`.
  - `atlas_800132d000_1024x1024_fmt173_sw5.bmp` (`BC3`, tile 64x64): predicho 86 tiles (`0x56000` B), MAE `7.52 / 0.61 / 9.94` (en `mip2` vs `mip1`, tile 6/22: `29.72 / 5.08 / 29.97`).
  - `atlas_91e72c0000_2048x2048_fmt181_sw5.bmp` (`BC7`, tile 64x64): predicho 342 tiles (`0x156000` B), MAE `70.27 / 55.24 / 70.34`.
  - `atlas_a795ca0000_2048x2048_fmt173_sw5.bmp` (`BC3`, tile 64x64): predicho 342 tiles (`0x156000` B), MAE `13.6 / 0.93 / 13.34`.
  - `atlas_b075120000_1024x1024_fmt170_sw5.bmp` (`BC1`, tile 128x64): predicho 43 tiles (`0x2b000` B), MAE `13.18 / 1.91 / 13.42`.
  - `atlas_b0bbfe0000_2048x2048_fmt175_sw5.bmp` (`BC4`, tile 128x64): predicho 171 tiles (`0xab000` B), MAE `75.0 / 5.44 / 76.29`.
- Causa 3 (recuadro blanco en icono `BC3`): `decode_to_rgba8` forzaba `alpha=255` cuando `a == 0 && (r | g | b) != 0`, exponiendo el relleno blanco (color-bleed para filtrado bilineal) de los texeles transparentes en atlas `BC3`.
- Descartado: `PsDetileGeom`/`ps_standard_offset` (`Standard4KB`, 1 BPP, `sw_mode=5`) y el lifting de `vs=0x80003f9700`/`ps=0x80003e2700` estaban sanos; no se toco `rust/shader-lifter/`.

### 2.2 Regresiones intermedias corregidas (audio y rendimiento)

- Primer intento Fase 27 (`p27_rel_160s_warm.log`): `WASAPI underruns` subio a 57 y `pm4_dispatches_vk` cayo a 419011 por un pool `vs_srt_vb` de 128 MiB con escaneo en cada draw, 4K incondicional en intermedias y `IT_NOP` de 4 dwords disparando `AgcExpandAndEmit`.
- Segundo intento (`p27_b2_rel_160s_warm.log`): reemplazar `Sleep(1)` por `SwitchToThread()` en lotes offscreen junto con el volcado BMP de 66 MiB de la sonda elevo `WASAPI underruns` a 201.
- Solucion consolidada: pool `vs_srt_vb` de 256 slots (8 MiB) acotado a draws no-indexados (`count >= 6`, `vs_srt_ptr >= 0x10000`), fallback a `IT_NOP` de 2 dwords en `hle_agc_set_flip`, 4K selectivo con escalado proporcional de viewport/scissor, desfragmentacion de `compute_drain_batch_cutoff` al ultimo `FLIP <= cutoff`, retirada completa de la sonda y restauracion de `Sleep(1)` con `pm4_batch_has_more`.

## 3. Cambios por archivo (`git diff --stat`: 7 archivos de codigo/control modificados)

- `rust/hle/src/pm4.rs`:
  - `Rdna2ImageDesc::mip0_byte_offset` aplicado en `decode_to_rgba8` (rutas `BCn` y sin comprimir) y `quick_raw_hash` (incluyendo `self.raw[5]` en metadata hash).
  - Preservacion del canal alfa real en `BC1`/`BC2`/`BC3`/`BC7`.
  - Pool compacto `PM4_VS_SRT_VB_POOL_LEN=256` (8 MiB), seleccion prioritaria en `dw_off=84` con paso de 16 B saltando `T#` y `copy_draw_vs_srt_vb_snapshot`.
  - Soporte `IT_NOP` `"FLIP"` (`PM4_NOP_FLIP_MARKER`) con `flip_fb_va` y avance al ultimo `FLIP <= cutoff` en `compute_drain_batch_cutoff`.
  - Captura de `pa_vport0` y `pa_scissor0` (`REG_PA_SC_VPORT_SCISSOR_0_TL_OBERON`).
  - Tests unitarios `fase27_ps_detile_geom_standard4kb_1bpp_bijection_and_multitile` (biyeccion 64x64, multi-tile 256x128, cadena `max_mip=8` 256x256 y `BC3` alfa 0 con RGB blanco) y `fase27_flip_marker_cutoff_viewport_scissor_and_vs_srt_vb_snap`.
- `rust/hle/src/agc.rs`:
  - En `hle_agc_set_flip`, intento directo de `pkt4` (`0xC002_1000`, `0x464C_4950`, `flip_addr` lo/hi), respaldo compacto `pkt2` antes de `emit_pm4_or_expand`, preservando `maybe_schedule_vsync_pacing`.
- `rust/ffi/src/lib.rs`:
  - Ventana ISA extendida `+4096 B` tras `catalog_size` para conservar la tabla constante PC-relativa en `+0x230..+0x248`.
  - Campos FFI de viewport/scissor, `flip_reached`/`flip_fb_va` y drenaje `copy_draw_vs_srt_vb_snapshot` en `yotei_runtime_pm4_drain_batch`.
- `cpp/gpu-vk/vk_swapchain.hpp`:
  - Campos `present_commit` y `flip_fb_va` en `GuestFramePresentData`, `snap_bytes` en `ssbo_slots`, presupuestos VRAM/LRU y declaracion `evict_one_lru_depth_surface`.
- `cpp/gpu-vk/vk_swapchain.cpp`:
  - Bypass de `staged_ro_ssbo_map` para payloads `snap_bytes` submit-time.
  - Ejecucion offscreen (`do_present = frame.present_commit || can_blit`) sin adquirir ni presentar swapchain en lotes intermedios.
  - `allow_4k_surface` selectivo (`is_known_videoout_va`, `active_preferred_cb0_va_`, `frame.flip_fb_va`), intermedias clampadas a `1920x1080` y escalado proporcional de `vp`/`sc` por `(draw_w / ref_raw_w, draw_h / ref_raw_h)` preservando `vport_y_flip` (`CCW` + `-H`).
  - Seleccion de presentacion y captura `CB0` alineada a `frame.flip_fb_va`.
- `cpp/main.cpp`:
  - Escalado `req_w`/`req_h` de `T#` exact-SRT hasta `3840x2160`.
  - Enlace del snapshot `batch_draw_vs_srt_vb_flat` al `ssbo_slot` read-only.
  - Logica `present_commit` alineada a `batch_flip_reached`/`seen_pm4_flip_marker` con heartbeat cada 100 ms y restauracion de `Sleep(1)` cuando `pm4_batch_has_more`.
  - Retirada completa de la sonda temporal BMP/metadatos.

## 4. Resultados de verificacion secuencial

### 4.1 Pruebas, higiene y puertas Debug

- Higiene de sondas (`cpp/` y `rust/`): `RESIDUAL_HITS=0` para `[SONDA`.
- Higiene git: 145 archivos rastreados en `git ls-files`, 0 protegidos/temporales; `Reporte fin de Fase.MD` y `cpp/include/yotei_core.h` confirmados ignorados en `.gitignore`.
- `cargo test --workspace` (`p27_final_cargo_test.log`): `EXIT=0`, 139/139 (`11 + 77 + 16 + 35`), 0 fallos, 0 warnings.
- Debug Gate 1 (`scripts\build.cmd --run`, `VK_LOADER_LAYERS_DISABLE=~implicit~`, `p27_final_dbg_gate1.log`): `EXIT=0`, `INT41/INT42: int41_noop=OK (ret=42, traps=1) | int42_fault=OK`, `Validation: ON (VK_LAYER_KHRONOS_validation)`, `[SelfCheck] cb_format=OK`, `SMOKE TEST OK`, 0 mensajes Vulkan.
- Debug Gate 2 (`build\yotei_vk.exe --boot-probe`, `p27_final_dbg_gate2.log`): `EXIT=0`, parada controlada en `0x169062e`, `BOOT PROBE OK`.
- Debug Gate 3 (`build\yotei_vk.exe --boot-probe --lle-libc --threads --timeout-ms=15000`, `p27_final_dbg_gate3.log`): `EXIT=0`, `fallos=0`, `unjoined=0`, `BOOT PROBE OK`.
- Debug Gate 4 (`build\yotei_vk.exe --boot-window-smoke --auto-close --timeout-ms=45000`, `p27_final_dbg_gate4.log`): `EXIT=0`, `Validation: ON`, `YVKC hit: 50266749 bytes`, `abi=0xd6a05775919bd395`, `flips=5`, `last_fb=3840x2160`, `frames=109` (`swaps=109`, `cb0_blits=2`, `cb0_surfaces=107`, `ds_surfaces=1`), `pm4_draws_vk=41`, `pm4_dispatches_vk=336` (`ind_vk=46`, `ind_ssbo=8`, `ind_miss=0`), `ssbo_cache=(bufs=30, mem_ops=2)`, `pm4_drops=(0,0,0)`, `undrained_drops=(0,0,0)`, `snap_miss=(0,0)`, `guest_pipes=23/23+cs=87/87`, `fallos=0`, `unjoined=0`, `validation_msgs=0`, `BOOT PROBE OK`, `BOOT WINDOW OK`.

### 4.2 Release 160 s (calentamiento + corrida caliente vs baseline)

- Build Release (`scripts\build.cmd --release`, `p27_final_rel_build.log`): `EXIT=0`, 0 warnings.

| Metrica | `pre-v0.27` frio (`p26_close_rel_160s.log`) | Pre-F27 caliente 185 s (`p26_b3_txt_sonda_185.log`) | F27 final warmup (`p27_final_rel_160s_warmup.log`) | F27 final caliente (`p27_final_rel_160s_warm.log`) |
| --- | --- | --- | --- | --- |
| `VFS unique` / `bytes_read` | 6386 / 6.30 GB | 6404 / 6.33 GB | 6380 / 6.30 GB | 6402 / 6.31 GB |
| `flips` / `last_fb` | 5950 / `3840x2160` | 9794 / `3840x2160` | 5907 / `3840x2160` | 8267 / `3840x2160` |
| `Vulkan frames` / `swaps` | 5654 / n/a | 6364 / n/a | 6196 / 5777 | 6423 / 6148 |
| `pm4_draws_vk` | 98160 | 144024 | 111090 | 107653 |
| `pm4_dispatches_vk` | 564909 | 669998 | 506294 | 431160 |
| `ind_ssbo` / `ind_miss` | 9422 / 6374 | 10337 / 7047 | 6972 / 5879 | 5180 / 5420 |
| `WASAPI drops` / `underruns` | 0 / 19 | 0 / 25 | 0 / 12 | 0 / 9 |
| `undrained_drops (d,c,g)` | (78387, 808154, 7443) | (475426, 1373728, 48409) | (63398, 845998, 0) | (206805, 1639724, 67957) |
| `snap_miss (disp,draw)` | (0, 0) | (0, 0) | (0, 0) | (0, 0) |
| `validation_msgs` | 0 | 0 | 0 | 0 |
| `CB0` tamano / `unique_rgb` | `1920x1080` / 33173 | `1920x1080` / 3 | `3840x2160` / 897 | `3840x2160` / 901 |

### 4.3 Comparativa visual A/B (`phase21_cb0_capture.png`)

- `pre-v0.27` (`p27_baseline_pre_v027.png`): `1920x1080`, `va=0x5007190000`, `unique_rgb=33173`, `non_dominant=53.649%` (capturo un cuadro distinto de fondo/transicion; en los draws UI previos los glifos estaban superpuestos y desplazados).
- Fase 27 final (`p27_final_rel_160s_warm.log` -> `p27_final_1080p.jpg`, `p27_final_crop.png`, `p27_final_icon_zoom.png`): `3840x2160`, `va=0x5007190000`, `nonzero_pixels=8107357/8294400`, `non_dominant=478963` (5.77453%), `unique_rgb=901`, `dom_rgb=(2,2,2)`, `max_rgba=(255,255,255,255)`, `bright_bbox=(1369, 624, 2469, 1519)`. El titulo `DIGITAL DELUXE BONUS`, el encabezado, los 7 items y el icono circular X son 100% legibles, centrados y sin recuadro blanco.
- Nota honesta de metricas: `WASAPI underruns` bajo claramente (9 en caliente / 12 en calentamiento vs 19 frio / 25 caliente en `pre-v0.27`), mientras `undrained_drops` de compute en la corrida caliente (1639724) y `pm4_dispatches_vk` (431160) siguen siendo margen de mejora ligado a las colas de compute y al presupuesto de 4K/intermedias que se abordara junto al pipeline 3D en la Fase 28.

## 5. Pendientes para Fase 28

- Draws indirectos `0x24`/`0x25` (`ind_ssbo`/`ind_miss`) y reduccion de `undrained_drops` en compute.
- Pases Null-PS Z-only (`ps_pgm == 0`, `0x5002870000`).
- Productores G-Buffer (`0x5052bd0000`/`0x5054bb0000`/`0x5056b90000`, `cs=0x80003d5e00`).
- Iluminacion y texturas HDR `BC6H` (y validacion adicional del encuadre de atlas `BC7` con `mip0_byte_offset`).
