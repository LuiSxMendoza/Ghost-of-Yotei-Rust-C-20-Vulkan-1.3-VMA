# Fase 17 — Multi-textura `T#`/`S#` por SRT (`ABI v6`), `LocalSize` Real en Compute y Corrección de `CB0` Intermedios

**Fecha:** 2026-12-20  
**Base:** `pre-v0.17` (commit `383a94f` / Fase 16 `bdc9fd5`)  
**Estado:** Completada y validada (`78/78` tests Rust con `spirv-val.exe`, 4 puertas Debug + Release 120 s con `validation_msgs=0`, `fallbacks=0`, `writes_rejected=0`, `WASAPI drops=0`).

---

## 1. Resumen ejecutivo

La Fase 17 elimina el estampado uniforme de *blue-noise* (`0x9000020000`) sobre `CB0=0x5056b90000`, resuelve los flashes rojo/amarillo iniciales por secuestro de `CB0` auxiliares, eleva la cobertura Compute UAV de `12.229` a `52.235..53.512` escrituras y recupera los slots `T#` de los `CB0` intermedios (`0x506fca0000`, `0x506e8f0000`) mediante cuatro cambios coordinados:

- **Multi-textura `T#`/`S#` en `rust/shader-lifter/` (`LIFTER_ABI_VERSION=6`):** `Set 0` binding 1 pasa de un único `sampler2D` a un arreglo fijo `sampler2D[8]` (`MAX_SAMPLED_TEXTURES = 8`), indexado determinísticamente por origen `SMEM`/SRT de `srsrc` (`collect_sampled_tsharp_slots` + `SampleTex2DComp { slot, .. }`).
- **`LocalSize` real y `WorkgroupId`/`LocalInvocationId` en Compute:** `LiftOptions` recibe `workgroup_size` (derivado de `compute_num_threads`, acotado a `x<=256, y<=256, z<=64, x*y*z<=256`) y `compute_pgm_rsrc2` (`REG_COMPUTE_PGM_RSRC2 = 0x2E13`), emitiendo `EXEC_MODE_LOCAL_SIZE` dinámico y mapeando `LocalInvocationId` en `v0..v2` + `WorkgroupId` en SGPRs desde `user_sgpr` cuando `tgid_x/y/z_en` están activos.
- **Banco residente `rdna2_tex_images_[8]`, deduplicación y selección estable de `CB0` (`cpp/gpu-vk/` + `cpp/main.cpp`):** `VkLiftedPipeline` amplía binding 1 a `descriptorCount = 8`, cachea Compute por `(cs_addr, wg_x, wg_y, wg_z, rsrc2)` y propaga `sampled_tex_slots`; `VkSwapchain` enlaza hasta 8 texturas simultáneas con deduplicación por `write_gen` (`rdna2_tex_cached_gens_`) y selecciona el `CB0` presentable por `(resolución, draw_count)`.
- **Índice `reserved` O(log N) en `GuestRangeCache` (`rust/hle/src/guest_heap.rs` + `pm4.rs`):** separa rangos `MEM_RESERVE` (>1 GiB DirectMemory) de `readable`/`writable` sin cachear `MEM_COMMIT` automáticamente (preservando `BLK-040`), eliminando falsos positivos `T#`/`V#` en SRT de `256 B` y recuperando superficies GPU intermedias en `0x50xxxxxxxx`.

---

## 2. Diagnóstico forense y causas raíz resueltas

1. **Colapso de multi-textura en `Set 0` binding 1 y `LocalSize(1,1,1)` fijo:** `PS=0x80003f9b00` y otros Pixel Shaders post-splash muestrean múltiples `T#` desde su SRT (`256 B`), pero `ABI v5` exponía un único `sampler2D`, colapsando las lecturas sobre el *blue-noise* `0x9000020000`. En paralelo, los Compute Shaders compilaban con `LocalSize(1,1,1)` ignorando `compute_num_threads` y `COMPUTE_PGM_RSRC2`.
2. **Flashes rojo/amarillo iniciales y blits redundantes:** `last_cb0_rendered_va_` podía ser tomado por pases auxiliares de 1 draw/frame (como `0x5067be0000`), provocando flashes de color en pantalla; además, re-copiar superficies GPU sin comprobar `write_gen` saturaba el bucle de presentación.
3. **Falsos positivos `T#` y `CB0` intermedios sin slots (`slots=0/0`):** al ampliar el escaneo SRT a `256 B`, validar punteros de texturas mediante `VirtualQuery` generaba >1.5M de misses en `GuestRangeCache` y descartaba descriptores GPU en `MEM_RESERVE` (como `0x506fca0000` y `0x506e8f0000`).

---

## 3. Cambios implementados por capa

