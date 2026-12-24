# Informe de Fase 23 — Formatos reales RDNA2 / HDR FP16 por MRT e intercalado `op_seq`

- Version base: `pre-v0.23` (`d4b0035`, rama `master`)
- Estado: Bloque 1 completado (checkpoint local); Bloque 2 pendiente (`draw <-> dispatch` por `op_seq`, `DB_Z_INFO=0x0`, `CB_BLEND1..7_CONTROL`)
- ABI de shaders: `LIFTER_ABI_VERSION=22` (`abi=0x7881d0e6f7692661`, `:uav2d-fmt-unk`)

## 1. Problema de Bloque 1

En `pre-v0.23` (`LIFTER_ABI_VERSION=21`), todas las superficies 2D dual-uso (`CB0/MRT` + `UAV2D`) se creaban en `VK_FORMAT_R8G8B8A8_UNORM`. Eso eliminaba la doble codificacion gamma sRGB de Fase 22, pero cuantizaba a cero la senal lineal de baja amplitud (`{0,1,2}` sRGB, equivalentes a `<= 0.000607` lineal `< 0.5/255`), produciendo una captura CB0 plana `(0,0,0)`.

## 2. Diseno arquitectonico adoptado (`@arquitecto`, `ask_antigravity.ps1`)

- Sin cambios en la FFI (`cb_infos[0..7]` ya transporta los registros crudos de 32 bits); no se edita a mano `cpp/include/yotei_core.h`.
- En `rust/shader-lifter/`, `binding 3` (`image2D[8]`) emite `IMAGE_FORMAT_UNKNOWN` con `CAPABILITY_STORAGE_IMAGE_WRITE_WITHOUT_FORMAT = 56` cuando `ir.uses_storage_image` es verdadero, incrementando `LIFTER_ABI_VERSION` de 21 a 22 (`:uav2d-fmt-unk`).
- En `cpp/gpu-vk/vk_context.cpp`, se exige y habilita `shaderStorageImageWriteWithoutFormat = VK_TRUE`.
- Nuevo header puro `cpp/gpu-vk/vk_cb_format.hpp` con `CbFormatCaps` (verificando `kRequiredDualCbFeatures`), decodificacion `CB_COLORn_INFO` (bits `[6:2]`, `[10:8]`, `[12:11]`), reticulo monotono `join_surface_vk_format` que absorbe conflictos hacia `caps.hdr_f16` (`VK_FORMAT_R16G16B16A16_SFLOAT`), promocion de `fmt=9` (`0x10008024` VideoOut), `fmt=0`/desconocido, `UINT`, `SINT` y `SRGB` a `caps.hdr_f16` (sin `_SRGB`, sin enteros offscreen, sin `MUTABLE_FORMAT_BIT`/`EXTENDED_USAGE_BIT`), utilidades de BPP, `f16_to_f32`/`f32_to_f16`, `decode_ufloat_11`/`10`, `linear_to_srgb_u8`, `decode_pixel_to_linear_rgba` y `run_cb_format_self_check`.
- Superficies UAV2D-only nacen en `caps.hdr_f16`; el banco `rdna2_tex_images_[0..15]` y su staging pasan a `VK_FORMAT_R16G16B16A16_SFLOAT` (8 BPP, 8 MiB por frame en vuelo) para que los blits GPU->T# no re-cuanticen ni recorten senal HDR.
- `GfxKey::color_formats` incorpora el formato real de cada MRT activo (`VK_FORMAT_UNDEFINED` en slots no enlazados) y lo pasa a `VkPipelineRenderingCreateInfo::pColorAttachmentFormats`.
- `capture_last_cb0_to_png` y `enqueue_trace_image`/`trace_pending` decodifican segun `src_format`/BPP a float lineal y aplican una unica conversion `linear_to_srgb_u8` al generar PNG, registrando `surface_format`, `linear_nonzero_pixels`, `min_linear_rgb[3]` y `max_linear_rgb[3]`.

