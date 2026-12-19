# SIGUIENTE_PASO — Fase 13: Decodificación ATRAC9 Real, Render `[LIVE]` Post-Splash y `libScePad`

## Punto de partida exacto (cierre de Fase 12)

Al cierre de la Fase 12, `yotei-vk` cuenta con:

- **Audio WASAPI de extremo a extremo:** `cpp/audio/wasapi_audio_out.{hpp,cpp}` operativo en `--boot-window` (`48000 Hz, 2 ch, ring=150 ms`, `pushed_frames=435.712`, `played_frames=420.896`, silenciado con `--mute` y en `--boot-probe`/`--boot-window-smoke`), alimentado por `libSceAudioOut2` fuera de lock (`48000Hz/2ch/f32`, `2048 B`). Sale en silencio porque `libSceAjm` (`codecs_mask=0x2`, ATRAC9) aún rellena silencio.
- **Descriptores RDNA2 (`V#`/`T#`/`S#`) enlazados en Vulkan 1.3:** decodificación de `SPI_SHADER_USER_DATA_*` y SRTs (`V#=32.777`, `T#=13.149`, `S#=45.286` en 160 s Release; `T#=0x5000860000 3840x2160 fmt=0x32`) y enlazado Set 0 (`SSBO V#` + `CombinedImageSampler T#/S#`) en `VkLiftedPipeline`/`VkSwapchain` con `pm4_desc_binds=40` y `validation_msgs=0`.
- **Cruce completo de `v_splash_america.bsf`:** `frames_decoded=582` (`flush=3`, `reset=2`), `flips=109`, apertura de `/app0/cache_ps5/load_menu_catalog.log [UI]` y `/app0/sounds/scream/_streams/music/silence_5sec.at9`, `35` hilos sin fallos y `60/60` tests Rust en verde.

## Pasos concretos de Fase 13

1. **Decodificación ATRAC9 real en `libSceAjm` (`rust/hle/src/ajm.rs`):**
   - Integrar un decodificador ATRAC9 real (basado en el config word de 32 bits `config_data` ya capturado en `sceAjmInstanceCreate` / `RunSplit`) para transformar los superframes ATRAC9 de SCREAM en muestras PCM S16LE/Float32 reales.
   - Verificar en `--boot-window` que `AudioOut2` reporte `nonzero > 0`, `peak > 0`, `rms > 0` y audio audible limpio en Windows vía WASAPI sin underruns graves ni bloqueos en `ScreamWorker1/2`.
2. **Investigar pantalla negra post-splash y activar render `[LIVE]` real (`CB0` / `T#`):**
   - Auditar qué ocurre tras `frames_decoded=582` (`load_menu_catalog.log` y `buffers=12` en `VideoOut`): comprobar si la pantalla negra post-splash se debe a que `CB0` (`0x5056b90000 3840x2160`) sigue recibiendo draws PM4 que aún no escriben píxeles en memoria/textura Vulkan o si el juego espera entrada de usuario / evento de sistema.
   - Ampliar `rust/shader-lifter/` y `VkLiftedPipeline`/`VkSwapchain` para levantar los shaders reales de composición (`VS=0x80003f9b00`, `PS=0x8000416a00`, `CS=0x80003afe00`), subir datos reales de `T#` (detiling / lectura segura desde VRAM invitada) y renderizar a un color attachment `[LIVE]` real en Vulkan 1.3 con `validation_msgs=0`.
3. **Entrada básica `libScePad` (`scePadReadState`) en `--boot-window`:**
   - Mapear teclas Win32 básicas (Enter/Cross, Esc/Circle, flechas/D-Pad, Start/Options) a `libScePad` para poder saltar el splash o interactuar con las pantallas iniciales de UI/menú.

## Criterios de salida de Fase 13

- Audio audible real verificado desde `libSceAjm` (ATRAC9) -> `libSceAudioOut2` -> `WasapiAudioOut` (`nonzero > 0`, `peak > 0`, `rms > 0`).
- Diagnóstico y avance sobre la pantalla negra post-splash con primeros píxeles reales `[LIVE]` o transición verificada hacia UI/menú principal, manteniendo `validation_msgs=0`, `fallos=0` y `fallbacks=0`.
- Tests unitarios Rust ampliados (ATRAC9 + `libScePad`/lifter), 4 puertas en Debug en verde, informe `docs/phase13_*.md` y actualización append-only de `BLOQUEOS_SUPERADOS.md`.
