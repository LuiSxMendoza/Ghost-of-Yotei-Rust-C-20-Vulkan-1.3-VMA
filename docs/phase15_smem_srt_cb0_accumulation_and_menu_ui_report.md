# Informe Técnico — Fase 15: Constantes `SMEM`/SRT, Pipelines Post-Splash RDNA2 y Acumulación sobre `CB0`

> **Fecha:** 2026-12-19 / 2026-12-20 · **Base:** `pre-v0.15` (`6874947`) · **Rama:** `master`  
> **Estado:** Completada (commit local sin push/tag; pendiente de revisión del coordinador).

---

## 1. Resumen ejecutivo

La Fase 15 consolidó el pipeline gráfico RDNA2 -> SPIR-V 1.6 -> Vulkan 1.3 para los pases post-splash de *Ghost of Yotei* (SDK PS5 9.04), eliminando `DEVICE_LOST`, `117` errores de validación Vulkan 1.3 y el parpadeo entre superficies `CB0`, al tiempo que preservó intacto el audio ATRAC9/AudioOut2/WASAPI (`drops=0`, `peak=0.533`, `at9_sf_ok=4.085` en 120 s).

En la corrida Release de 120 s se ejecutaron **12.364 draws invitados** (`pm4_draws_vk=12364 [guest=12364]`), **70.436 dispatches Compute invitados** (`pm4_dispatches_vk=70436 [guest=70436]`), **22 pipelines gráficos y 95 pipelines compute invitados** compilados y en caché (`hits=82.683`) y **82.800 enlaces de descriptores RDNA2** (`Set 0`: `V#` + `T#`/`S#` + `SMEM`/SRT) con **`validation_msgs=0`**, **`fallbacks=0`** y **`writes_rejected=0`**.

Al mismo tiempo, el diagnóstico forense determinó con precisión la causa por la que `phase15_cb0_capture.png` permanece en negro uniforme `(0, 0, 0, 255)` tras filtrar la textura auxiliar `1x1` (`0x50091c0800`): el pase final `PS=0x80003f9b00` sí ejecuta sus constantes `SMEM`/SRT y muestrea `rdna2_tex_image_` en GPU (antes producía gris plano `(166, 166, 166)` al pasar la textura `1x1` por su curva sRGB), pero las texturas 2D de post-procesado que muestrea (`0x5000860000` `3840x2160 fmt=0x32`, `0x5002870000` `3840x2160 fmt=0x16`, `0x50a70ab000` `256x144 fmt=0x24`) son render targets generados en GPU por Compute Shaders (`MimgOp::Store` / `MubufOp::Store*`) o pases previos con `cb0=0x0` que aún no tienen `storageImage` enlazado en el lifter.

---

## 2. Diagnóstico forense inicial (`YOTEI_PHASE15_DIAG=1`)

Mediante una sonda temporal de 25 s (retirada antes del cierre) se inspeccionaron los pares `(VS, PS)`, Compute Shaders, tablas SRT y descriptores `V#`/`T#` reales post-splash:

- **`PS_SRT` (`s[0:1] = 0x20135a0ab0`):** almacena descriptores `T#` en `dw[0..15]` y constantes `f32` reales (incluyendo parámetros de curva sRGB y escala) en `dw[16..31]` (`offset >= 64 B`). Shaders como `PS=0x80003b0a00` leen `SMEM` hasta `offset=876 B`.
- **`VS=0x8000416a00`:** consume un vertex buffer `V#` de `144 B` (`stride=16 B`, posiciones + UVs) mediante múltiples instrucciones `MUBUF` que reutilizan `vaddr` basado en `VertexIndex`.
- **Pases previos y Compute:** antes de los draws sobre `CB0=0x5056b90000 (3840x2160)` y `0x506fca0000`/`0x506e8f0000 (960x540)` se ejecutan decenas de dispatches Compute (`(480,270,1)`, `(240,135,1)`, `(120,68,1)`) y draws intermedios con `cb0=0x0`.
- **Textura auxiliar `1x1`:** `0x50091c0800 (1x1)` desplazaba a las texturas 2D reales dentro de la SRT y, al subirse a `rdna2_tex_image_`, teñía toda la salida de `PS=0x80003f9b00` en gris `(166, 166, 166)`.

---

## 3. Cambios implementados por capa

### 3.1 `rust/shader-lifter/` (`LIFTER_ABI_VERSION = 4`)