## 3. Cambios aplicados en Bloque 1

- `rust/hle/src/pm4.rs`: `CbColorInfoDecoded`, `decode_cb_color_info` y prueba `fase23_cb_color_info_decodes_observed_rdna2_formats_and_num_types`.
- `rust/shader-lifter/src/cache_key.rs`: `LIFTER_ABI_VERSION = 22` y firma `:uav2d-fmt-unk`.
- `rust/shader-lifter/src/spirv_emit.rs`: `CAPABILITY_STORAGE_IMAGE_WRITE_WITHOUT_FORMAT = 56`, `IMAGE_FORMAT_UNKNOWN` en `binding 3` y eliminacion de la constante sin usar `IMAGE_FORMAT_RGBA8`.
- `rust/shader-lifter/src/lib.rs`: asercion `LIFTER_ABI_VERSION == 22` y prueba `fase23_uav2d_emits_unknown_format_and_write_without_format_capability`.
- `cpp/gpu-vk/vk_context.cpp`: requisito y activacion de `shaderStorageImageWriteWithoutFormat = VK_TRUE`.
- `cpp/gpu-vk/vk_cb_format.hpp`: nuevo header compartido de capacidades, mapeo, reticulo, conversion y self-check Debug.
- `cpp/gpu-vk/vk_lifted_pipeline.{hpp,cpp}`: parametro `mrt_formats`, `GfxKey::color_formats` (igualdad y hash) y enmascaramiento de `effective_bound_mrt_mask`.
- `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`: `CbFormatCaps`, `GuestDrawCmd::cb_vk_formats`, `Cb0Surface::format`, `Cb0CaptureMetrics` ampliado, promocion monotona en `ensure_cb0_surface`/`ensure_uav_surface` con retiro diferido e invalidacion T# (`1ULL`), staging FP16 mediante buffer temporal cacheable + `memcpy` + `vmaFlushAllocation` acotado, pre-pass `uav_max_extents` unido y readback multiformato.
- `cpp/main.cpp`: self-check Debug `run_cb_format_self_check`, pre-pass `batch_va_fmt` (saltando `vs_pgm == 0 || ps_pgm == 0` y `dup_va`), paso de `cb_vk_formats` y log ampliado de `Cb0CaptureMetrics`.

## 4. Auditoria del `git diff` y hallazgos cerrados (`BLK-071`)

La segunda auditoria dedicada de `@arquitecto` (`ses_d566f8a1effe2tEea5q2EDTFmB`, via `ask_antigravity.ps1`) confirmo 5 defectos reales mas 1 cuello de rendimiento en el upload `T#` FP16, todos corregidos antes de este checkpoint:

- Fuente unica de formato MRT: `cb_vk_formats` viaja en `GuestDrawCmd`, `batch_va_fmt` omite draws sin shaders o `dup_va`, `vk_lifted_pipeline.cpp` enmascara `effective_bound_mrt_mask`, `supports_transfer_dst_` vuelve a exigir `supports_r8g8b8a8_unorm` y el fallback `single-draw` fija `VK_FORMAT_R8G8B8A8_UNORM`.
- Invalidacion T# en `ensure_cb0_surface`: uso del centinela `1ULL` (`< 0x10000`) para impedir cache-hit y permitir que `clear_tex_slot_if_dirty` ejecute `vkCmdClearColorImage`.
- `f32_to_f16`: corregido `|` por `+` para propagar el carry de redondeo, con verificacion `f32_to_f16(1.9999f) == 0x4000u` en el self-check Debug.
- `trace_pending`: eliminado el doble swizzle BGRA sobre `decode_pixel_to_linear_rgba` y alineada la rama `already_srgb` con `capture_last_cb0_to_png`.
- Metricas lineales: seguimiento `any_finite[3]` por canal en `trace_pending` y `capture_last_cb0_to_png` para evitar `±FLT_MAX` en pixeles `NaN`/`Inf`.
- Staging `T#` FP16 y `WASAPI drops`: conversion `u8 -> f16` en buffer `thread_local` cacheable antes de un unico `memcpy` a memoria WC y `vmaFlushAllocation(staging_off, single_bytes)`. Con esto, `WASAPI drops` bajo de `2400` a `0` en Release 45 s.

