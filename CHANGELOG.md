# Changelog

Todos los cambios notables de `yotei-vk` se documentan en este archivo. El proyecto usa versionado progresivo (`pre-v0.01`, `pre-v0.02`, `pre-v0.03`, ...) y cada corte se autoriza y publica según la política de `AGENTS.md` §5.

## [pre-v0.34] - 2027-01-01

Trigesimo cuarto corte (cierre completo de Fase 33, `BLK-110`..`BLK-112`, elevando el shader lifter a `LIFTER_ABI_VERSION=35` / `abi=0x3144fb9f19a269b5` con `G:\Ghost of Yotei\pipelines.vkcache` bit-determinista en `71001326 B` y `sha256=593b781c325973e8f6a444a0288d7448bdb540441e31e214a05c7a20d98600ec`): desbloqueo 3D real mediante `is_vgpr_unwritten` en `cfg_mode`, modificadores F32 (`neg`/`abs`/`clamp`) en `v_mov_b32`, opcodes NGG/VS de Z-prepass y G-Buffer, snapshot/restauracion/interseccion por bloque CFG de `SgprOriginState`, banco disjunto `MAX_SSBO_SLOTS = 32` (`VS 0..19` / `FS 20..31`) y snapshots submit-time `kind:3`/`kind:4`, llevando `DepthSurface 0x5002870000` de constante `1.0` a gradiente 3D no constante (`z=[0.005612, 1.0]`, `mean=0.43433..0.61515`, `nan_inf=0`), poblando geometria 3D real en G-Buffer `0x5052bd0000` (`ps=0x8030cc3200`, `nz=5447/518400`, `max=253`) y activando ejecucion indirecta real sobre `0x504ec10000` (`0x8000414800` `[65535,1,1]`, `0x80003a2e00` `[22959,1,1]`); preservacion de clears PM4 ante `undrained_drops` (`deferred_drain_db_clears` + `pending_vk_db_clear_` con `vs_pgm != 0`), acotado `USER_SGPR` y validacion de `V#` inline en `DBCLR_CS`, seguimiento `PA_CL_VPORT_Z*`/`PA_CL_CLIP_CNTL`, `guest_active_w/h`, limpieza selectiva `uav_alias_clear` en `UAV2D -> CB0` (`0x5063c20000`, `uav_alias=190..655`) separando `primary_va` de `dc.cb0_addr`, y fix `want_cnt` + `pick_indirect_anchor` (`draw/disp ind_miss buf=0` en 160 s y 240 s; `4` residuales en 280 s con `701+400` pipelines); `155/155` tests Rust (+4 nuevos, `spirv-val.exe --target-env vulkan1.3`), 4 puertas Debug limpias (`Validation: ON`, `validation_msgs=0`), Release build 0 warnings, Release 160 s limpio (UI 4K intacta, `WASAPI drops=0`, `underruns=2`, `disp ind_miss` -46.7%, `ind_miss buf=0`) y Release `--auto-wizard` 240 s / 280 s (`EXIT=0`, `0` timeouts, `guest_pipes=701+400`, `WASAPI drops=0`, `validation_msgs=0`); y frontera diagnosticada para Fase 34 (reducciones wavefront DPP `273..280`/`228`, `Permlanex16B32`, `ReadlaneB32` y eleccion de lane en `0x80003fec00`/`0x8000400700` para poblar los `ind16` en cero, clear `f=10131 dm=1`, cadena deferred `0x504ec10000 -> 0x5063c20000 -> 0x5000860000 -> 0x5007190000`, `WASAPI underruns` `12 -> <10` y `4` `draw ind_miss buf` residuales).

### ABI v35 (32 SSBOs, CFG `SgprOriginState` y NGG/VS) y desbloqueo 3D real (`BLK-110`)

- `rust/shader-lifter/src/{cache_key,rdna2_decode,ir,spirv_emit,lib}.rs`, `rust/hle/src/pm4.rs`, `rust/ffi/src/lib.rs`, `cpp/gpu-vk/{vk_lifted_pipeline,vk_swapchain}.{hpp,cpp}` y `cpp/main.cpp`: `LIFTER_ABI_VERSION=35` (`abi=0x3144fb9f19a269b5`, `pipelines.vkcache=71001326 B` bit-determinista), `is_vgpr_unwritten` en `cfg_mode`, modificadores F32 (`neg`/`abs`/`clamp`) en `v_mov_b32`, opcodes NGG/VS de Z-prepass y G-Buffer, snapshot/restauracion/interseccion por bloque CFG de `SgprOriginState`, banco disjunto `MAX_SSBO_SLOTS = 32` (`VS 0..19` / `FS 20..31`) y snapshots submit-time `kind:3`/`kind:4`, con 3 nuevos tests (`fase33_v34_cfg_vgpr_preserve_mov_f32_mods_and_ngg_opcodes`, `fase33_v35_cfg_sgpr_origin_preserve_fetch_table_and_merge_block`, `fase33_vs_fetch_table_and_sub_srt_submit_time_snapshots`).
- Evidencia 3D verificada: `DepthSurface 0x5002870000` pasa de constante `1.0` a gradiente 3D no constante (`z=[0.005612, 1.0]`, `mean=0.43433..0.61515`, `nan_inf=0`), G-Buffer `0x5052bd0000` rasteriza geometria real (`ps=0x8030cc3200`, `nz=5447/518400`, `max=253`) y los dispatches indirectos sobre `0x504ec10000` corren con grillas reales (`0x8000414800` `[65535,1,1]`, `0x80003a2e00` `[22959,1,1]`).

### Clears PM4 de profundidad, aliasing `UAV2D -> CB0` e indirectos (`BLK-111`, `BLK-112`)

- `rust/hle/src/pm4.rs`, `rust/ffi/src/lib.rs`, `cpp/gpu-vk/vk_swapchain.{hpp,cpp}` y `cpp/main.cpp`: `deferred_drain_db_clears` + `pending_vk_db_clear_` (`vs_pgm != 0`), acotado `USER_SGPR` y comprobacion de `V#` inline en `DBCLR_CS`, seguimiento `PA_CL_VPORT_Z*`/`PA_CL_CLIP_CNTL`, `guest_active_w/h`, limpieza selectiva `uav_alias_clear` en `UAV2D -> CB0` (`0x5063c20000`, `uav_alias=190..655`) separando `primary_va` de `dc.cb0_addr`, test `fase33_db_clear_cs_bufs_limit_and_undrained_preservation_and_pa_cl_z`, y fix `want_cnt` + `pick_indirect_anchor` (`draw/disp ind_miss buf=0` en 160 s y 240 s; `4` residuales en 280 s con `701+400` pipelines).

### Verificacion de cierre y frontera de Fase 34

- Auditorias `@arquitecto`: `ses_d31b8420effeAL4nuDDG9X3Rc9`, `ses_d30c5bb25ffe55RLww7A4bMB6N`, `ses_d30799f64ffeyn8ErQWglIQJOc` y `ses_d303be4b8ffeZXAVnnYso1jEJt`.
- Puertas en verde: `RESIDUAL_HITS=0`, `cargo test --workspace` `155/155` (`11+87+16+41`, 0 fallos, 0 warnings, `spirv-val.exe`), Debug Gates 1..4 `EXIT=0` (`Validation: ON`, `validation_msgs=0`, `undrained_drops=(0,0,0)`), Release build 0 warnings, `pipelines.vkcache` bit-determinista en `71001326 B`, Release 160 s (`WASAPI drops=0`, `underruns=2`, `disp ind_miss` -46.7%, `ind_miss buf=0`, UI 4K intacta) y Release `--auto-wizard` 240 s / 280 s (`EXIT=0`, `0` timeouts, `guest_pipes=701+400`, `WASAPI drops=0`, `validation_msgs=0`).
- Frontera Fase 34: reducciones wavefront DPP `273..280`/`228`, `Permlanex16B32`, `ReadlaneB32` y eleccion de lane en `0x80003fec00`/`0x8000400700` para poblar los `ind16` en cero; clear `f=10131 dm=1` y cadena deferred `0x504ec10000 -> 0x5063c20000 -> 0x5000860000 -> 0x5007190000`; reduccion de `WASAPI underruns` (`12 -> <10`) y de los `4` `draw ind_miss buf` residuales en 280 s.

## [pre-v0.33] - 2026-12-31

Trigesimo tercer corte (cierre completo de Fase 32 en rama de congelamiento ABI v33, `BLK-107`..`BLK-109`, manteniendo bit-identico `LIFTER_ABI_VERSION=33` / `abi=0xd1b943c27b0b4bb2` con `G:\Ghost of Yotei\pipelines.vkcache` estable en `70998783 B`): implementado el clear por frame de `DepthSurface`/HTILE (`REG_DB_RENDER_CONTROL` `0xA000`, `known_htile_to_depth`, `known_depth_vas`, `pending_db_clear_flags`, clears DMA/CS HTILE y `vkCmdClearDepthStencilImage` selectivo por `db_clear_mask`); habilitada la resolucion sub-SRT PBR en G-Buffer ABI-neutral (`sampled_tex_parent_srt_dwords` / `sampled_tex_parent_is_ud` + `slot_from_vs` con `PM4_VS_SRT_SNAP_KEY=-100`); endurecido el pipeline indirecto (`IT_SET_BASE` 32 KiB, `inline_data: [u8; 256]` con `PM4_GDS_OP_FLAG_INDIRECT_HINT`, fallback CPU->SSBO acotado con clamps `262144u` y desglose `ind_miss(buf,zero,idx0)` con `buf=0`, recortando `ssbo_cache mem_ops` de `165484` a `56222..70878` y `disp ind_miss` en 160 s de `3140` a `1593` [-49.3%]); ajustado pacing cooperativo (`disp_pct >= 65`), anillo WASAPI de `48000` frames (`1000 ms`, pre/re-buffer `200/150 ms`, bajando `underruns` en `--auto-wizard` de `23` a `5..6` con `drops=0`) y `kMaxWait=15000 ms` en `wait_fence_pumped` eliminando los falsos timeouts de `5000 ms` en la transicion 3D post-`CROSS #8`; `151/151` tests Rust (`11+85+16+39`), 4 puertas Debug limpias (`Validation: ON`, `validation_msgs=0`), Release build 0 warnings, Release 160 s (`WASAPI drops=0` / `underruns=1` / UI 4K nitida) y Release `--auto-wizard` 240 s y 280 s (`EXIT=0`, `0` timeouts, `CROSS #9`, `guest_pipes=315+399`, `WASAPI drops=0`, `underruns=5..6`, `ind_miss buf=0`); y frontera raiz diagnosticada para Fase 33 (`0x5002870000` en `0.999512..1.0`, `VS_PROBE`/traza `z_only`, aliasing `UAV2D dfmt=0x16 -> CB0 fmt=6/12` en `0x5063c20000`, `DISP #20..#28` y evaluacion `LIFTER_ABI_VERSION=34`).

### Bloque A: Clear por frame de `DepthSurface`/HTILE (`BLK-107`)

- `rust/hle/src/pm4.rs`, `rust/ffi/src/lib.rs`, `cpp/gpu-vk/vk_swapchain.{hpp,cpp}` y `cpp/main.cpp`: seguimiento de `REG_DB_RENDER_CONTROL` (`0xA000`), mapa acotado `known_htile_to_depth` (`<= 64`), `known_depth_vas`, `pending_db_clear_flags`, clears DMA/CS HTILE, propagacion FFI de `db_clear_mask`/`db_clear_hits` y `vkCmdClearDepthStencilImage` selectivo por mascara depth/stencil sin alterar `LIFTER_ABI_VERSION=33` (`abi=0xd1b943c27b0b4bb2`, `pipelines.vkcache=70998783 B`), con test `fase32_db_clear_tracking_reg_dma_cs_htile_and_indirect_64k`.

### Bloque B: Resolucion sub-SRT PBR en G-Buffer ABI-neutral (`BLK-107`)

- `rust/shader-lifter/src/{ir,lib}.rs`, `rust/ffi/src/lib.rs`, `cpp/gpu-vk/vk_lifted_pipeline.{hpp,cpp}` y `cpp/main.cpp`: metadatos paralelos `sampled_tex_parent_srt_dwords` y `sampled_tex_parent_is_ud` (bit 7 `slot_from_vs` con lectura de `PM4_VS_SRT_SNAP_KEY=-100` y fallback submit-time PM4) sin alterar el SPIR-V generado, validado con el test `fase32_sub_srt_tsharp_metadata_is_abi_v33_neutral` y `spirv-val.exe --target-env vulkan1.3`.

### Bloque C: Endurecimiento indirecto, pacing, WASAPI `1000 ms` y `wait_fence_pumped` (`BLK-108`, `BLK-109`)

- `rust/hle/src/{pm4,video_out}.rs`, `rust/ffi/src/lib.rs`, `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`, `cpp/main.cpp` y `cpp/audio/wasapi_audio_out.{hpp,cpp}`: `IT_SET_BASE` ampliado a 32 KiB, `inline_data: [u8; 256]` con `PM4_GDS_OP_FLAG_INDIRECT_HINT`, `register_gpu_ssbo_hint_range` acotado a 256 KiB, fallback CPU->SSBO acotado con clamps `262144u` y desglose `ind_miss(buf,zero,idx0)` (`buf=0`, `ssbo_cache mem_ops` `165484 -> 56222..70878`), pacing `disp_pct >= 65`, anillo WASAPI de `48000` frames (`1000 ms`, pre-buffer `200 ms`, re-buffer `150 ms`, `underruns` `23 -> 5..6`, `drops=0`) y elevacion de `kMaxWait` de `5000 ms` a `15000 ms` en `wait_fence_pumped` eliminando falsos timeouts tras `CROSS #8`.

## [pre-v0.32] - 2026-12-30

Trigesimo segundo corte (cierre completo de Fase 31 en Rama B, `BLK-104`..`BLK-106`, subiendo a `LIFTER_ABI_VERSION=33` / `abi=0xd1b943c27b0b4bb2` validado con `spirv-val.exe --target-env vulkan1.3`): habilitado Fragment SSBO disjunto en `binding 7` (`NonWritable`) y resolucion sub-SRT CS con `G:\Ghost of Yotei\pipelines.vkcache` bit-estable en `70950661 B` (`0 B` de deriva); decodificador Thick 3D `decode_3d_to_rgba16f` (`sw_mode=5/9/21/25`), `ensure_img3d_general`, enlace `UAV3D`/3D en Fragment, filtro `img_type != 10`, merge per-slot SRT y `GPU_SSBO_TO_2D <= 4x4`; `indirect_page_hints`, cobertura `IT_SET_BASE` de 16 KiB, troceado `IT_WRITE_DATA <= 256 B`, pacing cooperativo por `pending_disps` y ajuste de prebuffer/prioridad WASAPI (`6144`/`4096`, `THREAD_PRIORITY_HIGHEST`), reduciendo `disp ind_miss` -25.6% (`772 -> 574`), `undrained_drops` -56.2% draw / -78.1% disp / -100% gds en `--auto-wizard` 240 s (10 pulsos `CROSS`, `724+408` pipelines, `2.23x` draws) y -94.7% disp en 160 s (`WASAPI drops=0` / `underruns=1`); `149/149` tests Rust en verde; y diagnostico forense `FRAME=7121` (`p31_v4_idle_3d_trace`) aislando la ausencia de clear por frame en `DepthSurface` `0x5002870000` (`C#5` `0x80003dc400` bloqueado por `pick_ds` y `C#6` `0x8000413c00` propagando `[1,1,1,1]` sobre `0x5063c20000`).

### Fragment SSBO `binding 7` (`ABI v33`) y sub-SRT CS (`BLK-104`)

- `rust/shader-lifter/src/{cache_key,ir,spirv_emit,lib}.rs` y `cpp/gpu-vk/vk_lifted_pipeline.cpp`: incremento a `LIFTER_ABI_VERSION=33` (`abi=0xd1b943c27b0b4bb2`), habilitacion de `MUBUF` en Fragment sobre indices disjuntos de `binding 7` con decoracion `NonWritable`, resolucion sub-SRT en Compute, merge per-slot SRT y nuevo test `p31_abi_v33_fragment_ssbo_disjoint_nonwritable_cs_subsrt_and_determinism` validado con `spirv-val.exe --target-env vulkan1.3`.

### Enlace `UAV3D`/Thick 3D en Fragment y filtro `img_type != 10` (`BLK-105`)

- `rust/hle/src/pm4.rs`, `rust/ffi/src/lib.rs`, `cpp/gpu-vk/vk_swapchain.{hpp,cpp}` y `cpp/main.cpp`: decodificador Thick 3D `decode_3d_to_rgba16f` (`sw_mode=5/9/21/25`) con test `phase31_decode_3d_thick_sw4kb_identity_lut_and_indirect_hints`, `ensure_img3d_general`, enlace `UAV3D`/3D en Fragment, filtro `img_type != 10` en el fallback 2D y soporte `GPU_SSBO_TO_2D <= 4x4` preservando UI 4K nitida.

### `indirect_page_hints`, pacing `pending_disps` y WASAPI (`BLK-106`)

- `rust/hle/src/{pm4,video_out}.rs`, `rust/ffi/src/lib.rs`, `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`, `cpp/main.cpp` y `cpp/audio/wasapi_audio_out.{hpp,cpp}`: `indirect_page_hints`, cobertura `IT_SET_BASE` de 16 KiB, troceado `IT_WRITE_DATA <= 256 B`, pacing cooperativo de VSync sensible a `pending_disps` (test `vsync_pacing_scales_cooperatively_with_pm4_backlog`), y colchon/prioridad WASAPI (`kPrebufferFrames=6144`, `kRebufferFrames=4096`, `THREAD_PRIORITY_HIGHEST`).

### Verificacion final de Fase 31 y frontera de Fase 32

- Auditorias `@arquitecto`: `ses_d380338eeffeJmKNN5JzuZhNvR`, `ses_d3786e17effeFOqH2xOzg8KNZN` y `ses_d37145ef0ffeDGRUp1tj1D22M8`.
- Puertas de cierre (`p31_close_*`): `RESIDUAL_HITS=0`, `cargo test --workspace` `149/149` (`11+84+16+38`, 0 fallos, 0 warnings), Debug Gates 1..4 con `VK_LOADER_LAYERS_DISABLE=~implicit~` en `EXIT=0` (`Validation: ON`, `validation_msgs=0`, `fallbacks=0`, `undrained_drops=(0,0,0)`, `snap_miss=(0,0)`, `cap_drops=(0,0)`, `cap_hits=(0,0)`), Release build 0 warnings, `pipelines.vkcache` bit-estable en `70950661 B`, Release 160 s limpio (`p31_close_rel_160s.log`, `EXIT=0`, `frames=6816`, `swaps=6812`, `draw ind_miss=0`, `undrained_drops=(0,37010,0)` [-94.7% disp], `tsharp_uploads=10235` [-39.6%], `WASAPI drops=0`, `underruns=1`, `fallbacks=0`, `unique_rgb=826`, `validation_msgs=0`) y Release `--auto-wizard` 240 s (`p31_close_rel_autowiz_240s.log`, `EXIT=0`, 10 pulsos `CROSS`, `guest_pipes=724/724+cs=408/408`, `cap_hits=(0,0)`, `pm4_draws_vk=367008` [`2.23x`, `ind_multi=4122`, `draw ind_miss=1206`], `pm4_dispatches_vk=1031597` [`disp ind_miss=574`, -25.6%], `undrained_drops=(166018,285558,0)` [-56.2%/-78.1%/-100%], `WASAPI drops=0`, `validation_msgs=0`).
- Diagnostico forense `FRAME=7121` (`p31_v4_idle_3d_trace`, Rama B -> Fase 32): `DepthSurface` `0x5002870000` sin clear por frame (`ds_clr=False` en 120 draws, sin `DB_RENDER_CONTROL` `0xA000` / `HTILE` `0x50050c0000`), `C#5` (`0x80003dc400`) bloqueado por `pick_ds` y `C#6` (`0x8000413c00`) propagando `[1,1,1,1]` a `0x5063c20000` (fondo lavado `dom_rgb=(245,247,248)`), junto con `D#0..D#119` en G-Buffer `0x5052bd0000` (`ZERO_ADDR=1190`), `draw ind_miss=1206` / `disp ind_miss=574` y `WASAPI underruns` en picos de 10 `CROSS`.

## [pre-v0.31] - 2026-12-30

