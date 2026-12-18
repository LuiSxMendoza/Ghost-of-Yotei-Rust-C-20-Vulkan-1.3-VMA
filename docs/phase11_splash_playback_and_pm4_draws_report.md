# Informe Técnico — Fase 11: Reproducción Continua del Splash (`Videodec2`) y Primeros `DRAW_*`/`DISPATCH_*` PM4 RDNA2/Oberon en Vulkan 1.3

**Fecha:** 2026-12-18  
**Estado:** Completada (pendiente de aprobación para corte `pre-v0.12`)  
**Entorno:** Windows 11 x64 (`10.0.26100`), RTX 3070 Ti (`Vulkan 1.4`), MSVC 19.52, Rust `1.93.0`, Vulkan SDK `1.4.363`.

---

## 1. Resumen ejecutivo

Al cierre de Fase 10, `yotei-vk` decodificaba los primeros 10 cuadros H.264 de `/app0/movies/cutscene/v_splash_america.bsf`, pero `MovieDecoder` se detenía en un techo duro de `10` cuadros y los `33.958` paquetes PM4 registrados mostraban `DRAWS=0` y `DISPATCHES=0`.

En **Fase 11** se resolvieron ambos cuellos de botella de raíz (`BLK-026`..`BLK-031`), desbloqueando:

1. **Reproducción continua de vídeo H.264 sincronizada con SCREAM/AudioOut2/AJM/APR:** `Videodec2` supera el techo anterior y alcanza **`frames_decoded=26`** (`decode_calls=28`, `aus=28`, `1920x1080`, `fnv64=0xc1ed3fa1a4d187a8`) en Debug de 15 s con reloj de audio activo (`AudioOut2: pushes=419, advances=419`) y `0` fallos en 35 hilos Win32.
2. **Auditoría completa de 19 opcodes PM4 RDNA2/Oberon y captura de draws/dispatches reales:** **`20.668` paquetes PM4** con **`DRAWS=261 (sh_match=261)`**, **`DISPATCHES=1.396 (sh_match=1.396)`**, render target reconstruido **`CB0=0x5056b90000 (3840x2160)`**, `VS=0x80003f9b00`, `PS=0x8000416a00` y `CS=0x142c7acad00`.
3. **Puente Vulkan 1.3 para `DRAW_*`/`DISPATCH_*` reales (`--boot-window-smoke`):** `1.647` frames Vulkan presentados (`guest_blits=209`, **`pm4_draws_vk=8`**, **`pm4_dispatches_vk=32`**) preservando la prioridad `[LIVE] > [VIDEO] > [CLEAR]`, la pausa interactiva `[PAUSED - ESC/X]` y **`validation_msgs=0`**.

---

## 2. Bloqueos diagnosticados y resueltos (`BLK-026` .. `BLK-031`)

