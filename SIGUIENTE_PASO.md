# SIGUIENTE_PASO — Fase 1: Loader SELF/ELF + tabla dinámica SCE

> **Fase:** Fase 1 (activa) · **Punto de partida:** commit `2e38b15` + gobernanza de bootstrap · **Rama:** `master` (sin push).

## 1. Resumen ejecutivo del estado actual

Tras el bootstrap y la Fase 0 el proyecto ya tiene:

- **Runtime híbrido operativo:** C++20 + Vulkan 1.3 + VMA 3.1.0 (`cpp/`), core Rust `staticlib` `yotei_core` con FFI C y cbindgen 0.27 (`rust/ffi/`), HLE stub (`rust/hle/`), shader lifter stub SPIR-V 1.6 (`rust/shader-lifter/`), loader de sondeo (`rust/loader/`) y pipeline cache en disco (`cpp/vk-cache/`).
- **Smoke test en verde:** `scripts\build.cmd --run` compila limpio, pasa **10 tests** de Rust y `yotei_vk.exe` termina con `SMOKE TEST OK`, código 0 y 0 warnings de `VK_LAYER_KHRONOS_validation`.
- **Reconocimiento de Fase 0 completo** (`docs/phase0_recon.md`): `eboot.bin` (39.327.606 B) es un SELF `4F 15 3D 1D` con ELF64 embebido en `0x1A0`, 14 program headers, `PT_DYNAMIC` SCE de 239 entradas y 60 módulos `libSce*` principales.
- **Gobernanza lista:** `AGENTS.md`, `SESION_ACTUAL.md`, `BLOQUEOS_SUPERADOS.md`, `LICENSE`, `README.md` y este `SIGUIENTE_PASO.md`.

## 2. Siguiente paso recomendado (Fase 1)

Implementar en **`rust/loader`** un parser **de solo lectura** (sin escribir jamás en la ruta del juego) que convierta los hallazgos de Fase 0 en estructuras verificables:

1. **Parser del contenedor SELF**
   - Validar magic `4F 15 3D 1D`.
   - Leer cabecera SELF: `header_size=0x560`, `meta_size=0x510`, `file_size`, `num_entries=12`, `flags=0x22`.
   - Parsear las **12 entradas** de `0x20` bytes (4 campos `u64`) y localizar el ELF64 embebido en `0x1A0` (`7F 45 4C 46`).
   - Toda lectura acotada al tamaño real del archivo; errores tipados, sin pánicos por datos malformados.

2. **Parser del ELF64 embebido**
   - Cabecera: LE, OSABI 9 (FreeBSD), `e_type=0xFE10` (`ET_SCE_EXEC`), `e_machine=0x3E` (x86-64), `e_entry=0x70`, `e_phnum=14`, sin section headers.
   - Recorrer los 14 program headers: **5× `PT_LOAD`**, `PT_TLS`, **`PT_SCE_PROC_PARAM` (`0x61000001`)**, `PT_DYNAMIC` (SCE), `PT_NOTE`×2, `PT_GNU_RELRO`/`PT_GNU_EH_FRAME`, `PT_0x6fffff00/01`.

3. **Parser de `PT_DYNAMIC` en formato SCE**
   - Leer las **239 entradas de 16 bytes** (`u64 tag` + `u64 valor`), sin asumir `DT_NULL` normalizado.
   - Decodificar `DT_SCE_*` y estructuras de importación con **NIDs SHA1 de 20 bytes** y tablas de módulos.
   - Resolver **módulos + NIDs** a una tabla completa de imports (nombre de módulo `libSce*`/`libkernel`/`libc`, NID, offset/entrada), base para el despacho HLE de Fase 2.

4. **Evaluación LLE futura y planificación de `volk`**
   - Evaluar la carga **LLE** futura de `sce_module/libc.prx` (y módulos `fakelib/*.sprx` si aplica) frente al enfoque HLE, documentando ventajas/riesgos.
   - Planificar la integración de **`volk`** para la Fase 2 (cargador dinámico de Vulkan, licencia MIT), sin implementarla todavía.

> Barandilla: cualquier prueba contra `H:\PC Ports Rooms\PS5\Ghost of Yotei\` se hace abriendo en lectura; los tests unitarios usan fixtures sintéticos o lectura directa del `eboot.bin` real sin escribir nada junto a él.

## 3. Por qué este paso va antes de tocar swapchain o shaders

- Sin la tabla de imports **NIDs -> módulo** no se sabe con certeza qué funciones `libSceAgc`/`libSceAgcDriver`/`libSceVideoOut`/`libScePsml` invoca realmente `eboot.bin`, ni en qué orden. Implementar HLE, swapchain o shaders antes sería **adivinar** y provocaría retrabajo.
- El `PT_DYNAMIC` SCE y `PT_SCE_PROC_PARAM` definen el **contrato real** del binario (símbolos, TLS, parámetros de proceso); son la entrada para diseñar el HLE y el mapeo de memoria.
- El ELF64 y sus `PT_LOAD`/`PT_TLS` condicionan el futuro ABI SysV↔Win64 y la carga en memoria (Fase 4); conocerlos ahora evita rediseños.
- El swapchain (Fase 2) y el pipeline cache en 3 etapas (Fase 3) necesitan una superficie de shaders/recursos real que solo se obtiene tras mapear imports y segmentos.
- El parser es **testeable de forma aislada** y de bajo riesgo (solo lectura), lo que permite avanzar con criterios de salida claros antes de tocar la GPU.

## 4. Criterios de salida verificables

- [ ] **Tests unitarios** en `rust/loader` sobre cabeceras reales en **solo lectura** (SELF `0x1A0`, 14 program headers, `PT_DYNAMIC` de 239 entradas) más fixtures sintéticos para casos malformados.
- [ ] **Tabla completa de imports resueltos** (módulo + NID + destino), contrastada con los 60 módulos `libSce*` principales observados en Fase 0.
- [ ] **`cargo test --workspace`** en verde (los 10 tests actuales + los nuevos del loader).
- [ ] **`scripts\build.cmd --run`** en verde: compilación limpia, `SMOKE TEST OK`, exit code 0 y **0 warnings** de `VK_LAYER_KHRONOS_validation`.
- [ ] Hechos permanentes migrados a `ESTADO_PROYECTO.md`, `SESION_ACTUAL.md` limpiado para Fase 2, `BLOQUEOS_SUPERADOS.md` actualizado si aplica y nuevo `SIGUIENTE_PASO.md` redactado.
- [ ] Ninguna escritura dentro de `H:\PC Ports Rooms\PS5\Ghost of Yotei\` (verificado por inspección de solo lectura).
