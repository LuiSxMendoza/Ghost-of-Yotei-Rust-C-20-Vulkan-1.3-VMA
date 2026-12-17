# Informe Técnico — Fase 9: Decodificador PM4 Type-3 RDNA2, Sonda Multi-Flip, Auditoría de Shaders y Puente Gráfico Vivo `libSceVideoOut` -> Vulkan 1.3

- **Proyecto:** `yotei-vk` (Rust + C++20 + Vulkan 1.3 + VMA, Windows x64)
- **Fecha:** 2026-12-17
- **Base de partida:** cierre de Fase 8 (`pre-v0.09`), donde `--boot-probe --lle-libc --threads` alcanzaba `flips=1`, `dcb_submits=1`, `acb_submits=2` y `606` paquetes PM4 con inspección básica de `RELEASE_MEM`/`INDIRECT_BUFFER` y sin acoplamiento vivo hacia Vulkan 1.3.
- **Barandilla:** acceso estrictamente de solo lectura sobre `H:\PC Ports Rooms\PS5\Ghost of Yotei\Data\`, `SHA-256.txt` y `.pkg` original (`writes_rejected=0`, timestamps y tamaños intactos); cachés y compilación aislados en `H:\PC Ports Rooms\PS5\Ghost of Yotei\_yotei_vk_cache\`.

---

## 1. Decodificador PM4 Type-3 y máquina de estados RDNA2 (`rust/hle/src/pm4.rs`)

Se sustituyó el recorrido simple de Fase 8 por un decodificador completo de paquetes PM4 Type-3/0/2 y una máquina de estados de cola RDNA2 (`Pm4Tracker` / `Pm4QueueState`) integrada con `libSceAgcDriver` (`rust/hle/src/agc_driver.rs`):

- **Opcodes PM4 decodificados y auditados:** `NOP` (`0x10`), `SET_BASE` (`0x11`), `COND_EXEC` (`0x22`), `DRAW_INDEX_2` (`0x27`), `CONTEXT_CONTROL` (`0x28`), `DRAW_INDEX_AUTO` (`0x2D`), `DRAW_INDIRECT` (`0x24`), `DRAW_INDEX_INDIRECT` (`0x25`), `DISPATCH_DIRECT` (`0x15`), `DISPATCH_INDIRECT` (`0x16`), `WRITE_DATA` (`0x37`), `INDIRECT_BUFFER` (`0x3F`, recursivo con protección anti-ciclos), `COPY_DATA` (`0x40`), `PFP_SYNC_ME` (`0x42`), `EVENT_WRITE` (`0x46`), `RELEASE_MEM` (`0x49`, propagando `int_sel != 0` para conteo real de interrupciones EOP), `DMA_DATA` (`0x50`, copias/rellenos sobre memoria invitada validada), `LOAD_CONTEXT_REG_INDEX` (`0x63`), `SET_CONTEXT_REG` (`0x69`), `SET_SH_REG` (`0x76`), `SET_UCONFIG_REG` (`0x79`), `SET_SH_REG_INDEX` (`0x7A`), `WAIT_REG_MEM64` (`0x93`) y `LOAD_SH_REG_INDEX` (`0x9F`).
- **Máquina de estados y reconstrucción LO/HI 64-bit:** seguimiento de registros de contexto (`CB_COLOR0_BASE`, `CB_COLOR0_INFO`, `CB_COLOR0_CLEAR_WORD0/1`) y registros de shader (`SPI_SHADER_PGM_LO/HI_*`, `COMPUTE_PGM_LO=0x2E00` con respaldo `0x2E03`), además de cruce automático de punteros de programa contra el catálogo de `1.482` shaders `sce::Agc::Shader`.
- **Ejecución segura de memoria invitada:** toda escritura de GPU labels (`RELEASE_MEM` 32/64-bit, `WRITE_DATA`, `COPY_DATA`, `DMA_DATA`) valida previamente el rango con `ensure_guest_range_writable` / `ensure_guest_range_readable`.

---

## 2. Emisores PM4 completos de `libSceAgc`, desbloqueo multi-flip y `libSceSaveData_native`

Para pasar del primer flip (`flips=1`) a un avance multi-flip determinista y limpio (`--target-flips 5` y ráfaga exploratoria de hasta `11` flips), se resolvieron tres cuellos de botella críticos (`BLK-020` y `BLK-021`):

1. **12 argumentos SysV en `jmprel_slot_bridge` (`cpp/abi-sys/phase4_probes.cpp`) y 25 emisores/parcheadores PM4 (`rust/hle/src/agc.rs`):**
   - Se amplió el puente `JMPREL` para trasladar `6` registros (`rdi..r9`) + `6` slots de pila SysV (`12` argumentos totales) hasta `HleDispatcher`.
   - Se implementaron los 25 emisores/parcheadores activos de `libSceAgc` (`LOAD_SH_REG_INDEX`, `LOAD_CONTEXT_REG_INDEX`, `SET_SH_REG`, `SET_SH_REG_INDEX`, `SET_BASE`, `WAIT_REG_MEM64`, `WRITE_DATA`, `PFP_SYNC_ME`, `DMA_DATA`, `COND_EXEC`, `DISPATCH_*`, `DRAW_*`, parcheo de contadores de registros y propagación de `int_sel`/`int_ctxid` en `wr23dPKyWc0`), eliminando el `100%` de los `stub0` activos de `libSceAgc`.
2. **Sincronización EOP exacta y `ThreadJoin` (`rust/hle/src/sync.rs`, `rust/hle/src/kernel.rs`, `rust/hle/src/agc_driver.rs`):**
   - `GuestEqueue` migró de bandera booleana a contador acumulado `pending_triggers: u64`, evitando que ráfagas de eventos `EVFILT_GRAPHICS_CORE` se colapsaran y dejaran dormido al hilo `ProxySetSync` tras el flip #2.
   - `libSceAgcDriver::process_pm4_submit` dispara `EVFILT_GRAPHICS_CORE` exclusivamente según `Pm4SubmitSummary.eop_interrupts` (`RELEASE_MEM` con `int_sel != 0`, o `1` defensivo si `pm4_packets == 0`), sin disparar EOP artificialmente en `SetFlip`.
   - Se corrigió la comprobación de código de retorno `rc == 0` en `PendingBlockingOp::ThreadJoin` y `hle_pthread_create` conforme a la convención C de `GuestThreadManager` (`joined_hle=1` real verificado).
3. **`libSceSaveData_native` y parada cooperativa `--target-flips` (`rust/hle/src/subsystems.rs`, `rust/hle/src/dispatcher.rs`):**
   - Se añadieron los `14` NIDs de `libSceSaveData_native` (subiendo el catálogo global a **836 NIDs registrados / 747 handlers implementados**).
   - Se incorporó `target_flips` en `HleDispatcher` para detener cooperativamente la ejecución al alcanzar el objetivo exacto de flips con `exit code 0`.

---

## 3. Inspección de framebuffers de `libSceVideoOut` y auditoría de shaders en `yotei-shader-lifter`

- **Commit bajo demanda para inspección de framebuffers (`rust/hle/src/guest_heap.rs`, `rust/hle/src/video_out.rs`):** `ensure_guest_range_readable_commit_rw` compromete páginas `MEM_RESERVE` privadas `PAGE_READWRITE` al inspeccionar o copiar el último buffer presentado en `libSceVideoOut` (`VideoOutFramebufferSnapshot` + `copy_last_frame_to_rgba8`).
  - En `flip #5`: `buf_idx=2`, `addr=0x5005160000`, `3840x2160`, `pitch=3840`, `fmt=0x22000000`, `tiling=0`, **`readable=si`**, `nonzero=no (0/262144 B)`, `fnv64=0x9c735bed0a722325`.
  - Este hallazgo confirma que en los primeros 5 flips el motor ejecuta infraestructura de colas, DMA/estado (`LOAD_CONTEXT_REG_INDEX=390`, `LOAD_SH_REG_INDEX=320`, `RELEASE_MEM=262`, `WRITE_DATA=193`, `DMA_COPY=32`, `PS=0x6600`) pero todavía no emite `DRAW_*` ni `DISPATCH_*` que rellenen el color target (`DRAWS=0`, `DISPATCHES=0`).
