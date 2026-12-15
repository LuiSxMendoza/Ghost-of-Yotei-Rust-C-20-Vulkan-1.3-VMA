# ESTADO_PROYECTO — hechos permanentes de `yotei-vk`

> Este archivo registra **hechos consolidados** del proyecto (arquitectura, entorno, crates, estado de fases y corte de versión). Para el contexto vivo de la sesión en curso, ver `SESION_ACTUAL.md`.

---

## Identidad y corte actual

- **Proyecto:** `yotei-vk` — runtime híbrido **Rust + C++20 + Vulkan 1.3 + VMA** (Windows x64) para investigación de compatibilidad.
- **Versión actual:** `pre-v0.04` (Fase 4 completada en local; pendiente de aprobación para corte `pre-v0.05`).
- **Rama:** `master` · **Remoto:** `https://github.com/LuiSxMendoza/Ghost-of-Yotei-Rust-C-20-Vulkan-1.3-VMA.git`.
- **Juego de prueba (SOLO LECTURA ESTRICTA):** `H:\PC Ports Rooms\PS5\Ghost of Yotei\Data\` (`eboot.bin` = 39.327.606 B + módulos `.prx`/`.sprx` locales + 8.956 `.xpps`; nunca se modifica).
- **Cachés y artefactos de compilación aislados:** `H:\PC Ports Rooms\PS5\Ghost of Yotei\_yotei_vk_cache\` (`runtime\pipelines.vkcache`, `build_tmp\`, `cargo_target\`).

---

## Entorno validado

- **SO:** Windows 11 x64 (10.0.26100) · **GPU:** NVIDIA GeForce RTX 3070 Ti (8231 MiB VRAM, Vulkan 1.4).
- **Toolchains:** Visual Studio 2026 (`MSVC 19.52` + Windows SDK `10.0.26100`), CMake `4.3.1`, Ninja `1.13.2`, Rust `1.93.0` (`x86_64-pc-windows-msvc`), cbindgen `0.27`, Vulkan SDK `1.4.363` (`VK_LAYER_KHRONOS_validation` + `spirv-val.exe`).
- **Dependencias C++ vía CMake `FetchContent`:**
  - `volk` (`https://github.com/zeux/volk.git`, tag `vulkan-sdk-1.4.363.0`, MIT): despacho dinámico Vulkan sin enlazar `vulkan-1.lib` (`VK_NO_PROTOTYPES`).
  - `VulkanMemoryAllocator` (`GPUOpen-LibrariesAndSDKs/VulkanMemoryAllocator`, `v3.3.0`, MIT) configurado con `VMA_STATIC_VULKAN_FUNCTIONS=0` y `VMA_DYNAMIC_VULKAN_FUNCTIONS=1`.

---

## Arquitectura en capas

| Capa | Ubicación | Responsabilidad actual |
| --- | --- | --- |
| Frontend GPU / WSI / Ventana | `cpp/gpu-vk/` | `VkContext` (`volk`, Vulkan 1.3 Dynamic Rendering, `synchronization2`, BDA, descriptor indexing, timeline semaphores, `VK_EXT_descriptor_buffer`, `VK_EXT_memory_budget`, VMA), `Win32Window` (`1280x720`), `VkSwapchain` (`VK_FORMAT_B8G8R8A8_SRGB`, `MAILBOX`, 2 frames in flight) y `VkLiftedPipeline` (pipelines gráfico/compute Vulkan 1.3 levantados desde RDNA2 con `PushConstants` 16B y `vkCmdDraw(cmd, 3, 1, 0, 0)`). |
| Puente ABI / TLS / VEH | `cpp/abi-sys/` | `AbiTrampolinePool` (thunks W^X Win64 <-> SysV AMD64 preservando `RDI`/`RSI`/`XMM6..15`, `715` thunks por slot `JMPREL` y `call_sysv_on_stack` para invocar `e_entry` en pila dedicada), `TlsContext` (Variante II x86-64 ELF ABI con canario `fs:[0x28]=0x594F5445495F474F` y `resolve_fs_offset` con signo validando `[tls_start .. tcb+512)`), `VehGuard` (emulación `FS:` con signo, forense de fallos, detección `syscall 0F 05` vía trampa `INT3`, parada controlada por límite HLE y recuperación determinista con `RtlRestoreContext`) y `phase4_probes` (`--boot-probe` con salto real controlado a `e_entry`). |
| Pipeline Cache | `cpp/vk-cache/` | `PipelineCacheManager`: cabecera binaria `YvkcHeader` (`"YVKC"`, 48 B con `lifter_abi_hash`, `vendorID`, `deviceID`, `pipelineCacheUUID`), pool acotado de hasta 4 workers con `vkMergePipelineCaches` y ejecución de 3 etapas (`ColdPrecompile`, `LoadingScreen` con progreso atómico y `AsyncBackground` no bloqueante) persistida en `_yotei_vk_cache\runtime\pipelines.vkcache`. |
| Puente FFI C | `rust/ffi/` (`yotei_core`) | `staticlib` Rust + cabecera generada `cpp/include/yotei_core.h` (cbindgen 0.27): ciclo de vida runtime, sondeo, inspección, mapeo virtual, enlace vivo de slots `JMPREL`, lectura `PT_TLS`/`e_entry`, diagnóstico LLE de módulos PRX, despacho HLE por slot y lifting RDNA2 -> SPIR-V 1.6. |
| Loader SELF/ELF64 y Mapeador | `rust/loader/` | Parser de solo lectura (`self_container`, `elf64`, `sce_dynamic`, `image_plan`) + mapeador virtual Windows (`memory_map`: `VirtualAlloc`, copia de 5 `PT_LOAD`, parcheo `RELA`/`JMPREL` por slot, plantilla `PT_TLS`, permisos `VirtualProtect` combinados por página, `LoadSegmentInfo`, diagnóstico LLE y liberación RAII `VirtualFree`). |
| HLE PS5 | `rust/hle/` | Registro de módulos (`HleContext`) + despachador real por `(módulo, nid)` y por slot (`HleDispatcher`, con límite `max_hle_calls` y traza acotada) con **246 NIDs registrados (72 handlers implementados)** en `libSceAgc` (71), `libSceAgcDriver` (36), `libScePsml` (13), `libSceVideoOut` (15), `libkernel` (109) y `libSceSysmodule` (2). |
| Shader Lifter | `rust/shader-lifter/` | Decodificador RDNA2 GFX10.3 de 32 y 64 bits (`rdna2_decode.rs`), IR SSA tipado (`ir.rs`), emisor SPIR-V 1.6 validado con `spirv-val` (`spirv_emit.rs`), ensamblador de muestras Vertex/Fragment/Compute (`rdna2_asm.rs`) y clave determinista + hash ABI (`cache_key.rs`). |

