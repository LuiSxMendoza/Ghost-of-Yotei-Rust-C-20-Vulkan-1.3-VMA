# yotei-vk

**Versión actual:** `pre-v0.20` · **Repositorio:** [LuiSxMendoza/Ghost-of-Yotei-Rust-C-20-Vulkan-1.3-VMA](https://github.com/LuiSxMendoza/Ghost-of-Yotei-Rust-C-20-Vulkan-1.3-VMA)

Runtime de portabilidad híbrido de investigación técnica para ejecutar binarios y assets de **Ghost of Yotei** (PS5, `PPSA26344`) en PC Windows x64.

> Proyecto independiente de ingeniería inversa y emulación, **sin afiliación** con Sony Interactive Entertainment ni Sucker Punch Productions. No incluye ni distribuye activos, claves ni binarios de juegos comerciales. Todo el trabajo se realiza en modo **solo lectura** sobre la copia del juego del usuario.

---

## Estado Actual y Progreso de Arranque

| Área | Semáforo | Estado real (`pre-v0.20`) |
| --- | --- | --- |
| **¿Bootea el juego?** | Cruce completo de `v_splash_america.bsf` + audio real + snapshots inmutables PM4 (`PM4_IN_SMEM=0`/`PM4_IN_VSH=0`) + detección real `VO_FLIP` 4K | En corrida Release de 120 s sin sondas (`build-release/`), completa `/app0/movies/cutscene/v_splash_america.bsf` (`582` cuadros), ejecuta `13.314.712` despachos HLE (`flips=498`, `35` hilos con `fallos=0`, `fallbacks=0`, `writes_rejected=0`), reproduce audio ATRAC9 real y continuo en WASAPI y ejecuta `12.726` draws + `73.347` dispatches RDNA2 invitados (`ind_vk=9.218`) en Vulkan 1.3. |
| **Ventana y Render (`CB0` + UAV + 3D)** | Fin del clear artificial `(48,69,93)` + buffers 4K `VO_FLIP` reales (`0x5005160000`/`0x5007190000`) + canal verde/RGB completo en `0x5059b60000` (`validation_msgs=0`) | Win32 `1280x720` + Vulkan 1.3 + `volk` + `cb0_surface_cache_` unificado (`64` entradas) + separación `cb0_clear_rgba`/`preferred_cb0_va`: `15.656` frames Vulkan (`guest_blits=2.549`, `cb0_blits=12.871`, `cb0_surfaces=107`, `pm4_draws_vk=12.726 [guest=12.726]`, `pm4_dispatches_vk=73.347 [guest=73.347, ind_vk=9.218, ind_miss=1.988]`, `gds_vk=(fill=2.415, copy=8.739)`, `guest_pipes=24/24+cs=95/95 hits=88.438`, `pm4_desc_binds=88.061`, **`uav_writes=56.250`**, **`chain_hits=118.378`**, `tsharp_uploads=5.746`, `tsharp_cache_hits=32.686`, `validation_msgs=0`); `phase19_cb0_capture.png` (`1920x1080`) refleja `CB0` real (`min=(0,0,0,255)`, `max=(2,2,2,255)`, `unique_rgb=3`, `non_dominant=1.53183%`) mientras `D#25/53/64` (`0x5059b60000`) ya genera RGB completo (`uniq=4096 max=[255,255,255,255]`). |
| **Shaders y Descriptores RDNA2** | `LIFTER_ABI_VERSION=18` (`abi=0x344f16fefe998b89`) + LUTs 3D + LDS `Workgroup` 16 KiB + detiling PS5 GFX10 (80 ecuaciones) | Snapshots inmutables PM4 (`PM4_SNAPSHOT_POOL_LEN=256`, `PM4_IN_SMEM=0`, `PM4_IN_VSH=0`), detiling PS5 GFX10 no-RB+ (`PS_SWIZZLE_EQUATIONS` 80 entradas + `kFormatLookup` BC1..BC7/HDR + `LOAD_*_REG` `0x5E..0x61`), `GATHER4_LZ`/`EXP compr` f16x2, 7 opcodes VOP3 (`0x346` `LshlAddU32`) + 10 opcodes GFX10.3 + `SoppOp::Barrier`, CFG estructurado (`c_u32_max_steps=1024`), multi-UAV `b3[8]`, cadena GPU `GDS b4 -> DMA_DATA -> vkCmdDispatchIndirect`, `sampler3D[4]` (`b5`) / `image3D[4]` (`b6`) `RGBA16F`, emulación LDS `Workgroup` 16 KiB (`uint[4096]`) + `OpControlBarrier` y `neg_tex_cache` (`1.123.572` paquetes PM4, `100%` shader match). |
| **Vídeo y Audio (`LibAtrac9` + WASAPI)** | Audio ATRAC9 real, limpio y continuo sin regresiones (`drops=0`) | Pipeline ATRAC9/AudioOut2/WASAPI intacto (`0x30` 12 ch con `mono_handles` + salto `0x01`, `ch_cfg=7 -> 1`, acumulador `RunSplit`, `SceAudioOut2DataFormat` SDK 9.04, ring WASAPI `600 ms` y colchón de 12 granos): en Release 120 s `AudioOut2 nonzero=3.067`, `peak=0.533`, `at9_sf_ok=4.131` (`at9_sf_fail=769` en `h=2`) y **`WASAPI drops=0`**. |
| **Entrada (`libScePad`) y VFS/APR/AIO** | XInput/Steam Input + teclado Win32 + VFS solo lectura | `PadSharedState` lock-free + `PadInputPoller` (`xinput1_4`/`1_3`/`9_1_0` dinámico + teclado Win32: Enter/Z=Cross, Esc/X=Circle, flechas/WASD=D-Pad, Tab/Space=Options; `reads=499`); `eboot.bin` + `libc.prx` LLE + VFS/APR/AIO estrictamente solo lectura (`81.752.665 B` leídos, `writes_rejected=0`). |
| **CPU / ABI / HLE** | `SyncEngine` lock-free + 96 tests Rust en verde | `848` NIDs registrados / `771` handlers implementados (`fallbacks=0`), `96/96` tests Rust en verde (`8`+`50`+`16`+`22`, incl. `spirv-val.exe --target-env vulkan1.3`), `35` hilos Win32 (`fallos=0`), `SyncEngine::should_stop()`/`wake_all_waiters()` lock-free, `GuestRangeCache` (`hits=2.978.800 misses=1.996.746`), filtro canónico `mov r10, rcx; syscall` y build `--release` aislado en `build-release/`. |

**Qué hace hoy:** `--boot-window` ejecuta `eboot.bin` + `libc.prx` LLE en `35` hilos Win32 (`0` fallos, `0` fallbacks), reproduce completo `/app0/movies/cutscene/v_splash_america.bsf` con **audio ATRAC9 real, limpio y continuo en WASAPI (`drops=0`, `peak=0.533`, `at9_sf_ok=4.131`)**, consolida **`BLK-050`..`BLK-058`** con **`LIFTER_ABI_VERSION=18` (`abi=0x344f16fefe998b89`)**, snapshots inmutables PM4 (`PM4_IN_SMEM=0`, `PM4_IN_VSH=0`), fin del clear artificial `(48,69,93)` y detección real de buffers 4K `VO_FLIP` (`0x5005160000`/`0x5007190000`), canal verde y RGB completo en `0x5059b60000`, detiling PS5 GFX10 de 80 ecuaciones, LUTs 3D (`sampler3D[4]`/`image3D[4]`), emulación LDS `Workgroup` 16 KiB, CFG estructurado, multi-UAV `b3[8]` y cadena GPU `GDS -> DMA_DATA -> vkCmdDispatchIndirect`, alcanzando **`guest_pipes=24/24+cs=95/95`**, **`uav_writes=56.250`**, **`chain_hits=118.378`**, **`ind_vk=9.218`** y **`validation_msgs=0`** (`96/96` tests Rust con `spirv-val.exe`).

**Hasta dónde arranca y qué lo detiene:** la salida real de `CB0` (`0x5005160000`/`0x5007190000`, `phase19_cb0_capture.png`: `min=(0,0,0,255)`, `max=(2,2,2,255)`, `unique_rgb=3`, sin el fondo artificial `(48,69,93)`) muestra todavía valores cercanos a cero porque lee `0x5000860000` alimentada por una cadena de ceros (`C#19..#25`, `D#17`/`D#18`/`D#44`, y GDS `0xd18`/`0xd28` en cero tras `cs_80003f7b00`/`cs_80003a8a00`), mientras que `D#25/53/64` (`0x5059b60000`) ya produce RGB completo (`uniq=4096 max=[255,255,255,255]`). **Siguiente hito (Fase 20, rumbo a `v0.1`):** destrabar la cadena de ceros (`C#19..#25`, `D#17`/`D#18`/`D#44`) hacia `0x5000860000 -> 0x5005160000/0x5007190000`, investigar las escrituras GDS de `cs_80003f7b00`/`cs_80003a8a00`, reducir la contención `HLE_LOCK` en APR (`qvMUCyyaCSI`/`ASoW5WE-UPo`) y tomar la decisión final sobre `h=2` en `LibAtrac9`.

---

## Arquitectura híbrida

`yotei-vk` combina un frontend nativo C++20 con un núcleo de portabilidad en Rust, unidos por una frontera FFI C plana con propiedad estricta de memoria (Rust asigna y libera todo lo que cruza la frontera).

| Capa | Tecnología | Ruta |
| --- | --- | --- |
| Frontend / GPU / ventana | C++20, Vulkan 1.3, VMA 3.1.0, CMake + Ninja | `cpp/` |
| Core FFI (puente C) | Rust `staticlib` `yotei_core` + cbindgen 0.27 | `rust/ffi/` |
| Loader de imágenes | Rust (sondeo/parseo de solo lectura ELF/SELF) | `rust/loader/` |
| HLE `libSce*` | Rust (registro y despacho de stubs) | `rust/hle/` |
| Shader lifter RDNA2 -> SPIR-V | Rust (decodificador GFX10.3 -> IR SSA -> SPIR-V 1.6) | `rust/shader-lifter/` |
| Pipeline cache en disco | C++20 (`YVKC` + `VkPipelineCache`, 3 etapas, 4 workers) | `cpp/vk-cache/` |

- **Backend Vulkan 1.3 + `volk` + VMA:** cargador dinámico `volk` (`VK_NO_PROTOTYPES`), instancia con `VK_LAYER_KHRONOS_validation` + `VK_EXT_debug_utils` en Debug, WSI Win32 + swapchain con `VK_KHR_swapchain` y Dynamic Rendering (`vkCmdBeginRendering`/`vkCmdPipelineBarrier2`/`vkQueueSubmit2`); selección de GPU con `dynamicRendering`, `synchronization2`, `bufferDeviceAddress`, `descriptorIndexing` y `timelineSemaphore`; extensiones dinámicas `VK_EXT_descriptor_buffer` y `VK_EXT_memory_budget`; colas dedicadas Graphics / Async Compute / Transfer DMA; presupuesto de VRAM real.
- **Pipeline cache:** `cache/pipelines.vkcache` con etapas `ColdPrecompile`, `LoadingScreen` y `AsyncBackground`.
- **Shim de futex:** `cpp/futex_shim.cpp` resuelve `WaitOnAddress`/`WakeByAddress*` delegando en `Rtl*` de `ntdll` (ver `BLOQUEOS_SUPERADOS.md`, `[BLK-001]`).

---

## Entorno y requisitos

- **SO:** Windows x64.
- **Compilador C++:** MSVC / Visual Studio 2022 (C++20, `/W4`).
- **CMake** >= 3.24 y **Ninja**.
- **Vulkan SDK** 1.3+ (headers, `vulkan-1.lib`, capa de validación y `glslc`).
- **Rust** con toolchain MSVC (`x86_64-pc-windows-msvc`), `cargo` en el `PATH`.
- **Git** (CMake usa `FetchContent` para descargar `volk` `vulkan-sdk-1.4.363.0`, VMA `v3.3.0` y `LibAtrac9`).

Versiones verificadas en la máquina de referencia: MSVC 19.52, CMake 4.5.1, Ninja 1.13.2, Rust 1.100.0, Vulkan SDK 1.4.363, Windows SDK 10.0.26100.

---

## Compilación y ejecución rápida

El script unificado activa MSVC (`vcvars64.bat`), configura CMake + Ninja si falta `build/build.ninja`, compila, ejecuta `cargo test --workspace` y, con `--run`, lanza el smoke test.

```bat
:: Debug (por defecto): compila y pasa los tests de Rust
scripts\build.cmd

:: Release aislado en build-release\ (sin sobrescribir Debug)
scripts\build.cmd --release

:: Compila, pasa tests y ejecuta el smoke test (usa local_config.toml)
scripts\build.cmd --run
```

- El script localiza `vcvars64.bat` en la ruta de esta máquina (`H:\Archivos de Programa\Visual Studio\Productos\VC\Auxiliary\Build\vcvars64.bat`) con fallback a `vswhere`. Devuelve el exit code real si falla cualquier paso.
- **Configuración local:** crea `local_config.toml` en la raíz (ignorado por git) con la ruta de tu copia del juego:

  ```toml
  game_data_dir = "H:/PC Ports Rooms/PS5/Ghost of Yotei/Data"
  title_id = "PPSA26344"
  ```

  El ejecutable también acepta la ruta como primer argumento: `build\yotei_vk.exe "RUTA\Data"`.
- **Salida esperada del smoke test:** `SMOKE TEST OK`, código de salida `0` y **0 errores/warnings** de `VK_LAYER_KHRONOS_validation`. Se guarda `cache/pipelines.vkcache`.

---

## Mapa de gobernanza y documentación

| Archivo | Contenido |
| --- | --- |
| [`AGENTS.md`](AGENTS.md) | Constitución operativa compartida (OpenCode + Antigravity): control de compactaciones, barandillas, flujo de trabajo y política de versionado/push gobernado. |
| [`CHANGELOG.md`](CHANGELOG.md) | Historial de cambios por corte de versión (`pre-v0.01`, `pre-v0.02`, ...). |
| [`ESTADO_PROYECTO.md`](ESTADO_PROYECTO.md) | Hechos permanentes: arquitectura, entorno, crates, smoke test y resumen de fases. |
| [`SESION_ACTUAL.md`](SESION_ACTUAL.md) | Pizarra viva y acotada (máx. 100 líneas) de la sesión/fase actual. |
| [`SIGUIENTE_PASO.md`](SIGUIENTE_PASO.md) | Plan concreto y criterios de salida de la siguiente fase. |
| [`BLOQUEOS_SUPERADOS.md`](BLOQUEOS_SUPERADOS.md) | Historial acumulativo (append-only) de bloqueos resueltos. |
| [`docs/phase0_recon.md`](docs/phase0_recon.md) | Informe de reconocimiento de Fase 0 en solo lectura. |

**Barandillas clave:** solo lectura estricta sobre la carpeta del juego; ningún commit sin `cargo test --workspace`, build limpio y smoke test con 0 warnings de validación; prohibido `git push` sin instrucción explícita del usuario.

---

## Hoja de ruta

| Fase | Estado | Descripción |
| --- | --- | --- |
| Fase 0 | Completada | Reconocimiento en solo lectura del árbol de datos y `eboot.bin`. |
| Fase 1 | Completada | Loader SELF/ELF + tabla dinámica SCE (NIDs) en `rust/loader` (corte `pre-v0.02`). |
| Fase 2 | Completada | HLE inicial (721 NIDs catalogados, `HleDispatcher` 244 NIDs / 70 handlers) + swapchain Vulkan 1.3 + `volk` + mapeo virtual `eboot.bin` (corte `pre-v0.03`). |
| Fase 3 | Completada | Traductor RDNA2 -> SPIR-V 1.6 + pipeline cache `YVKC` en 3 etapas + primer draw real (corte `pre-v0.04`). |
| Fase 4 | Completada | ABI SysV/Win64 + TLS `fs`/`gs` + VEH + puentes `JMPREL` -> HLE + primer salto controlado a `e_entry` (corte `pre-v0.05`). |
| Fase 5 | Completada | Cobertura HLE de `libc`/`libkernel` (641 NIDs / 442 handlers), `GuestAllocator`, `R_X86_64_DTPMOD64` + DTV multimódulo, LLE real de `sce_module/libc.prx`, `sysvec` y cruce de `0x167348c` hasta `0x16cbf19` (corte `pre-v0.06`). |
| Fase 6 | Completada | Búfer circular forense (64 entradas), resolución de `0x16cbf19` (`libSceAgc::2JtWUUiYBXs`) y `0x16b4e19` (`libSceAgc::f3dg2CSgRKY`, 577 shaders), VFS solo lectura `/app0/` (`5.736.808 B` leídos), 25 módulos HLE (`698` NIDs / `531` handlers, 0 fallbacks) y entrada a `main()` hasta `sceKernelUsleep(1000)` en `0x109c3ba` (corte `pre-v0.07`). |
| Fase 7 | Completada | Multihilo real Win32 (`GuestThreadManager`) con `TlsContext`/DTV/`VehGuard` por hilo, `SyncEngine` real sin lock global, API SSD nativa PS5 APR (`14` `sceKernelApr*`) + `libSceAmpr` (`10` NIDs) solo lectura (`26.905.706 B` leídos, `1.482` shaders AGC, `34` hilos activos, `12.014` despachos) y nueva frontera limpia en `offset=0x16c2884` (corte `pre-v0.08`). |
| Fase 8 | Completada | Resolución de `offset=0x16c2884` (`2JtWUUiYBXs` 51 hashes), `sce::Agc::Shader` 512 B con validación de cabecera `"1234"` (`m_codeSize`/`m_stage`), pila principal de 4 MiB, `libSceVideoOut`/`VrrStatus`, `libSceAudioOut2`, `libSceRtc`, `libSceNet`, `GameUpdate`/`Acm`/`Ajm` (`823` NIDs / `709` handlers, 0 fallbacks), emisión y recorrido recursivo PM4 (`RELEASE_MEM`/`INDIRECT_BUFFER`/`setFlip`) y primer frame GPU + 1.er flip 4K (`3840x2160`, `606` paquetes PM4, `34` hilos, `31.330` despachos, corte `pre-v0.09`). |
| Fase 9 | Completada | Decodificador PM4 Type-3/0/2 y máquina de estados RDNA2 (`24+` opcodes), puente SysV de 12 args + 25 emisores PM4 en `libSceAgc` (`0` `stub0` activos), `GuestEqueue` con contador `pending_triggers` + `ThreadJoin` real (`joined_hle=1`), `libSceSaveData_native` (`836` NIDs / `747` handlers), auditoría de shaders reales (`256/256` a SPIR-V 1.6, `94.3%` ISA), sonda multi-flip (`5` flips estables / `11` en ráfaga extendida con `10.154` PM4) y puente gráfico vivo `--boot-window` (`838` frames Vulkan, `0` warnings, corte `pre-v0.10`). |
| Fase 10 | Completada | `libSceVideodec2` completo (9/9 NIDs) + Windows Media Foundation MFT nativo (`mfplat.dll` dinámico, sin FFmpeg) decodificando 10 cuadros reales H.264 `1920x1080` de `v_splash_america.bsf`, `libSceSystemService::3RQ5aQfnstU`, `sceKernelIsTrinityMode`, `libSceAmpr::j0+3uJMxYJY` (`847` NIDs / `759` handlers, `0` fallbacks), avance a `20` flips estables (`37` flips / `33.958` PM4 extendidos) y puente visual `[LIVE]>[VIDEO]>[CLEAR]` en `--boot-window` (`2.642` frames Vulkan, `1.797` blits `[VIDEO]`, `0` warnings, pausa `[PAUSED - ESC/X]`, corte `pre-v0.11`). |
| Fase 11 | Completada | Reproducción continua de `v_splash_america.bsf` (`CODECAPI_AVLowLatencyMode` + `NO_PTS` en MFT, `DPB=2 AUs`, 26 cuadros en 15 s Debug y >120 continuos), módulo `libSceAjm` (17 NIDs), `libkernel` AIO, `libSceAmpr` ordenado, filtro canónico `mov r10, rcx; syscall`, fast-path concurrente (`RwLock`), auditoría PM4 Oberon (19 opcodes, `20.668` pkts, `261` `DRAWS` y `1.396` `DISPATCHES` con 100% shader match sobre `CB0=0x5056b90000`) y puente Vulkan 1.3 inicial (`pm4_draws_vk=8`, `pm4_dispatches_vk=32`, `validation_msgs=0`, `847` NIDs / `770` handlers, corte `pre-v0.12`). |
| Fase 12 | Completada | Salida de audio nativa Windows WASAPI (`cpp/audio/wasapi_audio_out.{hpp,cpp}`, `--mute`) conectada a `libSceAudioOut2` fuera de lock (`48000Hz/2ch/f32`, diagnóstico `libSceAjm codecs_mask=0x2` ATRAC9), decodificación de `SPI_SHADER_USER_DATA_*` + `V#`/`T#`/`S#`/SRTs en `pm4.rs` (`BLK-032`) y enlazado Set 0 en Vulkan 1.3 (`pm4_desc_binds=40`, `validation_msgs=0`), build `--release` aislado (`build-release/`), `60/60` tests Rust y cruce completo de `v_splash_america.bsf` (`582` cuadros, apertura de `load_menu_catalog.log` y `silence_5sec.at9`, corte `pre-v0.13`). |
| Fase 13 | Completada | Integración de `LibAtrac9` (MIT) fuera de lock en `libSceAjm`, mezcla por grano + ring WASAPI 400 ms con pre-buffering 48 ms, `GuestRangeCache` (`>3.5M` hits en 120 s Release), detiling Morton 8x8 + subida VMA con caché de `T#`/`V#` y transición post-splash, y `libScePad` con XInput/Steam Input + teclado Win32 (`848` NIDs / `771` handlers, `66/66` tests Rust, corte `pre-v0.14`). |
| Fase 14 | Completada | Audio ATRAC9 real, limpio y continuo en WASAPI (`drops=0`, cabecera PS5 `0x30` 12 ch con `mono_handles` + salto `0x01`, `ch_cfg=7 -> 1`, acumulador `RunSplit`, `SceAudioOut2DataFormat` 8 ch Float32, ring 600 ms / re-buffer 21 ms / colchón 12 granos), corrección SH `PS`/`VS`, lifting RDNA2 -> SPIR-V 1.6 validado con `spirv-val.exe` sobre `VS=0x8000416a00` y `PS=0x80003f9b00`, caché de pipelines invitados y GPU Surface Cache `CB0` (`validation_msgs=0`, `70/70` tests Rust, corte `pre-v0.15`). |
| Fase 15 | Completada | `LIFTER_ABI_VERSION=4` con constantes `SMEM`/SRT en `Set 0` binding 2 (`4 KiB`) y SSBO `V#` de `64 KiB`, `117` errores SPIR-V eliminados, salto de `guest_pipes` de `1/4` a `22/95`, colas cronológicas PM4 de `256` draws/dispatches, acumulación `LOAD_OP_LOAD` + `RetiredCb0Surface` sin `DEVICE_LOST`, encadenamiento `cb0_surface_cache_ -> rdna2_tex_image_`, audio ATRAC9/WASAPI sin regresiones (`drops=0`), `73/73` tests Rust y `validation_msgs=0` (corte `pre-v0.16`). |
| Fase 16 | Completada | `LIFTER_ABI_VERSION=5` con escritura UAV (`MimgOp::Store`/`storageImage` y `MubufOp::Store*`/SSBO RW en Compute), cobertura del `100%` (`guest_pipes=22/22+cs=95/95` validados con `spirv-val.exe`), GPU Surface Cache unificado (64 entradas, `uav_writes=12.229`, `chain_hits=3.693`), primera salida no uniforme real en `CB0` (`unique_rgb=295`, `non_dominant=99.05%`), audio ATRAC9/WASAPI intacto (`drops=0`), `75/75` tests Rust y `validation_msgs=0` (corte `pre-v0.17`). |
| Fase 17 | Completada | `LIFTER_ABI_VERSION=6` con multi-textura `sampler2D[8]` indexada por SRT/SGPR, `LocalSize` real desde `compute_num_threads` + `COMPUTE_PGM_RSRC2`, índice `reserved` O(log N) en `GuestRangeCache` (preservando `BLK-040`), salto de `uav_writes` a `52.235` (+327%) y `chain_hits` a `60.000` (+1525%), eliminación del *blue-noise* `0x9000020000` y flashes rojo/amarillo, audio ATRAC9/WASAPI intacto (`drops=0`), `78/78` tests Rust y `validation_msgs=0` (corte `pre-v0.18`). |
| Fase 18 | Completada | `LIFTER_ABI_VERSION=7` (`OpImageFetch`, `OpImageQuerySizeLod`, `vaddr_y` NSA), ventana SRT `1024 B` con alineación exacta 1:1 (`sampled_tex_srt_dwords`), decodificación `BC1`/`BC3`/`BC4`/`BC5`/`BC7` + swizzle `DST_SEL` + formatos HDR GFX10.3, soporte `DI_PT_RECTLIST` (`VK_CULL_MODE_NONE`), salto en `CB0` a `unique_rgb=985` (+339.7%) y `non_dominant=16.14%` (+59.8%), `uav_writes=55.265`, `chain_hits=65.873`, audio ATRAC9/WASAPI intacto (`at9_sf_ok=4.631`, `drops=0`), `80/80` tests Rust y `validation_msgs=0` (corte `pre-v0.19`). |
| Fase 19 | Completada | `LIFTER_ABI_VERSION=18` (`abi=0x344f16fefe998b89`), `BLK-050`..`BLK-058`: snapshots inmutables PM4 (`PM4_IN_SMEM=0`, `PM4_IN_VSH=0`), fin del clear artificial `(48,69,93)` y detección real `VO_FLIP` 4K (`0x5005160000`/`0x5007190000`), canal verde y RGB completo en `0x5059b60000`, detiling PS5 GFX10 (80 ecuaciones) + `kFormatLookup`, `GATHER4_LZ`/`EXP compr`, 7 opcodes VOP3 + 10 GFX10.3 + `SoppOp::Barrier`, LUTs 3D `sampler3D[4]`/`image3D[4]`, LDS `Workgroup` 16 KiB, CFG estructurado, multi-UAV `b3[8]`, cadena GPU `GDS b4 -> DMA_DATA -> vkCmdDispatchIndirect`, `SyncEngine` lock-free, `guest_pipes=24/24+cs=95/95`, `uav_writes=56.250`, `chain_hits=118.378`, `ind_vk=9.218`, `peak=0.533`, `drops=0`, `96/96` tests Rust y `validation_msgs=0` (corte `pre-v0.20`). |
| Fase 20 | Siguiente (rumbo a `v0.1`) | Destrabar la cadena de ceros (`C#19..#25`, `D#17`/`D#18`/`D#44`) hacia `0x5000860000 -> 0x5005160000/0x5007190000`, investigar las escrituras GDS de `cs_80003f7b00`/`cs_80003a8a00`, reducir la contención `HLE_LOCK` en APR (`qvMUCyyaCSI`/`ASoW5WE-UPo`) y decidir el manejo final de `h=2` en `LibAtrac9`. |

---

## Licencias

### Licencia del proyecto

`yotei-vk` se publica bajo **Licencia Personal Source-Available (Todos los Derechos Reservados — Uso Personal y de Investigación)**. Consulta [`LICENSE`](LICENSE) para los términos completos.

### Licencias de terceros activas

| Componente | Licencia |
| --- | --- |
| Vulkan SDK / Headers | Apache-2.0 |
| volk (`vulkan-sdk-1.4.363.0`) | MIT |
| VulkanMemoryAllocator (VMA) 3.3.0 | MIT |
| LibAtrac9 (`Thealexbarney/LibAtrac9`) | MIT |
| Rust std / toolchain | MIT / Apache-2.0 |
| cbindgen 0.27 | MPL-2.0 (solo herramienta de compilación, no enlazada al binario final) |

### Licencias de terceros previstas para fases siguientes

| Componente | Licencia |
| --- | --- |
| Dear ImGui | MIT |
| SPIRV-Tools | Apache-2.0 |
| Tracy | BSD-3-Clause |

---

## Aviso legal y política de no distribución

`yotei-vk` es un proyecto independiente de investigación técnica sin afiliación, patrocinio ni respaldo de Sony Interactive Entertainment ni de Sucker Punch Productions. No incluye ni distribuye activos, claves ni binarios de juegos comerciales. El usuario debe poseer una copia legal del juego; este proyecto solo lee esa copia y nunca escribe en ella.
