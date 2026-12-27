# Fase 26 (Bloque 1): LRU de superficies CB0, LIFTER_ABI_VERSION=25, captura alineada y diagnostico raiz de CB0 / ind_miss

- Base de trabajo: `pre-v0.26` (`7fc82dd`, rama `master`, cambios locales sin commitear pendientes de revision)
- ABI de shaders vigente: `LIFTER_ABI_VERSION=25` (`abi=0x3c674f4ad5d259ae`)
- Tests Rust: `127/127` (`9` ffi + `71` hle + `16` loader + `31` shader-lifter, 0 fallos, 0 warnings)
- Auditorias `@arquitecto` (Antigravity CLI, solo lectura): `ses_d510e54f1ffeHiBCLE338HcOqB` (`sh_2aef1e3d200177Av5obFiLVIuy.out`), `ses_d50b06db8ffePCxgbon5Rj6Qsn` (`sh_2af4fc29c001Y141HrqTNjDp4R.out`) y `ses_d50939c4cffesfyXRXw6UqeDb6` (`sh_2af6cb3fc001rpF859zXsNCIZc.out`)
- Estado de cierre: 6 puertas secuenciales en verde (`RESIDUAL_HITS=0`, Debug `Validation: ON` y `validation_msgs=0`, Release 0 warnings, Release 120 s + Release 160 s hasta menu vivo con `EXIT=0`, `fallos=0`, `unjoined=0`, `WASAPI drops=0`)
- Ultima actualizacion: 2026-12-25

## 1. Resumen ejecutivo

En el Bloque 1 de la Fase 26 se ejecutaron el diagnostico con trazas `YOTEI_TRACE_FRAME=1` (Frente A), el endurecimiento del cache de superficies y drenaje PM4 (Frente B), la ampliacion del lifter RDNA2 a `LIFTER_ABI_VERSION=25` (Frente C) y las correcciones de la auditoria de cierre de `@arquitecto` (Frente D).

Los cambios cierran tres bloqueos estructurales (`BLK-084`, `BLK-085`, `BLK-086`) y aislan con evidencia directa la causa raiz que mantiene el `CB0` final en `unique_rgb=3`:

- Saturacion de `cb0_surface_cache_` eliminada: limite ampliado de `256` a `512` con eviccion LRU segura (`evict_one_lru_cb0_surface`) que protege `last_cb0_rendered_va_`, `active_preferred_cb0_va_`, `known_videoout_vas_` y las superficies usadas en el frame en curso (`cb0_surfaces=413..489/512`).
- Presentacion y captura `CB0` consistentes: Ruta 1B y `capture_last_cb0_to_png` priorizan la misma superficie 2D valida de `libSceVideoOut` (`0x5005160000` / `0x5007190000`), registrando `va=0x...` en el log e impidiendo que el render target HDR intermedio `0x5000860000` secuestre la captura al alternar buffers del swapchain.
- `LIFTER_ABI_VERSION=25` validado con `spirv-val.exe --target-env vulkan1.3`: `MUBUF` `LoadFormatX..Xyzw` (1..4 dwords en `Vertex`, `Fragment` y `Compute`), `StoreFormatX..Xyzw`, cargas sub-dword (`LoadUbyte`/`Sbyte`/`Ushort`/`Sshort`) con acarreo byte a dword unificado para `offen`/`idxen`/`soffset`, `AtomicAdd` (`0x32`, `OpAtomicIAdd`) respetando `glc`, `MIMG SampleD` (`0x22`, 1D/2D/3D) y `SampleCLz` (`0x2F`), y `DS 0xB0`/`0xB1` (`ds_write_addtid_b32`/`ds_read_addtid_b32`) con linealizacion 1D/2D/3D.
- Frontera visual honesta (`unique_rgb=3`): el Bloque 1 se cierra como checkpoint intermedio porque las trazas y sondas confirmaron dos causas raiz aguas arriba para el Bloque 2:
  - Los dispatches indirectos de iluminacion (`cs_80003b2200`, `cs_800035c900`, `cs_8000321e00`) leen sus argumentos desde un `V#` SSBO escrito por Compute (`cs_80003aa400` / `cs_80003a5600` en `0x200962ab60+79x48`), no desde `COPY_GDS_TO_MEM`.
  - Los Vertex Shaders de mallas 3D y UI (`0x8001a4ae00`, `0x8021f58d00`, `0x8025c50400`) cargan multiples `V#` desde tablas de fetch (`s_load_dwordx4` hacia varios `srsrc`), mientras el enlazado actual expone un unico SSBO en `binding 0`.

## 2. Cambios principales por subsistema

### 2.1 Vulkan 1.3 (`cpp/gpu-vk/vk_swapchain.{hpp,cpp}` y `cpp/main.cpp`)

