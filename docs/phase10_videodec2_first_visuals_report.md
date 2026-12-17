# Fase 10 — `libSceVideodec2`, Decodificación Real H.264/MFT y Primeros Visuales `[VIDEO]` en Vulkan 1.3

> **Fecha:** 2026-12-17 · **Estado:** Completada localmente (pendiente de aprobación para corte/push según `AGENTS.md` §5).
> **Barandilla de solo lectura:** `H:\PC Ports Rooms\PS5\Ghost of Yotei\Data\` (`eboot.bin`, `.prx`/`.sprx`, `v_splash_america.bsf`, `SHA-256.txt`, `.pkg`) intactos (`writes_rejected=0`).

---

## 1. Objetivo y punto de partida

Al cierre de la Fase 9 (`pre-v0.10`), las sondas multi-flip llegaban hasta `flip #11` (`10.154` paquetes PM4, `DRAWS=0`, `DISPATCHES=0`) donde el arranque entraba en la secuencia de vídeo de introducción e invocaba `libSceSystemService::3RQ5aQfnstU` y `libSceVideodec2` (`CNNRoRYd8XI`, `RnDibcGCPKw`, `eD+X2SmxUt4`, `qqMCwlULR+E`).

En Fase 10 se implementaron:

1. **Resolución de `libSceSystemService::3RQ5aQfnstU` (`rust/hle/src/subsystems.rs`):** verificado por desensamblado de `eboot.bin` (`0x14757c2..0x1475884`, `PT_LOAD[0]` en offset `0xC670`) que espera un puntero `bool *out_skip_splash`; devolver `0` entra en `0x1475846` y abre `/app0/movies/cutscene/v_splash_america.bsf` en el hilo `MovieDecoder`.
2. **Emulación completa de `libSceVideodec2` (9/9 NIDs, `rust/hle/src/videodec2.rs`):**
   - NIDs verificados por SHA-1 contra el binario:
     - `RnDibcGCPKw` (`sceVideodec2QueryComputeMemoryInfo`)
     - `eD+X2SmxUt4` (`sceVideodec2AllocateComputeQueue`)
     - `UvtA3FAiF4Y` (`sceVideodec2ReleaseComputeQueue`)
     - `qqMCwlULR+E` (`sceVideodec2QueryDecoderMemoryInfo`)
     - `CNNRoRYd8XI` (`sceVideodec2CreateDecoder`)
     - `jwImxXRGSKA` (`sceVideodec2DeleteDecoder`)
     - `wJXikG6QFN8` (`sceVideodec2Reset`)
     - `852F5+q6+iM` (`sceVideodec2Decode`)
     - `l1hXwscLuCY` (`sceVideodec2Flush`)
   - Validación de rangos de memoria invitada (`ensure_guest_range_readable`/`writable`), parser Annex-B + SPS H.264, cálculo alineado a 64 KiB de `maxFrameBufferSize` (eliminando el crash `#DE` `0xc0000094` `div r15d` en `0xeb242a`), y conversión **NV12 -> RGBA8 ITU-R BT.709**.
   - Desacoplo estricto de `Mutex<HleDispatcher>` (`BLK-015`): `sceVideodec2Decode` y `sceVideodec2Flush` empaquetan un `Videodec2DecodeJob` que se ejecuta como `PendingBlockingOp::Videodec2Decode` fuera del lock global.
3. **Decodificador nativo Windows Media Foundation MFT (`cpp/media/mft_video_decoder.{hpp,cpp}`):**
   - Carga dinámica de `mfplat.dll` y `ole32.dll` con GUIDs estáticos verificados contra Windows SDK `10.0.26100` (sin `mfuuid.dll`, FFmpeg ni dependencias externas).
   - Decodificación real H.264/HEVC Annex-B (`CLSID_CMSH264DecoderMFT` / HEVC MFT) hacia NV12 compacto respetando `MF_MT_FRAME_SIZE` y `MF_MT_MINIMUM_DISPLAY_APERTURE` (`1920x1080` visibles).
4. **Cierre de fallbacks residuales (`fallbacks=0`):**
   - `libkernel::tU5e3f9gSiU` identificado por SHA-1 como `sceKernelIsTrinityMode` (`0` = PS5 base).
   - `libSceAmpr::j0+3uJMxYJY` registrado en `rust/hle/src/ampr.rs` (total del despachador: **847 NIDs registrados / 759 handlers implementados**).
5. **Puente visual `[LIVE]` > `[VIDEO]` > `[CLEAR]` y UX interactiva (`cpp/main.cpp`, `rust/ffi/src/lib.rs`, `cpp/abi-sys/phase4_probes.cpp`):**
   - Prioridad de presentación en Vulkan 1.3 (`VkSwapchain::render_guest_frame`): 1) framebuffer `libSceVideoOut` no nulo (`[LIVE]`), 2) último cuadro RGBA8 decodificado de `libSceVideodec2` (`[VIDEO]`, blit lineal vía staging VMA + `vkCmdBlitImage`), 3) fallback `Dynamic Rendering` (`[CLEAR]`).
   - Modo `--boot-window` interactivo mantiene la ventana abierta al concluir el hilo invitado mostrando `"[PAUSED - ESC/X]"` en el título hasta pulsar `ESC` o cerrar; `--boot-window-smoke` y `--auto-close` conservan cierre determinista.

