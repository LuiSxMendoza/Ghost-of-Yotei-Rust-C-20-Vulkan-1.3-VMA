# SIGUIENTE_PASO — Fase 6: Superar `rip_offset=0x16cbf19`, cierre de constructores estáticos y entrada a `main` / subsistemas `libSce*`

## Punto de partida exacto (frontera convergente HLE y LLE)

Tras completar Fase 5, tanto `build\yotei_vk.exe --boot-probe` como `build\yotei_vk.exe --boot-probe --lle-libc` superan por completo la parada anterior (`0x167348c`), completan limpiamente las `1.024` llamadas por defecto y, al elevar el límite (`--max-hle-calls 8192`), convergen exactamente en la misma nueva frontera tras ejecutar `8` accesos `FS:` emulados:

- **Offset relativo:** `0x16cbf19` (dentro de `PT_LOAD[0]` RX de `eboot.bin`).
- **Bytes en RIP:** `8b 48 38 48 85 c9 74 3a 48 8d 34 8d 00 00 00 00` (`mov ecx, dword ptr [rax + 0x38]; test rcx, rcx; je +0x3a`).
- **Dirección fallida:** `0x38` (`RAX=0x0`, `RDI=0xd`, `RSI=0xd`, `RDX=0x4`, `is_syscall=no`).
- **Contexto:** ocurrió tras >1.024 llamadas HLE/LLE durante la inicialización de constructores estáticos globales (después de crear el mspace principal y registrar cientos de destructores en `__cxa_atexit`).

## Pasos concretos de Fase 6

1. **Diagnóstico forense de `rip_offset=0x16cbf19` y ampliación de traza:**
   - Desensamblar la función que contiene `0x16cbf19` y capturar las últimas 32 llamadas HLE justo antes del fallo (sin cortar la traza en 1.024 entradas: usar búfer circular en `slot_trace_detailed` para conservar siempre el final de la ejecución).
   - Identificar qué llamada previa devolvió `RAX=0x0` (incluyendo resolver el NID pendiente `libkernel::tU5e3f9gSiU` y los primeros `libSce*` llamados en constructores tardíos).
2. **Cobertura HLE de subsistemas tempranos de plataforma:**
   - Implementar los stubs reales requeridos para completar `DT_INIT` / `.init_array` y llegar a `main` (gestión de hilos, `libSceSystemService`, `libSceUserService`, `libSceVideoOut`, `libSceAgc`/`libSceAgcDriver` y sistema de archivos de solo lectura sobre `Data/`).
   - Evaluar la ejecución controlada de `DT_INIT` de `libc.prx` (`0x10`) en `--lle-libc` antes de entrar a `e_entry` de `eboot.bin`.
3. **Continuidad de `sysvec` y depuración de módulos PRX:**
   - Confirmar si tras `0x16cbf19` se alcanzan los primeros sitios `syscall` reales (`0F 05`) en `eboot.bin` o `libc.prx` y ampliar la tabla `sysvec` según demanda real.

## Criterios de salida de Fase 6

- Búfer circular de traza HLE y resolución de la causa raíz de `rip_offset=0x16cbf19`.
- `--boot-probe` y `--boot-probe --lle-libc` avanzando más allá de `0x16cbf19` (objetivo: completar `.init_array` y entrar en `main` o la primera inicialización de `libSceVideoOut`/`libSceAgc`).
- Informe `docs/phase6_*.md`, actualización de `BLOQUEOS_SUPERADOS.md` (append-only) y todas las puertas en verde (`cargo test --workspace`, `scripts\build.cmd --run` con 0 warnings de validación, `--boot-probe` y `--boot-probe --lle-libc` con exit code `0`).