Trigesimo primer corte (cierre completo de Fase 30, `BLK-100`..`BLK-103`, manteniendo `LIFTER_ABI_VERSION=32` / `abi=0x55dcca089c7bea75` sin tocar `rust/shader-lifter/`): flag CLI opt-in `--auto-wizard` (`kAutoWizardMinGfxPipes=96`, 6 guardas de arranque, 8 pulsos `CROSS` cruzando las 7 pantallas del asistente hasta `guest_pipes=293/293+cs=385/385`); soporte GPU real para `IT_DRAW_INDEX_INDIRECT_MULTI` (`0x38`) con `vkCmdDrawIndexedIndirectCount` (`drawIndirectCount`), sanitizadores SPIR-V de multi-indirect/count y desbloqueo exact-SRT de UAV `<16x16` (`draw ind_miss` `3700 -> 0` en 160 s y `33` en `--auto-wizard` 240 s); LRU SSBO P2a/P2b + fast-path TTL 350 ms en `hd_tex_hash_cache` + cache negativo persistente + pacing VSync por draws (24/36/48 ms) + `THREAD_PRIORITY_BELOW_NORMAL` en `pipeline_cache.cpp` (`ssbo_cache mem_ops` -95.1% `125575 -> 6121`, `undrained_drops.draw` -99.95% `789684 -> 390`, `WASAPI drops=0` / `underruns=1` en 160 s); eliminacion del clear destructivo `res_changed`, proteccion de `DepthSurface` `0x5002870000` y caches ampliadas (`guest_gfx_cache_=2048`, `guest_cs_cache_=1024`, `kMaxSsboCacheBuffers=2048`, `cap_hits=(0,0)`); `MAX_SHADER_LIFT_BYTES` `16384 -> 131072` B en `rust/ffi/src/lib.rs` levantando los 7 Pixel Shaders 3D >16 KiB completos y poblando `CB0=0x5052bd0000` (`max=(228,220,200)`) y `MRT1..4`; fix de `UPLOAD_CAP` en fuentes UI (`has_hd_tex_va`, blindaje de `tick_tex_map`, re-consulta incondicional de `hd_tex_cache_`); `147/147` tests Rust en verde; y diagnostico confirmado de la frontera `ABI v33` para Fase 31 (Fragment SSBO `binding 7`, `UAV3D` en Fragment y tonemapper `ps=0x80003b0a00`).

### AutoWizard opt-in, multi-indirect `0x38` y throughput PM4/SSBO (`BLK-100`, `BLK-103`)

- `rust/hle/src/{pm4,video_out}.rs` y `rust/ffi/src/lib.rs`: decodificacion de `IT_DRAW_INDEX_INDIRECT_MULTI` (`0x38`) con `indirect_count_addr`/`indirect_count_indirect` y nuevo test unitario (`147/147`), invalidacion exacta de `pending_cb0_clear_addr`, pacing VSync por volumen de draws (24/36/48 ms) y `MAX_SHADER_LIFT_BYTES = 131072` B (128 KiB) en `yotei_runtime_lift_guest_shader_with_mrt` y `yotei_runtime_lift_guest_compute_shader`.
- `cpp/gpu-vk/vk_context.{hpp,cpp}`, `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`, `cpp/vk-cache/pipeline_cache.cpp` y `cpp/main.cpp`: habilitacion de `drawIndirectCount`, `vkCmdDrawIndexedIndirectCount` con sanitizadores SPIR-V, desbloqueo exact-SRT de UAV `<16x16` (`0x50091c0400`/`0x50091c0000`), LRU SSBO P2a/P2b, fast-path TTL 350 ms en `hd_tex_hash_cache`, cache negativo persistente, `THREAD_PRIORITY_BELOW_NORMAL` en `pipeline_cache.cpp`, flag opt-in `--auto-wizard` (`kAutoWizardMinGfxPipes=96`, 6 guardas), `has_hd_tex_va`, blindaje `tick_tex_map` y re-consulta incondicional de `hd_tex_cache_` contra `UPLOAD_CAP` en UI.

### Integridad G-Buffer/Depth, caches 2048/1024/2048 y lifting >16 KiB (`BLK-101`, `BLK-102`)

- `cpp/gpu-vk/vk_lifted_pipeline.{hpp,cpp}` y `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`: eliminacion del clear destructivo `res_changed`, proteccion de `DepthSurface` `0x5002870000` en `pick_ds`/`ds_cb_aliased`/`cs_grid_4k`, ampliacion de caches (`guest_gfx_cache_=2048`, `guest_cs_cache_=1024`, `kMaxSsboCacheBuffers=2048`) con telemetria `cap_hits=(0,0)` y correccion de `ind_src` en `exec_disp`.
- `rust/ffi/src/lib.rs`: `MAX_SHADER_LIFT_BYTES=131072` B elimina el truncamiento a 16 KiB de los 7 Pixel Shaders 3D G-Buffer/PBR (`unk=0`, `exp=0x1/0x1f/0x3f`), poblando con pixeles 3D reales `CB0=0x5052bd0000` (`max=(228,220,200)`, `lin_max=(0.777,0.714,0.580)`) y `MRT1..4` sin alterar `LIFTER_ABI_VERSION=32` ni invalidar `pipelines.vkcache`.

### Verificacion final de Fase 30 y frontera `ABI v33`

- Auditorias `@arquitecto`: `ses_d3b143819ffe71zBcuWoPZwnAc`, `ses_d399a3c72ffeV131pylov6vZxF`, `ses_d396f2684ffe003Rftv6BQ8a8X` y `ses_d392bee92ffe9QyWw8fWsn9W0f`.
- Puertas de cierre (`p30_close_*`): `RESIDUAL_HITS=0`, `cargo test --workspace` `147/147` (`11+83+16+37`, 0 fallos, 0 warnings), Debug Gates 1..4 con `VK_LOADER_LAYERS_DISABLE=~implicit~` en `EXIT=0` (`Validation: ON`, `validation_msgs=0`, `undrained_drops=(0,0,0)`, `snap_miss=(0,0)`, `cap_hits=(0,0)`, `fallbacks=0`), Release build 0 warnings, Release 160 s A/B limpio (`p30_close_rel_160s.log`, `EXIT=0`, `flips=6076`, `frames=8342`, `swaps=8339`, `draw ind_miss=0`, `disp ind_miss=2592`, `ssbo_cache mem_ops=6121` [-95.1%], `undrained_drops.draw=390` [-99.95%], `WASAPI drops=0`, `underruns=1`, `fallbacks=0`, `validation_msgs=0`) y Release `--auto-wizard` 240 s (`p30_close_rel_autowiz_240s.log`, `EXIT=0`, 8 pulsos `CROSS` desde `flip=2831`, `guest_pipes=293/293+cs=385/385`, `cap_hits=(0,0)`, `ind_multi=1409`, `draw ind_miss=33` [-99.1%], `disp ind_miss=772` [-79.8%], `WASAPI drops=0`, `fallbacks=0`, `validation_msgs=0`).
- Frontera confirmada para Fase 31 (`LIFTER_ABI_VERSION=33`): habilitar Fragment SSBO `binding 7` (`ir.rs:923-970`) con particion disjunta VS/FS (`spirv_emit.rs:653-674`, `vk_lifted_pipeline.cpp:990`), enlazar `UAV3D` en Fragment (`DRAW #48`/`#66`) y resolver `0x5063c20000` / anulamiento pre-dither en `ps=0x80003b0a00`.

## [pre-v0.30] - 2026-12-29

Trigesimo corte (cierre completo de Fase 29, `BLK-097`..`BLK-099`): evolucion a `LIFTER_ABI_VERSION=32` (`abi=0x55dcca089c7bea75`, todos los modulos validados con `spirv-val.exe --target-env vulkan1.3`) con `InstanceIndex`, 24 SSBOs, `SAD`/`VOP3P`, `CS ind_smem`, snapshot de CBVs VS no alineados y filtro de hints SSBO eliminando el mosaico `(0,0)` de `cs=0x800036ed00` y la contaminacion fucsia HDR sobre `0x5000860000`/`VideoOut` (preservando UI SDF 4K); emision SPIR-V bit-determinista (`HashMap -> BTreeMap` en `spirv_emit.rs`) fijando `pipelines.vkcache` en `38.11 MiB` (vs `130.78 MiB`), bajando `compile_gfx_ms` `25.89 s -> 0.48 s` y eliminando el bloqueo "No responde" (`max_poll_gap_ms` `3552 ms -> 223 ms`) junto con bombeo `poll_events()`; soporte nativo `BC1..BC7` y `hd_tex_cache_` 512/512 MiB (`tsharp_uploads` -71.1%); plan de 3 ejes de audio (`AudioOut2State`/`AjmState` en `Arc<Mutex<...>>` con handles disjuntos `0x4000_0001+`/`0x5000_0001+` + fast-path concurrente para audio, AJM, primitivas `libkernel` y 19 emisores `libSceAgc` + `kPrebufferFrames=4096`/`kRebufferFrames=3072` + `THREAD_PRIORITY_ABOVE_NORMAL` en 5 hilos invitados de audio: `SONDA_AUDIO_LOCK` `26.98 s -> 0`, `WASAPI underruns` `36 -> 5` en 160 s y `49 -> 4` en 240 s, `drops=0`); stubs extendidos `libSceNpUniversalDataSystem` (`YE4dbtbz6OE`, `fallbacks=0`); y 146/146 tests Rust en verde.

### Shaders 3D/compositor `ABI v32`, determinismo SPIR-V y `libSceNpUniversalDataSystem` (`BLK-097`, `BLK-098`)

- `rust/shader-lifter/src/{cache_key,rdna2_decode,ir,spirv_emit,lib}.rs`: `LIFTER_ABI_VERSION=32` (`abi=0x55dcca089c7bea75`), soporte `InstanceIndex`, 24 SSBOs, `SAD`/`VOP3P`, `CS ind_smem`, emision SPIR-V bit-determinista reemplazando `HashMap` por `BTreeMap` en `spirv_emit.rs` y 2 tests unitarios (`p29_abi_v32_instance_index_24_ssbo_sad_vop3p_cs_ind_smem_validate`, `p29_spirv_emission_is_bit_deterministic_with_cfg_mrt`).
- `rust/hle/src/{pm4,subsystems}.rs`: snapshot no alineado de CBVs VS, filtro de hints SSBO (`fase29_vs_cbv_unaligned_snapshot_and_ssbo_hint_filter`) y stubs extendidos de `libSceNpUniversalDataSystem` incluyendo `YE4dbtbz6OE` (`np_universal_data_system_extended_nids_registered_and_return_zero`, `fallbacks=0`).
- `cpp/gpu-vk/{vk_cb_format.hpp,vk_lifted_pipeline.{hpp,cpp},vk_swapchain.{hpp,cpp}}` y `cpp/main.cpp`: enlace de 24 SSBOs y `CS ind_smem`, soporte nativo `BC1..BC7`, ampliacion de `hd_tex_cache_` a 512 entradas / 512 MiB con staging de 24 MiB y `kMaxBatchBcn=4`, bombeo `window->poll_events()` dentro de bucles de lote y eliminacion de toda sonda temporal (`RESIDUAL_HITS=0`).

### Plan de 3 ejes de audio WASAPI sin contencion (`BLK-099`)

- `rust/hle/src/{audio_out2,ajm,agc,dispatcher,lib}.rs` y `rust/ffi/src/lib.rs`: extraccion de `AudioOut2State` y `AjmState` a `Arc<Mutex<...>>` propios con handles disjuntos (`0x4000_0001+` / `0x5000_0001+`), fast-path concurrente `try_fast_path_audio_out2`/`try_fast_path_ajm` (ejecutando `AudioOut2PushJob` y `AjmDecodeJob` fuera de todo lock), adicion a `try_fast_path_concurrent` de `sceKernelUsleep`, `scePthreadCond*`, `sceKernel*Sema` y 19 emisores/parcheadores puros `libSceAgc`, y test `fase29_audio_ajm_kernel_agc_fast_path_concurrent_handles_disjoint`.
- `cpp/audio/wasapi_audio_out.hpp` y `cpp/abi-sys/guest_threads.cpp`: `kPrebufferFrames=4096` (85.3 ms) / `kRebufferFrames=3072` (64 ms) y prioridad `THREAD_PRIORITY_ABOVE_NORMAL` para los 5 hilos invitados de audio (`NCA::PumpThread`, `ScreamWorker1`, `ScreamWorker2`, `snd_stream_parsing_thread`, `snd_stream_reader_thread`).

### Verificacion final de Fase 29

- Auditorias `@arquitecto`: `ses_d4007e8b6ffegvJe92qdvZDSTm` (diseno Bloques A..D), `ses_d3f3469e6ffeDqaFEIkYG3W7YE` (paquete `(3) A` y sonda `(3) B`) y `ses_d3eb7cb7effe41YMHOmUQzav76` (causa raiz de `WASAPI underruns` y plan de 3 ejes).
- Puertas de cierre (`p29_close_*`): `RESIDUAL_HITS=0`, `cargo test --workspace` `146/146` (`11+82+16+37`, 0 fallos, 0 warnings), Debug Gates 1..4 con `VK_LOADER_LAYERS_DISABLE=~implicit~` en `EXIT=0` (`Validation: ON`, `INT41/INT42: OK`, `undrained_drops=(0,0,0)`, `snap_miss=(0,0)`, `fallbacks=0`, `validation_msgs=0`), Release build 0 warnings, Release 160 s Pass 1 (`p29_close_rel_160s_pass1.log`, `EXIT=0`, `YVKC=38.11 MiB`, `flips=6216`, `frames=7534`, `bcn_native=1582`, `WASAPI drops=0`, `underruns=1`, `fallbacks=0`, `validation_msgs=0`), Release 160 s Pass 2 caliente (`p29_close_rel_160s_pass2.log`, `EXIT=0`, `YVKC=38.11 MiB`, `VFS unique=6421` / 6.35 GB, `flips=8280`, `frames=7807`, `swaps=7277`, `pm4_draws_vk=269185` [+10.7%], `z_only=116878`, `ind_vk=18420` [+39.9%], `ind_miss=3700`, `pm4_dispatches_vk=602966` [+7.3%], `tsharp_uploads=12839` [-71.1%], `bcn_native=254`, `undrained_drops=(789684, 229527, 0)`, `WASAPI drops=0`, `underruns=5` [-86.1%], `fallbacks=0`, `snap_miss=(0,0)`, `cap_drops=(0,0)`, `CB0 unique_rgb=896`, `max_rgba=(255,255,255,255)`, `validation_msgs=0`) y validacion extendida 240 s (`p29_rel_240s_audio3axes.log`, `EXIT=0`, `WASAPI drops=0`, `underruns=4`, `SONDA_AUDIO_LOCK=0`).

## [pre-v0.29] - 2026-12-28

Vigesimo noveno corte (cierre completo de Fase 28, `BLK-096`): ejecucion GPU real de `IT_DRAW_INDIRECT` (`0x24`) y `IT_DRAW_INDEX_INDIRECT` (`0x25`) con micro-compute sanitizador anti-TDR `kIndirectDrawSanitizeSpv`, enlace de index buffers desde `ssbo_buffer_cache_` con `VK_BUFFER_USAGE_INDEX_BUFFER_BIT`, `PM4_GDS_OP_MEM_COPY = 7` (`DMA_DATA` MEM->MEM), resolucion de Compute SSBO `kind == 2`/`4`, 1024 slots por frame y clamp de `vkCmdDrawIndexed` ampliado a 262144; pases Null-PS Z-only (`ps_pgm == 0`) en Dynamic Rendering de 1 etapa sobre `0x5002870000` y ampliacion de `guest_gfx_cache_`/`guest_cs_cache_` a 512; carga nativa Vulkan `BC6H` (`0xB3`/`0xB4`), `BC7` y `BCn` via `textureCompressionBC`, `Rdna2ImageDesc::detile_bcn_blocks` respetando `mip0_byte_offset` y `VkComponentMapping` desde `dst_sel` sobre `hd_tex_cache_` (64 entradas / 256 MiB); corte de drenaje al primer `FLIP <= cutoff` (`.find()`), presupuestos de lote moderados (`384/1024/192/1`) y `kMaxCb0Surfaces=768`; mantenimiento de `LIFTER_ABI_VERSION=31` (`abi=0xd6a05775919bd395`), 141/141 tests Rust en verde, 4 puertas Debug secuenciales con `Validation: ON` y `validation_msgs=0`, Release 0 warnings, salto en Release 160 s caliente a `pm4_draws_vk=243130` (+125.8%), `z_only=105580`, `ind_vk=13170`, `undrained_drops.disp` reducido -59.2% (`1639724 -> 668201`), `WASAPI drops=0`, `snap_miss=(0,0)`, `cap_drops=(0,0)` y aislamiento exacto de shaders 3D/compositor para Fase 29.

### Draws indirectos `0x24`/`0x25`, Null-PS Z-only y `BC6H`/`BC7` nativo (`BLK-096`)

- `rust/hle/src/pm4.rs` y `rust/ffi/src/lib.rs`: decodificacion completa de `IT_DRAW_INDIRECT` (`0x24`) y `IT_DRAW_INDEX_INDIRECT` (`0x25`) con `index_base`/`index_buffer_size`, `PM4_GDS_OP_MEM_COPY = 7` (`src_mem_va`), `resolve_cs_sub_srt_slot` (`yotei_runtime_resolve_cs_ssbo_slot`), `Rdna2ImageDesc::detile_bcn_blocks` respetando `mip0_byte_offset`, FFI `YoteiTSharpBcnInfo`/`yotei_runtime_copy_srt_bytes_tsharp_bcn`/`yotei_runtime_peek_srt_bytes_tsharp_format`, corte al primer `FLIP <= cutoff` (`.find()`) y 2 tests unitarios nuevos (`fase28_draw_indirect_0x24_0x25_null_ps_and_dma_mem_copy`, `fase28_detile_bcn_blocks_bc6h_and_bc7_mip0`).
- `cpp/gpu-vk/vk_context.{hpp,cpp}`, `cpp/gpu-vk/vk_cb_format.hpp` y `cpp/gpu-vk/vk_lifted_pipeline.cpp`: habilitacion de `textureCompressionBC`, helpers `BC6H`/`BC7`/`BCn` + `decode_tsharp_dst_sel_to_vk_swizzle`, Dynamic Rendering 1-etapa Null-PS (`vs_addr >= 0x10000 && ps_addr == 0`, `has_depth_att`) y ampliacion de `guest_gfx_cache_`/`guest_cs_cache_` de 256 a 512.
- `cpp/gpu-vk/vk_swapchain.{hpp,cpp}` y `cpp/main.cpp`: `VK_BUFFER_USAGE_INDEX_BUFFER_BIT` + barreras de indice en `ssbo_buffer_cache_`, `use_ssbo_index`, micro-compute sanitizador `kIndirectDrawSanitizeSpv`, ejecucion de `PM4_GDS_OP_MEM_COPY = 7`, 1024 slots/frame, clamp de `vkCmdDrawIndexed` a 262144, subida nativa Vulkan `BCn` en `hd_tex_cache_` (64 entradas / 256 MiB) con fallback CPU, presupuestos de lote `384/1024/192/1` (`kMaxBatchBcn=1`) y `kMaxCb0Surfaces=768`.

### Verificacion y frontera aislada para Fase 29

- Auditorias `@arquitecto`: `ses_d42015befffeTLifjfkQtHGU1n` (mapeo inicial Fase 28) y `ses_d4131cf39ffe4N5JT017YzMalh` (diagnostico parcial de backlog/corte `FLIP`/`cb0_surfaces`/presupuestos).
- Verificacion final (`p28_final_*` / `p28_close_*`): `RESIDUAL_HITS=0`, `cargo test --workspace` `141/141` (`11+79+16+35`, 0 fallos, 0 warnings), Debug Gates 1..4 con `VK_LOADER_LAYERS_DISABLE=~implicit~` en `EXIT=0` (`Validation: ON`, `INT41/INT42: OK`, `snap_miss=(0,0)`, `undrained_drops=(0,0,0)`, `validation_msgs=0`), Release build 0 warnings, Release 160 s Pass 1 (`p28_close_rel_160s_pass1.log`, `EXIT=0`, `flips=6043`, `frames=7458`, `pm4_dispatches_vk=614968`, `bcn_native=429`, `WASAPI drops=0`, `underruns=1`, `validation_msgs=0`) y Release 160 s Pass 2 caliente (`p28_close_rel_160s_pass2.log`, `EXIT=0`, `VFS unique=6422` / 6.36 GB, `flips=8029`, `frames=7430`, `swaps=6957`, `cb0_surfaces=522`, `ds_surfaces=8`, `pm4_draws_vk=243130` [+125.8%], `z_only=105580`, `ds_conv=34623`, `ind_vk=13170`, `ind_ssbo=11256`, `ind_miss=5700`, `pm4_dispatches_vk=562103` [+30.4%], `undrained_drops=(709433, 668201, 45604)` [-59.2% compute], `bcn_native=145`, `WASAPI drops=0`, `underruns=36`, `snap_miss=(0,0)`, `cap_drops=(0,0)`, `fallos=0`, `unjoined=0`, `validation_msgs=0`).
- Diagnostico dirigido sobre `VideoOut` (`p28_vport_menu`): descartado fallo de `PA_CL_VPORT`/4K en `ps=0x80003f9b00` (`0x5005160000`/`0x5007190000`); aislados para Fase 29 (`rust/shader-lifter/`, `LIFTER_ABI_VERSION=32`) el mosaico en `(0,0)` de `cs=0x800036ed00` (`480x270x1` sobre `uav2=0x5000860000`), los 4 pares G-Buffer 3D sobre `cb0_va=0x5052bd0000`/`MRT3=0x5000860000` (`vs=0x803fa57100`/`0x803f5a2500`/`0x803fad8400`/`0x803fae4800`), la no-sobreescritura parcial de `ps=0x80003b0a00` sobre `0x5000860000`, el coste `mem_ops`/draws para devolver `WASAPI underruns < 15` en 3D pesado y el stub limpio de `libSceNpUniversalDataSystem::YE4dbtbz6OE`.