- **Decodificador RDNA2 (`rdna2_decode.rs`):** soporte para `MimgOp::SampleExt(33..=63)`, `SmemOp::BufferLoadDwordx2/x8/x16` y reconocimiento de familias `Vop3p`, `Ds`, `Flat` y `Mtbuf` (auditoría sobre `256/256` shaders reales: `118.804/118.804` instrucciones decodificadas, `unknown=0`).
- **Lowering IR (`ir.rs`):**
  - Nueva operación `IrOp::LoadSmemU32` para lecturas escalares `SMEM` fuera de los 16 B de PushConstants (`sbase != 0 || base_dword >= 4 || count > 4`).
  - Preservación de `VertexIndex` sin escalar en `vaddr` de Vertex Shaders al ejecutar múltiples `MUBUF` consecutivos, aplicando el stride de `4` dwords solo al indexar el SSBO.
- **Emisor SPIR-V 1.6 (`spirv_emit.rs`):**
  - `Set 0` ampliado a 3 bindings: binding 0 (`V#` SSBO `NonWritable` de 64 KiB = `16.384` dwords, máscara `0x3FFF`, cabecera de metadatos `Rdna2DescriptorMetadataBlock` de 64 B), binding 1 (`T#`/`S#` combined image sampler) y binding 2 (`SMEM`/SRT SSBO `NonWritable` de 4 KiB = `1.024` dwords, máscara `0x3FF`).
  - Interfaz `Output Location 0..=3` garantizada en Vertex Shaders, `FragParam` acotado a `0..=3` y salida single-RT `Color(0)` en Fragment Shaders, eliminando `VUID-RuntimeSpirv-OpEntryPoint-08743` y warnings MRT1+.
- **Invalidación de caché (`cache_key.rs`):** incremento de `LIFTER_ABI_VERSION` a `4`.

### 3.2 `rust/hle/src/pm4.rs` y `rust/ffi/src/lib.rs`

- **Captura de `SMEM`/SRT sin contención:** `decode_user_data_resources` se mantiene acotado a 32 dwords (128 B) bajo `Mutex<HleDispatcher>` capturando `primary_srt_ptr`; la lectura de hasta `4 KiB` de constantes `SMEM`/SRT se realiza fuera de lock mediante `copy_stage_smem_constants` / `yotei_runtime_copy_smem_constants`.
- **Prioridad `T#` 2D real:** `pick_best_tsharp` prioriza texturas `>= 16x16` de mayor área sobre texturas auxiliares `1x1`.
- **Estados PM4 y colas cronológicas:** decodificación de `REG_CB_BLEND0_CONTROL` (`0xA1E0`, bit 30 `ENABLE`), `REG_PA_SU_SC_MODE_CNTL` (`0xA205`, cull front/back) y `pending_cb0_clear_addr` (`IT_DMA_DATA` fill `>= 64 KiB`); colas de hasta `256` draws y `256` dispatches ordenadas por `draw_seq`/`dispatch_seq` expuestas vía `yotei_runtime_pm4_drain_draws` y `yotei_runtime_pm4_drain_dispatches`.
- **Descarte documentado:** se probó y revirtió el cacheo automático de regiones `MEM_COMMIT` privadas en `rust/hle/src/guest_heap.rs`, pues aceleraba ~4x el ritmo del juego y provocaba desbordamiento en el anillo WASAPI (`drops=762.720`).

### 3.3 `cpp/gpu-vk/` y `cpp/main.cpp`

- **Descriptores y pipelines (`vk_lifted_pipeline.{hpp,cpp}`):** `VkDescriptorSetLayout` de `Set 0` con 3 bindings y caché de pipelines gráficos indexada por clave de shader + estado PM4 (`blend_enable`, `cull_mode`, topología).
- **Acumulación en `CB0` y estabilidad (`vk_swapchain.{hpp,cpp}`):**
  - `kMaxRdna2SlotsPerFrame = 48` (`16` dispatches + `32` draws por frame) con `kMaxBatchTex = 2` y copia CPU de `V#` acotada a `8 KiB` por draw.
  - Acumulación sobre `Cb0Surface` usando `VK_ATTACHMENT_LOAD_OP_LOAD` / `VK_ATTACHMENT_STORE_OP_STORE` (`LOAD_OP_CLEAR` únicamente cuando `!cb0->initialized || draw.clear_before`).
  - Retiro diferido (`RetiredCb0Surface`) de superficies redimensionadas para evitar destruir imágenes aún referenciadas por command buffers en vuelo (`DEVICE_LOST`).
  - Fijación de `last_cb0_rendered_va_` en la superficie principal de máxima resolución (evitando parpadeo al alternar con render targets `960x540`).
  - Encadenamiento GPU-to-GPU `cb0_surface_cache_ -> rdna2_tex_image_` cuando `tsharp_addr` coincide con una superficie `CB0` en caché.
