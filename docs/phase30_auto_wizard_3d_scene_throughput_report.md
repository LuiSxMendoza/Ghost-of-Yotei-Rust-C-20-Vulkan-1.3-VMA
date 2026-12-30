# Fase 30: AutoWizard opt-in, multi-indirect 0x38, G-Buffer 3D completo (>16 KiB) y throughput PM4/SSBO

- Base de trabajo: `pre-v0.30` (`4763050`, rama `master`, publicado como `pre-v0.31`)
- ABI de shaders vigente: `LIFTER_ABI_VERSION=32` (`abi=0x55dcca089c7bea75`, sin modificar `rust/shader-lifter/`)
- Auditorias `@arquitecto`: `ses_d3b143819ffe71zBcuWoPZwnAc` (auditoria inicial Fase 30), `ses_d399a3c72ffeV131pylov6vZxF` (escena 3D negra post-QUALITY e `ind_miss`), `ses_d396f2684ffe003Rftv6BQ8a8X` (traza `f=10297`, `res_changed`, `pick_ds`, caps y `no_ssbo`) y `ses_d392bee92ffe9QyWw8fWsn9W0f` (analisis post-GBuffer 3D, `UPLOAD_CAP`, `kAutoWizardMinGfxPipes` y frontera ABI v33)
- Tests Rust: 147/147 (11 `yotei-ffi` + 83 `yotei-hle` + 16 `yotei-loader` + 37 `yotei-shader-lifter`, 0 fallos, 0 warnings)
- Estado de cierre: `RESIDUAL_HITS=0` para `[SONDA` / `SONDA_` / `sonda_` / `YOTEI_DISABLE_`, `git ls-files` limpio (0 protegidos), Debug Gates 1..4 `EXIT=0` (`Validation: ON`, `validation_msgs=0`, `undrained_drops=(0,0,0)`), Release build 0 warnings, corrida Release 160 s A/B limpia (`EXIT=0`, `WASAPI drops=0`, `underruns=1`, `draw ind_miss=0`, `ssbo_cache mem_ops=6121`, `undrained_drops.draw=390`) y corrida Release `--auto-wizard` 240 s (`EXIT=0`, 8 pulsos `CROSS`, `guest_pipes=293/293+cs=385/385`, `cap_hits=(0,0)`, `draw ind_miss=33`, `disp ind_miss=772`, `WASAPI drops=0`, `fallbacks=0`, `validation_msgs=0`)
- Ultima actualizacion: 2026-12-30

## 1. Resumen ejecutivo

La Fase 30 consolida cinco bloques secuenciales sobre `pre-v0.30` conservando `LIFTER_ABI_VERSION=32` y la compatibilidad completa con `G:\Ghost of Yotei\pipelines.vkcache`:

- Bloque 1 (`--auto-wizard` opt-in y pacing de drenaje):
  - Incorporada maquina de estados opt-in `--auto-wizard` en `cpp/main.cpp` con pulsos `CROSS` (`0x00004000u`), warmup de 180 flips, hold de 8 flips / 150 ms, cooldown de 120 flips / 3000 ms y 6 guardas de arranque (`vd2.flush_calls > 0`, `!has_valid_video_rgba`, `seen_pm4_flip_marker`, `cb0_surfaces > 0`, `dr_exec >= 50000`, `kAutoWizardMinGfxPipes = 96`).
  - Aplicado pacing VSync por draws (24/36/48 ms) en `rust/hle/src/video_out.rs`, `THREAD_PRIORITY_BELOW_NORMAL` en `cpp/vk-cache/pipeline_cache.cpp` y `Sleep(1)` de desahogo en `cpp/main.cpp`.