## [pre-v0.28] - 2026-12-28

Vigesimo octavo corte (cierre completo de Fase 27): detile exacto de `mip 0` en cadenas GFX10/PS5 (`Rdna2ImageDesc::mip0_byte_offset`), preservacion de alfa real en `BC1`/`BC2`/`BC3`/`BC7`, snapshot compacto de vertices `VS_SRT` (256 slots / 8 MiB) con ventana ISA `+4096 B` post-`catalog_size` y bypass de `staged_ro_ssbo_map`, sincronizacion de drenaje PM4 y presentacion Ruta 1B mediante `IT_NOP` `"FLIP"` + `flip_fb_va` y lotes offscreen (`!present_commit`), 4K selectivo en superficies presentables con intermedias 1080p + escalado proporcional de viewport/scissor + LRU de profundidad (`evict_one_lru_depth_surface`), `BLK-093`..`BLK-095` resueltos, texto UI SDF e iconos `BC3` en 4K nitidos y legibles (`G:\Ghost of Yotei\phase21_cb0_capture.png`), `139/139` tests Rust en verde, 4 puertas Debug secuenciales con `Validation: ON` y `validation_msgs=0`, Release 0 warnings y Release 160 s caliente con `WASAPI drops=0` y `underruns=9`.

### Detile UI SDF `mip 0`, alfa `BCn` y snapshot `VS_SRT` (`BLK-093`)

- `rust/ffi/src/lib.rs`: extension de la ventana ISA en `+4096 B` tras `catalog_size` para preservar la tabla constante PC-relativa `[0,1,2,0,2,3]` en `+0x230..+0x248` (`vs=0x80003f9700`), y exportacion FFI de viewport/scissor, `flip_reached`/`flip_fb_va` y `copy_draw_vs_srt_vb_snapshot`.
- `rust/hle/src/pm4.rs`: implementacion de `Rdna2ImageDesc::mip0_byte_offset` para texturas GFX10/PS5 con `max_mip > 0` (`dw5[7:4]`, donde `mip_tail..mip1` preceden a `mip 0` en bloques de `geom.block_bytes`) en `decode_to_rgba8` (`BCn` y sin comprimir) y `quick_raw_hash`; preservacion del canal alfa real en `BC1`/`BC2`/`BC3`/`BC7` eliminando el recuadro blanco por color-bleed; pool compacto `PM4_VS_SRT_VB_POOL_LEN=256` (8 MiB) acotado a draws no-indexados (`count >= 6`, `vs_srt_ptr >= 0x10000`) con prioridad en `dw_off=84`; y tests unitarios `fase27_ps_detile_geom_standard4kb_1bpp_bijection_and_multitile` y `fase27_flip_marker_cutoff_viewport_scissor_and_vs_srt_vb_snap`.
- `cpp/gpu-vk/vk_swapchain.cpp` y `cpp/main.cpp`: bypass de `staged_ro_ssbo_map` para payloads `snap_bytes` submit-time y enlace de `batch_draw_vs_srt_vb_flat` al `ssbo_slot` read-only.

### Sincronizacion de presentacion Ruta 1B y audio WASAPI (`BLK-094`)

- `rust/hle/src/agc.rs` y `rust/hle/src/pm4.rs`: emision de marcador `IT_NOP` `"FLIP"` (`0x464C_4950`) con `flip_fb_va` (lo, hi) y fallback compacto de 2 dwords en `hle_agc_set_flip` preservando `maybe_schedule_vsync_pacing`; avance de `compute_drain_batch_cutoff` al ultimo `FLIP <= cutoff` cuando hay backlog.
- `cpp/gpu-vk/vk_swapchain.{hpp,cpp}` y `cpp/main.cpp`: ejecucion offscreen sin adquirir/presentar swapchain en lotes intermedios (`!present_commit`), presentacion Ruta 1B y captura `CB0` alineadas a `frame.flip_fb_va`, heartbeat cada 100 ms y restauracion de `Sleep(1)` bajo `pm4_batch_has_more` bajando `WASAPI underruns` a `9` en Release 160 s caliente.

### Viewport 4K selectivo, escalado proporcional y LRU de profundidad (`BLK-095`)

- `rust/hle/src/pm4.rs`, `cpp/gpu-vk/vk_swapchain.{hpp,cpp}` y `cpp/main.cpp`: captura de `pa_vport0`/`pa_scissor0` (`REG_PA_SC_VPORT_SCISSOR_0_TL_OBERON`), 4K selectivo (`3840x2160`) para superficies presentables (`VideoOut`, `active_preferred_cb0_va_`, `flip_fb_va`) manteniendo intermedias/depth en `1920x1080`, escalado proporcional de viewport/scissor preservando `vport_y_flip` (`CCW` + `-H`) y eviccion LRU `evict_one_lru_depth_surface` en `ensure_depth_surface`.
- Verificacion final (`p27_final_*`): `RESIDUAL_HITS=0`, `cargo test --workspace` `139/139` (`11+77+16+35`, 0 fallos, 0 warnings), Debug Gates 1..4 con `VK_LOADER_LAYERS_DISABLE=~implicit~` en `EXIT=0` (`Validation: ON`, `INT41/INT42: OK`, `snap_miss=(0,0)`, `undrained_drops=(0,0,0)`, `validation_msgs=0`), Release build 0 warnings, Release 160 s calentamiento (`EXIT=0`, `WASAPI drops=0`, `underruns=12`, `flips=5907`) y Release 160 s caliente (`p27_final_rel_160s_warm.log`, `EXIT=0`, `VFS unique=6402` / 6.31 GB, `flips=8267`, `frames=6423`, `swaps=6148`, `pm4_draws_vk=107653`, `pm4_dispatches_vk=431160`, `guest_pipes=122/122+cs=165/165`, `WASAPI drops=0`, `underruns=9`, `snap_miss=(0,0)`, `fallos=0`, `unjoined=0`, `validation_msgs=0`, captura `CB0` `3840x2160` en `va=0x5007190000` con `unique_rgb=901`, `non_dominant=5.77453%` y `bright_bbox=(1369, 624, 2469, 1519)`).

## [pre-v0.27] - 2026-12-27

Vigesimo septimo corte (cierre completo de Fase 26: Bloques 1, 2 y 3): LRU seguro en `cb0_surface_cache_` (techo 512), cache SSBO GPU persistente (`ssbo_buffer_cache_` 512) con sanitizador compute `kIndirectSanitizeSpv` y esperas bombeadas anti-hang, evolucion del shader lifter a `LIFTER_ABI_VERSION=31` (`abi=0xd6a05775919bd395`), resolucion submit-time de snapshots SRT en `vs=0x80003f9700`, muestreo nativo directo de `Cb0Surface` y cache GPU HD (`hd_tex_cache_` hasta `2048x2048`), `BLK-084`..`BLK-092` resueltos, salto visual en `CB0` de `unique_rgb=3` a `33173` (`non_dominant=53.65%`) con iconos UI nitidos, texto fino y primeros poligonos 3D visibles en vivo, `137/137` tests Rust en verde, 4 puertas Debug secuenciales con `Validation: ON` y `validation_msgs=0`, Release 0 warnings y Release 160 s con `WASAPI drops=0` y `snap_miss=(0,0)`.

### Bloque 1 — LRU `cb0_surface_cache_` 512, `LIFTER_ABI_VERSION=25` y diagnostico `CB0`/`ind_miss` (`BLK-084`..`BLK-086`)

- `cpp/gpu-vk/vk_swapchain.{hpp,cpp}` y `cpp/main.cpp`: ampliacion de `cb0_surface_cache_` a 512 entradas con eviccion LRU segura (`evict_one_lru_cb0_surface`) protegiendo `VideoOut` y superficies activas; alineacion entre presentacion Ruta 1B y `capture_last_cb0_to_png` (`va=0x...`); `COPY_GDS_TO_MEM` multi-slot hasta 1024 B y drenaje de cursores PM4 al cierre de video.
- `rust/shader-lifter/src/` (`LIFTER_ABI_VERSION=25`): soporte `MUBUF` `LoadFormat`/`StoreFormat`/`LoadUbyte..Sshort` con acarreo byte->dword, `AtomicAdd` respetando `glc`, `MIMG SampleD`/`SampleCLz` y `DS 0xB0`/`0xB1`.
- `rust/hle/src/pm4.rs`: correccion de herencia espuria de `ps_srt_ptr`, preservacion de `ps_ud` inline y aislamiento del productor real de `ind_miss` en `CS -> V# SSBO`.

### Bloque 2 — Cache SSBO persistente, multi-`V#` (`ABI v27`) y fixes anti-hang (`BLK-087`..`BLK-088`)

- `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`: cache `ssbo_buffer_cache_` por VA (techo 512, `Set 0 binding 7[0..7]`, `MEM_FILL`/`MEM_WRITE`/`COPY_GDS_TO_MEM`), micro-compute sanitizador `kIndirectSanitizeSpv` (`cap=262144`, `cz<=64`) con `indirect_eligible`, y esperas bombeadas `wait_fence_pumped`/`acquire_next_image_pumped` eliminando bloqueos `UINT64_MAX`.
- `rust/hle/src/agc.rs`, `rust/shader-lifter/` y `cpp/main.cpp`: pacing VSync post-`emit_pm4_or_expand`, `GFX_USER_DATA_REG_COUNT=32`, `SMEM` 8 KiB, soporte multi-`V#` / fetch-table / 16 slots `ps_ud` indirecto, y `SsboAtomicOp::Inc`/`Dec` reescritos con CAS acotado a 64 iteraciones (`LIFTER_ABI_VERSION=27`).

### Bloque 3 — `LIFTER_ABI_VERSION=31`, snapshot submit-time VS, muestreo nativo `CB0` y cache GPU HD (`BLK-089`..`BLK-092`)

- `BLK-089` (`ABI v29`, auditoria `@arquitecto` `ses_d4aa2e00fffeWRbixPDRTxSZNy`): aislamiento de `V#` read-only de Vertex en staging 16 MiB/frame evitando thrashing SSBO (`512/512 -> 246/512`), `kRdna2IndexBufferBytes` ampliado a 2 MiB, `s106`/`s107` no-bool en `MovB64`/`Sop2` y `s_buffer_load*` indirecto de Vertex via `binding 7`.
- `BLK-090` (`ABI v30`): inicializacion de `vgpr[5]` con `VertexIndex`, ajuste `inline_ud >= 2` en Fragment y captura al submit de CBVs efimeros `PS_IND`/`VS_SRT` (`PM4_VS_SRT_SNAP_KEY`) con salto de `T#` de 8 dwords y prioridad de `sub_ptr` de 64 bits.
- `BLK-091` (`ABI v31`, `abi=0xd6a05775919bd395`): fix de swap `MUBUF 0x0E`/`0x0F` y `0x1E`/`0x1F`, soporte de `v_mul_hi_u32`, `v_cvt_f32_ubyte0..3`, `s_getpc_b64` + `s_addc_u32` + tabla constante PC-relativa `MUBUF`, `omod` SDWA y `DPP` hacia `OpDPdx`/`OpDPdy`; resolucion submit-time en `yotei_runtime_resolve_vs_ssbo_slot` eliminando `slots=[]` en `vs=0x80003f9700`.
- `BLK-092`: muestreo nativo directo de `Cb0Surface::view` en `Set 0 binding 1` (`VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL`) con seguimiento `rdna2_slot_has_custom_tex2d_`, cache GPU HD persistente `hd_tex_cache_` (`RGBA8` hasta `2048x2048`, max 16 entradas / 128 MiB), fast-paths 1:1 `R8`/`BCn`, `Rdna2ImageDesc::quick_raw_hash` (1024 muestras) y FFI `yotei_runtime_hash_srt_bytes_tsharp`.
- Verificacion final (`p26_close_*`): `RESIDUAL_HITS=0`, `git ls-files` limpio (144 archivos), `cargo test --workspace` `137/137` (`11+75+16+35`, 0 warnings), Debug Gates 1..4 con `VK_LOADER_LAYERS_DISABLE=~implicit~` en `EXIT=0` (`Validation: ON`, `INT41/INT42: OK`, `snap_miss=(0,0)`, `undrained_drops=(0,0,0)`, `validation_msgs=0`), Release build 0 warnings, y Release final 160 s (`p26_close_rel_160s.log`, `EXIT=0`) con `flips=5950`, `frames=5654`, `VFS unique=6386` (6.30 GB, `writes_rejected=0`), `WASAPI drops=0`, `underruns=19`, `pm4_draws_vk=98160`, `pm4_dispatches_vk=564909` (`ind_ssbo=9422`, `ind_miss=6374`), `ssbo_cache=(bufs=246, mem_ops=3808)`, `guest_pipes=115/115+cs=227/227`, `fallos=0`, `unjoined=0`, `validation_msgs=0` y captura `CB0` `va=0x5007190000` en `unique_rgb=33173` (`non_dominant=53.65%`, `max_rgba=(234,226,205,255)`).

## [pre-v0.26] - 2026-12-25

Vigesimo sexto corte (cierre completo de Fase 25): materializacion real de Depth/Stencil Vulkan con `LIFTER_ABI_VERSION=24` (`abi=0xfd1e998f6932ac8c`), aceleracion en RAM `TLS-GS` y correcciones de ABI PS5 que permiten cruzar `CSwReqWarp` (`pending=Some(0)`), carga de `6418` archivos unicos (`6.41 GB`), audio de menu en tiempo real (`AudioOut2 nonzero=17361`, `WASAPI drops=0`, `underruns=2`), vendoring endurecido de `LibAtrac9` en `third_party/libatrac9/`, endurecimiento VEH (`demand-commit`, `unmap_range` parcial e `int 0x41` retail), refactor split-lock de VFS, skip PM4 durante video y copia atomica de snapshots de draw dentro de `yotei_runtime_pm4_drain_batch` (`snap_miss=(disp=0,draw=0)`), `126/126` tests Rust en verde, 4 puertas Debug secuenciales con `Validation: ON` y `validation_msgs=0`, y Release 120 s con `flips=5023` y `guest_blits=3040`.

### GPU Vulkan, Depth/Stencil y `LIFTER_ABI_VERSION=24`

- `rust/shader-lifter/src/{cache_key,ir,lib,spirv_emit}.rs`: soporte de `FragDepth` y bump a `LIFTER_ABI_VERSION=24` (`abi=0xfd1e998f6932ac8c`), con `30` tests validados con `spirv-val.exe --target-env vulkan1.3`.
- `cpp/gpu-vk/vk_cb_format.hpp`, `cpp/gpu-vk/vk_lifted_pipeline.{hpp,cpp}` y `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`: cache de superficies Depth/Stencil (`depth_surface_cache_`, cap `64`), pases `z_only`, conversion `ds_conv` a `RGBA16_SFLOAT`+`STORAGE`, estado dinamico de stencil, reversed-Z (`db_depth_clear=0.0f`), sincronizacion por `global_gpu_write_gen_` y `vmaFlushAllocation` acotado al rango alineado a `non_coherent_atom_size_`.
- `rust/hle/src/pm4.rs`, `rust/ffi/src/lib.rs` y `cpp/main.cpp`: soporte de `DRAW_INDEX_2`/`DRAW_INDEX_OFFSET_2`, `shader_code_sizes` sin truncado y pools PM4 sobre `VecDeque`.

### Cruce de `CSwReqWarp`, `LibAtrac9` endurecido y estabilidad VEH

- `BLK-078`..`BLK-080`: correccion de layouts PS5 en `libScePad`, `SceProcParam`/`SceLibcParam`, `libc.prx` `DT_INIT`, `write_orbis_stat`, `PlayGo`, `SaveDataDialog`, `NpUniversalDataSystem`, `AudioOut2` FIFO, `try_fast_path_agc` y validacion de rangos escribibles en funciones HLE de usuario, sistema y `libc`.
- `third_party/libatrac9/` y `CMakeLists.txt`: vendoring local de `LibAtrac9` (MIT, 28 archivos `.c`/`.h` + `LICENSE`) con comprobaciones estrictas de limites (`InitBitReaderCxtBounded`, `DecodeBounded`, clamps en decodificacion) y `scratch_in_buf` +16 B en `cpp/audio/atrac9_host_decoder.{hpp,cpp}`, eliminando los crashes `0xC0000409`/`0xC0000374`.
- `BLK-081` y `BLK-082`: eliminacion de la carrera concurrente de `demand-commit`, `GuestAllocator::unmap_range` parcial con `MEM_DECOMMIT`, emulacion fiel de `int 0x41` en modo PS5 retail manteniendo `int 0x42` como fallo fatal, aceleracion `TLS-GS` en RAM (`patch_fs_zero_loads`, `FS: emuladas=0`) y guardia anti-UAF en apagado.

### VFS split-lock, PM4 atomico y verificacion (`BLK-083`)

- Refactor split-lock de VFS (`VfsShared`, `VfsPathTracker`, cache de metadatos solo lectura, `AprRegistry`, `Vfs*Job`) en `rust/hle/src/{vfs,sync,libc,kernel}.rs`, limpieza de `aio_complete_read` muerto y correccion de `SCE_KERNEL_ERROR_ENOENT`.
- `min_live_op_seq`, `advance_all_drained_to_latest()` y `copy_draw_snapshot_all()` en `rust/hle/src/pm4.rs`; copia atomica de snapshots de draw dentro de `yotei_runtime_pm4_drain_batch` (eliminando `yotei_runtime_pm4_copy_draw_snapshots_batch`), filtro `op_seq < pm4.min_live_op_seq`, skip PM4 durante `has_valid_video_rgba && !has_valid_guest_rgba` y throttle `pm4_has_more_streak` en `cpp/main.cpp`.
- `scripts/build.cmd` mantiene passthrough portable de `YOTEI_CACHE_DIR` sin ruta personal hardcodeada a `G:\Ghost of Yotei`; el enrutado al SSD para `pipelines.vkcache` (`38,713,893` B) se configura via `local_config.toml` o variable de entorno.
- Verificacion (`p25_fix2_*`): `cargo test --workspace` `126/126` (`9+71+16+30`, `0` warnings); Debug Gates 1..4 con `VK_LOADER_LAYERS_DISABLE=~implicit~` en `EXIT=0` (`Validation: ON`, `INT41/INT42: OK`, `snap_miss=(disp=0,draw=0)`, `undrained_drops=(0,0,0)`, `validation_msgs=0`); Release build en `EXIT=0` (`0` warnings, `3,767,296` B); Release 120 s (`p25_fix2_rel_120.log`, `EXIT=0`) con `flips=5023` (`VideoOut flips=7670`), `guest_blits=3040`, `cb0_blits=1955`, `cb0_surfaces=256`, `ds_surfaces=9`, `VFS opens_ok=14913 unique=6418 not_found=1 writes_rejected=0` (`6410396135` B), `Videodec2 frames_decoded=582` (`1920x1080`), `AudioOut2 nonzero=17361` (`peak=0.533`, `rms=0.004`, `at9_sf_ok=89707`, `at9_sf_fail=21468`), `WASAPI drops=0 underruns=2`, `pm4_draws_vk=68626` (`z_only=28616`, `ds_conv=18736`, `idx=21381`), `pm4_dispatches_vk=240471` (`ind_vk=11304`, `ind_miss=3442`), `guest_pipes=122/122+cs=168/168`, `snap_miss=(disp=0,draw=0)`, `HLE fallbacks=2` (`libSceNpUniversalDataSystem::YE4dbtbz6OE`), `fallos=0`, `unjoined=0`, `int41_traps=0`, `validation_msgs=0` y `RESIDUAL_HITS=0`.

## [pre-v0.25] - 2026-12-24

Vigesimo quinto corte (cierre completo de Fase 24): diagnostico causal por evento `op_seq` del frame final `CB0` saturado en `~0.998`, registro Oberon `REG_DB_DEPTH_SIZE_XY_OBERON = 0xA007` (`3840x2160`) con guarda `zvalid`, drenado atomico FFI PM4 `yotei_runtime_pm4_drain_batch`, eliminacion confirmada de la saturacion blanca `~0.998` mediante crop `T#` (`req_w`/`req_h`) y clear completo `vkCmdClearColorImage` en `res_changed`, `LIFTER_ABI_VERSION=23` (`abi=0x82a3d523e1a7acc0`) con `MIMG 0x37/0x24/0x4f/0x1f` y `DS 0xdf` validados con `spirv-val.exe`, auditoria `WASAPI drops` sin contencion de lock, `114/114` tests Rust en verde, 4 puertas Debug secuenciales con `Validation: ON` y `validation_msgs=0`, y Release 120 s sin traza con `577` flips.

