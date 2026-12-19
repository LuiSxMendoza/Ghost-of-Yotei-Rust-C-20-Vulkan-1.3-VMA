# Informe Técnico — Fase 14: Audio ATRAC9 Audible Real y Shaders RDNA2 sobre GPU Surface Cache `CB0`

> **Fecha:** 2026-12-19  
> **Base:** `pre-v0.14` (commit `a5c05ea`)  
> **Objetivo:** Conseguir audio ATRAC9 audible, limpio y continuo vía `libSceAjm` + `LibAtrac9` + `WasapiAudioOut`, y levantar/ejecutar shaders RDNA2 reales post-splash (`0x8000416a00` VS, `0x80003f9b00` PS, `0x80003afe00` CS y complementarios) sobre un GPU Surface Cache (`CB0`) en Vulkan 1.3.

---

## 1. Resumen ejecutivo

- **Audio ATRAC9 real y continuo verificado por el usuario:** se resolvió el layout PS5 SDK 9.04 de `libSceAjm` (`ch_cfg=7` remapeado a dual-mono, cabecera extendida `0x30` de 12 canales con instancias independientes `mono_handles` y salto de relleno `0x01`, acumulador `RunSplit` `pending_in` de 64 KiB) y se corrigió el *zero-stuffing* 4x en `libSceAudioOut2` (`0x880`/`0x800` = 8 ch Float32, `0x100` = 1 ch Float32, `attr_id == 0`). En Release 120 s con WASAPI activo se registraron `AudioOut2 nonzero=3.067`, `peak=0.533`, `drops=0` y `at9_sf_ok=4.333`, con confirmación directa del usuario (*"Chuladaaaa, audio perfecto!"*).
- **Compilación y ejecución de shaders RDNA2 invitados en Vulkan 1.3 (`CB0`):** se corrigió el intercambio de registros SH `PS` (`0x2C08`/`0x2C0C`) vs `VS/NGG` (`0x2CC8`/`0x2CCC`) en `pm4.rs`/`agc.rs`, se amplió `rust/shader-lifter` (`MUBUF`, `MIMG`, `VINTRP`, `EXP compr`, `SDWA`/`DPP`, `NonWritable` SSBO, `Pos(0).w=1.0`, offset de cabecera 64 B), se validaron formalmente los módulos SPIR-V 1.6 con `spirv-val.exe --target-env vulkan1.3` y se integró la caché de pipelines invitados (`VkLiftedPipeline`) + GPU Surface Cache `CB0` (`VkSwapchain`) con `validation_msgs=0`.
- **Telemetría post-splash (Release 120 s):** tras superar `v_splash_america.bsf` y abrir `/app0/cache_ps5/load_menu_catalog.log`, el runtime presentó `17.239` frames Vulkan (`cb0_blits=14.109`, `pm4_draws_vk=533 [guest=533]`, `pm4_dispatches_vk=1.298 [guest=1.298]`, `guest_pipes=1/4`, `tsharp_uploads=1.222`) y `libScePad reads=534` sin esperas bloqueantes no atendidas ni fallbacks HLE (`fallbacks=0`, `0` crashes).

---

## 2. Audio ATRAC9 real y eliminación de micro-cortes WASAPI

### 2.1 Diagnóstico y correcciones en `libSceAjm` / `LibAtrac9`

1. **Cabecera extendida PS5 `0x30` (`30 72 c0 fe`, 12 canales):** en `rust/hle/src/atrac9.rs` y `cpp/audio/atrac9_host_decoder.{hpp,cpp}` se decodifica `sr_idx = (cfg[1] >> 4) & 0xF`, `channels = ((cfg[1] & 0xF) + 1) * 4` y `bytes_per_ch_frame = (cfg[3] == 0xBE) ? 48 : 64`. En `Atrac9HostDecoderManager`, el modo `multi_mono_mode` asigna un `Atrac9Handle` independiente por canal (`mono_handles`) para preservar el estado IMDCT/overlap-add y `BandParams` de cada pista.
2. **Relleno `0x01` previo a frames `f > 0`:** saltar los bytes `0x01` antes de invocar `Decode()` evita corromper `BandParams` del canal, logrando **48/48 bloques** completos por superframe (`pos=3072/3072`) en `inst=1`.
3. **`ch_cfg=7` (`fe 7e 03 f0`) y silencio rápido:** se remapea a `ch_cfg=1` (`{Mono, Mono}`) evitando el acceso OOB en `ChannelConfigs[6]` de `LibAtrac9`, y se detecta el patrón de silencio PS5 (`08 00 00 00 00 01 55 00`) emitiendo silencio limpio sin errores.
4. **Acumulador `RunSplit` (`pending_in` 64 KiB):** en `rust/hle/src/ajm.rs` se reensamblan superframes partidos entre llamadas consecutivas manteniendo siempre la ejecución fuera de `Mutex<HleDispatcher>` (`BLK-015`).

### 2.2 Corrección de formato `SceAudioOut2DataFormat` y pacing WASAPI

