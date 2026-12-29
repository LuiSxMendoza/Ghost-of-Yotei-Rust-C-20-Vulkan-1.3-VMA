# Fase 29: Shaders 3D/compositor ABI v32, determinismo SPIR-V, UDS y audio WASAPI sin contencion

- Base de trabajo: `pre-v0.29` (`a46da54`, rama `master`, cambios locales sin commitear pendientes de revision)
- ABI de shaders vigente: `LIFTER_ABI_VERSION=32` (`abi=0x55dcca089c7bea75`, todos los modulos validados con `spirv-val.exe --target-env vulkan1.3`)
- Auditorias `@arquitecto`: `ses_d4007e8b6ffegvJe92qdvZDSTm` (diseno Bloques A..D), `ses_d3f3469e6ffeDqaFEIkYG3W7YE` (paquete `(3) A` y sonda `(3) B`) y `ses_d3eb7cb7effe41YMHOmUQzav76` (diagnostico raiz de `WASAPI underruns` y plan de 3 ejes)
- Tests Rust: 146/146 (11 `yotei-ffi` + 82 `yotei-hle` + 16 `yotei-loader` + 37 `yotei-shader-lifter`, 0 fallos, 0 warnings)
- Estado de cierre: `RESIDUAL_HITS=0` para `[SONDA` / `SONDA_` / `sonda_` / `YOTEI_DISABLE_`, `git ls-files` limpio (147 archivos rastreados, 0 protegidos), Debug Gates 1..4 `EXIT=0` con `Validation: ON` y `validation_msgs=0`, Release build 0 warnings, y 2 pasadas Release 160 s limpias (`EXIT=0`, `WASAPI drops=0`, `underruns=1` y `5`, `snap_miss=(0,0)`, `cap_drops=(0,0)`, `fallbacks=0`, `validation_msgs=0`)
- Ultima actualizacion: 2026-12-29

## 1. Resumen ejecutivo

La Fase 29 cierra los cuatro frentes planteados sobre `pre-v0.29` y resuelve ademas el bloqueo temporal de ventana ("No responde") y la contencion de audio bajo carga 3D sostenida:

- Bloque A..D (`LIFTER_ABI_VERSION=32`, `rust/shader-lifter/`, `rust/hle/`, `cpp/gpu-vk/`):
  - Corregido el levantamiento de shaders 3D G-Buffer, compositor/postproceso (`ps=0x80003b0a00`) y `cs=0x800036ed00` (eliminando el mosaico cuadriculado en `(0,0)` y la contaminacion fucsia/rosa HDR `max_lin=(6.16, 0, 0.15)` sobre `0x5000860000` / `VideoOut`, manteniendo UI SDF 4K nitida).
  - Soporte `ABI v32` validado con `spirv-val.exe --target-env vulkan1.3`: `InstanceIndex`, 24 SSBOs, `SAD`/`VOP3P`, `CS` `ind_smem` y emision SPIR-V bit-determinista reemplazando `HashMap` por `BTreeMap` en `rust/shader-lifter/src/spirv_emit.rs` (`p29_spirv_emission_is_bit_deterministic_with_cfg_mrt`).
  - Snapshot no alineado de CBVs de VS y filtro de hints SSBO en `rust/hle/src/pm4.rs` (`fase29_vs_cbv_unaligned_snapshot_and_ssbo_hint_filter`).

- Paquete `(3) A` de rendimiento 3D y responsividad Win32 (`cpp/gpu-vk/`, `cpp/main.cpp`):
  - Eliminado el "No responde" de la ventana: la emision determinista de SPIR-V estabilizo `G:\Ghost of Yotei\pipelines.vkcache` en `38.11 MiB` (frente a `130.78 MiB` crecientes por cache misses en `pre-v0.29`), bajando `compile_gfx_ms` de `25.89 s` a `0.48 s` y `max_poll_gap_ms` de `3552 ms` a `223 ms` (`353 ms` en 240 s), reforzado con `poll_events()` periodico dentro de los bucles de construccion de lotes.
  - Ampliado el soporte nativo `BC1..BC7` y la cache `hd_tex_cache_` (`kMaxHdTexSurfaces=512`, `kMaxHdTexCacheTotalBytes=512 MiB`, `kRdna2HdTexStagingBytes=24 MiB`, `kMaxBatchBcn=4`), reduciendo `tsharp_uploads` un 71.1% (`44467 -> 12839`) y elevando `tsharp_cache_hits` un 60.9% (`186537 -> 300226`).