### Bloque 1 — Diagnostico `op_seq`, depth Oberon `0xA007` y drenado atomico PM4 (`c2f2cfe`)

- Diagnostico causal completo por readback `op_seq`: se aislo la saturacion blanca uniforme `[0.997559..0.999023]` en `phase21_cb0_capture.png` (aliasing `T# 960x540` sobre `1920x1080` con `G=65024` filtrandose hacia bloom y `LOAD_OP_CLEAR` parcial en `res_changed`).
- `BLK-074`: `rust/hle/src/pm4.rs` incorpora `REG_DB_DEPTH_SIZE_XY_OBERON = 0xA007` con precedencia sobre `0xA00F`, confirmando dimensiones reales de depth `3840x2160`, y agrega guarda `zvalid` en `record_draw`.
- `BLK-075`: nuevo drenado atomico FFI `yotei_runtime_pm4_drain_batch` (`rust/ffi/src/lib.rs`) bajo un unico `dispatcher.lock()` con `compute_drain_batch_cutoff()` (`cutoff_op_seq`, `has_more`) y guarda `checked_mul` / `isize::MAX`, integrado en `cpp/main.cpp` (`128/256/128`) preservando las 4 funciones FFI heredadas y corrigiendo offsets SH en tests.

### Bloque 2 — Eliminacion de saturacion `~0.998`, opcodes `MIMG`/`DS` ABI v23 y auditoria WASAPI

- `BLK-076`: `cpp/gpu-vk/vk_swapchain.{hpp,cpp}` y `cpp/main.cpp` introducen `TexSlotBind::req_w`/`req_h` (clamp a `1920x1080` cuando `use_exact_srt`), llave de cache `rdna2_tex_cached_src_{w,h}_` (invalidada en reset, upload, clear y retiro), recorte de `blit_r.srcOffsets[1]`, acotado post-dispatch `UAV2D` `active_w/h` por `d.uav_widths/heights[u]` y clear de imagen completa via `vkCmdClearColorImage` con barreras `synchronization2` y `LOAD_OP_LOAD` en `res_changed`. Captura `phase21_cb0_capture.png` A/B: pasa de `unique_rgb=1`, `dom_rgb=(255,255,255)`, `min_lin=0.997559`, `max_lin=0.999023` (`sha1=67b7bf8031f7`) a `unique_rgb=3`, `dom_rgb=(2,2,2)`, `non_dominant=96851 [4.67067%]`, `min_lin=-0.000691891`, `max_lin=0.000531197` (`sha1=5796dd10d28d`).
- `BLK-077`: `LIFTER_ABI_VERSION=22->23` (`abi=0x82a3d523e1a7acc0`) en `rust/shader-lifter/src/{rdna2_decode,ir,spirv_emit,cache_key,lib}.rs` con soporte para `MIMG 0x37` (`IMAGE_SAMPLE_LZ_O`, offset `int6` empaquetado), `0x24` (`IMAGE_SAMPLE_L`, LOD explicito), `0x4f` (`IMAGE_GATHER4_C_LZ`), `0x1f` (`IMAGE_ATOMIC_FMAX`, no-op seguro sin `VK_EXT_shader_atomic_float`) y `DS 0xdf` (`DS_WRITE_B128`, 4 `LdsWriteU32`), mas 2 tests unitarios nuevos validados con `spirv-val.exe --target-env vulkan1.3`.
- Auditoria `WASAPI drops`: sin contencion de lock entre `yotei_runtime_pm4_drain_batch` y `WasapiAudioOut` (`ring_mutex_` y `AudioOut2Shared` no comparten `dispatcher.lock()`); el aumento a `drops=40256` en 120 s coincide con aceleracion del invitado de `+19..25%` (`total_global=12748882 -> 15165005`, `flips=463 -> 577`, `pushed=3632128 -> 4307456`, `underruns=1138 -> 799`) superando en rafagas el ring de `600 ms`.
- Verificacion: `cargo test --workspace` `114/114` (`9+60+16+29`, `0` warnings); 4 puertas Debug secuenciales con `VK_LOADER_LAYERS_DISABLE=~implicit~` en exit `0` (`Validation: ON`, `[SelfCheck] cb_format=OK`, `validation_msgs=0`, Gate 4 caliente `YVKC hit: 3834312 bytes`, `frames=714`, `guest_pipes=24/24+cs=87/87`, `undrained_drops=(0,0,0)`, `snap_miss=(0,0)`, `cap_drops=(0,0)`, `at9_sf_ok=252`, `at9_sf_fail=0`); Release build exit `0` (`0` warnings); Release 120 s sin traza (`frames=11795`, `flips=577`, `cb0_blits=9539`, `cb0_surfaces=117`, `pm4_draws_vk=12494`, `pm4_dispatches_vk=86306 [ind_vk=10762, ind_miss=2308]`, `guest_pipes=24/24+cs=95/95 hits=103874`, `gds_vk=(fill=2820, copy=10185)`, `uav_writes=73029`, `chain_hits=139638`, `dbOlWdppb4o=15385`, `AudioOut2 peak=0.533 at9_sf_ok=4644 at9_sf_fail=769`, `WASAPI drops=40256 underruns=799`, `undrained_drops=(0,0,0)`, `snap_miss=(0,0)`, `cap_drops=(0,0)`, `fallbacks=0`, `writes_rejected=0`, `validation_msgs=0`). `RESIDUAL_HITS=0` para `[SONDA`.

## [pre-v0.24] - 2026-12-24

Vigesimo cuarto corte (cierre completo de Fase 23): formatos reales RDNA2 / HDR `FP16` por MRT con `LIFTER_ABI_VERSION=22` (`abi=0x7881d0e6f7692661`, `:uav2d-fmt-unk`), intercalado cronologico real `draw <-> dispatch <-> gds` por `op_seq` (`26` transiciones `CS <-> GFX` por frame), `CB_BLEND0..7_CONTROL` independiente por MRT, correccion de `libSceAgc::dbOlWdppb4o` restaurando `DB_Z_INFO` real (`zvalid=1`), `109/109` tests Rust en verde, 4 puertas Debug secuenciales con `Validation: ON` y `validation_msgs=0`, y Release 120 s sin traza con `WASAPI drops=0`, `peak=0.533`, `snap_miss=(0,0)`, `undrained_drops=(0,0,0)` y `cap_drops=(0,0)`.

### Bloque 1 — Formatos reales RDNA2 / HDR `FP16` por MRT (`518922f`)

- `LIFTER_ABI_VERSION=21->22` (`abi=0x7881d0e6f7692661`, `:uav2d-fmt-unk`): `binding 3` (`image2D[8]`) emite `IMAGE_FORMAT_UNKNOWN` con `CAPABILITY_STORAGE_IMAGE_WRITE_WITHOUT_FORMAT = 56` y `shaderStorageImageWriteWithoutFormat = VK_TRUE` en `vk_context.cpp`.
- Nuevo header `cpp/gpu-vk/vk_cb_format.hpp` con `CbFormatCaps`, decodificacion `CB_COLORn_INFO`, reticulo monotono `join_surface_vk_format` hacia `VK_FORMAT_R16G16B16A16_SFLOAT`, utilidades `f16`/`ufloat11`/`ufloat10`/`linear_to_srgb_u8` y self-check Debug `run_cb_format_self_check`.
- `GfxKey::color_formats` por MRT activo en Dynamic Rendering, `GuestDrawCmd::cb_vk_formats` como fuente unica, superficies UAV2D-only y banco `rdna2_tex_images_[0..15]` en `VK_FORMAT_R16G16B16A16_SFLOAT`.
- `BLK-071`: cerrados 5 defectos de auditoria `git diff` (`cb_vk_formats`/`effective_bound_mrt_mask`, invalidacion `T#` con centinela `1ULL`, carry `+` en `f32_to_f16`, doble swizzle / rama `already_srgb` en `trace_pending`, `any_finite[3]`) y el cuello de escritura WC en el staging `T#` FP16 (buffer temporal cacheable + `memcpy` unico + `vmaFlushAllocation` acotado, bajando `WASAPI drops` de `2400` a `0` en Release 45 s).

### Bloque 2 — Intercalado `op_seq`, `CB_BLEND0..7_CONTROL` y fix `dbOlWdppb4o`

- `BLK-072`: `hle_agc_build_cx_registers_32` (`libSceAgc::dbOlWdppb4o`) en `rust/hle/src/agc.rs` escribe `0x0191..=0x01B0` (`SPI_PS_INPUT_CNTL_0..31`, `m_data = 0`) en vez de sobreescribir `0xA001..=0xA020` con ceros; eliminada `write_safe_agc_registers` muerta y restaurado `DB_Z_INFO` real (`0xa0000183`/`0x80000183`, `zvalid=1`, `zr/zw=0x5002870000` y `0x50446c0000`, `dbOlWdppb4o=12268` en 120 s). Queda para Fase 24 localizar el registro Oberon de dimensiones `db_width`/`db_height` (`0xA00F` ausente en `AGC_V11_BANK0_REGS`).
- `BLK-073`: propagacion de `op_seq: u64` y `cb_blend_controls: [u32; 8]` en `pm4.rs`, `ffi/src/lib.rs`, `main.cpp`, `vk_lifted_pipeline.{hpp,cpp}` y `vk_swapchain.{hpp,cpp}`; bucle de dos punteros sin asignaciones (`draw <-> dispatch <-> gds`, `flush_gds_until`, `26` transiciones `CS <-> GFX` por frame en `p23_b2_meta`), barreras `synchronization2` perezosas, `normalize_pm4_blend_control` en `GfxKey`, `reset_custom_rdna2_slots()` en `render_frame()`/`render_guest_frame()`, `dup_va` en el sub-bucle de draws de `uav_max_extents` y desambiguacion `op_seq` en trazas/productores.
- Contra-auditoria `git diff` via `@arquitecto`: cerrados los 6 hallazgos (`cs_to_gfx` post-bucle para Ruta 2, `op_seq == 0 -> UINT64_MAX` en `flush_gds_until`, `DRAW_INDIRECT_BIT`/`TRANSFER_WRITE_BIT` en `emit_gds_op` `kind == 2`, guarda `same_event` en `trace_record_producer`, guarda `g_count < drained_gds.size()` y `eff_blend_controls` en `main.cpp`, contrato legado `0x65010504u` y `effective_bound_mrt_mask` en `vk_lifted_pipeline.cpp`, delegacion `cb0_blend_enabled()` y orden de `reset_custom_rdna2_slots()`).
- Verificacion: `cargo test --workspace` `109/109` (`8+58+16+27`, `0` warnings); 4 puertas Debug secuenciales con `VK_LOADER_LAYERS_DISABLE=~implicit~` en exit `0` (`Validation: ON`, `[SelfCheck] cb_format=OK`, `validation_msgs=0`, Gate 4 `frames=720`, `guest_pipes=23/23+cs=87/87`, `at9_sf_ok=246`, `at9_sf_fail=0`); Release build exit `0` (`0` warnings); Release 120 s sin traza (`frames=11478`, `cb0_blits=8973`, `cb0_surfaces=117/256`, `guest_pipes=23/23+cs=95/95 hits=81841`, `gds_vk=(fill=2238, copy=8097)`, `flips=463`, `WASAPI drops=0`, `underruns=1138`, `peak=0.533`, `at9_sf_ok=3969`, `at9_sf_fail=769`, `snap_miss=(0,0)`, `undrained_drops=(0,0,0)`, `cap_drops=(0,0)`, `fallbacks=0`, `writes_rejected=0`, `validation_msgs=0`, `dbOlWdppb4o=12268`). Captura CB0 HDR final (`RGBA16_SFLOAT`): blanco uniforme `unique_rgb=1`, `dom_rgb=(255,255,255)`, `min_lin=0.997559`, `max_lin=0.999023` (con geometria dinamica asomando en vivo tras los logos). `RESIDUAL_HITS=0` para `[SONDA`.

## [pre-v0.23] - 2026-12-24

Vigésimo tercer corte (cierre completo de Fase 22): traza por frame con tabla de productores `CB_COLOR0..7`/`DB_Z`, sonda no-PM4 cerrada y retirada, convivencia real `CB0/MRT`↔UAV con `LIFTER_ABI_VERSION=21` (`abi=0x42520ef70fb02461`), `UAV2D_BLOCKED_CB0` reducido de 196 a 0, `CB0_INH` reducido de 14 a 0, 5 slots `MRT1..3` materializados con `flags=1`, 104/104 tests Rust en verde, 4 puertas Debug secuenciales con validación Vulkan limpia y Release 120 s sin traza con `WASAPI drops=0`, `peak=0.533`, `snap_miss=(0,0)`, `undrained_drops=(0,0,0)`, `cap_drops=(0,0)` y `validation_msgs=0`.

### Bloque 1 — Traza de productores y telemetría (`ad58dee`)

- `BLK-066`: gating unificado de traza draw+dispatch por frame con lote PM4, tabla de productores en RAM desde el frame 1 (`trace_producers.txt` mantenido solo con `YOTEI_TRACE_FRAME=1`), bufferizado por frame para sostener `undrained_drops=(0,0,0)` y contador `cap_drops=(disp=...,draw=...)` sobre `kMaxRdna2SlotsPerFrame=256`.
- `BLK-067` y `BLK-068`: corrección de JSON inválido en `draw_meta`, registro de `CB0_INH` heredado en la tabla de productores e impresión de `prev_shader` en hexadecimal.
- Descarte acotado de la vía draw/dispatch PM4 para `0x5004850000` y 7 VAs hermanas en el alcance de la ventana de traza; restauración del informe truncado de Fase 21 (`docs/phase21_cb0_zero_chain_and_pm4_telemetry_report.md`).

### Bloque 2 — Sonda `2A`, convivencia `CB0/MRT`↔UAV y contra-auditoría

- Sonda `2A` (no-PM4) cerrada y retirada (`RESIDUAL_HITS=0` para `[SONDA` / `SONDA2A`): 0 hits en `DMA_DATA`/`WRITE_DATA`/`COPY_DATA`/`NOBATCH_CS` para las 8 VAs ausentes; `DB_Z_INFO=0x0` queda en `DIAGNÓSTICO PARCIAL` y `ps_8000417e00` (`aw=0`) se confirma fiel al hardware.
- `BLK-069`: `LIFTER_ABI_VERSION=20->21` (`abi=0x42520ef70fb02461`), `color_export_mask` + `active_mrt_mask` (`emit_spirv_from_ir_with_mrt`, `lift_rdna2_stage_with_mrt_mask`, `yotei_runtime_lift_guest_shader_with_mrt`), `bound_mrt_mask`/`render_att_count` en `GfxKey`/`CachedGfxEntry`, `independentBlend = VK_TRUE`, relleno `VK_FORMAT_UNDEFINED`, barreras `COLOR_ATTACHMENT_OPTIMAL <-> GENERAL`, filtrado `tm=0` y no-herencia `CB0_INH` (`14 -> 0`). Resultado en `p22_b2_meta2`: `UAV2D_BLOCKED_CB0=0` (antes 196), 5 slots `MRT1..3` materializados con `flags=1` (`0x5061bd0000`, `0x5061f10000`, `0x5062050000`, `0x506e8f0000`, `0x5070120000`).
- `BLK-070`: correcciones de la contra-auditoría `git diff` vía `@arquitecto`: Opción A lineal `VK_FORMAT_R8G8B8A8_UNORM` en `rt_vci.format`/`offscreen_color_format_` (sin doble codificación sRGB), `initialized=true` y `active_w/h` post-`UAV2D`, `draw_w/h` post-MRT, `return;` ante fallo de `ensure_cb0_surface`, techo `cb0_surface_cache_` de `128u` a `256u`, guarda exacta de `pending_cb0_clear_addr` y fallback `cb0_base` en `pm4.rs`, init CFG de `out_color_vars.values()`, mezcla `active_mrt_mask != 0xFF` en hash de shader, `draw_meta` `aw` checando `cb_color_control` y `need_clear` con `att_need_clear[primary_idx]`.
- Verificación: `cargo test --workspace` `104/104` (`8+54+16+26`, 0 warnings), 4 puertas Debug secuenciales con `VK_LOADER_LAYERS_DISABLE=~implicit~` en exit `0` y `validation_msgs=0`, Release 120 s `meta-only` (`1563` JSON, 0 inválidas, `UAV2D_BLOCKED_CB0=0`, `CB0_INH=0`) y Release 120 s sin traza (`frames=13561`, `cb0_surfaces=117/256`, `guest_pipes=26/26+cs=95/95`, `WASAPI drops=0`, `underruns=839`, `peak=0.533`, `at9_sf_ok=4542`, `fallbacks=0`, `writes_rejected=0`, `validation_msgs=0`). La captura CB0 en `UNORM` lineal resulta `(0,0,0)` por cuantización de valores de Bloque 1 en `{0,1,2}` sRGB (`<= 0.000607` lineal `< 0.5/255`).

## [pre-v0.22] - 2026-12-23

Vigésimo segundo corte: LDS `DS_WRITE2/DS_READ2` y corrección de offsets LDS single de 16 bits (`LIFTER_ABI_VERSION=20`, `abi=0x9bb5eb20980ef911`), telemetría PM4 honesta de `undrained_*_dropped` separada de expulsiones históricas, diagnóstico consolidado `BLK-065` de la cadena `CB_COLOR0`, 100/100 tests Rust, 4 puertas Debug secuenciales y recheck Release 120 s con `WASAPI drops=0`, `peak=0.533`, `snap_miss=(0,0)` y `validation_msgs=0`.

- `BLK-063`: `DS_WRITE2_B32`, `DS_WRITE2ST64_B32`, `DS_READ2_B32`, `DS_READ2ST64_B32`; preservación de offsets single-offset completos de 16 bits y test de regresión `fase21_ds_single_offset_16bit_is_not_truncated`.
- `BLK-064`: `undrained_draws/dispatches/gds` medidos contra cursores de drenaje reales, `cb_blend_constants`, estado `VK_DYNAMIC_STATE_BLEND_CONSTANTS` y filtro SRT-vs-`V#`.
- `BLK-065`: la salida `CB_COLOR0` continúa en `unique_rgb=3`; queda diferida a Fase 22 la instrumentación `CB_COLOR1..7`/`DB_Z`, el gating draw+dispatch conjunto y la convivencia segura `CB0`↔UAV previa al intercalado por `op_seq`.
- Verificación: `100/100` tests (`spirv-val.exe --target-env vulkan1.3`), 4 puertas Debug en exit `0` con validación activa, Release 120 s con `WASAPI drops=0`, `peak=0.533`, `underruns=914`, `guest_pipes=24/24+cs=95/95`, `848` NIDs / `771` handlers.

## [pre-v0.19] - 2026-12-20

Decimonoveno corte: `LIFTER_ABI_VERSION=7` con `OpImageFetch`/`OpImageQuerySizeLod` y `vaddr_y` NSA, ventana SRT de `1024 B` con alineación exacta 1:1 vía `sampled_tex_srt_dwords`, decodificación `BC1`/`BC3`/`BC4`/`BC5`/`BC7` + swizzle `DST_SEL` + formatos HDR GFX10.3, expansión `DI_PT_RECTLIST` con `VK_CULL_MODE_NONE`, salto en `CB0` a `unique_rgb=985` (+339.7%) y `non_dominant=16.14%` (+59.8%) con los 4 cuadrantes activos, audio ATRAC9/WASAPI intacto (`at9_sf_ok=4.631`, `peak=0.533`, `drops=0`) y `80/80` tests Rust en verde (`848` NIDs / `771` handlers, `0` fallbacks, `validation_msgs=0`).

### Shader Lifter RDNA2 -> SPIR-V 1.6 (`rust/shader-lifter/`, `LIFTER_ABI_VERSION=7`)

- Separado `raw_op == 14` (`0x0E`) como `MimgOp::GetResInfo` (restringiendo `MimgOp::Store` a `8..=13`) y decodificado `vaddr_y` desde `offset + 8` cuando `nsa > 0` (`BLK-047`).
- Añadidos `IrOp::FetchTex2DComp -> OpImageFetch` (`ivec2`, `Lod = 0`) e `IrOp::QueryImageSizeComp -> OpImageQuerySizeLod` (`Capability ImageQuery`) sobre `OpImage(sampler2D[slot])`, y exportado `sampled_tex_srt_dwords: [i32; 8]` en `IrModule` -> `YoteiLiftStats` -> `VkLiftedPipeline` (`BLK-047`, `BLK-048`).
- Añadido test `fase18_image_fetch_get_resinfo_nsa_and_srt_offsets_validate` validado con `spirv-val.exe --target-env vulkan1.3`.

