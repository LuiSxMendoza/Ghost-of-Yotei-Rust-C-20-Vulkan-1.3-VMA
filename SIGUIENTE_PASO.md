# SIGUIENTE_PASO — Fase 11: Reproducción Continua del Splash y Primeros `DRAW_*`/`DISPATCH_*` Reales en Vulkan 1.3

## Punto de partida exacto (corte `pre-v0.11`, cierre de Fase 10)

Tras completar `libSceVideodec2` (9/9 NIDs) + Windows Media Foundation MFT nativo (`cpp/media/mft_video_decoder.{hpp,cpp}`), `libSceSystemService::3RQ5aQfnstU`, `sceKernelIsTrinityMode`, `libSceAmpr::j0+3uJMxYJY` y el puente visual `[LIVE] > [VIDEO] > [CLEAR]` en `--boot-window` (`BLK-023`..`BLK-025`), el estado verificado es:

- **Primeros visuales reales (`--boot-window-smoke`):** `2.642` frames Vulkan 1.3 presentados (**`1.797` blits `[VIDEO]` reales** de `/app0/movies/cutscene/v_splash_america.bsf`), `10` cuadros H.264 `1920x1080` decodificados vía MFT (`fnv64=0x982e13d2d03903ed`), `0` fallbacks, `0` fallos y `validation_msgs=0` (`BOOT WINDOW OK`, exit code `0`).
- **Avance multi-flip:** `20` flips / `17.500` paquetes PM4 en modo controlado y hasta **`37` flips / `33.958` paquetes PM4** (`203.381` despachos, `34` hilos, `0` fallos, `53.545.122 B` leídos en solo lectura) en sonda extendida.
- **Frontera exacta actual:** aunque la ventana presenta los primeros cuadros reales del vídeo de intro, el contador `frames_decoded` se estabiliza en `10` durante la sonda extendida y los `33.958` paquetes PM4 registrados (`13` opcodes) siguen mostrando `DRAWS=0`, `DISPATCHES=0` y `nonzero=no` en el framebuffer 4K de `libSceVideoOut`.

## Pasos concretos de Fase 11

1. **Diagnosticar el tope de 10 cuadros en `MovieDecoder`:**
   - Trazar el ciclo de sincronización de `MovieDecoder` (`sceVideodec2Decode`, `SceVideodec2OutputInfo`, PTS/DTS, pool de framebuffers NV12, audio `libSceAudioOut2` y reloj/TSC) para determinar por qué deja de consumir nuevos Access Units tras 10 cuadros de `v_splash_america.bsf`.
   - Desbloquear la reproducción continua de `v_splash_america.bsf` más allá de 10 cuadros hasta completar el splash o habilitar el salto vía `libScePad`.
2. **Auditar por qué `DRAWS=0` y `DISPATCHES=0` tras 37 flips (`33.958` paquetes PM4):**
   - Revisar los `13` opcodes exactos emitidos (`LOAD_CONTEXT_REG_INDEX`, `LOAD_SH_REG_INDEX`, `DMA_DATA`, `COND_EXEC`, `SET_BASE`, `SET_SH_REG`, `INDIRECT_BUFFER`), colas secundarias o condiciones de `COND_EXEC`/predicados que pudieran estar omitiendo o difiriendo la emisión de `DRAW_*`/`DISPATCH_*`.
   - Identificar el punto exacto en el que el motor compone el cuadro NV12 o la interfaz inicial sobre el render target `CB_COLOR0_BASE` de `libSceVideoOut`.
3. **Ejecución real PM4 -> Vulkan 1.3 (`[LIVE]`) y cobertura RDNA2:**
   - Ejecutar los primeros `DRAW_*`/`DISPATCH_*` reales capturados sobre Vulkan 1.3 usando los shaders levantados por `yotei-shader-lifter` (cubriendo el `5.7%` de instrucciones RDNA2 desconocidas que aparezcan en los shaders activos) para lograr la transición `[VIDEO]` -> `[LIVE]` (`nonzero=si`).

## Criterios de salida de Fase 11

- Reproducción continua de `v_splash_america.bsf` superando el techo de `10` cuadros decodificados (`frames_decoded > 10`) sin fallos ni regresiones.
- Captura y ejecución inicial de los primeros `DRAW_*`/`DISPATCH_*` reales de composición/UI en Vulkan 1.3 (`DRAWS > 0` o `DISPATCHES > 0` y/o `nonzero=si` en `VideoOut`) con `0` warnings de `VK_LAYER_KHRONOS_validation`.
- `cargo test --workspace` ampliado y en verde, solo lectura estricta preservada en `/app0/`, informe `docs/phase11_*.md` y actualización append-only de `BLOQUEOS_SUPERADOS.md`.
