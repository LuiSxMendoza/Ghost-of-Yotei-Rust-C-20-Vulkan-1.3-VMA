# Fase 20 — Precarga `PushConstF32` en `cfg_mode` (`ABI v19`), split-lock APR, cierre del lock-gap PM4 y diagnóstico exacto de GDS/`ind_miss`/`CB_COLOR0`

> **Versión base:** `pre-v0.20` (`HEAD=55f0fe8`, Fase 19 `48b37be`) · **Fecha:** 2026-12-21 · **Rama:** `master`
> **Alcance del corte:** Implementación de `LIFTER_ABI_VERSION=19` (`cfg-pc-preload`), split-lock APR fuera de `Mutex<HleDispatcher>`, cierre del lock-gap en snapshots de dispatches/draws PM4 con ampliación de ring buffers (`PM4_SNAPSHOT_POOL_LEN=1024`, `MAX_GDS_OPS=2048`), decisión final sobre `h=2` de `LibAtrac9`, limpieza de warnings, retirada completa de sondas temporales (`RESIDUAL_HITS=0`), verificación en 4 puertas Debug (`Validation: ON`) + Release 120 s sin sondas y aislamiento exacto de las causas pendientes de `CB_COLOR0` para Fase 21.

---

## 1. Resumen ejecutivo

1. **Precarga `PushConstF32` en `cfg_mode` (`BLK-059`, `LIFTER_ABI_VERSION=19`, `abi=0x5876dc229cee4fa6`):** en `rust/shader-lifter/src/{cache_key,ir,lib}.rs`, el prólogo de `cfg_mode` ahora precarga `PushConstF32` en `s0..pc_limit` sin pisar `WorkgroupId`, asegurando que shaders compute GDS lean correctamente `s0..s2` desde push constants.
2. **Split-lock APR fuera de `Mutex<HleDispatcher>` (`BLK-060`):** en `rust/hle/src/{vfs,sync,kernel}.rs`, `hle_apr_submit_common` difiere las lecturas y marcadores APR mediante `PendingBlockingOp::AprExecute` (`AprExecuteJob`), con contador atómico `apr_bytes_read` y retorno `Ok(bytes_read as usize)` en `apr_cmdbuf_execute`, eliminando la retención prolongada del lock global HLE.
3. **Cierre del lock-gap en snapshots PM4 y ampliación de colas (`BLK-061`):** añadidos `yotei_runtime_pm4_drain_dispatches_with_snapshots` y `yotei_runtime_pm4_drop_counts` en `rust/ffi/src/lib.rs`, `draws_dropped`/`dispatches_dropped` en `rust/hle/src/pm4.rs`, `PM4_SNAPSHOT_POOL_LEN` `256 -> 1024` y `MAX_GDS_OPS` `512 -> 2048`, y telemetría `snap_miss`/`pm4_drops` en `cpp/main.cpp`. En Debug Gate 4 y Release 120 s se alcanza **`snap_miss=(disp=0,draw=0)`**.
4. **Decisión final `LibAtrac9` `h=2` y limpieza de warnings (`BLK-062`):** en `cpp/audio/atrac9_host_decoder.cpp` se formaliza el descarte limpio de los ~`769` superframes `h=2` (streams estéreo secundarios `09 xx xx xx ff fc/fd`, `ch_cfg=7 -> 1`): silencio limpio + resincronización y conteo honesto en `superframes_failed_`, manteniendo `peak=0.533` y `WASAPI drops=0`. Además se limpiaron warnings en `cpp/main.cpp`, `cpp/gpu-vk/vk_swapchain.cpp` (`_dupenv_s`), `rust/hle/src/agc.rs` y `rust/hle/src/pm4.rs`.

---

## 2. Hallazgos de diagnóstico (sondas retiradas, `RESIDUAL_HITS=0`)

Durante la Fase 20 se ejecutaron trazas acotadas (`p20_trace4`..`p20_trace7`, `YOTEI_TRACE_FRAME=1`) con sondas temporales ya retiradas:

- **GDS operativo en GPU:** `rdna2_gds_buffer_` **no** permanece en cero. Tanto en `p20_trace5` como en `p20_trace7` el readback final registró **`total_nz_dwords=6`** (`0xd18`, `0xd1c`, `0xd20`, `0xd28`, `0xd5c`, `0xd64`), y la traza `gds_op` confirmó la secuencia `fill -> cs_80003f7b00 -> copy -> cs_8000304100`. No se introdujo readback GDS→mem en CPU ni se forzó `grid` (se mantiene GPU-only).
- **Causa raíz de `ind_miss`:** en `p20_trace6`, los `160/160` registros `IND_MISS_REC` tenían `readable=true` y `raw=(0, 1, 1)` (`groups_x=0` en memoria invitada), con `0` hits de `WRITE_DATA` (`dst_sel=5`) sobre `0x20028ac6`/`0x200292af`/`0x200292b0`/`0x200962af`/`0x200962b0` y `COPY_DATA=0`.
- **Conteo `pm4_drops`:** se demostró en `p20_trace7` (`pm4_drops=(draw=685,disp=6760,gds=0)`) que `draws_dropped`/`dispatches_dropped` contabilizan toda expulsión histórica del ring buffer circular (`total - 1024`: `1709-1024=685`, `7784-1024=6760`), incluyendo eventos ya drenados. En trazas de 25 s, `MAX_GDS_OPS=2048` redujo `gds_ops_dropped` de `716` a `0`; en Release 120 s aún aparecen `8.047` expulsiones bajo ráfagas sostenidas.
- **Cadena `CB_COLOR0` (`phase20_cb0_capture.png`):** sigue en `unique_rgb=3, dom_rgb=(1,1,1), max_rgba=(2,2,2,255)` debido a tres factores aguas arriba identificados con precisión:
  - `cs_8000399500` (`CS#019`/`CS#020`, `uav=0x5062b40000`) compila con `LocalSize 64x1x1` y `OpImageWrite`, pero emite `[0,0,0]`.
  - Los `5` slots `STALE_UNBOUND` de `D#046` (`ps_80003b0a00`: `0x50091c0800`, `0x5004850000`, `0x50633b0000`, `0x5062be0000`, `0x5039a40000`) no tienen escritor PM4 en `p20_trace7`.
  - `ps_8000417b00` (`D#047`/`D#055`) solo escribe `PushConstant (0,0,0,1)` sobre `0x5000860000`, y `ps_80003f9b00` (`D#048`/`D#056`) aplica dithering `(0..2)`.

---

## 3. Verificación completa

### 3.1 Pruebas Rust (`cargo test --workspace`)

- **Total:** **`98 passed; 0 failed`** (`8` en `yotei-ffi`, `51` en `yotei-hle`, `16` en `yotei-loader`, `23` en `yotei-shader-lifter`).
- Tests nuevos de Fase 20:
  - `yotei-shader-lifter`: `fase20_cfg_mode_gds_preloads_user_sgpr_s2_from_push_constants` (validado con `spirv-val.exe --target-env vulkan1.3`).
  - `yotei-hle`: `fase20_apr_split_lock_deferred_and_bytes_read`.

### 3.2 Cuatro puertas Debug (`VK_LOADER_LAYERS_DISABLE=~implicit~`, `Validation: ON`)

| Puerta | Resultado | Métricas clave |
| --- | --- | --- |
| `scripts\build.cmd --run` | `GATE1_EXIT=0`, `SMOKE TEST OK` | `848` NIDs / `771` handlers, `pipelines.vkcache=3.361.286 B`, `abi=0x5876dc229cee4fa6`, shutdown limpio, `0` warnings de build/validación. |
| `build\yotei_vk.exe --boot-probe` | `GATE2_EXIT=0`, `BOOT PROBE OK` | `total_global=1.026`, `fallbacks=0`, `writes_rejected=0`. |
| `--boot-probe --lle-libc --threads 15s --target-flips 30` | `GATE3_EXIT=0`, `BOOT PROBE OK` | `total_global=1.102.723`, `flips=30`, `frames_decoded=75`, `opens_ok=20 unique=14 bytes_read=54.503.714`, `at9_sf_ok=468`, `at9_sf_fail=0`, `fallbacks=0`, `writes_rejected=0`. |
| `--boot-window-smoke --lle-libc --threads 15s --target-flips 20` | `GATE4_EXIT=0`, `BOOT WINDOW OK` | `505` frames (`guest_blits=294`, `cb0_blits=9`, `cb0_surfaces=98`), `pm4_draws_vk=480 [guest=480]`, `pm4_dispatches_vk=2.436 [guest=2.436, ind_vk=337, ind_miss=76]`, `pm4_drops=(draw=0,disp=1537,gds=0)`, **`snap_miss=(disp=0,draw=0)`**, `gds_vk=(fill=90, copy=321)`, `guest_pipes=24/24+cs=87/87 hits=2.898`, `uav_writes=1.891`, `chain_hits=3.751`, `at9_sf_ok=202`, `at9_sf_fail=0`, **`validation_msgs=0`**, `pipelines.vkcache=3.495.619 B`. |