### PM4 `T#`, FFI y Vulkan 1.3 (`rust/hle/src/pm4.rs`, `rust/ffi/src/lib.rs`, `cpp/gpu-vk/`, `cpp/main.cpp`)

- Añadidos decodificadores `BC1`/`BC3`/`BC4`/`BC5`/`BC7`, swizzle hardware `apply_rdna2_dst_sel` y formatos HDR GFX10.3 (`RGBA16F` `0x47`, `RG16F` `0x1D`, `R11G11B10F` `0x24`, `R10G10B10A2`, `R32F`, `R16F`) en `Rdna2ImageDesc::decode_to_rgba8`; ampliada la ventana SRT a `1024 B` (256 dwords) con lectura exacta `yotei_runtime_peek_srt_tsharp`/`copy_srt_tsharp_rgba8` por offset SRT (`BLK-048`).
- Añadido seguimiento de `VGT_PRIMITIVE_TYPE` (`0xC242` con respaldo Oberon `0xC003`), expansión `DI_PT_RECTLIST` (`3 -> 6` vértices sobre `VK_PRIMITIVE_TOPOLOGY_TRIANGLE_LIST`) en `VkSwapchain::execute_guest_draw_on_cb0` y `VK_CULL_MODE_NONE` en `VkLiftedPipeline` (`BLK-049`).
- Añadido test unitario `fase18_bcn_dst_sel_rgba16f_exact_srt_and_rectlist`.

### Bloqueos superados, documentación y verificación (`docs/phase18_image_fetch_rectlist_bcn_swizzle_and_srt_report.md`)

- Bloqueos superados: `BLK-047`, `BLK-048` y `BLK-049` en `BLOQUEOS_SUPERADOS.md`.
- Verificación: `80/80` tests Rust (incl. `spirv-val.exe --target-env vulkan1.3`), 4 puertas Debug con `VK_LOADER_LAYERS_DISABLE=~implicit~` en exit code `0` y `validation_msgs=0`, y Release 120 s (`17.650` frames Vulkan, `cb0_blits=14.819`, `cb0_surfaces=54`, `pm4_draws_vk=15.051 [guest=15.051]`, `pm4_dispatches_vk=86.650 [guest=86.650]`, `guest_pipes=22/22+cs=95/95`, `uav_writes=55.265`, `chain_hits=65.873`, `tsharp_uploads=5.584`, `tsharp_cache_hits=47.182`, `phase18_cb0_capture.png`: `unique_rgb=985` [+339.7%], `non_dominant=16.14%` [+59.8%], `AudioOut2 nonzero=3.067`, `peak=0.533`, `at9_sf_ok=4.631`, `WASAPI drops=0`, `libScePad reads=566`).

## [pre-v0.18] - 2026-12-20

Decimoctavo corte: multi-textura real `T#`/`S#` indexada por SRT/SGPR (`LIFTER_ABI_VERSION=6`, `sampler2D[8]` en `Set 0` binding 1), `LocalSize` dinámico desde `compute_num_threads` + `COMPUTE_PGM_RSRC2` (`LocalInvocationId`/`WorkgroupId`), índice `reserved` O(log N) en `GuestRangeCache` preservando `BLK-040`, salto de `uav_writes` a `52.235` (+327%) y `chain_hits` a `60.000` (+1525%), eliminación del blue-noise `0x9000020000` y los flashes rojo/amarillo iniciales, audio ATRAC9/WASAPI intacto (`drops=0`, `peak=0.533`, `at9_sf_ok=4.464`) y `78/78` tests Rust en verde (`848` NIDs / `771` handlers, `0` fallbacks, `validation_msgs=0`).

### Shader Lifter RDNA2 -> SPIR-V 1.6 (`rust/shader-lifter/`, `LIFTER_ABI_VERSION=6`)

- Migrado `Set 0` binding 1 a arreglo fijo `sampler2D[8]` (`MAX_SAMPLED_TEXTURES = 8`) indexado determinísticamente por origen `SMEM`/SRT de `srsrc` (`collect_sampled_tsharp_slots` + `SampleTex2DComp { slot }`) (`BLK-044`).
- Añadido `LiftOptions` (`workgroup_size`, `compute_pgm_rsrc2`) con `EXEC_MODE_LOCAL_SIZE` dinámico desde `compute_num_threads` y mapeo `LocalInvocationId` (`v0..v2`) + `WorkgroupId` (SGPRs desde `user_sgpr`) cuando `tgid_x/y/z_en` están activos (`BLK-044`).
- Añadido test `fase17_multitex_sampler_array_and_dynamic_localsize_validate` validado con `spirv-val.exe --target-env vulkan1.3`.

### PM4, `GuestRangeCache`, FFI y Vulkan 1.3 (`rust/hle/src/{pm4,guest_heap}.rs`, `rust/ffi/src/lib.rs`, `cpp/gpu-vk/`, `cpp/main.cpp`)

- Ampliado escaneo SRT a `256 B` (`SRT_DWORDS_MAX = 64`, `tsharps[8]`), añadida captura de `REG_COMPUTE_PGM_RSRC2` (`0x2E13`) y añadido índice `reserved: Vec<(u64, u64)>` O(log N) en `GuestRangeCache` (sin cacheo automático `MEM_COMMIT`, preservando `BLK-040`) para eliminar falsos positivos `T#` y recuperar los `CB0` intermedios `0x506fca0000` y `0x506e8f0000` (`BLK-046`).
- Añadidos `descriptorCount = 8` en binding 1, `CsKey(cs_addr, wg_x, wg_y, wg_z, rsrc2)`, propagación de `sampled_tex_slots`, banco residente `rdna2_tex_images_[8]` con deduplicación `write_gen`/`rdna2_tex_cached_gens_` y selección estable del `CB0` principal por `(resolución, draw_count)`, eliminando los flashes rojo/amarillo iniciales (`BLK-045`).
- Añadidos tests `fase17_srt_256b_multitex_slots_and_compute_rsrc2` y `fase17_guest_range_cache_reserved_index`.

### Bloqueos superados, documentación y verificación (`docs/phase17_multitex_localsize_and_intermediate_cb0_report.md`)

- Bloqueos superados: `BLK-044`, `BLK-045` y `BLK-046` en `BLOQUEOS_SUPERADOS.md`.
- Verificación: `78/78` tests Rust (incl. `spirv-val.exe --target-env vulkan1.3`), 4 puertas Debug con `VK_LOADER_LAYERS_DISABLE=~implicit~` en exit code `0` y `validation_msgs=0`, y Release 120 s (`17.928` frames Vulkan, `cb0_blits=14.890`, `cb0_surfaces=58`, `pm4_draws_vk=14.449 [guest=14.449]`, `pm4_dispatches_vk=82.954 [guest=82.954]`, `guest_pipes=22/22+cs=95/95`, `uav_writes=52.235`, `chain_hits=60.000`, `tsharp_uploads=3.559`, `tsharp_cache_hits=56.420`, `AudioOut2 nonzero=3.067`, `peak=0.533`, `at9_sf_ok=4.464`, `WASAPI drops=0`).

## [pre-v0.17] - 2026-12-20

Decimoséptimo corte: escritura GPU UAV en Compute Shaders (`LIFTER_ABI_VERSION=5`, `MimgOp::Store` vía `storageImage` `RGBA8` + `OpImageWrite` y `MubufOp::Store*` vía SSBO RW), cobertura del 100% en pipelines invitados (`guest_pipes=22/22+cs=95/95` validados con `spirv-val.exe`), GPU Surface Cache unificado de 64 entradas (`uav_writes=12.229`, `chain_hits=3.693`), primera salida real no uniforme en `CB0=0x5056b90000` (`phase16_cb0_capture.png`: `unique_rgb=295`, `non_dominant=99.0516%`), audio ATRAC9/WASAPI intacto (`drops=0`, `peak=0.533`, `at9_sf_ok=4.458`) y `75/75` tests Rust en verde (`848` NIDs / `771` handlers, `0` fallbacks, `validation_msgs=0`).

### Shader Lifter RDNA2 -> SPIR-V 1.6 (`rust/shader-lifter/`, `LIFTER_ABI_VERSION=5`)

- Añadidos `IrOp::StoreImage2D` (`Set 0` binding 3 `storageImage` `RGBA8` + `OpImageWrite`) e `IrOp::StoreSsboU32` (binding 0 SSBO RW) exclusivos de `ShaderStage::Compute`, ampliado `sgpr` a 108 entradas (`VCC_LO`/`VCC_HI`), corregido el mapeo VOP2 `32`/`33` (`FmamkF32`/`FmaakF32`) y propagado `uses_storage_image` a `IrStats`/`YoteiLiftStats` (`BLK-041`).
- Añadido test `fase16_compute_uav_storage_image_and_rw_ssbo_validate` validado con `spirv-val.exe --target-env vulkan1.3`.

### PM4, FFI y GPU Surface Cache Unificado (`rust/hle/src/pm4.rs`, `rust/ffi/src/lib.rs`, `cpp/gpu-vk/`, `cpp/main.cpp`)

- Captura de `compute_num_threads` (`threads_x/y/z`) en `Pm4DispatchEvent`, priorización de `pick_best_tsharp` por `(in_gpu_written_surfaces, in_ram_nonzero, area)` y filtrado anti-secuestro en `record_dispatch` y `cpp/main.cpp` para evitar que Compute Shaders de solo lectura secuestren texturas pobladas en RAM (p. ej. `0x9000020000`) como UAV vacíos (`BLK-043`).
- Ampliado `Set 0` a 4 bindings (`VK_DESCRIPTOR_TYPE_STORAGE_IMAGE` en binding 3), configurado `colorWriteMask = 0` en Pixel Shaders sin exportación de color (`export_count == 0`, p. ej. `PS=0x8000413e00`), unificado `cb0_surface_cache_` (64 entradas, `ensure_uav_surface()` + barreras `vkCmdPipelineBarrier2` CS->FS), preservada `CB0=0x5056b90000` frente a pases auxiliares de menor resolución (`BLK-042`) y ampliado `kMaxRdna2SlotsPerFrame` a 64.

### Bloqueos superados, documentación y verificación (`docs/phase16_compute_storage_image_and_menu_composition_report.md`)

- Bloqueos superados: `BLK-041`, `BLK-042` y `BLK-043` en `BLOQUEOS_SUPERADOS.md`.
- Verificación: `75/75` tests Rust (incl. `spirv-val.exe --target-env vulkan1.3`), 4 puertas Debug con `VK_LOADER_LAYERS_DISABLE=~implicit~` en exit code `0` y `validation_msgs=0`, y Release 120 s (`18.198` frames Vulkan, `cb0_blits=14.890`, `cb0_surfaces=18`, `pm4_draws_vk=14.370 [guest=14.370]`, `pm4_dispatches_vk=82.520 [guest=82.520]`, `guest_pipes=22/22+cs=95/95`, `uav_writes=12.229`, `chain_hits=3.693`, `tsharp_uploads=2.880`, `AudioOut2 nonzero=3.067`, `peak=0.533`, `at9_sf_ok=4.458`, `WASAPI drops=0`, `phase16_cb0_capture.png`: `nonzero=2.073.528/2.073.600`, `non_dominant=99.0516%`, `unique_rgb=295`).

## [pre-v0.16] - 2026-12-20

Decimosexto corte: constantes `SMEM`/SRT completas en `Set 0` binding 2 (`4 KiB`) + SSBO `V#` de `64 KiB` (`LIFTER_ABI_VERSION=4`), eliminación de `117` errores SPIR-V y salto de `guest_pipes` de `1/4` a `22/95`, acumulación `LOAD_OP_LOAD` en `Cb0Surface` + retiro diferido `RetiredCb0Surface` sin `DEVICE_LOST`, colas cronológicas PM4 de `256` draws/dispatches (`12.364` draws y `70.436` dispatches invitados en 120 s Release), audio ATRAC9/WASAPI sin regresiones (`drops=0`, `peak=0.533`, `at9_sf_ok=4.085`) y `73/73` tests Rust en verde (`848` NIDs / `771` handlers, `0` fallbacks, `validation_msgs=0`).

### Shader Lifter RDNA2 -> SPIR-V 1.6 (`rust/shader-lifter/`, `LIFTER_ABI_VERSION=4`)

- Añadido soporte de `IrOp::LoadSmemU32` sobre `Set 0` binding 2 (SSBO `NonWritable` de `4 KiB` = `1.024` dwords, máscara `0x3FF`) para constantes `SMEM`/SRT mayores a 16 B, ampliado `V#` SSBO (binding 0) a `64 KiB` (`16.384` dwords, cabecera de 64 B), añadidos `MimgOp::SampleExt(33..=63)`, `SmemOp::BufferLoadDwordx2/x8/x16` y reconocimiento de `Vop3p`/`Ds`/`Flat`/`Mtbuf` (`118.804/118.804` instrucciones decodificadas, `unknown=0`).
- Preservado `VertexIndex` sin escalar en `vaddr` de Vertex Shaders para múltiples `MUBUF` consecutivos, garantizada interfaz `Output Location 0..=3` en VS y salida single-RT `Color(0)` en PS, eliminando `117` errores de validación Vulkan 1.3 (`VUID-RuntimeSpirv-OpEntryPoint-08743` y MRT1+) (`BLK-038`).

### PM4, FFI y GPU Surface Cache `CB0` (`rust/hle/src/pm4.rs`, `rust/ffi/src/lib.rs`, `cpp/gpu-vk/`, `cpp/main.cpp`)

- Captura acotada de `primary_srt_ptr` (32 dwords bajo lock) con lectura `SMEM`/SRT hasta `4 KiB` fuera de `Mutex<HleDispatcher>` (`copy_stage_smem_constants`), prioridad `pick_best_tsharp` a texturas 2D `>= 16x16` filtrando la textura auxiliar `1x1` (`0x50091c0800`), decodificación de `REG_CB_BLEND0_CONTROL` (`0xA1E0`), `REG_PA_SU_SC_MODE_CNTL` (`0xA205`) y `pending_cb0_clear_addr`, y colas cronológicas de `256` draws y `256` dispatches (`draw_seq`/`dispatch_seq`).
- Caché de pipelines por estado PM4 en `VkLiftedPipeline`, `48` slots por frame (`16` dispatches + `32` draws), acumulación en `Cb0Surface` con `VK_ATTACHMENT_LOAD_OP_LOAD`/`STORE_OP_STORE`, retiro diferido `RetiredCb0Surface` (resuelto `DEVICE_LOST`), fijación de `last_cb0_rendered_va_` sin parpadeo, encadenamiento GPU-to-GPU `cb0_surface_cache_ -> rdna2_tex_image_` y captura `phase15_cb0_capture.png` (`BLK-039`, `BLK-040`).

### Bloqueos superados, documentación y verificación (`docs/phase15_smem_srt_cb0_accumulation_and_menu_ui_report.md`)

- Bloqueos superados: `BLK-038`, `BLK-039` y `BLK-040` en `BLOQUEOS_SUPERADOS.md`.
- Verificación: `73/73` tests Rust (incl. `spirv-val.exe --target-env vulkan1.3`), 4 puertas Debug con `VK_LOADER_LAYERS_DISABLE=~implicit~` en exit code `0` y `validation_msgs=0`, y Release 120 s (`13.649` frames Vulkan, `cb0_blits=10.642`, `pm4_draws_vk=12.364 [guest=12.364]`, `pm4_dispatches_vk=70.436 [guest=70.436]`, `guest_pipes=22/95 hits=82.683`, `pm4_desc_binds=82.800`, `AudioOut2 nonzero=3.067`, `peak=0.533`, `at9_sf_ok=4.085`, `WASAPI drops=0`).

## [pre-v0.15] - 2026-12-19

Decimoquinto corte: audio ATRAC9 real, limpio y continuo en WASAPI (`drops=0`, `peak=0.533`, `AudioOut2 nonzero=3.067`), lifting RDNA2 -> SPIR-V 1.6 validado formalmente con `spirv-val.exe` sobre los shaders reales `VS=0x8000416a00` y `PS=0x80003f9b00`, caché de pipelines invitados (`VkLiftedPipeline`) y GPU Surface Cache `CB0` (`Cb0Surface`, `cb0_blits=14.109`, `pm4_draws_vk=533 [guest=533]`, `validation_msgs=0`) y `70/70` tests Rust en verde (`848` NIDs / `771` handlers, `0` fallbacks).

### Audio ATRAC9 audible real y eliminación de micro-cortes WASAPI (`cpp/audio/`, `rust/hle/src/{ajm,atrac9,audio_out2}.rs`)

- Soporte completo en `Atrac9HostDecoderManager` y `atrac9.rs` para cabecera extendida PS5 `0x30` (`30 72 c0 fe`, 12 canales en `multi_mono_mode` con `Atrac9Handle` independiente por canal y salto de relleno `0x01` previo a `Decode` en `f > 0`, logrando 48/48 bloques por superframe), remapeo seguro `ch_cfg=7 -> 1` evitando OOB en `ChannelConfigs[6]`, y detección rápida del patrón de silencio PS5 (`08 00 00 00 00 01 55 00`) (`BLK-035`).
- Añadido acumulador `RunSplit` (`pending_in` de 64 KiB) en `rust/hle/src/ajm.rs` fuera de `Mutex<HleDispatcher>` y corregida la decodificación de `SceAudioOut2DataFormat` PS5 SDK 9.04 (`0x880`/`0x800` = 8 ch Float32, `0x100` = 1 ch Float32) junto con restricción `attr_id == 0` en `sceAudioOut2PortSetAttributes`, eliminando el zero-stuffing 4x (`BLK-035`).
- Eliminados los micro-cortes audibles en `WasapiAudioOut`: ring de `600 ms` (`28.800` frames), pre-buffering inicial de `64 ms` (`3.072`), re-buffering suave de `21 ms` (`1.024`), prioridad `THREAD_PRIORITY_HIGHEST` en el hilo de reproducción y colchón de 12 granos en `AudioOut2Context::consumed_grains` (`BLK-036`).

### Shaders RDNA2 reales y GPU Surface Cache `CB0` (`rust/hle/src/{pm4,agc}.rs`, `rust/shader-lifter/`, `rust/ffi/src/lib.rs`, `cpp/gpu-vk/`, `cpp/main.cpp`)

- Corregido el intercambio de registros SH `PS` (`0x2C08`/`0x2C0C`) vs `VS/NGG` (`0x2CC8`/`0x2CCC`) y priorizado `vs_res`/`gs_res` para `primary_vsharp` en `pm4.rs`/`agc.rs` (`BLK-037`).
- Ampliado `rust/shader-lifter` (`MUBUF` sobre SSBO `NonWritable` saltando cabecera de 64 B, `MIMG` `Sample`/`SampleLz`/`Load`, `VINTRP`, `EXP compr` `f16x2`, `Pos(0).w=1.0`, `SDWA`/`DPP`) con validación `spirv-val.exe --target-env vulkan1.3` sobre los binarios RDNA2 reales `0x8000416a00` (VS) y `0x80003f9b00` (PS).
- Añadidos `yotei_runtime_lift_guest_shader`, compilación y caché de pipelines gráficos/compute invitados (`VkLiftedPipeline::get_or_compile_guest_{graphics,compute}`) y `Cb0Surface` + blit `[LIVE-CB0]` + `capture_last_cb0_to_png` en `VkSwapchain`.

### Bloqueos superados, documentación y verificación (`docs/phase14_atrac9_real_audio_and_live_menu_shaders_report.md`)

- Bloqueos superados: `BLK-035`, `BLK-036` y `BLK-037` en `BLOQUEOS_SUPERADOS.md`.
- Verificación: `70/70` tests Rust (incl. `spirv-val.exe`), 4 puertas Debug con `VK_LOADER_LAYERS_DISABLE=~implicit~` en exit code `0` y `validation_msgs=0`, y Release 120 s (`17.239` frames Vulkan, `cb0_blits=14.109`, `pm4_draws_vk=533 [guest=533]`, `pm4_dispatches_vk=1.298 [guest=1.298]`, `guest_pipes=1/4`, `AudioOut2 nonzero=3.067`, `peak=0.533`, `drops=0`, `at9_sf_ok=4.333`, `libScePad reads=534`).

## [pre-v0.14] - 2026-12-18

Decimocuarto corte: integración de `LibAtrac9` (MIT) fuera de lock en `libSceAjm`, mezcla por grano en `AudioOut2` y ring WASAPI de 400 ms con pre-buffering de 48 ms, `GuestRangeCache` (`>3.5M` hits en 120 s Release), detiling Morton 8x8 + subida VMA con caché de `T#`/`V#` y transición post-splash automática, y entrada `libScePad` con XInput/Steam Input + teclado Win32 (`848` NIDs / `771` handlers, `66/66` tests Rust, `validation_msgs=0`).

