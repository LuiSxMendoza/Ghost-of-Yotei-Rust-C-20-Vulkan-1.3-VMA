# yotei-vk

Versión actual: `pre-v0.34` · Repositorio: [LuiSxMendoza/Ghost-of-Yotei-Rust-C-20-Vulkan-1.3-VMA](https://github.com/LuiSxMendoza/Ghost-of-Yotei-Rust-C-20-Vulkan-1.3-VMA)

Runtime de portabilidad híbrido de investigación técnica para ejecutar binarios y assets de **Ghost of Yotei** (PS5, `PPSA26344`) en PC Windows x64.

> Proyecto independiente de ingeniería inversa y emulación, **sin afiliación** con Sony Interactive Entertainment ni Sucker Punch Productions. No incluye ni distribuye activos, claves ni binarios de juegos comerciales. Todo el trabajo se realiza en modo **solo lectura** sobre la copia del juego del usuario.

---

## Estado Actual y Progreso de Arranque

| Área | Semáforo | Estado real (`pre-v0.34`) |
| --- | --- | --- |
| ¿Bootea el juego? | Cruza `CSwReqWarp` + asistente 4K + escena 3D (`--auto-wizard` 240/280 s: `701+400` pipelines, `0` timeouts, `EXIT=0`) | En Release `--auto-wizard` 240 s (`p33_close2_wizard_240s.log`), cruza `CROSS #10` (`guest_pipes=315+402`, `pm4_draws_vk=311727`, `ds_clr=10359(pm4=6317,uav_alias=655)`, `draw/disp ind_miss buf=0`); en 280 s (`p33_close2_wizard_280s.log`), compila `701+400` pipelines (`cap_hits=(0,0)`, `0` timeouts, `draw ind_miss buf=4`, `disp ind_miss buf=0`); en Release 160 s limpio (`p33_final_rel_160s.log`), `frames=6068`, `pm4_draws_vk=143498` (`z_only=52572`), `ds_clr=5341(pm4=2454,uav_alias=190)`, `draw/disp ind_miss buf=0` y `disp ind_miss=849` (-46.7% vs `pre-v0.33`). |
| Ventana y Render (Profundidad/G-Buffer 3D real + aliasing `UAV2D -> CB0` + UI 4K) | `DepthSurface 0x5002870000` no constante + G-Buffer `0x5052bd0000` poblado + `uav_alias_clear` activo | `DepthSurface 0x5002870000` pasa de constante `1.0` a gradiente 3D real (`z=[0.005612, 1.0]`, `mean=0.43433..0.61515`, `nan_inf=0`), G-Buffer `0x5052bd0000` rasteriza geometria real (`nz=5447/518400`, `max=253`), `uav_alias_clear` limpia `0x5063c20000` (`uav_alias=190..655`), `deferred_drain_db_clears` + `USER_SGPR` preservan clears PM4/HTILE, UI 4K intacta (`unique_rgb=7579`) y `validation_msgs=0`. |
| Shaders y Descriptores RDNA2 | `LIFTER_ABI_VERSION=35` (`abi=0x3144fb9f19a269b5`) + `pipelines.vkcache` bit-determinista (`71001326 B`) | 41 tests `shader-lifter` validados con `spirv-val.exe --target-env vulkan1.3`, `is_vgpr_unwritten`, modificadores F32 en `v_mov_b32`, opcodes NGG/VS, `SgprOriginState` por bloque CFG, `MAX_SSBO_SLOTS = 32` (`VS 0..19` / `FS 20..31`), snapshots submit-time `kind:3`/`kind:4`, `pick_indirect_anchor` y `pipelines.vkcache` bit-determinista en `71001326 B` (`0 B` de deriva). |
| Vídeo y Audio (`LibAtrac9` + WASAPI) | Intro H.264 1080p fluida + `WASAPI drops=0` / `underruns=2` (160 s) y `12` (`--auto-wizard`) | `Videodec2` 1080p; `WASAPI drops=0` sostenido en todas las corridas (`underruns=2` en 160 s y `12` en `--auto-wizard` 240/280 s bajo ráfagas de `701+400` pipelines). |
| Entrada (`libScePad`) y VFS/APR/AIO | Control interactivo + `--auto-wizard` opt-in + solo lectura (`writes_rejected=0`) | VFS solo lectura intacto (`writes_rejected=0`); entrada `libScePad` activa (XInput/teclado Win32) más modo `--auto-wizard` opt-in estable hasta 280 s (`0` timeouts). |
| CPU / ABI / HLE | 155/155 tests Rust + 4 puertas Debug limpias | 155/155 tests (`11+87+16+41`, 0 fallos, 0 warnings), 4 puertas Debug secuenciales en `EXIT=0` (`Validation: ON`, `fallbacks=0`, `undrained_drops=(0,0,0)`, `snap_miss=(0,0)`, `cap_hits=(0,0)`, `ind_miss=0`, `validation_msgs=0`), `RESIDUAL_HITS=0` y 0 warnings en Debug/Release. |

Qué hace hoy: `--boot-window` reproduce la cinemática introductoria H.264 1080p, presenta la UI interactiva 4K (`3840x2160`) intacta y, bajo `LIFTER_ABI_VERSION=35` (`pipelines.vkcache` bit-determinista en `71001326 B`), rasteriza profundidad 3D no constante en `DepthSurface 0x5002870000` (`z=[0.005612, 1.0]`, `mean=0.43433..0.61515`, `nan_inf=0`) y geometría 3D en G-Buffer `0x5052bd0000` (`nz=5447/518400`, `max=253`), activa dispatches indirectos reales sobre `0x504ec10000` (`0x8000414800` `[65535,1,1]`, `0x80003a2e00` `[22959,1,1]`), preserva clears PM4/HTILE ante `undrained_drops` (`deferred_drain_db_clears` + `USER_SGPR`), aplica limpieza selectiva `uav_alias_clear` en `0x5063c20000`, baja `disp ind_miss` -46.7% en 160 s (`ind_miss buf=0`) y compila `701+400` pipelines en `--auto-wizard` 280 s sin timeouts.

Hasta dónde arranca y qué lo detiene: el runtime sostiene `160 s` limpios y `240/280 s` con `--auto-wizard` en Release (`EXIT=0`, `0` timeouts, `guest_pipes=701+400`, `WASAPI drops=0`, `snap_miss=(0,0)`, `cap_drops=(0,0)`, `validation_msgs=0`) con profundidad y G-Buffer 3D poblados, pero la iluminación diferida 3D final aún queda incompleta porque los productores Compute `0x80003fec00` y `0x8000400700` dependen de reducciones wavefront DPP (`273..280`/`228`), `Permlanex16B32`, `ReadlaneB32` y elección de lane que dejan el resto de los `ind16` en cero. Frontera exacta siguiente (Fase 34): lowering de esas reducciones wavefront Compute para poblar los `ind16` en cero, diagnóstico del clear de profundidad en `f=10131 dm=1` (`0x5002870000`) y la cadena deferred `0x504ec10000 -> 0x5063c20000 -> 0x5000860000 -> 0x5007190000`, y ajuste de `WASAPI underruns` (`12 -> <10`) y de los `4` `draw ind_miss buf` residuales en 280 s.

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
| Fase 20 | Completada | `LIFTER_ABI_VERSION=19` (`abi=0x5876dc229cee4fa6`), `BLK-059`..`BLK-062`: precarga `PushConstF32` en `cfg_mode` encendiendo GDS en GPU (`6` dwords no nulos en `rdna2_gds_buffer_`), split-lock APR fuera de `Mutex<HleDispatcher>` (`PendingBlockingOp::AprExecute`), cierre del lock-gap PM4 (`snap_miss=(disp=0,draw=0)`, `PM4_SNAPSHOT_POOL_LEN=1024`, `MAX_GDS_OPS=2048`), decisión final limpia sobre `h=2` en `LibAtrac9` (`peak=0.533`, `drops=0`), `0` warnings de compilación, `118.792` instrucciones levantadas (`unknown=0`), `guest_pipes=24/24+cs=95/95`, `98/98` tests Rust con `spirv-val.exe` y `validation_msgs=0` (corte `pre-v0.21`). |
| Fase 21 | Completada | `LIFTER_ABI_VERSION=20` (`abi=0x9bb5eb20980ef911`), LDS `DS_*2` + fix de offset LDS single de 16 bits con test de regresión, telemetría `undrained_drops=(0,0,0)`, `snap_miss=(0,0)`, `BLK-063`..`BLK-065`, `100/100` tests Rust con `spirv-val.exe`, `guest_pipes=24/24+cs=95/95`, `validation_msgs=0`, y recheck Release 120 s con `WASAPI drops=0`, `peak=0.533` (corte `pre-v0.22`). |
| Fase 22 | Completada | `LIFTER_ABI_VERSION=21` (`abi=0x42520ef70fb02461`), `BLK-066`..`BLK-070`: gating unificado de traza draw+dispatch, tabla de productores `CB_COLOR0..7`/`DB_Z` (`trace_producers.txt`), sonda no-PM4 `2A` cerrada y retirada, convivencia `CB0/MRT`↔UAV (`UAV2D_BLOCKED_CB0: 196->0`, `CB0_INH: 14->0`, 5 `MRT1..3` materializados con `flags=1`), `independentBlend`, Opción A lineal `UNORM`, techo `cb0_surface_cache_` en `256u`, `104/104` tests Rust, `guest_pipes=26/26+cs=95/95`, `validation_msgs=0` y Release 120 s con `WASAPI drops=0`, `peak=0.533` (corte `pre-v0.23`). |
| Fase 23 | Completada | `LIFTER_ABI_VERSION=22` (`abi=0x7881d0e6f7692661`, `:uav2d-fmt-unk`), `BLK-071`..`BLK-073`: formatos reales RDNA2 / HDR `FP16` por MRT (`vk_cb_format.hpp`), banco `T#` en `FP16` sin penalización WC (`WASAPI drops 2400->0`), intercalado cronológico `draw <-> dispatch <-> gds` por `op_seq` (`26` transiciones `CS <-> GFX`/frame), `CB_BLEND0..7_CONTROL` independiente por MRT, fix `dbOlWdppb4o` restaurando `DB_Z_INFO zvalid=1`, `109/109` tests Rust, 4 puertas Debug limpias y Release 120 s con `WASAPI drops=0`, `peak=0.533`, `validation_msgs=0` (corte `pre-v0.24`). |
| Fase 24 | Completada | `LIFTER_ABI_VERSION=23` (`abi=0x82a3d523e1a7acc0`), `BLK-074`..`BLK-077`: diagnóstico causal por evento `op_seq`, registro Oberon `0xA007` (`3840x2160`) con guarda `zvalid`, drenado atómico FFI `yotei_runtime_pm4_drain_batch`, crop `T#` (`req_w`/`req_h` clamp `1920x1080`) + cache key `(src_w, src_h)` + `vkCmdClearColorImage` en `res_changed` eliminando la saturación blanca `~0.998` en `CB0`, soporte `MIMG 0x37/0x24/0x4f/0x1f` y `DS 0xdf` validado con `spirv-val.exe`, auditoría `WASAPI drops` sin contención de lock, `114/114` tests Rust, 4 puertas Debug + Gate 4 caliente limpias y Release 120 s con `577` flips y `validation_msgs=0` (corte `pre-v0.25`). |
| Fase 25 | Completada | `LIFTER_ABI_VERSION=24` (`abi=0xfd1e998f6932ac8c`), `BLK-078`..`BLK-083`: Depth/Stencil Vulkan real (`depth_surface_cache_`, `z_only`, `ds_conv`, `FragDepth`), cruce de `CSwReqWarp` (`pending=Some(0)`), `6418` archivos únicos (`6.41 GB`), audio de menú real (`AudioOut2 nonzero=17361`, `WASAPI drops=0`, `underruns=2`), `LibAtrac9` vendoreado y endurecido en `third_party/libatrac9/`, endurecimiento VEH (`demand-commit`, `unmap_range`, `int 0x41` retail), split-lock VFS, skip PM4 en video, snapshots atómicos de draw dentro de `yotei_runtime_pm4_drain_batch` (`snap_miss=(0,0)`), `126/126` tests Rust, 4 puertas Debug limpias y Release 120 s con `flips=5023`, `guest_blits=3040` y `validation_msgs=0` (corte `pre-v0.26`). |
| Fase 26 | Completada | `LIFTER_ABI_VERSION=31` (`abi=0xd6a05775919bd395`), `BLK-084`..`BLK-092`: LRU `cb0_surface_cache_` (512), caché SSBO GPU persistente (`ssbo_buffer_cache_` 512) + sanitizador `kIndirectSanitizeSpv` + esperas bombeadas anti-hang, aislamiento `V#` RO de Vertex en staging 16 MiB/frame, `MUBUF`/CAS-64/swap x3-x4/`v_mul_hi_u32`/`v_cvt_f32_ubyte0..3`/`s_getpc_b64`/`omod` SDWA/`DPP` `OpDPdx`/`OpDPdy`, snapshot submit-time `vs=0x80003f9700`, muestreo nativo directo de `Cb0Surface` y caché GPU HD `hd_tex_cache_` hasta `2048x2048`, salto visual en `CB0` (`unique_rgb=33173`, `non_dominant=53.65%`) con iconos UI nítidos, texto fino y primeros polígonos 3D, `137/137` tests Rust, 4 puertas Debug limpias y Release 160 s con `WASAPI drops=0`, `snap_miss=(0,0)` y `validation_msgs=0` (corte `pre-v0.27`). |
| Fase 27 | Completada | `LIFTER_ABI_VERSION=31`, `BLK-093`..`BLK-095`: detile exacto `mip 0` GFX10/PS5 (`mip0_byte_offset`), preservación de alfa real en `BC1`/`BC2`/`BC3`/`BC7`, ventana ISA `+4096 B` + pool compacto `vs_srt_vb` (256 slots / 8 MiB) sin `staged_ro_ssbo_map`, presentación Ruta 1B sincronizada a `IT_NOP` `"FLIP"` + `flip_fb_va` con lotes offscreen y `Sleep(1)`, 4K selectivo en presentables con intermedias 1080p + escalado proporcional `vp`/`sc` + LRU de profundidad, asistente de primer arranque en 4K nítido, `139/139` tests Rust, 4 puertas Debug limpias y Release 160 s caliente con `WASAPI drops=0`, `underruns=9`, `flips=8267`, `guest_pipes=122/122+cs=165/165` y `validation_msgs=0` (corte `pre-v0.28`). |
| Fase 28 | Completada | `LIFTER_ABI_VERSION=31`, `BLK-096`: draws indirectos `0x24`/`0x25` en GPU con sanitizador `kIndirectDrawSanitizeSpv` e index buffers desde `ssbo_buffer_cache_` (`ind_vk=13170`), `PM4_GDS_OP_MEM_COPY = 7`, Compute SSBO `kind == 2`/`4`, 1024 slots/frame, pases Null-PS Z-only (`z_only=105580`) y G-Buffer activos, carga nativa Vulkan `BC6H`/`BC7` (`textureCompressionBC`, `detile_bcn_blocks` con `mip0_byte_offset`, `hd_tex_cache_` 64/256 MiB), corte al primer `FLIP <= cutoff` (`.find()`), caps `384/1024/192/1`, `kMaxCb0Surfaces=768`, `pm4_draws_vk=243130` (+125.8%), `undrained_drops.disp` -59.2%, `141/141` tests Rust, 4 puertas Debug limpias y Release 160 s con `WASAPI drops=0`, `snap_miss=(0,0)` y `validation_msgs=0` (corte `pre-v0.29`). |
| Fase 29 | Completada | `LIFTER_ABI_VERSION=32` (`abi=0x55dcca089c7bea75`), `BLK-097`..`BLK-099`: `InstanceIndex`, 24 SSBOs, `SAD`/`VOP3P`, `CS ind_smem`, CBVs VS no alineados y filtro SSBO eliminando el mosaico `(0,0)` y la saturación fucsia HDR en `0x5000860000`/`VideoOut`; emisión SPIR-V bit-determinista (`BTreeMap`) fijando `pipelines.vkcache` en `38.11 MiB` sin bloqueos "No responde" (`compile_gfx_ms` `25.89 s -> 0.48 s`, `max_poll_gap_ms` `3552 ms -> 223 ms`); `BC1..BC7` nativo y `hd_tex_cache_` 512/512 MiB (`tsharp_uploads` -71.1%); plan de 3 ejes de audio (`AudioOut2State`/`AjmState` fuera de `Mutex<HleDispatcher>`, fast-path concurrente `libkernel`/19 `libSceAgc`, `4096`/`3072` y `THREAD_PRIORITY_ABOVE_NORMAL`: `WASAPI drops=0`, `underruns=5` en 160 s / `4` en 240 s); stubs `libSceNpUniversalDataSystem` (`fallbacks=0`); 146/146 tests Rust y 4 puertas Debug limpias (corte `pre-v0.30`). |
| Fase 30 | Completada | `LIFTER_ABI_VERSION=32`, `BLK-100`..`BLK-103`: `--auto-wizard` opt-in (`kAutoWizardMinGfxPipes=96`, 8 pulsos `CROSS`, `293+385` pipelines con `cap_hits=(0,0)`), `IT_DRAW_INDEX_INDIRECT_MULTI` (`0x38`) + `vkCmdDrawIndexedIndirectCount` (`draw ind_miss` -99.1%..-100%), LRU SSBO P2a/P2b + TTL 350 ms `hd_tex_hash_cache` (`ssbo_cache mem_ops` -95.1%, `undrained_drops.draw` -99.95%), fin de clear `res_changed` y `UPLOAD_CAP` en UI, `MAX_SHADER_LIFT_BYTES=128 KiB` poblando el G-Buffer 3D (`0x5052bd0000`/`MRT1..4`), `WASAPI drops=0`/`underruns=1` en 160 s, 147/147 tests Rust y 4 puertas Debug limpias (corte `pre-v0.31`). |
| Fase 31 | Completada | `LIFTER_ABI_VERSION=33` (`abi=0xd1b943c27b0b4bb2`), `BLK-104`..`BLK-106`: Fragment SSBO disjunto en `binding 7` (`NonWritable`) y sub-SRT CS con `pipelines.vkcache` bit-estable en `70.95 MiB`, decodificador Thick 3D `decode_3d_to_rgba16f` + `UAV3D`/3D en Fragment + filtro `img_type != 10`, `indirect_page_hints` + `IT_SET_BASE` 16 KiB + `IT_WRITE_DATA <= 256 B` + pacing cooperativo `pending_disps` + WASAPI `6144`/`4096`/`HIGHEST` (`--auto-wizard` 240 s: 10 `CROSS`, `724+408` pipelines, `disp ind_miss` -25.6%, `undrained_drops` -56.2%..-100%, `WASAPI drops=0` / `underruns=1` en 160 s), 149/149 tests Rust, 4 puertas Debug limpias y diagnóstico forense `FRAME=7121` (corte `pre-v0.32`). |
| Fase 32 | Completada | `LIFTER_ABI_VERSION=33` (`abi=0xd1b943c27b0b4bb2`, `pipelines.vkcache=70998783 B`), `BLK-107`..`BLK-109`: clear por frame de `DepthSurface`/HTILE (`REG_DB_RENDER_CONTROL` `0xA000`, clears DMA/CS HTILE, `db_clear_mask`), resolución sub-SRT PBR ABI-neutral (`slot_from_vs`, `PM4_VS_SRT_SNAP_KEY=-100`), endurecimiento indirecto (`IT_SET_BASE` 32 KiB, `inline_data` 256 B, fallback CPU->SSBO acotado, clamps `262144u`, `ind_miss buf=0`, `ssbo_cache mem_ops` `165484 -> 56222..70878`, `disp ind_miss` -49.3% en 160 s), pacing `disp_pct >= 65`, anillo WASAPI `1000 ms` (`200/150 ms`, `underruns` `23 -> 5..6`, `drops=0`), `kMaxWait=15000 ms` en `wait_fence_pumped` (`0` timeouts post-`CROSS #8`), `151/151` tests Rust, 4 puertas Debug limpias (`Validation: ON`, `validation_msgs=0`) y diagnóstico raíz 3D para Fase 33 (corte `pre-v0.33`). |
| Fase 33 | Completada | `LIFTER_ABI_VERSION=35` (`abi=0x3144fb9f19a269b5`, `pipelines.vkcache=71001326 B` bit-determinista), `BLK-110`..`BLK-112`: `is_vgpr_unwritten`, modificadores F32 en `v_mov_b32`, opcodes NGG/VS, `SgprOriginState` por bloque CFG, `MAX_SSBO_SLOTS = 32` (`VS 0..19` / `FS 20..31`) y snapshots submit-time `kind:3`/`kind:4`, desbloqueando `DepthSurface 0x5002870000` 3D no constante (`mean=0.43433..0.61515`), G-Buffer `0x5052bd0000` (`nz=5447/518400`) e `IND16` reales sobre `0x504ec10000`; `deferred_drain_db_clears`, `USER_SGPR` + `V#` inline `DBCLR_CS`, `uav_alias_clear` en `0x5063c20000`, `want_cnt` + `pick_indirect_anchor`, `155/155` tests Rust, 4 puertas Debug limpias (`Validation: ON`, `validation_msgs=0`), Release 160 s (`WASAPI drops=0`/`underruns=2`, `disp ind_miss` -46.7%, UI 4K intacta) y `--auto-wizard` 240/280 s (`701+400` pipelines, `0` timeouts, corte `pre-v0.34`). |
| Fase 34 | Siguiente (rumbo a `v0.1`) | Reducciones wavefront Compute DPP (`273..280`/`228`), `Permlanex16B32`, `ReadlaneB32` y elección de lane en `0x80003fec00`/`0x8000400700` para poblar los `ind16` en cero; clear `f=10131 dm=1` y cadena deferred `0x504ec10000 -> 0x5063c20000 -> 0x5000860000 -> 0x5007190000`; reducción de `WASAPI underruns` (`12 -> <10`) y de los `4` `draw ind_miss buf` residuales en 280 s. |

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