---

## Resumen de fases completadas

| Fase | Estado | Hitos principales |
| --- | --- | --- |
| **Fase 0** | Completada (`pre-v0.01`) | Scaffold C++20 + Vulkan 1.3 + VMA + Rust FFI, `scripts/build.cmd`, sondeo de solo lectura de datos del juego, `PipelineCacheManager` y lifting `s_endpgm` -> SPIR-V 1.6. |
| **Fase 1** | Completada (`pre-v0.02`) | Loader SELF/ELF64 + tabla dinámica SCE/NID completa (`12` entradas SELF, `5 PT_LOAD`, `239` `PT_DYNAMIC`, `50` `DT_NEEDED`, `721` imports NID, `209.790` `RELA`, `715` `JMPREL`, `PT_SCE_PROC_PARAM` SDK 9.04) y `yotei_runtime_inspect_eboot`. |
| **Fase 2** | Completada (`pre-v0.03`) | `volk` (`vulkan-sdk-1.4.363.0`) + `Win32Window` + `VkSwapchain` Vulkan 1.3 Dynamic Rendering/`synchronization2`; mapeo virtual `VirtualAlloc`/`VirtualProtect` de `eboot.bin` (`122.355.712 B`, `5 PT_LOAD`, `209.666` `R_X86_64_RELATIVE`, `121` `R_X86_64_64`, `3` `R_X86_64_GLOB_DAT`, `715` `JMPREL`); catálogo de 721 NIDs (`docs/phase2_nid_catalog.md`) y `HleDispatcher` con 244 NIDs / 70 handlers. |
| **Fase 3** | Completada (`pre-v0.04`) | Traductor RDNA2 (GFX10.3) -> IR SSA -> SPIR-V 1.6 (`rust/shader-lifter`, validado con `spirv-val.exe --target-env vulkan1.3`), FFI extendido (`yotei_lift_shader_stage`, `yotei_lifter_abi_hash`), caché `"YVKC"` de 3 etapas (`ColdPrecompile`, `LoadingScreen`, `AsyncBackground`) en `pipelines.vkcache` (`22.088 B`), primer dibujo real RDNA2 (`VkLiftedPipeline` + `vkCmdDraw(cmd, 3, 1, 0, 0)`) e informe `docs/phase3_shader_report.md`. |
| **Fase 4** | Completada (local, `master`) | Redirección de cachés y `CARGO_TARGET_DIR` a `H:\PC Ports Rooms\PS5\Ghost of Yotei\_yotei_vk_cache\`; capa `cpp/abi-sys/` con `AbiTrampolinePool` (W^X Win64 <-> SysV AMD64 + `call_sysv_on_stack`), `TlsContext` (`PT_TLS` 392 B + canario `fs:[0x28]` + offsets `FS:` con signo) y `VehGuard` (emulación `FS:`, forense, `syscall 0F 05` por trampa `INT3`, recuperación `RtlRestoreContext`); enlace vivo de las `715` GOT `JMPREL` a thunks W^X + `libSceSysmodule`; permisos `PT_LOAD` combinados por página; diagnóstico LLE de `sce_module/libc.prx`; `--boot-probe` con salto real controlado a `e_entry` (`base + 0x70`), `41` llamadas HLE y parada forense en `offset 0x167348c`; informe `docs/phase4_abi_boot_report.md`. |

---

## Verificación vigente (puertas de calidad)

- `cargo test --workspace`: **32 tests pasando** (`15` en `yotei-loader`, `8` en `yotei-shader-lifter`, `4` en `yotei-hle`, `5` en `yotei-ffi`).
- `scripts\build.cmd --run`: compilación limpia + autotests ABI/TLS/VEH + smoke test gráfico con **exit code 0**, **3 frames presentados con dibujo RDNA2**, `_yotei_vk_cache\runtime\pipelines.vkcache` de `22.088` bytes y salida `SMOKE TEST OK` (**0 warnings/errores de `VK_LAYER_KHRONOS_validation`**).
- `build\yotei_vk.exe --boot-probe`: `715/715` GOT `JMPREL` parcheadas en vivo, `PT_TLS` (`392 B`), despacho HLE vivo bajo `VehGuard`, salto real controlado a `e_entry` con `41` llamadas HLE en traza y parada forense recuperada en `offset 0x167348c` (`EXCEPTION_ACCESS_VIOLATION`, `RAX=0x0`), diagnóstico LLE de `libc.prx` y salida `BOOT PROBE OK` (exit code 0).