- `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`:
  - Ampliado `kMaxCb0Surfaces` a `512`, `kMaxRdna2SlotsPerFrame` a `512` y `kRdna2IndirectSlots` a `512`.
  - Anadidos `Cb0Surface::last_used_frame`, `active_preferred_cb0_va_`, `known_videoout_vas_[8]` y `evict_one_lru_cb0_surface()` con retiro diferido (`frame_counter_ + kMaxFramesInFlight + 1`) y limpieza de bindings por frame en vuelo.
  - Alineadas Ruta 1B y `capture_last_cb0_to_png()` comprobando `!is_3d && (initialized || gpu_written) && current_layout != VK_IMAGE_LAYOUT_UNDEFINED`, con `Cb0CaptureMetrics::surface_va` en el log.
  - Ampliado `COPY_GDS_TO_MEM` (`op.kind == 2u`) a rangos multi-slot hasta `1024 B` (`VkBufferCopy[65]`) omitiendo `vkCmdUpdateBuffer` cuando el slot se sobrescribe completo (`full_overwrite`) y usando una barrera consolidada antes de `vkCmdCopyBuffer`.
  - Limpiado `active_preferred_cb0_va_` y `known_videoout_vas_` tambien en la rama `ctx_ == nullptr` de `destroy_cb0_surfaces()`.
- `cpp/main.cpp`:
  - Drenaje de cursores PM4 via `yotei_runtime_pm4_advance_all_drained` en el borde de fin de video (`1500 ms` tras `flush`).
  - Lotes ajustados a `kMaxBatchDispatches=128`, `kMaxBatchDraws=128` y `kMaxBatchGdsOps=512` para proteger el pacing de menu y audio.
  - Registro de `va=0x...` en `[BootWindow] Captura CB0 guardada`.

### 2.2 PM4 HLE (`rust/hle/src/pm4.rs`)

- Herencia segura de `ps_srt_ptr`: cuando `ps_ud` contiene dwords no nulos y `ps_res.primary_srt_ptr == 0`, evita heredar `self.last_ps_srt_ptr` de un draw previo.
- Selector `ps_has_inline_desc` en `draw_srt_ptr` / `draw_srt_ud`: preserva `&ps_ud` cuando el PS porta descriptores inline (`!ps_res.images.is_empty() || !ps_res.buffers.is_empty()`) con `ps_srt_ptr == 0` (p. ej. `UI_DRAW` con `T#`/`S#`/`V#` CBV en `ps_ud[0..15]`).
- Techos ampliados a `gpu_written_surfaces.len() < 1024` (4 sitios) y `MAX_GDS_OPS = 8192`.

### 2.3 Shader Lifter RDNA2 (`rust/shader-lifter/src/`, `LIFTER_ABI_VERSION=25`)

- `rdna2_decode.rs`:
  - `MimgOp::SampleD` (`0x22`) con salto de gradientes segun dimension (`1D: 2`, `2D: 4`, `3D: 6` dwords) y `MimgOp::SampleCLz` (`0x2F`).
  - `MubufOp` ampliado con `LoadFormatX..Xyzw`, `StoreFormatX..Xyzw`, `LoadUbyte`/`Sbyte`/`Ushort`/`Sshort` y `AtomicAdd` (`0x32`), decodificando `soffset`, `offen`, `idxen` y `glc` (`(w0 >> 14) & 1`).
- `ir.rs` y `spirv_emit.rs`:
  - `resolve_compute_addr` unifica `v_off_b + soff_bytes + offset` en bytes antes de `>> 2` y `(& 3) << 3`, eliminando la perdida de acarreo byte a dword en `sub_load` y separando `!idxen && !offen`.
  - `LoadFormatX..Xyzw` habilitado con `1..4` dwords en `Vertex`, `Fragment` y `Compute`.
  - `IrOp::SsboAtomicAddU32` emitido con `OpAtomicIAdd` (modo lineal y `cfg_mode`), escribiendo `vdata` solo cuando `glc == true`.
  - `DS 0xB0`/`0xB1` (`ds_write_addtid_b32`/`ds_read_addtid_b32`) con linealizacion 1D/2D/3D de `LocalInvocationId` (`uses_local_invocation_id = true`).
- `cache_key.rs` y `lib.rs`:
  - Bump `LIFTER_ABI_VERSION = 25` y nuevo test unitario `p26_mubuf_fmt_atomic_mimg_sd_sclz_ds_addtid_validate` (Compute + `glc=0` + Vertex `LoadFormatXyz`) validado con `spirv-val.exe --target-env vulkan1.3`.

## 3. Validacion y resultados de puertas de cierre

Todas las puertas corrieron secuencialmente tras retirar todas las sondas temporales (`RESIDUAL_HITS=0` en `cpp/` y `rust/`, `BAD_TRACKED=0` en `git ls-files`):

