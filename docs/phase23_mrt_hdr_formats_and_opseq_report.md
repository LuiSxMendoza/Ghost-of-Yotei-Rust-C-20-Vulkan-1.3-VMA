# Informe de Fase 23 — Formatos reales RDNA2 / HDR FP16 por MRT e intercalado `op_seq`

- Version base: `pre-v0.23` (`d4b0035`, rama `master`)
- Estado: Fase 23 cerrada (Bloque 1 en `518922f` y Bloque 2 en cierre definitivo de release `pre-v0.24`)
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

## 7. Bloque 2 — Implementacion (`op_seq`, `CB_BLEND1..7_CONTROL`, `dbOlWdppb4o`)

Sobre el checkpoint local de Bloque 1 (`518922f`), se implementaron los tres frentes del diseno aprobado por `@arquitecto` sin modificar `rust/shader-lifter/` ni `LIFTER_ABI_VERSION` (`22`, `abi=0x7881d0e6f7692661`):

- `rust/hle/src/agc.rs` (`BLK-072`): `hle_agc_build_cx_registers_32` (`dbOlWdppb4o`) escribe `0x0191..=0x01B0` (`SPI_PS_INPUT_CNTL_0..31`, `m_data = 0`) en vez de sobreescribir `0xA001..=0xA020` con ceros; se elimino `write_safe_agc_registers` muerta y se anadio `db_ol_wdppb4o_writes_spi_ps_input_cntl_not_db_regs`.
- `rust/hle/src/pm4.rs` y `rust/ffi/src/lib.rs` (`BLK-073`): agregados `op_seq: u64` y `cb_blend_controls: [u32; 8]` en `Pm4DrawEvent`/`YoteiPm4DrawEvent`, helpers `cb_blend_control`/`cb_blend_controls`/`cb_blend_enabled` (delegando `cb0_blend_enabled()` a `self.cb_blend_enabled(0)`), y 2 pruebas unitarias nuevas (`op_seq_total_order_across_gds_dispatch_draw` y `per_mrt_blend_controls_and_bypass`).
- `cpp/gpu-vk/vk_lifted_pipeline.{hpp,cpp}`: `GfxKey`/`GfxKeyHash` reemplazan el blend escalar por `blend_controls` normalizado por MRT (`normalize_pm4_blend_control`, colapsando bits reservados/redundantes y poniendo a cero MRTs inactivos/enmascarados/`BLEND_BYPASS`), con decodificacion independiente en `blend_atts[0..render_att_count]`.
- `cpp/main.cpp`: drenado consecutivo de las 3 colas PM4 (dispatches, GDS, draws) antes de compilar shaders/decodificar `T#`, propagacion de `op_seq` y `eff_blend_controls` (enmascarando `BLEND_BYPASS`, bit 16 de `CB_COLORn_INFO`).
- `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`: bucle de dos punteros sin asignaciones que mezcla `exec_disp` y `execute_guest_draw_on_cb0` por `op_seq` llamando `flush_gds_until`, barreras `synchronization2` perezosas (`cs_writes_pending_cs`, `cs_writes_pending_gfx`, `gfx_reads_shared_pending`), extraccion de `reset_custom_rdna2_slots()` (en `render_frame()` y `render_guest_frame()`), filtro `dup_va` en el sub-bucle de draws de `uav_max_extents` y desambiguacion `op_seq` en `dispatch_meta`/`draw_meta`/`trace.txt`/`trace_producers.txt`.

## 8. Contra-auditoria de Bloque 2 (`@arquitecto`) y fixes aplicados

La contra-auditoria dedicada del `git diff` (`ses_d56232e64ffe02tabNVnkvaeD4`, `ask_antigravity.ps1`) emitio `DIAGNOSTICO PARCIAL` (por binario Debug previo y ausencia de readback por evento en `meta-only`) y confirmo 6 hallazgos concretos, aplicando todos los fixes minimos:

- `cpp/gpu-vk/vk_swapchain.cpp`: barrera `cs_to_gfx` unificada post-bucle para cubrir tambien Ruta 2 (`draw_lifted_overlay`) cuando el ultimo evento del lote es un dispatch; `flush_gds_until((op_seq == 0u) ? UINT64_MAX : op_seq)` para rutas legadas sin `op_seq`; `VK_PIPELINE_STAGE_2_DRAW_INDIRECT_BIT` y `VK_ACCESS_2_TRANSFER_WRITE_BIT` en `emit_gds_op` (`kind == 2`); guarda `same_event` en `trace_record_producer` evitando que `DB_Z_RD`/`DB_Z_WR` del mismo `op_seq` pisen `prev_*`; `reset_custom_rdna2_slots()` movido antes de `collect_retired_cb0_surfaces(false)`.
- `cpp/main.cpp`: guarda `g_count < drained_gds.size()` antes de avanzar `last_pm4_dma_total`, eliminacion de la clausula obsoleta `pm4.dispatch_count > st->last_pm4_dispatch_seq`, y copia de `eff_blend_controls` (con `BLEND_BYPASS` aplicado) en `cmd_item.blend_controls`.
- `cpp/gpu-vk/vk_lifted_pipeline.cpp`: preservado el contrato legado (`blend_enable == true && blend_control == 0u` con `mrt_blend_controls == nullptr` -> `0x65010504u`) y uso consistente de `effective_bound_mrt_mask` en `active_ps_color_mask`/`bound_i`.
- `rust/hle/src/pm4.rs`: `cb0_blend_enabled()` delega en `self.cb_blend_enabled(0)`.

## 9. Validacion secuencial de cierre (Bloque 2)

