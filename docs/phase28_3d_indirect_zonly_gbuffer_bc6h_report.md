# Fase 28: Draws indirectos `0x24`/`0x25`, Null-PS Z-only, G-Buffer y `BC6H`/`BC7` nativo

- Base de trabajo: `pre-v0.28` (`c1d2448`, rama `master`, cambios locales sin commitear pendientes de revision)
- ABI de shaders vigente: `LIFTER_ABI_VERSION=31` (`abi=0xd6a05775919bd395`, sin cambios en `rust/shader-lifter/`)
- Auditorias `@arquitecto`: `ses_d42015befffeTLifjfkQtHGU1n` (mapeo inicial y barandillas) y `ses_d4131cf39ffe4N5JT017YzMalh` (diagnostico parcial de parpadeo, `cb0_surfaces`, corte `FLIP` y presupuestos de lote)
- Tests Rust: 141/141 (11 `yotei-ffi` + 79 `yotei-hle` + 16 `yotei-loader` + 35 `yotei-shader-lifter`, 0 fallos, 0 warnings)
- Estado de cierre: `RESIDUAL_HITS=0`, `git ls-files` limpio (146 archivos rastreados sin locales/protegidos), Debug Gates 1..4 `EXIT=0` con `Validation: ON` y `validation_msgs=0`, Release build 0 warnings, y 2 pasadas Release 160 s (`EXIT=0`, `WASAPI drops=0`, `snap_miss=(0,0)`, `cap_drops=(0,0)`, `validation_msgs=0`)
- Ultima actualizacion: 2026-12-28

## 1. Resumen ejecutivo

La Fase 28 materializa los tres frentes 3D/GPU planificados sobre `pre-v0.28` manteniendo intacto `LIFTER_ABI_VERSION=31`:

- Frente 1 (draws indirectos `0x24`/`0x25` y reduccion de `undrained_drops` compute):
  - Ejecucion real de `IT_DRAW_INDIRECT` (`0x24`) y `IT_DRAW_INDEX_INDIRECT` (`0x25`) con micro-compute sanitizador GPU `kIndirectDrawSanitizeSpv`, enlace de index buffers desde `ssbo_buffer_cache_` (`VK_BUFFER_USAGE_INDEX_BUFFER_BIT`), `PM4_GDS_OP_MEM_COPY = 7` (`DMA_DATA` MEM->MEM), resolucion de Compute SSBO `kind == 2`/`4` (`yotei_runtime_resolve_cs_ssbo_slot`), 1024 slots por frame y clamp de `vkCmdDrawIndexed` ampliado a 262144.
  - En Release 160 s caliente (`p28_close_rel_160s_pass2.log`): 13170 draws indirectos reales en GPU (`ind_vk=13170`, `ind_ssbo=11256`, `ind_cpu=0`, `ind_miss=5700`), `pm4_draws_vk` sube +125.8% (107653 -> 243130), `pm4_dispatches_vk` sube +30.4% (431160 -> 562103) y `undrained_drops` de compute cae -59.2% (1639724 -> 668201).

- Frente 2 (pases Null-PS Z-only `ps_pgm == 0` y G-Buffer):
  - Dynamic Rendering de 1 etapa (`VS` sin `PS`) cuando `vs_addr >= 0x10000 && ps_addr == 0` con `has_depth_att`, conservando reversed-Z sobre `DepthSurface` `0x5002870000` (`1920x1080`) y ampliando caches `guest_gfx_cache_` / `guest_cs_cache_` a 512.
  - En Release 160 s caliente se ejecutan 105580 pases `z_only`, 34623 `ds_conv` y los productores G-Buffer `0x5052bd0000` / `0x5054bb0000` / `0x5056b90000` + `MRT3=0x5000860000` junto al consumidor `cs=0x80003d5e00`.

