# Fase 32: Clear de DepthSurface/HTILE, sub-SRT PBR, endurecimiento indirecto y diagnostico raiz 3D

- Base de trabajo: `pre-v0.32` (`7ef8ac2`, rama `master`, publicado como `pre-v0.33`)
- ABI de shaders vigente: `LIFTER_ABI_VERSION=33` (`abi=0xd1b943c27b0b4bb2`, validado con `spirv-val.exe --target-env vulkan1.3`)
- Auditorias `@arquitecto`: `ses_d36743099ffe4NiktWzegABeei` (auditoria inicial Fase 32), `ses_d3607917cffefsb65wHp2Pl9wy` (regresion visual y drenaje), `ses_d33fee9bdffdpBAkXA2XEPJOXi` (diagnostico escena 3D lavada en blanco), `ses_d33fee9bdffek4PqYzHkfrvjNd` (diagnostico timeout GPU 5 s en R3) y `ses_d33734445ffemyBSleRr7LSJFq` (diagnostico raiz `0x5002870000` en `~1.0` y lavado `0x5063c20000`)
- Tests Rust: 151/151 (11 `yotei-ffi` + 85 `yotei-hle` + 16 `yotei-loader` + 39 `yotei-shader-lifter`, 0 fallos, 0 warnings)
- Decision de cierre (rama de congelamiento ABI v33): consolidar el codigo ABI-neutral validado (Bloques A, B, C, pacing, WASAPI y `kMaxWait=15000 ms`) y diferir a Fase 33 el arreglo estructural de la escena 3D (probable `LIFTER_ABI_VERSION=34`)
- Ultima actualizacion: 2026-12-31

## 1. Resumen ejecutivo

La Fase 32 ejecuta tres bloques ABI-neutrales sobre `pre-v0.32` manteniendo bit-identico `LIFTER_ABI_VERSION=33` (`abi=0xd1b943c27b0b4bb2`) y aisla con evidencia directa de trazas la causa raiz que mantiene la escena 3D post-`CROSS` lavada en blanco:

- Bloque A (clear por frame de `DepthSurface` / `HTILE`):
  - Seguimiento en `rust/hle/src/pm4.rs` de `REG_DB_RENDER_CONTROL` (`0xA000`), mapa acotado `known_htile_to_depth` (`<= 64`), `known_depth_vas`, `pending_db_clear_flags` y contadores `db_clear_hits` (`[DB_RENDER_CONTROL, DMA_FILL, CS_HTILE]`).
  - Propagacion de `db_clear_mask` por FFI hacia `cpp/gpu-vk/vk_swapchain.cpp` para emitir `vkCmdClearDepthStencilImage` selectivo por mascara depth/stencil sin alterar `REG_DB_DEPTH_CLEAR` (`0.0f`), `decode_pm4_compare_op`, `pick_ds` ni `kDepthToRgba16fSpv`.
  - Nuevo test unitario `fase32_db_clear_tracking_reg_dma_cs_htile_and_indirect_64k` en `rust/hle/src/pm4.rs`.

- Bloque B (resolucion sub-SRT PBR en G-Buffer, ABI v33 neutral):
  - Recoleccion en `rust/shader-lifter/src/ir.rs` de metadatos paralelos `sampled_tex_parent_srt_dwords` y `sampled_tex_parent_is_ud` preservando intacto el orden de `tsharp_slot_map` y el SPIR-V generado.
  - Enlace por etapa VS/PS en `cpp/gpu-vk/vk_lifted_pipeline.{hpp,cpp}` y `cpp/main.cpp`, incluyendo el fix `slot_from_vs` con lectura del snapshot `PM4_VS_SRT_SNAP_KEY` (`-100`) y fallback limpio al submit-time PM4 cuando el anillo dinamico recicla un puntero sub-SRT.
  - Nuevo test unitario `fase32_sub_srt_tsharp_metadata_is_abi_v33_neutral` validado con `spirv-val.exe --target-env vulkan1.3`.