### Audio ATRAC9 (`LibAtrac9` MIT), mezcla por grano y `WasapiAudioOut` (`CMakeLists.txt`, `cpp/audio/`, `rust/hle/src/{ajm,audio_out2}.rs`, `rust/ffi/src/lib.rs`, `cpp/abi-sys/phase4_probes.cpp`)

- Integrado `Thealexbarney/LibAtrac9` (commit `efca2e3af35562a09a9bb6deed90e45b4b824dc4`, MIT) como librería estática `libatrac9_static` vía `FetchContent` y wrapper thread-safe `Atrac9HostDecoderManager` conectado por hooks FFI `YoteiAjmAt9Hooks` fuera de `Mutex<HleDispatcher>` con apagado anti-UAF (`BLK-015`/`BLK-028`).
- Añadida validación `ChannelConfigIndex < 6` previa a `InitDecoder` y avance limpio con silencio PCM ante `configData` PS5 propietario (`ch_cfg=7`, `inst=1` 12 ch con superframes partidos) para eliminar tanto la estática (`peak=1.0`) como el atasco en `frame 13` (`BLK-033`).
- Añadida mezcla por grano estéreo `float32` en `AudioOut2State` y ampliado `WasapiAudioOut` a ring de `400 ms` (`19.200` frames) con pre-buffering de `48 ms` (`2.304` frames), re-prebuffering automático y fade-in de 32 muestras (reduciendo underruns de `2.192` en 45 s a `481` en 120 s).

### Texturas RDNA2 `T#`/`V#`, `GuestRangeCache` y transición post-splash (`rust/hle/src/{pm4,guest_heap}.rs`, `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`, `cpp/main.cpp`)

- Implementado `Rdna2ImageDesc::decode_to_rgba8` con detiling Morton 8x8, hash `FNV-64` muestreado y detección de píxeles no nulos, junto a caché VMA de `T#` (`256x256` RGBA8) y subida de payload `V#` de hasta `4032 B` al SSBO de Set 0.
- Implementado `GuestRangeCache` thread-safe en `rust/hle/src/guest_heap.rs`, eliminando el lag por `VirtualQuery` en PM4 (`3.575.383` hits en 120 s Release sobre `1.262.572` paquetes PM4, `14.751` draws y `84.835` dispatches).
- Corregida la retención indefinida del último cuadro negro de `v_splash_america.bsf` tras `vd2.flush_calls > 0` (`BLK-034`), habilitando la transición automática `[LIVE-T#]`/`[CLEAR]` al finalizar el splash.

### Entrada `libScePad` y verificación (`cpp/input/pad_input.{hpp,cpp}`, `rust/hle/src/subsystems.rs`, `docs/phase13_atrac9_live_menu_perf_and_pad_report.md`)

- Implementado puente lock-free `PadSharedState` + `PadInputPoller` con carga dinámica de `xinput1_4`/`xinput1_3`/`xinput9_1_0` (XInput/Steam Input) y teclado Win32 conectado a `scePadReadState` (`555` lecturas en 120 s Release).
- Bloqueos superados: `BLK-033` y `BLK-034` en `BLOQUEOS_SUPERADOS.md`.
- Verificación: `66/66` tests Rust en verde, 4 puertas Debug con `VK_LOADER_LAYERS_DISABLE=~implicit~` en exit code `0` y `validation_msgs=0`, y corrida Release de 120 s (`15.154.232` despachos, `flips=554`, `frames_decoded=582/582`, `18.281` frames Vulkan, `0` fallos, `0` fallbacks).

## [pre-v0.13] - 2026-12-18

Decimotercer corte: salida de audio nativa Windows WASAPI conectada a `libSceAudioOut2` fuera de lock, decodificación y enlazado en Vulkan 1.3 de descriptores RDNA2 (`V#`/`T#`/`S#` y SRTs) con `validation_msgs=0`, soporte de compilación `--release` aislado (`build-release/`) y cruce completo de `/app0/movies/cutscene/v_splash_america.bsf` (582 cuadros) abriendo los primeros recursos post-splash/UI (`/app0/cache_ps5/load_menu_catalog.log` y `/app0/sounds/scream/_streams/music/silence_5sec.at9`).

### Audio nativo WASAPI y puente `libSceAudioOut2` / `libSceAjm` (`cpp/audio/wasapi_audio_out.{hpp,cpp}`, `rust/hle/src/{audio_out2,ajm,sync}.rs`, `cpp/main.cpp`)

- Implementado sink nativo `WasapiAudioOut` (`AUDCLNT_SHAREMODE_SHARED`, `ole32`, sin dependencias externas): ring buffer estéreo `float32` de `7.200` frames (~150 ms a 48 kHz), downmix ITU-R (1..16 ch), remuestreo lineal, rampa anti-clic de 32 muestras en underruns, hilo dedicado anti-UAF y bandera `--mute` (activo en `--boot-window`, silenciado en `--boot-probe` y `--boot-window-smoke`).
- Ampliado `libSceAudioOut2` con captura PCM en `sceAudioOut2PortSetAttributes` (atributos directos e indirectos 8/16 B), `sceAudioOut2ContextAdvance` (`SceAudioOut2Data` 16 B) y `sceAudioOut2ContextPush`, reenviado fuera de `Mutex<HleDispatcher>` mediante `PendingBlockingOp::AudioOut2Push` (`BLK-015`) con telemetría de bloques/frames/pico/RMS (`48000Hz/2ch/f32`, `2048 B`).
- Verificado el flujo extremo a extremo en `--boot-window --auto-close` (`pushed_frames=435.712`, `played_frames=420.896`, `EXIT_CODE=0`) y diagnosticado el silencio actual por `libSceAjm codecs_mask=0x2` (ATRAC9), planificado para decodificación real en Fase 13.

### Descriptores RDNA2 (`V#`/`T#`/`S#` + SRTs) y enlazado Vulkan 1.3 (`rust/hle/src/pm4.rs`, `rust/ffi/src/lib.rs`, `cpp/gpu-vk/`)

- Rastreo de los 16 SGPRs `SPI_SHADER_USER_DATA_*` por etapa (`VS`/`PS`/`GS`/`CS`), `VGT_PRIMITIVE_TYPE` y decodificación de `Rdna2BufferDesc` (`V#`), `Rdna2ImageDesc` (`T#`) y `Rdna2SamplerDesc` (`S#`) inline y hasta 2 tablas SRT de 32 dwords con validación acotada `VirtualQuery` (`BLK-032`).
- Añadido `VkDescriptorSetLayout` Set 0 compartido (`binding 0 = STORAGE_BUFFER` `V#`, `binding 1 = COMBINED_IMAGE_SAMPLER` `T#`+`S#`) en `VkLiftedPipeline` y descriptor pool/sets, SSBO mapeado VMA, textura 2D residente y `VkSampler` en `VkSwapchain::render_guest_frame` (`pm4_desc_binds=40`, `validation_msgs=0`).

### Build `--release` aislado y cruce post-splash (`scripts/build.cmd`, `.gitignore`, `docs/phase12_wasapi_audio_and_gpu_descriptors_report.md`)

- Añadido soporte `--release` / `Release` en directorio aislado `build-release/` (ignorado en `.gitignore`) sin sobrescribir `build/` Debug.
- Corrida Release extendida (160 s): cruce completo de `v_splash_america.bsf` (`frames_decoded=582`, `flush=3`, `reset=2`, `flips=109`, `buffers=12`, `16` archivos `/app0/` / `77.915.737 B`, `V#=32.777`, `T#=13.149`, `S#=45.286`, `SRTs=15.717`, `35` hilos con `fallos=0`, `fallbacks=0`).
- Bloqueos superados: `BLK-032` en `BLOQUEOS_SUPERADOS.md`.
- Verificación: `60/60` tests de Rust en verde (`cargo test --workspace`) y las 4 puertas Debug con `VK_LOADER_LAYERS_DISABLE=~implicit~` en exit code `0` y `validation_msgs=0`.

## [pre-v0.12] - 2026-12-18

Duodécimo corte: reproducción animada continua de `/app0/movies/cutscene/v_splash_america.bsf` superando el techo de 10 cuadros (`26` cuadros H.264 `1920x1080` en 15 s Debug y >120 continuos en corrida extendida), auditoría completa de 19 opcodes PM4 RDNA2/Oberon (`20.668` paquetes con `261` `DRAWS` y `1.396` `DISPATCHES` al 100% de emparejamiento de shaders sobre `CB0=0x5056b90000`), ejecución inicial PM4 -> Vulkan 1.3 (`pm4_draws_vk=8`, `pm4_dispatches_vk=32`, `validation_msgs=0`) y 847 NIDs registrados / 770 handlers implementados (`fallbacks=0`).

### Reproducción continua de `v_splash_america.bsf` (`cpp/media/mft_video_decoder.cpp`, `rust/hle/src/videodec2.rs`)

- Activados `CODECAPI_AVLowLatencyMode` y `NO_PTS` en Windows Media Foundation MFT, reduciendo el DPB de `38` a `2` Access Units y eliminando el atasco en el cuadro 10 (`frames_decoded=26` en 15 s Debug y reproducción animada continua mostrando Sony Interactive Entertainment + pantalla legal Sucker Punch / Ghost of Yotei).

### Auditoría PM4 Oberon completa y puente Vulkan 1.3 (`rust/hle/src/pm4.rs`, `agc.rs`, `rust/ffi/src/lib.rs`, `cpp/gpu-vk/`)

- Decodificados 19 opcodes PM4 únicos (`20.668` paquetes) incorporando offsets PS5 Oberon prioritarios (`CB0=0xA04B`, `SCISSOR_BR=0xA02F`), corrección del intercambio `0x63` (`LOAD_SH_REG_INDEX`) / `0x64` (`LOAD_UCONFIG_REG_INDEX`) / `0x9F` (`LOAD_CONTEXT_REG_INDEX`) y expansión SysV fuera de lock vía `PendingBlockingOp::AgcExpandAndEmit`.
- Capturados `261` `DRAWS` (`sh_match=261`, `VS=0x80003f9b00`, `PS=0x8000416a00`) y `1.396` `DISPATCHES` (`sh_match=1.396`, `CS=0x142c7acad00`) sobre `CB0=0x5056b90000` (`3840x2160`).
- Añadidos `yotei_runtime_pm4_last_draw`/`yotei_runtime_pm4_last_dispatch` en FFI, `VkLiftedPipeline::initialize_compute_from_rdna2` y despacho inicial en `VkSwapchain::render_guest_frame` (`--boot-window-smoke`: `1.647` frames Vulkan, `guest_blits=209`, `pm4_draws_vk=8`, `pm4_dispatches_vk=32`, `validation_msgs=0`).

### Audio, AIO, APR y rendimiento multihilo (`rust/hle/src/{ajm,audio_out2,kernel,ampr,sync,dispatcher}.rs`, `rust/ffi/src/lib.rs`, `cpp/abi-sys/`)

- Nuevo módulo dedicado `libSceAjm` (`rust/hle/src/ajm.rs`, 17 NIDs reales): corrección de `AxoDrINp4J8` escribiendo `*pInstance`, lectura de `numChannels = flags & 0x7F` (`12` ch / `2` ch) y alineación de salida PCM a múltiplos de 32 muestras (`64 B`), eliminando el AV en `ScreamWorker2`.
- Implementados `libkernel` AIO (`HgX7+AORI58`, `2pOuoWoCxdk`, `5TgME6AYty4`) sobre `ReadOnlyVfs::pread` y cola ordenada `Vec<AprCmd>` (`Read` + `WriteU64` con `AtomicU64::store(..., Release)`) para `libSceAmpr::j0+3uJMxYJY`.
- Corregida la escritura de 8 B en `sceAudioOut2ContextQueryMemory`, alineación `2 MiB` en `MapNamedDirectMemory` y arranque de `NCA::PumpThread` (reloj real 48 kHz).
- Filtro canónico `mov r10, rcx; syscall` (`49 89 CA 0F 05` / `4C 8B D1 0F 05`) en `yotei_runtime_collect_syscall_sites` eliminando `#UD` en `ScreamWorker1`, blindaje `SuspendThread`/UAF en cierre multihilo (`veh_guard.cpp`, `guest_threads.cpp`) y fast-path HLE lock-free (`mutexes: RwLock` + `try_fast_path_concurrent`, `388.752` despachos en 15 s Debug en `35` hilos con `0` fallos).

### Bloqueos superados, limpieza y verificación (`docs/phase11_splash_playback_and_pm4_draws_report.md`)

- Bloqueos superados: `BLK-026`, `BLK-027`, `BLK-028`, `BLK-029`, `BLK-030` y `BLK-031` en `BLOQUEOS_SUPERADOS.md`; retiradas todas las sondas temporales (`[MP-PROBE]`, `[VD2-PROBE]`, `[AIO-PROBE]`, `[AJM-PROBE]`, `[PM4-PROBE]`/`[PM4-DRAW]`).
- Verificación: `58/58` tests de Rust en verde (`cargo test --workspace`), smoke test Vulkan 1.3 (`scripts\build.cmd --run`) y `--boot-window-smoke` (`1.647` frames, `209` blits, `8` draws VK, `32` dispatches VK) con `0` warnings de `VK_LAYER_KHRONOS_validation` y exit code `0`.

## [pre-v0.11] - 2026-12-17

Undécimo corte: primeros visuales reales del juego en Vulkan 1.3 mediante `libSceVideodec2` (9/9 NIDs) + Windows Media Foundation MFT nativo decodificando `/app0/movies/cutscene/v_splash_america.bsf` (10 cuadros reales H.264 `1920x1080`, `1.797` blits `[VIDEO]` en `--boot-window-smoke` con `0` warnings de validación), cierre total de fallbacks del arranque (847 NIDs / 759 handlers, `fallbacks=0`) y avance multi-flip hasta `20` flips estables (`37` flips / `33.958` paquetes PM4 en sonda extendida).

### Primeros visuales reales en Vulkan 1.3 (`docs/phase10_videodec2_first_visuals_report.md`)

- Apertura real de `/app0/movies/cutscene/v_splash_america.bsf` en el hilo `MovieDecoder`, decodificación real de `10` cuadros H.264 `1920x1080` (`fnv64=0x982e13d2d03903ed`) y presentación en vivo en `--boot-window-smoke` (`2.642` frames Vulkan, `1.797` blits `[VIDEO]`, `validation_msgs=0`).

### `libSceVideodec2` 9/9 NIDs y Windows Media Foundation MFT nativo (`rust/hle/src/videodec2.rs`, `cpp/media/mft_video_decoder.{hpp,cpp}`)

- Resueltos por SHA-1 e implementados los 9 NIDs de `libSceVideodec2` (`RnDibcGCPKw`, `eD+X2SmxUt4`, `UvtA3FAiF4Y`, `qqMCwlULR+E`, `CNNRoRYd8XI`, `jwImxXRGSKA`, `wJXikG6QFN8`, `852F5+q6+iM`, `l1hXwscLuCY`) con parser Annex-B/SPS, mapeo correcto `SCE_VIDEODEC2_TYPE_AVC = 1` vs `HEVC`, `maxFrameBufferSize` alineado a 64 KiB (resolviendo la excepción `#DE` `div r15d` en `0xeb242a`) y conversión NV12 -> RGBA8 ITU-R BT.709.
- Decodificador nativo Windows MFT con carga dinámica de `mfplat.dll`/`ole32.dll` y GUIDs estáticos (sin `mfuuid.dll` ni FFmpeg), respetando `MF_MT_MINIMUM_DISPLAY_APERTURE` (`1920x1080`) y ejecutado de forma asíncrona fuera de `Mutex<HleDispatcher>` mediante `PendingBlockingOp::Videodec2Decode`.

### Cierre total de fallbacks del arranque (`847` NIDs / `759` handlers, `fallbacks=0`)

- Implementados `libSceSystemService::3RQ5aQfnstU` (`bool *out_skip_splash = 0` en `rust/hle/src/subsystems.rs`), `libkernel::tU5e3f9gSiU` (`sceKernelIsTrinityMode = 0` en `rust/hle/src/kernel.rs`) y `libSceAmpr::j0+3uJMxYJY` (`rust/hle/src/ampr.rs`).

### Puente `--boot-window` y sonda multi-flip ampliada (`cpp/main.cpp`, `rust/ffi/src/lib.rs`, `cpp/abi-sys/phase4_probes.cpp`)

- Prioridad de presentación `[LIVE] > [VIDEO] > [CLEAR]` en `render_guest_frame`, retención interactiva de la ventana abierta en `"[PAUSED - ESC/X]"` hasta pulsar `ESC` o cerrar, y conservación del cierre determinista en `--boot-window-smoke` y `--auto-close`.
- Avance multi-flip ampliado a `20` flips / `17.500` paquetes PM4 en modo controlado y hasta `37` flips / `33.958` paquetes PM4 (`203.381` despachos, `34` hilos, `0` fallos) en sonda extendida.

### Bloqueos superados y verificación

- Bloqueos superados: `BLK-023`, `BLK-024` y `BLK-025` en `BLOQUEOS_SUPERADOS.md`.
- Verificación: `55/55` tests de Rust en verde (`cargo test --workspace`), smoke test Vulkan 1.3 (`scripts\build.cmd --run`) y `--boot-window-smoke` (`2.642` frames, `1.797` blits `[VIDEO]`) en exit code `0` con `0` warnings de `VK_LAYER_KHRONOS_validation`.

## [pre-v0.10] - 2026-12-17

Décimo corte: decodificador PM4 Type-3 y máquina de estados RDNA2 (`24+` opcodes), 25 emisores/parcheadores PM4 reales de `libSceAgc` sobre puente SysV de 12 argumentos (`0` `stub0` activos), desbloqueo multi-flip determinista (`5` flips estables / `11` flips y `10.154` PM4 en ráfaga extendida), auditoría de `256/256` shaders reales del juego levantados a SPIR-V 1.6 (`94.3%` ISA RDNA2) y puente gráfico vivo `--boot-window` conectado a `libSceVideoOut` + Vulkan 1.3 (`838` frames presentados y `0` warnings de `VK_LAYER_KHRONOS_validation`).

### Decodificador PM4 Type-3 y máquina de estados RDNA2 (`rust/hle/src/pm4.rs`, `agc_driver.rs`)

- Nuevo decodificador PM4 Type-3/0/2 y máquina de estados `Pm4Tracker`/`Pm4QueueState` con soporte para `24+` opcodes (`NOP`, `SET_BASE`, `COND_EXEC`, `SET_CONTEXT_REG`, `SET_SH_REG`, `SET_SH_REG_INDEX`, `SET_UCONFIG_REG`, `LOAD_CONTEXT_REG_INDEX`, `LOAD_SH_REG_INDEX`, `DMA_DATA`, `RELEASE_MEM`, `INDIRECT_BUFFER` recursivo anti-ciclos, `DRAW_*`, `DISPATCH_*`, `WRITE_DATA`, `COPY_DATA`, `PFP_SYNC_ME`, `EVENT_WRITE`, `WAIT_REG_MEM64`).
- Reconstrucción 64-bit LO/HI de render targets (`CB_COLOR0_*`) y punteros de programa de shaders (`SPI_SHADER_PGM_*`, `COMPUTE_PGM_LO=0x2E00`), cruce con el catálogo de `1.482` shaders AGC y conteo real de interrupciones EOP (`RELEASE_MEM` con `int_sel != 0`) disparando `EVFILT_GRAPHICS_CORE` sin EOP espurios en `SetFlip`.

### Emisores PM4 completos, desbloqueo multi-flip y `libSceSaveData_native` (`rust/hle/src/{agc,sync,kernel,subsystems,dispatcher}.rs`, `cpp/abi-sys/phase4_probes.cpp`)

- Ampliado `jmprel_slot_bridge` a 12 argumentos SysV (`6` registros + `6` slots de pila) e implementados los 25 emisores/parcheadores PM4 reales de `libSceAgc` (eliminando el `100%` de los `stub0` activos del módulo).
- Migrado `GuestEqueue` a contador acumulado `pending_triggers: u64` (evitando colapso de ráfagas EOP en `ProxySetSync`), corregida la convención `rc == 0` en `PendingBlockingOp::ThreadJoin` y `hle_pthread_create` (`joined_hle=1`), añadidos los `14` NIDs de `libSceSaveData_native` (subiendo a 836 NIDs registrados / 747 handlers implementados) e incorporada la parada cooperativa `--target-flips`.

### Inspección de framebuffers 4K y auditoría real de shaders (`rust/hle/src/{video_out,guest_heap}.rs`, `rust/ffi/src/lib.rs`)

- Añadido `ensure_guest_range_readable_commit_rw` para comprometer páginas `MEM_RESERVE` privadas y validar en vivo framebuffers `3840x2160` (`VideoOutFramebufferSnapshot`, `copy_last_frame_to_rgba8`, `readable=si`).
- Añadidas APIs FFI Fase 9 (`yotei_runtime_pm4_report`, `yotei_runtime_pm4_opcode_entry`, `yotei_runtime_video_out_snapshot`, `yotei_runtime_copy_last_frame_rgba8`, `yotei_runtime_audit_captured_shaders`): auditoría de `256/256` shaders reales levantados a SPIR-V 1.6 con `94.3%` de cobertura ISA RDNA2 (`155.169/164.487` instrucciones decodificadas).