- Frente 3 (texturas `BC6H` `0xB3`/`0xB4` y `BC7` nativo Vulkan):
  - Carga nativa directa por bloques detiled en GPU (`textureCompressionBC`, `Rdna2ImageDesc::detile_bcn_blocks`, `yotei_runtime_copy_srt_bytes_tsharp_bcn`, `VkComponentMapping` desde `dst_sel`) sobre `hd_tex_cache_` ampliada a 64 entradas / 256 MiB, respetando `mip0_byte_offset` con fallback CPU.
  - Verificadas cargas nativas reales en todas las corridas Release (`bcn_native=429` en pasada 1, `145` en pasada 2, `1017` en sonda `p28_vport_probe` y `1979` en corrida manual extendida) con `validation_msgs=0`.

- Ajustes de estabilidad consolidados tras las 2 auditorias `@arquitecto` y la comprobacion dirigida de `VideoOut`:
  - Corte de drenaje PM4 al primer marcador `FLIP <= cutoff` (`.find()` en lugar de `.rfind()` en `rust/hle/src/pm4.rs`) para no mezclar 2 frames invitados en un mismo submit Vulkan.
  - Presupuestos de lote moderados (`kMaxBatchDispatches=384`, `kMaxBatchGdsOps=1024`, `kMaxBatchDraws=192`, `kMaxBatchBcn=1`) en `cpp/main.cpp` y `kMaxCb0Surfaces=768` en `cpp/gpu-vk/vk_swapchain.hpp`.

## 2. Diagnostico dirigido de `VideoOut`, viewport y artefactos visuales (alcance Fase 29)

Para responder de forma concluyente si el recuadro cuadriculado en la esquina superior izquierda y los triangulos azul-magenta-rojo en las pantallas de seleccion provenian de un fallo de escalado de viewport/`CB0` 4K o de shaders/lifter, se ejecuto una comprobacion dirigida (`p28_vport_menu`, `f=5536..5537`, `p28_trace86_v2`, `f=5984..5985`, y `p28_vport_probe`, `f=5443..5444`) con `DRAW_META2` antes de retirar todas las sondas:

- Viewport y superficies presentables `VideoOut` confirmados sanos (descartado bug de `PA_CL_VPORT` o 4K):
  - Unico escritor de los framebuffers presentables `VideoOut` (`cb0_va=0x5005160000` y `0x5007190000`): `vs=0x8000416a00`, `ps=0x80003f9b00`, `draw_w x draw_h = 3840x2160` (`raw=3840x2160`), `pa_vport0=(1920, 1920, -1080, 1080)`, `vp=(0, 2160, 3840, -2160)`, `sc=(0, 0, 3840x2160)`, `is_indirect=0`.
  - Superficie intermedia principal `cb0_va=0x5000860000`: `draw_w x draw_h = 1920x1080` (`raw=3840x2160`), `pa_vport0=(1920, 1920, -1080, 1080)`, `vp=(0, 1080, 1920, -1080)`, `sc=(0, 0, 1920x1080)`, `is_indirect=0`.

- Productor exacto del recuadro cuadriculado en `(0,0)` (esquina superior izquierda):
  - `DISP #8` (`cs=0x800036ed00`, `uav2=0x5000860000`, `grid=480x270x1`, `threads=[8,8,1]`, `is_indirect=0`) escribe el patron en bloque directamente sobre `0x5000860000` (`1920x1080`) al muestrear entradas `GPU_SNAP_UAV` / fallback `256x256` (`disp_007` limpio vs `disp_008` con recuadro visible en `p28_trace86_v2` y `p28_vport_menu`).

- Productores exactos de los cuadrantes y triangulos azul-magenta-rojo irradiando desde el centro:
  - Pases G-Buffer 3D MRT sobre `cb0_va=0x5052bd0000` con `MRT3=0x5000860000` (`1920x1080`, `raw=3840x2160`, `pa_vport0=(1920, 1920, -1080, 1080)`, `is_indirect=0`, indexados SSBO): pares `(vs=0x803fa57100, ps=0x803e620b00)`, `(vs=0x803f5a2500, ps=0x803f9df900)`, `(vs=0x803fad8400, ps=0x803f7b9400)` y `(vs=0x803fae4800, ps=0x803faedb00)`.
  - La composicion posterior (`vs=0x8000416a00`, `ps=0x80003b0a00`, `cb0_va=0x5000860000`, `pa_vport0=(1920, 1920, -1080, 1080)`, `is_indirect=0`, `bl=0`, `tm=0x7`) deja `0x5000860000` bit-identico en frames donde `t0=0x5063c20000` / `t1=0x50091c0800` o el shader levantado no sobreescribe la imagen, permitiendo que el G-Buffer 3D y `cs=0x800036ed00` se mezclen con el texto UI (`vs=0x80003f9700`, `ps=0x80003e2700`) hasta `ps=0x80003f9b00`.

