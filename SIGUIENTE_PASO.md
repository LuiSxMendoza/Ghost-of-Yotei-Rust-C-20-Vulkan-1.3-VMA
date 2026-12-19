# SIGUIENTE_PASO — Fase 14: Audio ATRAC9 Audible (`SceAjmBatchJobControl` PS5) y Composición Real de Shaders en `CB0`

## Punto de partida exacto (cierre de Fase 13)

Al cierre de la Fase 13, `yotei-vk` cuenta con:

- **Puente `LibAtrac9` (MIT) y `WasapiAudioOut` estable:** `libatrac9_static` integrado vía `FetchContent` con `Atrac9HostDecoderManager` y hooks FFI `YoteiAjmAt9Hooks` fuera de `Mutex<HleDispatcher>`, mezcla por grano en `AudioOut2State` y ring WASAPI de `400 ms` con pre-buffering de `48 ms` (`underruns` reducidos de `2.192` en 45 s a `324` en 90 s). El audio sale en silencio limpio porque `eboot.bin` pasa `configData` no estándar (`inst=1` con `30 72 c0 fe` y superframes partidos; `inst=2` con `fe 7e 03 f0`, `ch_cfg=7`).
- **Subida `T#`/`V#` con caché VMA, `GuestRangeCache` y transición post-splash:** `Rdna2ImageDesc::decode_to_rgba8` (Morton 8x8 + FNV-64), `tsharp_uploads=831` (`cache_hits=67`), `GuestRangeCache hits=2.440.006` en 90 s Release, y liberación automática del último frame negro de `v_splash_america.bsf` tras `flush > 0`.
- **Entrada `libScePad` activa:** `PadSharedState` + `PadInputPoller` (XInput/Steam Input + teclado Win32) con `reads=382` en 90 s Release.
- **Pruebas y validación:** `848` NIDs / `771` handlers, `66/66` tests Rust, y puertas Debug con `validation_msgs=0` y `0` fallbacks.

## Pasos concretos de Fase 14

1. **Desbloquear audio ATRAC9 audible real en `libSceAjm`:**
   - Desensamblar en solo lectura las llamadas de `eboot.bin` a `sceAjmBatchJobControl` (`0x35010b`) y `sceAjmDecAt9ParseConfigData` para determinar el offset/layout exacto de `ucConfigData[4]` en `pInput` (16 B) y el significado de `ch_cfg=7` / `inst=1` (12 ch) en PS5 SDK 9.04.
   - Añadir búfer de acumulación por instancia en `AjmInstance`/`Atrac9HostDecoderManager` para reensamblar superframes partidos entre llamadas `sceAjmBatchJobRunSplit` y verificar PCM audible limpio (`nonzero > 0`, `peak > 0.001`, `rms > 0.0001`) en WASAPI.
2. **Renderizado real de composición UI/menú sobre `CB0` en Vulkan 1.3 (`[LIVE]`):**
   - Auditar y levantar los shaders reales capturados en los draws de composición post-splash (`VS=0x80003f9b00`, `PS=0x8000416a00`, `CS=0x80003afe00`) ampliando los opcodes RDNA2 soportados en `rust/shader-lifter/`.
   - Ejecutar esos pipelines sobre un render target `CB0` en Vulkan 1.3 enlazando las texturas `T#` (`fmt=0x32` y formatos reales del motor) y buffers `V#` decodificados para mostrar la pantalla de menú real en lugar del fallback `[CLEAR]`.
3. **Verificar interacción de menú con `libScePad`:**
   - Comprobar navegación/confirmación con mando XInput (Steam Input) o teclado Win32 sobre las pantallas iniciales tras el splash.

## Criterios de salida de Fase 14

- Audio ATRAC9 audible limpio verificado en `AudioOut2` + WASAPI (`nonzero > 0`, `peak > 0.001`, `rms > 0.0001`, sin estática ni bloqueos en `ScreamWorker1/2`).
- Primeros píxeles reales de UI/menú post-splash en `[LIVE]` desde shaders levantados sobre `CB0`, manteniendo `validation_msgs=0`, `fallos=0` y `fallbacks=0`.
- `cargo test --workspace` y puertas Debug en verde, informe `docs/phase14_*.md` y actualización append-only de `BLOQUEOS_SUPERADOS.md`.