- **Auditoría de shaders reales (`yotei_runtime_audit_captured_shaders` en `rust/ffi/src/lib.rs`):**
  - Catálogo capturado en arranque: **`1.482` shaders** (`1.482/1.482` con cabecera AGC `"1234"`; distribución de etapas: `s0=878`, `s1=303`, `s2=289`, `s5=6`, `s7=6`).
  - Muestra auditada con `yotei-shader-lifter`: **`256/256` legibles y levantados con éxito a SPIR-V 1.6**.
  - Cobertura ISA RDNA2 real sobre el binario del juego: **`155.169 / 164.487` instrucciones decodificadas (`94.3%`)** (`VOP=101.596`, `SOP=36.811`, `SOPP=15.239`, `MEM/IMG/DS/FLAT=6.976`, `SMEM=1.370`, `VINTRP=180`, `EXP=153`; `9.318` desconocidas pendientes de ampliar en fases futuras).

---

## 4. Puente gráfico vivo `libSceVideoOut` + PM4 -> Ventana Win32 Vulkan 1.3 (`--boot-window`)

Se implementó el puente completo de presentación en tiempo real manteniendo intactos `--window` y el smoke test:

- **`Win32Window::set_title` (`cpp/gpu-vk/win32_window.{hpp,cpp}`):** actualización dinámica del título con flips, paquetes PM4, draws/dispatches, resolución/estado del framebuffer (`[LIVE]`/`[CLEAR]`/`[UNREAD]`) y frames Vulkan.
- **`VkSwapchain::render_guest_frame` (`cpp/gpu-vk/vk_swapchain.{hpp,cpp}`):**
  - Solicita `VK_IMAGE_USAGE_TRANSFER_DST_BIT` (acotado a `VkSwapchainConfig::enable_transfer_dst` tras verificar `VK_FORMAT_FEATURE_BLIT_SRC/DST` y filtrado lineal).
  - Ruta 1 (framebuffer con píxeles no nulos): copia a staging VMA con `vmaFlushAllocation(..., VK_WHOLE_SIZE)`, transferencia a textura `VK_FORMAT_R8G8B8A8_UNORM` y `vkCmdBlitImage` lineal al swapchain con barreras `synchronization2`.
  - Ruta 2 (framebuffer aún en ceros): `Dynamic Rendering` con color clear capturado de PM4 (o fase viva de flip) + overlay del pipeline RDNA2 levantado.
