# SIGUIENTE_PASO — Fase 7: Ejecución de Hilos Trabajadores (`scePthreadCreate`), E/S en `--lle-libc` y Avance hacia el Primer Frame AGC/VideoOut

## Punto de partida exacto (tras completar Fase 6)

Con las fronteras `0x16cbf19` y `0x16b4e19` resueltas, `eboot.bin` ya completa `.init_array`, entra a `main()`, inicializa `577` shaders de `libSceAgc`, lee archivos reales desde `/app0/` en modo HLE (`5.736.808 B` con `writes_rejected=0`) y solicita la creación de `24` hilos trabajadores (`scePthreadCreate`) con **`0` fallbacks genéricos** en ambos modos:

- **`--boot-probe --lle-libc --max-hle-calls 16384`:** `4.940` despachos, `209` `FS:` emulados, `67` mmaps, **0 crashes**; se detiene limpiamente por detector de bucles en `offset 0x109c3ba` (`sceKernelUsleep(1000)`), donde el hilo principal espera a que sus hilos trabajadores completen la carga inicial.
- **`--boot-probe --max-hle-calls 16384` (HLE puro):** `12.011` despachos, `570` `fread` reales (`playgo.pgm` + `save_icon.png`), `19` `FS:` emulados; llama a `exit(1)` en `offset 0x166360e` tras procesar `all_shaders` / `.xpps`.

## Pasos concretos de Fase 7

1. **Ejecución controlada de hilos invitados (`scePthreadCreate`):**
   - Diseñar un planificador o lanzador real de hilos invitados en `cpp/abi-sys/` + `rust/hle/` (cada hilo con su propia pila invitada, bloque `TlsContext`/DTV y cobertura `VehGuard`), permitiendo que los hilos trabajadores creados por `main()` ejecuten sus tareas de carga/inicialización y desbloqueen la espera `sceKernelUsleep(1000)` en `0x109c3ba`.
   - Implementar sincronización real mínima (`scePthreadMutex*`, `scePthreadCond*`, `sceKernelWaitSema`/`SignalSema`, `sceKernelWaitEventFlag`) para evitar carreras entre el hilo principal y los workers.
2. **Conexión de E/S de `libc.prx` LLE al VFS `/app0/` y resolución de `exit(1)` en HLE puro:**
   - Identificar qué NIDs de `libkernel` o syscalls usa `libc.prx` internamente al abrir `/app0/cache_ps5/playgo.pgm` y conectarlos al `ReadOnlyVfs` (manteniendo `writes_rejected` / `EROFS`).
   - Diagnosticar la causa del `not_found=1` y del `exit(1)` en `0x166360e` en modo HLE puro (posible diferencia en `vsnprintf`/formato de ruta o archivo `all_shaders.xpps`).
3. **Resolución de los 6 stubs `[stub0]` restantes y primeros comandos gráficos:**
   - Resolver `libkernel::tU5e3f9gSiU`, `libSceAgc::BfBDZGbti7A`, `libSceAgc::wRbq6ZjNop4`, `libSceAgcDriver::MM4IZSEYytQ`, `libSceAgcDriver::XlNp7jzGiPo` y `libSceVideoOut::Nv8c-Kb+DUM`.
   - Capturar las primeras llamadas de registro de framebuffers (`sceVideoOutRegisterBuffers*`), command buffers AGC o `sceVideoOutSubmitFlip`.

## Criterios de salida de Fase 7

- Desbloqueo del bucle `sceKernelUsleep` en `0x109c3ba` en `--boot-probe --lle-libc` mediante ejecución controlada de workers `scePthreadCreate`.
- Lectura real del VFS solo lectura `/app0/` verificada también en modo `--lle-libc` (`opens_ok > 0`, `writes_rejected=0`).
- Informe `docs/phase7_*.md`, actualización de `BLOQUEOS_SUPERADOS.md` (append-only) y todas las puertas en verde (`cargo test --workspace`, `scripts\build.cmd --run` con `0` warnings de validación, `--boot-probe` y `--boot-probe --lle-libc` con exit code `0`).
