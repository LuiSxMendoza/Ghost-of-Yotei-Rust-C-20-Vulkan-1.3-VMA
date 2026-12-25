# Fase 25 — Depth/Stencil Vulkan (`ABI v24`), cruce de `CSwReqWarp`, audio de menu y endurecimiento multihilo

- Version publicada: `pre-v0.26` (base `pre-v0.25` / `2f97e7f`, rama `master`)
- ABI de shaders vigente: `LIFTER_ABI_VERSION=24` (`abi=0xfd1e998f6932ac8c`)
- Tests Rust: `126/126` (`9` ffi + `71` hle + `16` loader + `30` shader-lifter, 0 fallos, 0 warnings)
- Estado de cierre: puertas Debug 1..4 y Release 120 s (`p25_fix2_rel_120.log`) completas con `EXIT=0`, `Validation: ON`, `validation_msgs=0`, `snap_miss=(disp=0,draw=0)`, `RESIDUAL_HITS=0` y 0 warnings de compilacion
- Ultima actualizacion: 2026-12-25

## 1. Resumen ejecutivo

La Fase 25 consolido tres avances estructurales que llevaron a `yotei-vk` desde el estancamiento previo en la carga inicial hasta cruzar `CSwReqWarp` (`pending=Some(0)`), cargar mas de 6400 archivos unicos del juego y reproducir en tiempo real el audio del menu de Ghost of Yotei con estabilidad multihilo sostenida:

- Frente A (Depth/Stencil Vulkan + `LIFTER_ABI_VERSION=24`): materializacion real de superficies Depth/Stencil (`depth_surface_cache_` cap 64), soporte de pases depth-only (`z_only`), `FragDepth`, estado dinamico de stencil, reversed-Z (`db_depth_clear=0.0f`), generacion compartida `global_gpu_write_gen_` y mini-compute de conversion D/S a `RGBA16_SFLOAT`+`STORAGE` (`ds_conv`) manteniendo intactos los bindings `0..6` de `Set 0`.
- Cruce de arranque (`CSwReqWarp`) y audio nativo endurecido: aceleracion en RAM `TLS-GS` (`patch_fs_zero_loads`, `veh_fs=0`), correcciones de ABI PS5 (`libScePad` `BLK-078`, `SceProcParam`/`SceLibcParam`, `libc.prx` `DT_INIT`, `stat`, `PlayGo`, `SaveDataDialog`, `NpUniversalDataSystem`, `AudioOut2` FIFO, `try_fast_path_agc`, `DRAW_INDEX_2`/`DRAW_INDEX_OFFSET_2`, pools PM4 `VecDeque`) y vendoring endurecido de `LibAtrac9` en `third_party/libatrac9/` eliminando los crashes `0xC0000409`/`0xC0000374`.
- Endurecimiento VEH y memoria virtual: eliminacion de la carrera concurrente de `demand-commit` (`BLK-081`), `GuestAllocator::unmap_range` con `MEM_DECOMMIT` parcial, emulacion fiel de `int 0x41` en modo PS5 retail manteniendo `int 0x42` como fallo fatal (`BLK-082`) y guardia anti-UAF en apagado con `unjoined > 0`.
- Fluidez de intro y contencion VFS/PM4 (`BLK-083`): migracion de `pipelines.vkcache` al SSD `G:\Ghost of Yotei`, refactor split-lock de VFS, frontera `min_live_op_seq` y skip PM4 durante `Videodec2` a pantalla completa, mas copia atomica de snapshots de draw dentro de `yotei_runtime_pm4_drain_batch` (`guest_blits: 122..164 -> 3040`, `snap_miss=(disp=0,draw=0)`, `VFS unique=6418`, `AudioOut2 nonzero=17361`, `WASAPI drops=0`).

## 2. Cambios principales por subsistema

### 2.1 GPU Vulkan y `shader-lifter` (`LIFTER_ABI_VERSION=24`)

- `rust/shader-lifter/src/{cache_key,ir,lib,spirv_emit}.rs`: soporte de `FragDepth` y bump a `LIFTER_ABI_VERSION=24` (30 tests validados con `spirv-val.exe --target-env vulkan1.3`).
- `cpp/gpu-vk/vk_cb_format.hpp`, `cpp/gpu-vk/vk_lifted_pipeline.{hpp,cpp}`, `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`: cache de superficies Depth/Stencil (`depth_surface_cache_`, cap 64), pases `z_only`, conversion D/S (`ds_conv`) a textura `RGBA16_SFLOAT` muestreada por pases posteriores, dynamic stencil state y sincronizacion por `global_gpu_write_gen_`.
- `rust/hle/src/pm4.rs`, `rust/ffi/src/lib.rs`, `cpp/main.cpp`: soporte real de `DRAW_INDEX_2`/`DRAW_INDEX_OFFSET_2`, `shader_code_sizes` sin truncado, pools PM4 sobre `VecDeque` (`4096`/`16384` en runtime, `1024` en tests).

### 2.2 HLE PS5, VFS y `LibAtrac9` vendoreado