| ID | Subsistemas | Causa raíz | Solución aplicada |
| --- | --- | --- | --- |
| `BLK-026` | `AudioOut2`, `DirectMemory`, `Acm` | `sceAudioOut2ContextQueryMemory` pisaba 16 B en pila (esperaba 8 B); `MapNamedDirectMemory` alineaba a 64 KiB en vez de 2 MiB; `NCA::PumpThread` no arrancaba. | Escritura exacta de 8 B en `audio_out2.rs`, alineación hasta 2 MiB en `kernel.rs` y reloj real 48 kHz / 256 muestras con `CreateWaitableTimerExW`. |
| `BLK-027` | `libSceAgc`, `pm4.rs`, `guest_threads.cpp` | `CommandBuffer` no invocaba callback SysV `outOfSpace` al llenarse el chunk; opcodes `0x63` (`LOAD_SH_REG_INDEX`) y `0x9F` (`LOAD_CONTEXT_REG_INDEX`) estaban intercambiados y faltaba `0x64` (`LOAD_UCONFIG_REG_INDEX`). | `PendingBlockingOp::AgcExpandAndEmit` fuera de `Mutex<HleDispatcher>`, corrección de `0x63`/`0x64`/`0x9F` y parcheadores `6lNcCp+fxi4`/`vRoArM9zaIk`. |
| `BLK-028` | `pm4.rs`, `veh_guard.cpp`, `guest_threads.cpp`, `mft_video_decoder.cpp`, `sync.rs` | Offsets Oberon (`CB0=0xA04B`) ausentes; riesgo de deadlock en `SuspendThread` y UAF al cerrar workers no unidos; DPB de 38 AUs en MFT; contención global en `Mutex<HleDispatcher>`. | Offsets Oberon prioritarios, copia en pila antes de `SuspendThread` + liberación condicional `joined[i]`, `CODECAPI_AVLowLatencyMode` + `NO_PTS` en MFT (DPB=2 AUs) y fast-path lock-free (`mutexes: RwLock` + `try_fast_path_concurrent`). |
| `BLK-029` | `libSceAjm` (`ajm.rs`) | 17 NIDs de `libSceAjm` en `stub_return_zero` y `sceAjmInstanceCreate` (`AxoDrINp4J8`) devolviendo handle en `RAX` en lugar de escribir `*pInstance`. | Nuevo módulo `rust/hle/src/ajm.rs` con los 17 NIDs reales, parser ATRAC9 y sideband/PCM S16LE. |
| `BLK-030` | `libkernel` AIO + `libSceAmpr` (`vfs.rs`, `ampr.rs`, `kernel.rs`) | Anillo APR de SCREAM bloqueado (`vidx=-1`, `play_t=0`) por AIO en stub y falta de marcadores de 64 bits en `sceAmprCommandBufferWriteAddress_04_00` (`j0+3uJMxYJY`). | Implementados `HgX7+AORI58`/`2pOuoWoCxdk`/`5TgME6AYty4` sobre `ReadOnlyVfs::pread` y cola ordenada `Vec<AprCmd>` (`Read` + `WriteU64` con `AtomicU64::store(..., Release)`). |
| `BLK-031` | Escáner `syscall` (`rust/ffi/src/lib.rs`) + `libSceAjm` (`ajm.rs`) | Falsos positivos `0F 05` en `.text` parcheaban `e8 84 0f 05 00` (`call 0x313550`) en `call 0xbcf250` (`#UD` en `ScreamWorker1`); `AjmInstanceCreate` ignoraba `numChannels = flags & 0x7F` (`12` ch), agotando nodos de 64 B del ring PCM (`AV` en `ScreamWorker2`). | Filtro canónico `mov r10, rcx; syscall` (`49 89 CA 0F 05` / `4C 8B D1 0F 05`) en `yotei_runtime_collect_syscall_sites`, y `channels = flags & 0x7F` + alineación a 32 muestras (64 B) en `ajm.rs`. |

---

## 3. Auditoría completa de opcodes PM4 RDNA2/Oberon

En `build\yotei_vk.exe --boot-probe --lle-libc --threads --max-hle-calls 0 --timeout-ms 15000 --target-flips 30` (Debug) se decodificaron **`20.668` paquetes PM4** distribuidos en **19 opcodes únicos**:

| Opcode | Nombre PM4 | Conteo |
| --- | --- | ---: |
| `0x76` | `SET_SH_REG` | 7.083 |
| `0x46` | `EVENT_WRITE` | 2.923 |
| `0x58` | `ACQUIRE_MEM` | 1.906 |
| `0x10` | `NOP` | 1.459 |
| `0x15` | `DISPATCH_DIRECT` | 1.175 |
| `0x63` | `LOAD_SH_REG_INDEX` | 1.093 |
| `0x49` | `RELEASE_MEM` | 837 |
| `0x9F` | `LOAD_CONTEXT_REG_INDEX` | 822 |
| `0x93` | `WAIT_REG_MEM64` | 771 |
| `0x3F` | `INDIRECT_BUFFER` | 672 |
| `0x37` | `WRITE_DATA` | 507 |
| `0x64` | `LOAD_UCONFIG_REG_INDEX` | 271 |
| `0x2D` | `DRAW_INDEX_AUTO` | 261 |
| `0x50` | `DMA_DATA` (`59` fill + `171` copy) | 230 |
| `0x16` | `DISPATCH_INDIRECT` | 221 |
| `0x42` | `PFP_SYNC_ME` | 210 |
| `0x11` | `SET_BASE` | 200 |
| `0x7A` | `SET_SH_REG_INDEX` | 20 |
| `0x22` | `COND_EXEC` | 7 |

