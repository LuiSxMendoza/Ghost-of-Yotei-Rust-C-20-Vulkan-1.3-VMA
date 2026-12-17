# yotei-vk

**Versión actual:** `pre-v0.11` · **Repositorio:** [LuiSxMendoza/Ghost-of-Yotei-Rust-C-20-Vulkan-1.3-VMA](https://github.com/LuiSxMendoza/Ghost-of-Yotei-Rust-C-20-Vulkan-1.3-VMA)

Runtime de portabilidad híbrido de investigación técnica para ejecutar binarios y assets de **Ghost of Yotei** (PS5, `PPSA26344`) en PC Windows x64.

> Proyecto independiente de ingeniería inversa y emulación, **sin afiliación** con Sony Interactive Entertainment ni Sucker Punch Productions. No incluye ni distribuye activos, claves ni binarios de juegos comerciales. Todo el trabajo se realiza en modo **solo lectura** sobre la copia del juego del usuario.

---

## Estado Actual y Progreso de Arranque

| Área | Semáforo | Estado real (`pre-v0.11`) |
| --- | --- | --- |
| **¿Bootea el juego?** | Primeros visuales reales del intro `[VIDEO]` (`--boot-window` / `--lle-libc --threads`) | Abre `/app0/movies/cutscene/v_splash_america.bsf` en el hilo `MovieDecoder`, decodifica 10 cuadros reales H.264 `1920x1080` vía `libSceVideodec2` + Windows MFT y los presenta en vivo en Vulkan 1.3 (`guest_blits=1.797`) con 0 fallbacks y 0 fallos; sostiene 20 flips estables (37 flips / 33.958 pkts PM4 en sonda extendida). Aún no llega a menús/3D (`DRAWS=0`). |
| **Ventana y Render** | Presentación viva `[LIVE]>[VIDEO]>[CLEAR]` (`--boot-window`) | Win32 `1280x720` + Vulkan 1.3 + `volk` + blit lineal VMA con prioridad `[LIVE]>[VIDEO]>[CLEAR]`; `--boot-window-smoke` presenta 2.642 frames Vulkan (1.797 blits `[VIDEO]` reales de `v_splash_america.bsf`) con 0 warnings de validación; modo interactivo se queda abierto en `[PAUSED - ESC/X]`. |
| **Shaders RDNA2 -> SPIR-V** | 256/256 reales levantados (94.3% ISA) | Auditoría sobre los 1.482 shaders AGC capturados del juego (100% cabecera `"1234"`): 256/256 levantados a SPIR-V 1.6 (155.169/164.487 instrucciones RDNA2 decodificadas). |
| **Vídeo / Decodificación** | `libSceVideodec2` 9/9 + Windows MFT real | Decodificación real H.264/HEVC Annex-B vía carga dinámica de `mfplat.dll` (sin FFmpeg), NV12 -> RGBA8 BT.709 respetando `MF_MT_MINIMUM_DISPLAY_APERTURE` (`1920x1080`) y ejecución fuera de lock vía `PendingBlockingOp::Videodec2Decode`. |
| **Carga de `eboot.bin`, PRX y VFS/APR** | Multimódulo + PS5 APR solo lectura | `eboot.bin` (`id=1`) + `libc.prx` LLE (`id=2`) + VFS/APR solo lectura (13 archivos únicos, 53.545.122 B leídos incluyendo `v_splash_america.bsf`; `writes_rejected=0`). |
| **CPU / ABI / HLE / PM4** | 847 NIDs / 759 handlers (0 fallbacks) | 34 hilos Win32 reales sin fallos, puente SysV 12 args, decodificador PM4 Type-3 (17.500 pkts en 20 flips / 33.958 pkts en 37 flips), `libSceSystemService::3RQ5aQfnstU`, `sceKernelIsTrinityMode` y `libSceAmpr::j0+3uJMxYJY` cerrando todos los fallbacks del arranque. |

**Qué hace hoy:** `--boot-window` arranca `eboot.bin` + `libc.prx` LLE en 34 hilos reales con 0 fallbacks y 0 fallos, lee 53.545.122 B en solo lectura desde `/app0/` (incluyendo `/app0/movies/cutscene/v_splash_america.bsf`), decodifica en vivo cuadros reales H.264 `1920x1080` mediante `libSceVideodec2` + Windows Media Foundation MFT y los presenta en la ventana Vulkan 1.3 vía blit lineal VMA (1.797 blits `[VIDEO]` en `--boot-window-smoke` con 0 warnings de `VK_LAYER_KHRONOS_validation`), manteniendo la ventana interactiva abierta hasta pulsar `ESC` o cerrar.

**Hasta dónde arranca y qué lo detiene:** en sonda extendida sostiene 37 flips y 33.958 paquetes PM4 con 10 cuadros decodificados de `v_splash_america.bsf`, pero los framebuffers 4K de `libSceVideoOut` siguen sin píxeles escritos por GPU (`DRAWS=0`, `DISPATCHES=0`) y el conteo de cuadros decodificados se detiene en 10. Siguiente hito (Fase 11): auditar por qué la reproducción se estabiliza en 10 cuadros y por qué no aparecen `DRAW_*`/`DISPATCH_*` en los 33.958 paquetes PM4 (revisando los 13 opcodes exactos, colas secundarias o sincronización de `MovieDecoder`/audio/reloj) para continuar la secuencia completa de intro hacia el primer render GPU real en Vulkan 1.3.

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
- **Git** (CMake usa `FetchContent` para descargar `volk` `vulkan-sdk-1.4.363.0` y VMA 3.1.0).

Versiones verificadas en la máquina de referencia: MSVC 19.52, CMake 4.5.1, Ninja 1.13.2, Rust 1.100.0, Vulkan SDK 1.4.363, Windows SDK 10.0.26100.

---

## Compilación y ejecución rápida

El script unificado activa MSVC (`vcvars64.bat`), configura CMake + Ninja si falta `build/build.ninja`, compila, ejecuta `cargo test --workspace` y, con `--run`, lanza el smoke test.

```bat
:: Debug (por defecto): compila y pasa los tests de Rust
scripts\build.cmd

:: Release
scripts\build.cmd Release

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
| Fase 11 | Siguiente | Diagnosticar por qué `frames_decoded` se estabiliza en 10 y por qué `DRAWS`/`DISPATCHES` siguen en 0 tras 37 flips y 33.958 paquetes PM4, desbloquear la reproducción continua de `v_splash_america.bsf` y capturar/ejecutar los primeros `DRAW_*`/`DISPATCH_*` reales hacia Vulkan 1.3 (`[LIVE]`). |

---

## Licencias

### Licencia del proyecto

`yotei-vk` se publica bajo **Licencia Personal Source-Available (Todos los Derechos Reservados — Uso Personal y de Investigación)**. Consulta [`LICENSE`](LICENSE) para los términos completos.

### Licencias de terceros activas

| Componente | Licencia |
| --- | --- |
| Vulkan SDK / Headers | Apache-2.0 |
| volk (`vulkan-sdk-1.4.363.0`) | MIT |
| VulkanMemoryAllocator (VMA) 3.1.0 | MIT |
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