### 3.3 Corrida Release 120 s sin sondas

Comando: `build-release\yotei_vk.exe --boot-window --auto-close --lle-libc --threads --max-hle-calls 0 --timeout-ms 120000 --target-flips 0` (`p20_release_120s_final.log`, **`REL120_EXIT=0`**):

- **Frames y renderizado:** `15.721` frames Vulkan (`guest_blits=2.329`, `cb0_blits=13.171`, `cb0_surfaces=107`), `pm4_draws_vk=11.517 [guest=11.517]`, `pm4_dispatches_vk=66.507 [guest=66.507, ind_vk=8.359, ind_miss=1.804]`, `pm4_drops=(draw=10.942,disp=67.287,gds=8.047)`, **`snap_miss=(disp=0,draw=0)`**, `gds_vk=(fill=2.157, copy=7.908)`, `guest_pipes=24/24+cs=95/95 hits=80.158`, `pm4_desc_binds=79.828`, `uav_writes=51.004`, `chain_hits=107.278`, `tsharp_uploads=5.248`, `tsharp_cache_hits=29.636`.
- **PM4 / Lifter / Video:** `1.016.385` paquetes PM4 en `19` opcodes (`DRAWS=11.966`, `DISPATCHES=68.311`, `DISPATCH_INDIRECT=10.163`, `DMA_FILL=2.638`, `DMA_COPY=7.908`, `RELEASE_MEM=42.431`); `Shader Lifter`: `catalog=1.481`, `audited=256`, `lifted_ok=256`, `total_inst=118.792`, `unknown=0`; `VideoOut`: `flips=451`, `last_fb=3840x2160` (`0x5005160000`); `Videodec2`: `frames_decoded=582`, `flush=3`, `reset=2`.
- **Captura `phase20_cb0_capture.png`:** `1920x1080` (`8.296.178 B`), `nonzero_pixels=2.042.913/2.073.600`, `non_dominant=31.764 (1.53183%)`, `unique_rgb=3`, `dom_rgb=(1,1,1)`, `min_rgba=(0,0,0,255)`, `max_rgba=(2,2,2,255)`.
- **Audio / VFS / Hilos / Caché:** `AudioOut2`: `blocks=14.164`, `frames=3.625.984`, `nonzero=3.090`, **`peak=0.533`**, `at9_sf_ok=3.989` (vs `4.131` en Fase 19; `flips=451` vs `498`), `at9_sf_fail=769`, **`WASAPI drops=0`**, `underruns=1.040`; `VFS`: `opens_ok=45`, `unique=16`, `bytes_read=74.288.217`, `writes_rejected=0`; `35` hilos Win32 (`fallos=0`, `joined_hle=1`); `GuestRangeCache`: `hits=2.706.884`, `misses=1.839.643`; `libScePad`: `reads=452`; `pipelines.vkcache=3.658.917 B`; `fallbacks=0`, `validation_msgs=0`, `DEVICE_LOST=0`.

---

## 4. Pendientes traspasados a Fase 21

1. **Romper la cadena de ceros en `CB_COLOR0` (`unique_rgb >> 3`):** depurar por qué `cs_8000399500` (`uav=0x5062b40000`) emite `[0,0,0]`, qué datos previos deben poblar los `5` slots `STALE_UNBOUND` de `D#046` (`ps_80003b0a00`) y confirmar el `blend_control` real de `ps_8000417b00` (`D#047`/`D#055`).
2. **Separar telemetría de ring buffers PM4:** distinguir expulsiones históricas de eventos ya drenados frente a `undrained_dropped` reales en `pm4.rs`, y revisar `MAX_GDS_OPS` (`2048` aún registró `8.047` expulsiones en 120 s).
3. **Investigar productor GPU/CPU de `ind_miss` (`groups_x=0` en `0x20028ac6`/`0x200292af`/`0x200962af`)** sin forzar `grid` ni introducir readback GDS→mem en CPU.