- Causa de los frames negros `0%` aislada y mitigada en Fase 28:
  - En `p28_vport_menu`, al mezclar 2 frames invitados en `f=5537` por `.rfind()` (`DRAW_META=189`, `DISP_META=567`), `kMaxTexUploadsPerFrame=24` se agotaba (`UPLOAD_CAP`) antes del segundo bloque de texto UI, produciendo pantallas negras. Al cambiar `compute_drain_batch_cutoff` al primer `FLIP` (`.find()`) se evita mezclar dos frames completos en el mismo submit.

- Conclusion de frontera:
  - Los triangulos 3D y el mosaico de `cs=0x800036ed00` / `ps=0x80003b0a00` pertenecen al levantamiento de shaders 3D/postproceso (`rust/shader-lifter/`, fuera de `LIFTER_ABI_VERSION=31`) y quedan documentados con sus direcciones exactas para la Fase 29.

## 3. Cambios por archivo (`git diff --stat`: 9 archivos de codigo + `SESION_ACTUAL.md`)

- `rust/hle/src/pm4.rs`:
  - Decodificacion completa de `IT_DRAW_INDIRECT` (`0x24`) y `IT_DRAW_INDEX_INDIRECT` (`0x25`) con `index_base`/`index_buffer_size`, `PM4_GDS_OP_MEM_COPY = 7` (`src_mem_va`) para `DMA_DATA` MEM->MEM, resolucion `resolve_cs_sub_srt_slot`, `Rdna2ImageDesc::detile_bcn_blocks` (respetando `mip0_byte_offset`), corte al primer `FLIP <= cutoff` (`.find()`) y 2 tests unitarios nuevos (`fase28_draw_indirect_0x24_0x25_null_ps_and_dma_mem_copy`, `fase28_detile_bcn_blocks_bc6h_and_bc7_mip0`).
- `rust/ffi/src/lib.rs`:
  - Exportacion FFI de `YoteiTSharpBcnInfo`, `yotei_runtime_copy_srt_bytes_tsharp_bcn`, `yotei_runtime_peek_srt_bytes_tsharp_format`, `yotei_runtime_resolve_cs_ssbo_slot` y campos de draw indirecto / index buffer / `src_mem_va`.
- `cpp/gpu-vk/vk_context.{hpp,cpp}`:
  - Habilitacion y exposicion de la capacidad `textureCompressionBC` del dispositivo fisico.
- `cpp/gpu-vk/vk_cb_format.hpp`:
  - Helpers de formato `BC6H` (`0xB3`/`0xB4`) / `BC7` / `BCn` y mapeo `decode_tsharp_dst_sel_to_vk_swizzle`.
- `cpp/gpu-vk/vk_lifted_pipeline.cpp`:
  - Soporte de Dynamic Rendering 1-etapa Null-PS (`vs_addr >= 0x10000 && ps_addr == 0`) con `has_depth_att` y ampliacion de `guest_gfx_cache_` / `guest_cs_cache_` de 256 a 512.
- `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`:
  - `VK_BUFFER_USAGE_INDEX_BUFFER_BIT` + barreras de indice en `ssbo_buffer_cache_`, `use_ssbo_index`, micro-compute `kIndirectDrawSanitizeSpv` y contadores `draw_ind_*`.
  - Ejecucion de `PM4_GDS_OP_MEM_COPY = 7`, ampliacion de slots a 1024/frame, `kMaxCb0Surfaces = 768` (bajo techo `2560 MiB`) y clamp de `vkCmdDrawIndexed` a 262144.
  - Subida nativa Vulkan `BCn` en `hd_tex_cache_` (64 entradas / 256 MiB) con `VkComponentMapping` por `dst_sel` y `bcn_native` en telemetria.
