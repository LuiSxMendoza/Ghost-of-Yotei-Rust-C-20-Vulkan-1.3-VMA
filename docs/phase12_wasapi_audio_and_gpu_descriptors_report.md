# Fase 12 — Audio WASAPI nativo, Descriptores RDNA2 (`V#`/`T#`/`S#`) en Vulkan 1.3 y Cruce Post-Splash

> **Fecha:** 2026-12-18 · **Versión base:** `pre-v0.12` (cierre local listo para `pre-v0.13`)
> **Juego de prueba (solo lectura estricta):** `H:\PC Ports Rooms\PS5\Ghost of Yotei\Data\` (`eboot.bin` = 39.327.606 B)

## 1. Resumen ejecutivo

En la Fase 12 se completaron cuatro objetivos principales:

1. **Salida de audio real en Windows mediante WASAPI (`AUDCLNT_SHAREMODE_SHARED`)** sin dependencias externas (`cpp/audio/wasapi_audio_out.{hpp,cpp}`), alimentada desde `libSceAudioOut2` fuera de `Mutex<HleDispatcher>` mediante `PendingBlockingOp::AudioOut2Push`, con downmix ITU-R (1..16 ch), remuestreo lineal a la tasa del mezclador, rampa anti-clic en underruns y control `--mute`.
2. **Decodificación y enlazado en Vulkan 1.3 de descriptores RDNA2 (`V#`/`T#`/`S#` y tablas SRT)** desde `SPI_SHADER_USER_DATA_*` (`VS`/`PS`/`GS`/`CS`) en `rust/hle/src/pm4.rs`, `rust/ffi/src/lib.rs`, `cpp/gpu-vk/vk_lifted_pipeline.{hpp,cpp}` y `cpp/gpu-vk/vk_swapchain.{hpp,cpp}` (Set 0: binding 0 SSBO `V#`, binding 1 Combined Image Sampler `T#`+`S#`), manteniendo `validation_msgs=0`.
3. **Soporte de compilación `--release` aislado** en `scripts/build.cmd` (`build-release/` en `.gitignore`), evitando sobrescribir el árbol Debug `build/` y permitiendo corridas largas de vídeo/GPU sin degradar el ciclo Debug.
4. **Cruce verificado del final de `/app0/movies/cutscene/v_splash_america.bsf`** en corrida Release extendida (`frames_decoded=582`, `flush=3`, `reset=2`), abriendo los primeros recursos post-splash/UI (`/app0/cache_ps5/load_menu_catalog.log` y `/app0/sounds/scream/_streams/music/silence_5sec.at9`) con `0` fallos en `35` hilos Win32 y `0` fallbacks sin implementar.

## 2. Arquitectura de audio WASAPI y hallazgos de `libSceAudioOut2` / `libSceAjm`

- **Sink WASAPI (`cpp/audio/wasapi_audio_out.{hpp,cpp}`):**
  - Usa `IAudioClient` / `IAudioRenderClient` en modo compartido (`ole32`), ring buffer estéreo `float32` de `7.200` frames (~150 ms a 48 kHz), descarte sin bloqueo ante overflow y rampa de 32 muestras ante underrun.
  - Hilo dedicado con apagado cooperativo anti-UAF (`shutdown()` antes de destruir `YoteiRuntime`).
  - Activo por defecto en `--boot-window` interactivo; silenciado automáticamente en `--boot-probe`, `--boot-window-smoke` y cuando el usuario pasa `--mute`.
- **Puente HLE `libSceAudioOut2` (`rust/hle/src/audio_out2.rs`):**
  - Captura bloques PCM tanto desde `sceAudioOut2PortSetAttributes` (atributos directos e indirectos de 8/16 B apuntando al grano del puerto) como desde `sceAudioOut2ContextAdvance` (`SceAudioOut2Data` de 16 B `{ port_handle, data_ptr }`) y `sceAudioOut2ContextPush`.
  - Copia acotada con `ensure_guest_range_readable` bajo lock y ejecución del análisis de nivel (pico/RMS) y reenvío al callback host fuera de `Mutex<HleDispatcher>` vía `PendingBlockingOp::AudioOut2Push` (barandilla `BLK-015`).
- **Formato real observado y diagnóstico de `libSceAjm`:**
  - SCREAM entrega bloques PCM reales en formato **`48000 Hz / 2 ch / float32` (`2048 B` = 256 frames por grano)**.
  - En la corrida Release de 160 s se capturaron **`32.776` bloques (`8.390.656` frames)** en `AudioOut2`, todos en silencio (`nonzero=0, peak=0, rms=0`) porque `libSceAjm` reporta **`codecs_mask=0x2` (ATRAC9)** con `2.691` llamadas y `2.779.136` muestras generadas en silencio por el stub S16LE actual de `ajm.rs`. Incorporar un decodificador ATRAC9 real en `libSceAjm` queda identificado como paso directo para obtener audio audible en Fase 13.

## 3. Decodificación y enlazado de descriptores RDNA2 (`V#`/`T#`/`S#`) -> Vulkan 1.3

