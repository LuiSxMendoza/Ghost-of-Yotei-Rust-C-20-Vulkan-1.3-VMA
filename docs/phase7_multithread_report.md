# Informe Técnico — Fase 7: Multihilo Real Win32 (`scePthreadCreate`), TLS/DTV/VEH por Hilo, Sincronización Real y Lectura Solo Lectura PS5 APR / `libSceAmpr`

- **Proyecto:** `yotei-vk` (Rust + C++20 + Vulkan 1.3 + VMA, Windows x64)
- **Fecha:** 2026-12-16
- **Base de partida:** cierre de Fase 6 (`pre-v0.07`), donde `--boot-probe --lle-libc` quedaba detenido por bucle en `sceKernelUsleep(1000)` (`offset=0x109c3ba`, `4.940` despachos, `24` `scePthreadCreate` sin ejecución real).
- **Barandilla:** acceso estrictamente de solo lectura sobre `H:\PC Ports Rooms\PS5\Ghost of Yotei\Data\`, `SHA-256.txt` y `.pkg` original (`EROFS` en cualquier intento de escritura sobre `/app0/`).

---

## 1. Arquitectura multihilo real Win32 y aislamiento por hilo

Para destrabar la espera cooperativa en `sceKernelUsleep(1000)` (`0x109c3ba`) sin comprometer estabilidad ni determinismo, se ha dotado al runtime de ejecución concurrente real sobre hilos nativos Win32:

### 1.1 `GuestThreadManager` (`cpp/abi-sys/guest_threads.{hpp,cpp}`)
- Crea hilos nativos Win32 (`CreateThread`, pila host de `2 MiB`) al invocarse `scePthreadCreate` cuando `--threads` está activo (por defecto en `--boot-probe`; desactivable con `--no-threads`).
- Cada hilo trabajador recibe:
  - Pila invitada dedicada (`VirtualAlloc`, `256 KiB..4 MiB` + página de guarda inferior `PAGE_NOACCESS`).
  - Instancia independiente de `TlsContext` clonada mediante `TlsContext::initialize_from_template(...)` con TCB, bloque `PT_TLS` propio, `errno` privado (`fs:[0x30]`), `guest_tid` único (`0x5053350000000002..`) y DTV multimódulo independiente (`dtv[1]` para `eboot.bin`, `dtv[2]` para `libc.prx`).
  - Entrada ejecutada con ABI System V AMD64 mediante `AbiTrampolinePool::call_sysv_on_stack` y protegida por `VehGuard::execute_guarded_on_thread`.
- **Apagado cooperativo anti-UAF (`shutdown_and_join_all`):** activa `stop_requested`, despierta todas las esperas bloqueantes en Rust/C++ y realiza `WaitForSingleObject` sobre cada hilo Win32 antes de liberar pilas invitadas, `TlsContext`, `VehGuard`, `MappedImage` o `YoteiRuntime`.

### 1.2 `VehGuard` reentrante por `thread_local` (`cpp/abi-sys/veh_guard.{hpp,cpp}`)
- Un **único** `AddVectoredExceptionHandler` por proceso despacha mediante `thread_local GuestThreadVehState*` sin colisiones entre hilos.
- Emulación `FS:` y `demand_commits` (`MEM_RESERVE` -> `MEM_COMMIT` en bloques de `64 KiB` con `demand_commit_mutex_` y registro de commits recientes) completamente thread-safe.
- Trampas `INT3` de `syscall` (`0F 05`) protegidas por `std::shared_mutex`.
- **Watchdog cooperativo de `--timeout-ms` (`try_force_cooperative_stop_thread`):** suspende y redirige a `recovery_stub` únicamente si `RIP` cae dentro de los rangos registrados de código invitado puro (`eboot.bin`/`libc.prx`), sin interrumpir nunca código host bajo locks.
- Aislamiento de fallos por hilo trabajador (`worker_fault_reports()`), telemetría por hilo y soporte de `scePthreadExit` vía código de recuperación dedicado (`kThreadExitCode`).

### 1.3 Concurrencia segura en Rust y `SyncEngine` (`rust/hle/src/sync.rs`, `rust/ffi/src/lib.rs`)
- `YoteiRuntime` protege `HleDispatcher` con `Mutex<HleDispatcher>` y mantiene `Arc<SyncEngine>` accesible sin lock global.
- **Patrón `PendingBlockingOp` fuera de lock (`dispatch_slot_concurrent`):** ninguna operación bloqueante (`scePthreadMutexLock`, `scePthreadCondWait`/`Timedwait`, `scePthreadRwlockRdlock`/`Wrlock`, `sceKernelWaitEventFlag`, `sceKernelWaitSema`, `sceKernelWaitEqueue`, `sceKernelUsleep`/`Nanosleep`, `scePthreadJoin`) retiene nunca `Mutex<HleDispatcher>` mientras duerme en el SO.
- Todas las esperas se ejecutan en rebanadas de `5 ms` comprobando `stop_requested` y `--timeout-ms`.
- Primitivas reales del SO por dirección/handle invitado:
  - `GuestMutex` (Normal, Recursive, ErrorCheck y `Adaptive` devolviendo `SCE_KERNEL_ERROR_EDEADLK` en auto-relock del mismo hilo, conservando el bloque opaco de `128 B` de `GuestAllocator`).
  - `GuestCond`, `GuestRwLock`, `GuestEventFlag` (AND/OR, `CLEAR_ALL`/`CLEAR_PAT`), `GuestSema` y `GuestEqueue` (`sceKernelCreateEqueue`/`WaitEqueue`/`AddUserEvent`/`TriggerUserEvent`).
- Resolución de `current_tid`, `current_errno` (`fs:[0x30]`), `current_dtv_entry`, `spawn`, `join`, `detach` y `exit_thread` mediante `YoteiThreadHooks` FFI.

---

## 2. Lectura real solo lectura vía PS5 APR (`sceKernelApr*`) y `libSceAmpr`

Al despertar los hilos trabajadores reales (`FaWorkerIo1`, `JobWorker1..N`, `JobWorkerLow1..10`), `FaWorkerIo1` (`tid=0x5053350000000002`) desbloqueó el bucle de `sceKernelUsleep(1000)` en `0x109c3ba` y solicitó lecturas reales de assets PS5 mediante la API SSD nativa APR + `libSceAmpr`:

1. **14 NIDs de `sceKernelApr*` en `rust/hle/src/kernel.rs` + `ReadOnlyVfs` (`rust/hle/src/vfs.rs`):** `sceKernelAprResolveFilepathsToIds`, `ResolveFilepathsToIdsAndFileSizes`, `GetFileStat`, `GetFileSize`, `SubmitCommandBuffer`, `SubmitCommandBufferAndGetId`, `SubmitCommandBufferAndGetResult`, `WaitCommandBuffer`, etc., resolviendo rutas `/app0/...` en modo estrictamente solo lectura.
2. **Nuevo módulo `libSceAmpr` (`rust/hle/src/ampr.rs`, 10 NIDs resueltos por SHA-1):** `sceAmprCommandBufferConstructor`/`Destructor`/`Reset`/`SetBuffer`/`GetSize`/`GetCurrentOffset`/`GetNumCommands` y `sceAmprAprCommandBufferConstructor`/`Destructor`/`ReadFile`.
3. **Puente de 8 argumentos SysV en `cpp/abi-sys/phase4_probes.cpp`:** pasa `RDI..R9` más `[guest_rsp+8]` y `[guest_rsp+16]` para capturar el 7.º parámetro (`file_offset`) de `sceAmprAprCommandBufferReadFile`.
4. **Subrangos 16 KiB en `GuestAllocator::map_fixed_region` + blindaje `ensure_guest_range_writable` (`rust/hle/src/guest_heap.rs`):** soporta llamadas `sceKernelBatchMap` con granularidad de `16 KiB` sobre regiones ya reservadas en Windows (`64 KiB`) y valida/compromete todo el rango destino antes de copiar bytes bajo `Mutex<HleDispatcher>`.

---

## 3. Bloqueos críticos superados en Fase 7

- **`BLK-014`:**
  1. `sceKernelWaitEqueue` sin espera consumía >11k despachos en bucle (`tid 0x17/0x18`) -> respaldado con `GuestEqueue` bloqueante real.
  2. `MutexKind::Adaptive` (`raw_type=4`) en `0x16818d3` se auto-bloqueaba en relock del mismo hilo -> corregido para devolver `SCE_KERNEL_ERROR_EDEADLK` inmediato.
  3. Bucle puro en código invitado (`libc.prx+0x3a8d4`) ignoraba `--timeout-ms` -> añadido watchdog cooperativo en `VehGuard` limitado estrictamente a rangos de código invitado.
- **`BLK-015`:**
  1. Deadlock tras `#5164`: `hle_apr_wait_command_buffer` escribía en `args[1]` (`RSI` basura) provocando un AV dentro de Rust bajo `Mutex<HleDispatcher>`, que `VehGuard` recuperaba vía `RtlRestoreContext` sin soltar el mutex -> corregido (`sceKernelAprWaitCommandBuffer` recibe solo 1 argumento).
  2. Bloqueo entre `#8975` y `#8990` tras `sceKernelBatchMap` de 20 entradas de `16 KiB`: `map_fixed_region` fallaba al re-reservar un bloque de `64 KiB` ya reservado y las lecturas posteriores en `apr_cmdbuf_execute` provocaban AV bajo lock -> corregido `map_fixed_region` con `VirtualQuery` por subrangos y blindado `apr_cmdbuf_execute` + salidas APR con `ensure_guest_range_writable`.

