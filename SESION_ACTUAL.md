# SESION_ACTUAL — pizarra viva (máx. 100 líneas)

> Pizarra concisa de la sesión/fase actual. **Nunca debe inflarse.** Si un hecho es permanente, vive en `ESTADO_PROYECTO.md`, no aquí.

## Propósito de la sesión actual

Cerrar el bootstrap del proyecto y dejar lista la gobernanza multiagente (OpenCode + Antigravity), el control de sesiones/bloqueos, la documentación para GitHub, la licencia y el build unificado (`scripts/build.cmd`). **No se modifica código del runtime** en esta fase; solo se crea `scripts/build.cmd` y documentación.

## Mapa de fases activas

| Fase | Nombre | Estado |
| --- | --- | --- |
| **Fase 0** | Reconocimiento (solo lectura del árbol del juego) | **Completada** (`docs/phase0_recon.md`) |
| **Fase 1** | Loader SELF/ELF + tabla dinámica SCE | **Activa** (siguiente a implementar) |
| **Fase 2** | HLE inicial + swapchain + volk | Planificada |
| **Fase 3** | Shader lifter RDNA2 -> SPIR-V + pipeline cache en 3 etapas | Planificada |
| **Fase 4** | ABI SysV/Win64 + TLS + VEH | Planificada |

## Qué está activo en este momento

- Bootstrap híbrido funcional en `2e38b15`: C++20 + Vulkan 1.3 + VMA 3.1.0 + Rust `staticlib` + cbindgen.
- Smoke test `yotei_vk.exe` en verde (validación ON, 0 errores/warnings).
- Gobernanza recién creada: `AGENTS.md`, `SESION_ACTUAL.md`, `BLOQUEOS_SUPERADOS.md`, `SIGUIENTE_PASO.md`, `LICENSE`, `README.md`, `scripts/build.cmd`, `.agent/rules/agents.md`.
- **Pendiente inmediato:** arrancar Fase 1 (parser de solo lectura SELF/ELF en `rust/loader`).

## Descubrimientos confirmados (resumen Fase 0)

- Juego: `PPSA26344`, `contentId UP9000-PPSA26344_00-GHOST2SHIP000000`, 95.391 archivos / 184,18 GB. Solo lectura estricta.
- `eboot.bin` = 39.327.606 B, contenedor **SELF** (`4F 15 3D 1D`), `header_size=0x560`, `meta_size=0x510`, 12 entradas SELF, `flags=0x22`.
- **ELF64** embebido en offset `0x1A0`, LE, `ET_SCE_EXEC` (`0xFE10`), x86-64, `e_phnum=14`: 5× `PT_LOAD`, `PT_TLS`, `PT_SCE_PROC_PARAM` (`0x61000001`), `PT_NOTE`×2, `PT_DYNAMIC` formato SCE (239 entradas de 16 B, NIDs SHA1, sin `DT_NULL` normalizado), `PT_0x6fffff00/01`, sin section headers.
- 60 módulos `libSce*` principales (+ `libkernel`/`libc`). Prioridad HLE: Agc/AgcDriver, Psml/Psr, VideoOut, Pad, AudioOut2, Net.
- 4 módulos `.prx`/`.sprx`: `libSceAgc.sprx`, `libSceAgcDriver.sprx`, `libScePsml.sprx`, `sce_module/libc.prx`.
- GPU local: RTX 3070 Ti, Vulkan 1.4, validación ON, `VK_EXT_descriptor_buffer` y `VK_EXT_memory_budget` activas.

## Probado y visto

- `cargo test --workspace`: **10 tests en verde** (3 ffi, 2 loader, 3 hle, 2 shader-lifter).
- `scripts\build.cmd --run`: compila limpio (MSVC 19.52, Ninja, CMake 4.5.1), `SMOKE TEST OK`, exit code 0, 0 warnings de validación.
- `git check-ignore`: `local_config.toml`, `build/`, `target/`, `cache/` y `cpp/include/yotei_core.h` siguen ignorados.

## Descartado (con motivo)

- **No tocar swapchain/HLE/shader lifter todavía:** sin la tabla de imports NIDs resuelta no se sabe qué funciones HLE y qué recursos GPU solicita realmente `eboot.bin`; hacerlo antes sería adivinar y generar retrabajo.
- **No escribir nada en `H:\PC Ports Rooms\PS5\Ghost of Yotei\`:** barandilla de solo lectura estricta (ni caches ni temporales).
- **No usar `cl.exe` del PATH global:** no está; siempre activar MSVC vía `vcvars64.bat` dentro de `scripts\build.cmd`.
- **No hacer `git push`:** prohibido sin instrucción explícita del usuario.

## Pendiente

- Implementar Fase 1 en `rust/loader` (ver `SIGUIENTE_PASO.md`).
- Evaluar carga LLE futura de `sce_module/libc.prx` y planificar integración de `volk` para Fase 2.
- Ejecutar `scripts\build.cmd --run` y commitear la gobernanza en local.

## Regla de mantenimiento

Al **cerrar una fase**: migrar los hechos permanentes a `ESTADO_PROYECTO.md`, actualizar `SIGUIENTE_PASO.md`, registrar bloqueos resueltos en `BLOQUEOS_SUPERADOS.md` y **limpiar este archivo** para la fase siguiente. Máximo 100 líneas siempre.
