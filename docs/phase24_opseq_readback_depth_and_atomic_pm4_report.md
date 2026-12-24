# Fase 24 — Diagnostico readback `op_seq`, dimensiones de depth Oberon y drenado atomico PM4

- Version base: `pre-v0.24` (`29d1f2a`)
- Bloque cubierto en este documento: Bloque 1 (diagnostico `~0.998`, fix Oberon `0xA007` + guarda `zvalid`, y drenado atomico FFI `yotei_runtime_pm4_drain_batch`)
- ABI de shaders: `LIFTER_ABI_VERSION=22` (`abi=0x7881d0e6f7692661`, sin cambios en `rust/shader-lifter/`)
- Ultima actualizacion: 2026-12-24

## 1. Resumen ejecutivo

En el Bloque 1 de la Fase 24 se resolvieron tres objetivos acotados:

- Diagnostico con evidencia por evento `op_seq`: se confirmo la causa raiz completa del frame final `CB0` saturado en blanco uniforme (`[0.997559..0.999023]`), dejando una especificacion cerrada para el Bloque 2 sin tocar `rust/shader-lifter/` ni `cpp/gpu-vk/vk_swapchain.cpp` en este corte.
- Registro Oberon de dimensiones de depth (`db_width`/`db_height`): se confirmo mediante sonda temporal (ya retirada, `RESIDUAL_HITS=0`) que PS5 Oberon utiliza `REG_DB_DEPTH_SIZE_XY_OBERON = 0xA007`, se decodifico con precedencia sobre `0xA00F` y se agrego guarda `zvalid` en `record_draw`.
- Drenado atomico FFI PM4: se implemento `yotei_runtime_pm4_drain_batch` bajo un unico `dispatcher.lock()` con corte coherente `cutoff_op_seq`, integrandolo en `cpp/main.cpp` y manteniendo intactas las 4 funciones FFI heredadas.

## 2. Diagnostico del frame `~0.998` (Bloque 1 -> especificacion Bloque 2)

### 2.1 Evidencia y validez de la traza

- Traza base: `C:\Users\juanl\AppData\Local\Temp\opencode\p24_b1_trace\trace.jsonl` (`110` archivos, `100663064` bytes, `trace.jsonl` de `259471` bytes, `2026-12-24 16:16:13`), frame `3216` (`30` draws + `10+18` dispatches).
- Log correspondiente: `C:\Users\juanl\AppData\Local\Temp\opencode\p24_b1_trace2.log`.
- Alertas explicadas en `p24_b1_trace2.log`: `undrained_drops=(draw=0,disp=448,gds=0)` y `WASAPI drops=208224` se deben exclusivamente a los readbacks sincronos de traza deteniendo el hilo de render (`PM4_SNAPSHOT_POOL_LEN=1024`), no al comportamiento normal del runtime.
- Separacion temporal: el `phase21_cb0_capture.png` de las `16:20:27` pertenece a la corrida posterior de `[SONDA_DB_REGS]` y no se mezcla con `p24_b1_trace` (`16:16:13`).

### 2.2 Cadena causal confirmada (shaders verificados byte a byte contra `all_shaders.xpps`, delta `+0x1364`)

1. `PS=0x80003f9b00` (`DRAW#21`, `0x5005160000`) aplica tonemap/dither fielmente de `1.0` a `[0.997559..0.999023]`.
2. `PS=0x80003d6400` (`DRAW#09`, `bl=True`, `0x40010400 = dst*src.a`) multiplica el valor previo `[0.999512..1.0]` por `AO=1.0` (los eventos `op=19016..19018` cayeron en `UAV2D_IND_MISS`).
3. `PS=0x80003b0a00` (`DRAW#20`, `0x5000860000`) satura a `[0.999512..1.0]` alimentado por el bloom `t2=0x508df50000` (`minL=[0,287.5,2822]`, `maxL=[0,65504,65504]`).
4. Con depth reverse-Z `0x5002870000=0.0`, `CS=0x80003ed700` llena `0x5062b40000` (`1920x1080`) con `G=65024`; luego `CS=0x80003d0000` escribe `[0,0,0]` solo sobre `960x540` (25% del buffer).
5. En `cpp/gpu-vk/vk_swapchain.cpp:3204-3209` y `2171-2177`, se sobreescribe `active_w/h=1920x1080` y se ignora el `T# 960x540` en `DRAW#19` (`PS=0x8000415e00`), filtrando el 75% de `65024` hacia el blur de bloom (`op=19104..19118`).

