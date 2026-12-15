# Changelog

Todos los cambios notables de `yotei-vk` se documentan en este archivo. El proyecto usa **versionado progresivo** (`pre-v0.01`, `pre-v0.02`, `pre-v0.03`, ...) y cada corte se autoriza y publica según la política de `AGENTS.md` §5.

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

- **30/30 tests de Rust en verde** (`cargo test --workspace`) y ejecución limpia en NVIDIA GeForce RTX 3070 Ti tanto en smoke test (`SMOKE TEST OK`, exit code 0) como en `--window` (2.160 frames, 0 warnings/errores de validación).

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

- **23 tests de Rust en verde** (`cargo test --workspace`), compilación limpia y **3 frames presentados** en NVIDIA GeForce RTX 3070 Ti con `VK_LAYER_KHRONOS_validation` **ON** y **0 warnings/errores** (`SMOKE TEST OK`, exit code 0).

## [pre-v0.02] - 2026-12-14

Segundo corte: loader SELF/ELF64 completo + tabla dinámica SCE/NID, corrección de `PT_SCE_PROC_PARAM` y cierre limpio de Fase 1.

### Loader SELF/ELF64 (`rust/loader`)

- Parser de solo lectura en 4 submódulos: `self_container` (cabeceras SELF, magics `0x4F153D1D` y `0x5414F5EE`, 12 entradas), `elf64` (ELF64 en `0x1A0`, 14 Program Headers: 5 `PT_LOAD` con span virtual de 122.307.176 B, `PT_TLS` de 392 B, `PT_SCE_PROC_PARAM` con entry_count=5 y SDK 9.04 `0x09040001`), `sce_dynamic` y `image_plan` (plano virtual desde `PT_LOAD`, con validación de traslapes).
- Corrección quirúrgica de `PT_SCE_PROC_PARAM`: `+0x0C` es `entry_count` (5) y `+0x10` es el `sdk_version` real (`0x09040001` = SDK 9.04); antes se exponía el entry_count como SDK.

### Tabla dinámica SCE y NIDs

- 239 entradas `PT_DYNAMIC`, 50 módulos requeridos (`DT_NEEDED`), 50 import libs, **721 símbolos indefinidos**, **209.790 RELA** y **715 JMPREL**, con atribución por sufijo base64 `#X#Y` (Top: libc 138, libkernel 109, libSceAgc 71, libSceAmpr 60).

### FFI y HLE

- `YoteiImageSummary` + `yotei_runtime_inspect_eboot` en `rust/ffi` (resumen plano de `eboot.bin` a C++), sincronización dinámica de módulos en `rust/hle` (`sync_with_loader_modules` con las librerías reales del loader) y salida del resumen en el smoke test de `cpp/main.cpp`.

### Análisis y planificación

- Análisis de los 4 módulos locales (`.prx`/`.sprx`) en [`docs/phase1_loader_report.md`](docs/phase1_loader_report.md) y plan de Fase 2 en `SIGUIENTE_PASO.md` (Agc primero, luego AgcDriver/Psml; LLE de `libc.prx` pospuesto a Fase 4).

### Gobernanza

- Reinicio de Compactaciones a `0/4` en cada nueva sesión/cierre limpio (§1.4); reseteo total de `SESION_ACTUAL.md` al cerrar fase/release y reporte temporal local `Reporte fin de Fase.MD` ignorado en git (§1.5). Entrada de `.gitignore` para ese reporte.

### Verificación

- **20+ tests de Rust en verde** (`cargo test --workspace`) y smoke test en RTX 3070 Ti con `VK_LAYER_KHRONOS_validation` ON y **0 warnings** (`SMOKE TEST OK`, exit code 0, `sdk_version=0x09040001`).

## [pre-v0.01] - 2026-12-14

Primer corte público del bootstrap híbrido y del reconocimiento de Fase 0.

### Arquitectura y Runtime

