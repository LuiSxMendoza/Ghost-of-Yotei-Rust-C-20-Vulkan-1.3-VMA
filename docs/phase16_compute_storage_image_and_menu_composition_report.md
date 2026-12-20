# Fase 16 — Escritura GPU en Compute (`storageImage` / SSBO RW), GPU Surface Cache Unificado y Composición Real en `CB0`

**Fecha:** 2026-12-20  
**Base:** `pre-v0.16` (commit `46f6d03`)  
**Estado:** Completada y validada (75/75 tests Rust, 4 puertas Debug + Release 120 s con `validation_msgs=0`, `WASAPI drops=0`, salida no uniforme confirmada en `phase16_cb0_capture.png`).

---

## 1. Resumen ejecutivo

La Fase 16 cierra el ciclo de escritura GPU en Compute Shaders RDNA2 y su encadenamiento hacia el pipeline gráfico sobre `CB0=0x5056b90000`, logrando por primera vez composición real no uniforme en el render target principal post-splash sin regresar el pipeline de audio ATRAC9/WASAPI ni la validación Vulkan 1.3:

- **Escritura UAV en `rust/shader-lifter/` (`LIFTER_ABI_VERSION=5`):** soporte de `MimgOp::Store` (`IrOp::StoreImage2D` vía `Set 0` binding 3 `storageImage` `RGBA8` + `OpImageWrite`) y `MubufOp::Store*` (`IrOp::StoreSsboU32` vía `Set 0` binding 0 SSBO RW) restringidos a `ShaderStage::Compute`, ampliación de `sgpr` a 108 (`VCC_LO`/`VCC_HI`), corrección de mapeo VOP2 `32`/`33` (`FmamkF32`/`FmaakF32`) y propagación de `uses_storage_image` en `IrStats` / `YoteiLiftStats`.
- **GPU Surface Cache unificado (`VkSwapchain` + `VkLiftedPipeline`):** `Set 0` ampliado a 4 bindings (`V#` SSBO RW 64 KiB, `T#`/`S#` sampler, `SMEM`/SRT SSBO 4 KiB y `storageImage` `RGBA8`), gestión unificada de superficies `CB0` y UAV (`cb0_surface_cache_` hasta 64 entradas, `ensure_uav_surface()` con `VK_IMAGE_USAGE_STORAGE_BIT`), barreras `vkCmdPipelineBarrier2` CS->FS y `colorWriteMask = 0` para Pixel Shaders sin exportación de color (`export_count == 0`, p. ej. `PS=0x8000413e00`).
- **Protección de composición en `CB0=0x5056b90000`:** preservación del render target principal en `ensure_cb0_surface()` frente a pases auxiliares de menor resolución, filtrado en `record_dispatch` (`pm4.rs`) y `cpp/main.cpp` para impedir que Compute Shaders de solo lectura secuestren texturas pobladas en RAM (como `0x9000020000`) como UAV vacíos, y priorización en `pick_best_tsharp` por `(in_gpu_written_surfaces, in_ram_nonzero, area)`.
- **Captura objetiva post-splash (`phase16_cb0_capture.png`):** `nonzero_pixels=2.073.528/2.073.600`, `non_dominant=2.053.935 (99.0516%)`, `unique_rgb=295`, `min_rgba=(0,0,0,255)`, `max_rgba=(255,255,255,255)`, `bbox=[0,0..1919,1079]`.

---

## 2. Diagnóstico forense y causas raíz resueltas

La auditoría forense post-splash identificó cuatro bloqueos encadenados que mantenían `CB0=0x5056b90000` en negro uniforme:

1. **Compute Shaders sin escritura UAV en SPIR-V:** productores reales como `CS=0x8000399500`, `CS=0x8000413c00`, `CS=0x8000255d00`, `CS=0x80003ea400` (`MimgOp::Store`) y `CS=0x2b0c3a08200` (`MubufOp::Store*`) no emitían `OpImageWrite` ni escrituras RW al SSBO. Además, `sgpr` (106 entradas) ignoraba `s106`/`s107` (`VCC_LO`/`VCC_HI`) y los opcodes VOP2 `32`/`33` estaban desalineados.
2. **Destrucción/borrado de `CB0=0x5056b90000` entre pases auxiliares:** al recibir draws auxiliares de menor tamaño (`256x256`, `960x540`) sobre la misma dirección `0x5056b90000`, `ensure_cb0_surface()` retiraba la superficie `1920x1080` y la recreaba con `LOAD_OP_CLEAR`.
3. **Sobrescritura en negro por Pixel Shaders sin exportación de color:** pipelines de solo profundidad/auxiliares con `fs_st.export_count == 0` (p. ej. `PS=0x8000413e00`) escribían `(0,0,0,1)` sobre `CB0` al mantener `colorWriteMask = RGBA`.
4. **Secuestro de texturas pobladas en RAM como UAV vacíos:** `CS=0x800040ca00` referenciaba la textura `0x9000020000` (`64x64`, poblada en RAM CPU y muestreada después por `PS=0x80003f9b00`) y `record_dispatch` la registraba en `gpu_written_surfaces`, creando una imagen UAV vacía (`nz=0/4096`) en `cb0_surface_cache_` que bloqueaba su subida desde RAM.

---

## 3. Cambios implementados por capa