---

## 4. Comparativa de verificación real (`--boot-probe`)

| Métrica | Fase 6 `--lle-libc` (1 hilo) | Fase 7 `--lle-libc --no-threads` (regresión) | Fase 7 `--lle-libc --threads` (`--timeout-ms 3000`) | Fase 7 `--boot-probe` (HLE puro) |
| --- | --- | --- | --- | --- |
| Despachos HLE totales | `4.940` | `4.941` | **`12.014`** | `4.098` (límite `4096`) |
| NIDs únicos invocados | `88` | `88` | **`163`** | `28` |
| Fallbacks genéricos | `0` | `0` | `39` (nuevos subsistemas alcanzados) | `0` |
| Hilos Win32 reales creados / fallos | `0` (`24` req.) | `0` (`24` req.) | **`33` creados / `0` fallos** (`34` activos incl. main) | `0` |
| Sincronización real (locks / cond / sema / sleeps) | N/A | `1.561` / `0` / `0` / `64` | **`4.294` / `47` / `133` / `26`** | `0` |
| Shaders AGC creados | `577` | `577` | **`1.482`** | `0` |
| VFS `/app0/` solo lectura (`opens_ok` / `bytes_read` / `writes_rejected`) | `0` / `0 B` / `0` | `0` / `0 B` / `0` | **`14` archivos / `26.905.706 B` (~25,7 MiB) / `0`** | `0` / `0 B` / `0` |
| Último archivo `/app0/` abierto | — | — | `/app0/sounds/scream/_generated/buss_config.bus` | — |
| Accesos `FS:` emulados / `demand_commits` | `209` / `11` | `209` / `11` | **`841` / `1.368`** | `6` / `0` |
| `GuestAllocator` en uso / mmaps | `209,9 MB` / `67` | `209,9 MB` / `67` | **`330,5 MB` / `106`** | `84,9 MB` / `1` |
| Frontera alcanzada | Bucle `0x109c3ba` | Bucle `0x109c3ba` | **Nueva frontera `offset=0x16c2884`** (`BOOT PROBE OK`) | Límite HLE `0x8f4236` |
| Exit code | `0` | `0` | **`0`** | `0` |