- Bootstrap híbrido **C++20 + Rust `staticlib`** (`yotei_core`) con puente FFI C plano y generación de cabecera vía **cbindgen 0.27**; propiedad estricta de memoria (Rust asigna y libera todo lo que cruza la frontera).
- Backend **Vulkan 1.3 + VMA 3.1.0**: instancia con `VK_LAYER_KHRONOS_validation` + `VK_EXT_debug_utils` en Debug, selección de GPU con `dynamicRendering`, `synchronization2`, `bufferDeviceAddress`, `descriptorIndexing` y `timelineSemaphore`.
- Detección y habilitación dinámica de `VK_EXT_descriptor_buffer` y `VK_EXT_memory_budget` (presupuesto real de VRAM con fallback del 85%).
- Colas dedicadas **Graphics / Async Compute / Transfer DMA** con fallback a graphics cuando no existen colas dedicadas.
- `PipelineCacheManager` en disco (`cache/pipelines.vkcache`) con 3 etapas de compilación: `ColdPrecompile`, `LoadingScreen`, `AsyncBackground`.
- Crates del workspace: `yotei-ffi` (staticlib + cbindgen), `yotei-loader` (sondeo de solo lectura), `yotei-hle` (contexto y stubs de los 60 módulos `libSce*`), `yotei-shader-lifter` (stub SPIR-V 1.6 válido).

### Reconocimiento Fase 0 (solo lectura)

- Informe completo en [`docs/phase0_recon.md`](docs/phase0_recon.md), generado sin escribir nada dentro de `H:/PC Ports Rooms/PS5/Ghost of Yotei/`.
- Árbol de datos: 95.391 archivos / 197.767.112.917 bytes (184,18 GB); dominantes `cache_ps5/bitmaps/` (`.sps`), `cache_ps5/loc/` (`.larc`), `cache_ps5/meshes/` (`.xmesh`), `.xpps`, `sounds/` y `movies/` (`.bsf`).
- 4 módulos PRX/SPRX localizados: `fakelib/libSceAgc.sprx`, `fakelib/libSceAgcDriver.sprx`, `fakelib/libScePsml.sprx` y `sce_module/libc.prx`.
- `eboot.bin` (39.327.606 B): contenedor **SELF** (`4F 15 3D 1D`), 12 entradas SELF, **ELF64** embebido en `0x1A0`, `ET_SCE_EXEC` x86-64, 14 program headers (5× `PT_LOAD`, `PT_TLS`, `PT_SCE_PROC_PARAM`, `PT_DYNAMIC` SCE de 239 entradas con NIDs SHA1, sin section headers).
- Superficie de **60 módulos `libSce*` principales** (+ `libkernel`/`libc`); prioridad HLE: Agc/AgcDriver, Psml/Psr, VideoOut, Pad, AudioOut2 y Net.

### Correcciones y bloqueos superados

- `[BLK-001]` `cpp/futex_shim.cpp`: compatibilidad de `WaitOnAddress`/`WakeByAddressSingle`/`WakeByAddressAll` con Windows SDK 10.0.26100 delegando en `RtlWaitOnAddress`/`RtlWakeAddressSingle`/`RtlWakeAddressAll` de `ntdll` (ver `BLOQUEOS_SUPERADOS.md`).
- Corrección del `shift` en `scripts/build.cmd`: `ROOT` se captura con `%~dp0` antes de parsear argumentos, porque en `cmd.exe` `shift` también desplaza `%0` y rompía la ruta con `--run` (documentado como `[BLK-002]` en `BLOQUEOS_SUPERADOS.md`).

### Gobernanza y documentación

- `AGENTS.md`: constitución compartida OpenCode + Antigravity, regla de compactaciones `0/4` a `4/4` con Reconciliación Completa, barandillas y **Política de Versionado y Push Gobernado**.
- `.agent/rules/agents.md`: puntero mínimo para Antigravity hacia `AGENTS.md`.
- `SESION_ACTUAL.md`, `BLOQUEOS_SUPERADOS.md` (append-only), `SIGUIENTE_PASO.md`, `ESTADO_PROYECTO.md`, `README.md` y `CHANGELOG.md` (este archivo).
- `LICENSE`: Licencia Personal Source-Available (Todos los Derechos Reservados — Uso Personal y de Investigación).
- `scripts/build.cmd`: build unificado (MSVC `vcvars64` con fallback `vswhere`, CMake + Ninja condicional, `cargo test --workspace` y `--run` para el smoke test, con propagación del exit code real).

### Verificación

- **10 tests unitarios de Rust en verde** (`cargo test --workspace`: 3 en `yotei-ffi`, 2 en `yotei-loader`, 3 en `yotei-hle`, 2 en `yotei-shader-lifter`).
- Smoke test `yotei_vk.exe` validado en **NVIDIA GeForce RTX 3070 Ti** con `VK_LAYER_KHRONOS_validation` **ON**, `SMOKE TEST OK`, exit code 0 y **0 warnings** de validación.
- Compilación limpia con `scripts\build.cmd --run` (MSVC 19.52, CMake 4.5.1, Ninja 1.13.2, Vulkan SDK 1.4.363).