- Puerta 1 (`cargo test --workspace`): `127/127` ok (`9` ffi + `71` hle + `16` loader + `31` shader-lifter), 0 fallos, 0 warnings.
- Puerta 2 (Debug `scripts\build.cmd --run`, `VK_LOADER_LAYERS_DISABLE=~implicit~`, `p26_final_debug_run.log`): `EXIT=0`, 0 warnings, `INT41/INT42: int41_noop=OK (ret=42, traps=1) | int42_fault=OK`, `Validation: ON (VK_LAYER_KHRONOS_validation)`, `SMOKE TEST OK`.
- Puerta 3 (Debug `--boot-probe`, `p26_final_boot_probe.log`): `EXIT=0`, `BOOT PROBE OK`.
- Puerta 4 (Debug `--boot-probe --lle-libc --threads`, `p26_final_boot_probe_lle.log`): `EXIT=0`, `BOOT PROBE OK`.
- Puerta 5 (Debug `--boot-window-smoke --auto-close --timeout-ms=45000`, `p26_final_window_smoke.log`): `EXIT=0`, `Validation: ON`, `abi=0x3c674f4ad5d259ae`, `flips=5`, `guest_pipes=18/18+cs=87/87`, `snap_miss=(disp=0,draw=0)`, `undrained_drops=(0,0,0)`, `validation_msgs=0`, `BOOT PROBE OK`.
- Puerta 6 (Build Release `scripts\build.cmd --release`, `p26_final_release_build.log`): `EXIT=0`, 0 warnings.
- Corrida Release 120 s en caliente (`p26_final_rel_120s.log`, `--boot-window --auto-close --timeout-ms=120000`, `EXIT=0`):
  - Etapa alcanzada: carga de bitmaps previa al menu (`VFS unique=4239`, `5.00 GB`, `total_global=56325935`).
  - `flips=4951`, `frames=6879` (`guest_blits=3719`, `cb0_blits=3048`), `cb0_surfaces=489/512`, `ds_surfaces=4`, `pm4_draws_vk=55905`, `pm4_dispatches_vk=380037` (`ind_vk=21562`, `ind_miss=9872`), `undrained_drops=(8999,615643,0)`, `snap_miss=(0,0)`, `cap_drops=(0,0)`, `WASAPI drops=0 underruns=2`, `fallos=0`, `unjoined=0`, `int41_traps=0`, `validation_msgs=0`, `CB0 va=0x5005160000 unique_rgb=3`.
- Corrida Release extendida 160 s hasta menu vivo (`p26_final_rel_menu_160s.log`, `--boot-window --auto-close --timeout-ms=160000`, `EXIT=0`):
  - Etapa alcanzada: menu vivo completo (`VFS opens_ok=7060 unique=6396`, `6.32 GB`, `total_global=176873724`, `fallbacks=2`).
  - `VideoOut flips=13971`, `Vulkan frames=7154` (`guest_blits=3658`, `cb0_blits=3475`), `cb0_surfaces=449/512`, `ds_surfaces=8`, `AudioOut2 nonzero=14632` (`peak=0.533`, `rms=0.016`, `at9_sf_ok=66092`, `at9_sf_fail=21011`), `WASAPI drops=0 underruns=13`.
  - `pm4_draws_vk=95540` (`z_only=40262`, `ds_conv=22929`, `idx=38629`), `pm4_dispatches_vk=430632` (`ind_vk=20527`, `ind_miss=10157`), `undrained_drops=(732196,3250228,41930)`, `snap_miss=(0,0)`, `cap_drops=(0,0)`, `gds_vk=(fill=6043,copy=16530)`, `guest_pipes=112/112+cs=178/178`, `uav_writes=321920`, `chain_hits=436259`, `fallos=0`, `unjoined=0`, `int41_traps=0`, `validation_msgs=0`.
  - `Captura CB0`: `va=0x5005160000`, `fmt=RGBA16_SFLOAT`, `unique_rgb=3`, `dom_rgb=(2,2,2)`, `non_dominant=96851 [4.67067%]`, `min_lin=(-0.000691891,...)`, `max_lin=(0.000531197,...)`.

## 4. Frontera abierta para Fase 26 Bloque 2

1. Buffers GPU SSBO persistentes por VA hacia `DISPATCH_INDIRECT`: `cs_80003aa400` y `cs_80003a5600` escriben el rango indirecto (`0x200962af60` / `0x2009dc8c00..c40`) en un `V#` SSBO de Compute, consumido luego por `cs_80003b2200`, `cs_800035c900` y `cs_8000321e00` para iluminacion y composicion. Hoy `rdna2_ssbo_buffers_` es efimero por slot y no alimenta `rdna2_indirect_buffer_`.
2. Soporte multi-`V#` y tablas de fetch (`s_load_dwordx4` hacia multiples `srsrc`) en Vertex Shaders: `vs=0x8001a4ae00` (UI), `0x8021f58d00` y `0x8025c50400` leen posicion y UVs desde multiples `V#` indirectos, mientras el enlace actual solo provee 1 SSBO en `binding 0`.
3. Reduccion de `undrained_drops.disp` (`3.25M` en 160 s) y `WASAPI underruns` (`13` en 160 s, manteniendo `drops=0`) bajo carga completa de Compute en menu vivo.

## 5. Fase 26 (Bloque 2): Cache SSBO persistente, multi-V# / ABI v27, sanitizador indirecto y cierre anti-hang

- Base de trabajo: arbol local sin commitear de Fase 26 Bloque 1 sobre `pre-v0.26` (`7fc82dd`, rama `master`).
- ABI de shaders vigente: `LIFTER_ABI_VERSION=27` (`abi=0xd4eb575148bd947d`, invalida cache previo `ABI v25/v26`).
- Tests Rust: `129/129` (`9` ffi + `72` hle + `16` loader + `32` shader-lifter, `0` fallos, `0` warnings).
- Auditorias `@arquitecto` (Antigravity CLI, solo lectura):
  - Diseno maestro Bloque 2: `ses_d4f57c6e8ffeIkqRarzALq5YSs`.
  - Hang de arranque Release (`BLK-087`): `ses_d4d91bb67ffedOBNy2N320Re8d`.
  - Hang `[LIVE-CB0]` (`BLK-088`): `ses_d4d855835ffexIcUAWMtpCHJRb`.