### Puente gráfico vivo `--boot-window` (`cpp/gpu-vk/{vk_swapchain,win32_window}`, `cpp/abi-sys/phase4_probes`, `cpp/main.cpp`)

- Presentación en tiempo real de flips de `libSceVideoOut` sobre Vulkan 1.3 mediante `VkSwapchain::render_guest_frame` (staging VMA con `VK_WHOLE_SIZE` + `vkCmdBlitImage` lineal sobre `VK_IMAGE_USAGE_TRANSFER_DST_BIT` condicionado a `enable_transfer_dst`, con fallback a `Dynamic Rendering` + clear PM4 / overlay levantado) y `Win32Window::set_title` con telemetría viva.
- Nuevas banderas CLI `--boot-window`, `--boot-window-smoke`, `--max-flips` y `--target-flips` ejecutando `e_entry` en hilo Win32 dedicado bajo `VehGuard` con apagado cooperativo `shutdown_and_join_all`.

### Frontera extendida, bloqueos y verificación

- Frontera extendida (`docs/phase9_pm4_vulkan_bridge_report.md`): `11` flips y `10.154` paquetes PM4 en ráfaga `--target-flips 12`, alcanzando `libSceVideodec2` (`CNNRoRYd8XI`, `RnDibcGCPKw`, `eD+X2SmxUt4`, `qqMCwlULR+E`) y `libSceSystemService::3RQ5aQfnstU` en la entrada al vídeo de intro.
- Bloqueos superados: `BLK-020`, `BLK-021` y `BLK-022` en `BLOQUEOS_SUPERADOS.md`.
- Verificación: `53/53` tests de Rust en verde (`cargo test --workspace`), smoke test Vulkan 1.3 (`scripts\build.cmd --run`) y `--boot-window-smoke` (`838` frames, `5` flips) con `0` warnings de `VK_LAYER_KHRONOS_validation` y exit code `0`.

## [pre-v0.09] - 2026-12-16

Noveno corte: resolución de `offset=0x16c2884` y construcción real de AGC/PM4 (`51` hashes reales, `sce::Agc::Shader` de `512 B` con cabecera `"1234"`, emisión `RELEASE_MEM`/`INDIRECT_BUFFER`/`NOP` y recorrido recursivo en `SubmitDcb`/`SubmitAcb`), subsistemas PS5 con estado real (`823` NIDs / `709` handlers, `0` fallbacks genéricos), pila principal invitada de `4 MiB` + blindaje de `VehGuard`, y consecución del primer frame GPU completo y primer flip 4K (`3840x2160`) en `--boot-probe --lle-libc --threads` (`606` paquetes PM4, `34` hilos con `0` fallos, `31.330` despachos hasta parada cooperativa limpia en `offset=0xe245b2`).

### Resolución de `offset=0x16c2884` y AGC/PM4 real (`rust/hle/src/agc.rs`, `agc_driver.rs`)

- Poblados los 51 hashes reales (`AGC_CONFIG_HASHES`) y bloques de `8`/`16`/`32`/`136 B` en `libSceAgc::2JtWUUiYBXs`, eliminando los centinelas `-1` (`0xffffffff`) en `StateBuffer::setState` (`0x16c2884`).
- Ampliado `sce::Agc::Shader` (`f3dg2CSgRKY`) a 512 B con sub-bloques `m_specials`/`m_stage_info`/`m_specials_meta=0xff` y validación de cabecera real `"1234"` (`m_codeSize` y `m_stage`), junto con constructores seguros de `sce::Agc::Register` (`dbOlWdppb4o`, `D9sr1xGUriE`).
- Implementada emisión real de paquetes PM4 Type-3 sobre `CommandBuffer`: `RELEASE_MEM` (`0x49` en `eZ4+17OQz4Q`/`wr23dPKyWc0`/`i1jyy49AjXU`), `INDIRECT_BUFFER` (`0x3F` en `e1DFTg+Sd8U`/`xSAR0LTcRKM` con `VEGu4dixjUg = 16 B`) y `NOP` (`0x10`).
- Recorrido recursivo anti-ciclos de `INDIRECT_BUFFER` (profundidad hasta `128`) en `libSceAgcDriver::SubmitDcb`/`SubmitAcb`, completando GPU labels (32 y 64 bits) y señalando `EVFILT_GRAPHICS_CORE` (`-14`) fuera de lock; `sce::Agc::Core::setFlip` (`YUeqkyT7mEQ`) conectado a `VideoOutState::record_flip` disparando `EVFILT_DISPLAY` (`-15`).

### Subsistemas PS5 con estado real (`823` NIDs registrados / `709` handlers implementados)

- `libSceVideoOut` (15 NIDs) + `libSceVideoOutVrrStatus` (2 NIDs): `VideoOutState` con registro real de sets de framebuffers (`3840x2160`), `GetFlipStatus` (64 B), `IsFlipPending == 0`, `SubmitFlip` y eventos `EVFILT_DISPLAY` (`-15`) en `GuestEqueue`.
- `libSceAudioOut2` (18 NIDs): firmas PS5 verificadas (handles `u64` en `args[3]`/`args[1]`/`args[2]`, `SceAudioOut2PortState` y `ContextGetQueueLevel`), desbloqueando el hilo de audio `ScreamWorker`.
- `libSceRtc` (8 NIDs con ticks UTC reales desde `0001-01-01`), `libSceNet` (25 NIDs en modo offline determinista con `sceNetErrnoLoc` en `GuestAllocator`), `libSceGameUpdate` (4), `libSceAcm` (5), `libSceAjm` (17), `Http`/`Http2`/`Ssl`, `NpManager`/`NpSessionSignaling`, `VoiceQoS` y filtros `EVFILT_GRAPHICS_CORE`/`EVFILT_DISPLAY` en `GuestEqueue` (`rust/hle/src/sync.rs`).

### Estabilidad ABI/VEH y telemetría (`cpp/abi-sys/`, `rust/ffi/`)

- Pila principal invitada ampliada de `256 KiB` a 4 MiB (`kGuestStackPages=1024`) para soportar el marco de `384 KiB` en `offset=0xb50714`.
- Blindaje `is_range_readable(ctx->Rip)` en `VehGuard::try_emulate_fs_instruction` y captura de `RBP` / `Caller [RBP+8]`.
- Telemetría FFI y CLI extendida (`YoteiBootProbeReport` + `--boot-probe`) con métricas de `VideoOut`, `AGC/AgcDriver`, `AudioOut2` y rutas únicas etiquetadas en `/app0/`.

### Hito de arranque, bloqueos y verificación

- Hito (`docs/phase8_videoout_subsystems_report.md`): en `--boot-probe --lle-libc --threads --max-hle-calls 32768 --timeout-ms 5000`, `34` hilos reales (`0` fallos), `31.330` despachos (`0` fallbacks genéricos), `8` framebuffers `3840x2160` en `libSceVideoOut`, `1 DCB + 2 ACB` (`606` paquetes PM4), `1.er` flip completado (`flips=1`), `26.906.034 B` leídos en solo lectura (`writes_rejected=0`) y parada cooperativa limpia en `offset=0xe245b2` (`caller_offset=0xec76fa`).
- Bloqueos superados: `BLK-016`, `BLK-017`, `BLK-018` y `BLK-019` en `BLOQUEOS_SUPERADOS.md`.
- Verificación: `47/47` tests de Rust en verde (`cargo test --workspace`), smoke test Vulkan 1.3 con `0` warnings/errores de `VK_LAYER_KHRONOS_validation` (`scripts\build.cmd --run`), y sondas `--boot-probe` / `--boot-probe --lle-libc --threads` en exit code `0`.

## [pre-v0.08] - 2026-12-16

Octavo corte: multihilo real Win32 para `scePthreadCreate` con `TlsContext`/DTV/`VehGuard` por hilo, motor de sincronización real sin lock global (`SyncEngine`), lectura SSD nativa PS5 APR (`14` `sceKernelApr*`) + `libSceAmpr` (`10` NIDs) en modo solo lectura (`26.905.706 B` leídos, `1.482` shaders AGC, `33` workers Win32 con `0` fallos) y avance hasta la nueva frontera limpia `offset=0x16c2884` alcanzando `libSceVideoOut` y `libSceAudioOut2`.

### Multihilo real Win32 y aislamiento por hilo (`cpp/abi-sys/guest_threads`, `veh_guard`, `tls_context`)

- Nuevo `GuestThreadManager`: crea hilos nativos Win32 reales (`2 MiB` pila host) para `scePthreadCreate` con pilas invitadas dedicadas y página de guarda inferior `PAGE_NOACCESS`, clonando `TlsContext` + DTV multimódulo independiente por hilo (`initialize_from_template`, `errno` privado en `fs:[0x30]`, `guest_tid` único) y apagado cooperativo anti-UAF `shutdown_and_join_all()`.
- `VehGuard` único por proceso reentrante mediante `thread_local GuestThreadVehState*`, `std::shared_mutex` en trampas `INT3` de `0F 05`, `demand_commit` thread-safe, aislamiento de fallos por hilo trabajador, soporte de `scePthreadExit` y watchdog cooperativo `--timeout-ms` restringido estrictamente a rangos de código invitado puro.
- Nuevas flags CLI `--threads` / `--no-threads` / `--timeout-ms` y autotest multihilo C++ determinista (`MT: Win32 GuestThreads OK`, 2 hilos SysV, mutex `400/400`).

### Concurrencia y sincronización real (`rust/hle/src/sync.rs`, `rust/ffi/`)

- `YoteiRuntime` thread-safe con `Mutex<HleDispatcher>` + `Arc<SyncEngine>` y patrón `PendingBlockingOp` ejecutado fuera del lock global en rebanadas cooperativas de `5 ms` (`stop_requested` + deadline `--timeout-ms`).
- Primitivas reales del SO por dirección/handle invitado: `GuestMutex` (Normal, Recursive, ErrorCheck y `Adaptive` devolviendo `SCE_KERNEL_ERROR_EDEADLK` inmediato en auto-relock), `GuestCond`, `GuestRwLock`, `GuestEventFlag`, `GuestSema`, `GuestEqueue` (`sceKernelWaitEqueue`/`TriggerUserEvent`) y `sleep_cooperative`.

### Lectura SSD nativa PS5 APR y `libSceAmpr` (`rust/hle/src/ampr.rs`, `kernel.rs`, `vfs.rs`, `guest_heap.rs`)

- Cobertura ampliada a 727 NIDs registrados / 577 handlers implementados en 26 módulos: `14` NIDs `sceKernelApr*` en `libkernel` y nuevo módulo `libSceAmpr` (`10` NIDs resueltos por SHA-1) sobre `ReadOnlyVfs` estrictamente solo lectura (`/app0/`, `writes_rejected=0`).
- Puente SysV de 8 argumentos en `cpp/abi-sys/phase4_probes.cpp` (`RDI..R9` + `[guest_rsp+8]`/`[guest_rsp+16]`) capturando el 7.º parámetro `file_offset` de `sceAmprAprCommandBufferReadFile`.
- Soporte de subrangos de `16 KiB` sobre bloques `64 KiB` en `GuestAllocator::map_fixed_region` vía `VirtualQuery` (`sceKernelBatchMap`) y blindaje `ensure_guest_range_writable` para evitar AVs bajo `Mutex<HleDispatcher>`.

### Avance real de arranque (`docs/phase7_multithread_report.md`)

- En `--boot-probe --lle-libc --threads --max-hle-calls 16384 --timeout-ms 3000`: `33` hilos Win32 reales creados (`0` fallos, `34` hilos activos), `12.014` despachos, `1.482` shaders AGC, `14` archivos / `26.905.706 B` (~25,7 MiB) leídos en solo lectura (`all_shaders.xpps`, `all_shaders.texmeshman`, `lang_english_audio.xpps`, `pulse.sprig.*`, `/app0/sounds/scream/_generated/buss_config.bus`), `841` accesos `FS:`, `1.368` `demand_commits` y nueva frontera limpia en `offset=0x16c2884` (`R9=0xffffffff`) tras contactar `libSceVideoOut`, `libSceAudioOut2`, `libSceNet`, `libSceRtc` y `libSceGameUpdate`.

### Bloqueos superados (`BLOQUEOS_SUPERADOS.md`)

- `BLK-014`: espera bloqueante real en `GuestEqueue`, corrección de auto-deadlock en `MutexKind::Adaptive` (`0x16818d3`) y watchdog cooperativo en `VehGuard` para bucles puros de código invitado bajo `--timeout-ms`.
- `BLK-015`: corrección del deadlock por AV bajo `Mutex<HleDispatcher>` en `sceKernelAprWaitCommandBuffer` y soporte de subrangos `16 KiB` en `sceKernelBatchMap` (`map_fixed_region` + `ensure_guest_range_writable`).

### Verificación

- 43/43 tests de Rust en verde (`cargo test --workspace`, 0 warnings), autotest multihilo C++ OK (`400/400`), smoke test Vulkan 1.3 con 0 warnings de `VK_LAYER_KHRONOS_validation` (`SMOKE TEST OK`, exit code 0) y sondas `--boot-probe` / `--boot-probe --lle-libc` (`--threads` y `--no-threads`) en exit code 0.

## [pre-v0.07] - 2026-12-16

Séptimo corte: telemetría forense circular de 64 entradas, resolución de las fronteras convergentes de AGC (`0x16cbf19` y `0x16b4e19`), VFS estrictamente solo lectura `/app0/`, expansión a 25 módulos HLE (`0` fallbacks) y entrada de `eboot.bin` a `main()` con 577 shaders AGC registrados y espera cooperativa sin crashes en `sceKernelUsleep(1000)` (`offset 0x109c3ba`).

### Telemetría forense circular (`rust/hle/`, `rust/ffi/`, `cpp/abi-sys/`)

- Conversión de `slot_trace_detailed` a `VecDeque` circular de 64 entradas (`DEFAULT_RING_TRACE_CAPACITY`) con secuencia global `call_seq`, resumen de fallbacks/stubs (`unimplemented_summary()`) e histograma global (`nid_histogram()`).
- Captura de `pre_rip_bytes[32]` (`[RIP-32..RIP)`) en `VehFaultReport` y métricas de VFS `/app0/` y `scePthreadCreate` expuestas en `YoteiBootProbeReport`.

### Resolución de fronteras AGC (`rust/hle/src/agc.rs`, `rust/hle/src/agc_driver.rs`)

- `libSceAgc::2JtWUUiYBXs` (`hle_agc_get_property_table`): aloja la tabla de propiedades AGC en `GuestAllocator`, resolviendo la frontera convergente `rip_offset=0x16cbf19` (`RAX=0x0`).
- `libSceAgc::f3dg2CSgRKY` (`hle_agc_create_shader`): aloja un descriptor `Shader` de `256 B` (`header` en `+0x00`, `code` en `+0x10`, tamaño en `+0x44`), resolviendo la frontera `rip_offset=0x16b4e19`.
- `sceAgcDriverRegisterOwner` (`X-Nm5KLREeg`) y `sceAgcDriverRegisterResource` devolviendo handles válidos.

### VFS estrictamente solo lectura `/app0/` (`rust/hle/src/vfs.rs`, `libc.rs`, `kernel.rs`)

- Mapeo `/app0/...` -> `game_root_dir` bloqueando escapes `..` (`ENOENT`) y rechazando cualquier intento o flag de escritura con `EROFS` (`30` / `0x8002001E`).
- Integración completa con `stdio` (`fopen`/`fclose`/`fread`/`fwrite`/`fseek`/`ftell`/`feof`, además de `snprintf`/`sprintf`) y `libkernel` (`sceKernelOpen`/`Close`/`Read`/`Write`/`Lseek`/`Stat`/`Fstat` y variantes POSIX `_open`/`_read`/`_close`/`_write`/`lseek`).
- Lectura real verificada de `5.736.808` bytes (`cache_ps5/playgo.pgm` y `ui/vshell/content_ps5/save_icon.png`) con `writes_rejected=0`.

### Subsistemas `libSce*` y `libkernel` (698 NIDs / 531 handlers en 25 módulos)

- Tabla real `loaded_sysmodules` en `libSceSysmodule` (`SCE_SYSMODULE_ERROR_UNLOADED`).
- 16 subsistemas en `rust/hle/src/subsystems.rs` (`CommonDialog`, `UserService`, `Pad`, `SystemService`, `PlayGo`, `AppContent`, `NetCtl`, `OpenPsId`, `NpEntitlementAccess`, `Coredump`, `GameLiveStreaming`, `SaveData_native`, `Share`, `NpGameIntent`, `NpTrophy2`, `NpUniversalDataSystem`).
- `scePthreadCreate` (24 solicitudes rastreadas en arranque real) y primitivas adicionales de `pthread`/reloj/memoria (`sceKernelReadTsc`, `scePthreadCond*`, `scePthreadRwlock*`, `scePthreadGetthreadid`, `_nanosleep`, `sceKernelInternalMemoryGetModuleSegmentInfo`).

### Hito de arranque (`docs/phase6_init_main_report.md`)

- Fin de `.init_array`, entrada real a `main()`, 577 shaders AGC registrados, 209 accesos `FS:` emulados, 0 fallbacks genéricos y espera cooperativa sin crashes en `sceKernelUsleep(1000)` (`offset 0x109c3ba`) bajo `--boot-probe --lle-libc --max-hle-calls 16384`.

### Bloqueos superados (`BLOQUEOS_SUPERADOS.md`)

- `BLK-012`: búfer circular HLE y resolución de `rip_offset=0x16cbf19` (`libSceAgc::2JtWUUiYBXs`).
- `BLK-013`: resolución de `rip_offset=0x16b4e19` (`libSceAgc::f3dg2CSgRKY`), VFS solo lectura `/app0/` y subsistemas `libSce*`.

### Verificación

- 40/40 tests de Rust en verde (`cargo test --workspace`), smoke test Vulkan 1.3 con 0 warnings de `VK_LAYER_KHRONOS_validation` (`SMOKE TEST OK`, exit code 0) y sondas `--boot-probe` / `--boot-probe --lle-libc` (normal y `16384`) en exit code 0.

## [pre-v0.06] - 2026-12-16

Sexto corte: cobertura HLE al 100% de los imports de `libc.prx` con `GuestAllocator`, loader multimódulo con LLE real de `sce_module/libc.prx`, DTV multimódulo + despachador `sysvec` + `demand_commit`, cruce de `rip_offset=0x167348c` y convergencia en la nueva frontera `rip_offset=0x16cbf19`.

### Cobertura HLE ampliada y `GuestAllocator` (`rust/hle/`)

- Ampliación a 641 NIDs registrados y 442 handlers implementados en 8 módulos (`libSceAgc`, `libSceAgcDriver`, `libScePsml`, `libSceVideoOut`, `libkernel`, `libSceSysmodule`, `libc`/`libSceLibcInternal`, `libSceLibcInternalExt`), cubriendo el 100% de los imports de `libc.prx` (`116/116`).
- Nuevo `GuestAllocator` respaldado por `VirtualAlloc` con arenas de 4 MiB, `map_fixed_region` (`sceKernelBatchMap`), página de globals (`errno`, `SceProcParam`, `_sceLibcParam`, `stdio`) y bloques reales de 128 B alineados a 16 para objetos `pthread`.

### Loader multimódulo y LLE real de `sce_module/libc.prx` (`rust/loader/`, `rust/ffi/`)

- Soporte `module_id` (`eboot.bin=1`, `libc.prx=2`), relocalizaciones `R_X86_64_DTPMOD64` (`3/3`) y `R_X86_64_DTPOFF64`.
- Índice de 2.949 exports en `DT_SYMTAB` de `libc.prx`, enlace directo de 134 entradas GOT `JMPREL` y 123 relocalizaciones de datos de `eboot.bin` hacia `libc.prx` nativo.
- Segundo `AbiTrampolinePool` W^X dedicado para los 114/114 slots `JMPREL` propios de `libc.prx`.

### DTV multimódulo, `sysvec` y `demand_commit` (`cpp/abi-sys/`)

- DTV multimódulo en `fs:[0x08]` con capacidad para hasta 31 módulos (`eboot.bin` 392 B + `libc.prx` 1.128 B) sincronizado con `__tls_get_addr`.
- Despachador `sysvec` PS5/FreeBSD con 9 syscalls (`getpid`, `munmap`, `mprotect`, `sysarch`, `clock_gettime`, `issetugid`, `sigprocmask`, `thr_self`, `mmap`) sobre 36+4 trampas `0F 05` restaurables en `VehGuard`.
- Paginado bajo demanda `demand_commit` en `VehGuard` y nuevas flags CLI `--lle-libc` y `--max-hle-calls`.