- Bloque C (endurecimiento indirecto, pacing, WASAPI y espera GPU):
  - Cobertura `IT_SET_BASE` ampliada a 32 KiB en `rust/hle/src/pm4.rs`, `inline_data` ampliado a 256 B en una sola op con `PM4_GDS_OP_FLAG_INDIRECT_HINT` y `register_gpu_ssbo_hint_range` acotado a 256 KiB.
  - Fallback CPU->SSBO acotado y sin contaminacion de `known_indirect_pages_` para `DispatchIndirect`, `DrawIndirect` y `DrawIndexedIndirectMulti` en `cpp/gpu-vk/vk_swapchain.cpp`, junto con clamps anti-TDR (`std::min(idx_cnt, 262144u)`) y desglose forense `ind_miss(buf, zero, idx0)` que confirma `buf=0` en todas las corridas.
  - Pacing cooperativo ajustado a `disp_pct >= 65` en `rust/hle/src/video_out.rs`, anillo WASAPI ampliado a `48000` frames (`1000 ms`, pre-buffer `200 ms`, re-buffer `150 ms` sobre buffer compartido de `40 ms`) en `cpp/audio/wasapi_audio_out.{hpp,cpp}` y elevacion de `kMaxWait` de `5000 ms` a `15000 ms` en `wait_fence_pumped` (`cpp/gpu-vk/vk_swapchain.cpp:9364`) para absorber picos GPU de la transicion 3D sin falsos timeouts.

## 2. Decision de congelamiento ABI v33 y diagnostico raiz 3D para Fase 33

Las auditorias `ses_d33fee9bdffdpBAkXA2XEPJOXi` y `ses_d33734445ffemyBSleRr7LSJFq` sobre las trazas limpias 3D (`p32_r4_3d_trace4/trace.jsonl`) confirmaron que un parche aislado sobre el aliasing de `0x5063c20000` solo cambiaria el fondo blanco lavado por negro mientras persista la cadena raiz en profundidad, VS e iluminacion diferida:

- Profundidad `0x5002870000` atascada en `0.999512..1.0`:
  - Pese a que Bloque A ejecuta clears PM4 reales (`ds_clr pm4=1089..2515`), `0x5002870000` llega con valores `~1.0` tras el Z-prepass (`dm[0..87]`) y G-Buffer (`dm[..216]`), y `pending_db_clear_flags` puede perderse ante `undrained_drops` (`rust/hle/src/pm4.rs:6229,6260-6267`).
  - Es necesario auditar en Fase 33 los Vertex Shaders del Z-prepass (`0x8021f97500`, `0x8025c50400`, `0x8021f51500`) y G-Buffer (`0x80323b5f00`, `0x80322ea600`, `0x8025beea00`), los registros `PA_CL_VPORT_ZSCALE` (`0xA113`), `PA_CL_VPORT_ZOFFSET` (`0xA114`), `PA_CL_CLIP_CNTL` (`0xA204`) y el diagnostico de `vsh=[0;16]` (probable `LIFTER_ABI_VERSION=34`).

- Aliasing `UAV2D -> CB0` en `0x5063c20000` y deferred lighting en cero:
  - El paso `UAV2D dfmt=0x16 -> CB0 fmt=6/12` sobre `0x5063c20000` requiere limpieza selectiva en `cb0_surface_cache_` sin borrar pases de color consecutivos, y separar `primary_va` de `dc.cb0_addr` en `cpp/gpu-vk/vk_swapchain.cpp:6556`.
  - Los dispatches de iluminacion diferida `DISP #20..#28` corren con `grid=[0,0,0]` y `cs=0x8000417600` (`op=2787151`) queda pendiente de auditoria dedicada en Fase 33.

## 3. Cambios por archivo (12 archivos de codigo)

