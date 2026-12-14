# yotei-vk — Estado del proyecto

> **Proyecto:** `yotei-vk` — runtime híbrido Rust + C++20 + Vulkan 1.3 + VMA
> **Versión actual:** `pre-v0.02` ([`CHANGELOG.md`](CHANGELOG.md))
> **Última actualización:** 2026-12-14
> **Fase actual:** Fase 1 completada (loader SELF/ELF64 + dinámica SCE); Fase 2 activa
> **Rama:** `master` · **Remoto:** `https://github.com/LuiSxMendoza/Ghost-of-Yotei-Rust-C-20-Vulkan-1.3-VMA.git`
> **Juego (solo lectura, nunca se escribe sobre él):** `H:/PC Ports Rooms/PS5/Ghost of Yotei/Data` (title_id `PPSA26344`, contentId `UP9000-PPSA26344_00-GHOST2SHIP000000`)

---

## 1. Qué es este repositorio

Runtime de portabilidad híbrido para ejecutar binarios y assets de Ghost of Yotei (PS5, `PPSA26344`) en PC Windows:

| Capa | Lenguaje / tecnología | Ruta |
| --- | --- | --- |
| Frontend / GPU / ventana | C++20, Vulkan 1.3, VMA 3.1.0, CMake/Ninja | `cpp/` |
| Core FFI (puente C) | Rust `staticlib` `yotei_core` + cbindgen 0.27 | `rust/ffi/` |
| Loader de imágenes | Rust (sondeo de solo lectura ELF/SELF) | `rust/loader/` |
| HLE `libSce*` | Rust (contexto de registro/despacho) | `rust/hle/` |
| Shader lifter RDNA2 → SPIR-V | Rust (stub SPIR-V 1.6 válido) | `rust/shader-lifter/` |
| Pipeline cache en disco | C++20 (`VkPipelineCache`) | `cpp/vk-cache/` |

La frontera FFI es `extern "C"` plano con **propiedad estricta de memoria**: Rust asigna y destruye todo lo que cruza (`YoteiSpirvBlob` se libera solo con `yotei_free_spirv_blob`, `YoteiRuntime` solo con `yotei_runtime_destroy`).

---

## 2. Entorno y versiones (máquina local, 2026-12-14)

| Herramienta | Versión | Notas |
| --- | --- | --- |
| Rust / cargo | 1.100.0 (2026-11-05 / 2026-11-09) | target `x86_64-pc-windows-msvc`, toolchain `stable-x86_64-pc-windows-msvc` |
| CMake | 4.5.1 | `H:\Archivos de Programa\CMake\bin\cmake.exe` (en PATH de usuario, no de esta sesión) |
| Ninja | 1.13.2 | `H:\Archivos de Programa\Ninja\ninja.exe` |
| MSVC (`cl`) | 19.52.37029 (14.52.37025) x64 | `H:\Archivos de Programa\Visual Studio\Productos\VC\Auxiliary\Build\vcvars64.bat` |
| Vulkan SDK | 1.4.363 (`VULKAN_SDK=H:\Archivos de Programa\Vulkan SDK`) | headers + `vulkan-1.lib` + capa de validación + `glslc` |
| VMA | 3.1.0 | vía `FetchContent` de GPUOpen-LibrariesAndSDKs/VulkanMemoryAllocator |
| Git | 2.47.1.windows.1 | usuario local ya configurado |
| Python | 3.12 | `H:\Archivos de Programa\Python312\python.exe` (inspección Fase 0) |
| Windows SDK | 10.0.26100.0 | libs UM x64 |

> Nota: `cl.exe` no está en el PATH global. Para configurar/compilar hay que activar MSVC con `vcvars64.bat` dentro de la misma sesión `cmd`, p. ej.:
> `cmd /c "call \"H:\Archivos de Programa\Visual Studio\Productos\VC\Auxiliary\Build\vcvars64.bat\" && cmake -S . -B build -G Ninja -DCMAKE_BUILD_TYPE=Debug && cmake --build build"`

