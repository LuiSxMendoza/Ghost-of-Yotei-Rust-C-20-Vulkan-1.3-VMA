# SIGUIENTE_PASO — Fase 8: Frontera `0x16c2884`, Subsistemas Audio/Red/RTC/VideoOut y Avance hacia Comandos AGC

## Punto de partida exacto (tras cierre de Fase 7)

Con el multihilo real Win32 (`GuestThreadManager`), sincronización real (`SyncEngine` + `PendingBlockingOp` fuera de lock) y lectura real solo lectura PS5 APR + `libSceAmpr` operativos, `--boot-probe --lle-libc --threads --max-hle-calls 16384 --timeout-ms 3000` supera completamente el antiguo bucle `sceKernelUsleep(1000)` (`0x109c3ba`):

- **33 hilos Win32 reales** lanzados y detenidos cooperativamente sin fallos (`fallos=0`, `34` hilos activos incluyendo el principal).
- **12.014 despachos HLE** sobre **163 NIDs únicos**, **1.482 shaders AGC** creados y **26.905.706 B (~25,7 MiB) reales leídos** en modo solo lectura de 14 archivos en `/app0/` (hasta `/app0/sounds/scream/_generated/buss_config.bus`, `writes_rejected=0`).
- **Nueva frontera limpia:** `offset=0x16c2884` (`addr=0x1edc25f21a4`, lectura fuera de rango con `R9=0xffffffff`, `BOOT PROBE OK`, exit code `0`), tras aparecer 50 fallbacks/stubs de subsistemas recién alcanzados (`libSceAudioOut2`, `libSceNet`, `libSceRtc`, `libSceGameUpdate`, `libSceVideoOut` y nuevos NIDs de `libSceAgc`).

## Pasos concretos de Fase 8

1. **Diagnóstico forense de la frontera `offset=0x16c2884`:**
   - Inspeccionar (solo lectura) la rutina de `eboot.bin` alrededor de `0x16c2884` y los despachos HLE inmediatamente previos para identificar qué tabla/índice dejó `R9=0xffffffff`.
2. **Cobertura HLE de los nuevos subsistemas alcanzados (0 fallbacks genéricos):**
   - Resolver por SHA-1 e implementar los handlers coherentes para `libSceAudioOut2`, `libSceNet`, `libSceRtc` y `libSceGameUpdate` (y revisar los `[stub0]` restantes de `libSceAgc`, `libSceAgcDriver` y `libSceVideoOut`).
3. **Avance hacia `libSceVideoOut` y primeros command buffers gráficos AGC:**
   - Rastrear la configuración de buffers de presentación (`sceVideoOutRegisterBuffers*` / `SubmitFlip`) y las primeras colas de comandos AGC generadas por el motor.

## Criterios de salida de Fase 8

- Frontera `0x16c2884` diagnosticada y superada bajo `--boot-probe --lle-libc --threads`, reduciendo a `0` los fallbacks genéricos de los nuevos subsistemas.
- Tests unitarios para los nuevos módulos/handlers HLE en `cargo test --workspace`.
- Informe `docs/phase8_*.md`, actualización append-only de `BLOQUEOS_SUPERADOS.md` y todas las puertas en verde (`cargo test --workspace`, `scripts\build.cmd --run` con exit code `0` y `0` warnings de validación Vulkan, `--boot-probe` y `--boot-probe --lle-libc`).