---

## 2. Resultados experimentales verificados

### 2.1 Sonda controlada `--boot-probe --lle-libc --threads --target-flips 20 --timeout-ms 25000 --max-hle-calls 1500000`

| Métrica | Fase 9 (`--target-flips 5`) | Fase 10 (`--target-flips 20`) |
| --- | --- | --- |
| Despachos HLE totales | `38.314` | `116.473` (`234` NIDs únicos) |
| Fallbacks / stubs no implementados | `0` genéricos (`1` `stub0`) | **`0`** |
| Hilos Win32 creados / fallos | `34` / `0` (`joined_hle=1`) | `34` / **`0`** (`joined_hle=1`, `stop_coop=33`, `completados=1`) |
| Archivos `/app0/` únicos / bytes leídos | `12` / `28.379.298 B` | **`13`** / **`53.545.122 B`** (`writes_rejected=0`) |
| Último archivo abierto | `init_sound.sprig.xpps` | **`/app0/movies/cutscene/v_splash_america.bsf`** |
| `VideoOut` flips / resolución | `5` / `3840x2160` (`readable=si`) | **`20`** / `3840x2160` (`readable=si`) |
| `AGC` / `PM4 RDNA2` paquetes | `3.782` (`13` opcodes) | **`17.500`** (`13` opcodes, `RELEASE_MEM=1252`, `WRITE_DATA=928`, `DMA_COPY=152`, `INDIRECT_BUFFER=987`) |
| `DRAWS` / `DISPATCHES` PM4 | `0` / `0` | `0` / `0` |
| `Videodec2` (Windows MFT) | Sin implementar | **MFT=activo, codec=H.264, `decode_calls=49`, `frames_decoded=10`, `1920x1080`, `fnv64=0x982e13d2d03903ed`** |
| Parada | `offset=0xd607ee` (`BOOT PROBE OK`) | `offset=0xd607ee` (`--target-flips` alcanzado, `BOOT PROBE OK`, exit `0`) |

### 2.2 Sonda extendida (`--target-flips 60 --timeout-ms 35000 --max-hle-calls 3000000`)

- Alcanzó **`flips=37`**, **`33.958` paquetes PM4** (`dcb_submits=37`, `acb_submits=38`, `DMA_COPY=296`), `203.381` despachos, `34` hilos sin fallos y `10` cuadros H.264 `1920x1080` decodificados de `v_splash_america.bsf` (`BOOT PROBE OK`, exit `0`).
- En el estado actual del ciclo de intro, los framebuffers `VideoOut` siguen sin píxeles escritos por GPU (`nonzero=no`, `DRAWS=0`, `DISPATCHES=0`), porque la composición de la textura NV12 decodificada al swapchain del juego requiere los primeros draws/dispatches PM4 -> Vulkan 1.3 (objetivo principal de Fase 11).

### 2.3 Puente visual vivo `--boot-window-smoke` (con `VK_LOADER_LAYERS_DISABLE=VK_LAYER_RTSS`)

- Comando: `build\yotei_vk.exe --boot-window-smoke --lle-libc --threads --target-flips 20 --timeout-ms 25000 --max-hle-calls 1500000`.
- Resultado:
  - `Validation: ON (VK_LAYER_KHRONOS_validation)` · **`validation_msgs=0`**.
  - `Fallbacks/stubs no implementados invocados: 0`.
  - `VideoOut: ports=1 reg_calls=4 buffers=8 flips=20 last_fb=3840x2160`.
  - `Videodec2 (MFT=activo, codec=H.264): frames_decoded=10 last_res=1920x1080 seq#10 fnv64=0x982e13d2d03903ed`.
  - **`[BootWindow] Vulkan frames presented: 2642 (guest_blits=1797) | validation_msgs=0`**.
  - **`BOOT WINDOW OK`** (exit code `0`).

---

## 3. Verificación y puertas de calidad

- `cargo test --workspace`: **55/55 tests en verde** sin warnings (`8` en `yotei-ffi`, `23` en `yotei-hle` incluyendo `fase10_sysservice_3rq5aqfnstu_trinity_y_ampr_aux` y `fase10_videodec2_ciclo_completo_y_nv12_bt709`, `16` en `yotei-loader`, `8` en `yotei-shader-lifter`).
- `scripts\build.cmd --run` (con `VK_LOADER_LAYERS_DISABLE=VK_LAYER_RTSS`): build limpia, `SMOKE TEST OK`, exit code `0`, `0` warnings de `VK_LAYER_KHRONOS_validation`.
- `build\yotei_vk.exe --boot-probe`: `BOOT PROBE OK`, exit code `0`.
- Bloqueos documentados en `BLOQUEOS_SUPERADOS.md`: `BLK-023`, `BLK-024`, `BLK-025`.