### Avance real de arranque (`docs/phase5_lle_boot_report.md`)

- Cruce de la frontera previa `rip_offset=0x167348c` tanto en modo HLE (`--boot-probe`) como en modo LLE (`--boot-probe --lle-libc`), completando 1.024 llamadas limpias por defecto (`BOOT PROBE OK`, exit code 0).
- En sonda profunda (`--max-hle-calls 8192`), ambos modos emulan 8 accesos `FS:` y convergen en la nueva frontera `rip_offset=0x16cbf19` (`mov ecx, [rax+0x38]` con `RAX=0x0`, `addr=0x38`).

### Bloqueos superados (`BLOQUEOS_SUPERADOS.md`)

- `BLK-010`: ajuste de firma del detector de bucles en `HleDispatcher` y respaldo `sceKernelBatchMap` + `demand_commit` para el `mspace` nativo en `0x10_0000_0000`.
- `BLK-011`: respaldo real de 128 B en `GuestAllocator` para `ScePthreadMutex*` y primitivas de sincronización.

### Verificación

- 37/37 tests de Rust en verde (`cargo test --workspace`), smoke test Vulkan 1.3 con 0 warnings de `VK_LAYER_KHRONOS_validation` (`SMOKE TEST OK`, exit code 0) y `--boot-probe` / `--boot-probe --lle-libc` en exit code 0.

## [pre-v0.05] - 2026-12-15

Quinto corte: almacenamiento en disco `H:`, capa ABI SysV AMD64 <-> Win64 + TLS + VEH, enlace vivo de `715` slots `JMPREL`, primer salto real controlado a `e_entry` (`0x70`) con `41` llamadas HLE, diagnóstico LLE de `sce_module/libc.prx` y nueva sección de estado de arranque en `README.md`.

### Almacenamiento en disco `H:` (`ca9dd06`)

- Redirección de `pipelines.vkcache` (`22.088` B), temporales `TEMP`/`TMP` y `CARGO_TARGET_DIR` hacia `H:\PC Ports Rooms\PS5\Ghost of Yotei\_yotei_vk_cache\` (`runtime/`, `build_tmp/`, `cargo_target/`), manteniendo solo lectura estricta sobre `Data/`, `SHA-256.txt` y el `.pkg` original.

### Capa ABI SysV AMD64 <-> Win64, TLS y VEH (`0d0f93e`, `9d0e8c8`)

- `AbiTrampolinePool` con thunks W^X Win64 <-> SysV AMD64 (preserva `RDI`/`RSI`/`XMM6..15`, despachador común con shadow space y `call_sysv_on_stack` sobre pila invitada dedicada).
- `TlsContext` Variante II desde `PT_TLS` real de `eboot.bin` (`filesz=92`, `memsz=392`, `fs:[0x28]=0x594F5445495F474F`) con validación de offsets `FS:` con signo (`[tls_start .. tcb+512)`).
- `VehGuard` con emulación `FS:` con signo (offsets positivos TCB y negativos `PT_TLS`), detección determinista de `syscall` `0F 05` vía trampa `INT3` (en Windows x64 no genera excepción), parada controlada por límite HLE y recuperación sin crash vía `RtlRestoreContext`.

### Enlace vivo `JMPREL`, HLE y primer salto real a `e_entry`

- `715/715` GOT `JMPREL` parcheadas con thunks W^X; `libSceSysmodule` agregado (`246` NIDs registrados / `72` handlers implementados en `6` módulos).
- `--boot-probe` ejecuta `e_entry` (`0x70`) bajo `VehGuard` + `TlsContext` + thunks con bloque `entryParams` alineado a 16 B y pila invitada de `256 KiB` + guarda: `41` llamadas HLE (incluyendo `scePthreadMutexattrInit`, `scePthreadMutexInit` y `scePthreadMutexattrDestroy`) hasta parada controlada en `rip_offset=0x167348c` (`mov [rax], rcx` con `RAX=0x0`) por un fallback de `libc` que devolvió puntero nulo.
- `--boot-probe` imprime además los primeros `32` bytes de `DT_INIT` (`0x10`) y `e_entry` (`0x70`), traza HLE completa (`YoteiSlotTraceEntry`), contadores `FS:` TCB/`PT_TLS` y punto forense de detención.

### Diagnóstico LLE de `sce_module/libc.prx` (`docs/phase4_abi_boot_report.md`)

- `5` `PT_LOAD`, `e_entry=0x0`, `PT_TLS` `384/1128/16`, `2.882` `R_X86_64_RELATIVE`, `3` `GLOB_DAT`, `3` `R_X86_64_DTPMOD64` pendientes y `46/116` NIDs cubiertos (`70` faltantes).

### Correcciones técnicas (`BLOQUEOS_SUPERADOS.md` `BLK-007`..`BLK-009`)

- Fix ABI `{0x49, 0xB8}` en el despachador común SysV->Win64 (el literal decimal `{49, 0xB8}` emitía `xor`).
- Combinación OR de permisos `PT_LOAD` por página en `rust/loader/src/memory_map.rs`, evitando la degradación de la página `0x6fc8000` compartida entre `PT_LOAD[7]` y `PT_LOAD[8]`.

### Documentación y gobernanza

- Nueva sección `"Estado Actual y Progreso de Arranque"` en `README.md` y obligación de actualizarla en cada release en `AGENTS.md` §5.

### Verificación

- 32/32 tests de Rust en verde, autotests ABI/TLS/VEH deterministas OK, 3 frames Vulkan 1.3 con 0 warnings de validación (`SMOKE TEST OK`, exit code `0`) y `--boot-probe` con `BOOT PROBE OK` (exit code `0`, `41` llamadas HLE, parada controlada en `0x167348c`).

## [pre-v0.04] - 2026-12-15

Cuarto corte: traductor real RDNA2 (GFX10.3) -> IR SSA -> SPIR-V 1.6, caché de pipelines en 3 etapas con cabecera versionada `YVKC`, primer dibujo real en Vulkan 1.3 Dynamic Rendering y reporte de reconocimiento de shaders.

### Traductor RDNA2 a SPIR-V 1.6 (`rust/shader-lifter`)

- Decodificador binario GFX10.3 de 32 y 64 bits (`rdna2_decode.rs`: `SOPP`, `SOPK`, `SOP2`, `SOP1`, `SOPC`, `VOP1`, `VOP2`, `VOP3A/B`, `EXP` y palabras literales `0xFF`), seguro ante opcodes desconocidos o truncados.
- Representación intermedia SSA tipada (`ir.rs`) modelando `SGPR`/`VGPR`, `PushConstant` de 16 bytes, `VertexIndex`, `FragCoord` y exportaciones `EXP`.
- Emisor binario SPIR-V 1.6 (`spirv_emit.rs`) validado formalmente con `spirv-val.exe --target-env vulkan1.3`.
- Ensamblador de muestras RDNA2 (`rdna2_asm.rs`) para `Vertex`, `Fragment` y `Compute` y clave determinista FNV-1a 64-bit con `LIFTER_ABI_HASH` (`cache_key.rs`).

### Frontera FFI (`rust/ffi/` -> `cpp/include/yotei_core.h`)

- Nuevos tipos C planos `YoteiShaderStage` y `YoteiLiftStats` y nuevas funciones exportadas `yotei_lifter_abi_hash`, `yotei_lift_shader_stage` y `yotei_sample_rdna2_shader`, conservando `yotei_lift_shader` con emisión de módulo SPIR-V 1.6 completo.

### Pipeline Cache en 3 etapas (`cpp/vk-cache/`)

- Cabecera binaria `YvkcHeader` (`"YVKC"`, 48 bytes) con `LIFTER_ABI_HASH`, `vendorID`, `deviceID` y `pipelineCacheUUID`.
- Pool acotado de 4 workers compilando contra `VkPipelineCache` temporales y fusionando vía `vkMergePipelineCaches` bajo `std::mutex`.
- Etapas `ColdPrecompile`, `LoadingScreen` (con progreso atómico) y `AsyncBackground` operativas, con persistencia en `cache/pipelines.vkcache` (`22.088` bytes y cache hit `YVKC` verificado).

### Primer dibujo real levantado desde RDNA2 (`cpp/gpu-vk/`, `cpp/main.cpp`)

- Nuevo `VkLiftedPipeline` sobre Vulkan 1.3 Dynamic Rendering (`VK_FORMAT_B8G8R8A8_SRGB` sin `VkRenderPass`), push constants de 16 bytes compartidos y `vkCmdDraw(3, 1, 0, 0)` verificado en modo smoke (3 frames) y `--window` (2.160 frames).

### Reconocimiento de shaders en solo lectura (`docs/phase3_shader_report.md`)

- Hallazgos documentados en solo lectura sobre `eboot.bin` (`libSceAgc`, estructuras de shader y mesh/compute), `fakelib/libSceAgc.sprx`, `cache_ps5/all_shaders.xpps` (cabecera `KCAP` y tabla de 647 entradas) y `all_shaders.texmeshman` (`FNMS`), además del conteo de `8.956` archivos `.xpps`.

### Correcciones y bloqueos superados (`BLOQUEOS_SUPERADOS.md`)

- Registro `BLK-006`: diagnóstico y aislamiento de la capa implícita externa `VK_LAYER_RTSS` vía `VK_LOADER_LAYERS_DISABLE=VK_LAYER_RTSS` para mantener 0 warnings/errores en `VK_LAYER_KHRONOS_validation` sobre swapchain `VK_FORMAT_B8G8R8A8_SRGB`.

### Verificación

- 30/30 tests de Rust en verde (`cargo test --workspace`) y ejecución limpia en NVIDIA GeForce RTX 3070 Ti tanto en smoke test (`SMOKE TEST OK`, exit code 0) como en `--window` (2.160 frames, 0 warnings/errores de validación).

## [pre-v0.03] - 2026-12-14

Tercer corte: despacho dinámico Vulkan con `volk`, ventana Win32 + swapchain Vulkan 1.3 Dynamic Rendering, mapeo virtual y relocalización `RELA`/`JMPREL` de `eboot.bin`, catálogo real de 721 NIDs y despachador HLE por `(módulo, nid)`.

### Despacho Vulkan y gráficos (`cpp/gpu-vk/`, `CMakeLists.txt`, `README.md`)

- Integración de `volk` (`vulkan-sdk-1.4.363.0`, MIT) vía CMake `FetchContent` con `VK_NO_PROTOTYPES` y `VmaVulkanFunctions` dinámicos, desacoplando `yotei_vk.exe` del enlace estático con `vulkan-1.lib`.
- Ventana Win32 nativa `1280x720` (`cpp/gpu-vk/win32_window.{hpp,cpp}`) y swapchain Vulkan 1.3 (`cpp/gpu-vk/vk_swapchain.{hpp,cpp}`) con Dynamic Rendering (`vkCmdBeginRendering`/`vkCmdEndRendering`) y `synchronization2` (`vkCmdPipelineBarrier2`/`vkQueueSubmit2`), 2 frames in flight, recreación automática ante resize/`OUT_OF_DATE`/`SUBOPTIMAL`, modo smoke por defecto (3 frames) y modo interactivo `--window`.

### Memoria virtual y relocalización (`rust/loader/src/memory_map.rs`)

- Reserva y compromiso virtual en Windows vía `VirtualAlloc` alineado a 64 KiB (`122.355.712` bytes para `eboot.bin`), copia de los 5 `PT_LOAD` desde bloques SELF `0x800` y puesta a cero de `.bss`.
- Parcheo de `209.666` relocalizaciones `R_X86_64_RELATIVE`, `121` `R_X86_64_64` y `3` `R_X86_64_GLOB_DAT`, enlace de `715` entradas `JMPREL` (`R_X86_64_JUMP_SLOT`), aplicación de permisos finales por segmento con `VirtualProtect` y liberación RAII con `VirtualFree(..., MEM_RELEASE)` sin saltar a `e_entry`.

### Catálogo de NIDs y HLE base (`rust/hle/`, `docs/phase2_nid_catalog.md`)

- Catálogo completo de 721 NIDs importados en 51 módulos (`136` resueltos por SHA-1 más `29` NIDs propios de `libSceAgcDriver` en `libSceAgc.sprx`).
- Despachador `HleDispatcher` por `(módulo, nid)` con `244` NIDs registrados y `70` handlers activos en `libSceAgc` (`71`), `libSceAgcDriver` (`36`), `libScePsml` (`13`), `libSceVideoOut` (`15`) y `libkernel` (`109`), más fallback seguro `0` (`SCE_OK`).

### FFI (`rust/ffi/`, `cpp/include/yotei_core.h`, `cpp/main.cpp`)

- Exposición de `yotei_runtime_map_and_relocate_eboot` y `YoteiMapReport` en la frontera C plana y reporte completo en el smoke test de `cpp/main.cpp`.

### Verificación

- 23 tests de Rust en verde (`cargo test --workspace`), compilación limpia y 3 frames presentados en NVIDIA GeForce RTX 3070 Ti con `VK_LAYER_KHRONOS_validation` ON y 0 warnings/errores (`SMOKE TEST OK`, exit code 0).

## [pre-v0.02] - 2026-12-14

Segundo corte: loader SELF/ELF64 completo + tabla dinámica SCE/NID, corrección de `PT_SCE_PROC_PARAM` y cierre limpio de Fase 1.

### Loader SELF/ELF64 (`rust/loader`)

- Parser de solo lectura en 4 submódulos: `self_container` (cabeceras SELF, magics `0x4F153D1D` y `0x5414F5EE`, 12 entradas), `elf64` (ELF64 en `0x1A0`, 14 Program Headers: 5 `PT_LOAD` con span virtual de 122.307.176 B, `PT_TLS` de 392 B, `PT_SCE_PROC_PARAM` con entry_count=5 y SDK 9.04 `0x09040001`), `sce_dynamic` y `image_plan` (plano virtual desde `PT_LOAD`, con validación de traslapes).
- Corrección quirúrgica de `PT_SCE_PROC_PARAM`: `+0x0C` es `entry_count` (5) y `+0x10` es el `sdk_version` real (`0x09040001` = SDK 9.04); antes se exponía el entry_count como SDK.

### Tabla dinámica SCE y NIDs

- 239 entradas `PT_DYNAMIC`, 50 módulos requeridos (`DT_NEEDED`), 50 import libs, 721 símbolos indefinidos, 209.790 RELA y 715 JMPREL, con atribución por sufijo base64 `#X#Y` (Top: libc 138, libkernel 109, libSceAgc 71, libSceAmpr 60).

### FFI y HLE

- `YoteiImageSummary` + `yotei_runtime_inspect_eboot` en `rust/ffi` (resumen plano de `eboot.bin` a C++), sincronización dinámica de módulos en `rust/hle` (`sync_with_loader_modules` con las librerías reales del loader) y salida del resumen en el smoke test de `cpp/main.cpp`.

### Análisis y planificación

- Análisis de los 4 módulos locales (`.prx`/`.sprx`) en [`docs/phase1_loader_report.md`](docs/phase1_loader_report.md) y plan de Fase 2 en `SIGUIENTE_PASO.md` (Agc primero, luego AgcDriver/Psml; LLE de `libc.prx` pospuesto a Fase 4).

### Gobernanza

- Reinicio de Compactaciones a `0/4` en cada nueva sesión/cierre limpio (§1.4); reseteo total de `SESION_ACTUAL.md` al cerrar fase/release y reporte temporal local `Reporte fin de Fase.MD` ignorado en git (§1.5). Entrada de `.gitignore` para ese reporte.

### Verificación

- 20+ tests de Rust en verde (`cargo test --workspace`) y smoke test en RTX 3070 Ti con `VK_LAYER_KHRONOS_validation` ON y 0 warnings (`SMOKE TEST OK`, exit code 0, `sdk_version=0x09040001`).

## [pre-v0.01] - 2026-12-14

Primer corte público del bootstrap híbrido y del reconocimiento de Fase 0.

### Arquitectura y Runtime

- Bootstrap híbrido C++20 + Rust `staticlib` (`yotei_core`) con puente FFI C plano y generación de cabecera vía cbindgen 0.27; propiedad estricta de memoria (Rust asigna y libera todo lo que cruza la frontera).
- Backend Vulkan 1.3 + VMA 3.1.0: instancia con `VK_LAYER_KHRONOS_validation` + `VK_EXT_debug_utils` en Debug, selección de GPU con `dynamicRendering`, `synchronization2`, `bufferDeviceAddress`, `descriptorIndexing` y `timelineSemaphore`.
- Detección y habilitación dinámica de `VK_EXT_descriptor_buffer` y `VK_EXT_memory_budget` (presupuesto real de VRAM con fallback del 85%).
- Colas dedicadas Graphics / Async Compute / Transfer DMA con fallback a graphics cuando no existen colas dedicadas.
- `PipelineCacheManager` en disco (`cache/pipelines.vkcache`) con 3 etapas de compilación: `ColdPrecompile`, `LoadingScreen`, `AsyncBackground`.
- Crates del workspace: `yotei-ffi` (staticlib + cbindgen), `yotei-loader` (sondeo de solo lectura), `yotei-hle` (contexto y stubs de los 60 módulos `libSce*`), `yotei-shader-lifter` (stub SPIR-V 1.6 válido).

### Reconocimiento Fase 0 (solo lectura)

- Informe completo en [`docs/phase0_recon.md`](docs/phase0_recon.md), generado sin escribir nada dentro de `H:/PC Ports Rooms/PS5/Ghost of Yotei/`.
- Árbol de datos: 95.391 archivos / 197.767.112.917 bytes (184,18 GB); dominantes `cache_ps5/bitmaps/` (`.sps`), `cache_ps5/loc/` (`.larc`), `cache_ps5/meshes/` (`.xmesh`), `.xpps`, `sounds/` y `movies/` (`.bsf`).
- 4 módulos PRX/SPRX localizados: `fakelib/libSceAgc.sprx`, `fakelib/libSceAgcDriver.sprx`, `fakelib/libScePsml.sprx` y `sce_module/libc.prx`.
- `eboot.bin` (39.327.606 B): contenedor SELF (`4F 15 3D 1D`), 12 entradas SELF, ELF64 embebido en `0x1A0`, `ET_SCE_EXEC` x86-64, 14 program headers (5× `PT_LOAD`, `PT_TLS`, `PT_SCE_PROC_PARAM`, `PT_DYNAMIC` SCE de 239 entradas con NIDs SHA1, sin section headers).
- Superficie de 60 módulos `libSce*` principales (+ `libkernel`/`libc`); prioridad HLE: Agc/AgcDriver, Psml/Psr, VideoOut, Pad, AudioOut2 y Net.

### Correcciones y bloqueos superados

- `[BLK-001]` `cpp/futex_shim.cpp`: compatibilidad de `WaitOnAddress`/`WakeByAddressSingle`/`WakeByAddressAll` con Windows SDK 10.0.26100 delegando en `RtlWaitOnAddress`/`RtlWakeAddressSingle`/`RtlWakeAddressAll` de `ntdll` (ver `BLOQUEOS_SUPERADOS.md`).
- Corrección del `shift` en `scripts/build.cmd`: `ROOT` se captura con `%~dp0` antes de parsear argumentos, porque en `cmd.exe` `shift` también desplaza `%0` y rompía la ruta con `--run` (documentado como `[BLK-002]` en `BLOQUEOS_SUPERADOS.md`).

### Gobernanza y documentación

- `AGENTS.md`: constitución compartida OpenCode + Antigravity, regla de compactaciones `0/4` a `4/4` con Reconciliación Completa, barandillas y Política de Versionado y Push Gobernado.
- `.agent/rules/agents.md`: puntero mínimo para Antigravity hacia `AGENTS.md`.
- `SESION_ACTUAL.md`, `BLOQUEOS_SUPERADOS.md` (append-only), `SIGUIENTE_PASO.md`, `ESTADO_PROYECTO.md`, `README.md` y `CHANGELOG.md` (este archivo).
- `LICENSE`: Licencia Personal Source-Available (Todos los Derechos Reservados — Uso Personal y de Investigación).
- `scripts/build.cmd`: build unificado (MSVC `vcvars64` con fallback `vswhere`, CMake + Ninja condicional, `cargo test --workspace` y `--run` para el smoke test, con propagación del exit code real).

### Verificación

- 10 tests unitarios de Rust en verde (`cargo test --workspace`: 3 en `yotei-ffi`, 2 en `yotei-loader`, 3 en `yotei-hle`, 2 en `yotei-shader-lifter`).
- Smoke test `yotei_vk.exe` validado en NVIDIA GeForce RTX 3070 Ti con `VK_LAYER_KHRONOS_validation` ON, `SMOKE TEST OK`, exit code 0 y 0 warnings de validación.
- Compilación limpia con `scripts\build.cmd --run` (MSVC 19.52, CMake 4.5.1, Ninja 1.13.2, Vulkan SDK 1.4.363).