- **Puente visual y captura (`main.cpp`, `win32_window.cpp`):** filtrado de texturas `< 16x16` o `!has_nonzero_pixels` (tanto por draw como en el respaldo global `yotei_runtime_copy_last_tsharp_rgba8`), ventana Win32 traída al frente al iniciar y exportación de `phase15_cb0_capture.png` en `_yotei_vk_cache\runtime\`.

---

## 4. Verificación y puertas de calidad

### 4.1 Tests unitarios (`cargo test --workspace`)

- **73/73 tests aprobados** (`0` fallos, `0` warnings):
  - `yotei-ffi`: `8/8`
  - `yotei-hle`: `39/39` (incl. `fase15_pm4_blend_cull_clear_and_chronological_draw_seq` y `fase15_copy_stage_smem_constants_reads_srt_and_fallback`)
  - `yotei-loader`: `16/16`
  - `yotei-shader-lifter`: `10/10` (incl. `fase15_smem_ssbo_sample_ext_and_vertex_mubuf_validate` validado con `spirv-val.exe --target-env vulkan1.3`)

### 4.2 Cuatro puertas Debug (`VK_LOADER_LAYERS_DISABLE=~implicit~`)

| Puerta | Comando | Resultado | Validación |
| --- | --- | --- | --- |
| 1 | `scripts\build.cmd --run` | `SMOKE TEST OK`, exit code `0`, `73/73` tests | `0` warnings/errores |
| 2 | `build\yotei_vk.exe --boot-probe` | `BOOT PROBE OK`, `fallbacks=0`, exit code `0` | N/A (sin ventana) |
| 3 | `build\yotei_vk.exe --boot-probe --lle-libc --threads --max-hle-calls 0 --timeout-ms 15000 --target-flips 30` | `BOOT PROBE OK`, `fallbacks=0`, exit code `0` | N/A (sin ventana) |
| 4 | `build\yotei_vk.exe --boot-window-smoke --lle-libc --threads --max-hle-calls 0 --timeout-ms 15000 --target-flips 20` | `BOOT WINDOW OK`, `756` frames, `pm4_draws_vk=493`, `pm4_dispatches_vk=2346`, `guest_pipes=22/73`, exit code `0` | `validation_msgs=0` |

### 4.3 Corrida Release 120 s

- Comando: `build-release\yotei_vk.exe --boot-window --auto-close --lle-libc --threads --max-hle-calls 0 --timeout-ms 120000 --target-flips 0`
- **Resultado:** `BOOT WINDOW OK`, `EXIT_CODE=0`, `fallbacks=0`, `writes_rejected=0`, `validation_msgs=0`, `35` hilos secundarios (`fallos=0`).
- **Gráficos Vulkan 1.3:** `13.649` frames presentados (`guest_blits=2.752`, `cb0_blits=10.642`, `cb0_surfaces=4`, `pm4_draws_vk=12.364 [guest=12.364]`, `pm4_dispatches_vk=70.436 [guest=70.436]`, `guest_pipes=22/95 hits=82.683`, `pm4_desc_binds=82.800`, `tsharp_uploads=0`, `tsharp_cache_hits=0`).
- **Audio ATRAC9 / WASAPI:** `AudioOut2 PCM nonzero=3.067`, `peak=0.533`, `at9_sf_ok=4.085`, `WASAPI pushed_frames=3.761.664`, `played_frames=3.760.896`, **`drops=0`**.
- **Captura `phase15_cb0_capture.png`:** `(1920x1080)` RGBA, `nonzero_pixels=0/2073600`, `unique_rgb=1`, `dom_rgb=(0,0,0)` (confirmando que `rdna2_tex_image_` ya no queda contaminada por `0x50091c0800 (1x1)`, y aislando el siguiente cuello de botella en la escritura GPU de los render targets intermedios).

---

## 5. Siguiente paso (Fase 16)

Para producir geometría y píxeles no uniformes visibles en `CB0` post-splash:

1. Implementar soporte de escritura GPU en `rust/shader-lifter/` y `VkSwapchain`: `OpTypeImage` / `OpImageWrite` (`storageImage`) para `MimgOp::Store` y SSBO de lectura/escritura para `MubufOp::Store*` en Compute Shaders.
2. Registrar y encadenar las superficies intermedias escritas por Compute Shaders y draws previos (`0x5000860000`, `0x5002870000`, `0x50a70ab000`, y draws con `cb0=0x0`) dentro del GPU Surface Cache para que el pase final `PS=0x80003f9b00` reciba contenido real en `rdna2_tex_image_`.