## 5. Resultados de validacion secuencial

| Puerta | Comando / Log | Resultado |
| --- | --- | --- |
| Tests Rust | `cargo test --workspace` | `106/106` (`8+55+16+27`), `0` warnings |
| Debug `--run` | `scripts\build.cmd --run` (`p23_b1_fix_debug_run.log`) | `EXIT=0`, `0` warnings, `Validation: ON`, `[SelfCheck] cb_format=OK`, `SMOKE TEST OK` |
| Debug ventana (frio ABI v22) | `p23_b1_debug_win_smoke.log` | `EXIT=0`, `validation_msgs=0`, `frames=319`, `undrained_drops=(0,1346,0)` por compilacion en frio |
| Debug ventana (caliente ABI v22) | `p23_b1_fix_debug_win_smoke.log` | `EXIT=0`, `YVKC hit: 3745760 B`, `frames=734`, `cb0_surfaces=108`, `guest_pipes=25/25+cs=87/87`, `undrained_drops=(0,0,0)`, `snap_miss=(0,0)`, `cap_drops=(0,0)`, `validation_msgs=0` |
| Release build | `scripts\build.cmd --release` (`p23_b1_fix_release_build.log`) | `EXIT=0`, `0` warnings |
| Release 45 s (pre-fix WC) | `p23_b1_release_win45s.log` | `EXIT=0`, `frames=4591`, `cb0_blits=2297`, `WASAPI drops=2400`, `underruns=186`, `validation_msgs=0` |
| Release 45 s (post-fix WC) | `p23_b1_fix_release_win45s.log` | `EXIT=0`, `frames=4639`, `cb0_blits=2342`, `cb0_surfaces=117`, `guest_pipes=25/25+cs=95/95`, `WASAPI drops=0`, `underruns=212`, `undrained_drops=(0,0,0)`, `snap_miss=(0,0)`, `cap_drops=(0,0)`, `validation_msgs=0` |

## 6. Evidencia CB0 HDR frente a `pre-v0.23`

- `pre-v0.23` (`R8G8B8A8_UNORM`): captura CB0 plana `(0,0,0)` por cuantizacion de `{0,1,2}` sRGB (`<= 0.000607` lineal `< 0.5/255`).
- Fase 23 Bloque 1 (`fmt=RGBA16_SFLOAT`, `p23_b1_fix_release_win45s.log`):
  - `nonzero_pixels=2027177/2073600`
  - `linear_nonzero=2073600` (100% de pixeles con senal lineal no nula)
  - `non_dominant=96851 [4.67067%]`, `unique_rgb=3`, `dom_rgb=(2,2,2)`
  - `min_rgba=(0,0,0,255)`, `max_rgba=(2,2,2,255)`
  - `min_lin=(-0.000691891,-0.000691891,-0.000691891)`
  - `max_lin=(0.000531197,0.000531197,0.000531197)`
  - `bbox=[0,0..1919,1079]`
- Los `46423` pixeles con `linear_nonzero` pero `sRGB=0` corresponden exactamente a valores lineales FP16 negativos clampeados a `0` al convertir a sRGB.

## 7. Pendiente para Bloque 2

- Intercalado `draw <-> dispatch` por `op_seq`.
- Diagnostico de `DB_Z_INFO=0x0` (`DIAGNOSTICO PARCIAL`).
- `CB_BLEND1..7_CONTROL` por MRT.
- Higiene secundaria: eviccion LRU en `cb0_surface_cache_` (`256u`), alineacion de reset de slots en `render_frame()`, revision de `ind_miss` aguas arriba y validacion Release 120 s sin traza para el cierre completo de Fase 23.
