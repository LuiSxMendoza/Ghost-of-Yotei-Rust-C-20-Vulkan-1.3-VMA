# SESION_ACTUAL — Punto de partida Fase 18 (base Fase 17 sobre `pre-v0.17`)

> Memoria viva acotada (**máx. 60 líneas**). `Compactaciones: 0/4 | Ciclo: 32`.

## Estado consolidado al cierre de Fase 17

- **Multi-textura `T#`/`S#` y `LocalSize` real (`LIFTER_ABI_VERSION=6`):** `rust/shader-lifter` emite `sampler2D[8]` en `Set 0` binding 1 indexado por origen `SMEM`/SRT de `srsrc`, `EXEC_MODE_LOCAL_SIZE` dinámico desde `compute_num_threads` y `LocalInvocationId`/`WorkgroupId` según `COMPUTE_PGM_RSRC2` (`0x2E13`).
- **PM4, `GuestRangeCache` y Vulkan 1.3:** escaneo SRT ampliado a `256 B` (`tsharps[8]`), índice `reserved` O(log N) en `guest_heap.rs` (sin cacheo automático `MEM_COMMIT`), banco residente `rdna2_tex_images_[8]` con deduplicación `write_gen`, filtrado por `sampled_tex_slots` y selección de `CB0` principal por `(resolución, draw_count)`.
- **Verificación en verde:** `78/78` tests Rust (validados con `spirv-val.exe`), 4 puertas Debug + Release 120 s (`EXIT_CODE=0`, `17.928` frames, `guest_pipes=22/22+cs=95/95`, `uav_writes=52.235`, `chain_hits=60.000`, `tsharp_cache_hits=56.420`, `validation_msgs=0`, `fallbacks=0`, `writes_rejected=0`, `AudioOut2 nonzero=3.067`, `peak=0.533`, `at9_sf_ok=4.464`, `WASAPI drops=0`).
- **Sin regresiones y sin sondas temporales:** eliminado el *blue-noise* repetido (`0x9000020000`) y los flashes rojo/amarillo iniciales; recuperados `CB0` intermedios (`0x506fca0000`, `0x506e8f0000`).

## Siguiente foco (Fase 18)

- Investigar el patrón geométrico triangular azul residual en `CB0=0x5056b90000` (`phase17_cb0_capture.png`), revisando `MimgOp::Load` (coordenadas enteras `u32` vs. normalizadas en `sampler2D[8]`), formatos `BCn`/swizzle RDNA2 en `T#` y correspondencia exacta de slots SRT.
- Verificar navegación interactiva del menú con `libScePad` y depurar superframes residuales `inst=2` en `LibAtrac9`.