- `rust/hle/src/subsystems.rs`: correccion de layouts PS5 en `libScePad` (`BLK-078`), `hle_playgo_get_chunk_id`, `OQ-dzhlnM28`, `libSceSaveDataDialog.native`, 4 stubs de `libSceNpUniversalDataSystem` y validacion de rangos escribibles en 13 funciones de usuario/sistema/PlayGo.
- `rust/hle/src/{kernel,libc,libc_internal,guest_heap,vfs,agc,agc_driver,audio_out2,dispatcher,lib}.rs`: `write_orbis_stat`, `SceProcParam`/`SceLibcParam` + `SceLibcHeapTraceInfo` + `hle_fread` EOF, `hle_batch_map` cap `65_536`, `GuestAllocator::unmap_range` parcial (`MEM_DECOMMIT`), `AudioOut2` FIFO pacing, `try_fast_path_agc`, validacion de rangos en `hle_kernel_read`/`hle_posix_read`/`hle_memcpy`/`hle_memmove`/`hle_memset*`/`hle_snprintf`/`hle_sprintf`/`hle_fread`.
- `third_party/libatrac9/` y `CMakeLists.txt`: vendoring local de `LibAtrac9` (MIT, 28 archivos fuente + `LICENSE`) con comprobaciones estrictas de limites (`InitBitReaderCxtBounded`, `DecodeBounded`, `double scales[MAX_QUANT_UNITS]`, clamps en `bit_allocation.c`, `quantization.c`, `huffCodes.c`, `scale_factors.c`, `unpack.c`, `band_extension.c`).
- `cpp/audio/atrac9_host_decoder.{hpp,cpp}`: `scratch_in_buf` con +16 B de padding cero, `DecodeBounded` verificando `bytes_used <= rem` y `reset_at9_dynamic_state` tras `!sf_ok`.

### 2.3 ABI SysV, VEH y multihilo Win32

- `cpp/abi-sys/{veh_guard,tls_context,abi_trampoline,guest_threads,phase4_probes}.{hpp,cpp}`:
  - Parcheo `TLS-GS` (`patch_fs_zero_loads`: `mov rax, fs:[0]` -> `gs:[TEB+TLS]`) y lectura segura en bordes de pagina (`copy_readable_code_bytes`).
  - Eliminacion del anillo `g_recent_demand_commits`; validacion directa de `MEM_COMMIT | MEM_PRIVATE` con limite anti-bucle por hilo y telemetria forense permanente del `MEMORY_BASIC_INFORMATION`.
  - Emulacion fiel de `int 0x41` (`cd 41`) en modo PS5 retail restringida a `guest_code_ranges_` (protegido por `std::shared_mutex`) con guardia anti-bucle y autotest `INT41/INT42`, manteniendo `int 0x42` y `ud2` como fallos fatales.
  - Guardia anti-UAF en apagado cuando `unjoined > 0`.

### 2.4 VFS split-lock, cache SSD y drenado PM4 atomico (`BLK-083`)

- `local_config.toml` y entorno `YOTEI_CACHE_DIR`: `YOTEI_CACHE_DIR` enrutado a `G:\Ghost of Yotei` (SSD `ADATA SU630`) mediante configuracion local ignorada por git para evitar que `pipelines.vkcache` (`38,713,893` B actual) compita con las lecturas de `H:` (`ST2000LM007-1R8174`, HDD SMR 5400 RPM); `scripts/build.cmd` permanece portable sin ruta hardcodeada a `G:\Ghost of Yotei`.
- `cpp/gpu-vk/vk_context.{hpp,cpp}` y `cpp/gpu-vk/vk_swapchain.cpp`: `non_coherent_atom_size_` y `vmaFlushAllocation` acotado al rango ocupado alineado.
- `rust/hle/src/{vfs,sync,libc,kernel}.rs`: split-lock VFS (`VfsShared`, `VfsPathTracker`, cache de metadatos solo lectura, `AprRegistry`, `Vfs*Job`), limpieza de `aio_complete_read` muerto y correccion de `SCE_KERNEL_ERROR_ENOENT`.
- `rust/hle/src/pm4.rs`: `min_live_op_seq`, `advance_all_drained_to_latest()`, `copy_draw_snapshot_all()` y test `fase25_min_live_op_seq_evita_starvation_asimetrica`.
- `rust/ffi/src/lib.rs` y `cpp/main.cpp`: filtrado `op_seq < pm4.min_live_op_seq` y copia atomica de snapshots de draw (`srt`, `primary_v`, `vs_v[0..4]`, `index_buf`) bajo el mismo lock de `yotei_runtime_pm4_drain_batch` (eliminando `yotei_runtime_pm4_copy_draw_snapshots_batch`), `yotei_runtime_pm4_advance_all_drained`, skip de PM4 durante `has_valid_video_rgba && !has_valid_guest_rgba` y throttle `pm4_has_more_streak`.

## 3. Validacion y resultados de puertas de cierre

