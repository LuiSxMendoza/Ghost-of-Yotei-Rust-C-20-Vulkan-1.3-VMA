# ESTADO_PROYECTO — hechos permanentes de `yotei-vk`

> Este archivo registra **hechos consolidados** del proyecto (arquitectura, entorno, crates, estado de fases y corte de versión). Para el contexto vivo de la sesión en curso, ver `SESION_ACTUAL.md`.

---

## Identidad y corte actual

- **Proyecto:** `yotei-vk` — runtime híbrido **Rust + C++20 + Vulkan 1.3 + VMA** (Windows x64) para investigación de compatibilidad.
- **Versión publicada:** `pre-v0.07` (Fase 7 completada localmente; pendiente de aprobación explícita para corte `pre-v0.08` y push según `AGENTS.md` §5).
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
| Puente ABI / TLS / VEH / Sysvec / Multihilo | `cpp/abi-sys/` | `AbiTrampolinePool` (thunks W^X Win64 <-> SysV AMD64 para los `715` slots `JMPREL` de `eboot.bin` y `114` de `libc.prx` + `call_sysv_on_stack`), `TlsContext` (Variante II x86-64 ELF ABI + DTV multimódulo clonable por hilo vía `initialize_from_template` con `dtv[1]=eboot 392 B`, `dtv[2]=libc.prx 1128 B` y `errno` privado en `fs:[0x30]`), `VehGuard` (VEH único por proceso con `thread_local`, emulación `FS:` con signo, `sysvec` sobre `INT3` con `shared_mutex`, `demand_commit` thread-safe, watchdog cooperativo de `--timeout-ms` sobre código invitado puro y `RtlRestoreContext`), `GuestThreadManager` (hilos Win32 reales para `scePthreadCreate`, pilas invitadas con guarda `PAGE_NOACCESS`, apagado cooperativo anti-UAF `shutdown_and_join_all`), `sysvec.{hpp,cpp}` y `phase4_probes` (`--boot-probe`, `--lle-libc`, `--threads`/`--no-threads`, `--timeout-ms`, `--max-hle-calls`, paso de 8 args SysV y telemetría por hilo). |
| Pipeline Cache | `cpp/vk-cache/` | `PipelineCacheManager`: cabecera binaria `YvkcHeader` (`"YVKC"`, 48 B con `lifter_abi_hash`, `vendorID`, `deviceID`, `pipelineCacheUUID`), pool acotado de hasta 4 workers con `vkMergePipelineCaches` y ejecución de 3 etapas (`ColdPrecompile`, `LoadingScreen`, `AsyncBackground`) persistida en `_yotei_vk_cache\runtime\pipelines.vkcache`. |
| Puente FFI C | `rust/ffi/` (`yotei_core`) | `staticlib` Rust + cabecera generada `cpp/include/yotei_core.h` (cbindgen 0.27): `YoteiRuntime` thread-safe (`Mutex<HleDispatcher>` + `Arc<SyncEngine>` sin locks durante esperas), hooks `YoteiThreadHooks` (`spawn`/`join`/`detach`/`current_tid`/`current_errno`/`current_dtv`/`exit_thread`), apagado cooperativo (`yotei_runtime_request_stop`), mapeo/relocalización `eboot.bin` y LLE `libc.prx`, `PT_TLS` multimódulo, telemetría forense circular por hilo (incl. última ruta `/app0/`), sitios `0F 05`, estadísticas `GuestAllocator` y lifting RDNA2 -> SPIR-V 1.6. |
| Loader SELF/ELF64 y Mapeador | `rust/loader/` | Parser de solo lectura (`self_container`, `elf64`, `sce_dynamic`, `image_plan`) + mapeador virtual Windows (`memory_map`: `module_id`, `VirtualAlloc`, copia de `PT_LOAD`, `RELATIVE`/`R_X86_64_64`/`GLOB_DAT`/`R_X86_64_DTPMOD64`/`DTPOFF64`, índice de exports `DT_SYMTAB`, `bind_imports_from_module` para enlace LLE, permisos combinados por página y liberación RAII `VirtualFree`). |
| HLE PS5, Sync Real, VFS/APR Solo Lectura y Heap Invitado | `rust/hle/` | `GuestAllocator` (`VirtualAlloc` con arenas 4 MiB, `map_fixed_region` compatible con subrangos `16 KiB` vía `VirtualQuery`, `ensure_guest_range_writable` anti-AV, globals y RAII), **`SyncEngine`** (`sync.rs`: `GuestMutex` Normal/Recursive/ErrorCheck/Adaptive, `GuestCond`, `GuestRwLock`, `GuestEventFlag`, `GuestSema`, `GuestEqueue`, `sleep_cooperative` y `PendingBlockingOp` fuera de lock), **`ReadOnlyVfs`** (`vfs.rs`: `/app0/...` -> `game_root_dir` estrictamente solo lectura + colas APR/AMPR, rechazo `EROFS` y bloqueo de `..`) y `HleDispatcher` con **727 NIDs registrados (577 handlers implementados) en 26 módulos** (`libSceAgc`, `libSceAgcDriver`, `libSceAmpr`, `libScePsml`, `libSceVideoOut`, `libkernel` incl. 14 NIDs `sceKernelApr*` y sincronización real, `libSceSysmodule`, `libc`/`libSceLibcInternal`, `libSceLibcInternalExt` y 16 subsistemas `libSce*`). |
| Shader Lifter | `rust/shader-lifter/` | Decodificador RDNA2 GFX10.3 de 32 y 64 bits (`rdna2_decode.rs`), IR SSA tipado (`ir.rs`), emisor SPIR-V 1.6 validado con `spirv-val` (`spirv_emit.rs`), ensamblador de muestras Vertex/Fragment/Compute (`rdna2_asm.rs`) y clave determinista + hash ABI (`cache_key.rs`). |