- **Acoplamiento multihilo (`cpp/abi-sys/phase4_probes.{hpp,cpp}`, `cpp/main.cpp`):** `BootWindowHooks` ejecuta `e_entry` (`--lle-libc --threads`) en un hilo Win32 dedicado bajo `VehGuard` mientras el hilo principal bombea `Win32Window::poll_events()`, consulta `yotei_runtime_video_out_snapshot` / `yotei_runtime_copy_last_frame_rgba8` / `yotei_runtime_pm4_report` y presenta en Vulkan 1.3, cerrando cooperativamente con `yotei_runtime_request_stop` + `shutdown_and_join_all`.
- **Nuevas banderas CLI:** `--boot-window`, `--boot-window-smoke`, `--max-flips` y `--target-flips`.

---

## 5. Comparativa Fase 8 vs Fase 9 y puertas verificadas

| Métrica | Cierre Fase 8 (`pre-v0.09`) | Cierre Fase 9 (`--target-flips 5`) | Cierre Fase 9 (`--boot-window-smoke`) |
| --- | --- | --- | --- |
| Catálogo HLE (`NIDs` / `handlers`) | `823` / `709` | **`836` / `747`** | **`836` / `747`** |
| Tests `cargo test --workspace` | `47/47` | **`53/53`** | **`53/53`** |
| Despachos HLE / NIDs únicos | `31.330` / `221` | **`38.314` / `226`** | **`~38.000+` / `227`** |
| Fallbacks genéricos / stubs activos | `0` / `20` `stub0` | **`0` / `1` (`tU5e3f9gSiU x2`)** | **`0` / `1` (`tU5e3f9gSiU x2`)** |
| Hilos Win32 reales (`fallos` / `joined_hle`) | `33` (`0` / `0`) | **`34` (`0` / `1`)** | **`34` (`0` / `1`)** |
| `libSceVideoOut` (`flips` / FB) | `1` (`3840x2160`) | **`5` (`3840x2160`, `readable=si`)** | **`5` (`3840x2160`, `readable=si`)** |
| `AGC` (`dcb` / `acb` / `pm4_pkts`) | `1` / `2` / `606` | **`4` / `5` / `3.782` (`13` opcodes)** | **`4` / `5` / `3.780` (`13` opcodes)** |
| `VFS` (`/app0/` solo lectura) | `26.906.034 B` (`0` writes) | **`28.379.298 B` (`0` writes)** | **`28.379.298 B` (`0` writes)** |
| Auditoría shaders (`lifted_ok` / ISA) | — | **`256/256` (`94.3%` ISA)** | **`256/256` (`94.3%` ISA)** |
| Presentación Vulkan (`frames` / `validation`) | — | Headless (`BOOT PROBE OK`) | **`838` frames / `0` warnings (`BOOT WINDOW OK`)** |

### Exploración extendida (`--target-flips 12`) y frontera para Fase 10
En ráfaga extendida (`probe_f9_12flips.log`), el runtime sostuvo hasta **`flips=11`** y **`10.154` paquetes PM4**, revelando los siguientes 5 NIDs invocados por el motor al entrar en la secuencia de vídeo/intro: `libSceSystemService::3RQ5aQfnstU` y 4 NIDs de `libSceVideodec2` (`CNNRoRYd8XI`, `RnDibcGCPKw`, `eD+X2SmxUt4`, `qqMCwlULR+E`).

### Puertas de calidad verificadas
- `cargo test --workspace`: **53/53 tests pasando** (`8` en `yotei-ffi`, `21` en `yotei-hle`, `16` en `yotei-loader`, `8` en `yotei-shader-lifter`).
- `scripts\build.cmd --run` (con `VK_LOADER_LAYERS_DISABLE=VK_LAYER_RTSS`): compilación limpia, **3 frames Vulkan 1.3**, `pipelines.vkcache` (`22.088 B`), **SMOKE TEST OK**, exit code `0`, **0 warnings de `VK_LAYER_KHRONOS_validation`**.
- `build\yotei_vk.exe --boot-probe`: **BOOT PROBE OK**, exit code `0`.
- `build\yotei_vk.exe --boot-probe --lle-libc --threads --target-flips 5 --timeout-ms 12000 --max-hle-calls 500000`: **BOOT PROBE OK**, exit code `0`, `flips=5`, `pm4_pkts=3782`, `fallos=0`.
- `build\yotei_vk.exe --boot-window-smoke` (con `VK_LOADER_LAYERS_DISABLE=VK_LAYER_RTSS`): **BOOT WINDOW OK**, exit code `0`, `flips=5`, `838` frames Vulkan presentados, **0 warnings de `VK_LAYER_KHRONOS_validation`**.