- Estado de cierre: puertas secuenciales en verde (`RESIDUAL_HITS=0`, Debug Gates 1..4 `EXIT=0` con `Validation: ON` y `validation_msgs=0`, Release `0` warnings, Release 45 s + 160 s + 160 s caliente todos `EXIT=0` sin cuelgues, `WASAPI drops=0`, `snap_miss=(0,0)`, `fallos=0`, `unjoined=0`).
- Ultima actualizacion: 2026-12-26.

### 5.1 Cambios implementados en Bloque 2

- Pilar A (cache SSBO GPU persistente y `DISPATCH_INDIRECT`):
  - `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`: cache `ssbo_buffer_cache_` por VA (`kMaxSsboCacheBuffers=512`), enlace `Set 0 binding 7[0..7]` con metadatos `SMEM [1984..2015]`, soporte `MEM_FILL` (`op.kind == 5u`), `MEM_WRITE` (`op.kind == 6u`), `COPY_GDS_TO_MEM`, `global_gpu_write_gen_` y barreras `synchronization2`.
  - Eviccion LRU segura en `evict_one_lru_ssbo_buffer` con guarda `last_used_frame >= frame_counter_` y retiro diferido `frame_counter_ + kMaxFramesInFlight + 1` (tambien en path de crecimiento).
- Pilar B (multi-`V#`, fetch-table y `LIFTER_ABI_VERSION=27`):
  - `rust/shader-lifter/`, `rust/hle/`, `rust/ffi/`, `cpp/gpu-vk/vk_lifted_pipeline.{hpp,cpp}`, `cpp/main.cpp`: `GFX_USER_DATA_REG_COUNT=32`, `SMEM` 8 KiB (`2048` dwords), soporte multi-`V#` / fetch-table / sub-SRT / 16 slots `ps_ud` indirecto.
  - `rust/shader-lifter/src/spirv_emit.rs` + `cache_key.rs` + `lib.rs`: `SsboAtomicOp::Inc`/`Dec` reescritos como bucle CAS acotado a `64` iteraciones, eliminadas 2 constantes `OP_ATOMIC_I_INCREMENT`/`OP_ATOMIC_I_DECREMENT` sin uso, bump `LIFTER_ABI_VERSION=27` (`32/32` tests con `spirv-val.exe`).
- Pilar C (pacing cooperativo y fixes anti-hang `BLK-087` / `BLK-088`):
  - `rust/hle/src/agc.rs` y `cpp/main.cpp`: `maybe_schedule_vsync_pacing` movido despues de `emit_pm4_or_expand` bajo `state.pending_blocking_op.is_none()`, `kMaxBatchDispatches=256`, `Sleep(1)` en backlog, `std::cout.flush()` en hitos de arranque y `VK_LOADER_LAYERS_DISABLE=~implicit~` en Release.
  - `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`: micro-compute sanitizador `kIndirectSanitizeSpv[1004]` (`ind_san.comp`, `GLSLANG=0`, `SPIRVVAL=0`, `DIFF_COUNT=0`, `kMaxIndSanSetsPerFrame=512`, `cap=262144`, `cz<=64`), lambda `barrier_2` compartida en `exec_disp`, `indirect_eligible` (`MEM_FILL` solo cuando `fill_value == 0u`), y esperas `wait_fence_pumped`/`acquire_next_image_pumped` (rodajas `100 ms`, `window.poll_events()`, timeout forense `5000 ms`).

### 5.2 Validacion secuencial (Bloque 1 + Bloque 2)

