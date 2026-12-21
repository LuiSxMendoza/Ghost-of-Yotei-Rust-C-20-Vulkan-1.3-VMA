# SESION_ACTUAL — Cierre limpio de Fase 20 (punto de partida Fase 21)

> Memoria viva acotada (**máx. 60 líneas**). `Compactaciones: 0/4 | Ciclo: 88` (reiniciado §1.4/§1.5 al cerrar Fase 20).

## Estado al cierre de Fase 20 (base `pre-v0.20`, rumbo a `v0.1`)

- **Commit base previo:** `55f0fe8` (Fase 19 `48b37be`, `BLK-050`..`BLK-058`).
- **Bloqueos cerrados en Fase 20:** `BLK-059`..`BLK-062` (sondas retiradas, `RESIDUAL_HITS=0`).
- **Lifters / Concurrencia / PM4 / Audio:**
  - `LIFTER_ABI_VERSION=19` (`abi=0x5876dc229cee4fa6`): precarga `PushConstF32` en `s0..pc_limit` en `cfg_mode` (`cfg-pc-preload`).
  - Split-lock APR fuera de `Mutex<HleDispatcher>` (`PendingBlockingOp::AprExecute`, `AprExecuteJob`, `apr_bytes_read` atómico, `apr_cmdbuf_execute` -> `Result<usize, i32>`).
  - Snapshots PM4 sin lock-gap (`yotei_runtime_pm4_drain_dispatches_with_snapshots`, `yotei_runtime_pm4_drop_counts`, `PM4_SNAPSHOT_POOL_LEN=1024`, `MAX_GDS_OPS=2048`, `snap_miss=(disp=0,draw=0)`).
  - Decisión final `LibAtrac9` `h=2` en `cpp/audio/atrac9_host_decoder.cpp` (silencio limpio + resync + `superframes_failed_` honesto).
  - Warnings MSVC/Rust limpiados (`_dupenv_s`, `main.cpp`, `agc.rs`, `pm4.rs`).
- **Verificación de cierre:**
  - `cargo test --workspace`: **`98/98`** (`8`+`51`+`16`+`23`), Debug y Release limpios (`0` warnings).
  - 4 puertas Debug (`VK_LOADER_LAYERS_DISABLE=~implicit~`, `Validation: ON`): `GATE1..4_EXIT=0`, `validation_msgs=0`, `fallbacks=0`, `writes_rejected=0`, `snap_miss=(disp=0,draw=0)`.
  - Release 120 s sin sondas (`p20_release_120s_final.log`, `EXIT=0`): `15.721` frames (`pm4_draws_vk=11.517`, `pm4_dispatches_vk=66.507 [ind_vk=8.359, ind_miss=1.804]`, `pm4_drops=(draw=10.942,disp=67.287,gds=8.047)`, `snap_miss=(disp=0,draw=0)`, `gds_vk=(fill=2.157, copy=7.908)`, `guest_pipes=24/24+cs=95/95 hits=80.158`, `uav_writes=51.004`, `chain_hits=107.278`), `phase20_cb0_capture.png` (`unique_rgb=3`, `dom_rgb=(1,1,1)`, `non_dominant=1.53183%`), `flips=451`, `frames_decoded=582`, `AudioOut2 nonzero=3.090 peak=0.533`, `at9_sf_ok=3.989`, `at9_sf_fail=769`, `WASAPI drops=0`, `validation_msgs=0`, `pipelines.vkcache=3.658.917 B`.

## Punto de partida para Fase 21

1. Depurar `cs_8000399500` (`uav=0x5062b40000`, emite `[0,0,0]`), los `5` slots `STALE_UNBOUND` de `D#046` (`ps_80003b0a00`) y `blend_control` de `ps_8000417b00` (`D#047`/`D#055`) para romper `unique_rgb=3` en `CB_COLOR0`.
2. Rastrear productor de `ind_miss` (`raw=(0,1,1)` en `0x20028ac6`/`0x200292af`/`0x200962af`) sin forzar `grid` ni leer GDS en CPU.
3. Separar `undrained_dropped` reales de expulsiones históricas en `pm4.rs` y revisar `MAX_GDS_OPS`.
4. Vigilar varianza `at9_sf_ok=3.989` vs `4.131` (`flips=451` vs `498`).

## Reglas vigentes

- Solo lectura estricta en `H:\PC Ports Rooms\PS5\Ghost of Yotei\Data\`, `SHA-256.txt` y `.pkg`.
- Temporales en `C:\Users\juanl\AppData\Local\Temp\opencode\`. Sin `git push` ni tags sin aprobación explícita.
- No re-auditar split-lock APR ni decisión `h=2` de `LibAtrac9` sin evidencia nueva.
