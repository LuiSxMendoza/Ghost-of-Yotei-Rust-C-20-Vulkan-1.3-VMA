# Informe Técnico — Fase 6: Telemetría Forense Circular, Resolución de `0x16cbf19` / `0x16b4e19`, VFS Solo Lectura `/app0/` y Transición `.init_array` -> `main()`

- **Proyecto:** `yotei-vk` (Rust + C++20 + Vulkan 1.3 + VMA, Windows x64)
- **Fecha:** 2026-12-16
- **Base de partida:** cierre de Fase 5 (`pre-v0.06`), con frontera convergente en `rip_offset=0x16cbf19` (`RAX=0x0`, `addr=0x38`).
- **Barandilla:** acceso estrictamente de solo lectura sobre `H:\PC Ports Rooms\PS5\Ghost of Yotei\Data\`, `SHA-256.txt` y `.pkg` original.

---

## 1. Diagnóstico forense y búfer circular de traza HLE

Al final de Fase 5, la traza detallada `slot_trace_detailed` dejaba de grabar tras las primeras `1.024` entradas, ocultando las llamadas que precedían a fallos más profundos (`> 1.024` despachos). En Fase 6 se reemplazó por telemetría forense permanente:

- **Búfer circular (`VecDeque` de 64 entradas)** en `rust/hle/src/dispatcher.rs` (`DEFAULT_RING_TRACE_CAPACITY = 64`), conservando siempre las últimas 64 llamadas con `call_seq` global (1-based), slot, módulo, NID, nombre de símbolo, los 6 argumentos SysV (`RDI..R9`), valor de retorno e indicador de fallback/stub.
- **Resumen de fallbacks/stubs e histograma global** (`unimplemented_summary()` y `nid_histogram()`), expuestos vía FFI (`rust/ffi/src/lib.rs`) e impresos en `cpp/abi-sys/phase4_probes.cpp`.
- **Volcado previo a `RIP`** (`pre_rip_bytes[32]` en `cpp/abi-sys/veh_guard.{hpp,cpp}`), imprimiendo `[RIP-32..RIP)` junto a `[RIP..RIP+16)` para identificar inmediatamente la instrucción `call` previa a cualquier excepción.
- **Telemetría VFS y de hilos** añadida a `YoteiBootProbeReport` (`vfs_opens_ok`, `vfs_opens_not_found`, `vfs_writes_rejected`, `vfs_bytes_read`, `spawned_thread_requests`).

---

## 2. Resolución de las dos fronteras convergentes de AGC

### 2.1 Frontera `rip_offset=0x16cbf19` (`libSceAgc::2JtWUUiYBXs`)

Gracias a la ventana circular y a la inspección de solo lectura de `eboot.bin` (`0x16cd300..0x16cd380` y `0x16cbf00..0x16cbf60`), se determinó que la instrucción `8b 48 38` (`mov ecx, [rax+0x38]`) en `0x16cbf19` leía la tabla de propiedades interna devuelta previamente por `libSceAgc::2JtWUUiYBXs` (precedida por `libSceAgc::23LRUSvYu1M`). Al ser un stub `return 0`, dejaba `RAX=0x0`.

- **Deducción de estructura (`rust/hle/src/agc.rs`):** `hle_agc_get_property_table` aloja en `GuestAllocator` una tabla de propiedades con punteros válidos a subtablas en `+0x00..+0x18`, un bloque de entradas en `+0x30` y el contador `u32` inicializado a `0` en `+0x38`.
- **Efecto:** ambos modos (`--boot-probe` y `--boot-probe --lle-libc`) superaron limpiamente `0x16cbf19`, completaron los constructores globales (`.init_array`) y entraron en la secuencia de inicialización principal (`main()`).

### 2.2 Frontera `rip_offset=0x16b4e19` (`libSceAgc::f3dg2CSgRKY`)

Al avanzar dentro de `main()` con `--max-hle-calls 16384`, ambos modos alcanzaron la inicialización de `Agc::Toolkit` y convergieron en `rip_offset=0x16b4e19`:

- En `0x16b4272`, `eboot.bin` llama a `libSceAgc::f3dg2CSgRKY(Shader** out, const void* header, const void* code)` (`sce::Agc::createShader`).
- Posteriormente, en `0x16b4dfb..0x16b4e2d`, carga `rax = [0x6fc8b48]` y ejecuta `mov rdx, [rax+0x10]; mov ecx, [rax+0x44]` para registrar el shader mediante `sceAgcDriverRegisterResource` (`Agc::Toolkit::cs_set_uint_c`).
- **Solución (`rust/hle/src/agc.rs` y `rust/hle/src/agc_driver.rs`):** `hle_agc_create_shader` aloja un descriptor `Shader` de `256 B` alineados a 16 en `GuestAllocator` con `header` en `+0x00`, `code` en `+0x10` y tamaño `256` en `+0x44`, escribiendo el puntero en `*outShader`. Se implementó además `sceAgcDriverRegisterOwner` (`X-Nm5KLREeg`) devolviendo handles válidos.
- **Efecto:** el motor creó y registró **577 shaders internos de AGC** consecutivos sin ningún fallo de memoria.

---

## 3. VFS estrictamente solo lectura `/app0/` y subsistemas `libSce*`

### 3.1 VFS solo lectura (`rust/hle/src/vfs.rs`)

Para permitir que `eboot.bin` cargue sus archivos reales sin comprometer jamás la integridad del juego:

- Mapea `/app0/...` (y alias `/hostapp/...`) hacia `game_root_dir` (`H:\PC Ports Rooms\PS5\Ghost of Yotei\Data\`).
- Sanitiza todos los componentes de ruta rechazando escapes (`..`, prefijos absolutos) con `ENOENT`.
- Rechaza cualquier apertura con flags/modos de escritura (`O_WRONLY`, `O_RDWR`, `O_CREAT`, `O_TRUNC`, `O_APPEND`, `w`, `a`, `+`) o escritura sobre descriptores VFS con `EROFS` (`30` / `0x8002001E`), incrementando `writes_rejected`.
- Integrado tanto en `libc` (`fopen`, `fclose`, `fread`, `fwrite`, `fseek`, `ftell`, `feof`) como en `libkernel` (`sceKernelOpen`, `Close`, `Read`, `Write`, `Lseek`, `Stat`, `Fstat` y variantes POSIX `_open`/`_read`/`_close`/`_write`/`lseek`).
- Implementados `snprintf` y `sprintf` en `rust/hle/src/libc.rs` para construir rutas reales en modo HLE puro.

**Lectura real verificada en `--boot-probe --max-hle-calls 16384`:**
- `opens_ok=2`, `not_found=1`, `writes_rejected=0`, `bytes_read=5.736.808 B` (`570` `fread` reales), correspondiendo a la lectura íntegra de `cache_ps5/playgo.pgm` (`5.155.013 B`) y `ui/vshell/content_ps5/save_icon.png` (`581.795 B`).

### 3.2 Expansión de subsistemas HLE (`25` módulos, `698` NIDs / `531` handlers)

- **`libSceSysmodule` (`rust/hle/src/sysmodule.rs`):** tabla real `loaded_sysmodules: BTreeSet<u32>` (`sceSysmoduleIsLoaded` retorna `SCE_SYSMODULE_ERROR_UNLOADED` `0x805A1000` si el módulo no fue cargado previamente).
- **13 nuevos módulos en `rust/hle/src/subsystems.rs`:** `libSceCommonDialog`, `libSceUserService`, `libScePad`, `libSceSystemService`, `libScePlayGo`, `libSceAppContent`, `libSceNetCtl`, `libSceOpenPsId`, `libSceNpEntitlementAccess`, `libSceCoredump`, `libSceGameLiveStreaming`, `libSceSaveData_native`, `libSceShare`, `libSceNpGameIntent`, `libSceNpTrophy2` y `libSceNpUniversalDataSystem`.
- **`libkernel` (`rust/hle/src/kernel.rs`):** `scePthreadCreate` (registra `spawned_thread_requests` y devuelve handle válido), `sceKernelReadTsc`, `scePthreadAttrSetdetachstate`, `scePthreadCondSignal`/`Broadcast`/`Destroy`, `scePthreadCondattrInit`, `scePthreadRwlockWrlock`/`Unlock`/`Destroy`, `scePthreadGetthreadid`, `scePthreadAttrGetstackaddr`, `_nanosleep` y `sceKernelInternalMemoryGetModuleSegmentInfo`.
- Cobertura sobre imports de `sce_module/libc.prx`: **`116/116` conocidos, `102` implementados, `0` fallbacks**.

---

## 4. Comparativa de ejecución real (`--max-hle-calls 16384`)

| Métrica | `--boot-probe` (HLE puro) | `--boot-probe --lle-libc` (`libc.prx` LLE) |
| --- | --- | --- |
| Despachos HLE totales | `12.011` | `4.940` |
| Fallbacks genéricos (NIDs desconocidos) | `0` | `0` |
| Stubs `[stub0]` invocados | `6` NIDs (`7` llamadas) | `6` NIDs (`7` llamadas) |
| Accesos `FS:` emulados por `VehGuard` | `19` (`19` TCB+) | `209` (`209` TCB+) |
| `demand_commits` en `MEM_RESERVE` | `11` | `11` |
| Syscalls `0F 05` alcanzadas | `0` (trampas `36/36` armadas) | `0` (trampas `36+4` armadas) |
| `GuestAllocator` (pico / mmaps) | `269,1 MB` (`67` mmaps, `3.961` allocs) | `209,9 MB` (`67` mmaps, `842` allocs) |
| Shaders AGC creados y registrados | `577` / `577` | `577` / `577` |
| VFS `/app0/` solo lectura | `opens_ok=2`, `5.736.808 B` leídos, `writes_rejected=0` | `opens_ok=0` (pendiente mapear E/S interna de `libc.prx`) |
| Hilos solicitados (`scePthreadCreate`) | `24` | `24` |
| Parada final | `exit(1)` -> `ud2` en `offset 0x166360e` | Parada controlada por bucle `sceKernelUsleep(1000)` en `offset 0x109c3ba` (**0 crashes**) |
| Exit code de la sonda | `0` (`BOOT PROBE OK`) | `0` (`BOOT PROBE OK`) |

### Los 6 stubs `[stub0]` restantes en ambos modos

1. `libkernel::tU5e3f9gSiU` (x2)
2. `libSceAgc::BfBDZGbti7A` (x1)
3. `libSceAgc::wRbq6ZjNop4` (x1)
4. `libSceAgcDriver::MM4IZSEYytQ` (x1)
5. `libSceAgcDriver::XlNp7jzGiPo` (x1)
6. `libSceVideoOut::Nv8c-Kb+DUM` (x1)

---

## 5. Interpretación de la nueva frontera (entrada a Fase 7)

El logro principal de Fase 6 es que `eboot.bin` bajo `--lle-libc` **ya no produce ningún fallo de acceso a memoria durante toda su inicialización temprana**: completa `.init_array`, entra a `main()`, inicializa AGC (577 shaders), VideoOut, PlayGo, UserService, Pad, Trophy2, UDS, SaveData, Share y solicita la creación de **24 hilos trabajadores** (`scePthreadCreate`), entrando finalmente en un bucle de espera real (`sceKernelUsleep(1000)` en `offset 0x109c3ba`) a la espera de que los hilos trabajadores completen su trabajo inicial.

En Fase 7 el objetivo inmediato será dotar al runtime de ejecución real o cooperativa para los hilos solicitados por `scePthreadCreate` (con su propio contexto TLS/VEH), conectar los NIDs de E/S que usa `libc.prx` internamente hacia el VFS solo lectura `/app0/` y resolver el motivo del `exit(1)` en modo HLE puro (`all_shaders.xpps` / `0x166360e`).