El estado GPU reconstruido confirma **`CB0=0x5056b90000 (3840x2160)`**, `VS=0x80003f9b00`, `PS=0x8000416a00`, `CS=0x142c7acad00`, con **100% de cruce de shaders** (`DRAWS=261/261`, `DISPATCHES=1396/1396`).

---

## 4. Puente Vulkan 1.3 para `DRAW_*` y `DISPATCH_*`

- **FFI (`rust/ffi/src/lib.rs`):** expuestos `YoteiPm4DrawEvent`, `YoteiPm4DispatchEvent`, `yotei_runtime_pm4_last_draw` y `yotei_runtime_pm4_last_dispatch`.
- **Pipeline RDNA2 (`cpp/gpu-vk/vk_lifted_pipeline.{hpp,cpp}`):** añadido `initialize_compute_from_rdna2` en la etapa `LoadingScreen` para retener un `VkPipeline` de cómputo RDNA2->SPIR-V 1.6.
- **Swapchain y bucle vivo (`cpp/gpu-vk/vk_swapchain.{hpp,cpp}`, `cpp/main.cpp`):** `render_guest_frame` despacha `vkCmdDispatch` ante nuevos `DISPATCH_*` PM4 y registra `pm4_draws_vk` en los pases Dynamic Rendering cuando hay `DRAW_*`, manteniendo la prioridad visual `[LIVE] > [VIDEO] > [CLEAR]`, la pausa `[PAUSED - ESC/X]` y `validation_msgs=0`.

---

## 5. Resultados de verificación (Debug)

| Puerta | Comando | Resultado |
| --- | --- | --- |
| Tests unitarios | `cargo test --workspace` | **58/58 OK** (`8` ffi, `26` hle incl. 3 nuevos de Fase 11, `16` loader, `8` shader-lifter), exit code `0` |
| Build + Smoke | `scripts\build.cmd --run` (`VK_LOADER_LAYERS_DISABLE=~implicit~`) | Compilación limpia, autotests ABI/TLS/DTV/VEH/SYSVEC/MT OK, `3` frames RDNA2, `SMOKE TEST OK`, `validation_msgs=0`, exit code `0` |
| Boot Probe básico | `build\yotei_vk.exe --boot-probe` | Parada controlada en `offset=0x169062e`, `Fallbacks=0`, `BOOT PROBE OK`, exit code `0` |
| Boot Probe MT | `build\yotei_vk.exe --boot-probe --lle-libc --threads --max-hle-calls 0 --timeout-ms 15000 --target-flips 30` | `total_global=388.752`, `fallbacks=0`, `35` hilos (`fallos=0`), `VFS=14` archivos / `53.538.082 B` (`writes_rejected=0`), `flips=10`, `DRAWS=261`, `DISPATCHES=1.396`, **`frames_decoded=26`**, `AudioOut2 pushes=419`, `BOOT PROBE OK`, exit code `0` |
| Ventana Vulkan 1.3 | `build\yotei_vk.exe --boot-window-smoke --lle-libc --threads --max-hle-calls 0 --timeout-ms 15000 --target-flips 20` | `flips=9`, `DRAWS=245`, `DISPATCHES=1.379`, `frames_decoded=10`, `Vulkan frames=1.647` (`guest_blits=209`, `pm4_draws_vk=8`, `pm4_dispatches_vk=32`), **`validation_msgs=0`**, `BOOT WINDOW OK`, exit code `0` |

---

## 6. Garantía de integridad de archivos del juego

Todas las lecturas sobre `H:\PC Ports Rooms\PS5\Ghost of Yotei\Data\` se efectuaron en modo estrictamente solo lectura (`writes_rejected=0`). Todas las cachés y archivos temporales permanecen aislados en `H:\PC Ports Rooms\PS5\Ghost of Yotei\_yotei_vk_cache\`.