- **Formato PS5 SDK 9.04 (`rust/hle/src/audio_out2.rs`):** `decode_audio_out2_format` interpreta `0x880`/`0x800` como 8 canales Float32 (`8192 B` = 256 frames x 8 ch x 4 B) y `0x100` como 1 canal Float32, eliminando el *zero-stuffing* 4x que producía aliasing (verificado en volcado PCM con `jumps@256=0`, `zero_runs=0`, `adj_corr_L=0.9904`, `adj_corr_R=0.9937`). En `sceAudioOut2PortSetAttributes` la lectura indirecta de 8 B queda restringida a `attr_id == 0`.
- **Eliminación de micro-cortes (`cpp/audio/wasapi_audio_out.{hpp,cpp}` y `audio_out2.rs`):** ring ampliado a `600 ms` (`28.800` frames), pre-buffering inicial de `64 ms` (`3.072` frames), re-buffering suave de `21 ms` (`1.024` frames), hilo de reproducción elevado a `THREAD_PRIORITY_HIGHEST` y colchón de `12` granos (~64 ms) en `AudioOut2Context::consumed_grains()` una vez activo (`advances > 0`).

---

## 3. Lifting RDNA2 -> SPIR-V 1.6 y GPU Surface Cache `CB0`

- **Registros SH `PS` vs `VS/NGG` (`rust/hle/src/pm4.rs`, `rust/hle/src/agc.rs`):** corregido el mapeo de `SPI_SHADER_PGM_LO/HI_PS` (`0x2C08`/`0x2C0C`) frente a `VS/NGG` (`0x2CC8`/`0x2CCC`) y priorizado `vs_res`/`gs_res` en `primary_vsharp` para los draws gráficos.
- **Ampliación de `rust/shader-lifter/`:** soporte de `MUBUF` (`LoadDword*` sobre SSBO `NonWritable` saltando la cabecera de 64 B y vinculando `vaddr` NGG no inicializado a `VertexIndex * 6`), `MIMG` (`Sample`/`SampleLz`/`Load` sobre `T#`/`S#`), `VINTRP` (`P1F32`/`P2F32`/`MovF32`), `EXP compr` (`f16x2`), `Pos(0).w = 1.0` seguro y opcodes escalares/vectoriales reales de `0x8000416a00` (VS) y `0x80003f9b00` (PS).
- **Validación formal `spirv-val.exe`:** el test `fase14_real_menu_vs_and_ps_lift_and_validate` levanta ambos binarios RDNA2 reales y los valida con `H:\Archivos de Programa\Vulkan SDK\Bin\spirv-val.exe --target-env vulkan1.3` con `0` errores.
- **Caché de pipelines invitados y `CB0` (`cpp/gpu-vk/vk_lifted_pipeline.{hpp,cpp}`, `vk_swapchain.{hpp,cpp}`, `cpp/main.cpp`):** `get_or_compile_guest_graphics` y `get_or_compile_guest_compute` compilan en vivo con caché de hasta 128 entradas (incl. caché negativo) reutilizando `pipelines.vkcache`. `Cb0Surface` cachea hasta 8 render targets `guest_va -> VkImage/VkImageView`, ejecuta los draws con Dynamic Rendering + `synchronization2`, realiza blit directo al swapchain (`[LIVE-CB0]`) y guarda `phase14_cb0_capture.png` en `_yotei_vk_cache\runtime\`.
- **Observación abierta para Fase 15:** la captura `phase14_cb0_capture.png` (`1920x1080` RGBA) presenta aún el color de limpieza uniforme `(51, 81, 106, 255)` porque el pixel shader `0x80003f9b00` carga constantes de transformación sRGB (`s12..s35`) vía `SMEM` más allá de los 16 B de PushConstants y el vertex buffer `V#` de los draws de UI requiere enlazar la SRT completa de constantes/vértices del VS/PS.

---

## 4. Verificación y puertas de calidad

| Puerta / Prueba | Resultado | Métricas clave |
| --- | --- | --- |
| `cargo test --workspace` | **OK (70/70)** | `8` ffi, `37` hle, `16` loader, `9` shader-lifter (incl. `spirv-val.exe` sobre VS/PS reales) |
| `scripts\build.cmd --run` (Debug) | **SMOKE TEST OK** | Exit code `0`, `validation_msgs=0`, `3` frames Vulkan, `pipelines.vkcache` `139.021 B` |
| `build\yotei_vk.exe --boot-probe` | **BOOT PROBE OK** | Exit code `0`, `fallbacks=0` |
| `build\yotei_vk.exe --boot-probe ... 15s` | **BOOT PROBE OK** | `DRAWS=729 (sh_match=729)`, `DISPATCHES=3523`, `at9_sf_ok=462`, `at9_sf_fail=0` |
| `build\yotei_vk.exe --boot-window-smoke ... 15s` | **BOOT WINDOW OK** | `1.105` frames (`cb0_blits=263`), `guest_pipes=1/3`, `validation_msgs=0` |
| `build-release\yotei_vk.exe --boot-window --auto-close ... 120s` | **BOOT WINDOW OK** | `17.239` frames (`cb0_blits=14.109`), `DRAWS=14.173`, `DISPATCHES=81.244`, `guest_pipes=1/4`, `AudioOut2 nonzero=3.067` (`peak=0.533`, `drops=0`), `at9_sf_ok=4.333`, `libScePad reads=534`, `validation_msgs=0` |