- Plan de 3 ejes contra `WASAPI underruns` (`rust/hle/`, `rust/ffi/`, `cpp/audio/`, `cpp/abi-sys/`):
  - Eje 1: `AudioOut2State` y `AjmState` extraidos a `Arc<Mutex<...>>` propios con rangos de handles disjuntos (`0x4000_0001+` y `0x5000_0001+`) y fast-path concurrente `try_fast_path_audio_out2`/`try_fast_path_ajm` ejecutando `AudioOut2PushJob` y `AjmDecodeJob` fuera de todo lock; la espera de audio sobre `Mutex<HleDispatcher>` cayo de `26.98 s` (`1002006` llamadas) a `0`.
  - Eje 2: `try_fast_path_concurrent` ampliado a `sceKernelUsleep`, `scePthreadCond{Signal,Broadcast,Wait,Timedwait}`, `sceKernel{Wait,Signal,Poll}Sema` y 19 emisores/parcheadores puros adicionales de `libSceAgc`.
  - Eje 3: `kPrebufferFrames=4096` (`85.3 ms`) / `kRebufferFrames=3072` (`64 ms`) en `cpp/audio/wasapi_audio_out.hpp` y `THREAD_PRIORITY_ABOVE_NORMAL` para los 5 hilos invitados de audio (`NCA::PumpThread`, `ScreamWorker1`, `ScreamWorker2`, `snd_stream_parsing_thread`, `snd_stream_reader_thread`) en `cpp/abi-sys/guest_threads.cpp`.
  - Resultado en escena 3D caliente: `WASAPI underruns` cae de `36` (`pre-v0.29`, 160 s) y `49` (240 s pre-ejes) a `5` (160 s limpio) y `4` (240 s), con `drops=0` y `played_frames == pushed_frames`.

- Higiene HLE `libSceNpUniversalDataSystem` (`rust/hle/src/subsystems.rs`):
  - Registrados los stubs extendidos incluyendo `YE4dbtbz6OE` (`np_universal_data_system_extended_nids_registered_and_return_zero`), devolviendo `fallbacks=0` en todas las corridas.

## 2. Diagnostico de la ventana "No responde" y del poligono rosa transitorio

- Bloqueo temporal de ventana ("No responde"):
  - Confirmado mediante `[SONDA_MAIN]` (`p29_rel_240s_sonda.log`): `rust/shader-lifter/src/spirv_emit.rs` iteraba `out_param_vars` y `out_color_vars` sobre `HashMap`, cambiando el orden de declaraciones SPIR-V en cada proceso y rompiendo los hits del cache `pipelines.vkcache`. Eso forzaba recompilaciones sincronas en el hilo UI (`compile_gfx_ms=25.89 s`, pico `max_poll_gap_ms=3552 ms` que activaba "No responde" en Windows) y hacia crecer `pipelines.vkcache` cada corrida.
  - Al migrar a `BTreeMap` y bombear `window->poll_events()` dentro de los bucles de lote, `compile_gfx_ms` cayo a `0.48 s` (`-98.1%`) y `max_poll_gap_ms` a `223 ms`, quedando `pipelines.vkcache` fijo en `38105258 B` entre pasadas.

- Poligono rosa transitorio:
  - Se descarto cualquier color magenta/rosa hardcodeado de fallback en `vk_swapchain.cpp` o en el lifter.
  - En `pre-v0.29` (`p28_close_rel_160s_pass2.log`), la captura final sobre `0x5005160000` mostraba directamente contaminacion fucsia/rosa HDR (`max_rgba=(255,0,107,255)`, `max_lin=(6.16406, -8.6e-5, 0.147705)`) procedente de los draws 3D G-Buffer sobre `MRT3=0x5000860000` con CBVs/SSBOs desalineados.
  - Con Bloques A..D (`ABI v32`), esa saturacion desaparecio de la captura final (`max_rgba=(255,255,255,255)`, `max_lin=(0.999023,0.999023,0.999023)`). El destello breve de un poligono rosa mucho menor al responder la ventana corresponde a geometria 3D intermedia durante la transicion/carga inicial de shaders y superficies antes de estabilizarse el compositor (todavia existen `draw ind_miss=3700` y `disp ind_miss=3829` en escena 3D).

## 3. Cambios por archivo (21 archivos de codigo + `SESION_ACTUAL.md`)