---

## Resumen de fases completadas

| Fase | Estado | Hitos principales |
| --- | --- | --- |
| **Fase 0** | Completada (`pre-v0.01`) | Scaffold C++20 + Vulkan 1.3 + VMA + Rust FFI, `scripts/build.cmd`, sondeo de solo lectura de datos del juego, `PipelineCacheManager` y lifting `s_endpgm` -> SPIR-V 1.6. |
| **Fase 1** | Completada (`pre-v0.02`) | Loader SELF/ELF64 + tabla dinámica SCE/NID completa (`12` entradas SELF, `5 PT_LOAD`, `239` `PT_DYNAMIC`, `50` `DT_NEEDED`, `721` imports NID, `209.790` `RELA`, `715` `JMPREL`, `PT_SCE_PROC_PARAM` SDK 9.04) y `yotei_runtime_inspect_eboot`. |
| **Fase 2** | Completada (`pre-v0.03`) | `volk` (`vulkan-sdk-1.4.363.0`) + `Win32Window` + `VkSwapchain` Vulkan 1.3 Dynamic Rendering/`synchronization2`; mapeo virtual `VirtualAlloc`/`VirtualProtect` de `eboot.bin` (`122.355.712 B`, `5 PT_LOAD`, `209.666` `R_X86_64_RELATIVE`, `121` `R_X86_64_64`, `3` `R_X86_64_GLOB_DAT`, `715` `JMPREL`); catálogo de 721 NIDs (`docs/phase2_nid_catalog.md`) y `HleDispatcher` con 244 NIDs / 70 handlers. |
| **Fase 3** | Completada (`pre-v0.04`) | Traductor RDNA2 (GFX10.3) -> IR SSA -> SPIR-V 1.6 (`rust/shader-lifter`, validado con `spirv-val.exe --target-env vulkan1.3`), FFI extendido (`yotei_lift_shader_stage`, `yotei_lifter_abi_hash`), caché `"YVKC"` de 3 etapas (`ColdPrecompile`, `LoadingScreen`, `AsyncBackground`) en `pipelines.vkcache` (`22.088 B`), primer dibujo real RDNA2 (`VkLiftedPipeline` + `vkCmdDraw(cmd, 3, 1, 0, 0)`) e informe `docs/phase3_shader_report.md`. |
| **Fase 4** | Completada (`pre-v0.05`) | Redirección de cachés y `CARGO_TARGET_DIR` a `H:\PC Ports Rooms\PS5\Ghost of Yotei\_yotei_vk_cache\`; capa `cpp/abi-sys/` (`AbiTrampolinePool`, `TlsContext`, `VehGuard`); enlace vivo de `715` GOT `JMPREL`; permisos `PT_LOAD` combinados por página; diagnóstico LLE de `libc.prx`; primer salto controlado a `e_entry` (`41` llamadas HLE hasta `offset 0x167348c`) e informe `docs/phase4_abi_boot_report.md`. |
| **Fase 5** | Completada (`pre-v0.06`) | Cobertura HLE ampliada a `641` NIDs (`442` handlers, `116/116` imports de `libc.prx`); `GuestAllocator` con arenas 4 MiB, `map_fixed_region` y globals; `R_X86_64_DTPMOD64` + DTV multimódulo + `__tls_get_addr`; enlace LLE real de `sce_module/libc.prx` (`2.949` exports, `134` GOT + `123` datos); despachador `sysvec` PS5/FreeBSD (`36+4` trampas `0F 05`); informe `docs/phase5_lle_boot_report.md`. |
| **Fase 6** | Completada (`pre-v0.07`) | Búfer circular HLE (64 entradas) + histograma/fallbacks + `[RIP-32..RIP)`; resueltas fronteras `0x16cbf19` (`libSceAgc::2JtWUUiYBXs`) y `0x16b4e19` (`libSceAgc::f3dg2CSgRKY`, `577` shaders creados); VFS solo lectura `/app0/` (`5.736.808 B` reales leídos de `playgo.pgm` + `save_icon.png`, `writes_rejected=0`); cobertura ampliada a `698` NIDs / `531` handlers en `25` módulos (`0` fallbacks genéricos); `--lle-libc --max-hle-calls 16384` supera `.init_array`, entra a `main()`, solicita `24` `scePthreadCreate` y se detiene sin crashes en `sceKernelUsleep` (`offset 0x109c3ba`, `209` `FS:`); informe `docs/phase6_init_main_report.md`. |
| **Fase 7** | Completada (local) | Multihilo real Win32 (`GuestThreadManager`) en `scePthreadCreate` con `TlsContext`/DTV/`VehGuard` por hilo (VEH único + `thread_local` + watchdog cooperativo `--timeout-ms` + apagado anti-UAF); `SyncEngine` + `PendingBlockingOp` fuera de lock (`mutex` Normal/Recursive/ErrorCheck/Adaptive, `condvar`, `rwlock`, `eflag`, `sema`, `equeue`, `sleep_cooperative`); respaldo solo lectura de 14 NIDs `sceKernelApr*` + `libSceAmpr` (10 NIDs) y soporte `16 KiB` en `map_fixed_region` (`727` NIDs / `577` handlers en `26` módulos); `--boot-probe --lle-libc --threads` supera `0x109c3ba` con **33 hilos Win32 reales (`fallos=0`)**, **12.014 despachos**, **1.482 shaders AGC** y **26.905.706 B reales leídos** de 14 archivos `/app0/` (`writes_rejected=0`) hasta la nueva frontera `offset=0x16c2884`; informe `docs/phase7_multithread_report.md`. |
| **Fase 8** | Siguiente | Diagnóstico y resolución de la frontera `offset=0x16c2884` y cobertura de subsistemas alcanzados (`libSceAudioOut2`, `libSceNet`, `libSceRtc`, `libSceGameUpdate`, `libSceVideoOut`, `libSceAgc`) hacia la carga profunda de assets y el primer flujo de presentación/comandos AGC. |

---

## Verificación vigente (puertas de calidad)

- `cargo test --workspace`: **43 tests pasando** sin warnings (`16` en `yotei-loader`, `8` en `yotei-shader-lifter`, `12` en `yotei-hle` incl. concurrencia real, APR/AMPR solo lectura y `map_fixed_region` 16 KiB, `7` en `yotei-ffi`).
- `scripts\build.cmd --run` (con `VK_LOADER_LAYERS_DISABLE=~implicit~`): compilación limpia + autotests ABI/TLS/DTV/VEH/SYSVEC/**MT Win32 GuestThreads** + smoke test gráfico con **exit code 0**, **3 frames presentados con dibujo RDNA2**, `_yotei_vk_cache\runtime\pipelines.vkcache` de `22.088` bytes y salida `SMOKE TEST OK` (**0 warnings/errores de `VK_LAYER_KHRONOS_validation`**).
- `build\yotei_vk.exe --boot-probe --lle-libc --threads --max-hle-calls 16384 --timeout-ms 3000`: **`12.014` despachos**, **`163` NIDs únicos**, **`33` hilos Win32 reales (`fallos=0`)**, **`1.482` shaders AGC**, **`14` archivos / `26.905.706 B` leídos** en modo solo lectura (`/app0/sounds/scream/_generated/buss_config.bus`, `writes_rejected=0`), `841` `FS:` emulados, `1.368` `demand_commits`, nueva frontera `offset=0x16c2884`, `BOOT PROBE OK`, exit code `0`.
- `build\yotei_vk.exe --boot-probe --lle-libc --no-threads --max-hle-calls 8192`: línea base preservada (`4.941` despachos, `0` fallbacks, `577` shaders AGC, parada controlada en `0x109c3ba`, `BOOT PROBE OK`, exit code `0`).
- `build\yotei_vk.exe --boot-probe --max-hle-calls 4096` (HLE puro): `4.098` despachos, `0` fallbacks, `BOOT PROBE OK`, exit code `0`.