---

## 3. Backend Vulkan 1.3 + VMA (`cpp/gpu-vk/`)

- **Instancia 1.3** con `VK_LAYER_KHRONOS_validation` + `VK_EXT_debug_utils` **solo si** `enable_validation == true` y la capa existe. En Debug va activa; si falla la creación, reintenta sin validación.
- **Selección de GPU:** exige Vulkan 1.3 y las features `dynamicRendering`, `synchronization2` (en `VkPhysicalDeviceVulkan13Features`) + `bufferDeviceAddress`, `descriptorIndexing`, `timelineSemaphore` (en `VkPhysicalDeviceVulkan12Features`, promovidas a 1.3). Prioriza GPU discreta.
- **Extensiones dinámicas:** habilita `VK_EXT_descriptor_buffer` y `VK_EXT_memory_budget` solo si la GPU las soporta.
- **Colas dedicadas:** Graphics / Async Compute (compute sin graphics, fallback a graphics) / Transfer DMA (fallback a graphics).
- **Presupuesto VRAM real:** `VK_EXT_memory_budget` o fallback del 85% de la VRAM local.
- **VMA:** `VMA_ALLOCATOR_CREATE_BUFFER_DEVICE_ADDRESS_BIT` y (si soportado) `VMA_ALLOCATOR_CREATE_EXT_MEMORY_BUDGET_BIT`. Implementación aislada en `cpp/gpu-vk/vma_impl.cpp`.
- **Apagado ordenado:** `shutdown()` destruye VMA → `VkDevice` → debug messenger → `VkInstance`.
- **Pipeline cache** (`cpp/vk-cache/pipeline_cache.{hpp,cpp}`): carga/guarda `cache/pipelines.vkcache` (crea `cache/`), enum `CompileStage { ColdPrecompile, LoadingScreen, AsyncBackground }`.
- **Futex shim** (`cpp/futex_shim.cpp`): define `WaitOnAddress`/`WakeByAddressSingle`/`WakeByAddressAll` delegando en `Rtl*` de `ntdll`, porque el Windows SDK 10.0.26100 no los expone en `kernel32.lib`/`ntdll.lib` y Rust std los referencia vía `__imp_*`.

### Capacidades detectadas en esta máquina (RTX 3070 Ti)

Salida del smoke test del 2026-12-14 (ver §5):

| Capacidad | Valor |
| --- | --- |
| GPU | NVIDIA GeForce RTX 3070 Ti (discrete), driver 621.47 |
| Vulkan API | 1.4 |
| VRAM total / presupuesto / uso | 8231 / 7458 / 7 MiB (`VK_EXT_memory_budget`) |
| `VK_EXT_descriptor_buffer` | soportada y habilitada |
| `VK_EXT_memory_budget` | soportada y habilitada |
| Vulkan 1.3 core | `dynamicRendering`, `synchronization2`, `bufferDeviceAddress`, `descriptorIndexing`, `timelineSemaphore` = sí |
| Colas | graphics=0, async_compute=2 (dedicated), transfer=1 (dedicated DMA) |
| Validación | ON (`VK_LAYER_KHRONOS_validation`), 0 errores/warnings |

---

## 4. Crates Rust

