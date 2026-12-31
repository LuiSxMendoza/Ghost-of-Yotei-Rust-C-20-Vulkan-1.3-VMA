# Fase 31: ABI v33, Fragment SSBO, UAV3D/Thick 3D, indirect_page_hints y diagnostico 3D post-CROSS

- Base de trabajo: `pre-v0.31` (`3ce6c05`, rama `master`, publicado como `pre-v0.32`)
- ABI de shaders vigente: `LIFTER_ABI_VERSION=33` (`abi=0xd1b943c27b0b4bb2`, validado con `spirv-val.exe --target-env vulkan1.3`)
- Auditorias `@arquitecto`: `ses_d380338eeffeJmKNN5JzuZhNvR` (auditoria inicial Fase 31), `ses_d3786e17effeFOqH2xOzg8KNZN` (diagnostico 3D ABI v33 y `disp ind_miss`) y `ses_d37145ef0ffeDGRUp1tj1D22M8` (diagnostico sonda P31 3D e `ind_miss`)
- Tests Rust: 149/149 (11 `yotei-ffi` + 84 `yotei-hle` + 16 `yotei-loader` + 38 `yotei-shader-lifter`, 0 fallos, 0 warnings)
- Decision de cierre (Rama B): congelar codigo ABI v33 validado y trasladar a Fase 32 el arreglo estructural de la cadena 3D (`DepthSurface` `0x5002870000` sin clear por frame y `D#0..D#119` en G-Buffer)
- Ultima actualizacion: 2026-12-30

## 1. Resumen ejecutivo

La Fase 31 sube el lifter a `LIFTER_ABI_VERSION=33` y ejecuta tres frentes estructurales sobre `pre-v0.31`, mas una captura forense limpia post-CROSS (`p31_v4_idle_3d_trace`, `FRAME=7121`) para delimitar con precision la frontera hacia Fase 32:

- Frente 1 (Fragment SSBO disjunto en `binding 7`, `LIFTER_ABI_VERSION=33`):
  - Habilitado `MUBUF` en Fragment (`rust/shader-lifter/src/ir.rs`), particionando de forma disjunta los slots de `binding 7` entre Vertex y Fragment con decoracion `NonWritable` para Fragment y resolucion sub-SRT CS en `rust/shader-lifter/src/spirv_emit.rs` y `cpp/gpu-vk/vk_lifted_pipeline.cpp`.
  - Nuevo test unitario `p31_abi_v33_fragment_ssbo_disjoint_nonwritable_cs_subsrt_and_determinism` validado con `spirv-val.exe --target-env vulkan1.3`.

- Frente 2 (`UAV3D`/3D en Fragment, decodificacion Thick 3D y enlace SRT):
  - Implementado `decode_3d_to_rgba16f` en `rust/hle/src/pm4.rs` para volumenes Thick 3D (`sw_mode=5/9/21/25`) con nuevo test unitario `phase31_decode_3d_thick_sw4kb_identity_lut_and_indirect_hints`.
  - Conectado `ensure_img3d_general` y el filtro `img_type != 10` en el fallback 2D (`cpp/gpu-vk/vk_swapchain.cpp`, `cpp/main.cpp`), merge per-slot de SRT y `GPU_SSBO_TO_2D <= 4x4` para desbloquear LUTs y volumenes 3D en Fragment sin contaminar `hd_tex_cache_`.

- Frente 3 (reduccion de `disp ind_miss`, drenaje PM4 y colchon WASAPI):
  - Anadidos `indirect_page_hints`, cobertura `IT_SET_BASE` de 16 KiB y troceado de `IT_WRITE_DATA <= 256 B` en `rust/hle/src/pm4.rs` y `rust/ffi/src/lib.rs`, junto con pacing cooperativo por `pending_disps` en `rust/hle/src/video_out.rs`.
  - Ajustado el pre-buffering/re-buffering de `WasapiAudioOut` (`6144` / `4096` frames) y `THREAD_PRIORITY_HIGHEST` en el hilo de drenaje WASAPI (`cpp/audio/wasapi_audio_out.{hpp,cpp}`); `cpp/abi-sys/guest_threads.cpp` permanece limpio frente a `HEAD`.

