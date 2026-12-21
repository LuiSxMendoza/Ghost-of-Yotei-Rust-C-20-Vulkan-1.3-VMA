# SIGUIENTE_PASO — Fase 21: contenido no trivial en `CB_COLOR0`, productor de `ind_miss` y telemetría real de drops PM4

## Punto de partida exacto (cierre Fase 20)

Al cierre de la Fase 20 (`BLK-059`..`BLK-062`, sondas P20 retiradas con `RESIDUAL_HITS=0`, commit local sobre `55f0fe8` / `pre-v0.20`):

- **Shader Lifter (`LIFTER_ABI_VERSION=19`, `abi=0x5876dc229cee4fa6`):** prólogo `cfg_mode` con precarga `PushConstF32` en `s0..pc_limit` (`cfg-pc-preload`) sin pisar `WorkgroupId`, validado con `spirv-val.exe --target-env vulkan1.3`.
- **Concurrencia APR y PM4:** split-lock APR fuera de `Mutex<HleDispatcher>` (`PendingBlockingOp::AprExecute` / `AprExecuteJob` / `apr_bytes_read` atómico / `apr_cmdbuf_execute` `Result<usize, i32>`); lock-gap de snapshots PM4 cerrado (`yotei_runtime_pm4_drain_dispatches_with_snapshots`, `yotei_runtime_pm4_drop_counts`, `PM4_SNAPSHOT_POOL_LEN=1024`, `MAX_GDS_OPS=2048`, **`snap_miss=(disp=0,draw=0)`**).
- **Audio (`LibAtrac9` `h=2`):** decisión final formalizada en `cpp/audio/atrac9_host_decoder.cpp` (silencio limpio + resync + conteo honesto en `superframes_failed_`, `peak=0.533`, `WASAPI drops=0`).
- **Métricas base (Release 120 s sin sondas, `p20_release_120s_final.log`):** `15.721` frames (`guest_blits=2.329`, `cb0_blits=13.171`, `cb0_surfaces=107`, `pm4_draws_vk=11.517 [guest=11.517]`, `pm4_dispatches_vk=66.507 [guest=66.507, ind_vk=8.359, ind_miss=1.804]`, `pm4_drops=(draw=10.942,disp=67.287,gds=8.047)`, `snap_miss=(disp=0,draw=0)`, `gds_vk=(fill=2.157, copy=7.908)`, `guest_pipes=24/24+cs=95/95 hits=80.158`, `uav_writes=51.004`, `chain_hits=107.278`, `tsharp_uploads=5.248`, `tsharp_cache_hits=29.636`), `phase20_cb0_capture.png` (`1920x1080`, `unique_rgb=3`, `dom_rgb=(1,1,1)`, `min=(0,0,0,255)`, `max=(2,2,2,255)`, `non_dominant=1.53183%`), `frames_decoded=582`, `flips=451`, `AudioOut2 nonzero=3.090`, `peak=0.533`, `at9_sf_ok=3.989`, `at9_sf_fail=769`, `WASAPI drops=0`, `validation_msgs=0`, `fallbacks=0`, `writes_rejected=0`, `98/98` tests Rust, `848` NIDs / `771` handlers.

## Plan concreto para Fase 21

1. **Romper la cadena de ceros en `CB_COLOR0` real (`0x5005160000`/`0x5007190000`, objetivo `unique_rgb >> 3`):**
   - Depurar por qué `cs_8000399500` (`CS#019`/`CS#020`, `uav=0x5062b40000`, `LocalSize 64x1x1`, `OpImageWrite`) emite `[0,0,0]`.
   - Rastrear qué pase o recurso previo debe poblar los `5` slots `STALE_UNBOUND` de `D#046` (`ps_80003b0a00`: `0x50091c0800`, `0x5004850000`, `0x50633b0000`, `0x5062be0000`, `0x5039a40000`).
   - Verificar `blend_control` y entradas reales de `ps_8000417b00` (`D#047`/`D#055`, actualmente `PushConstant (0,0,0,1)` sobre `0x5000860000`) y el dithering `(0..2)` de `ps_80003f9b00` (`D#048`/`D#056`).
2. **Investigar productor de `ind_miss` (`raw=(0,1,1)` en `0x20028ac6`/`0x200292af`/`0x200292b0`/`0x200962af`/`0x200962b0`):**
   - Confirmar qué shader compute o DMA previo debe escribir `groups_x > 0` en memoria invitada.
   - **No forzar `grid` ni introducir readback GDS→mem en CPU**; mantener ejecución GPU-only.
3. **Separar telemetría real de drops en ring buffers PM4 (`rust/hle/src/pm4.rs`):**
   - Distinguir expulsiones históricas de eventos ya drenados frente a `undrained_dropped` reales en `recent_draws`/`recent_dispatches`/`recent_gds_ops`.
   - Evaluar dimensionado de `MAX_GDS_OPS` (en 25 s quedó en `0`, pero en 120 s registró `8.047` expulsiones bajo ráfagas sostenidas).
4. **Vigilar regresión menor de throughput (`at9_sf_ok=3.989` vs `4.131`, `flips=451` vs `498`):**
   - Comprobar en una corrida Release 120 s comparativa si es varianza normal de arranque o contención puntual.

## No tocar sin evidencia nueva

- Split-lock APR (`PendingBlockingOp::AprExecute`, `apr_bytes_read`, `apr_cmdbuf_execute`).
- Decisión final `LibAtrac9` `h=2` (`cpp/audio/atrac9_host_decoder.cpp`).
- Snapshots inmutables PM4 y `PM4_SNAPSHOT_POOL_LEN=1024`.
- GPU-only GDS→mem en `pm4.rs`/`resolve_indirect_slot`.

## Criterios de salida

- Cadena de ceros rota en `CB_COLOR0` real con contenido no trivial (`unique_rgb >> 3`).
- Telemetría `undrained_dropped` diferenciada de expulsiones históricas en `pm4.rs`.
- `cargo test --workspace` (>=98 tests con `spirv-val.exe --target-env vulkan1.3`), 4 puertas Debug (`Validation: ON`) + Release 120 s con `EXIT_CODE=0`, `validation_msgs=0`, `fallbacks=0`, `writes_rejected=0`, `snap_miss=(disp=0,draw=0)`, `WASAPI drops=0` y `peak ~0.533`.
