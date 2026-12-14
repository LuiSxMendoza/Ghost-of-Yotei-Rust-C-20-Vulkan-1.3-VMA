# Changelog

Todos los cambios notables de `yotei-vk` se documentan en este archivo. El proyecto usa **versionado progresivo** (`pre-v0.01`, `pre-v0.02`, `pre-v0.03`, ...) y cada corte se autoriza y publica según la política de `AGENTS.md` §5.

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
