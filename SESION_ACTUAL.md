# SESION_ACTUAL — Apertura Fase 21 (release `pre-v0.21`)

> Memoria viva acotada (**máx. 60 líneas**). `Compactaciones: 1/4 | Ciclo: 88`

## Punto de partida (`pre-v0.21`, rumbo a `v0.1`)

- **Commit Fase 20:** `9ceb44d` (`BLK-059`..`BLK-062`, base `55f0fe8` `pre-v0.20`, sondas retiradas `RESIDUAL_HITS=0`).
- **Base verificada en `pre-v0.21`:**
  - `LIFTER_ABI_VERSION=19` (`abi=0x5876dc229cee4fa6`, `cfg-pc-preload`): GDS activo en GPU (`total_nz_dwords=6` en `rdna2_gds_buffer_`).
  - Split-lock APR fuera de `Mutex<HleDispatcher>` (`PendingBlockingOp::AprExecute`, `AprExecuteJob`, `apr_bytes_read` atómico).
  - Snapshots PM4 sin lock-gap (`PM4_SNAPSHOT_POOL_LEN=1024`, `MAX_GDS_OPS=2048`, `snap_miss=(disp=0,draw=0)`).
  - Decisión final `LibAtrac9` `h=2` (silencio limpio + resync + `superframes_failed_` honesto); builds Debug/Release `0` warnings.
  - `cargo test --workspace`: `98/98` (`8`+`51`+`16`+`23`, con `spirv-val.exe --target-env vulkan1.3`); `848` NIDs / `771` handlers.
  - 4 puertas Debug revalidadas (`VK_LOADER_LAYERS_DISABLE=~implicit~`, `Validation: ON`): `GATE1..4_EXIT=0`, `validation_msgs=0`, `fallbacks=0`, `writes_rejected=0`, `snap_miss=(disp=0,draw=0)`.
  - Release 120 s sin sondas: `15.721` frames, `pm4_draws_vk=11.517`, `pm4_dispatches_vk=66.507 [ind_vk=8.359, ind_miss=1.804]`, `guest_pipes=24/24+cs=95/95`, `118.792` inst. (`unknown=0`), `phase20_cb0_capture.png` (`unique_rgb=3`, `dom_rgb=(1,1,1)`), `AudioOut2 peak=0.533`, `at9_sf_ok=3.989`, `at9_sf_fail=769`, `WASAPI drops=0`.

## Objetivos de Fase 21 (rumbo a `v0.1`)

1. Romper la cadena de ceros en `CB_COLOR0` (`unique_rgb >> 3`): depurar `cs_8000399500` (`uav=0x5062b40000`, emite `[0,0,0]`), los `5` slots `STALE_UNBOUND` de `D#046` (`ps_80003b0a00`) y el `blend_control` de `ps_8000417b00` (`D#047`/`D#055`).
2. Separar `undrained_dropped` reales de expulsiones históricas en `pm4.rs` y revisar `MAX_GDS_OPS`.
3. Rastrear el productor de `ind_miss` (`raw=(0,1,1)` en `0x20028ac6`/`0x200292af`/`0x200962af`) en GPU sin forzar `grid` ni leer GDS en CPU.
4. Vigilar varianza `at9_sf_ok=3.989` vs `4.131` (`flips=451` vs `498`).

## Reglas vigentes

- Solo lectura estricta en `H:\PC Ports Rooms\PS5\Ghost of Yotei\Data\`, `SHA-256.txt` y `.pkg`.
- Temporales en `C:\Users\juanl\AppData\Local\Temp\opencode\`. Sin `git push` ni tags sin aprobación explícita.
- No re-auditar split-lock APR ni decisión `h=2` de `LibAtrac9` sin evidencia nueva.
