# SIGUIENTE_PASO — Fase 5: Cobertura HLE base, relocalización DTPMOD64 y continuidad desde `e_entry` (offset `0x167348c`)

## Objetivo nº1 (punto exacto de parada de `e_entry`)

En `build\yotei_vk.exe --boot-probe`, el salto real controlado a `e_entry` (`base + 0x70`) ya se ejecuta bajo `VehGuard` + `TlsContext` + thunks `JMPREL` y registra `41` llamadas HLE, pero se detiene con `EXCEPTION_ACCESS_VIOLATION` en:

- **Offset relativo:** `0x167348c` (dentro de `PT_LOAD[0]` RX).
- **Bytes en RIP:** `48 89 08 48 c7 40 08 00 00 00 00 e8 84 98 10 00` (`mov [rax], rcx; mov qword ptr [rax+8], 0; call ...`).
- **Dirección fallida:** `0x0` (`RAX=0x0`), `is_syscall=no`.
- **Causa:** un fallback HLE sin implementar devolvió `0` y el invitado desreferencia ese puntero.

**Meta:** implementar los handlers HLE de los NIDs invocados antes de la parada (empezando por los `70` NIDs sin cobertura de `libc.prx`: `libc::tsvEmnenz48`, `libc::3GPpjQdAMTw`, `libc::iF1iQHzxBJU`, etc.) y continuar la ejecución desde `0x167348c` hasta `DT_INIT` o la primera frontera de sistema (`syscall` PS5/FreeBSD).

## Pasos concretos

1. **Cobertura HLE para el arranque temprano (`rust/hle/`):**
   - Priorizar los `70` imports sin cobertura de `sce_module/libc.prx` y los slots `JMPREL` llamados desde `e_entry` (traza actual: slots `0`, `1`, `10`, `11`, `16`, `17`, `18`, `19`, `243`, `400`).
   - Implementar handlers deterministas para `libSceLibcInternal` (memoria, mutex, allocadores) y ampliar `libkernel` (primitivas de sincronización y TLS runtime), manteniendo compatibilidad con los tests existentes.
2. **Emulación de `syscall` PS5/FreeBSD (`cpp/abi-sys/veh_guard.cpp`):**
   - El VEH ya detecta `0F 05` mediante trampas `INT3` (`arm_syscall_trap`) y clasifica `VehStopReason::Syscall`; el siguiente paso es interceptar los `syscall` del invitado en tiempo de ejecución (registrar los `36` sitios `0F 05` de `PH0`, primero en `vaddr=0xa8e44`) y despacharlos a una tabla `sysvec` HLE.
3. **Soporte `R_X86_64_DTPMOD64` y mapeo LLE de `sce_module/libc.prx` (`rust/loader/src/memory_map.rs`):**
   - Implementar la resolución de `R_X86_64_DTPMOD64` (tipo `16`, `3` entradas en `libc.prx`) y el encadenamiento de módulos PRX mapeados en memoria virtual Windows.
   - Verificar la relocalización completa de `sce_module/libc.prx` (`2,882` `RELATIVE` + `3` `GLOB_DAT` + `3` `DTPMOD64` + `114` `JMPREL`) sin modificar ningún archivo en `Data\`.
4. **Continuidad del arranque controlado (`cpp/abi-sys/` + `--boot-probe`):**
   - Mantener el límite `max_hle_calls=64` y la parada determinista (`VehStopReason::HleCallLimit` / `Syscall` / `Fault`) con traza HLE completa, contadores `FS:` TCB/TLS y punto forense de parada.

## Criterios de salida de Fase 5

- Cobertura HLE ampliada con tests unitarios para `libkernel` y `libSceLibcInternal` (reduciendo los `70` NIDs pendientes de `libc.prx`).
- `sce_module/libc.prx` mapeado y relocalizado en modo LLE (incluyendo `R_X86_64_DTPMOD64`) con tests dedicados.
- Sonda `--boot-probe` ejecutando `e_entry` más allá de `offset 0x167348c` bajo `VehGuard` con trazabilidad limpia, retorno controlado y exit code `0`.
- `cargo test --workspace` y `scripts\build.cmd --run` en verde con código `0`, `SMOKE TEST OK` y 0 warnings/errores de `VK_LAYER_KHRONOS_validation`.