## 2. Decision Rama B y diagnostico de traza 3D (`FRAME=7121`) para Fase 32

La corrida limpia extendida `p31_rel_autowiz_v4_idle_trace_330s.log` (`EXIT=0`, `validation_msgs=0`, 10 pulsos `CROSS`, `guest_pipes=726/726+cs=408/408`) produjo la traza valida `p31_v4_idle_3d_trace/trace.jsonl` (`FRAME=7121`, `op_seq=2667554..2668436`, 120 draws, 108 dispatches, 493 `draw_meta`, 305 `dispatch_meta`). El analisis descarto un parche menor ABI-neutral (Rama A) y confirmo Rama B por una cadena multi-modulo:

- Ausencia de clear por frame en `DepthSurface` `0x5002870000`:
  - `ds_clr=False` en los 120 draws del frame; `vk_swapchain.cpp:5620` solo limpia `DepthSurface` en `!initialized || ds_res_changed || ds_cb_aliased`, sin modelar clears por frame via `DB_RENDER_CONTROL` / `HTILE` (`0x50050c0000`).
  - `C#4` (`op=2667780`, `cs=0x8000407f00`) muestrea `0x5002870000` (`GPU_CONV_DEPTH_HD`) y recibe un plano constante `1.0`, emitiendo `[1.0, 0.199951, 0.0]` y `[10.0, 0.0, 0.0]`.
  - `C#5` (`op=2667808`, `cs=0x80003dc400`) escribe `0.0` en `UAV2D:0x5002870000`, pero `pick_ds` (`vk_swapchain.cpp:2434`) protege `DepthSurface` frente a `UAV2D`, por lo que `0x5002870000` sigue en `1.0`.
  - `C#6` (`op=2667811`, `cs=0x8000413c00`) lee `t0=GPU_HIT_DEPTH_HD@0x5002870000` (plano `1.0`) y siembra `UAV2D:0x5063c20000` con blanco plano `[1.0, 1.0, 1.0, 1.0]`, propagado a `0x50426e0000`/`0x50091c0000` en `C#41` (`cs=0x800040ca00`) y visible en el fondo lavado (`dom_rgb=(245,247,248)`) de `phase21_cb0_capture.png`.

- G-Buffer 3D y draws/dispatches indirectos en `FRAME=7121`:
  - El Z-prepass (`op=2667554..2667616`, `dc=0x66` reversed-Z `GEQUAL`, `zw=0x5002870000`, `ht=0x50050c0000`) y los 120 draws de G-Buffer `D#0..D#119` (`cb0=0x5052bd0000`, `dc=0x767`/`0x723`) dejan `0x5052bd0000` sin cambios (`lin_nz=52`, `uniq=3`), con `ZERO_ADDR=1190` en slots muestreados.
  - Persisten `draw ind_miss=1206` y `disp ind_miss=574` al avanzar hasta 10 pulsos `CROSS` (`p31_close_rel_autowiz_240s.log`), y dispatches indirectos clave como `C#0` (`cs=0x80003b2200`, `ind_va=0x200a3adbe0`) y `C#12` (`cs=0x8000268900`, `ind_va=0x500085d0e0`) colapsan a `grid=[1,1,1]`.

## 3. Cambios por archivo (13 archivos de codigo)