- `cpp/main.cpp`:
  - Enrutamiento nativo `BCn` con fallback CPU, enlace Compute SSBO `kind == 2`/`4`, `kMaxBatchDispatches=384`, `kMaxBatchGdsOps=1024`, `kMaxBatchDraws=192`, `kMaxBatchBcn=1` y limpieza total de sondas.

## 4. Resultados de verificacion secuencial

### 4.1 Pruebas, higiene y puertas Debug

- Higiene de sondas (`cpp/` y `rust/`): `RESIDUAL_HITS=0` para `[SONDA`.
- Higiene git: 146 archivos rastreados en `git ls-files`, 0 protegidos/temporales; `Reporte fin de Fase.MD` y `cpp/include/yotei_core.h` confirmados ignorados en `.gitignore`.
- `cargo test --workspace`: `EXIT=0`, 141/141 (`11 + 79 + 16 + 35`), 0 fallos, 0 warnings.
- Debug Gate 1 (`scripts\build.cmd --run`, `VK_LOADER_LAYERS_DISABLE=~implicit~`, `p28_final_dbg_gate1.log`): `EXIT=0`, `INT41/INT42: int41_noop=OK (ret=42, traps=1) | int42_fault=OK`, `Validation: ON (VK_LAYER_KHRONOS_validation)`, `[SelfCheck] cb_format=OK`, `SMOKE TEST OK`, 0 mensajes Vulkan.
- Debug Gate 2 (`build\yotei_vk.exe --boot-probe`, `p28_final_dbg_gate2.log`): `EXIT=0`, parada controlada en `0x169062e`, `fallos=0`, `BOOT PROBE OK`.
- Debug Gate 3 (`build\yotei_vk.exe --boot-probe --lle-libc --threads --timeout-ms=20000`, `p28_final_dbg_gate3.log`): `EXIT=0`, `fallos=0`, `unjoined=0`, `BOOT PROBE OK`.
- Debug Gate 4 (`build\yotei_vk.exe --boot-window-smoke --auto-close --timeout-ms=45000`, `p28_final_dbg_gate4.log`): `EXIT=0`, `Validation: ON`, `YVKC hit: 129773569 bytes`, `abi=0xd6a05775919bd395`, `flips=5`, `last_fb=3840x2160`, `frames=109`, `swaps=109`, `cb0_surfaces=107`, `ds_surfaces=1`, `pm4_draws_vk=41` (`z_only=2`, `ds_conv=2`), `pm4_dispatches_vk=336` (`ind_vk=46`, `ind_ssbo=8`, `ind_miss=0`), `undrained_drops=(0,0,0)`, `snap_miss=(0,0)`, `cap_drops=(0,0)`, `guest_pipes=23/23+cs=87/87`, `fallos=0`, `unjoined=0`, `validation_msgs=0`, `BOOT PROBE OK`, `BOOT WINDOW OK`.

### 4.2 Release 160 s (pasada 1 calentamiento + pasada 2 caliente vs `pre-v0.28`)

- Build Release (`scripts\build.cmd --release`, `p28_final_rel_build.log`): `EXIT=0`, 0 warnings.