| Crate | Qué contiene |
| --- | --- |
| `yotei-ffi` | `staticlib` `yotei_core`, cbindgen 0.27 (`build.rs` → `cpp/include/yotei_core.h`, guard `YOTEI_CORE_H`). API `extern "C"`: `yotei_runtime_create/destroy/probe_data/step/inspect_eboot`, `yotei_lift_shader`, `yotei_free_spirv_blob`. Tipos `YoteiStatus`, `YoteiConfig`, `YoteiSpirvBlob`, `YoteiProbeResult`, `YoteiImageSummary`, handle opaco `YoteiRuntime`. |
| `yotei-loader` | Sondeo de solo lectura (`probe_game_root`) + parser completo Fase 1 en 4 submódulos: `self_container` (cabecera SELF + 12 entradas), `elf64` (ELF64, PH, `PT_SCE_PROC_PARAM`), `sce_dynamic` (`PT_DYNAMIC` SCE, NIDs, RELA/JMPREL) e `image_plan` (plano virtual desde `PT_LOAD`). API: `analyze_image_path/bytes`, `ImageSummaryFlat`. |
| `yotei-hle` | `HleContext` con precarga de los 60 `libSce*` observados en `eboot.bin` (Agc, AgcDriver, Psml, VideoOut, Pad, AudioOut2, Net, …), registro de stubs y despacho contador. Fase 1: `sync_with_loader_modules` sincroniza el registro con las librerías reales importadas detectadas por el loader. |
| `yotei-shader-lifter` | `lift_rdna2_to_spirv` (valida no vacío; stub SPIR-V 1.6 válido, magic `0x07230203`, versión `0x00010600`). |

- Workspace con `debug = true` en `[profile.dev]` y `[profile.release]` (PDB unificado C++/Rust).
- **20 tests unitarios en verde** (`cargo test --workspace`): 3 en `yotei-ffi`, 12 en `yotei-loader` (incluido test de integración condicional contra la carpeta real, omitido limpio si no existe), 3 en `yotei-hle`, 2 en `yotei-shader-lifter`.
- `cpp/abi-sys/abi_stub.hpp` y `cpp/overlay/overlay_stub.hpp` son placeholders documentados (trampolines SysV↔Win64, TLS PS5, VEH; HUD de telemetría y compilación en 3 etapas) — sin implementar todavía.

---

## 5. Smoke test (`build/yotei_vk.exe`)

Ruta del juego por `argv[1]` → si no, `game_data_dir` de `local_config.toml` → si no, `"."`. Inicializa `VkContext` (validación en Debug) + `PipelineCacheManager`, imprime GPU/VRAM/extensiones, crea el runtime Rust, sondea la carpeta de datos, ejecuta el smoke test `yotei_lift_shader` con `{0x00,0x00,0x81,0xBF}` (`s_endpgm`), valida `Ok` + `magic=0x07230203`, libera el blob, hace `yotei_runtime_step`, guarda `cache/pipelines.vkcache` (36 bytes) y cierra con código 0 y **cero errores/warnings de validación**.

Salida exacta obtenida el 2026-12-14 ejecutando `build\yotei_vk.exe "H:\PC Ports Rooms\PS5\Ghost of Yotei\Data"`:

```
=== yotei_vk bootstrap smoke test ===
Game root: H:\PC Ports Rooms\PS5\Ghost of Yotei\Data
GPU: NVIDIA GeForce RTX 3070 Ti (discrete)
Vulkan API: 1.4
Validation: ON (VK_LAYER_KHRONOS_validation)
VRAM total: 8231 MiB
VRAM budget: 7458 MiB (VK_EXT_memory_budget)
VRAM usage: 7 MiB
VK_EXT_descriptor_buffer: supported+enabled
VK_EXT_memory_budget: supported+enabled
Vulkan 1.3 core: dynamicRendering=yes synchronization2=yes bufferDeviceAddress=yes descriptorIndexing=yes timelineSemaphore=yes
Queue families: graphics=0 async_compute=2 (dedicated) transfer=1 (dedicated DMA)
VMA: initialized (BUFFER_DEVICE_ADDRESS + EXT_MEMORY_BUDGET)
Pipeline cache: cache/pipelines.vkcache (new)
Compile stages: ColdPrecompile, LoadingScreen, AsyncBackground
Probe status: 0 (0=Ok, 1=InvalidArg, 2=NotFound)
Data root exists: yes
eboot.bin found: yes (39327606 bytes)
PRX/SPRX modules found: 4
--- Fase 1: eboot.bin image summary (FFI) ---
  is_self: yes self_entries: 12
  PT_LOAD segments: 5 virtual_span: 122307176 bytes
  e_entry: 0x70 PT_TLS memsz: 392 bytes
  PT_DYNAMIC entries: 239 needed_modules: 50 import_libs: 50
  undefined_symbols (imports): 721 RELA: 209790 JMPREL: 715
  PT_SCE_PROC_PARAM: entry_count=5 sdk_version=0x9040001
SPIR-V lift: status=Ok words=5 magic=0x7230203 version=0x10600
Runtime step: Ok
Pipeline cache saved: yes (36 bytes)
Shutdown: clean (VMA -> VkDevice -> debug messenger -> VkInstance)
SMOKE TEST OK
```

