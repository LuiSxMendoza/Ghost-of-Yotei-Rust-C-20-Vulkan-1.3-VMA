# ESTADO_PROYECTO — hechos permanentes de `yotei-vk`

> Este archivo registra **hechos consolidados** del proyecto (arquitectura, entorno, crates, estado de fases y corte de versión). Para el contexto vivo de la sesión en curso, ver `SESION_ACTUAL.md`.

---

## Identidad y corte actual

- **Proyecto:** `yotei-vk` — runtime híbrido **Rust + C++20 + Vulkan 1.3 + VMA** (Windows x64) para investigación de compatibilidad.
- **Versión actual:** `pre-v0.03` (Fase 3 completada en local; corte `pre-v0.04` pendiente de aprobación según `AGENTS.md` §5).
- **Rama:** `master` · **Remoto:** `https://github.com/LuiSxMendoza/Ghost-of-Yotei-Rust-C-20-Vulkan-1.3-VMA.git`.
- **Juego de prueba (SOLO LECTURA ESTRICTA):** `H:\PC Ports Rooms\PS5\Ghost of Yotei\Data\` (`eboot.bin` = 39.327.606 B + módulos `.prx`/`.sprx` locales + 8.956 `.xpps`; nunca se modifica).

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
| Pipeline Cache | `cpp/vk-cache/` | `PipelineCacheManager`: cabecera binaria `YvkcHeader` (`"YVKC"`, 48 B con `lifter_abi_hash`, `vendorID`, `deviceID`, `pipelineCacheUUID`), pool acotado de hasta 4 workers con `vkMergePipelineCaches` y ejecución de 3 etapas (`ColdPrecompile`, `LoadingScreen` con progreso atómico y `AsyncBackground` no bloqueante) persistida en `cache/pipelines.vkcache`. |
| Puente FFI C | `rust/ffi/` (`yotei_core`) | `staticlib` Rust + cabecera generada `cpp/include/yotei_core.h` (cbindgen 0.27): `yotei_runtime_create/destroy`, `probe_data`, `inspect_eboot`, `map_and_relocate_eboot`, `step`, `yotei_lifter_abi_hash`, `yotei_lift_shader`, `yotei_lift_shader_stage`, `yotei_sample_rdna2_shader`, `yotei_free_spirv_blob`. |
| Loader SELF/ELF64 y Mapeador | `rust/loader/` | Parser de solo lectura (`self_container`, `elf64`, `sce_dynamic`, `image_plan`) + mapeador virtual Windows (`memory_map`: `VirtualAlloc`, copia de 5 `PT_LOAD` desde entradas SELF `0x800` y cero BSS, relocalización `RELA`/`JMPREL`, permisos `VirtualProtect` y liberación RAII `VirtualFree`). |
| HLE PS5 | `rust/hle/` | Registro de módulos (`HleContext`) + despachador real por `(módulo, nid)` (`HleDispatcher`) con 244 NIDs registrados (70 handlers implementados y stubs seguros) en `libSceAgc` (71), `libSceAgcDriver` (36), `libScePsml` (13), `libSceVideoOut` (15) y `libkernel` (109). |
| Shader Lifter | `rust/shader-lifter/` | Decodificador RDNA2 GFX10.3 de 32 y 64 bits (`rdna2_decode.rs`), IR SSA tipado (`ir.rs`), emisor SPIR-V 1.6 validado con `spirv-val` (`spirv_emit.rs`), ensamblador de muestras Vertex/Fragment/Compute (`rdna2_asm.rs`) y clave determinista + hash ABI (`cache_key.rs`). |

---

## Resumen de fases completadas

| Fase | Estado | Hitos principales |
| --- | --- | --- |
| **Fase 0** | Completada (`pre-v0.01`) | Scaffold C++20 + Vulkan 1.3 + VMA + Rust FFI, `scripts/build.cmd`, sondeo de solo lectura de datos del juego, `PipelineCacheManager` y lifting `s_endpgm` -> SPIR-V 1.6. |
| **Fase 1** | Completada (`pre-v0.02`) | Loader SELF/ELF64 + tabla dinámica SCE/NID completa (`12` entradas SELF, `5 PT_LOAD`, `239` `PT_DYNAMIC`, `50` `DT_NEEDED`, `721` imports NID, `209.790` `RELA`, `715` `JMPREL`, `PT_SCE_PROC_PARAM` SDK 9.04) y `yotei_runtime_inspect_eboot`. |
| **Fase 2** | Completada (`pre-v0.03`) | `volk` (`vulkan-sdk-1.4.363.0`) + `Win32Window` + `VkSwapchain` Vulkan 1.3 Dynamic Rendering/`synchronization2`; mapeo virtual `VirtualAlloc`/`VirtualProtect` de `eboot.bin` (`122.355.712 B`, `5 PT_LOAD`, `209.666` `R_X86_64_RELATIVE`, `121` `R_X86_64_64`, `3` `R_X86_64_GLOB_DAT`, `715` `JMPREL`); catálogo de 721 NIDs (`docs/phase2_nid_catalog.md`) y `HleDispatcher` con 244 NIDs / 70 handlers. |
| **Fase 3** | Completada (pendiente corte `pre-v0.04`) | Traductor RDNA2 (GFX10.3) -> IR SSA -> SPIR-V 1.6 (`rust/shader-lifter`, validado con `spirv-val.exe --target-env vulkan1.3`), FFI extendido (`yotei_lift_shader_stage`, `yotei_lifter_abi_hash`), caché `"YVKC"` de 3 etapas (`ColdPrecompile`, `LoadingScreen`, `AsyncBackground`) en `cache/pipelines.vkcache` (`22.088 B`), primer dibujo real RDNA2 (`VkLiftedPipeline` + `vkCmdDraw(cmd, 3, 1, 0, 0)`) e informe `docs/phase3_shader_report.md`. |

---

## Verificación vigente (puertas de calidad)

- `cargo test --workspace`: **30 tests pasando** (`14` en `yotei-loader`, `8` en `yotei-shader-lifter`, `4` en `yotei-hle`, `4` en `yotei-ffi`).
- `scripts\build.cmd --run`: compilación limpia + smoke test con **exit code 0**, **3 frames presentados con dibujo RDNA2**, `cache/pipelines.vkcache` de `22.088` bytes y salida `SMOKE TEST OK` (**0 warnings/errores de `VK_LAYER_KHRONOS_validation`** al aislar la capa externa `VK_LAYER_RTSS`; ver `BLK-006`).
