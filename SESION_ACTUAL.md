# SESION_ACTUAL — Fase 22 · Checkpoint Bloque 1 (Fase 22 abierta)

> Memoria viva acotada (**máx. 60 líneas**). `Compactaciones: 2/4 | Ciclo: 93`

## Estado del bloque

- Objetivo Bloque 1: gating `YOTEI_TRACE_FRAME` correlacionado draw+dispatch e instrumentación de productores `CB_COLOR0..7`/`DB_Z` para `0x5004850000` y slots `STALE_UNBOUND`.
- Decisiones cerradas: `trace_producers.txt` **mantenido** (solo `YOTEI_TRACE_FRAME=1`); contador `cap_drops` **añadido**; informe Fase 21 **restaurado**; sonda no-PM4 **diferida** al Bloque 2 (árbol sin `[SONDA`).
- Commit local de checkpoint en preparación (sin push/tag; `README.md`, `ESTADO_PROYECTO.md`, `CHANGELOG.md`, Puertas 2–4 y Release 120 s quedan para el cierre completo de Fase 22).

## Aplicado

- `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`: tabla `trace_va_producers_` desde frame 1 (`kTraceMaxProducerVas=4096`), latch tras `has_batch_*`, `*_meta` bufferizados, `dispatch_meta` sobre UAVs reales, `draw_meta` (`fmt`, `raw`, `zvalid`), `describe_producer` con auto-exclusión, `CB0_INH` (`BLK-068`), `trace_producers.txt` con `prev_shader` en hex, y contadores `pm4_dispatch_cap_drop_counter_`/`pm4_draw_cap_drop_counter_` (L188–189, L2260–2273).
- `cpp/main.cpp`: reporta `cap_drops=(disp=...,draw=...)` en el resumen `--boot-window`; copia estado MRT/DB para traza.
- `rust/hle/src/pm4.rs`, `rust/ffi/src/lib.rs`: campos muertos eliminados y test `fase22_clear_state_keeps_context_regs_so_db_writes_need_z_info_format` (`cpp/include/yotei_core.h` regenerado).
- `docs/phase21_cb0_zero_chain_and_pm4_telemetry_report.md` restaurado (título + §1–§3.1) desde `Reporte fin de Fase.MD`, `git show 923f897` y `BLK-063..BLK-065`. `docs/phase22_frame_trace_producers_and_cb0_uav_report.md` actualizado.

## Verificado (secuencial sobre el checkpoint con `cap_drops`, 2026-12-24)

- `cargo test --workspace`: `102/102` (8+53+16+25), `0` warnings, `EXIT=0`.
- Debug `scripts\build.cmd --run` (`VK_LOADER_LAYERS_DISABLE=~implicit~`): `Validation: ON (VK_LAYER_KHRONOS_validation)`, `SMOKE TEST OK`, `0` warnings, `0` mensajes de validación, `EXIT=0` (`build\yotei_vk.exe` 2026-12-24 05:13:25).
- Release `scripts\build.cmd --release`: `[build] OK (Release)`, `102/102`, `0` warnings, `EXIT=0` (`build-release\yotei_vk.exe` 2026-12-24 05:13:59).
- Referencia previa al contador `cap_drops` (binario 23/12 16:24): Release 45 s sin traza (`4810` frames, `undrained_drops=(0,0,0)`, `snap_miss=(0,0)`, `WASAPI drops=0`, `peak=0.533`, `abi=0x9bb5eb20980ef911`); traza `meta4` (`json_invalid=0`, `1806` líneas, `CB0_INH` x14). Coste apagado no es cero literal (16 lecturas contexto Rust + ~184 B/draw en `main.cpp`, sin E/S ni asignaciones).

## Hallazgos clave (Bloque 1)

- 8 VAs `STALE_UNBOUND` (`0x5004850000`, `0x50091c0400/0800/0f00`, `0x5039a40000`, `0x50446c0000`, `0x5061360000`, `0x50633b0000`) ausentes en la tabla de productores (frames 1..1171, lote PM4, incluye `CB0_INH`).
- De las otras 11 VAs `STALE_UNBOUND`, solo 5 tienen pipeline válido (`0x5061bd0000`, `0x5061f10000`, `0x5062050000`, `0x506e8f0000`, `0x5070120000`); las 5 MRT de `ps_8000417e00` y `0x5058b70000` solo `aw=0`/`IND_MISS`.
- Brecha de draws (`3,8..4,0 %`): filtro res-alias Fase 19 (`vk_swapchain.cpp` L3478–3485). `DB_Z_INFO=0x0` (`zvalid=0`) en 336 draws (`126` con `zen=1`, `56` con `zwr=1`). `UAV2D_BLOCKED_CB0`: 196 eventos. `CB0_INH`: 1/frame sobre `0x505cb30000` (`CB_TARGET_MASK=0`).

## Prioridad Bloque 2 (abrir con `@arquitecto` en sesión nueva)

1. **Convivencia `CB0/MRT`↔UAV (§3.3):** destrabar 196 `UAV2D_BLOCKED_CB0` (~14/frame), materializar los 5 slots `MRT1..3` con `flags=1` y resolver `CB0_INH` (`0x505cb30000`, `CB_TARGET_MASK=0`) junto con el filtro L3478–3485.
2. **Profundidad y G-Buffer:** auditar `DB_Z_INFO=0x0` con 126 draws `zen=1` (56 `zwr=1`) y por qué las 5 MRT de `ps_8000417e00` + `0x5058b70000` solo acumulan `aw=0` / sin bit 0.
3. **Sonda acotada no-PM4:** `DMA_DATA`, `WRITE_DATA`, subidas `T#` y despacho sin lote (`execute_pm4_compute`) para las 8 VAs ausentes (incluye `0x50091c0400/0800/0f00`).

## Restricciones activas

- No tocar `AGENTS.md`, `README.md`, `ESTADO_PROYECTO.md`, `CHANGELOG.md` en este checkpoint; no tocar `ps_8000417b00`, `ps_80003f9b00`, `ps_80003b0a00`, `b5/b6` 3D, APR split-lock, `LibAtrac9 h=2` ni GDS GPU-only.
- Solo lectura estricta en `H:\PC Ports Rooms\PS5\Ghost of Yotei\Data\`, `SHA-256.txt` y `.pkg`. Sin push ni tags.
