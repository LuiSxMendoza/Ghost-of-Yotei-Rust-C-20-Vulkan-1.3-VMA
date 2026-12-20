# Fase 18 — `OpImageFetch` / `OpImageQuerySizeLod`, `DI_PT_RECTLIST`, decodificación `BCn`/`DST_SEL`/HDR y alineación exacta de slots SRT

> **Fecha:** 2026-12-20 · **Base:** `pre-v0.18` (`bdac3e1`) · **ABI Shader Lifter:** `LIFTER_ABI_VERSION = 7`.
> **Regla de solo lectura:** `H:\PC Ports Rooms\PS5\Ghost of Yotei\Data\`, `SHA-256.txt` y `.pkg` intactos; todos los logs y capturas se escribieron únicamente en `H:\PC Ports Rooms\PS5\Ghost of Yotei\_yotei_vk_cache\`.

---

## 1. Resumen ejecutivo

La Fase 18 atacó las cuatro causas raíz identificadas tras el cierre de la Fase 17 sobre la composición post-splash en `CB0=0x5056b90000`:

1. **Muestreo exacto de texels y metadatos de imagen (`LIFTER_ABI_VERSION=7`):** separación de `MimgOp::GetResInfo` (`0x0E`) frente a `MimgOp::Store` (`8..=13`), decodificación de `vaddr_y` en instrucciones `MIMG` con `nsa > 0`, emisión de `OpImageFetch` (`ivec2`, `Lod = 0`) para `MimgOp::Load` y `OpImageQuerySizeLod` (`Capability ImageQuery`) para `GetResInfo` conservando `Set 0` binding 1 (`sampler2D[8]`).
2. **Alineación 1:1 de slots SRT (`sampled_tex_srt_dwords`):** propagación de los offsets en dwords de cada `T#` muestreado desde `rust/shader-lifter/src/ir.rs` hasta `YoteiLiftStats` y `VkLiftedPipeline`, ampliando la ventana SRT de `pm4.rs` a `1024 B` (256 dwords) y resolviendo cada slot directamente en `srt_ptr + dword_offset * 4` mediante `yotei_runtime_peek_srt_tsharp` y `yotei_runtime_copy_srt_tsharp_rgba8`.
3. **Decodificación `T#` `BCn`, swizzle `DST_SEL` y formatos HDR GFX10.3:** soporte en `Rdna2ImageDesc::decode_to_rgba8` (`rust/hle/src/pm4.rs`) para `BC1`/`BC3`/`BC4`/`BC5`/`BC7`, aplicación de `apply_rdna2_dst_sel` (`DST_SEL_X/Y/Z/W`) y formatos flotantes/HDR (`RGBA16F` `0x47`, `RG16F` `0x1D`, `R11G11B10F` `0x24`, `R10G10B10A2`, `R32F`, `R16F`) con tonemapping Reinhard.
4. **Topología `DI_PT_RECTLIST` (`0x11`):** lectura de `VGT_PRIMITIVE_TYPE` (`0xC242` con respaldo Oberon `0xC003`), expansión de 3 a 6 vértices por rectángulo (`VK_PRIMITIVE_TOPOLOGY_TRIANGLE_LIST`) en `VkSwapchain::execute_guest_draw_on_cb0` y forzado de `VK_CULL_MODE_NONE` en `VkLiftedPipeline`.

---

## 2. Auditoría forense previa (Release 65 s, `phase18_audit1.log`)

Antes de modificar el lifter y el decodificador `T#`, se ejecutó una auditoría controlada de 65 s (`EXIT=0`) con sondas temporales `[SONDA TEMPORAL P18]` (retiradas por completo antes de compilar la entrega final):

- **Shaders gráficos activos sobre `CB0=0x5056b90000`:** `VS=0x8000416a00` (21 insts), `VS=0x8000417200` (17 insts), `VS=0x800040b500` (43 insts) emparejados con PS de composición (`0x80003f9b00`, `0x80003b0a00`, `0x800037f400`, `0x80003d6400`, `0x80003d6a00`, `0x80003cb300`, `0x80003ea900`, `0x80003e1d00`, `0x8000415e00`, `0x8000416400`, `0x8000417e00`, `0x8000418200`).
- **Offsets SRT > 256 B:** varios PS y CS cargan descriptores `T#` en offsets superiores a `0x100` (`s0+0x140`, `s0+0x1c0` y hasta `0x338`), lo que justificó ampliar la ventana SRT a `1024 B` y resolver por offset exacto en lugar de depender solo del escaneo secuencial.
- **Opcodes `MIMG` adicionales observados:** en `PS=0x80003d6400` aparece `MIMG Other(71)` (`0x47`), relevante para el canal verde/composición fina en la siguiente fase.
- **Superframes residuales `LibAtrac9` (`h=2`):** los `769` fallos residuales (`at9_sf_fail=769`) provienen exclusivamente de la instancia `h=2` (`multi=0`, `ch=2`, `sf_b=128`, `f_per_sf=4`, cabecera `09 xx xx xx ff fc/fd`), un flujo secundario estéreo que no interfiere con la pista principal (`at9_sf_ok=4.631`, `AudioOut2 nonzero=3.067`, `peak=0.533`, `WASAPI drops=0`).

