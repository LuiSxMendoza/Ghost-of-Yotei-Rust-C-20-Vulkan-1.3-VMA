# SIGUIENTE_PASO — Fase 17: Fidelidad de Composición del Menú (`LocalSize` real, Multi-`T#`/BCn) e Interacción `libScePad`

## Punto de partida exacto (cierre de Fase 16)

Al cierre de la Fase 16, `yotei-vk` dispone de:

- **Escritura GPU UAV en Compute y GPU Surface Cache unificado:** `LIFTER_ABI_VERSION=5`, `IrOp::StoreImage2D` (`Set 0` binding 3 `storageImage` `RGBA8` + `OpImageWrite`), `IrOp::StoreSsboU32` (binding 0 SSBO RW), `sgpr` 108 (`VCC_LO`/`VCC_HI`), fix VOP2 `32`/`33`, `ensure_uav_surface()` + `vkCmdPipelineBarrier2` CS->FS en `cb0_surface_cache_` (64 entradas), preservación de `CB0` en pases auxiliares, `colorWriteMask=0` para PS sin exportación de color y filtrado anti-secuestro de texturas pobladas en RAM (`0x9000020000`).
- **Primera composición real no uniforme en `CB0=0x5056b90000`:** en Release 120 s (`18.198` frames, `uav_writes=12.229`, `chain_hits=3.693`, `tsharp_uploads=2.880`, `guest_pipes=22/95`, `validation_msgs=0`), `phase16_cb0_capture.png` presenta `nonzero_pixels=2.073.528/2.073.600`, `non_dominant=99.0516%` y `unique_rgb=295`.
- **Audio ATRAC9/WASAPI y tests sin regresiones:** `75/75` tests Rust (validados con `spirv-val.exe --target-env vulkan1.3`), 4 puertas Debug en verde con `validation_msgs=0`, y Release 120 s con `AudioOut2 nonzero=3.067`, `peak=0.533`, `at9_sf_ok=4.458` y `WASAPI drops=0`.

## Pasos concretos de Fase 17

1. **Multi-textura `T#`/`S#` real por índice SRT/SGPR (separar el *dithering* `0x9000020000` de la escena/UI):**
   - Sustituir el embudo de una sola textura `T#` en `Set 0` binding 1 por un arreglo de descriptores `T#`/`S#` indexados por SRT/SGPR, evitando que `PS=0x80003f9b00` colapse sobre el *blue-noise* `0x9000020000`.
2. **Inyección de `compute_num_threads` reales como `LocalSize` en SPIR-V:**
   - Pasar `threads_x/y/z` reales de `COMPUTE_NUM_THREAD_*` al compilar/especializar los Compute Shaders invitados en lugar de `LocalSize(1,1,1)` fijo, cubriendo toda la superficie UAV.
3. **Auditoría de `CB0` intermedios (`0x5067be0000` / `0x506e8f0000`) y composición UI:**
   - Auditar los render targets intermedios `0x5067be0000` y `0x506e8f0000`, su decodificación (`BCn`/swizzle RDNA2 si aplica) y su encadenamiento hacia `CB0=0x5056b90000` para renderizar el menú/UI legible.
3. **Interacción `libScePad` y pulido residual de audio (`inst=2`):**
   - Probar respuesta visual y sonora del menú ante entradas `libScePad` (`Cross`/`Enter`, D-Pad) y depurar los `at9_sf_fail` residuales de `inst=2` sin afectar `WASAPI drops=0`.

## Criterios de salida de Fase 17

- Captura PNG post-splash en `CB0` con mejora cuantitativa y visual en cobertura/nitidez de UI y respuesta verificable a eventos de `libScePad`.
- Cero regresiones en audio ATRAC9/WASAPI (`drops=0`, `peak ~0.53`), `validation_msgs=0`, `fallbacks=0`, `writes_rejected=0`, `cargo test --workspace` + 4 puertas Debug + Release 120 s en verde.
