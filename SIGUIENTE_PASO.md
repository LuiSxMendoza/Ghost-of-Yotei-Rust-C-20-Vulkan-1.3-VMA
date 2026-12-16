# SIGUIENTE_PASO — Fase 7: Multihilo Real Win32 (`scePthreadCreate`), Sincronización Real y Avance hacia `libSceVideoOut` / Pipeline Gráfico

## Punto de partida exacto (tras publicación de `pre-v0.07`)

Con las fronteras `0x16cbf19` y `0x16b4e19` resueltas en Fase 6, `eboot.bin` completa `.init_array`, entra a `main()`, registra **577 shaders internos de `libSceAgc`**, lee **`5.736.808 B` reales** en modo solo lectura vía VFS `/app0/` (`playgo.pgm`, `save_icon.png`; `writes_rejected=0`) y solicita **24 hilos trabajadores** mediante `scePthreadCreate` con **0 fallbacks genéricos**:

- **`--boot-probe --lle-libc --max-hle-calls 16384`:** `4.940` despachos, `209` accesos `FS:` emulados, `67` mmaps, **0 crashes**; el hilo principal entra en espera cooperativa en `sceKernelUsleep(1000)` (`rip_offset=0x109c3ba`) esperando a que los 24 hilos trabajadores ejecuten sus tareas.
- **`--boot-probe --max-hle-calls 16384` (HLE puro):** `12.011` despachos, `570` `fread` reales, `19` accesos `FS:`; llama a `exit(1)` en `offset 0x166360e` tras procesar `all_shaders` / `.xpps`.

## Pasos concretos de Fase 7

1. **Multihilo real Win32 para `scePthreadCreate` con TLS/DTV y VEH por hilo:**
   - Implementar la creación y ejecución real de hilos Win32 invitados en `cpp/abi-sys/` + `rust/hle/` (cada hilo con su propia pila invitada, instancia independiente de `TlsContext` + DTV multimódulo en `fs:[0x08]` y cobertura `VehGuard` por hilo con límites acotados de seguridad).
   - Dotar de sincronización real (`scePthreadMutex*`, `scePthreadCond*`, `scePthreadRwlock*`, `sceKernelWaitSema`/`SignalSema`, `sceKernelWaitEventFlag`) para despertar el hilo principal y destrabar la espera en `sceKernelUsleep(1000)` (`0x109c3ba`).
2. **E/S interna de `libc.prx` LLE en `/app0/` y convergencia HLE/LLE:**
   - Identificar y conectar los NIDs/syscalls de E/S que utiliza `libc.prx` internamente al `ReadOnlyVfs` (manteniendo solo lectura estricta y `EROFS` ante escrituras).
   - Resolver la causa del `not_found=1` y del `exit(1)` en `0x166360e` en modo HLE puro.
3. **Seguimiento de primeros assets, `libSceVideoOut` y comandos AGC:**
   - Resolver los 6 stubs `[stub0]` restantes (`libkernel::tU5e3f9gSiU`, `libSceAgc::BfBDZGbti7A`, `libSceAgc::wRbq6ZjNop4`, `libSceAgcDriver::MM4IZSEYytQ`, `libSceAgcDriver::XlNp7jzGiPo`, `libSceVideoOut::Nv8c-Kb+DUM`).
   - Rastrear las primeras lecturas de paquetes de assets (`.xpps`/`.larc`), configuración de buffers de `libSceVideoOut` (`sceVideoOutRegisterBuffers*`/`SubmitFlip`) y primeros envíos de command buffers AGC.

## Criterios de salida de Fase 7

- Hilos reales Win32 operativos en `scePthreadCreate` (con `TlsContext` + DTV + `VehGuard` por hilo) y sincronización real (`mutex`/`condvar`/`rwlock`) desbloqueando `sceKernelUsleep(1000)` en `0x109c3ba` bajo `--boot-probe --lle-libc`.
- Lectura real del VFS solo lectura `/app0/` verificada en `--lle-libc` (`opens_ok > 0`, `writes_rejected=0`) y trazado del avance hacia assets / `libSceVideoOut` / AGC.
- Informe `docs/phase7_*.md`, actualización de `BLOQUEOS_SUPERADOS.md` (append-only) y todas las puertas en verde (`cargo test --workspace`, `scripts\build.cmd --run` con `0` warnings de validación, `--boot-probe` y `--boot-probe --lle-libc` con exit code `0`).