- Limpieza de sondas: `grep` de `[SONDA|YOTEI_DISABLE_` en `cpp/` y `rust/` con `0` coincidencias; `git check-ignore -v "Reporte fin de Fase.MD"` en `.gitignore:25`; sin archivos temporales/protegidos rastreados en `git ls-files` (`cpp/vk-cache/` son fuentes del proyecto).
- `cargo test --workspace` (`p26_b2_cargo_test.log`): `EXIT=0`, `129/129` ok (`9+72+16+32`), `CARGO_WARNINGS=0`.
- Debug Gate 1 (`scripts\build.cmd --run`, `VK_LOADER_LAYERS_DISABLE=~implicit~`, `p26_b2_dbg_gate1.log`): `EXIT=0`, `DBG_WARNINGS=0`, `INT41/INT42: int41_noop=OK (ret=42, traps=1) | int42_fault=OK`, `Validation: ON (VK_LAYER_KHRONOS_validation)`, `SMOKE TEST OK`.
- Debug Gate 2 (`--boot-probe`, `p26_b2_dbg_gate2.log`): `EXIT=0`, `cobertura HLE: conocidos=116, implementados=105, sin HLE=0`, `fallbacks=0`, `BOOT PROBE OK`.
- Debug Gate 3 (`--boot-probe --lle-libc --threads --timeout-ms=15000`, `p26_b2_dbg_gate3.log`): `EXIT=0`, `fallos=0`, `unjoined=0`, `BOOT PROBE OK`.
- Debug Gate 4 (`--boot-window-smoke --auto-close --timeout-ms=45000`, `p26_b2_dbg_gate4.log`): `EXIT=0`, `Validation: ON`, `abi=0xd4eb575148bd947d`, `flips=5`, `frames=24`, `pm4_draws_vk=51`, `pm4_dispatches_vk=443`, `ind_vk=61`, `ind_ssbo=12`, `ind_miss=0`, `ssbo_cache=(bufs=31, mem_ops=3)`, `snap_miss=(disp=0,draw=0)`, `undrained_drops=(0,0,0)`, `guest_pipes=23/23+cs=87/87`, `fallos=0`, `unjoined=0`, `validation_msgs=0`, `BOOT PROBE OK`.
- Build Release (`scripts\build.cmd --release`, `p26_b2_rel_build.log`): `EXIT=0`, `REL_WARNINGS=0`.
- Corrida Release warmup 45 s (`p26_b2_rel_warm_45s.log`, `EXIT=0`): cache `3.88 MB -> 8.43 MB`, `flips=1659`, `frames=3413`, `VFS unique=2591`, `pm4_draws_vk=12131`, `pm4_dispatches_vk=98292` (`ind_vk=9102`, `ind_ssbo=2164`, `ind_miss=588`), `ssbo_cache=(bufs=283, mem_ops=405)`, `undrained_drops=(6168,243803,1743)`, `snap_miss=(0,0)`, `WASAPI drops=0 underruns=1`, `validation_msgs=0`, `CB0 va=0x5005160000 unique_rgb=3`.
- Corrida Release 160 s (`p26_b2_rel_160s.log`, `EXIT=0`): cache `8.43 MB -> 17.59 MB`, `flips=8723`, `frames=5377`, `VFS opens_ok=8161 unique=6417` (`6.33 GB`, `total_global=137536649`, `fallbacks=2`), `pm4_draws_vk=113415` (`z_only=52665`, `ds_conv=24998`, `idx=58049`), `pm4_dispatches_vk=593623` (`ind_vk=47171`, `ind_ssbo=15960`, `ind_miss=799`), `ssbo_cache=(bufs=346, mem_ops=2133)`, `undrained_drops=(524512,2393309,336889)`, `snap_miss=(0,0)`, `WASAPI drops=0 underruns=15`, `at9_sf_ok=68229`, `int41_traps=0`, `fallos=0`, `unjoined=0`, `validation_msgs=0`, `CB0 va=0x5005160000 unique_rgb=1` (frame de intercambio oscuro).
- Corrida Release 160 s caliente (`p26_b2_rel_warm160s_final.log`, `EXIT=0`): cache `17.59 MB -> 20.76 MB`, `flips=8114`, `frames=6068`, `VFS opens_ok=12210 unique=6396` (`6.40 GB`, `total_global=193796743`, `fallbacks=2`), `pm4_draws_vk=158642` (`z_only=63007`, `ds_conv=60374`, `idx=43428`), `pm4_dispatches_vk=671290` (`ind_vk=37119`, `ind_ssbo=4398`, `ind_miss=7110`), `ssbo_cache=(bufs=361, mem_ops=59769)`, `undrained_drops=(1054101,509078,85765)`, `snap_miss=(0,0)`, `cap_drops=(0,0)`, `gds_vk=(fill=13203, copy=28401)`, `guest_pipes=112/112+cs=163/163 hits=841269`, `pm4_desc_binds=837042`, `uav_writes=286045`, `chain_hits=590605`, `tsharp_uploads=39881`, `tsharp_cache_hits=216061`, `AudioOut2 nonzero=26898` (`peak=0.533`, `rms=0.007`, `at9_sf_ok=132160`, `at9_sf_fail=43714`), `WASAPI drops=0 underruns=61`, `int41_traps=0`, `fallos=0`, `unjoined=0`, `validation_msgs=0`.
- Captura `CB0` final (`G:/Ghost of Yotei\phase21_cb0_capture.png`, `8296178 B`): `va=0x5007190000`, `fmt=RGBA16_SFLOAT`, `nonzero_pixels=2027177/2073600`, `linear_nonzero=2073600`, `non_dominant=96851 [4.67067%]`, `unique_rgb=3`, `dom_rgb=(2,2,2)`, `min_rgba=(0,0,0,255)`, `max_rgba=(2,2,2,255)`, `min_lin=(-0.000691891,-0.000691891,-0.000691891)`, `max_lin=(0.000531197,0.000531197,0.000531197)`, `bbox=[0,0..1919,1079]`.

### 5.3 Comparativa A/B (Release)

| Metrica | `pre-v0.26` (120 s) | Fase 26 B1 (160 s) | Fase 26 B2 (160 s) | Fase 26 B2 caliente (160 s) |
| --- | --- | --- | --- | --- |
| `flips` | `7670` | `13971` | `8723` | `8114` |
| `frames` | `5023` | `7154` | `5377` | `6068` |
| `pm4_draws_vk` | n/d | `95540` | `113415` | `158642` |
| `pm4_dispatches_vk` | `240471` | `430632` | `593623` | `671290` |
| `ind_vk` / `ind_ssbo` / `ind_miss` | `11304` / n/d / `3442` | `20527` / n/d / `10157` | `47171` / `15960` / `799` | `37119` / `4398` / `7110` |
| `undrained_drops.disp` | `1.18M` | `3.25M` | `2.39M` | `509078` |
| `WASAPI drops` / `underruns` | `0` / `2` | `0` / `13` | `0` / `15` | `0` / `61` |
| `CB0 unique_rgb` | `2` | `3` | `1` (`0x5005160000`) | `3` (`0x5007190000`) |

