# SESION_ACTUAL — Punto de partida Fase 18 (base `pre-v0.18`, rumbo a `v0.1`)

> Memoria viva acotada (**máx. 60 líneas**). `Compactaciones: 0/4 | Ciclo: 32`.

## Base consolidada (`pre-v0.18`, Fase 17 publicada)

- **Shader Lifter (`LIFTER_ABI_VERSION=6`):** `sampler2D[8]` en `Set 0` binding 1 indexado por origen `SMEM`/SRT de `srsrc`, `EXEC_MODE_LOCAL_SIZE` dinámico desde `compute_num_threads` y `LocalInvocationId`/`WorkgroupId` según `COMPUTE_PGM_RSRC2` (`0x2E13`).
- **PM4, `GuestRangeCache` y Vulkan 1.3:** escaneo SRT `256 B` (`tsharps[8]`), índice `reserved` O(log N) en `guest_heap.rs` preservando `BLK-040`, banco residente `rdna2_tex_images_[8]` con deduplicación `write_gen`, filtrado por `sampled_tex_slots` y selección de `CB0` principal por `(resolución, draw_count)`.
- **Métricas verificadas (`pre-v0.18`):** `848` NIDs / `771` handlers (`fallbacks=0`, `writes_rejected=0`), `78/78` tests Rust con `spirv-val.exe`, 4 puertas Debug en verde (`validation_msgs=0`), Release 120 s con `17.928` frames, `guest_pipes=22/22+cs=95/95`, `uav_writes=52.235` (+327%), `chain_hits=60.000` (+1525%), `tsharp_cache_hits=56.420`, `AudioOut2 nonzero=3.067`, `peak=0.533`, `at9_sf_ok=4.464`, `WASAPI drops=0`.
- **Bloqueos resueltos en Fase 17:** `BLK-044` (multi-textura + `LocalSize`), `BLK-045` (flashes iniciales + deduplicación `write_gen`), `BLK-046` (índice `reserved` O(log N) + `CB0` intermedios).

## Objetivo inmediato (Fase 18 rumbo a `v0.1`)

1. Implementar `MimgOp::Load -> OpImageFetch` con coordenadas enteras en `rust/shader-lifter/`.
2. Añadir decodificación de formatos `BCn` y swizzle `DST_SEL` en `T#` (`rust/hle/src/pm4.rs`).
3. Verificar correspondencia exacta de slots SRT entre `pm4.rs` e `ir.rs` y soporte de topología `DI_PT_RECTLIST` para renderizar el menú/UI nítido sobre `CB0=0x5056b90000`.
4. Validar navegación interactiva con `libScePad` y depurar superframes residuales `inst=2` en `LibAtrac9`.