- `rust/shader-lifter/src/{cache_key,rdna2_decode,ir,spirv_emit,lib}.rs`: `LIFTER_ABI_VERSION=32` (`abi=0x55dcca089c7bea75`), soporte `InstanceIndex`, 24 SSBOs, `SAD`/`VOP3P`, `CS` `ind_smem`, `BTreeMap` determinista en `spirv_emit.rs` y 2 tests unitarios (`p29_abi_v32_instance_index_24_ssbo_sad_vop3p_cs_ind_smem_validate`, `p29_spirv_emission_is_bit_deterministic_with_cfg_mrt`).
- `rust/hle/src/pm4.rs`: snapshot no alineado de CBVs VS, filtro de hints SSBO y soporte ampliado de `BCn` con test `fase29_vs_cbv_unaligned_snapshot_and_ssbo_hint_filter`.
- `rust/hle/src/subsystems.rs`: stubs extendidos `libSceNpUniversalDataSystem` (`YE4dbtbz6OE` y hermanos) con test `np_universal_data_system_extended_nids_registered_and_return_zero`.
- `rust/hle/src/{audio_out2,ajm,agc,dispatcher,lib}.rs` y `rust/ffi/src/lib.rs`: `AudioOut2State` y `AjmState` en `Arc<Mutex<...>>` con handles disjuntos (`0x4000_0001+` / `0x5000_0001+`), fast-path concurrente para `AudioOut2`, `AJM`, primitivas `libkernel` (`usleep`/cond/sema) y 19 emisores/parcheadores puros `libSceAgc`, sin locks anidados con `Mutex<HleDispatcher>`, y test `fase29_audio_ajm_kernel_agc_fast_path_concurrent_handles_disjoint`.
- `cpp/audio/wasapi_audio_out.hpp` y `cpp/abi-sys/guest_threads.cpp`: `kPrebufferFrames=4096`, `kRebufferFrames=3072` y `THREAD_PRIORITY_ABOVE_NORMAL` para los 5 hilos invitados de audio.
- `cpp/gpu-vk/{vk_cb_format.hpp,vk_lifted_pipeline.{hpp,cpp},vk_swapchain.{hpp,cpp}}` y `cpp/main.cpp`: soporte 24 SSBOs / `CS` `ind_smem` / `BC1..BC7` nativo, `hd_tex_cache_` 512 entradas / 512 MiB / staging 24 MiB, `kMaxBatchBcn=4`, bombeo `poll_events()` en bucles de lote y limpieza total de sondas `[SONDA TEMPORAL]`.

## 4. Resultados de verificacion secuencial

### 4.1 Pruebas, higiene y puertas Debug

- Higiene de sondas (`cpp/` y `rust/`): `RESIDUAL_HITS=0` para `[SONDA`, `SONDA_`, `sonda_` y `YOTEI_DISABLE_`.
- Higiene git: 147 archivos rastreados en `git ls-files`, 0 archivos locales o protegidos; `Reporte fin de Fase.MD` y `cpp/include/yotei_core.h` confirmados ignorados.
- `cargo test --workspace`: `EXIT=0`, 146/146 (`11 + 82 + 16 + 37`), 0 fallos, 0 warnings.
- Debug Gate 1 (`scripts\build.cmd --run`, `VK_LOADER_LAYERS_DISABLE=~implicit~`, `p29_close_dbg_gate1.log`): `EXIT=0`, 0 warnings, `INT41/INT42: int41_noop=OK (ret=42, traps=1) | int42_fault=OK`, `Validation: ON (VK_LAYER_KHRONOS_validation)`, `SMOKE TEST OK`.
- Debug Gate 2 (`build\yotei_vk.exe --boot-probe`, `p29_close_dbg_gate2.log`): `EXIT=0`, `total_global=1026`, `fallbacks=0`, `fallos=0`.
- Debug Gate 3 (`build\yotei_vk.exe --boot-probe --lle-libc --threads`, `p29_close_dbg_gate3.log`): `EXIT=0`, `total_global=1026`, `fallbacks=0`, `fallos=0`, `unjoined=0`.
- Debug Gate 4 (`build\yotei_vk.exe --boot-window-smoke --auto-close --timeout-ms=45000`, `p29_close_dbg_gate4.log`): `EXIT=0`, `Validation: ON`, `flips=5`, `last_fb=3840x2160`, `frames=118`, `swaps=118`, `cb0_surfaces=107`, `ds_surfaces=1`, `pm4_draws_vk=41` (`z_only=2`, `ds_conv=2`), `pm4_dispatches_vk=336` (`ind_vk=46`, `ind_ssbo=8`, `ind_miss=0`), `undrained_drops=(0,0,0)`, `snap_miss=(0,0)`, `cap_drops=(0,0)`, `guest_pipes=23/23+cs=87/87`, `fallbacks=0`, `validation_msgs=0`, `BOOT WINDOW OK`.