- Higiene de sondas: `RESIDUAL_HITS=0` para `[SONDA` y `YOTEI_DISABLE_` en `cpp/` y `rust/`.
- `cargo test --workspace`: `126/126` tests en verde (`9+71+16+30`), `0` fallos, `0` warnings (`EXIT=0`).
- Puertas Debug secuenciales post-fix (`p25_fix2_debug_gate{1..4}.log`) con `VK_LOADER_LAYERS_DISABLE=~implicit~` y `YOTEI_CACHE_DIR=G:\Ghost of Yotei` (`0` warnings MSVC/Rust, `Validation: ON`, `validation_msgs=0`):
  - Gate 1 (`scripts\build.cmd --run`, `p25_fix2_debug_gate1.log`): `EXIT=0`, `Cache dir: G:\Ghost of Yotei`, `Validation: ON`, `INT41/INT42: int41_noop=OK (ret=42, traps=1) | int42_fault=OK`, `SMOKE TEST OK`.
  - Gate 2 (`--boot-probe`, `p25_fix2_debug_gate2.log`): `EXIT=0`, parada controlada `max_hle_calls`, `int41_traps=0`, `BOOT PROBE OK`.
  - Gate 3 (`--boot-probe --lle-libc --threads --timeout-ms=15000`, `p25_fix2_debug_gate3.log`): `EXIT=0`, `fallos=0`, `unjoined=0`, `int41_traps=0`, `BOOT PROBE OK`.
  - Gate 4 (`--boot-window-smoke --auto-close --timeout-ms=30000`, `p25_fix2_debug_gate4.log`): `EXIT=0`, `Cache dir: G:\Ghost of Yotei`, `Validation: ON`, `fallos=0`, `unjoined=0`, `int41_traps=0`, `snap_miss=(disp=0,draw=0)`, `undrained_drops=(draw=0,disp=0,gds=0)`, `validation_msgs=0`, `BOOT WINDOW OK`.
- Build Release (`scripts\build.cmd --release`, `p25_fix2_release_build.log`): `EXIT=0`, `0` warnings.
- Comparativa Release 120 s (`--boot-window --auto-close --timeout-ms=120000`):
  - Base pre-fix (`p25_final_rel_120.log`, `p25_final_rel_120_b.log`): `guest_blits=122..164`, `VFS unique=3779..4656`, `AudioOut2 nonzero=3067`, `WASAPI drops=0 underruns=7..66`, `snap_miss=(disp=0,draw=308..392)`, `validation_msgs=0`.
  - Fix intermedio (`p25_fix_rel_120.log`, `p25_fix_rel_120_b.log`): `guest_blits=2907..3054`, `VFS unique=2452..5815`, `WASAPI drops=0 underruns=0..1`, `snap_miss=(disp=0,draw=306..221218)` (regresion localizada en segundo lock de snapshots de draw).
  - Final post-fix (`p25_fix2_rel_120.log`, `122.8 s`, `EXIT=0`): `Cache dir: G:\Ghost of Yotei`, `flips=5023` (`VideoOut flips=7670`), `guest_blits=3040`, `cb0_blits=1955`, `cb0_surfaces=256`, `ds_surfaces=9`, `VFS opens_ok=14913 unique=6418 not_found=1 writes_rejected=0` (`6410396135` B / `6.41 GB`), `Videodec2 frames_decoded=582` (`1920x1080`), `AudioOut2 nonzero=17361` (`peak=0.533`, `rms=0.004`, `at9_sf_ok=89707`, `at9_sf_fail=21468`), `WASAPI drops=0 underruns=2`, `pm4_draws_vk=68626` (`z_only=28616`, `ds_conv=18736`, `idx=21381`), `pm4_dispatches_vk=240471` (`ind_vk=11304`, `ind_miss=3442`), `guest_pipes=122/122+cs=168/168`, `snap_miss=(disp=0,draw=0)`, `total_global=145031250`, `HLE fallbacks=2` (`libSceNpUniversalDataSystem::YE4dbtbz6OE`), `fallos=0`, `unjoined=0`, `int41_traps=0`, `validation_msgs=0`.
  - Evidencia previa de referencia (`p25z11_rel_120_{a,c,d}.log`): `3/3` con `EXIT=0`, `pending=Some(0)`, `VFS unique=6413..6424`, `at9_sf_ok=97302..110909`, `WASAPI drops=0`.

## 4. Frontera abierta para Fase 26

- Salida visual en `CB0` tras la cinematica: el presentador recibe `cb0_blits=1955` y pases reales de profundidad/compute, pero el frame HDR final permanece casi negro (`unique_rgb=2`, `dom_rgb=(1,1,1)`, rango lineal `[-0.000349..0.000395]`).
- Presion de colas PM4 y piso fisico del HDD: con 100% de lectura en frio desde `H:` (HDD SMR 5400 RPM), cargar 6,413 archivos (6.34 GB) toma ~100-160 s frente a ~5 s en caliente; los contadores `pm4_drops` y `undrained_drops` siguen siendo altos al entrar al menu.
- Opcodes y mejoras diferidas para Fase 26 (`LIFTER_ABI_VERSION=25`): `MUBUF raw_op 0..7`, Compute `idxen=1`, resolucion de `ind_miss=3442`, reduccion de `undrained_drops`, politica LRU para `cb0_surface_cache_` (`256u`) y dimensionamiento del anillo `WasapiAudioOut`.
