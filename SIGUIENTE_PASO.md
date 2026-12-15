# SIGUIENTE_PASO — Fase 5: Cobertura HLE base, relocalización DTPMOD64 y ejecución temprana de `eboot.bin`

## Objetivo

Expandir los handlers HLE prioritarios de `libkernel` y `libSceLibcInternal`, soportar relocalizaciones TLS dinámicas (`R_X86_64_DTPMOD64`) para evaluar el mapeo LLE de `sce_module/libc.prx` y ejecutar de forma controlada el bloque de inicialización temprano desde `e_entry` (`base + 0x70`) de `eboot.bin` bajo `TlsContext` + `VehGuard` + `AbiTrampolinePool`.

## Pasos concretos

1. **Cobertura HLE para el arranque temprano (`rust/hle/`):**
   - Priorizar los `70` imports sin cobertura de `sce_module/libc.prx` y los primeros slots `JMPREL` llamados desde `e_entry` (`libc::bzQExy189ZI#2#x`, `libc::8G2LB+A3rzg#2#x`, primitivas de memoria virtual, mutex/semáforos y TLS runtime de `libkernel`).
   - Registrar stubs/handlers deterministas para `libSceLibcInternal` y ampliar `libkernel` manteniendo compatibilidad con las pruebas existentes.
2. **Soporte `R_X86_64_DTPMOD64` y mapeo LLE de `sce_module/libc.prx` (`rust/loader/src/memory_map.rs`):**
   - Implementar la resolución de `R_X86_64_DTPMOD64` (tipo `16`, 3 entradas en `libc.prx`) y el encadenamiento de módulos PRX mapeados en memoria virtual Windows.
   - Verificar la relocalización completa de `sce_module/libc.prx` (`2,882` `RELATIVE` + `3` `GLOB_DAT` + `3` `DTPMOD64` + `114` `JMPREL`) sin modificar ningún archivo en `Data\`.
3. **Ejecución controlada del arranque temprano (`cpp/abi-sys/` + `--boot-probe`):**
   - Ejecutar el prólogo real de `e_entry` (`base + 0x70`) dentro de `VehGuard::execute_guarded(...)` con traza de instrucciones/fallos (`syscall`, accesos `FS:`/`GS:`, llamadas `JMPREL` resueltas) y parada determinista al alcanzar el límite configurado o la primera frontera de sistema.

## Criterios de salida de Fase 5

- Cobertura HLE ampliada con tests unitarios para `libkernel` y `libSceLibcInternal`.
- `sce_module/libc.prx` mapeado y relocalizado en modo LLE (incluyendo `R_X86_64_DTPMOD64`) con tests dedicados.
- Sonda `--boot-probe` ejecutando el arranque temprano desde `e_entry` bajo `VehGuard` con trazabilidad limpia y retorno controlado (exit code `0`).
- `cargo test --workspace` y `scripts\build.cmd --run` en verde con código `0`, `SMOKE TEST OK` y 0 warnings/errores de `VK_LAYER_KHRONOS_validation`.