---

## 3. Cambios implementados

### 3.1 `rust/shader-lifter/` (`LIFTER_ABI_VERSION = 7`)
- `cache_key.rs`: incremento de `LIFTER_ABI_VERSION` de `6` a `7` para invalidar automáticamente `pipelines.vkcache`.
- `rdna2_decode.rs`: separación de `raw_op == 14` (`0x0E`) como `MimgOp::GetResInfo` (restringiendo `MimgOp::Store` a `8..=13`) y decodificación de `vaddr_y` desde `offset + 8` cuando `nsa > 0`.
- `ir.rs`: nuevos nodos `IrOp::FetchTex2DComp` y `IrOp::QueryImageSizeComp`, registro de offsets SRT en dwords (`sampled_tex_srt_dwords: [i32; 8]`) por cada slot `sampler2D[0..7]`.
- `spirv_emit.rs`: emisión de `OpImage` + `OpImageFetch` (coordenadas enteras `ivec2`, `Lod = 0`) y `OpImageQuerySizeLod` (añadiendo `Capability ImageQuery` cuando se usa), validados con `spirv-val.exe --target-env vulkan1.3`.
- `lib.rs`: nuevo test `fase18_image_fetch_get_resinfo_nsa_and_srt_offsets_validate` con validación `spirv-val.exe`.

### 3.2 `rust/hle/src/pm4.rs` y `rust/ffi/src/lib.rs`
- Decodificadores de bloques `BC1`, `BC3`, `BC4`, `BC5` y `BC7` (modos comunes + fallback seguro), swizzle hardware `apply_rdna2_dst_sel` y formatos HDR GFX10.3 (`RGBA16F`, `RG16F`, `R11G11B10F`, `R10G10B10A2`, `R32F`, `R16F`).
- Ventana SRT ampliada a `1024 B` (256 dwords) y función `read_srt_tsharp_at_dword(srt_ptr, dword_offset)`.
- Lectura de `VGT_PRIMITIVE_TYPE` desde `0xC242` con respaldo Oberon `0xC003` (`DI_PT_RECTLIST = 0x11`).
- FFI exportado: `sampled_tex_srt_dwords` en `YoteiLiftStats`, `yotei_runtime_peek_srt_tsharp` y `yotei_runtime_copy_srt_tsharp_rgba8`.
- Nuevo test unitario `fase18_bcn_dst_sel_rgba16f_exact_srt_and_rectlist`.

### 3.3 `cpp/gpu-vk/` y `cpp/main.cpp`
- `vk_lifted_pipeline.{hpp,cpp}`: caché de `sampled_tex_srt_dwords` por pipeline gráfico/compute y `VK_CULL_MODE_NONE` al compilar draws `DI_PT_RECTLIST`.
- `vk_swapchain.{hpp,cpp}`: expansión de `DI_PT_RECTLIST` de 3 a 6 vértices por rectángulo sobre `VK_PRIMITIVE_TOPOLOGY_TRIANGLE_LIST` en `execute_guest_draw_on_cb0`.
- `main.cpp`: resolución de cada slot `T#` por su offset SRT exacto (con respaldo al escaneo `tsharps[slot_idx]`) y guardado de `phase18_cb0_capture.png`.

---

## 4. Verificación y métricas objetivas

### 4.1 Puertas Debug (`VK_LOADER_LAYERS_DISABLE=~implicit~`)

| Puerta | Resultado | Detalle |
| --- | --- | --- |
| `cargo test --workspace` | **PASS** | **80/80 tests** sin warnings (`spirv-val.exe --target-env vulkan1.3` en verde) |
| `scripts\build.cmd --run` | **PASS** | Build Debug limpio + `SMOKE TEST OK` + `validation_msgs=0`, `EXIT=0` |
| `build\yotei_vk.exe --boot-probe` | **PASS** | `fallbacks=0`, `writes_rejected=0`, `BOOT PROBE OK`, `EXIT=0` |
| `build\yotei_vk.exe --boot-probe --lle-libc --threads --max-hle-calls 0 --timeout-ms 15000 --target-flips 30` | **PASS** | `flips=30`, `at9_sf_ok=520`, `at9_sf_fail=0`, `fallbacks=0`, `EXIT=0` |
| `build\yotei_vk.exe --boot-window-smoke --lle-libc --threads --max-hle-calls 0 --timeout-ms 15000 --target-flips 20` | **PASS** | `guest_pipes=22/22+cs=82/82`, `validation_msgs=0`, `fallbacks=0`, `EXIT=0` |