### 5.4 Frontera honesta abierta tras Bloque 2

- Estabilidad y pipeline GPU indirecto confirmados (`0` cuelgues, `ind_ssbo=4398..15960`, `ind_miss` reducido de `10157` a `799` en la primera pasada de 160 s y `7110` en la caliente, `pm4_draws_vk` `+66%`, `pm4_dispatches_vk` `+56%`, `undrained_drops.disp` `-84%` en caliente), pero el color visible final de `CB0` sigue en `unique_rgb=3` (`max_lin=0.000531197`).
- En la corrida caliente de 160 s subieron `WASAPI underruns` (`13` -> `61`, manteniendo `drops=0`) y `undrained_drops.draw` (`732K` -> `1.05M`) al aumentar `pm4_draws_vk` (`+66%`), `ds_conv` (`22929` -> `60374`) y `ssbo_cache.mem_ops` (`59769`).
- Siguiente paso: aislar en Fase 26 Bloque 3 por que la cadena `UI_DRAW`/3D/post-proceso con `ind_ssbo` activo no produce valores > `0.000531` en `0x5005160000`/`0x5007190000`, revisar la regresion de `ind_miss` (`799` -> `7110`) y `mem_ops` (`2133` -> `59769`) entre la corrida fria y la caliente, y reducir `WASAPI underruns` sin perder `drops=0`.

## 6. Fase 26 (Bloque 3): ABI v29..v31, snapshot submit-time VS, muestreo nativo CB0, cache GPU HD y cierre de fase

- Base de trabajo: arbol local sin commitear de Fase 26 (B1 + B2 + B3) sobre `pre-v0.26` (`7fc82dd`, rama `master`), listo para revision y corte gobernado.
- ABI de shaders vigente: `LIFTER_ABI_VERSION=31` (`abi=0xd6a05775919bd395`, validado con `spirv-val.exe --target-env vulkan1.3`).
- Tests Rust: 137/137 (11 ffi + 75 hle + 16 loader + 35 shader-lifter, 0 fallos, 0 warnings).
- Auditoria `@arquitecto` (Antigravity CLI, solo lectura): `ses_d4aa2e00fffeWRbixPDRTxSZNy` (thrashing SSBO `512/512` y bugs VS A1..A5).
- Estado de cierre: todas las puertas secuenciales en verde tras retirar sondas temporales (`RESIDUAL_HITS=0`, `git ls-files` limpio con 144 archivos rastreados, Debug Gates 1..4 `EXIT=0` con `Validation: ON` y `validation_msgs=0`, Release 0 warnings y Release final 160 s `EXIT=0` con `WASAPI drops=0`, `snap_miss=(0,0)` y `validation_msgs=0`).
- Ultima actualizacion: 2026-12-27.

### 6.1 Cambios implementados en Bloque 3

- Proteccion LRU SSBO y fixes VS A1..A5 (`BLK-089`, `LIFTER_ABI_VERSION=29`):
  - `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`: aislamiento de `V#` read-only de Vertex Shader en staging por frame de 16 MiB (`VK_BUFFER_USAGE_STORAGE_BUFFER_BIT`) salvo hit `gpu_written` en `find_ssbo_containing(va)`; eviccion LRU priorizando `!gpu_written && !indirect_eligible`; guarda `from_compute` en `op.kind == 5/6`; sin marcar `initialized=true` en zero-fill cuando `!can_stage`; eliminada la marca incondicional `rdna2_slot_has_custom_ssbo_[fi].fill(true)` y ampliado `kRdna2IndexBufferBytes` a 2 MiB.
  - `rust/shader-lifter/src/{ir,cache_key}.rs`, `rust/hle/src/pm4.rs`, `rust/ffi/src/lib.rs`: `s106`/`s107` no-bool en `MovB64`/`Sop2`, `s_buffer_load*` indirecto de Vertex via `binding 7`, rango `ud_sgpr 0..=36`, prioridad `vs_srt_ptr` y correlacion `user_data_vs()`.
- Desbloqueo de geometria UI en `CB0` (`BLK-090`, `LIFTER_ABI_VERSION=30`):
  - `rust/shader-lifter/src/{ir,cache_key,lib}.rs`: inicializacion de `vgpr[5]` con `VertexIndex` en prologo Vertex y ajuste `inline_ud >= 2` en Fragment.
  - `rust/hle/src/pm4.rs`, `rust/ffi/src/lib.rs`, `cpp/main.cpp`: captura al submit en `Pm4DrawSnapPool.extra` de CBVs efimeros `PS_IND` y `VS_SRT` (`PM4_VS_SRT_SNAP_KEY`), salto de `T#` de 8 dwords y prioridad de `sub_ptr` de 64 bits en `capture_draw_snapshot` sin limpiar `ps_ud` al cambiar `ps_pgm`.
