# SIGUIENTE_PASO — Fase 8: Frontera `0x16c2884`, Subsistemas `VideoOut`/`AudioOut2`/`Rtc`/`Net`/`GameUpdate`/`Agc` y Framebuffers Iniciales

## Punto de partida exacto (tras publicación de `pre-v0.08`)

Con el multihilo real Win32 (`GuestThreadManager`), sincronización real (`SyncEngine` + `PendingBlockingOp` fuera de lock) y lectura real solo lectura PS5 APR + `libSceAmpr` operativos, `--boot-probe --lle-libc --threads --max-hle-calls 16384 --timeout-ms 3000` supera completamente el antiguo bucle `sceKernelUsleep(1000)` (`0x109c3ba`):

- **34 hilos reales activos** (`main` + **33 hilos trabajadores Win32**, `fallos=0`).
- **12.014 despachos HLE** sobre **163 NIDs únicos**, **1.482 shaders AGC** creados, **26.905.706 B (~25,7 MiB) reales leídos** en modo solo lectura de 14 archivos en `/app0/` (`all_shaders.xpps`, `all_shaders.texmeshman`, `lang_english_audio.xpps`, `pulse.sprig.*`, `/app0/sounds/scream/_generated/buss_config.bus`, `writes_rejected=0`), `841` accesos `FS:` y `1.368` `demand_commits` (`330,5 MB` en `GuestAllocator`).
- **Nueva frontera limpia:** `offset=0x16c2884` (lectura `RDI+R9*4` con `R9=0xffffffff`, `addr=0x1edc25f21a4`, `BOOT PROBE OK`, exit code `0`), tras aparecer **39 fallbacks nuevos** (`50` stubs/fallbacks acumulados) en `libSceVideoOut`, `libSceAudioOut2`, `libSceRtc`, `libSceNet`, `libSceGameUpdate` y nuevos NIDs de `libSceAgc`.

## Pasos concretos de Fase 8

1. **Diagnóstico forense de la frontera `offset=0x16c2884` (`R9=0xffffffff`):**
   - Inspeccionar (solo lectura) la rutina de `eboot.bin` alrededor de `0x16c2884` y los despachos HLE inmediatamente previos para identificar qué tabla/índice o fallo de inicialización dejó `R9=0xffffffff`.
2. **Resolver los 39 fallbacks nuevos previos a `0x16c2884`:**
   - Resolver por SHA-1 e implementar handlers coherentes para `libSceVideoOut`, `libSceAudioOut2`, `libSceRtc`, `libSceNet`, `libSceGameUpdate` y los nuevos NIDs de `libSceAgc` / `libSceAgcDriver` invocados durante el arranque multihilo.
3. **Registro de framebuffers reales en `libSceVideoOut` y captura de comandos/flips iniciales:**
   - Despertar y rastrear `sceVideoOutOpen`, `sceVideoOutRegisterBuffers*`, `sceVideoOutAddFlipEvent` / `SubmitFlip` y los primeros command buffers gráficos AGC emitidos por el motor.

## Criterios de salida de Fase 8

- Frontera `0x16c2884` diagnosticada y superada bajo `--boot-probe --lle-libc --threads`, resolviendo los fallbacks reales de `libSceVideoOut`, `libSceAudioOut2`, `libSceRtc`, `libSceNet`, `libSceGameUpdate` y `libSceAgc`.
- Tests unitarios para los nuevos módulos/handlers HLE en `cargo test --workspace`.
- Informe `docs/phase8_*.md`, actualización append-only de `BLOQUEOS_SUPERADOS.md` y todas las puertas en verde (`cargo test --workspace`, `scripts\build.cmd --run` con exit code `0` y `0` warnings de validación Vulkan, `--boot-probe` y `--boot-probe --lle-libc`).