| Capa | Archivos | Cambios principales |
| --- | --- | --- |
| Shader Lifter (`ABI v6`) | `rust/shader-lifter/src/{cache_key,ir,spirv_emit,lib}.rs` | `LIFTER_ABI_VERSION=6`; `sampler2D[8]` en `Set 0` binding 1; `collect_sampled_tsharp_slots` + `SampleTex2DComp { slot }`; `LiftOptions` (`workgroup_size`, `compute_pgm_rsrc2`) con `EXEC_MODE_LOCAL_SIZE` dinámico y `LocalInvocationId`/`WorkgroupId`; test `fase17_multitex_sampler_array_and_dynamic_localsize_validate` validado con `spirv-val.exe`. |
| HLE PM4 + Heap + FFI | `rust/hle/src/{pm4,guest_heap}.rs`, `rust/ffi/src/lib.rs` | `REG_COMPUTE_PGM_RSRC2 = 0x2E13`, `MAX_EVENT_TSHARPS = 8`, escaneo SRT `256 B` (`SRT_DWORDS_MAX = 64`), `tsharps[8]` + `tsharp_slot_count`; índice `reserved` en `GuestRangeCache` (`register_guest_reserved_range`, `is_guest_mapped_address`, `is_guest_readable_cached`) y `is_valid_guest_resource_addr`; FFI `yotei_runtime_copy_event_tsharp_slot_rgba8`, `yotei_runtime_lift_guest_compute_shader` y `sampled_tex_slots`; tests `fase17_srt_256b_multitex_slots_and_compute_rsrc2` y `fase17_guest_range_cache_reserved_index`. |
| Pipelines Vulkan 1.3 | `cpp/gpu-vk/vk_lifted_pipeline.{hpp,cpp}` | `Set 0` binding 1 con `descriptorCount = 8`; `CsKey(cs_addr, wg_x, wg_y, wg_z, rsrc2)`; propagación de `sampled_tex_slots` en `get_or_compile_guest_graphics`. |
| GPU Surface Cache + Presentación | `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`, `cpp/main.cpp` | Banco residente `rdna2_tex_images_[8]`, `bind_sampled_tex_slots` con deduplicación `write_gen`/`rdna2_tex_cached_gens_`, selección de `CB0` principal por `(resolución, draw_count)`, filtrado por `sampled_tex_slots`, `vkCmdDispatch` directo con `groups_x/y/z` y captura `phase17_cb0_capture.png`. |

---

## 4. Validación y métricas

### 4.1 Tests Rust (`cargo test --workspace`)

- **78/78 tests aprobados** sin warnings (`8` en `yotei-ffi`, `42` en `yotei-hle`, `16` en `yotei-loader`, `12` en `yotei-shader-lifter`, incluyendo validación `spirv-val.exe --target-env vulkan1.3` sobre `sampler2D[8]` en `PS=0x80003f9b00` y Compute `LocalSize(8,8,1)` + `COMPUTE_PGM_RSRC2`).

### 4.2 Cuatro puertas Debug (`VK_LOADER_LAYERS_DISABLE=~implicit~`)

| Puerta | Resultado | Métricas clave |
| --- | --- | --- |
| `scripts\build.cmd --run` | `EXIT_CODE=0`, `SMOKE TEST OK` | Compilación Debug limpia + `78/78` tests + `validation_msgs=0`. |
| `--boot-probe` | `EXIT_CODE=0`, `BOOT PROBE OK` | `fallbacks=0`, `writes_rejected=0`. |
| `--boot-probe --lle-libc --threads --target-flips 30` | `EXIT_CODE=0`, `BOOT PROBE OK` | `flips=30`, `T#=16.433`, `DRAWS=733/733`, `DISPATCHES=3.567/3.567`, `fallbacks=0`, `writes_rejected=0`. |
| `--boot-window-smoke --lle-libc --threads --target-flips 20` | `EXIT_CODE=0`, `BOOT WINDOW OK` | `validation_msgs=0`, `fallbacks=0`, `writes_rejected=0`. |

### 4.3 Corrida oficial Release 120 s (`--boot-window --auto-close --timeout-ms 120000`)

- **Salida y validación:** `EXIT_CODE=0`, `BOOT WINDOW OK`, `validation_msgs=0`, `fallbacks=0`, `writes_rejected=0`, `Pipeline cache saved: 1.753.784 bytes`.
- **Vulkan 1.3 y GPU Surface Cache:** `17.928` frames presentados (`guest_blits=2.798`, `cb0_blits=14.890`, `cb0_surfaces=58`, `pm4_draws_vk=14.449 [guest=14.449]`, `pm4_dispatches_vk=82.954 [guest=82.954]`, `guest_pipes=22/22+cs=95/95 hits=97.286`, `pm4_desc_binds=97.403`, **`uav_writes=52.235`** [+327% vs Fase 16], **`chain_hits=60.000`** [+1525% vs Fase 16], `tsharp_uploads=3.559`, **`tsharp_cache_hits=56.420`**).
- **Captura `phase17_cb0_capture.png`:** `nonzero_pixels=2.059.440/2.073.600`, `non_dominant=209.456 (10.1011%)`, `unique_rgb=224` (en réplica de verificación 120 s: `unique_rgb=1.521`, `max_rgba=(240,0,224,255)`), sin *blue-noise* repetido ni flashes rojo/amarillo.
- **Vídeo, VFS y PM4:** `VideoOut flips=543`, `Videodec2 frames_decoded=582` (`1920x1080`, `flush=3`, `reset=2`), `VFS opens_ok=49 unique=16 bytes_read=80.304.217`, `PM4 RDNA2 total=1.234.756` (`ib_followed=36.577`, `T#=581.788`), `GuestRangeCache hits=3.450.588 misses=2.186.062`, `libScePad reads=544`, `scePthreadCreate=35` (`fallos=0`).
- **Audio ATRAC9 / WASAPI (sin regresiones):** `AudioOut2 blocks=16.079`, `nonzero=3.067`, `peak=0.533`, `AJM at9_sf_ok=4.464`, `WASAPI pushed=4.116.224`, `played=4.115.456`, **`drops=0`**.

---

## 5. Observación para Fase 18

Tras eliminar el *blue-noise* y recuperar los `CB0` intermedios, la captura `phase17_cb0_capture.png` muestra píxeles del UAV `0x5000860000` junto a un patrón geométrico triangular azul en `CB0=0x5056b90000`. En Fase 18 se investigará el origen de ese patrón (uso de `MimgOp::Load` con coordenadas enteras vs. `SampleTex2DComp` normalizado en `rust/shader-lifter/`, formatos `BCn`/swizzle RDNA2 en `T#` y orden exacto de slots `SRT`), junto con la interacción `libScePad` y la depuración de superframes residuales `inst=2` en `LibAtrac9`.