---

## 6. Resumen Fase 0 (solo lectura)

Informe completo: [`docs/phase0_recon.md`](docs/phase0_recon.md) — generado sin escribir nada dentro de `H:/PC Ports Rooms/PS5/Ghost of Yotei/`.

- **Totales:** 95.391 archivos, 197.767.112.917 bytes (**184,18 GB**).
- **Raíz:** `eboot.bin` (39.327.606 B), `cache_ps5/`, `fakelib/`, `movies/`, `playgo-languages/`, `sce_module/`, `sce_sys/`, `sounds/`, `ui/` (+ marcador 0 B).
- **Dominantes:** `cache_ps5/bitmaps/` 40.779 `.sps` (122,84 GB); `cache_ps5/loc/` 4.776 `.larc` (17,90 GB); `cache_ps5/meshes/` 13.346 `.xmesh` (6,12 GB); `.xpps` 8.956 (22,67 GB); `sounds/` 27.189 (`.xvag` 24.229 + `.at9` 2.916); `movies/` 286 `.bsf` (6,47 GB). Archivo mayor: `movies/cutscene/v_credits.bsf` (1.830.512.428 B).
- **Módulos `.prx`/`.sprx` (4):** `fakelib/libSceAgc.sprx` (326.617), `fakelib/libSceAgcDriver.sprx` (122.383), `fakelib/libScePsml.sprx` (1.524.286), `sce_module/libc.prx` (1.882.570).
- **`eboot.bin` (39.327.606 B):** contenedor **SELF** (magic `4F 15 3D 1D`); cabecera SELF con `header_size=0x560`, `meta_size=0x510`, `file_size=0x25802e0`, 12 entradas, `flags=0x22`. ELF64 embebido en offset `0x1A0` (`7F 45 4C 46`), LE, OSABI 9 (FreeBSD), `e_type=0xFE10` (ET_SCE_EXEC), `e_machine=0x3E` (x86-64), `e_entry=0x70`, `e_phnum=14`. Segmentos: 5× `PT_LOAD`, `PT_GNU_RELRO/EH_FRAME`, `PT_TLS`, 1× `PT_SCE_PROC_PARAM` (`0x61000001`), `PT_NOTE`×2, `PT_DYNAMIC` en **formato SCE** (239 entradas de 16 B, sin `DT_NULL` normalizado; NIDs SHA1 de 20 B), `PT_0x6fffff00/01`. Sin section headers (`e_shnum=0`).
- **`libSce*`:** 232 ocurrencias de patrón, 119 nombres únicos, **60 módulos principales** (sin `_stub_weak`/`_lto`/`_debug`/`_native`) + `libkernel`/`libc`. Superficie prioritaria: `libSceAgc`/`libSceAgcDriver` (RDNA2), `libScePsml`/`libScePsr`, `libSceVideoOut`, `libScePad`, `libSceAudioOut2`, `libSceNet`.
- **`sce_sys/param.json`:** titleId `PPSA26344`, contentId `UP9000-PPSA26344_00-GHOST2SHIP000000`, masterVersion `01.00`, sdkVersion `"0x0000000000000000"`, attribute `536870912`. Otros `sce_sys/`: `imagedigs.dat` (57,7 MB), `pic0/1/2.dds`, `snd0.at9`, `trophy2/`, `uds/`, `playgo-*.dat`.