- `rust/hle/src/pm4.rs`: Bloque A (`REG_DB_RENDER_CONTROL`, `known_htile_to_depth`, `known_depth_vas`, `pending_db_clear_flags`, clears DMA/CS HTILE), Bloque C (`IT_SET_BASE` 32 KiB, `inline_data: [u8; 256]`, `PM4_GDS_OP_FLAG_INDIRECT_HINT`, rango SSBO 256 KiB) y test `fase32_db_clear_tracking_reg_dma_cs_htile_and_indirect_64k`.
- `rust/hle/src/video_out.rs`: umbral de pacing cooperativo por dispatches ajustado de `disp_pct >= 80` a `disp_pct >= 65`.
- `rust/shader-lifter/src/ir.rs`: recoleccion ABI-neutral de metadatos sub-SRT (`sampled_tex_parent_srt_dwords`, `sampled_tex_parent_is_ud`) sin alterar `tsharp_slot_map` ni el SPIR-V.
- `rust/shader-lifter/src/lib.rs`: test unitario `fase32_sub_srt_tsharp_metadata_is_abi_v33_neutral` con verificacion de determinismo y `spirv-val`.
- `rust/ffi/src/lib.rs`: exposicion FFI de `db_clear_mask`, `db_clear_hits`, `flags` indirecto, `inline_data: [u8; 256]` y metadatos sub-SRT en `YoteiLiftStats`.
- `cpp/gpu-vk/vk_lifted_pipeline.{hpp,cpp}`: propagacion de `sampled_tex_parent_srt_dwords` y `sampled_tex_parent_is_ud` (bit 7 `slot_from_vs`) en pipelines graficos y compute.
- `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`: clears selectivos depth/stencil por `db_clear_mask`, endurecimiento Bloque C (fallback CPU->SSBO acotado, clamps `262144u`, telemetria `ds_clr` e `ind_miss(buf,zero,idx0)`) y `kMaxWait=15000 ms` en `wait_fence_pumped`.
- `cpp/main.cpp`: resolucion sub-SRT en `resolve_tsharp_slot` con soporte `slot_from_vs` (`PM4_VS_SRT_SNAP_KEY=-100`), propagacion `db_clear_mask` y telemetria extendida.
- `cpp/audio/wasapi_audio_out.{hpp,cpp}`: anillo `48000` frames (`1000 ms`), `kPrebufferFrames=9600` (`200 ms`) y `kRebufferFrames=7200` (`150 ms`).
- Archivos de codigo intocables preservados sin cambios: `rust/shader-lifter/src/spirv_emit.rs` y `cpp/abi-sys/guest_threads.cpp`.

## 4. Validacion y comparativa A/B frente a `pre-v0.32`

### Puertas secuenciales de cierre

- Higiene: `RESIDUAL_HITS=0` para sondas temporales en `cpp/` y `rust/`, `git ls-files` limpio (`LEAKED_FILES=0`), `Reporte fin de Fase.MD` ignorado por `.gitignore:25`.
- `cargo test --workspace`: 151/151 ok (`11 ffi + 85 hle + 16 loader + 39 shader-lifter`), 0 fallos, 0 warnings (`p32_close2_cargo_test.log`).
- Debug Gate 1 (`scripts\build.cmd --run`, `VK_LOADER_LAYERS_DISABLE=~implicit~`): `Validation: ON`, `SMOKE TEST OK`, `abi=0xd1b943c27b0b4bb2`, `EXIT=0` (`p32_close2_gate1_debug.log`).
- Debug Gate 2 (`--boot-probe`): `BOOT PROBE OK`, `fallbacks=0`, `EXIT=0` (`p32_close2_gate2_debug.log`).
- Debug Gate 3 (`--boot-probe --lle-libc --threads`): `BOOT PROBE OK`, `fallbacks=0`, `EXIT=0` (`p32_close2_gate3_debug.log`).
- Debug Gate 4 (`--boot-window-smoke --auto-close --timeout-ms=45000`): `Validation: ON`, `validation_msgs=0`, `fallbacks=0`, `undrained_drops=(0,0,0)`, `snap_miss=(0,0)`, `cap_drops=(0,0)`, `cap_hits=(0,0)`, `EXIT=0` (`p32_close2_gate4_debug.log`).
- Release build (`scripts\build.cmd --release`): 0 warnings, `EXIT=0` (`p32_close2_build_release.log`).
- Estabilidad `G:\Ghost of Yotei\pipelines.vkcache`: bit-estable en `70998783 B` con `abi=0xd1b943c27b0b4bb2` (`0 B` de deriva entre `p32_close2_wizard_240s.log` y `p32_close2_wizard_280s.log`).

