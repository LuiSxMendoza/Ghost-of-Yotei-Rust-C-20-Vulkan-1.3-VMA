# SIGUIENTE_PASO — Fase 18: `MimgOp::Load`/`OpImageFetch`, `BCn`/`DST_SEL`, SRT y `DI_PT_RECTLIST` rumbo a `v0.1`

## Punto de partida exacto (corte `pre-v0.18`)

Al cierre de la Fase 17, `yotei-vk` dispone de:

- **Multi-textura `T#`/`S#` (`LIFTER_ABI_VERSION=6`) y `LocalSize` real:** `sampler2D[8]` en `Set 0` binding 1 indexado por origen `SMEM`/SRT, `EXEC_MODE_LOCAL_SIZE` dinámico + `LocalInvocationId`/`WorkgroupId` según `COMPUTE_PGM_RSRC2` (`0x2E13`), banco residente `rdna2_tex_images_[8]` con deduplicación `write_gen` y selección estable de `CB0` por `(resolución, draw_count)`.
- **Índice `reserved` O(log N) en `GuestRangeCache`:** valida descriptores GPU en `MEM_RESERVE` (>1 GiB DirectMemory) sin `VirtualQuery` ni cacheo automático `MEM_COMMIT`, recuperando los `CB0` intermedios (`0x506fca0000`, `0x506e8f0000`) y eliminando falsos positivos `T#`.
- **Métricas base (Release 120 s):** `17.928` frames, `cb0_surfaces=58`, `guest_pipes=22/22+cs=95/95`, `uav_writes=52.235`, `chain_hits=60.000`, `tsharp_cache_hits=56.420`, `AudioOut2 nonzero=3.067`, `peak=0.533`, `at9_sf_ok=4.464`, `WASAPI drops=0`, `validation_msgs=0`, `78/78` tests Rust.

## Plan concreto para Fase 18

1. **Corregir muestreo `MimgOp::Load` vs. `Sample` en `rust/shader-lifter/`:** auditar en `ir.rs` y `spirv_emit.rs` si `MimgOp::Load` recibe coordenadas enteras (`OpImageFetch`) frente a `Sample` normalizado (`OpImageSampleExplicitLod`), causa probable del patrón geométrico triangular azul en `CB0=0x5056b90000`.
2. **Decodificación `BCn` y swizzle `DST_SEL` en `T#`:** ampliar `Rdna2ImageDesc::decode_to_rgba8` (`pm4.rs`) para formatos comprimidos `BC1`..`BC7`, campos `DST_SEL_X/Y/Z/W` y modos de swizzle/tiling usados por las texturas de interfaz del menú.
3. **Alineación exacta de slots SRT y topología `DI_PT_RECTLIST`:** verificar que el orden de extracción `T#` en SRT de `256 B` coincide 1:1 con los offsets `SMEM` resueltos por `collect_sampled_tsharp_slots` y soportar `DI_PT_RECTLIST` en los draws de composición de UI sobre `CB0=0x5056b90000`.
4. **Interacción `libScePad` y audio residual:** validar respuesta en vivo de `libScePad` sobre el menú post-splash y diagnosticar los superframes residuales (`at9_sf_fail=769`, `inst=2`) en `LibAtrac9`.

## Criterios de salida

- Eliminado el patrón geométrico triangular azul en `CB0=0x5056b90000` con elementos de UI/menú legibles en la captura PNG en `_yotei_vk_cache\runtime\`.
- Nuevos tests unitarios Rust (>78 pasando con `spirv-val.exe --target-env vulkan1.3`).
- Las 4 puertas Debug + corrida Release 120 s en verde con `EXIT_CODE=0`, `validation_msgs=0`, `fallbacks=0`, `writes_rejected=0` y cero regresiones de audio (`AudioOut2 nonzero ~3.067`, `WASAPI drops=0`).