### 2.3 Especificacion cerrada para Bloque 2 (con `LIFTER_ABI_VERSION=23`)

- Crop de textura `T#` en `cpp/gpu-vk/vk_swapchain.cpp`: aplicar `req_w`/`req_h` respetando `T#` (`960x540`), acotando `T# 3840x2160` a `1920x1080` para alinear con `att_req_w` (linea `3497`), e incluir `(src_w, src_h)` en la llave de `rdna2_tex_cached_*` (lineas `2117-2120`).
- Clear por `renderArea` en `cpp/gpu-vk/vk_swapchain.cpp:3579-3648`: `LOAD_OP_CLEAR` solo limpia `960x540` sobre superficies `1920x1080` en `DRAW#10`/`#11`.
- Opcodes faltantes en `rust/shader-lifter/` (requiere subir `LIFTER_ABI_VERSION` de `22` a `23` y validar con `spirv-val.exe --target-env vulkan1.3`): `MIMG op=0x37` (`PS=0x80003ea900`/`0x80003df400`), `MIMG op=0x4f` (`CS=0x80003d0000`), `MIMG op=0x24` (`CS=0x80003f5300`), `MIMG op=0x1f` ignorado (`CS=0x80003ed300`) y `DS op=0xdf` ignorado (`CS=0x80003edb00`).
- Investigacion `ind_miss` y diseno de materializacion de Depth/Stencil Vulkan real (`zvalid=1`).

## 3. Dimensiones de depth Oberon (`0xA007`) y guarda `zvalid`

- Sonda temporal `p24_b1_sonda_run.log` (`2026-12-24 16:20:27`, retirada posteriormente): `draw_seq=1,3,4` confirmaron `db_z_info=0xa0000183`, `zr=zw=0x5002870000`, `0xa007=0x086f0eff` (`3840x2160`), `0xa00d=0x08700f00`, `0xa013`/`0xa015=0x50048500` y ausencia total de `0xA00F` (confirmado tambien en `AGC_V11_BANK0_REGS` de `rust/hle/src/agc.rs`).
- Cambio en `rust/hle/src/pm4.rs`:
  - Agregada constante `REG_DB_DEPTH_SIZE_XY_OBERON = 0xA007`.
  - `db_dimensions()` consulta primero `0xA007` (saltando valor `0`, default V11) y cae a `REG_DB_DEPTH_SIZE_XY = 0xA00F` solo como fallback GFX9, validando rango `2..=16384`.
  - En `record_draw`, se exige `zvalid = (db_z_info & 0x7) != 0 && (db_z_read_base != 0 || db_z_write_base != 0)` antes de publicar `(db_width, db_height)`.
- Verificacion en vivo (`p24_b1_dbverify\trace.jsonl`, sin readbacks): `ZVALID_DIMS={(3840, 2160): 1}`, `ZOFF_DIMS={(0, 0): 1}`. Muestra: `frame=3032`, `seq=2766`, `cb0=0x5000860000`, `zr=zw=0x5002870000`, `ht=0x50050c0000`, `info=0xa0000183`, `w=3840`, `h=2160`, `zvalid=1`.
- Sin materializacion de Depth Buffer Vulkan en este bloque (se mantiene acotado al Bloque 2).

## 4. Drenado atomico FFI PM4 (`yotei_runtime_pm4_drain_batch`)