---

## 7. Resumen Fase 1 (loader SELF/ELF64 + dinámica SCE)

Informe completo: [`docs/phase1_loader_report.md`](docs/phase1_loader_report.md).

- **Contenedor SELF:** 12 entradas alternas (pares de metadatos en cero, impares de datos con bit `0x800`); `filesz == memsz` en las 12 (sin compresión aparente). Los `p_offset` del ELF son lógicos: el contenido real se localiza cruzando cada `PT_LOAD` con su entrada SELF de datos por `filesz` coincidente.
- **ELF64:** en `0x1A0`, `e_type=0xFE10`, `e_entry=0x70`, 14 PH; span virtual `0x74A4268` (122.307.176 B; 4 KiB → `0x74A5000`, 16 KiB → `0x74A8000`). `PT_TLS` memsz `0x188`; `PT_SCE_PROC_PARAM` con entry_count `5` (`+0x0C`) y SDK real **9.04** (`0x09040001` en `+0x10`; en `param.json` venía 0).
- **Dinámica SCE:** 239 entradas; 50 NEEDED, 50 import libs, 56 export libs; **721 imports**, RELA **209.790**, JMPREL **715**. NIDs `<11 base64>#<X>#<Y>`: `X` es el índice base64 en export libs. Top imports: libc 138, libkernel 109, Agc 71, Ampr 60.
- **4 módulos locales:** patrón SELF idéntico; `libc.prx` con 3.067 símbolos (2.950 definidos / 117 indefinidos), candidato LLE viable con reserva (objetivo Fase 4, no Fase 2).
- **FFI:** `YoteiImageSummary` + `yotei_runtime_inspect_eboot` entregan el resumen plano a C++; `main.cpp` lo imprime conservando intacta la salida previa. HLE sincronizado con librerías reales vía `sync_with_loader_modules`.

---

## 8. Cómo compilar y ejecutar

```powershell
# 1) Activar MSVC x64 (cl no está en el PATH global)
cmd /c "call ""H:\Archivos de Programa\Visual Studio\Productos\VC\Auxiliary\Build\vcvars64.bat"" && cmake -S . -B build -G Ninja -DCMAKE_MAKE_PROGRAM=""H:\Archivos de Programa\Ninja\ninja.exe"" -DCMAKE_BUILD_TYPE=Debug"
# 2) Compilar (Cargo genera target/<perfil>/yotei_core.lib + cpp/include/yotei_core.h vía cbindgen)
cmd /c "call ""H:\Archivos de Programa\Visual Studio\Productos\VC\Auxiliary\Build\vcvars64.bat"" && cmake --build build --config Debug"
# 3) Ejecutar el smoke test (solo lectura sobre el juego)
.\build\yotei_vk.exe "H:\PC Ports Rooms\PS5\Ghost of Yotei\Data"
#    (sin argumento lee game_data_dir de local_config.toml)
```

---

## 9. Siguiente fase y gobernanza

El plan detallado de la siguiente fase y la documentación operativa viven en archivos dedicados para evitar duplicidad:

- **Siguiente paso (Fase 2):** [`SIGUIENTE_PASO.md`](SIGUIENTE_PASO.md)
- **Memoria viva de la sesión actual:** [`SESION_ACTUAL.md`](SESION_ACTUAL.md)
- **Historial de bloqueos resueltos (append-only):** [`BLOQUEOS_SUPERADOS.md`](BLOQUEOS_SUPERADOS.md)
- **Constitución operativa compartida (OpenCode + Antigravity):** [`AGENTS.md`](AGENTS.md)
- **Historial de versiones:** [`CHANGELOG.md`](CHANGELOG.md)
- **Repositorio remoto:** `https://github.com/LuiSxMendoza/Ghost-of-Yotei-Rust-C-20-Vulkan-1.3-VMA.git`