| Puerta | Comando / Log | Resultado |
| --- | --- | --- |
| Tests Rust | `cargo test --workspace` | `109/109` (`8+58+16+27`), `0` warnings |
| Traza `meta-only` (pre-fixes) | `p23_b2_meta.log` (`35 s`) | `EXIT=0`, frames `2353` y `2365` con `129` eventos (`24` draws, `105` disps), `mono_op_seq=True`, `26` transiciones, `DB_Z_INFO=0xa0000183`/`0x80000183` (`zvalid=1`), `db_width=0`/`db_height=0`, `cb_ge_8k_count=0`, `dbOlWdppb4o=3106` |
| Puerta 1 Debug `--run` | `p23_b2_final_gate1_run.log` (`VK_LOADER_LAYERS_DISABLE=~implicit~`) | `EXIT=0`, `Validation: ON`, `[SelfCheck] cb_format=OK`, `YVKC hit: 3965874 B`, `SMOKE TEST OK`, `validation_msgs=0` |
| Puerta 2 Debug `--boot-probe` | `p23_b2_final_gate2.log` | `EXIT=0`, `total_global=1026`, `fallbacks=0`, `writes_rejected=0`, `BOOT PROBE OK` |
| Puerta 3 Debug `--boot-probe --lle-libc --threads` | `p23_b2_final_gate3.log` | `EXIT=0`, `total_global=1026`, `fallbacks=0`, `writes_rejected=0`, `BOOT PROBE OK` |
| Puerta 4 Debug `--boot-window-smoke` | `p23_b2_final_gate4.log` (`--auto-close --timeout-ms=45000 --target-flips 20`) | `EXIT=0`, `Validation: ON`, `frames=720`, `guest_blits=365`, `cb0_blits=60`, `cb0_surfaces=108`, `guest_pipes=23/23+cs=87/87`, `at9_sf_ok=246`, `at9_sf_fail=0`, `snap_miss=(0,0)`, `undrained_drops=(0,0,0)`, `cap_drops=(0,0)`, `fallbacks=0`, `writes_rejected=0`, `validation_msgs=0` |
| Release build | `scripts\build.cmd --release` (`p23_b2_final_rel_build.log`) | `EXIT=0`, `0` warnings, `109/109` tests Rust |
| Release 120 s sin traza | `p23_b2_final_rel_notrace_120.log` (`--auto-close --timeout-ms=120000`) | `EXIT=0`, `frames=11478`, `guest_blits=2290`, `cb0_blits=8973`, `cb0_surfaces=117/256`, `pm4_draws_vk=9952`, `pm4_dispatches_vk=67840 [ind_vk=8560, ind_miss=1852]`, `gds_vk=(fill=2238, copy=8097)`, `guest_pipes=23/23+cs=95/95 hits=81841`, `uav_writes=57401`, `chain_hits=109204`, `flips=463`, `frames_decoded=582`, `WASAPI drops=0` (`pushed=3632128 played=3632128`, `underruns=1138`), `peak=0.533`, `at9_sf_ok=3969`, `at9_sf_fail=769`, `VFS opens_ok=45 unique=16 not_found=0 writes_rejected=0 bytes_read=81628249`, `snap_miss=(0,0)`, `undrained_drops=(0,0,0)`, `cap_drops=(0,0)`, `fallbacks=0`, `validation_msgs=0`, `dbOlWdppb4o=12268` |

## 10. Evidencia visual CB0 y pendientes abiertos para Fase 24

- Comparativa de captura `phase21_cb0_capture.png` (`fmt=RGBA16_SFLOAT`):
  - Bloque 1 (`45 s`): `unique_rgb=3`, `min_lin=-0.000691891`, `max_lin=0.000531197`.
  - Bloque 2 (`120 s`, `p23_b2_final_rel_notrace_120.log`): `nonzero_pixels=2073600/2073600`, `linear_nonzero=2073600`, `non_dominant=0 [0%]`, `unique_rgb=1`, `dom_rgb=(255,255,255)`, `min_lin=(0.997559,0.997559,0.997559)`, `max_lin=(0.999023,0.999023,0.999023)`.
  - El usuario observo cortes dinamicos en vivo sobre la pantalla blanca tras el logo durante la ejecucion; el frame final quedo uniforme en `~0.998`. La causa exacta requiere captura con readback por evento (`op_seq`).
- Throughput: `frames=11478` frente a `pre-v0.23` (`13561`) y `flips=463` frente a `498`; coherente con las `26` transiciones reales `CS <-> GFX` por frame y `guest_pipes=23/23+cs=95/95` (holgado respecto al cap `256u`).
- Higiene y pendientes diferidos a Fase 24:
  - Captura con readback por evento (`op_seq`) alrededor del frame `2353` para aislar que pase lleva la imagen a `~0.998`.
  - Drenado atomico unico en FFI (`yotei_runtime_pm4_drain_batch`) para cerrar la ventana teorica de torn snapshot entre los 3 locks de `runtime.dispatcher`.
  - Mapeo del registro Oberon real de dimensiones de depth (`db_width`/`db_height`) al abrir el bloque de Depth Buffer.
  - Eviccion LRU en `cb0_surface_cache_` (`256u`) e investigacion profunda de `ind_miss` (`1852` en 120 s).
- Nota de gobernanza: `RESIDUAL_HITS=0` para `[SONDA` en `cpp/` y `rust/`; `git ls-files` limpio sin `yotei_core.h` ni `Reporte fin de Fase.MD`. Fase 23 cerrada con actualizacion de `README.md`, `ESTADO_PROYECTO.md`, `CHANGELOG.md`, `SIGUIENTE_PASO.md` y `SESION_ACTUAL.md` para el corte y publicacion gobernada de `pre-v0.24`.