- `rust/hle/src/pm4.rs`: agregados `Pm4BatchCutoff` y `Pm4Tracker::compute_drain_batch_cutoff(...)` con bandera `has_more` explicita (evita depender de `cutoff != u64::MAX`), garantizando orden causal por `op_seq` entre colas activas (`max_* > 0`) y progreso estricto sin livelock.
- `rust/ffi/src/lib.rs`:
  - Agregados `YoteiPm4DrainBatchBuffers`, `YoteiPm4DrainBatchResult`, helper `map_pm4_gds_op` (reutilizado por `yotei_runtime_pm4_drain_gds_ops`) y `yotei_runtime_pm4_drain_batch` bajo un unico `dispatcher.lock()`.
  - Guarda de seguridad agregada tras la contra-auditoria de `@arquitecto`: validacion de `max_d.checked_mul(stride)` y techo `<= isize::MAX` antes de invocar `ptr::add` / `from_raw_parts_mut`.
  - Se conservan intactas las 4 funciones FFI heredadas (`yotei_runtime_pm4_drain_draws`, `yotei_runtime_pm4_drain_dispatches`, `yotei_runtime_pm4_drain_dispatches_with_snapshots`, `yotei_runtime_pm4_drain_gds_ops`).
  - `last_drained_*_seq` solo avanza sobre los eventos efectivamente entregados, preservando la honestidad de `undrained_*_dropped`.
- `cpp/main.cpp`:
  - Reemplazados los 3 bloques consecutivos de drenado PM4 por una sola llamada `yotei_runtime_pm4_drain_batch` (`max_dispatches=128`, `max_gds_ops=256`, `max_draws=128`, preservando `cap_drops=(0,0)` frente a `kMaxRdna2SlotsPerFrame=256`).
  - `st->pm4_batch_has_more` fuerza drenado en el siguiente tick cuando alguna cola se trunca, y `st->last_pm4_dma_total` solo avanza con `batch_res.dma_total_pkts` cuando `!batch_res.has_more`.

## 5. Contra-auditoria `@arquitecto` sobre `git diff`

Se ejecuto una contra-auditoria dedicada via `ask_antigravity.ps1` (`ses_d55c54fc5ffexrBDb6XwKXRzeN`) antes de la validacion secuencial:

- Se adopto y corrigio la brecha real de overflow / `isize::MAX` en `disp_srt_stride` y `disp_vsharp_stride` dentro de `yotei_runtime_pm4_drain_batch`.
- Se adopto la bandera explicita `has_more` en `compute_drain_batch_cutoff`.
- Se corrigieron los offsets SH GFX6/7 en ambos tests nuevos a `REG_SPI_SHADER_PGM_LO_VS - PM4_SH_REG_BASE` y `REG_SPI_SHADER_PGM_LO_PS - PM4_SH_REG_BASE` (con aserciones reales de `vs_pgm`/`ps_pgm`), se reemplazo la sobrescritura manual de `pm4.last_drained_draw_seq = 2` por `assert_eq!`, y se ampliaron los casos borde (`2x2`, `16384x16384`, aislados `w=1`/`h=1`/`w=16385`/`h=16385`, `zr=zw=0`, solo `zr!=0`, `usize::MAX`, y `dst_disp_srt_flat=null` con `out_disp_srt_lens!=null`).
- `cpp/main.cpp` quedo validado sin cambios adicionales.

## 6. Resultados de validacion secuencial (checkpoint Bloque 1)