### Tabla A/B Release (`pre-v0.32` vs Fase 32)

| Metrica | `pre-v0.32` 160 s (`p31_close_rel_160s.log`) | Fase 32 160 s (`p32_close_rel_160s.log`) | `pre-v0.32` `--auto-wizard` 240 s (`p31_close_rel_autowiz_240s.log`) | Fase 32 `--auto-wizard` 240 s (`p32_close2_wizard_240s.log`) | Fase 32 `--auto-wizard` 280 s (`p32_close2_wizard_280s.log`) |
| --- | --- | --- | --- | --- | --- |
| `EXIT` / `validation_msgs` | `0` / `0` | `0` / `0` | `0` / `0` | `0` / `0` | `0` / `0` |
| `fallbacks` (traza) | `0` | `0` | `0` | `0` | `0` |
| Pulsos `CROSS` / `frames` / `swaps` | `0` / `6816` / `6812` | `0` / `6584` / `6582` | `10` / `6991` / `6623` | `5` / `8219` / `8131` | `9` / `6976` / `6705` |
| `pm4_draws_vk` (`z_only`, `ind_vk`, `ind_multi`) | `97372` (`4714`, `0`, `0`) | `115037` (`22815`, `0`, `0`) | `367008` (`160720`, `45339`, `4122`) | `262457` (`104866`, `15116`, `965`) | `255987` (`113420`, `41321`, `3353`) |
| `ds_clr` (`init`, `pm4`, `hits`) | n/d | `4247` (`3302`, `945`, `[0,0,11370]`) | n/d | `6792` (`4611`, `2181`, `[0,0,17153]`) | `2921` (`1832`, `1089`, `[0,0,6804]`) |
| `draw ind_miss` (`buf`, `zero`, `idx0`) | `0` | `0` (`0`, `0`, `0`) | `1206` | `10` (`0`, `10`, `0`) | `1627` (`0`, `1627`, `0`) |
| `pm4_dispatches_vk` (`ind_vk`, `disp ind_miss`) | `683478` (`76436`, `3140`) | `710140` (`73474`, `1593` `buf=0`) | `1031597` (`74443`, `574`) | `1128877` (`103175`, `1607` `buf=0`) | `614000` (`47016`, `829` `buf=0`) |
| `ssbo_cache (bufs, mem_ops)` | `(328, 28283)` | `(348, 23439)` | `(1109, 165484)` | `(630, 70878)` | `(1146, 56222)` |
| `undrained_drops (draw, disp, gds)` | `(0, 37010, 0)` | `(0, 59356, 0)` | `(166018, 285558, 0)` | `(31055, 249957, 0)` | `(205807, 272792, 0)` |
| `guest_pipes` (`gfx + cs`) / `cap_hits` | `82+126` / `(0,0)` | `92+128` / `(0,0)` | `724+408` / `(0,0)` | `184+382` / `(0,0)` | `315+399` / `(0,0)` |
| `WASAPI drops` / `underruns` | `0` / `1` | `0` / `1` | `0` / `23` | `0` / `5` | `0` / `6` |
| `snap_miss` / `cap_drops` | `(0,0)` / `(0,0)` | `(0,0)` / `(0,0)` | `(0,0)` / `(0,0)` | `(0,0)` / `(0,0)` | `(0,0)` / `(0,0)` |

Nota comparativa: en Release 160 s se mantienen `WASAPI drops=0`, `underruns=1` y UI 4K nitida (`p32_close_rel160_preview.png`), recortando `disp ind_miss` de `3140` a `1593` (-49.3%) con `buf=0`. En `--auto-wizard`, los `WASAPI underruns` caen de `23` (`pre-v0.32`) a `5..6` (-73.9%..-78.3%, `drops=0`) y el timeout de `5000 ms` en la transicion 3D queda eliminado con `kMaxWait=15000 ms` (`0` timeouts, `ind_miss buf=0`, `validation_msgs=0`, `EXIT=0`). La escena 3D post-`CROSS #9` (`p32_close2_wiz280_preview.png`) muestra el letterbox superior y el lavado blanco esperado en ABI v33, cuya causa raiz queda entregada para Fase 33.