### 4.2 Release 160 s A/B limpio vs `pre-v0.29`

- Build Release (`scripts\build.cmd --release`, `p29_close_rel_build.log`): `EXIT=0`, 0 warnings.

| Metrica | `pre-v0.29` caliente (`p28_close_rel_160s_pass2.log`) | F29 cierre pasada 1 (`p29_close_rel_160s_pass1.log`) | F29 cierre pasada 2 (`p29_close_rel_160s_pass2.log`) |
| --- | --- | --- | --- |
| `pipelines.vkcache` (`YVKC hit`) | 130.78 MiB (`abi=0xd6a0...`) | 38.11 MiB (`abi=0x55dc...`) | 38.11 MiB (`abi=0x55dc...`) |
| `fallbacks` (`YE4dbtbz6OE`) | 2 | 0 | 0 |
| `VFS unique` / `bytes_read` | 6422 / 6.36 GB | 5767 / 5.97 GB | 6421 / 6.35 GB |
| `flips` / `last_fb` | 8029 / `3840x2160` | 6216 / `3840x2160` | 8280 / `3840x2160` |
| `Vulkan frames` / `swaps` | 7430 / 6957 | 7534 / 7522 | 7807 / 7277 |
| `pm4_draws_vk` | 243130 | 126443 | 269185 (+10.7%) |
| `z_only` / `ds_conv` | 105580 / 34623 | 30125 / 6175 | 116878 / 27415 |
| `draw ind_vk` / `ind_ssbo` / `ind_miss` | 13170 / 11256 / 5700 | 0 / 0 / 0 | 18420 / 16405 / 3700 |
| `pm4_dispatches_vk` | 562103 | 609222 | 602966 (+7.3%) |
| `disp ind_vk` / `ind_ssbo` / `ind_miss` | 44523 / 4633 / 6485 | 64000 / 11724 / 2097 | 56336 / 9693 / 3829 |
| `tsharp_uploads` / `tsharp_cache_hits` | 44467 / 186537 | 23121 / 115949 | 12839 (-71.1%) / 300226 |
| `bcn_native` | 145 | 1582 | 254 |
| `undrained_drops (d,c,g)` | (709433, 668201, 45604) | (0, 798446, 0) | (789684, 229527, 0) |
| `WASAPI drops` / `underruns` | 0 / 36 | 0 / 1 | 0 / 5 (-86.1%) |
| `snap_miss` / `cap_drops` | (0, 0) / (0, 0) | (0, 0) / (0, 0) | (0, 0) / (0, 0) |
| `validation_msgs` | 0 | 0 | 0 |
| `CB0` `unique_rgb` / `max_rgba` | 256 / `(255,0,107,255)` | 3 / `(2,2,2,255)` | 896 / `(255,255,255,255)` |

- Validacion extendida de 240 s caliente (`p29_rel_240s_audio3axes.log`): `EXIT=0`, `flips=11074`, `frames=10057`, `pm4_draws_vk=351334`, `pm4_dispatches_vk=945307`, `WASAPI pushed=11475712 played=11475712 drops=0 underruns=4`, `SONDA_AUDIO_LOCK=0` bajo `Mutex<HleDispatcher>`, `validation_msgs=0`.

## 5. Pendientes para Fase 30

- Reducir `draw ind_miss` (`3700`) y `disp ind_miss` (`3829`) en escena 3D caliente, investigando los productores de buffers indirectos que aun no resuelven por `ssbo_buffer_cache_` y eliminando el poligono rosa transitorio de arranque de escena.
- Perfilar y reducir los `undrained_drops` de draws (`789684`) y el `build_batch_ms` residual (`53..67 s` en 240 s) junto a `ssbo_cache mem_ops` (`125575`) para acelerar el throughput de frames 3D.
- Auditar la calidad visual de la escena 3D viva (iluminacion, materiales G-Buffer y postproceso) tras consolidar `pre-v0.30`.