- `cargo test --workspace` (`p24_b1_cargo_test.log`): `EXIT=0`, `112/112` (`9+60+16+27`, `0` warnings). Incluye `fase24_oberon_db_depth_size_xy_y_guarda_zvalid`, `fase24_compute_drain_batch_cutoff_ordena_y_respeta_max_cero` y `fase24_pm4_drain_batch_orden_truncamiento_y_guardas`.
- Debug `scripts\build.cmd --run` (`VK_LOADER_LAYERS_DISABLE=~implicit~`, `p24_b1_dbg_run.log`): `EXIT=0`, `Validation: ON`, `[SelfCheck] cb_format=OK`, `SMOKE TEST OK`, `0` warnings.
- Debug Gate 4 (`--boot-window-smoke --auto-close --timeout-ms=45000 --target-flips 20`, `p24_b1_dbg_g4.log`): `EXIT=0`, `Validation: ON`, `BOOT PROBE OK`, `BOOT WINDOW OK`, `frames=703`, `guest_blits=409`, `cb0_blits=64`, `cb0_surfaces=108`, `pm4_draws_vk=394`, `pm4_dispatches_vk=2397 [ind_vk=334, ind_miss=76]`, `undrained_drops=(0,0,0)`, `snap_miss=(0,0)`, `cap_drops=(0,0)`, `gds_vk=(fill=88, copy=315)`, `guest_pipes=24/24+cs=87/87 hits=2851`, `at9_sf_ok=126`, `at9_sf_fail=0`, `validation_msgs=0`.
- Release build (`scripts\build.cmd --release`, `p24_b1_rel_build.log`): `EXIT=0`, `0` warnings (`build-release\yotei_vk.exe`, `3604992` bytes, `2026-12-24 16:55:37`).
- Release 45 s sin traza (`p24_b1_rel_notrace_45.log`): `EXIT=0`, `BOOT PROBE OK`, `BOOT WINDOW OK`, `frames=4750`, `guest_blits=2048`, `cb0_blits=2473`, `cb0_surfaces=117`, `pm4_draws_vk=3822`, `pm4_dispatches_vk=24798 [ind_vk=3273, ind_miss=732]`, `pm4_drops=(draw=3713,disp=24506,gds=1891)`, `undrained_drops=(0,0,0)`, `snap_miss=(0,0)`, `cap_drops=(0,0)`, `gds_vk=(fill=849, copy=3090)`, `guest_pipes=24/24+cs=95/95 hits=30148`, `flips=183`, `frames_decoded=582`, `dbOlWdppb4o=4738`, `fallbacks=0`, `writes_rejected=0`, `validation_msgs=0`, `pipelines.vkcache=4382191` bytes, `WASAPI stats: pushed_frames=1729792 played_frames=1716640 drops=13152 underruns=184`, captura CB0 `unique_rgb=1`, `dom_rgb=(255,255,255)`, `min_lin=0.997559`, `max_lin=0.999023` (esperado: el fix visual corresponde al Bloque 2).
- Release 45 s con traza acotada sin readback (`p24_b1_dbverify.log`): `EXIT=0`, `frames=4717`, `undrained_drops=(0,0,0)`, `snap_miss=(0,0)`, `cap_drops=(0,0)`, `validation_msgs=0`, `WASAPI drops=3424`, `ZVALID_DIMS={(3840, 2160): 1}`, `ZOFF_DIMS={(0, 0): 1}`.
- Alerta abierta para cierre de Fase 24: `WASAPI drops=13152` en Release 45 s sin traza (y `3424` en `dbverify`), frente a `drops=0` en la corrida Release 120 s de `pre-v0.24`. Verificar si se trata de un pico inicial de arranque o de una regresion en la corrida Release 120 s del cierre de fase.
- Higiene: `RESIDUAL_HITS=0` (`cpp=0`, `rust=0`) para `[SONDA`.

## 7. Archivos tocados en Bloque 1

- `rust/hle/src/pm4.rs`
- `rust/ffi/src/lib.rs`
- `cpp/main.cpp`
- `docs/phase24_opseq_readback_depth_and_atomic_pm4_report.md`
- `BLOQUEOS_SUPERADOS.md` (`BLK-074`, `BLK-075`)
- `SIGUIENTE_PASO.md`
- `SESION_ACTUAL.md`
- `Reporte fin de Fase.MD` (local, ignorado por git)