- **Decodificador PM4 (`rust/hle/src/pm4.rs`):**
  - Rastrea los 16 SGPRs `SPI_SHADER_USER_DATA_*` por etapa (`VS`, `PS`, `GS`, `CS`) y `VGT_PRIMITIVE_TYPE`.
  - Decodifica `Rdna2BufferDesc` (`V#`, 4 dwords), `Rdna2ImageDesc` (`T#`, 8 dwords) y `Rdna2SamplerDesc` (`S#`, 4 dwords) inline y siguiendo hasta 2 tablas SRT de 32 dwords (128 B).
  - Optimización `BLK-032`: valida con `ensure_guest_range_readable` (`VirtualQuery`) la tabla SRT una sola vez y el primer `T#`/`V#` válido por llamada, usando validación de rango `looks_like_guest_resource_addr` para el resto.
- **Enlazado Vulkan 1.3 (`vk_lifted_pipeline.{hpp,cpp}`, `vk_swapchain.{hpp,cpp}`, `main.cpp`):**
  - `VkLiftedPipeline` crea un `VkDescriptorSetLayout` compartido (Set 0: `binding 0 = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER` para `V#`, `binding 1 = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER` para `T#`+`S#`) enlazado tanto al pipeline gráfico como al de compute.
  - `VkSwapchain` asigna el `VkDescriptorPool` / `VkDescriptorSet` por frame en vuelo, un SSBO mapeado por VMA actualizado con los metadatos del `V#`/`T#`/`S#` del draw/dispatch PM4, una textura 2D residente transicionada con `vkCmdPipelineBarrier2` (`UNDEFINED -> SHADER_READ_ONLY_OPTIMAL`) y un `VkSampler`, ejecutando `vkCmdBindDescriptorSets` antes de cada `vkCmdDispatch` y `vkCmdDraw`.
  - La prioridad visual `[LIVE] > [VIDEO] > [CLEAR]` se mantiene intacta; `CB0=0x5056b90000 (3840x2160)` y `T#=0x5000860000 (3840x2160, fmt=0x32)` quedan ya decodificados y listos para el levantamiento completo de shaders de composición y lectura real de texturas invitadas en Fase 13.

## 4. Resultados de la corrida Release extendida (cruce post-splash)

Comando: `build-release\yotei_vk.exe --boot-probe --lle-libc --threads --max-hle-calls 0 --timeout-ms 160000 --target-flips 0`

| Métrica | Valor verificado |
| --- | --- |
| `Videodec2` (MFT H.264 `1920x1080`) | `decode_calls=582`, **`frames_decoded=582`**, `flush=3`, `reset=2` (cruce completo de `v_splash_america.bsf`) |
| `VideoOut` | `ports=1`, `reg_calls=6`, **`buffers=12`**, **`flips=109`**, `last_fb=3840x2160` |
| VFS `/app0/` (solo lectura) | `opens_ok=27`, **`unique=16`**, `bytes_read=77.915.737 B`, `writes_rejected=0` |
| Nuevos archivos post-splash | `/app0/cache_ps5/load_menu_catalog.log [UI]` y `/app0/sounds/scream/_streams/music/silence_5sec.at9 [AUDIO]` |
| PM4 RDNA2 | `207.298` pkts (19 opcodes), `DRAWS=2.747 (sh_match=2.747)`, `DISPATCHES=13.778 (sh_match=13.778)` |
| Descriptores RDNA2 | **`V#=32.777`**, **`T#=13.149`**, **`S#=45.286`**, **`SRTs=15.717`** (`draws_desc=2.747`, `disp_desc=13.773`) |
| `AudioOut2` / `libSceAjm` | `pushes=5.463`, `blocks=32.776`, `frames=8.390.656` (`48000Hz/2ch/f32`), `AJM calls=2.691`, `codecs_mask=0x2` |
| Estabilidad multihilo / HLE | `35` hilos Win32 (`fallos=0`, `joined_hle=1`), `fallbacks=0`, `BOOT PROBE OK` |

## 5. Verificación de puertas de calidad (Debug + `VK_LOADER_LAYERS_DISABLE=~implicit~`)

- `cargo test --workspace`: **60/60 tests en verde** (`8` `yotei-ffi`, `28` `yotei-hle` incluyendo los nuevos tests `fase12_decodes_rdna2_vsharp_tsharp_ssharp_and_user_data_srt` y `fase12_audio_out2_analyze_pcm_and_push_job_telemetry`, `16` `yotei-loader`, `8` `yotei-shader-lifter`).
- `scripts\build.cmd --run`: build Debug limpio + `SMOKE TEST OK`, exit code `0`, `validation_msgs=0`.
- `build\yotei_vk.exe --boot-probe`: `BOOT PROBE OK`, `fallbacks=0`, exit code `0`.
- `build\yotei_vk.exe --boot-probe --lle-libc --threads --max-hle-calls 0 --timeout-ms 15000 --target-flips 30`: `flips=9`, `frames_decoded=26`, `V#=2.816`, `T#=1.060`, `S#=3.628`, `AudioOut2 blocks=1.780`, `35` hilos (`fallos=0`), `BOOT PROBE OK`, exit code `0`.
- `build\yotei_vk.exe --boot-window-smoke --lle-libc --threads --max-hle-calls 0 --timeout-ms 15000 --target-flips 20`: `1.622` frames Vulkan presentados (`pm4_draws_vk=7`, `pm4_dispatches_vk=33`, **`pm4_desc_binds=40`**), **`validation_msgs=0`**, `BOOT WINDOW OK`, exit code `0`.
