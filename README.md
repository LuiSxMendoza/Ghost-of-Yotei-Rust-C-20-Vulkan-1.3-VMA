# yotei-vk

**Versión actual:** `pre-v0.10` · **Repositorio:** [LuiSxMendoza/Ghost-of-Yotei-Rust-C-20-Vulkan-1.3-VMA](https://github.com/LuiSxMendoza/Ghost-of-Yotei-Rust-C-20-Vulkan-1.3-VMA)

Runtime de portabilidad híbrido de investigación técnica para ejecutar binarios y assets de **Ghost of Yotei** (PS5, `PPSA26344`) en PC Windows x64.

> Proyecto independiente de ingeniería inversa y emulación, **sin afiliación** con Sony Interactive Entertainment ni Sucker Punch Productions. No incluye ni distribuye activos, claves ni binarios de juegos comerciales. Todo el trabajo se realiza en modo **solo lectura** sobre la copia del juego del usuario.

---

## Estado Actual y Progreso de Arranque

| Área | Semáforo | Estado real (`pre-v0.10`) |
| --- | --- | --- |
| **¿Bootea el juego?** | Ventana viva multi-flip (`--boot-window` / `--lle-libc --threads`) | Sostiene 5 flips continuos en modo estable (y hasta 11 flips / 10.154 paquetes PM4 en ráfaga extendida) con 34 hilos reales, 0 fallos y 0 fallbacks genéricos; en el flip #11 alcanza `libSceVideodec2` (entrada al vídeo de intro). Todavía no decodifica vídeo ni dibuja geometría del juego. |
| **Ventana y Render** | Puente vivo Vulkan 1.3 (`--boot-window`) | Win32 `1280x720` + Vulkan 1.3 + `volk` + Dynamic Rendering + blit lineal VMA conectado a `libSceVideoOut` (838 frames presentados y 5 flips vivos en `--boot-window-smoke` con 0 warnings de validación). |
| **Shaders RDNA2 -> SPIR-V** | 256/256 reales levantados (94.3% ISA) | Auditoría sobre los 1.482 shaders AGC capturados del juego (100% cabecera `"1234"`): 256/256 levantados a SPIR-V 1.6 con 155.169/164.487 instrucciones RDNA2 decodificadas (94.3%). |
| **Carga de `eboot.bin`, PRX y VFS/APR** | Multimódulo + PS5 APR solo lectura | `eboot.bin` (`id=1`) + `libc.prx` LLE (`id=2`) + VFS/APR solo lectura (28.379.298 B leídos de `/app0/`; `writes_rejected=0`). |
| **CPU / ABI / TLS / Multihilo** | 34 hilos Win32 + puente SysV 12 args | Puente `JMPREL` ampliado a 12 argumentos SysV, pila 4 MiB, `VehGuard` `thread_local`, `GuestEqueue` con contador acumulado `pending_triggers`, `ThreadJoin` real (`joined_hle=1`) y parada cooperativa `--target-flips`. |
| **HLE / LLE y PM4 (subsistemas PS5)** | 836 NIDs / 747 handlers + PM4 Type-3 | Decodificador PM4 Type-3/0/2 completo (24+ opcodes), 25 emisores/parcheadores reales en `libSceAgc` (0 `stub0` activos), `libSceSaveData_native` (14 NIDs) e inspección viva de framebuffers `3840x2160`. |

**Qué hace hoy:** `--boot-window` acopla el ejecutable real de Ghost of Yotei (`--lle-libc --threads`) con la ventana Win32 Vulkan 1.3, presentando en tiempo real 838 frames y 5 flips continuos (`3840x2160`, `readable=si`) con 3.782 paquetes PM4 decodificados, 34 hilos activos, 0 fallos y 0 warnings de `VK_LAYER_KHRONOS_validation`. Además, `yotei-shader-lifter` ya levanta 256/256 shaders reales del juego a SPIR-V 1.6 con 94.3% de cobertura ISA RDNA2.

**Hasta dónde arranca y qué lo detiene:** en ráfaga extendida (`--target-flips 12`) sostiene 11 flips y 10.154 paquetes PM4 hasta entrar en la secuencia de vídeo/intro, invocando `libSceSystemService::3RQ5aQfnstU` y 4 NIDs de `libSceVideodec2` (`CNNRoRYd8XI`, `RnDibcGCPKw`, `eD+X2SmxUt4`, `qqMCwlULR+E`), mientras los primeros 5 flips aún son de inicialización/DMA (`DRAWS=0`). Siguiente hito (Fase 10): resolver e implementar `libSceVideodec2` + `libSceSystemService::3RQ5aQfnstU` para capturar/decodificar los cuadros de vídeo de intro o avanzar hasta los primeros `DRAW_*` / `DISPATCH_*` reales y pintarlos en `--boot-window`.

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
| Fase 10 | Siguiente | Resolver e implementar `libSceVideodec2` (4 NIDs) y `libSceSystemService::3RQ5aQfnstU` alcanzados en el flip #11, capturar/decodificar los cuadros de vídeo de intro o avanzar hasta los primeros `DRAW_*` / `DISPATCH_*` reales y presentar los primeros píxeles no nulos en `--boot-window`. |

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