- Desbloqueo de texto e iconos UI (`BLK-091`, `LIFTER_ABI_VERSION=31` + snapshot SRT submit-time):
  - `rust/shader-lifter/src/{rdna2_decode,ir,spirv_emit,cache_key,lib}.rs`: correccion de swap en `MUBUF 0x0E`/`0x0F` y `0x1E`/`0x1F`, soporte para `VOP3 0x16C` (`v_mul_hi_u32`), `VOP1 0x11..0x14` (`v_cvt_f32_ubyte0..3`), `SOP1 0x1F` (`s_getpc_b64`) + `s_addc_u32` y tabla constante PC-relativa `MUBUF`, `omod` SDWA, y `DPP` hacia `OpDPdx`/`OpDPdy` con test unitario `p26_b3_abi_v31_ui_text_mubuf_x3x4_getpc_mulhi_ubyte_omod_dpp_validate`.
  - `rust/ffi/src/lib.rs` y `cpp/main.cpp`: resolucion submit-time en `yotei_runtime_resolve_vs_ssbo_slot` priorizando `PM4_VS_SRT_SNAP_KEY` (`extra_snap`) y `srt_bytes` antes de RAM viva, eliminando `slots=[]` en `vs=0x80003f9700` (`sz=2240/22960/112`, `st=28`) con test unitario `p26_b3_resolve_vs_ssbo_slot_prefers_vs_srt_ptr_over_stale_srt_bytes`.
- Muestreo nativo directo de `Cb0Surface` y cache GPU HD de atlas `T#` (`BLK-092`):
  - `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`: muestreo nativo directo de `Cb0Surface::view` en `Set 0` `binding 1` (`VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL`) para lecturas no excluidas de extension completa, seguimiento `rdna2_slot_has_custom_tex2d_` y transiciones `synchronization2` completas; cache GPU persistente `hd_tex_cache_` (`HdTexSurface` `RGBA8` hasta `2048x2048`, max 16 entradas / 128 MiB, staging perezoso 16 MiB/frame, retiro diferido `RetiredHdTexSurface`).
  - `rust/hle/src/pm4.rs`, `rust/ffi/src/lib.rs` y `cpp/main.cpp`: fast-paths 1:1 `R8`/`BCn`, `Rdna2ImageDesc::quick_raw_hash` (1024 muestras), FFI `yotei_runtime_hash_srt_bytes_tsharp` (con test `p26_b3_hash_srt_bytes_tsharp_detects_content_mutation`) y bypass de decode CPU via `has_hd_tex_surface` (max 1 decode HD nuevo por tick sin consumir `kMaxBatchTex = 24`).

### 6.2 Validacion secuencial final (Fase 26 completa: B1 + B2 + B3)

