# Fase 19 — Snapshots inmutables PM4, LUTs 3D/LDS/VOP3 (`ABI v18`), recuperación del canal verde y fin del clear artificial en `CB_COLOR0`

> **Versión base:** `pre-v0.19` (`HEAD=ab500ca`) · **Fecha:** 2026-12-21 · **Rama:** `master`
> **Alcance del corte:** Consolidación de `BLK-050`..`BLK-058`, retirada de todas las sondas temporales de Fase 19 (`sonda_inspect.rs`, `// [SONDA TEMPORAL P19]`, `g_p19_prof`, `VO_FLIP`, volcados intermedios), verificación completa (`cargo test --workspace`, 4 puertas Debug + Release 120 s sin sondas) y traspaso exacto de los tres puntos pendientes a la Fase 20.

---

## 1. Resumen ejecutivo

La Fase 19 eliminó los defectos estructurales que impedían fidelidad de estado y shaders en `yotei-vk` sobre *Ghost of Yotei* post-splash:

1. **Canal verde y `EXP compr` f16x2 + `GATHER4_LZ` (`BLK-050`):** soporte `MimgOp::Gather4Lz`/`Gather4LzO` (`0x47|0x57`), `IrOp::GatherTex2DComp`, `IrOp::UnpackHalf2x16` y `EXP compr` respetando `en_mask`.
2. **Detiling PS5 GFX10 no-RB+ y tabla `kFormatLookup` (`BLK-051`):** portadas las 80 ecuaciones autoritativas de `PS_SWIZZLE_EQUATIONS` (16 modos × 5 elementos), `PsDetileGeom`, `resolve_ps_tile_mode`, `pipeBankXor`, alineación completa `BC1`..`BC7` / HDR (`RGBA16F=0x47`, `RGBA8=0x38`, `RGBA8_SRGB=0x82`), y manejo `LOAD_*_REG` (`0x5E..0x61`) en `execute_type3`.
3. **Tabla VOP3 GFX10.3 (`BLK-052`):** corregidos 7 opcodes permutados (incluyendo `0x346` `LshlAddU32` en vez de `AddLshlU32`), eliminando el patrón rojo diádico en Compute Shaders.
4. **Multi-UAV, predicación `EXEC`, cadena GPU `GDS -> DMA_DATA -> vkCmdDispatchIndirect` y estado AGC/viewport PS5 (`BLK-053`):** `ABI v10..v14` con `OpTypeArray` de 8 `storageImage` en `Set 0 b3`, predicación `EXEC`/`OpPhi`, SSBO GDS de 64 KiB en `Set 0 b4` + `rdna2_indirect_buffer_`, `vs_ud_vsharps`/`SMEM` VS, `agcPublicRegDefaultsV11`, `D9sr1xGUriE`, `front_face_cw`, `cull_mode=3`, `vport_y_flip` y blending real desde `CB_BLEND0_CONTROL`.
5. **CFG estructurado y contención de `cs_8000375600` (`BLK-054`):** state-machine CFG estructurado (`OpLoopMerge`/`OpSwitch`) con `c_u32_max_steps = 1024`, bounds-check `< 1024` en `LoadSmemU32`, retorno `0` en `Smem` indirecto/compute no respaldado y limpieza de `ds_read_*` LDS heredado (`1926.55 ms` -> eliminado).
6. **Concurrencia `SyncEngine` y stalls E/S (`BLK-055`):** `SyncEngine::should_stop()` y `wake_all_waiters()` estrictamente lock-free en `rust/hle/src/sync.rs`; logs temporales redirigidos a NVMe (`C:\Users\juanl\AppData\Local\Temp\opencode\`).
7. **LUTs 3D (`ABI v18`), 10 opcodes GFX10.3 y emulación LDS `Workgroup` (`BLK-056`, `BLK-057`):** cableado completo de `sampler3D[4]` (`Set 0 b5`) y `image3D[4]` `RGBA16F` (`Set 0 b6`), fix de `OpTypeVector %uint 3` duplicado y `VkQueryPool` (`VUID-05137`), 10 opcodes GFX10.3 + `SoppOp::Barrier`, `StorageClass::Workgroup` `uint[4096]` (16 KiB) + `OpControlBarrier` (recuperando canal verde en `0x50c0810000` -> `(0,1,0,1)`) y `neg_tex_cache` (256 entradas, TTL `500 ms`) en `LiveBridgeState`.
8. **Snapshots inmutables PM4 y fin del clear artificial en `CB_COLOR0` (`BLK-058`):** pools circulares de snapshots inmutables (`PM4_SNAPSHOT_POOL_LEN=256`, `SRT<=4096 B`, `V#<=8192 B`) en `pm4.rs`/FFI/`cpp/main.cpp` que erradican la carrera TOCTOU (`PM4_IN_SMEM=0`, `PM4_IN_VSH=0`), más separación de `cb0_clear_rgba` y priorización de `preferred_cb0_va` (`vo.buffer_addr`), eliminando el fondo artificial `(48,69,93,255)`.

Al cierre de esta fase, `LIFTER_ABI_VERSION=18` (`abi=0x344f16fefe998b89`), `HLE dispatcher` registra **848 NIDs (771 handlers)**, la suite Rust alcanza **96/96 tests pasando** (`spirv-val.exe --target-env vulkan1.3`), las 4 puertas Debug y la corrida Release 120 s terminan con `EXIT_CODE=0`, `validation_msgs=0`, `fallbacks=0`, `writes_rejected=0`, cero `DEVICE_LOST` y audio ATRAC9/WASAPI intacto (`peak=0.533`, `WASAPI drops=0`).

---

## 2. Retirada de sondas temporales

Antes de las pruebas finales y del commit local se eliminaron todas las sondas temporales de Fase 19 (`RESIDUAL_HITS=0` en `rust/` y `cpp/`):

- Eliminado `rust/shader-lifter/examples/sonda_inspect.rs` (directorio `examples/`).
- Retiradas sondas `// [SONDA TEMPORAL P19]` en `rust/hle/src/guest_heap.rs`, `rust/hle/src/agc.rs`, `rust/hle/src/dispatcher.rs`, `rust/hle/src/pm4.rs`, `rust/ffi/src/lib.rs`, `cpp/abi-sys/phase4_probes.cpp`, `cpp/main.cpp` y `cpp/gpu-vk/vk_swapchain.cpp`.
- Retirados `g_p19_prof` (`VkQueryPool` de perfilado GPU), watchdog `p19_set`/`TICK`, `VO_FLIP`, `DRW_B5`, `UAV3D_*`, `CB0_CAP`/`CB0_ALT`, `CHECK_50a94af000`, `IMG3D_DUMP`, `CB2D_DUMP`, `gds_val_u32` y volcados PNG/trazas intermedias.
- Conservados el mini-RenderDoc nativo bajo env (`YOTEI_TRACE_FRAME=1` en `cpp/gpu-vk/vk_swapchain.cpp`) y el guardado único de `phase19_cb0_capture.png` (`cpp/main.cpp:2187` / `write_rgba8_png`).
- **Nota menor no bloqueante:** tras retirar sondas quedaron avisos de variables sin usar en compilación (`srt_ptr` en `cpp/main.cpp`, `gs_ok`/`gs_hdr`/`gs_type`/`raw_xyz` en `rust/hle/src/pm4.rs`) y `C4996 getenv` en `vk_swapchain.cpp`; no generan errores ni warnings de validación Vulkan.

---

## 3. Verificación completa

### 3.1 Tests unitarios (`cargo test --workspace`)

- **Total:** **`96 passed; 0 failed`** (`8` en `yotei-ffi`, `50` en `yotei-hle`, `16` en `yotei-loader`, `22` en `yotei-shader-lifter` validados con `H:\Archivos de Programa\Vulkan SDK\Bin\spirv-val.exe --target-env vulkan1.3`).
- Pruebas nuevas destacadas de Fase 19:
  - `yotei-hle` (`pm4::tests`): `fase19_ps5_pipe_bank_xor_and_standard4kb_detile`, `fase19_ps5_linear_pitch_bcn_tiled_and_bijective_tables`, `fase19_load_reg_opcodes_0x5e_0x61_update_state_and_primitive`, `fase19_set_uconfig_reg_index_0x7a_updates_primitive_type`, `fase19_set_base_idx1_and_dispatch_indirect`.
  - `yotei-shader-lifter`: `fase19_exp_compr_f16x2_and_gather4_lz_validate`, `fase19_gfx10_vop3_integer_opcodes_match_isa_and_validate`, `fase19_sdwa_vopc_and_gfx10_vop_ops_validate`, `phase19_sop2_gfx10_m0_ds_append_gds_and_mbcnt_validate`, `phase19_exec_predication_and_selection_merge_spirv_valid`, `mimg_3d_load_resinfo_sample_store_lift_to_valid_spirv`, `gfx103_ten_opcodes_decode_lower_and_validate`, `lds_workgroup_ops_and_barrier_lift_to_valid_spirv`, `vop3_clamp_applies_to_f32_and_not_vop3b`.

### 3.2 Cuatro puertas Debug (`VK_LOADER_LAYERS_DISABLE=~implicit~`)

| Puerta | Comando | Resultado clave |
| --- | --- | --- |
| 1 | `scripts\build.cmd --run` | `EXIT_CODE=0`, `Validation: ON (VK_LAYER_KHRONOS_validation)`, `848` NIDs / `771` handlers, `pipelines.vkcache=5.575.311 B` (`abi=0x344f16fefe998b89`), `SMOKE TEST OK`, `0` warnings/errores de validación |
| 2 | `build\yotei_vk.exe --boot-probe` | `EXIT_CODE=0`, `total_global=1.026`, `fallbacks=0`, `writes_rejected=0`, `BOOT PROBE OK` |
| 3 | `build\yotei_vk.exe --boot-probe --lle-libc --threads --max-hle-calls 0 --timeout-ms 15000 --target-flips 30` | `EXIT_CODE=0`, `total_global=329.424`, `flips=11` (timeout 15 s), `opens_ok=20 unique=14 bytes_read=53.611.810`, `at9_sf_ok=64 at9_sf_fail=0`, `fallbacks=0`, `writes_rejected=0`, `BOOT PROBE OK` |
| 4 | `build\yotei_vk.exe --boot-window-smoke --lle-libc --threads --max-hle-calls 0 --timeout-ms 15000 --target-flips 20` | `EXIT_CODE=0`, `Validation: ON`, `validation_msgs=0`, `flips=20`, `771` frames (`guest_blits=354`, `cb0_blits=136`, `cb0_surfaces=81`, `pm4_draws_vk=476 [guest=476]`, `pm4_dispatches_vk=2.298 [guest=2.298, ind_vk=318, ind_miss=76]`, `gds_vk=(fill=89, copy=318)`, `guest_pipes=24/24+cs=73/73 hits=2.770`, `uav_writes=1.758`, `chain_hits=3.641`, `tsharp_uploads=197`, `tsharp_cache_hits=1.039`), `at9_sf_ok=190 at9_sf_fail=0`, `fallbacks=0`, `writes_rejected=0`, `BOOT WINDOW OK` |

### 3.3 Build y corrida oficial Release 120 s (sin sondas)

- Build: `scripts\build.cmd --release` -> `EXIT_CODE=0` (`96/96` tests).
- Corrida: `build-release\yotei_vk.exe --boot-window --auto-close --lle-libc --threads --max-hle-calls 0 --timeout-ms 120000 --target-flips 0` (`VK_LOADER_LAYERS_DISABLE=~implicit~`, sin `YOTEI_TRACE_FRAME`):
  - **Estabilidad:** `EXIT_CODE=0`, `Validation: OFF`, `DEVICE_LOST=0`, `VUID-/CRASH=0`, `fallbacks=0`, `writes_rejected=0`, `BOOT WINDOW OK`.
  - **HLE / VFS / Hilos:** `total_global=13.314.712`, `opens_ok=47 unique=16 not_found=0 writes_rejected=0 bytes_read=81.752.665`, `scePthreadCreate=35`, `GuestRangeCache: hits=2.978.800 misses=1.996.746`.
  - **Vídeo / PM4:** `VideoOut flips=498 (3840x2160)`, `Videodec2 frames_decoded=582 (1920x1080, flush=3, reset=2, fnv64=0x1ff69d437bd212ef)`, `PM4 RDNA2: total=1.123.572 type3=1.123.572 nop=82.734 ib_followed=33.497`, `DRAWS=13.222 (sh_match=13.222)`, `DISPATCHES=75.512 (sh_match=75.512)`, `V#=476.956 T#=607.907 S#=331.140 SRTs=125.147`, `CB0=0x5007190000 (3840x2160) prim=4`, `19` opcodes únicos (`LOAD_SH_REG_INDEX=56.685`, `LOAD_CONTEXT_REG_INDEX=40.320`, `LOAD_UCONFIG_REG_INDEX=13.720`, `SET_BASE=9.960`, `SET_UCONFIG_REG_INDEX=996`, `DISPATCH_INDIRECT=11.229`).
  - **Vulkan 1.3:** **`15.656` frames** (`guest_blits=2.549`, `cb0_blits=12.871`, `cb0_surfaces=107`, `pm4_draws_vk=12.726 [guest=12.726]`, `pm4_dispatches_vk=73.347 [guest=73.347, ind_vk=9.218, ind_miss=1.988]`, `gds_vk=(fill=2.415, copy=8.739)`, `guest_pipes=24/24+cs=95/95 hits=88.438`, `pm4_desc_binds=88.061`, `uav_writes=56.250`, `chain_hits=118.378`, `tsharp_uploads=5.746`, `tsharp_cache_hits=32.686`), `validation_msgs=0`, `pipelines.vkcache` guardado (`5.735.533 B`).
  - **Captura `phase19_cb0_capture.png`:** `1920x1080`, `8.296.178 B`, `nonzero_pixels=2.042.913/2.073.600`, `non_dominant=31.764 [1.53183%]`, `unique_rgb=3`, `dom_rgb=(1,1,1)`, `min_rgba=(0,0,0,255)`, `max_rgba=(2,2,2,255)`, `bbox=[0,0..1919,1079]` — reflejo real de `CB0` sin el fondo artificial `(48,69,93)`.
  - **Audio / Entrada:** `AudioOut2: contexts=2 ports=43 pushes=14.762 advances=14.762`, `AudioOut2 PCM (wasapi=activo): blocks=14.762 frames=3.779.072 nonzero=3.067 peak=0.533 rms=0 fmt=48000Hz/2ch/f32 (2048 B)`, `AJM: calls=4.821 samples=5.017.600 codecs_mask=0x2 at9_sf_ok=4.131 at9_sf_fail=769`, `WASAPI stats: pushed_frames=3.779.072 played_frames=3.779.072 drops=0 underruns=900`, `libScePad: reads=499 xinput=no buttons=0x0`.
  - **Evidencia previa de snapshots (`p19_snap`, 15 s Release con validación):** `DRAWS PM4_IN_SMEM=0 PM4_IN_VSH=0`, `DISPS PM4_IN_SMEM=0` (`80` draws, `100` dispatches, `validation_msgs=0`).

### 3.4 Integridad de solo lectura sobre el juego

- `H:\PC Ports Rooms\PS5\Ghost of Yotei\Data\`: `95.391` archivos, última escritura sin cambios (`session_icon.jpg @ 12/14/2026 12:47:21`).
- `SHA-256.txt`: `64 B`, `18/09/2026 07:27:28`.
- `UP9000-PPSA26344_00-GHOST2SHIP000000.pkg`: `118.461.590.624 B`, `18/09/2026 07:20:35`.
- `writes_rejected=0` en todas las ejecuciones.

---

## 4. Punto de arranque exacto para Fase 20

1. **Cadena de ceros en `CB0` real (`0x5005160000`/`0x5007190000`):** ambas leen `0x5000860000` (`D#10/33/61/72`, `D#18/46`, `D#19/47`, `t0=0x5063c20000`, `t2=0x508df50000`); `C#19..#25` devuelven `nz=0`; `cs_80003f7b00`/`cs_80003a8a00` dejan GDS `0xd18`/`0xd28` en `0` (`DISPATCH_IND raw=(0,1,1) dims=(0,0,0)`), mientras `D#25/53/64` (`0x5059b60000`, `ps=0x8000405200`) produce `uniq=4096 max=[255,255,255,255]`.
2. **Contención de `HLE_LOCK` en APR (`rust/hle/src/kernel.rs:1766-1767`):** `qvMUCyyaCSI` (`sceKernelAprSubmitCommandBufferAndGetId`, `74..594 ms`) y `ASoW5WE-UPo` (`sceKernelAprSubmitCommandBufferAndGetResult`, `53..154 ms`).
3. **Decisión sobre `h=2` de `LibAtrac9` (`769` superframes residuales):** en `cpp/audio/atrac9_host_decoder.cpp` tras resolver la cadena de ceros y los indirectos.
