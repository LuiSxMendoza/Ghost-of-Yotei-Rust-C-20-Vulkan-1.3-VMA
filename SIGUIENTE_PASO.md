# SIGUIENTE_PASO — Fase 10: `libSceVideodec2`, Primeros `DRAW_*`/`DISPATCH_*` Reales y Ejecución PM4 -> Vulkan 1.3

## Punto de partida exacto (corte `pre-v0.10`, cierre de Fase 9)

Tras completar el decodificador PM4 Type-3 (`rust/hle/src/pm4.rs`), los 25 emisores PM4 de `libSceAgc`, el contador `pending_triggers` en `GuestEqueue`, la inspección RGBA8 de framebuffers `VideoOut`, la auditoría real en `yotei-shader-lifter` y el puente gráfico vivo `--boot-window` / `--boot-window-smoke` (`BLK-020`..`BLK-022`), el estado verificado es:

- **Avance determinista multi-flip (`--target-flips 5`):** `flips=5` (`3840x2160`, `readable=si`), **`3.782` paquetes PM4** (`13` opcodes), `dcb_submits=4`, `acb_submits=5`, `34` hilos Win32 (`fallos=0`, `joined_hle=1`), `0` fallbacks genéricos y `28.379.298 B` leídos en solo lectura desde `/app0/` (`writes_rejected=0`).
- **Puente gráfico vivo (`--boot-window-smoke`):** `flips=5`, **`838` frames Vulkan 1.3 presentados** con título dinámico y **`0` warnings de `VK_LAYER_KHRONOS_validation`** (`BOOT WINDOW OK`, exit code `0`).
- **Auditoría real de shaders:** `1.482` shaders AGC (`100%` cabecera `"1234"`), `256/256` levantados a SPIR-V 1.6 (`94.3%` de `164.487` instrucciones RDNA2 decodificadas).
- **Frontera identificada en ráfaga extendida (`--target-flips 12`, `flips=11`, `10.154` PM4):** el framebuffer sigue todo ceros (`DRAWS=0`, `DISPATCHES=0`) y a partir de los flips 6..11 aparecen `5` fallbacks nuevos ligados a vídeo/sistema: `libSceSystemService::3RQ5aQfnstU` y `libSceVideodec2` (`CNNRoRYd8XI`, `RnDibcGCPKw`, `eD+X2SmxUt4`, `qqMCwlULR+E`).

## Pasos concretos de Fase 10

1. **Desbloquear secuencia de arranque/intro más allá de `flip #11`:**
   - Resolver e implementar `libSceSystemService::3RQ5aQfnstU` y los 4 NIDs observados de `libSceVideodec2` (`CNNRoRYd8XI`, `RnDibcGCPKw`, `eD+X2SmxUt4`, `qqMCwlULR+E`) con estado seguro y validación de rangos invitados para capturar/decodificar los primeros cuadros de vídeo de intro o avanzar sin bloqueos hacia el menú principal.
   - Inspeccionar en sondas extendidas (`--target-flips 30+`) el momento exacto en que el motor emite los primeros `DRAW_INDEX_*` / `DRAW_INDIRECT` / `DISPATCH_DIRECT` / `CB_COLOR0_BASE` no nulos y presentarlos en vivo en `--boot-window`.
2. **Ejecución inicial de comandos PM4 -> Vulkan 1.3:**
   - Traducir los primeros comandos `CLEAR` / `DMA_DATA` / `DISPATCH_DIRECT` / `DRAW_*` capturados por `Pm4Tracker` y sus shaders asociados en `yotei-shader-lifter` hacia colas y render passes Vulkan 1.3.
   - Ampliar la decodificación ISA RDNA2 en `rust/shader-lifter` para cubrir el `5.7%` de instrucciones desconocidas (`9.318/164.487`) relevantes para los primeros draws.
3. **Primeros píxeles reales en `--boot-window`:**
   - Verificar `nonzero=si` y `guest_blits > 0` en `--boot-window` con `0` warnings de `VK_LAYER_KHRONOS_validation`.

## Criterios de salida de Fase 10

- `0` fallbacks nuevos en `libSceVideodec2` / `libSceSystemService` durante ráfagas multi-flip extendidas (`flips >= 15`).
- Captura y ejecución inicial de los primeros draws/dispatches/clears reales del juego sobre el puente Vulkan 1.3 con `0` warnings de validación.
- Solo lectura estricta preservada en `/app0/`, `cargo test --workspace` ampliado y en verde, informe `docs/phase10_*.md` y actualización append-only de `BLOQUEOS_SUPERADOS.md`.