| Capa | Archivos | Cambios principales |
| --- | --- | --- |
| Shader Lifter (`ABI v5`) | `rust/shader-lifter/src/{cache_key,rdna2_decode,ir,spirv_emit,lib}.rs` | `LIFTER_ABI_VERSION=5`; `IrOp::StoreImage2D` (`Set 0` binding 3 `storageImage` `RGBA8` + `OpImageWrite`) e `IrOp::StoreSsboU32` (binding 0 SSBO RW) en `Compute`; `sgpr` a 108 (`VCC_LO`/`VCC_HI`); fix VOP2 `32`/`33`; `IrStats::uses_storage_image`; test `fase16_compute_uav_storage_image_and_rw_ssbo_validate` validado con `spirv-val.exe`. |
| PM4 + FFI | `rust/hle/src/pm4.rs`, `rust/ffi/src/lib.rs` | `compute_num_threads` (`threads_x/y/z`) en `Pm4DispatchEvent`; registro `gpu_written_surfaces` excluyendo texturas pobladas en RAM (`0x9000020000`); `pick_best_tsharp` por `(in_gpu_written_surfaces, in_ram_nonzero, area)`; `YoteiLiftStats::uses_storage_image`; test `fase16_dispatch_captures_compute_num_threads`. |
| Pipelines Vulkan 1.3 | `cpp/gpu-vk/vk_lifted_pipeline.{hpp,cpp}` | `Set 0` de 4 bindings (incl. `VK_DESCRIPTOR_TYPE_STORAGE_IMAGE`); `colorWriteMask = 0` cuando `fs_st.export_count == 0`; `get_or_compile_guest_compute(..., bool* out_writes_uav)` cacheando `writes_storage_image`. |
| GPU Surface Cache + Presentación | `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`, `cpp/main.cpp` | `cb0_surface_cache_` unificado (64 entradas) con `ensure_uav_surface()` (`VK_IMAGE_USAGE_STORAGE_BIT`), barreras `vkCmdPipelineBarrier2` CS->FS y respaldo `rdna2_uav_image_`; preservación de `CB0` cuando `!is_storage_uav && width >= req_w && height >= req_h`; enlace UAV en `cpp/main.cpp` condicionado a `cs_writes_uav`; `kMaxRdna2SlotsPerFrame = 64`; captura `phase16_cb0_capture.png`. |

---

## 4. Validación y métricas

### 4.1 Tests Rust (`cargo test --workspace`)

- **75/75 tests aprobados** sin warnings (`8` en `yotei-ffi`, `40` en `yotei-hle`, `16` en `yotei-loader`, `11` en `yotei-shader-lifter`, incluyendo validación `spirv-val.exe --target-env vulkan1.3` para los módulos Compute UAV y gráficos reales).

### 4.2 Cuatro puertas Debug (`VK_LOADER_LAYERS_DISABLE=~implicit~`)

| Puerta | Resultado | Métricas clave |
| --- | --- | --- |
| `scripts\build.cmd --run` | `EXIT_CODE=0`, `SMOKE TEST OK` | Compilación Debug limpia + 75/75 tests + `validation_msgs=0`. |
| `--boot-probe` | `EXIT_CODE=0`, `BOOT PROBE OK` | `total_global=1.026`, `fallbacks=0`. |
| `--boot-probe --lle-libc --threads --target-flips 30` | `EXIT_CODE=0`, `BOOT PROBE OK` | `flips=30`, `PM4=53.047`, `scePthreadCreate=35`, `fallbacks=0`, `writes_rejected=0`. |
| `--boot-window-smoke --lle-libc --threads --target-flips 20` | `EXIT_CODE=0`, `BOOT WINDOW OK` | `958` frames Vulkan (`cb0_blits=151`, `cb0_surfaces=16`, `pm4_draws_vk=489`, `pm4_dispatches_vk=2.473`, `guest_pipes=22/22+cs=87/87`, `uav_writes=320`, `chain_hits=115`, `tsharp_uploads=86`), `validation_msgs=0`, `fallbacks=0`, `writes_rejected=0`. |

### 4.3 Corrida Release 120 s (`--boot-window --auto-close --timeout-ms 120000`)

- **Salida y validación:** `EXIT_CODE=0`, `BOOT WINDOW OK`, `validation_msgs=0`, `fallbacks=0`, `writes_rejected=0`.
- **Vulkan 1.3 y GPU Surface Cache:** `18.198` frames presentados (`guest_blits=3.060`, `cb0_blits=14.890`, `cb0_surfaces=18`, `pm4_draws_vk=14.370 [guest=14.370]`, `pm4_dispatches_vk=82.520 [guest=82.520]`, `guest_pipes=22/22+cs=95/95 hits=96.773`, `pm4_desc_binds=96.890`, `uav_writes=12.229`, `chain_hits=3.693`, `tsharp_uploads=2.880`).
- **Captura `phase16_cb0_capture.png`:** `nonzero_pixels=2.073.528/2.073.600`, `non_dominant=2.053.935 (99.0516%)`, `unique_rgb=295`, `dom_rgb=(208,208,208)`, `min_rgba=(0,0,0,255)`, `max_rgba=(255,255,255,255)`, `bbox=[0,0..1919,1079]`.
- **Vídeo, VFS y PM4:** `VideoOut flips=540`, `Videodec2 frames_decoded=582` (`1920x1080`, `flush=3`, `reset=2`), `VFS opens_ok=49 unique=16 bytes_read=81.877.081`, `PM4 RDNA2 total=1.228.536` (`ib_followed=36.377`), `scePthreadCreate=35`.
- **Audio ATRAC9 / WASAPI (sin regresiones):** `AudioOut2 blocks=16.049`, `nonzero=3.067`, `peak=0.533`, `AJM at9_sf_ok=4.458`, `WASAPI pushed=4.108.544`, `played=4.108.544`, **`drops=0`**.
