# SESION_ACTUAL — Punto de partida Fase 19 (base `pre-v0.19`, rumbo a `v0.1`)

> Memoria viva acotada (**máx. 60 líneas**). `Compactaciones: 0/4 | Ciclo: 33`.

## Base consolidada (`pre-v0.19`, Fase 18 publicada)

- **Shader Lifter (`LIFTER_ABI_VERSION=7`):** `MimgOp::Load -> OpImageFetch` (`ivec2`, `Lod=0`), `MimgOp::GetResInfo` (`0x0E`) `-> OpImageQuerySizeLod` (`Capability ImageQuery`), `vaddr_y` con `nsa > 0` y exportación `sampled_tex_srt_dwords: [i32; 8]` en `YoteiLiftStats`/`VkLiftedPipeline`.
- **Decodificación `T#`, SRT `1024 B` y `DI_PT_RECTLIST`:** `BC1`/`BC3`/`BC4`/`BC5`/`BC7`, swizzle `apply_rdna2_dst_sel`, formatos HDR GFX10.3 (`RGBA16F`, `RG16F`, `R11G11B10F`, `R10G10B10A2`, `R32F`, `R16F`), alineación exacta 1:1 vía `yotei_runtime_peek_srt_tsharp`/`copy_srt_tsharp_rgba8` y expansión `DI_PT_RECTLIST` (`3 -> 6` vértices, `VK_CULL_MODE_NONE`).
- **Métricas verificadas (`pre-v0.19`):** `848` NIDs / `771` handlers (`fallbacks=0`, `writes_rejected=0`), `80/80` tests Rust con `spirv-val.exe`, 4 puertas Debug en verde (`validation_msgs=0`), Release 120 s con `17.650` frames, `guest_pipes=22/22+cs=95/95`, `uav_writes=55.265`, `chain_hits=65.873`, `CB0` `unique_rgb=985` (+339.7%) y `non_dominant=16.14%` (+59.8%) en los 4 cuadrantes (`mean_rgb=(17.13, 0.00, 1.00)`), `AudioOut2 nonzero=3.067`, `peak=0.533`, `at9_sf_ok=4.631`, `WASAPI drops=0`, `libScePad reads=566`.
- **Bloqueos resueltos en Fase 18:** `BLK-047` (`OpImageFetch`/`GetResInfo`/NSA), `BLK-048` (`BCn`/HDR/`DST_SEL`/SRT `1024 B`), `BLK-049` (`DI_PT_RECTLIST` + `VGT_PRIMITIVE_TYPE`).

## Objetivo inmediato (Fase 19 rumbo a `v0.1`)

1. Recuperar el canal verde (`G=0.00 -> >0`) implementando `MIMG Other(71)` y micro-tiling RDNA2 (`SW_64KB_S_X` / `SW_64KB_R_X`) en `T#`.
2. Implementar la lectura real de `VGT_PRIMITIVE_TYPE` en PM4 Oberon donde hoy llega `prim=0x0` y validar la geometría de vértices de `VS=0x800040b500` / `0x8000416a00` para renderizar el menú legible.
3. Validar interacción en vivo con `libScePad` y resolver los superframes residuales `h=2` (`at9_sf_fail=769`) en `LibAtrac9` sin afectar `WASAPI drops=0`.