- Limpieza de sondas temporales: retiradas `[SONDA UI_TEX_FAIL]`, `[SONDA TXT_DRAW]`, `[SONDA UI_LIFT]` y `#include <iostream>` en `cpp/main.cpp` y `cpp/gpu-vk/vk_lifted_pipeline.cpp`; `grep` de `[SONDA|sonda_|YOTEI_DISABLE_|YOTEI_UI_SONDA` en `cpp/` y `rust/` devuelve `RESIDUAL_HITS=0`.
- Integridad de arbol git: `git ls-files` limpio (144 archivos rastreados, 0 logs/capturas/`local_config.toml`/`yotei_core.h`/`Reporte fin de Fase.MD`); `git check-ignore -v` confirma `Reporte fin de Fase.MD` en `.gitignore:25`.
- Puerta 3a (`cargo test --workspace`, `p26_close_cargo_test.log`): 137/137 ok (11 ffi + 75 hle + 16 loader + 35 shader-lifter), 0 fallos, 0 warnings.
- Puerta 3b (Debug Gate 1: `scripts\build.cmd --run`, `VK_LOADER_LAYERS_DISABLE=~implicit~`, `p26_close_gate1_clean.log`): `EXIT=0`, 0 warnings, `INT41/INT42: int41_noop=OK (ret=42, traps=1) | int42_fault=OK`, `Validation: ON (VK_LAYER_KHRONOS_validation)`, `abi=0xd6a05775919bd395`, `SMOKE TEST OK`, 0 mensajes Vulkan.
- Puerta 3c (Debug Gate 2: `build\yotei_vk.exe --boot-probe`, `p26_close_gate2.log`): `EXIT=0`, `BOOT PROBE OK`.
- Puerta 3d (Debug Gate 3: `build\yotei_vk.exe --boot-probe --lle-libc --threads --timeout-ms=15000`, `p26_close_gate3.log`): `EXIT=0`, `fallos=0`, `unjoined=0`, `BOOT PROBE OK`.
- Puerta 3e (Debug Gate 4: `build\yotei_vk.exe --boot-window-smoke --auto-close --timeout-ms=45000`, `p26_close_gate4.log`): `EXIT=0`, `Validation: ON`, `flips=5`, `frames=139`, `pm4_draws_vk=51`, `pm4_dispatches_vk=443`, `ind_vk=61`, `ind_ssbo=12`, `ind_miss=0`, `ssbo_cache=(bufs=31, mem_ops=3)`, `snap_miss=(disp=0,draw=0)`, `undrained_drops=(draw=0,disp=0,gds=0)`, `guest_pipes=23/23+cs=87/87`, `chain_hits=751`, `fallos=0`, `unjoined=0`, `validation_msgs=0`.
- Puerta 3f (Build Release `scripts\build.cmd --release`, `p26_close_rel_build.log`): `EXIT=0`, 0 warnings, 137/137 tests.
- Puerta 3f (Corrida Release final 160 s: `build-release\yotei_vk.exe --boot-window --auto-close --timeout-ms=160000`, `p26_close_rel_160s.log`): `EXIT=0` por timeout cooperativo en `0xd6258d`:
  - VFS: `opens_ok=6663`, `unique=6386`, `writes_rejected=0`, `bytes_read=6299110887` (6.30 GB).
  - VideoOut y Videodec2: `flips=5950` (`3840x2160`), `frames_decoded=582` (`1920x1080`).
  - AudioOut2 y WASAPI: `blocks=29900`, `nonzero=4384`, `peak=0.533`, `rms=0.005`, `at9_sf_ok=16173`, `at9_sf_fail=902`, `WASAPI drops=0`, `underruns=19`.
  - Multihilo: 44 creados, 10 completados, 34 `stop_coop`, `fallos=0`, `unjoined=0`.
  - GPU Vulkan: `frames=5654` (`guest_blits=3026`, `cb0_blits=2601`, `cb0_surfaces=509`, `ds_surfaces=8`), `pm4_draws_vk=98160` (`z_only=26515`, `ds_conv=5537`, `idx=30372`), `pm4_dispatches_vk=564909` (`ind_vk=53379`, `ind_ssbo=9422`, `ind_miss=6374`), `ssbo_cache=(bufs=246, mem_ops=3808)`, `undrained_drops=(draw=78387, disp=808154, gds=7443)`, `snap_miss=(disp=0, draw=0)`, `cap_drops=(disp=0, draw=0)`, `gds_vk=(fill=12385, copy=44652)`, `guest_pipes=115/115+cs=227/227` (`hits=680138`), `pm4_desc_binds=669443`, `uav_writes=493094`, `chain_hits=801608`, `tsharp_uploads=48621`, `tsharp_cache_hits=48568`, `validation_msgs=0`.
  - Captura `CB0` final (`G:\Ghost of Yotei\phase21_cb0_capture.png`): `va=0x5007190000`, `fmt=RGBA16_SFLOAT`, `nonzero_pixels=2067044/2073600`, `non_dominant=1112466` (53.649%), `unique_rgb=33173`, `dom_rgb=(2,2,2)`, `max_rgba=(234,226,205,255)`, `max_lin=(0.82373,0.760254,0.611328)`, `bbox=[0,0..1919,1079]` (muestra geometria/sombreado 3D con glifos finos en la zona central; en corridas previas de 155 s y 220 s se confirmaron ademas iconos UI completamente nitidos y texto fino en vivo).

### 6.3 Comparativa A/B (evolucion completa de Fase 26 en Release)

| Metrica | `pre-v0.26` (120 s) | B1 (160 s) | B2 caliente (160 s) | B3 ABI v31 pre-HD (185 s) | B3 cierre final HD (160 s) |
| --- | --- | --- | --- | --- | --- |
| `LIFTER_ABI_VERSION` | 24 | 25 | 27 | 31 | 31 |
| Tests Rust | 122 | 127 | 129 | 136 | 137 |
| `ssbo_cache` (`bufs` / `mem_ops`) | n/d | n/d | 361 / 59769 | 256 / 3424 | 246 / 3808 |
| `ind_ssbo` / `ind_miss` | n/d / 3442 | n/d / 10157 | 4398 / 7110 | activo | 9422 / 6374 |
| `undrained_drops.draw` / `disp` | n/d / 1.18M | 732K / 3.25M | 1.05M / 509K | bajo | 78K / 808K |
| `WASAPI drops` / `underruns` | 0 / 2 | 0 / 13 | 0 / 61 | 0 / 8 | 0 / 19 |
| `snap_miss` (`disp`,`draw`) | (0,0) | (0,0) | (0,0) | (0,0) | (0,0) |
| `CB0 unique_rgb` | 2 | 3 | 3 | 888 | 33173 |
| `CB0 non_dominant` | <5% | 4.67% | 4.67% | 7.55% | 53.65% |

### 6.4 Frontera 3D y pendientes para Fase 27

- Atlas SDF `2048x2048` `R8` `sw_mode=5` (`0x8000881000`, `0x8000dd7000`): el muestreo nativo directo y `hd_tex_cache_` eliminaron el doble submuestreo `256x256` (iconos `BC3` completamente nitidos y texto fino en vivo), quedando para Fase 27 el ajuste fino de detile/UVs en `PsDetileGeom` (`Standard4KB`, 1 BPP) para corregir glifos desplazados/repetidos.
- Estabilidad visual y presentacion: sincronizar la presentacion de `CB0` con los limites reales de frame/flip para eliminar parpadeos y cuadros a medio componer.
- Viewport y escena 3D: alinear resoluciones `1920x1080` vs `3840x2160` y destrabar el pipeline 3D de G-buffer (`0x5052bd0000`/`0x5054bb0000`/`0x5056b90000`, `cs=0x80003d5e00` con `ind_miss` y profundidad en `0x5002870000`), draws indirectos `0x24`/`0x25`, pases Null-PS Z-only y `BC6H`.
