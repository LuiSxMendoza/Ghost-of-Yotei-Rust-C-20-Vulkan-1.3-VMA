# SIGUIENTE_PASO — Fase 19: `MIMG Other(71)`, detiling micro-swizzled RDNA2, geometría UI y `LibAtrac9` `h=2` rumbo a `v0.1`

## Punto de partida exacto (cierre Fase 18)

Al cierre de la Fase 18, `yotei-vk` cuenta con:

- **Shader Lifter (`LIFTER_ABI_VERSION=7`):** `MimgOp::GetResInfo` (`0x0E`), `vaddr_y` NSA, `OpImageFetch` (`ivec2`, `Lod=0`), `OpImageQuerySizeLod` (`Capability ImageQuery`) y exportación `sampled_tex_srt_dwords: [i32; 8]`.
- **Decodificación `T#` y SRT exacto:** `BC1`/`BC3`/`BC4`/`BC5`/`BC7`, `apply_rdna2_dst_sel`, formatos HDR GFX10.3 (`RGBA16F`, `RG16F`, `R11G11B10F`, `R10G10B10A2`, `R32F`, `R16F`), ventana SRT `1024 B`, lectura directa por offset SRT y expansión `DI_PT_RECTLIST` (`3 -> 6` vértices, `VK_CULL_MODE_NONE`).
- **Métricas base (Release 120 s):** `17.650` frames, `guest_pipes=22/22+cs=95/95`, `uav_writes=55.265`, `chain_hits=65.873`, `phase18_cb0_capture.png` (`unique_rgb=985` [+340%], `non_dominant=16.14%`, `mean_rgb=(17.13,0.00,1.00)`), `AudioOut2 nonzero=3.067`, `peak=0.533`, `at9_sf_ok=4.631`, `WASAPI drops=0`, `libScePad reads=566`, `validation_msgs=0`, `80/80` tests Rust.

## Plan concreto para Fase 19

1. **Recuperar el canal verde y la nitidez de UI en `CB0=0x5056b90000`:**
   - Auditar e implementar `MIMG Other(71)` (`0x47`, observado en `PS=0x80003d6400`) y cualquier otra variante `MIMG`/canales que deje `mean_g=0.00` en la composición final.
   - Implementar detiling RDNA2 micro-swizzled (`SW_64KB_S_X` / `SW_64KB_R_X`) en `Rdna2ImageDesc::decode_to_rgba8` (`rust/hle/src/pm4.rs`) para las texturas de interfaz/fuentes.
2. **Geometría de vértices y `VGT_PRIMITIVE_TYPE` en Oberon:**
   - Verificar por qué los draws auditados reportan `prim=0x0` (paquetes Oberon `IT_SET_UCONFIG_REG` / `IT_SET_CONTEXT_REG` alternativos) y validar el flujo de vértices en `VS=0x800040b500` (`vcnt=24`) y `VS=0x8000416a00`.
3. **Interacción en vivo con `libScePad` y audio residual `h=2`:**
   - Confirmar cambio de estado visual al inyectar pulsaciones en `libScePad` (Cross/D-Pad/Options) sobre el menú post-splash.
   - Decodificar o descartar limpiamente los `769` superframes residuales de `h=2` (`ch=2 sf_b=128 f_per_sf=4`, `bytes0..5=09 xx xx xx ff fc/fd`) en `cpp/audio/atrac9_host_decoder.cpp` preservando `WASAPI drops=0` y `peak ~0.533`.

## Criterios de salida

- Canal verde activo (`mean_g > 0`) y elementos legibles de menú/UI en `phase19_cb0_capture.png`.
- Nuevos tests unitarios Rust (>80 pasando con `spirv-val.exe --target-env vulkan1.3`).
- Las 4 puertas Debug + corrida Release 120 s en verde con `EXIT_CODE=0`, `validation_msgs=0`, `fallbacks=0`, `writes_rejected=0` y cero regresiones de audio.