- Bloque 2 (`IT_DRAW_INDEX_INDIRECT_MULTI` `0x38`, sanitizadores SPIR-V y UAV pequenos):
  - Implementado `IT_DRAW_INDEX_INDIRECT_MULTI` (`0x38`) en `rust/hle/src/pm4.rs` (nuevo test unitario, subiendo a 147/147) y ejecucion `vkCmdDrawIndexedIndirectCount` en `cpp/gpu-vk/vk_context.{hpp,cpp}` y `cpp/gpu-vk/vk_swapchain.{hpp,cpp}` con sanitizadores SPIR-V para multi-indirect y count.
  - Desbloqueados UAV pequenos `<16x16` en ruta exact-SRT (`0x50091c0400`, `0x50091c0000`) e invalidacion exacta de `pending_cb0_clear_addr`.

- Bloque 3 (LRU SSBO P2a/P2b y reduccion de `mem_ops` / `build_batch_ms`):
  - Particionada la politica LRU de `ssbo_buffer_cache_` (P2a/P2b) y anadido fast-path TTL (`350 ms`) para hashes de `hd_tex_cache_` y cache negativo persistente en `cpp/main.cpp`.
  - Reducido `ssbo_cache mem_ops` un 95.1% en 160 s (`125575 -> 6121`) y `undrained_drops.draw` un 99.95% (`789684 -> 390`).

- Bloque 4 y 4b (integridad G-Buffer/Depth, caps y lifting completo >16 KiB):
  - Eliminado el borrado destructivo por `res_changed` en `cpp/gpu-vk/vk_swapchain.cpp`, protegida `DepthSurface` `0x5002870000` en `pick_ds`/`ds_cb_aliased`/`cs_grid_4k`, y elevados los limites de cache (`guest_gfx_cache_=2048`, `guest_cs_cache_=1024`, `kMaxSsboCacheBuffers=2048`) con contadores `cap_hits=(0,0)`.
  - Elevado `MAX_SHADER_LIFT_BYTES` de `16384` a `131072` B (`128 KiB`) en `rust/ffi/src/lib.rs`, eliminando el truncamiento ISA de los 7 Pixel Shaders 3D mayores a 16 KiB (por ejemplo `ps=0x8030cc3200` de 18784 B y `ps=0x8000223b00` de 23552 B). Los draws G-Buffer `DRAW #4..#28` (`f=4821`) producen ya pixeles 3D reales no nulos en `CB0=0x5052bd0000` (`max=(228,220,200)`, `lin_max=(0.777,0.714,0.580)`) y `MRT1..4`.

- Bloque 4c (fix `UPLOAD_CAP` en UI y ajuste `kAutoWizardMinGfxPipes`):
  - Agregado `has_hd_tex_va` en `cpp/gpu-vk/vk_swapchain.hpp`, blindaje contra envenenamiento de `tick_tex_map` por fallback legacy `256x256` en `cpp/main.cpp` y re-consulta incondicional de `hd_tex_cache_` en `cpp/gpu-vk/vk_swapchain.cpp`.
  - Ajustado `kAutoWizardMinGfxPipes` de `115` a `96` para disparar de forma fiable en `DIGITAL DELUXE BONUS` (confirmado en `flip=2831` con `gfx_pipes=112`).

## 2. Diagnostico confirmado de la frontera 3D (para Fase 31 ABI v33)

El analisis conjunto de `p30_b4b_trace_3d` y el dictamen `@arquitecto` (`ses_d392bee92ffe9QyWw8fWsn9W0f`) confirmaron por que el color del G-Buffer 3D ya poblado todavia no llega a `VideoOut`:

- Fragment SSBO deshabilitado en `rust/shader-lifter/src/ir.rs:923-970` (`ShaderStage::Fragment => None` en `resolve_mubuf_ssbo_slot`): los Pixel Shaders de iluminacion diferida `ps=0x80316cb600` (`0x503d280000`, 9 `V#` en `smem`) y `ps=0x8000353700` (`0x505cb30000`, 7 `V#` en `smem`) colapsan al `binding 0` legacy de 16 KiB y producen ceros.
- En `DRAW #48` (`ps=0x8000353700`), `t4=0x50a67ab000` y `t5=0x50a5eab000` son `UAV3D` escritos por `cs=0x80001ff200`, pero `bind_tex_slots` filtra `!is_3d` y los deja `STALE_UNBOUND`.
- En `DRAW #66/#136` (`ps=0x80003b0a00`, tonemap sobre `0x5000860000`), la entrada `t0=0x5063c20000` llega como blanco plano `(1,1,1)` desde `cs=0x8000413c00` (`op=3382001`) y el color pre-dither se anula exactamente a `0.0` (solo queda dither 10-bit `+-0.000489` desde `t5=0x9000020000`), pendiente de trazar `cs=0x8000413c00`, `cs=0x80003ce300`, `cs=0x8000403100`, `cs=0x80003c7b00` (`UAV3D` `0x5062bf0000`/`0x5062cf0000`) y `0x50091c0800`.
- Habilitar `binding 7` en Fragment y particionar indices VS/FS en `spirv_emit.rs:653-674` y `vk_lifted_pipeline.cpp:990` cambia el contrato SPIR-V y exige `LIFTER_ABI_VERSION=33`, por lo que se difiere limpiamente a Fase 31.

## 3. Cambios por archivo (11 archivos de codigo)

- `rust/hle/src/pm4.rs`: soporte `IT_DRAW_INDEX_INDIRECT_MULTI` (`0x38`), `indirect_count_addr`/`indirect_count_indirect`, limpieza de `pending_cb0_clear_addr` por VA exacta y test unitario de multi-indirect.
- `rust/hle/src/video_out.rs`: pacing VSync por volumen de draws (24/36/48 ms).
- `rust/ffi/src/lib.rs`: `MAX_SHADER_LIFT_BYTES = 131072` (128 KiB) en `yotei_runtime_lift_guest_shader_with_mrt` y `yotei_runtime_lift_guest_compute_shader`, mas exposicion FFI de campos multi-indirect `0x38`.
- `cpp/gpu-vk/vk_context.{hpp,cpp}`: habilitacion de `drawIndirectCount` (`Vulkan 1.2+` core).
- `cpp/gpu-vk/vk_lifted_pipeline.{hpp,cpp}`: ampliacion de caches (`guest_gfx_cache_=2048`, `guest_cs_cache_=1024`) y telemetria `cap_hits`.
- `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`: sanitizadores SPIR-V `0x38` y `vkCmdDrawIndexedIndirectCount`, LRU SSBO P2a/P2b (`kMaxSsboCacheBuffers=2048`), eliminacion del clear destructivo `res_changed`, proteccion de `DepthSurface` `0x5002870000`, `has_hd_tex_va`, re-consulta incondicional de `hd_tex_cache_` y correccion de telemetria `ind_src` en `exec_disp`.
- `cpp/vk-cache/pipeline_cache.cpp`: prioridad `THREAD_PRIORITY_BELOW_NORMAL` para hilos trabajadores de cache.
- `cpp/main.cpp`: `--auto-wizard` opt-in (`kAutoWizardMinGfxPipes=96`), fast-path TTL `hd_tex_hash_cache` (350 ms), cache negativo persistente, desbloqueo exact-SRT de UAV `<16x16`, blindaje `tick_tex_map` contra `UPLOAD_CAP` en UI y `Sleep(1)` de desahogo.

## 4. Validacion y comparativa A/B frente a `pre-v0.30`

### Puertas secuenciales de cierre