- `rust/shader-lifter/src/cache_key.rs`: incremento `LIFTER_ABI_VERSION` de 32 a 33 (`abi=0xd1b943c27b0b4bb2`).
- `rust/shader-lifter/src/ir.rs`: soporte Fragment SSBO en `binding 7` con indices disjuntos frente a Vertex y resolucion sub-SRT en Compute.
- `rust/shader-lifter/src/spirv_emit.rs`: decoracion `NonWritable` y emision disjunta de `binding 7` para Fragment.
- `rust/shader-lifter/src/lib.rs`: test unitario `p31_abi_v33_fragment_ssbo_disjoint_nonwritable_cs_subsrt_and_determinism`.
- `rust/hle/src/pm4.rs`: decodificacion Thick 3D `decode_3d_to_rgba16f` (`sw_mode=5/9/21/25`), `indirect_page_hints`, `IT_SET_BASE` 16 KiB, troceado `IT_WRITE_DATA <= 256 B` y test `phase31_decode_3d_thick_sw4kb_identity_lut_and_indirect_hints`.
- `rust/hle/src/video_out.rs`: pacing cooperativo de VSync sensible a `pending_disps` y test `vsync_pacing_scales_cooperatively_with_pm4_backlog`.
- `rust/ffi/src/lib.rs`: exposicion FFI de metadatos Fragment SSBO, decodificacion 3D y `indirect_page_hints`.
- `cpp/gpu-vk/vk_lifted_pipeline.cpp`: enlace disjunto `binding 7` para Fragment y merge per-slot SRT.
- `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`: `ensure_img3d_general`, enlace `UAV3D`/3D en Fragment, filtro `img_type != 10`, `GPU_SSBO_TO_2D <= 4x4` y soporte de `indirect_page_hints`.
- `cpp/main.cpp`: propagacion de hints indirectos, resolucion de texturas 3D y Fragment SSBO en el bucle de lote.
- `cpp/audio/wasapi_audio_out.{hpp,cpp}`: `kPrebufferFrames=6144`, `kRebufferFrames=4096` y `THREAD_PRIORITY_HIGHEST` en el hilo de drenaje WASAPI.

## 4. Validacion y comparativa A/B frente a `pre-v0.31`

### Puertas secuenciales de cierre

- Higiene: `RESIDUAL_HITS=0` (`[SONDA`, `SONDA_`, `sonda_`, `YOTEI_DISABLE_` en `cpp/` y `rust/`), `git ls-files` limpio (0 archivos protegidos), `Reporte fin de Fase.MD` ignorado por `.gitignore:25`.
- `cargo test --workspace`: 149/149 ok (`11 ffi + 84 hle + 16 loader + 38 shader-lifter`), 0 fallos, 0 warnings (`p31_close_cargo_test.log`).
- Debug Gate 1 (`scripts\build.cmd --run`, `VK_LOADER_LAYERS_DISABLE=~implicit~`): `Validation: ON`, `SMOKE TEST OK`, `EXIT=0` (`p31_close_dbg_gate1_run.log`).
- Debug Gate 2 (`--boot-probe`): `BOOT PROBE OK`, `fallbacks=0`, `EXIT=0` (`p31_close_dbg_gate2_probe.log`).
- Debug Gate 3 (`--boot-probe --lle-libc --threads`): `BOOT PROBE OK`, `fallbacks=0`, `EXIT=0` (`p31_close_dbg_gate3_threads.log`).
- Debug Gate 4 (`--boot-window-smoke --auto-close --timeout-ms=60000`): `Validation: ON`, `validation_msgs=0`, `fallbacks=0`, `undrained_drops=(0,0,0)`, `snap_miss=(0,0)`, `cap_drops=(0,0)`, `cap_hits=(0,0)`, `EXIT=0` (`p31_close_dbg_gate4_smoke.log`).
- Release build (`scripts\build.cmd --release`): 0 warnings, `EXIT=0` (`p31_close_rel_build.log`).
- Estabilidad `G:\Ghost of Yotei\pipelines.vkcache`: bit-estable en `70950661 B` entre Debug Gate 4, Release 160 s y Release `--auto-wizard` 240 s (`0 B` de deriva).

### Tabla A/B Release (`pre-v0.31` vs Fase 31)