### 4.2 Corrida Release 120 s (`phase18_release_120s.log`)

| Métrica | Fase 17 (`pre-v0.18`) | Fase 18 | Variación / Estado |
| --- | --- | --- | --- |
| `EXIT_CODE` / `validation_msgs` | `0` / `0` | `0` / `0` | Sin regresiones |
| `fallbacks` / `writes_rejected` | `0` / `0` | `0` / `0` | Sin regresiones |
| Frames Vulkan presentados | `17.928` | `17.650` | Estable (`cb0_blits=14.819`, `cb0_surfaces=54`) |
| `pm4_draws_vk` / `pm4_dispatches_vk` | `14.449` / `82.954` | `15.051` / `86.650` | +4.2% / +4.5% (100% `guest`) |
| `guest_pipes` | `22/22+cs=95/95` | `22/22+cs=95/95` | 100% (`hits=101.584`) |
| `uav_writes` / `chain_hits` | `52.235` / `60.000` | `55.265` / `65.873` | +5.8% / +9.8% |
| `tsharp_uploads` / `tsharp_cache_hits` | `3.559` / `56.420` | `5.584` / `47.182` | Más `T#` exactos resueltos por SRT |
| `Videodec2` / `flips` | `582` / `543` | `582` / `565` | +22 flips en 120 s |
| `AudioOut2 nonzero` / `peak` | `3.067` / `0.533` | `3.067` / `0.533` | Idéntico, cero regresiones |
| `at9_sf_ok` / `at9_sf_fail` / `WASAPI drops` | `4.464` / `769` / `0` | `4.631` / `769` / `0` | +167 superframes OK, `drops=0` |
| `libScePad` | activo | `reads=566` (`buttons=0x0`) | Sondeo continuo activo en ventana |

### 4.3 Métricas objetivas de `phase18_cb0_capture.png`

Archivo: `H:\PC Ports Rooms\PS5\Ghost of Yotei\_yotei_vk_cache\runtime\phase18_cb0_capture.png`

- **Dimensiones:** `1920x1080`
- **Píxeles no nulos:** `2.061.767 / 2.073.600` (`99.43%`)
- **Píxeles no dominantes:** `334.666` (`16.14%`, frente a `10.10%` en Fase 17, **+59.8%**)
- **Colores RGB únicos (`unique_rgb`):** `985` (frente a `224` en Fase 17, **+339.7%**)
- **Bounding box (`bbox`):** `[0, 0 .. 1919, 1079]`
- **Medias / Máximos R/G/B:** `mean_rgb = (17.13, 0.00, 1.00)`, `max_rgb = (255, 0, 198)`
- **Cobertura por cuadrantes:**
  - `Q1_TL`: `nz=99.51%`, `mean=(11.56, 0.00, 0.99)`
  - `Q2_TR`: `nz=100.00%`, `mean=(3.11, 0.00, 1.00)`
  - `Q3_BL`: `nz=99.19%`, `mean=(41.85, 0.00, 1.03)`
  - `Q4_BR`: `nz=99.01%`, `mean=(12.00, 0.00, 0.99)`

---

## 5. Conclusiones y siguiente frontera (Fase 19)

El salto en variedad cromática (`unique_rgb: 224 -> 985`) y píxeles no dominantes (`10.10% -> 16.14%`) demuestra que `OpImageFetch`, la resolución exacta por offset SRT y la decodificación `BCn`/`HDR`/`DST_SEL` ya entregan datos reales a los shaders post-splash. Sin embargo, el canal verde continúa en `0.00` (`max_rgb=(255,0,198)`), lo que acota el próximo cuello de botella en:

1. Decodificación de `MIMG Other(71)` y modos `Sample`/`Gather`/tiling RDNA2 micro-swizzled (`SW_64KB_S_X` / `SW_64KB_R_X`) en las texturas `T#` de interfaz.
2. Soporte de `VGT_PRIMITIVE_TYPE` en paquetes PM4 Oberon (`prim=0x0` en los draws auditados) y geometría de vértices en `VS=0x800040b500` (`vcnt=24`) y `VS=0x8000416a00`.
3. Resolución de los `769` superframes residuales de `h=2` en `LibAtrac9` (`bytes0..5=09 xx xx xx ff fc/fd`) sin afectar el pacing de `WASAPI`.