### Pruebas automatizadas añadidas y pasadas
- **Autotest C++ multihilo (`scripts\build.cmd --run`):** `MT: Win32 GuestThreads OK (2 hilos SysV, TLS/DTV aislados, mutex counter=400/400, fs_emul=8, ret=1042/2042)`.
- **Suite Rust (`cargo test --workspace`):** **43/43 tests pasando** sin warnings (`16` `yotei-loader`, `8` `yotei-shader-lifter`, `12` `yotei-hle` incluyendo `fase7_sync_real_mutex_cond_rwlock_eflag_sema_equeue_y_sleep`, `fase7_apr_y_ampr_lectura_solo_lectura` y `fase7_map_fixed_region_subrangos_16kib_y_range_writable`, `7` `yotei-ffi`).
- **Smoke test gráfico Vulkan 1.3:** `SMOKE TEST OK`, exit code `0`, 3 frames presentados con dibujo RDNA2 y **0 warnings/errores de `VK_LAYER_KHRONOS_validation`** (con `VK_LOADER_LAYERS_DISABLE=~implicit~`).

---

## 5. Interpretación de la nueva frontera (`offset=0x16c2884`, entrada a Fase 8)

Con el multihilo real Win32 y las lecturas solo lectura de `/app0/` vía APR/`libSceAmpr` en marcha, `eboot.bin` supera completamente la espera en `0x109c3ba`, procesa los paquetes de shaders (`all_shaders.xpps`, `all_shaders.texmeshman`), `lang_english_audio.xpps`, `pulse.sprig.*` y comienza a cargar el subsistema de audio Scream (`/app0/sounds/scream/_generated/buss_config.bus`) con `33` hilos Win32 activos (`1.482` shaders AGC creados) y entra en contacto con nuevos subsistemas (`libSceAudioOut2`, `libSceNet`, `libSceRtc`, `libSceGameUpdate`, `libSceVideoOut` y nuevos NIDs de `libSceAgc`).

La nueva parada limpia en `offset=0x16c2884` (`addr=0x1edc25f21a4`, lectura fuera de rango con `R9=0xffffffff`, `RDI+R9*4`) ocurre justo tras alcanzar dichos fallbacks (`50` stubs/fallbacks acumulados), estableciendo un punto de partida directo y observable para la Fase 8.
