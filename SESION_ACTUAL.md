# SESION_ACTUAL — Punto de partida Fase 19 (tras cierre Fase 18, base `pre-v0.18`)

> Memoria viva acotada (**máx. 60 líneas**). `Compactaciones: 0/4 | Ciclo: 33`.

## Base consolidada (Fase 18 completada localmente)

- **Shader Lifter (`LIFTER_ABI_VERSION=7`):** `MimgOp::GetResInfo` (`0x0E`), `vaddr_y` NSA, `OpImageFetch` (`ivec2`, `Lod=0`), `OpImageQuerySizeLod` (`Capability ImageQuery`) y exportación `sampled_tex_srt_dwords: [i32; 8]` en `YoteiLiftStats`/`VkLiftedPipeline`.
- **Decodificación `T#`, SRT exacto y `DI_PT_RECTLIST`:** `BC1`/`BC3`/`BC4`/`BC5`/`BC7`, swizzle `apply_rdna2_dst_sel`, formatos HDR GFX10.3 (`RGBA16F`, `RG16F`, `R11G11B10F`, `R10G10B10A2`, `R32F`, `R16F`), ventana SRT `1024 B`, resolución directa `yotei_runtime_peek_srt_tsharp`/`copy_srt_tsharp_rgba8` y expansión `DI_PT_RECTLIST` (`3 -> 6` vértices, `VK_CULL_MODE_NONE`).
- **Métricas verificadas (Release 120 s):** `80/80` tests Rust (`spirv-val.exe` en verde), 4 puertas Debug con `validation_msgs=0`, `17.650` frames Vulkan, `guest_pipes=22/22+cs=95/95`, `uav_writes=55.265`, `chain_hits=65.873`, `phase18_cb0_capture.png` (`unique_rgb=985` [+340%], `non_dominant=16.14%`, `mean_rgb=(17.13,0.00,1.00)`), `AudioOut2 nonzero=3.067`, `peak=0.533`, `at9_sf_ok=4.631`, `WASAPI drops=0`, `libScePad reads=566`, `fallbacks=0`, `writes_rejected=0`.
- **Bloqueos resueltos en Fase 18:** `BLK-047` (`OpImageFetch`/`GetResInfo`/NSA), `BLK-048` (`BCn`/HDR/`DST_SEL`/SRT exacto `1024 B`), `BLK-049` (`DI_PT_RECTLIST` + `VGT_PRIMITIVE_TYPE`).

## Objetivo inmediato (Fase 19 rumbo a `v0.1`)

1. Auditar e implementar `MIMG Other(71)` y detiling RDNA2 micro-swizzled (`SW_64KB_S_X`/`SW_64KB_R_X`) para recuperar el canal verde (`mean_g > 0`) y la nitidez del menú/UI en `CB0=0x5056b90000`.
2. Investigar `VGT_PRIMITIVE_TYPE` en paquetes Oberon (`prim=0x0`) y geometría de vértices en `VS=0x800040b500` (`vcnt=24`).
3. Validar interacción en vivo de `libScePad` y resolver superframes residuales `h=2` (`at9_sf_fail=769`) en `LibAtrac9`.