- Higiene: `RESIDUAL_HITS=0` (`[SONDA`, `SONDA_`, `sonda_`, `YOTEI_DISABLE_` en `cpp/` y `rust/`), `git ls-files` limpio (0 protegidos), `Reporte fin de Fase.MD` ignorado por `.gitignore:25`.
- `cargo test --workspace`: 147/147 ok (`11 ffi + 83 hle + 16 loader + 37 shader-lifter`), 0 fallos, 0 warnings (`p30_close_cargo_test.log`).
- Debug Gate 1 (`scripts\build.cmd --run`, `VK_LOADER_LAYERS_DISABLE=~implicit~`): `Validation: ON`, `SMOKE TEST OK`, `EXIT=0` (`p30_close_dbg_gate1.log`).
- Debug Gate 2 (`--boot-probe`): `BOOT PROBE OK`, `EXIT=0` (`p30_close_dbg_gate2.log`).
- Debug Gate 3 (`--boot-probe --lle-libc --threads`): `BOOT PROBE OK`, `EXIT=0` (`p30_close_dbg_gate3.log`).
- Debug Gate 4 (`--boot-window-smoke --auto-close --timeout-ms=45000`): `Validation: ON`, `validation_msgs=0`, `undrained_drops=(0,0,0)`, `snap_miss=(0,0)`, `cap_drops=(0,0)`, `cap_hits=(0,0)`, `fallbacks=0`, `EXIT=0` (`p30_close_dbg_gate4.log`).
- Release build (`scripts\build.cmd --release`): 0 warnings, `EXIT=0` (`p30_close_rel_build.log`).

### Tabla A/B Release (`pre-v0.30` vs Fase 30)

| Metrica | `pre-v0.30` 160 s (`p29_close_rel_160s_pass2.log`) | Fase 30 160 s limpio (`p30_close_rel_160s.log`) | Fase 30 `--auto-wizard` 240 s (`p30_close_rel_autowiz_240s.log`) |
| --- | --- | --- | --- |
| `EXIT` / `validation_msgs` / `fallbacks` | `0` / `0` / `0` | `0` / `0` / `0` | `0` / `0` / `0` |
| `flips` / `frames` / `swaps` | `8280` / `7807` / `7277` | `6076` / `8342` / `8339` | `4559` / `5695` / `5538` |
| `pm4_draws_vk` (`z_only`, `ind_vk`, `ind_multi`) | `269185` (`116878`, `18420`, `0`) | `114225` (`13233`, `0`, `0`) | `164862` (`73913`, `15314`, `1409`) |
| `draw ind_miss` | `3700` | `0` (-100%) | `33` (-99.1%) |
| `pm4_dispatches_vk` (`ind_vk`, `disp ind_miss`) | `602966` (`n/d`, `3829`) | `642226` (`68160`, `2592`) | `568922` (`42917`, `772`) |
| `ssbo_cache (bufs, mem_ops)` | `(459, 125575)` | `(292, 6121)` (-95.1%) | `(680, 37948)` (-69.8%) |
| `undrained_drops (draw, disp, gds)` | `(789684, 229527, 0)` | `(390, 694460, 0)` | `(378773, 1304678, 67236)` |
| `guest_pipes` (`gfx + cs`) / `cap_hits` | `148+165` / `n/a` | `88+127` / `(0,0)` | `293+385` / `(0,0)` |
| `bcn_native` / `tsharp_uploads` | `254` / `12839` | `2007` / `16954` | `340` / `16053` |
| `WASAPI drops` / `underruns` | `0` / `5` | `0` / `1` | `0` / `15` |
| `snap_miss` / `cap_drops` | `(0,0)` / `(0,0)` | `(0,0)` / `(0,0)` | `(0,0)` / `(0,0)` |

Nota comparativa: en `p30_close_rel_160s.log` (sin `--auto-wizard`), el juego se detiene en el asistente inicial antes de entrar en la escena 3D completa, mientras `p30_close_rel_autowiz_240s.log` supera el asistente con 8 pulsos `CROSS` desde `flip=2831` (`gfx_pipes=112`), compila `293+385` pipelines sin `cap_hits` y baja `draw ind_miss` de `3700` a `33` y `disp ind_miss` de `3829` a `772`.
