# SIGUIENTE_PASO — Fase 22 · Bloque 2: convivencia `CB0/MRT`↔UAV, profundidad/G-Buffer y sonda no-PM4

## Punto de partida exacto (Checkpoint local de Bloque 1, Fase 22 abierta)

- Gating de traza corregido (`BLK-066`): ventana por frame con lote PM4, tabla de productores en RAM desde el frame 1 (`trace_producers.txt` **mantenido**, solo activo con `YOTEI_TRACE_FRAME=1`), `undrained_drops=(0,0,0)` con la traza encendida; `draw_meta` JSON válido (`BLK-067`); `CB0_INH` y `prev_shader` en hex corregidos (`BLK-068`).
- Contador de recorte por tope añadido (`cap_drops=(disp=...,draw=...)` en el resumen `--boot-window`, `kMaxRdna2SlotsPerFrame=256` / `128` dispatches en `vk_swapchain.cpp` L2260–2273) sin mantener eventos pendientes todavía.
- Informe truncado de Fase 21 restaurado (`docs/phase21_cb0_zero_chain_and_pm4_telemetry_report.md`, sin inventar métricas). Informe del Bloque 1: `docs/phase22_frame_trace_producers_and_cb0_uav_report.md`.
- Sin sondas `[SONDA` en el árbol; sin push ni tags. `README.md`, `ESTADO_PROYECTO.md` y `CHANGELOG.md` quedan para el cierre completo de Fase 22.

## Resultado consolidado del Bloque 1

- `0x5004850000` y 7 VAs hermanas (`0x50091c0400/0800/0f00`, `0x5039a40000`, `0x50446c0000`, `0x5061360000`, `0x50633b0000`) no las escribe ningún draw (CB/MRT/DB) ni dispatch (UAV) del lote hasta el cierre de la ventana de traza (frame 1171 de 4628): descarte de la vía draw/dispatch PM4 con ese alcance (salvedades en `docs/phase22_frame_trace_producers_and_cb0_uav_report.md`, §8).
- De las otras 11 VAs `STALE_UNBOUND`, solo 5 tienen eventos con pipeline válido (`flags` bit0: `0x5061bd0000`, `0x5061f10000`, `0x5062050000`, `0x506e8f0000`, `0x5070120000`); las 5 MRT de `ps_8000417e00` y `0x5058b70000` solo acumulan `aw=0`/`IND_MISS`.
- Brecha de draws (`3,8..4,0 %`): filtro de aliasing de resolución de Fase 19 (`vk_swapchain.cpp` L3478–3485). `CB0_INH`: 1 draw por frame renderiza sobre `0x505cb30000` con `CB_COLOR0..7` y máscaras a cero.

## Tres frentes priorizados para abrir Bloque 2 (con `@arquitecto` en sesión nueva)

1. **Convivencia `CB0/MRT`↔UAV (§3.3 pendiente):**
   - Destrabar los `196` eventos `UAV2D_BLOCKED_CB0` (~14/frame) resolviendo la asimetría `ensure_cb0_surface` / `ensure_uav_surface` sin invalidar descriptores ya enlazados y validando barreras/layouts (`COLOR_ATTACHMENT_OPTIMAL` ↔ `GENERAL`).
   - Materializar los 5 slots `MRT1..3` con `flags=1` (`0x5061bd0000`, `0x5061f10000`, `0x5062050000`, `0x506e8f0000`, `0x5070120000`).
   - Resolver el draw `CB0_INH` (`0x505cb30000` con `CB_TARGET_MASK=0`) junto con el filtro de resolución (`vk_swapchain.cpp` L3478–3485) antes de evaluar intercalado por `op_seq`.
2. **Profundidad y G-Buffer:**
   - Auditar por qué `DB_Z_INFO=0x0` (`zvalid=0`) en los 336 draws con `126` draws `zen=1` (`56` con `zwr=1`).
   - Auditar por qué las 5 MRT de `ps_8000417e00` (`0x5066bf0000`, `0x5067be0000`, `0x5069bc0000`, `0x506bba0000`, `0x506cb90000`) y `0x5058b70000` solo acumulan `aw=0` / `flags` sin bit 0.
3. **Sonda acotada no-PM4 (solo al iniciar Bloque 2, limpiar antes de cerrar fase):**
   - Registrar destinos de `DMA_DATA` (fill/copy), `WRITE_DATA`, subidas CPU de `T#` y despacho sin lote (`execute_pm4_compute`), cruzados con las 8 VAs sin productor draw/dispatch (incluyendo el bloque compacto `0x50091c0400/0800/0f00`).

*(Seguimiento secundario: revisar `ind_miss` aguas arriba en `0x20028ac6*`, `0x200292af*`, `0x200962af*` sin forzar `grid` ni CPU readback GDS; si `cap_drops` resulta >0 en Debug/compilación fría, evaluar drenaje entre frames.)*

## No tocar sin evidencia nueva

- `ps_8000417b00`, `ps_80003f9b00`, `ps_80003b0a00`.
- Split-lock APR, decisión `LibAtrac9 h=2`, rutas 3D `b5/b6`.
- Cadena GDS GPU-only (sin readback CPU ni `grid` forzado).

## Criterios de salida de Fase 22 completa

- Origen de `0x5004850000` y familia cerrado (incluida la vía no-PM4) y diseño `CB0/MRT`↔UAV validado sin warnings de `VK_LAYER_KHRONOS_validation`.
- `cargo test --workspace` en verde + 4 puertas Debug + Release 120 s (`EXIT=0`, `validation_msgs=0`, `snap_miss=(0,0)`, `fallbacks=0`, `writes_rejected=0`, `WASAPI drops=0`).
- Actualizar `README.md`, `ESTADO_PROYECTO.md`, `CHANGELOG.md` y ampliar `docs/phase22_frame_trace_producers_and_cb0_uav_report.md` (al abrir Fase 23+, crear siempre su `docs/phase<N>_<tema>_report.md`).
