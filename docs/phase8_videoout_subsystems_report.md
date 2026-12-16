# Informe Técnico — Fase 8: `libSceVideoOut`, Subsistemas con Estado (`AudioOut2`/`Rtc`/`Net`/`Acm`/`Ajm`), Resolución de `0x16c2884` y Primer Frame GPU + Flip AGC

- **Proyecto:** `yotei-vk` (Rust + C++20 + Vulkan 1.3 + VMA, Windows x64)
- **Fecha:** 2026-12-16
- **Base de partida:** cierre de Fase 7 (`pre-v0.08`), donde `--boot-probe --lle-libc --threads` detenía su ejecución en `offset=0x16c2884` (`R9=0xffffffff`) con `12.014` despachos, `0` submits GPU y `0` flips.
- **Barandilla:** acceso estrictamente de solo lectura sobre `H:\PC Ports Rooms\PS5\Ghost of Yotei\Data\`, `SHA-256.txt` y `.pkg` original (`writes_rejected=0`); cachés y compilación aislados en `H:\PC Ports Rooms\PS5\Ghost of Yotei\_yotei_vk_cache\`.

---

## 1. Diagnóstico y superación de fronteras de arranque

Durante la Fase 8 se superaron de forma progresiva **cuatro bloques críticos** (`BLK-016` a `BLK-019`) que bloqueaban la inicialización de gráficos, audio y el primer envío de comandos GPU:

### 1.1 Causa raíz y resolución de `offset=0x16c2884` (`R9=0xffffffff`) y `sce::Agc::Shader` (`BLK-016`)
- **Tabla de propiedades `libSceAgc::2JtWUUiYBXs` (`rust/hle/src/agc.rs`):** en Fase 6/7 devolvía `entry_count=0`, provocando que el inicializador de `eboot.bin` (`0x16cbf10..0x16cd2d0`) llenara los globales de registros AGC con el centinela `-1` (`0xffffffff`). Al invocar `StateBuffer::setState` (`0x16c2800`), la instrucción `mov r10d, [rdi + r9*4]` en `0x16c2884` leía `rdi - 4` generando Access Violation.
  - **Solución:** se poblaron los **51 hashes reales** (`AGC_CONFIG_HASHES`) con sus bloques exactos de `8`, `16`, `32` y `136` bytes en `GuestAllocator`, asignando `m_offset` acotados en `1..=60` y `m_data = 0`.
- **Layout completo de `sce::Agc::Shader` (`f3dg2CSgRKY`):** se amplió la estructura a **512 bytes** con sub-bloques válidos en `+0x08` (`m_specials`), `+0x28` (`m_stage_info`) y tabla `+0x180..+0x1c0` (`m_specials_meta`) inicializada con `0xff` (centinela ausente `0xffff`), resolviendo los AVs en `0x16c9c63` y `0x16bd0a6`.
- **Propagación de `m_stage` y constructores de registros (`BLK-018`):** `hle_agc_create_shader` valida con `ensure_guest_range_readable` la cabecera AGC real (`magic = "1234"`) para copiar `m_codeSize` (`+0x44`) y `m_stage` (`+0x5a`: `0=CS`, `1=VS/GS`, `2=PS`, `3=GS`), eliminando el AV en `caller_offset=0xa74fd4`. Asimismo, `dbOlWdppb4o` (32 registros) y `D9sr1xGUriE` (2 + 3 registros) inicializan de forma segura los arrays `sce::Agc::Register` en pila.

### 1.2 Pila principal de 4 MiB y blindaje `VehGuard` (`BLK-018`)
- `eboot.bin` en `offset=0xb50714` reserva un marco de pila de `~384 KiB` (`RBP - RSP = 0x5fb20`), desbordando la pila dedicada anterior de `256 KiB` (`kGuestStackPages=64`). Se amplió `kGuestStackPages` a `1024` (**4 MiB**) en `cpp/abi-sys/phase4_probes.cpp`.
- En `cpp/abi-sys/veh_guard.cpp`, `try_emulate_fs_instruction` valida ahora la legibilidad de `ctx->Rip` con `is_range_readable` antes de decodificar instrucciones, evitando excepciones anidadas dentro del VEH.

### 1.3 Emisión real de paquetes PM4, encadenado DCB y completado de GPU labels (`BLK-017`, `BLK-019`)
- **`libSceAgc` (`rust/hle/src/agc.rs`):** implementación de emisión real sobre `sce::Agc::CommandBuffer` (`[+0x00 begin, +0x08 end, +0x10 curr, +0x18 limit]`):
  - `eZ4+17OQz4Q`, `wr23dPKyWc0` e `i1jyy49AjXU`: paquetes PM4 Type-3 `RELEASE_MEM` (`IT_OPCODE = 0x49`, 8 dwords) con escritura de respaldo de GPU label cuando el `CommandBuffer` aún no tiene chunk asignado tras reset (`0xb32d60`).
  - `VEGu4dixjUg` (`getChainPacketSize = 16 B`), `e1DFTg+Sd8U` y `xSAR0LTcRKM`: paquetes `INDIRECT_BUFFER` (`IT_OPCODE = 0x3F`, 4 dwords) para encadenar los chunks del DCB/ACB.
  - `KT-hTp-Ch14`, `cFazmnXpJOE`, `57labkp+rSQ`, `aJf+j5yntiU`: paquetes `NOP` (`0x10`) de sincronización.
  - `YUeqkyT7mEQ` (`sce::Agc::Core::setFlip`): registra el flip en `VideoOutState` y dispara eventos `EVFILT_DISPLAY` en cualquier `GuestEqueue` suscrita.
- **`libSceAgcDriver` (`rust/hle/src/agc_driver.rs`):** `SubmitDcb` (`UglJIZjGssM` / `AhGvpITrf4M`) y `SubmitAcb` (`gSRnr79F8tQ`) decodifican el descriptor `{ u64 cmd_ptr, u32 size_dwords, u8 flag }`, recorren recursivamente los `INDIRECT_BUFFER` (profundidad hasta `128`, con conjunto `visited` anti-ciclos), completan los GPU labels de `RELEASE_MEM` (32 y 64 bits) y señalan `EVFILT_GRAPHICS_CORE` (`-14`) en `GuestEqueue` fuera del lock.

---

## 2. Subsistemas PS5 implementados con estado real

La cobertura HLE se amplió de `727` NIDs (`577` handlers) a **823 NIDs registrados (709 handlers implementados)**, con validación previa de memoria invitada (`ensure_guest_range_writable` / `ensure_guest_range_readable`) y cero locks retenidos durante esperas:

| Subsistema | Archivo | Cobertura y comportamiento |
| --- | --- | --- |
| `libSceVideoOut` + `VrrStatus` | `rust/hle/src/video_out.rs` | 15 + 2 NIDs. `VideoOutState` stateful con puertos (`sceVideoOutOpen`), sets de framebuffers (`sceVideoOutRegisterBuffers2` / `SetBufferAttribute2` / `UnregisterBuffers`), `ConfigureOutput`/`GetOutputStatus`, `GetFlipStatus` (64 B), `IsFlipPending == 0`, `SubmitFlip` y eventos `EVFILT_DISPLAY` (`-15`) en `GuestEqueue`. |
| `libSceAudioOut2` | `rust/hle/src/audio_out2.rs` | 18 NIDs con firmas PS5 verificadas: handles `u64` en `args[3]` (`ContextCreate`), `args[1]` (`UserCreate`), `args[2]` (`PortCreate`), layout real de `SceAudioOut2PortState` (`output=1, channel=2, volume=100, flag=0`) y `sceAudioOut2ContextGetQueueLevel` (`*rsi=0, *rdx=1`). |
| `libSceRtc` | `rust/hle/src/rtc.rs` | 8 NIDs con reloj real UTC (`SceRtcTick` en microsegundos desde `0001-01-01`), conversiones gregorianas exactas (`SetTick`/`GetTick`/`SetTime_t`), `TickAddDays` y UTC <-> local. |
| Red, Update, Audio Codec y PSN | `rust/hle/src/subsystems.rs` | `libSceNet` (25 NIDs en modo offline determinista con `sceNetErrnoLoc` en `GuestAllocator`, `htons`, `inet_pton`/`ntop`, MAC), `libSceNetCtl`, `libSceGameUpdate` (4 NIDs), `libSceAcm` (5 NIDs), `libSceAjm` (17 NIDs), `libSceHttp`/`Http2`/`Ssl`, `libSceNpManager`/`NpSessionSignaling`, `libSceVoiceQoS`. |
| `GuestEqueue` GPU/Display | `rust/hle/src/sync.rs` | Soporte de filtros `EVFILT_GRAPHICS_CORE (-14)` y `EVFILT_DISPLAY (-15)` integrados con `libSceAgcDriver` y `libSceVideoOut`. |

---

## 3. Telemetría FFI y resultados verificados en `--boot-probe`

Se extendió `YoteiBootProbeReport` (`rust/ffi/src/lib.rs`) y la salida de `--boot-probe` (`cpp/abi-sys/phase4_probes.cpp`) con métricas en vivo de `VideoOut`, `AGC/AgcDriver`, `AudioOut2`, lista única etiquetada de archivos abiertos en `VFS/APR` (`[SHADER]`, `[AUDIO]`, `[UI]`, `[VIDEO]`) y captura de `RBP` / `Caller [RBP+8]` en `VehGuard`.

### Comparativa Fase 7 vs Fase 8 (`--boot-probe --lle-libc --threads`)

| Métrica | Cierre Fase 7 (`pre-v0.08`) | Cierre Fase 8 (`--max-hle-calls 32768 --timeout-ms 5000`) |
| --- | --- | --- |
| Hilos reales activos | 34 (`main` + 33 workers, `fallos=0`) | **34 (`main` + 33 workers, `fallos=0`, 0 en spin-wait)** |
| Despachos HLE totales | `12.014` (`163` NIDs únicos) | **`31.330` (`221` NIDs únicos)** |
| Fallbacks genéricos | `39` | **`0` (solo 20 `stub0` conocidos de `libSceAgc`/`libkernel`)** |
| `libSceVideoOut` | No alcanzado | **`ports=1`, `reg_calls=4`, `buffers=8`, `flips=1`, `last_fb=3840x2160`** |
| `libSceAgc` / `AgcDriver` | `config=0`, `shaders=1.482`, `submits=0` | **`config=51`, `shaders=1.482`, `dcb_submits=1`, `acb_submits=2`, `cmd_bytes=448`, `pm4_pkts=606`, `suspend_pts=5`** |
| `libSceAudioOut2` | Polling bloqueado | **`contexts=1`, `ports=1` (desbloqueado)** |
| `VFS/APR` (`/app0/` solo lectura) | 14 opens / `26.905.706 B` | **15 opens (`12` únicos) / `26.906.034 B` (`writes_rejected=0`)** |
| Frontera de parada | AV en `offset=0x16c2884` (`R9=0xffffffff`) | **Parada cooperativa limpia (`--timeout-ms`) en `offset=0xe245b2` (`caller_offset=0xec76fa`), tras completar el 1.er frame y el 1.er flip** |

### Archivos únicos abiertos en `/app0/` (solo lectura)
- Shaders: `/app0/cache_ps5/all_shaders.xpps`, `/app0/cache_ps5/all_shaders.texmeshman`
- Texto y assets base: `/app0/cache_ps5/lang_english_text.xpps`, `/app0/cache_ps5/pulse.sprig.xpps`, `/app0/cache_ps5/pulse.sprig.texmeshman`, `/app0/cache_ps5/bitmaps/fxt_or_023_snowflakes.psd.0.sps`, `/app0/cache_ps5/bitmaps/fxt_or_029_bloodstring.msac.d.0.sps`
- Audio: `/app0/cache_ps5/lang_english_audio.xpps`, `/app0/sounds/scream/_generated/group_mix.gmx`, `/app0/sounds/scream/_generated/distance_model.dml`, `/app0/sounds/scream/_generated/buss_config.bus`, `/app0/cache_ps5/init_sound.sprig.xpps`

---

## 4. Puertas de calidad verificadas

- `cargo test --workspace`: **47/47 tests pasando** (incluyendo 4 nuevos tests Fase 8 en `yotei-hle`: ciclo `libSceVideoOut` + `EVFILT_DISPLAY`, `libSceRtc` UTC, `libSceAudioOut2` handles `u64`/estado y regresión `0x16c2884` + `Shader` + cadena PM4 `INDIRECT_BUFFER` -> `RELEASE_MEM` -> `SubmitDcb` + `setFlip`).
- `scripts\build.cmd --run`: compilación limpia, **SMOKE TEST OK**, 3 frames Vulkan 1.3 con dibujo RDNA2, exit code `0`, **0 warnings/errores de `VK_LAYER_KHRONOS_validation`**.
- `build\yotei_vk.exe --boot-probe`: **BOOT PROBE OK**, exit code `0`.
- `build\yotei_vk.exe --boot-probe --lle-libc --threads --max-hle-calls 32768 --timeout-ms 5000`: **BOOT PROBE OK**, exit code `0`, `fallos=0`, `flips=1`, `pm4_pkts=606`.
