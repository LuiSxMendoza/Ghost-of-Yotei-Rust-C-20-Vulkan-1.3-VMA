# SESION_ACTUAL — Inicio de Fase 17 (tras cierre de Fase 16)

> Memoria viva acotada (**máx. 60 líneas**). `Compactaciones: 0/4 | Ciclo: 31`.

## Punto de partida

- **Fase 16 cerrada en local** (pendiente de aprobación explícita para corte/tag `pre-v0.17` y `git push` según §5 de `AGENTS.md`).
- **Hito consolidado:** escritura GPU UAV (`storageImage` `RGBA8` + `OpImageWrite` y SSBO RW en `LIFTER_ABI_VERSION=5`), GPU Surface Cache unificado (`cb0_surface_cache_` 64 entradas + `vkCmdPipelineBarrier2` CS->FS), preservación de `CB0` y filtrado anti-secuestro RAM -> **`phase16_cb0_capture.png` con salida real no uniforme** (`nonzero=2.073.528/2.073.600`, `non_dominant=99.0516%`, `unique_rgb=295`).
- **Puertas en verde:** `75/75` tests Rust (`spirv-val.exe`), 4 puertas Debug (`validation_msgs=0`) y Release 120 s (`18.198` frames, `uav_writes=12.229`, `chain_hits=3.693`, `WASAPI drops=0`, `peak=0.533`, `at9_sf_ok=4.458`, `EXIT_CODE=0`).

## Siguiente foco (Fase 17)

1. Especializar `WorkgroupSize` (`LocalSize`) en Compute Shaders invitados usando `threads_x/y/z` de PM4.
2. Ampliar muestreo multi-`T#` y decodificación `BCn`/swizzle RDNA2 para nitidez de UI/fuentes en `CB0`.
3. Verificar respuesta interactiva de `libScePad` en el menú post-splash y pulir `at9_sf_fail` residual de `inst=2`.
