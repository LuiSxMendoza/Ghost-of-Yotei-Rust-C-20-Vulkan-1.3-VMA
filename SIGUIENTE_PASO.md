# SIGUIENTE_PASO — Fase 11: Ejecución Real PM4 -> Vulkan 1.3 (`[LIVE]`), Cobertura RDNA2 y Avance al Menú

## Punto de partida exacto (cierre local de Fase 10)

Tras implementar `libSceSystemService::3RQ5aQfnstU`, `libSceVideodec2` completo (9/9 NIDs) con decodificación real H.264/HEVC mediante Windows Media Foundation MFT (`cpp/media/mft_video_decoder.{hpp,cpp}`), `sceKernelIsTrinityMode` (`tU5e3f9gSiU`), `libSceAmpr::j0+3uJMxYJY` y el puente visual `[LIVE]` > `[VIDEO]` > `[CLEAR]` con pausa interactiva en `--boot-window` (`BLK-023`..`BLK-025`), el estado verificado es:

- **Decodificación y avance multi-flip (`--target-flips 20`):** `flips=20` (`3840x2160`, `readable=si`), **`17.500` paquetes PM4** (`13` opcodes), `0` fallbacks, `34` hilos Win32 (`fallos=0`), `53.545.122 B` leídos en solo lectura (`writes_rejected=0`, último `/app0/movies/cutscene/v_splash_america.bsf`) y **`10` cuadros H.264 reales `1920x1080`** vía MFT (`fnv64=0x982e13d2d03903ed`). En sonda extendida (`--target-flips 60`) alcanza **`flips=37`** y **`33.958` paquetes PM4** sin fallos.
- **Primeros visuales reales en `--boot-window-smoke`:** **`2.642` frames Vulkan 1.3 presentados (`1.797` blits `[VIDEO]` reales)** y **`validation_msgs=0`** (`BOOT WINDOW OK`, exit code `0`).
- **Frontera actual:** el motor aún presenta `DRAWS=0`, `DISPATCHES=0` y `nonzero=no` en el framebuffer `VideoOut` durante el arranque/intro, y `rust/shader-lifter` tiene un `5.7%` de instrucciones RDNA2 desconocidas (`9.318/164.487`) sobre los 256 shaders auditados.

## Pasos concretos de Fase 11

1. **Alcanzar los primeros `DRAW_*` / `DISPATCH_*` reales de `eboot.bin`:**
   - Perfilar la transición completa del vídeo `v_splash_america.bsf` (reproducción completa hasta EOF / `sceVideodec2Flush` o salto por input `libScePad`) para observar en qué flip el motor pasa a emitir `DRAW_INDEX_*` / `DRAW_INDIRECT` / `DISPATCH_DIRECT` y `CB_COLOR0_BASE` no nulos.
   - Auditar los paquetes `DMA_DATA` (`DMA_COPY=152..296`) y registros `SET_SH_REG`/`SET_CONTEXT_REG` ya emitidos para detectar copias de recursos/constantes hacia buffers GPU.
2. **Ejecución real de comandos PM4 -> Vulkan 1.3 (`[LIVE]`):**
   - Conectar los primeros `CLEAR`/`DMA_DATA`/`DISPATCH_DIRECT`/`DRAW_*` capturados por `Pm4Tracker` con pipelines levantados por `yotei-shader-lifter` en `VkContext`/`VkSwapchain`, reflejando el resultado en el framebuffer `VideoOut` (`nonzero=si`, transición `[VIDEO]` -> `[LIVE]`).
   - Ampliar la decodificación ISA RDNA2 en `rust/shader-lifter` para reducir el `5.7%` de instrucciones desconocidas en los shaders activos de la escena de intro/menú.
3. **Entrada interactiva básica (`libScePad`) en `--boot-window`:**
   - Mapear teclado/control en `--boot-window` a `libScePad` para poder saltar la cinemática de intro y navegar el menú inicial.

## Criterios de salida de Fase 11

- Captura y ejecución inicial de los primeros `DRAW_*`/`DISPATCH_*` reales de `eboot.bin` sobre Vulkan 1.3 con `0` warnings de `VK_LAYER_KHRONOS_validation`.
- Transición verificada de `[VIDEO]` a `[LIVE]` (`nonzero=si`) en `--boot-window-smoke`.
- Cobertura ampliada en `rust/shader-lifter`, `cargo test --workspace` en verde, solo lectura preservada en `/app0/`, informe `docs/phase11_*.md` y actualización append-only de `BLOQUEOS_SUPERADOS.md`.