| Metrica | `pre-v0.28` caliente (`p27_final_rel_160s_warm.log`) | F28 cierre pasada 1 (`p28_close_rel_160s_pass1.log`) | F28 cierre pasada 2 (`p28_close_rel_160s_pass2.log`) |
| --- | --- | --- | --- |
| `VFS unique` / `bytes_read` | 6402 / 6.31 GB | 5397 / 5.55 GB | 6422 / 6.36 GB |
| `flips` / `last_fb` | 8267 / `3840x2160` | 6043 / `3840x2160` | 8029 / `3840x2160` |
| `Vulkan frames` / `swaps` | 6423 / 6148 | 7458 / 7407 | 7430 / 6957 |
| `cb0_surfaces` / `ds_surfaces` | 511 / 8 | 530 / 4 | 522 / 8 |
| `pm4_draws_vk` | 107653 | 124827 | 243130 |
| `z_only` / `ds_conv` | 0 / 0 | 28576 / 6344 | 105580 / 34623 |
| `draw ind_vk` / `ind_ssbo` / `ind_miss` | 0 / 0 / 0 | 0 / 0 / 0 | 13170 / 11256 / 5700 |
| `pm4_dispatches_vk` | 431160 | 614968 | 562103 |
| `disp ind_ssbo` / `ind_miss` | 5180 / 5420 | 8530 / 6505 | 4633 / 6485 |
| `bcn_native` | 0 | 429 | 145 |
| `WASAPI drops` / `underruns` | 0 / 9 | 0 / 1 | 0 / 36 |
| `undrained_drops (d,c,g)` | (206805, 1639724, 67957) | (3450, 726011, 0) | (709433, 668201, 45604) |
| `snap_miss` / `cap_drops` | (0, 0) / (0, 0) | (0, 0) / (0, 0) | (0, 0) / (0, 0) |
| `validation_msgs` | 0 | 0 | 0 |

### 4.3 Nota honesta de audio, `fallbacks` e inspeccion visual (`phase21_cb0_capture.png`)

- Inspeccion visual de `G:\Ghost of Yotei\phase21_cb0_capture.png` al final de la pasada 2 (`p28_close_pass2_preview.png`, `va=0x5005160000`, `3840x2160`, `RGBA16_SFLOAT`, `non_dominant=14.3081%`, `unique_rgb=256`, `max_lin=(6.16406, -8.6e-5, 0.1477)`): muestra exactamente los triangulos 3D azul/rojo y el mosaico en la esquina superior izquierda ya aislados en `p28_vport_menu` (productores G-Buffer `MRT3=0x5000860000` + `cs=0x800036ed00`), confirmando que requieren trabajo de `rust/shader-lifter/` en Fase 29.
- Audio `WASAPI`: `drops=0` en ambas pasadas; en pasada 1 (calentamiento antes de la carga 3D masiva) `underruns=1`, mientras en pasada 2 (al doblar el volumen de draws 3D con `pm4_draws_vk=243130`, `z_only=105580`, `ind_vk=13170`, `mem_ops=62543` y carga simultanea del host reportada por el usuario) `underruns` subio a 36 (`AJM calls=137875`, `at9_sf_ok=115360`). Reducir la carga CPU/GPU por draw 3D y estabilizar `underruns < 15` bajo carga 3D completa queda priorizado junto a los shaders en Fase 29.
- Nuevo NID de telemetria observado en la escena 3D avanzada de pasada 2: `libSceNpUniversalDataSystem::YE4dbtbz6OE` (2 llamadas en `fallback`), anotado para stub limpio en Fase 29.

## 5. Pendientes para Fase 29

- Auditar y corregir el lifting (`rust/shader-lifter/`, nuevo `LIFTER_ABI_VERSION=32` con `spirv-val.exe`) y/o enlace de recursos de:
  - `cs=0x800036ed00` (`480x270x1` sobre `uav2=0x5000860000`, productor del mosaico en la esquina superior izquierda).
  - Productores G-Buffer 3D sobre `cb0_va=0x5052bd0000` / `MRT3=0x5000860000`: `(vs=0x803fa57100, ps=0x803e620b00)`, `(vs=0x803f5a2500, ps=0x803f9df900)`, `(vs=0x803fad8400, ps=0x803f7b9400)` y `(vs=0x803fae4800, ps=0x803faedb00)`.
  - Compositor/tonemapper `(vs=0x8000416a00, ps=0x80003b0a00)` sobre `cb0_va=0x5000860000` (por que no sobreescribe `0x5000860000` en determinados frames).
- Optimizar el coste de `mem_ops=62543` / `pm4_draws_vk=243130` y `undrained_drops` de draws para devolver `WASAPI underruns < 15` incluso en plena escena 3D.
- Registrar stub limpio para `libSceNpUniversalDataSystem::YE4dbtbz6OE`.