| Metrica | `pre-v0.31` 160 s (`p30_close_rel_160s.log`) | Fase 31 160 s limpio (`p31_close_rel_160s.log`) | `pre-v0.31` `--auto-wizard` 240 s (`p30_close_rel_autowiz_240s.log`) | Fase 31 `--auto-wizard` 240 s (`p31_close_rel_autowiz_240s.log`) |
| --- | --- | --- | --- | --- |
| `EXIT` / `validation_msgs` | `0` / `0` | `0` / `0` | `0` / `0` | `0` / `0` |
| `fallbacks` (traza / stubs globales) | `0` / `0` | `0` / `0` | `0` / `3` (`libSceAgc`) | `0` / `3` (`libSceAgc`) |
| Pulsos `CROSS` / `frames` / `swaps` | `0` / `8342` / `8339` | `0` / `6816` / `6812` | `8` / `5695` / `5538` | `10` / `6991` / `6623` |
| `pm4_draws_vk` (`z_only`, `ind_vk`, `ind_multi`) | `114225` (`13233`, `0`, `0`) | `97372` (`4714`, `0`, `0`) | `164862` (`73913`, `15314`, `1409`) | `367008` (`160720`, `45339`, `4122`) |
| `draw ind_miss` | `0` | `0` | `33` | `1206` |
| `pm4_dispatches_vk` (`ind_vk`, `disp ind_miss`) | `642226` (`68160`, `2592`) | `683478` (`76436`, `3140`) | `568922` (`42917`, `772`) | `1031597` (`74443`, `574`, -25.6%) |
| `ssbo_cache (bufs, mem_ops)` | `(292, 6121)` | `(328, 28283)` | `(680, 37948)` | `(1109, 165484)` |
| `undrained_drops (draw, disp, gds)` | `(390, 694460, 0)` | `(0, 37010, 0)` (-94.7% disp) | `(378773, 1304678, 67236)` | `(166018, 285558, 0)` (-56.2% / -78.1% / -100%) |
| `guest_pipes` (`gfx + cs`) / `cap_hits` | `88+127` / `(0,0)` | `82+126` / `(0,0)` | `293+385` / `(0,0)` | `724+408` / `(0,0)` |
| `tsharp_uploads` / `bcn_native` | `16954` / `2007` | `10235` (-39.6%) / `2283` | `16053` / `340` | `19310` / `424` |
| `WASAPI drops` / `underruns` | `0` / `1` | `0` / `1` | `0` / `15` | `0` / `23` (10 `CROSS`, 3 en idle pre-`CROSS`) |
| `snap_miss` / `cap_drops` | `(0,0)` / `(0,0)` | `(0,0)` / `(0,0)` | `(0,0)` / `(0,0)` | `(0,0)` / `(0,0)` |
| `phase21_cb0_capture.png` (`unique_rgb`, `dom_rgb`) | `3`, `(2,2,2)` | `826`, `(2,2,2)` | `3`, `(2,2,2)` | `795`, `(245,247,248)` |

Nota comparativa: con el pacing cooperativo por `pending_disps` y la cache ABI v33 caliente (`70950661 B`), la corrida `--auto-wizard` de 240 s avanza de 8 a 10 pulsos `CROSS`, ejecuta 2.23x mas draws (`367008`) y 1.81x mas dispatches (`1031597`), reduce `undrained_drops` un 56.2% en draws, 78.1% en dispatches y 100% en GDS, y recorta `disp ind_miss` un 25.6% (`772 -> 574`). Los `WASAPI underruns` quedan en 1 en 160 s y 3 en 240 s idle pre-`CROSS`, subiendo a 23 bajo el pico de compilacion y drenaje de 724+408 pipelines durante los 10 pulsos `CROSS` (siempre con `drops=0` y `played_frames == pushed_frames`), mientras `draw ind_miss=1206` y el fondo lavado `(245,247,248)` quedan perfilados para Fase 32.
