# Fase 22 — Traza por frame con tabla de productores `CB_COLOR0..7`/`DB_Z` y descarte de la vía draw/dispatch para `0x5004850000` (Bloque 1)

> - **Base:** `pre-v0.22` sobre `940f5e5` (`master`). **Checkpoint local del Bloque 1** (2026-12-24); Fase 22 sigue **abierta** pendiente del Bloque 2. Sin push ni tag.
> - **Alcance de este informe:** Bloque 1 (instrumentación, tabla de productores, contador `cap_drops` y restauración del informe de Fase 21). El Bloque 2 (convivencia `CB0/MRT`↔UAV, profundidad/G-Buffer y sonda no-PM4) se resume en §7 y este informe se ampliará al cerrarlo.
> - **Objetivo de la fase** (`README.md`): instrumentar productores `CB_COLOR1..7`/`DB_Z`, unificar el gating de traza draw+dispatch en el mismo frame tardío y resolver la convivencia `CB0`↔UAV antes de intentar intercalado por `op_seq`.
> - **Líneas de código citadas:** corresponden al árbol de trabajo del checkpoint del Bloque 1 (2026-12-24).
> - **Convención documental:** al abrir futuras fases (Fase 23+) se creará siempre su `docs/phase<N>_<tema>_report.md` correspondiente.

---

## 1. Resumen ejecutivo

1. **Gating de traza corregido (`BLK-066`).** Con la traza encendida en modo `meta-only` se perdían dispatches reales solo por capturar (`undrained_drops=(draw=0,disp=528,gds=0)`), la ventana contaba frames sin lote PM4 y la tabla de productores solo se poblaba dentro de la ventana. Tras la corrección, `undrained_drops=(0,0,0)` con la traza encendida, y draws y dispatches del mismo frame caen en la misma ventana.
2. **Instrumentación de productores.** Todo draw del lote deja un `draw_meta` con `CB_COLOR0..7` y `DB_Z`, todo dispatch un `dispatch_meta` con sus UAV reales, y una tabla en RAM (desde el frame 1) registra qué escribe cada VA. En la captura final: 1806 líneas JSON, 0 inválidas.
3. **Resultado sobre `0x5004850000`.** De los 19 slots `STALE_UNBOUND`, 8 no aparecen en la tabla de productores: ningún draw ni dispatch del lote las escribe. Queda descartada la vía draw/dispatch PM4 para esas 8 VAs (con el alcance de §8); la vía no-PM4 sigue sin instrumentar.
4. **Matiz sobre los otros 11 slots.** Solo 5 tienen algún evento con pipeline válido. Las cinco MRT de `ps_8000417e00` y `0x5058b70000` solo acumulan eventos sin pipeline válido o indirectos fallidos, y siguen leyéndose como `STALE_UNBOUND`.
5. **Dos defectos propios, detectados en validación y corregidos (`BLK-067`, `BLK-068`).** El dictamen externo no los vio: líneas `draw_meta` JSON inválido y writes sobre `CB_COLOR0` heredado que la tabla omitía.
6. **Sin cambios de render.** El bloque no introduce cambios de render intencionados; la salida `CB_COLOR0` (`unique_rgb=3` desde Fase 21) no se ha vuelto a capturar.

---

## 2. Punto de partida y dictamen

- **Herencia de Fase 21 (`BLK-065`):** `phase21_cb0_capture.png` en `unique_rgb=3`; `cs_8000399500` (`uav=0x5062b40000`) lee slots `STALE_UNBOUND`; el intercalado por `op_seq` no es seguro mientras falten productores de `0x5004850000` y superficies hermanas.
- **Primera implementación del bloque:** con la traza encendida aparecían `undrained_drops=(draw=0,disp=528,gds=0)`, la ventana contaba frames aunque no llevaran lote, la tabla solo existía dentro de la ventana, `dispatch_meta` describía UAVs ya filtrados y `fmt` de `CB_COLORn` se leía de los 8 bits bajos de `info` (`8`/`40` en vez de `2`/`10`).
- **Dictamen de `@arquitecto`** (puente de solo lectura a Antigravity): **NO APTO**. El plan mínimo corregido se aplicó íntegro y se revalidó; causas y solución están en `BLK-066`. Queda vigente, sin implementar, el §3.3 de ese dictamen (diseño de convivencia `CB0`↔UAV para el Bloque 2).

---

## 3. Cambios implementados

### 3.1 `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`

- **Tabla de productores en RAM** `trace_va_producers_`, activa desde el frame 1 cuando `trace_max_frames_ > 0` (`trace_producers_active_`, L1459). Cota `kTraceMaxProducerVas = 4096` (`vk_swapchain.hpp` L559). Se limpia al cerrar la ventana (L2252–2254) y en `shutdown()` (L4661).
- **Latch de ventana detrás de `has_batch_dispatches`/`has_batch_draws`** (L2241): la ventana solo cuenta frames con lote PM4.
- **`*_meta` bufferizados por frame** en `trace_meta_jbuf`/`trace_meta_tbuf`, con un volcado por archivo y frame (L1478–1486 y L4077–4088). Antes se abrían dos `std::ofstream` por línea dentro de `render_guest_frame`.
- **Helper de registro:** `trace_record_producer` (L1491), `describe_producer` (L1529; auto-exclusión `SELF_ONLY` y sufijo `/PREV` para no culpar al propio evento) y `dump_trace_producers` (L1562; TSV de 18 columnas a `trace_producers.txt`, invocado al cerrar la ventana en L4094). Decisión cerrada: `trace_producers.txt` se **mantiene** (solo activo con `YOTEI_TRACE_FRAME=1`).
- **Contador de recorte por tope (`cap_drops`):** `pm4_dispatch_cap_drop_counter_` y `pm4_draw_cap_drop_counter_` (reinicio en `init()` L188–189; incremento en L2260–2273 cuando el lote excede `kMaxRdna2SlotsPerFrame / 2 = 128` dispatches o `256 - n_disp` draws; getters en `vk_swapchain.hpp`). Se reportan en el resumen `--boot-window` como `cap_drops=(disp=...,draw=...)`.
- **`dispatch_meta`** (L3051, L3090) sobre `d.uav_addrs`/`d.uav3d_addrs` reales, con causas diferenciadas: `UAV2D`, `UAV3D`, `UAV2D_BLOCKED_CB0`, `UAV2D_BLOCKED_3D`, `UAV2D_NO_SURF`, `UAV3D_NO_SURF`, `UAV3D_BLOCKED_2D`, `UAV2D_IND_MISS`.
- **`draw_meta`** (L3360–3422): `CB_COLOR0..7` como `CB0`/`MRT1..MRT7` (`kTraceMrtKinds`, L1471) con `fmt=(info>>2)&0x1F`, `raw`, dimensiones y máscaras `CB_TARGET_MASK`/`CB_SHADER_MASK`; `DB_Z_RD`, `DB_Z_WR` y `DB_HTILE` con `zvalid=(DB_Z_INFO&0x7)!=0`.

### 3.2 `rust/hle/src/pm4.rs`, `rust/ffi/src/lib.rs`, `cpp/main.cpp`

- `Pm4DrawEvent`/`YoteiPm4DrawEvent` llevan `cb_bases`, `cb_infos`, `cb_widths`, `cb_heights`, `cb_target_mask`, `cb_shader_mask`, `db_htile_base` y `db_z_info` (`db_z_info()` en `pm4.rs` L2571). Se retiraron los campos muertos `cb_pitches`/`cb_slices`/`db_depth_size`/`db_depth_slice`.
- Dos tests nuevos en `pm4.rs`: `fase22_decodes_mrt_cb0_to_7_and_db_z_gfx103_and_oberon_fallback` (L5644) y `fase22_clear_state_keeps_context_regs_so_db_writes_need_z_info_format` (L5751).
- `cpp/main.cpp` copia ese estado MRT/DB al comando de draw en cada draw (ver matiz de coste en §8) y reporta `cap_drops=(disp=...,draw=...)` en el resumen `--boot-window`. `cpp/include/yotei_core.h` se regenera por cbindgen (no versionado).

### 3.3 Correcciones propias posteriores al dictamen y restauración documental

- **`BLK-067` (JSON inválido).** Todas las líneas `draw_meta` eran imposibles de parsear: cierre `"}}"` más una `}` añadida al envolver, y `db.info` en hex sin comillas. `ConvertFrom-Json` de PowerShell 5.1 solo informaba `Primitivo JSON no válido: .`, lo que llevó a atribuir el fallo al parser. Validador de referencia: `json.loads` estricto.
- **`BLK-068` (tabla incompleta).** La tabla registraba solo `CB_COLOR0..7` crudo (`dc.cb_bases`), pero la VA que el helper renderiza de verdad (`dc.cb0_addr`) llega por herencia del último `CB_COLOR0_BASE` no nulo. Con el estado crudo a cero, 14 de 336 draws (1 por frame, todos sobre `0x505cb30000`) escribían en una VA que la tabla no reflejaba. Ahora se registran como `CB0_INH` (L3381–3401). Se corrigió además la columna `prev_shader` del TSV, que salía en decimal con prefijo `0x`.
- **Restauración del informe de Fase 21.** El encabezado y las secciones 1 a 3.1 de `docs/phase21_cb0_zero_chain_and_pm4_telemetry_report.md` (truncado en `HEAD`/`923f897`) se reconstruyeron usando exclusivamente `Reporte fin de Fase.MD` (`pre-v0.22`), `git show 923f897` y `BLOQUEOS_SUPERADOS.md` (`BLK-063..BLK-065`), sin inventar ninguna métrica.

---

## 4. Resultado de la instrumentación

### 4.1 Método y validez de la captura

Comando sobre el binario Release final, con trazas dirigidas a un directorio temporal local fuera del árbol:

```
YOTEI_TRACE_FRAME=1  YOTEI_TRACE_DIR=<dir>  YOTEI_TRACE_AFTER=400  YOTEI_TRACE_FRAMES=14
YOTEI_TRACE_MAX_DRAWS=0  YOTEI_TRACE_MAX_DISPS=0   (modo meta-only)
build-release\yotei_vk.exe --boot-window --auto-close --timeout-ms=45000
```

- Captura `frame_trace_p22_b1_fix_meta4`: 1806 líneas JSON (`json_invalid=0`): 1470 `dispatch_meta` + 336 `draw_meta`; 14 frames (779..1171) con 105 dispatches y 24 draws por frame.
- Reproducido en tres capturas (`meta2`, `meta3`, `meta4`) con el mismo contenido por frame. La ventana se ancla por contador de draws (`YOTEI_TRACE_AFTER`), no por número de frame, por lo que cae en frames distintos según la velocidad de cada corrida (684.., 929.. y 779..).
- Corrida: `EXIT=0`, `BOOT WINDOW OK`, 4628 frames presentados, `undrained_drops=(0,0,0)`, `snap_miss=(0,0)`, `validation_msgs=0`, `WASAPI drops=0`.
- Tabla de productores: 113 VAs (cota 4096 sin alcanzar); 2030 eventos de productor en la ventana.

### 4.2 Los 19 slots `STALE_UNBOUND`

La lista de slots sale de la captura con lectores (`frame_trace_p22_b1_a400`); la tabla de productores, de la captura final (salvedad en §8).

**Sin productor en la tabla (8):** `0x5004850000`, `0x50091c0400`, `0x50091c0800`, `0x50091c0f00`, `0x5039a40000`, `0x50446c0000`, `0x5061360000`, `0x50633b0000`. Ausentes como `CB`/`MRT`/`DB`, como UAV y como `CB0` heredado.

De los 5 slots de `D#046` citados en Fase 20, cuatro están en esa lista. El quinto, `0x5062be0000`, sí tiene productor: la escribe `cs_8000403100` como `UAV2D` (30 escrituras, 256x128), y no figura entre las 19 VAs `STALE_UNBOUND` de la captura con lectores.

**En la tabla (11).** `flags` bit0 indica que al menos un evento tuvo pipeline válido; `aw=0` son eventos que nombran la VA sin formato o máscaras utilizables, o indirectos que no llegaron a despacharse (`IND_MISS`).

| VA | Primer evento | Último evento | `writes` | `flags` |
| --- | --- | --- | --- | --- |
| `0x5058b70000` | `UAV2D_IND_MISS`, `cs_80003b2200` | `MRT6`, `ps_8000417e00` | 150 | 8 |
| `0x5061bd0000` | `MRT1`, `ps_80003cb300` | `MRT1`, `ps_80003cb300` | 30 | 1 |
| `0x5061f10000` | `MRT3`, `ps_80003cb300` | `MRT3`, `ps_80003cb300` | 30 | 1 |
| `0x5062050000` | `MRT1`, `ps_80003e1d00` | `MRT1`, `ps_80003e1d00` | 30 | 1 |
| `0x5066bf0000` | `MRT1`, `ps_8000417e00` | `MRT1`, `ps_8000417e00` | 30 | 0 |
| `0x5067be0000` | `MRT2`, `ps_8000417e00` | `MRT2`, `ps_8000417e00` | 30 | 0 |
| `0x5069bc0000` | `MRT3`, `ps_8000417e00` | `MRT3`, `ps_8000417e00` | 30 | 0 |
| `0x506bba0000` | `MRT4`, `ps_8000417e00` | `MRT4`, `ps_8000417e00` | 30 | 0 |
| `0x506cb90000` | `MRT5`, `ps_8000417e00` | `MRT5`, `ps_8000417e00` | 30 | 0 |
| `0x506e8f0000` | `MRT1`, `ps_800037f400` | `MRT2`, `ps_80003cb300` | 60 | 1 |
| `0x5070120000` | `MRT1`, `ps_80003d6a00` | `MRT1`, `ps_80003d6a00` | 30 | 1 |

Lectura: solo 5 de las 11 tienen algún evento con pipeline válido. Las cinco MRT de `ps_8000417e00` y `0x5058b70000` solo tienen eventos `aw=0`, así que para ellas la tabla no acredita una escritura efectiva. Dos slots citados en `BLK-065` (`0x5052bd0000`, `0x5002870000`) no figuran entre las 19 VAs `STALE_UNBOUND` de la captura con lectores y no se han cruzado.

### 4.3 `DB_Z`, `CB0` heredado y despachos de la ventana

- **Depth:** en los 336 draws `DB_Z_INFO=0x0` y `zvalid=0`. En 210 no hay `zen` ni `zwr`; en 70 solo `zen=1`; en 56 `zen=1` y `zwr=1`. No hay depth válido en la ventana aunque 126 draws lo habilitan.
- **`CB0` heredado:** 14 draws (1 por frame) renderizan sobre `0x505cb30000` con `CB_TARGET_MASK=0x0`, `CB_SHADER_MASK=0x0` y `CB_COLOR0..7` a cero, a 1920x1080 con `ps_8000413e00`. El runtime escribe en una superficie que el juego no declara como target.
- **Despachos:** 1470 en la ventana: 1190 directos despachados, 224 indirectos despachados y 56 indirectos no despachados. `UAV2D_BLOCKED_CB0` es alcanzable (196 eventos; el diseño previo lo daba inalcanzable).
- **Formatos vistos:** `CB0` con `fmt` 1, 2, 3, 5, 6, 9, 10 y 12; `MRT1` con 1, 3, 4 y 6; `MRT2` con 3, 5, 6 y 10; `MRT3` con 3, 5 y 10; `MRT4..MRT6` con 3.

### 4.4 Brecha entre `DRAWS` y `pm4_draws_vk`

Draws decodificados que no llegan a emitirse: 150 de 3879 (3,87 %) en la corrida con traza y 176 de 4598 (3,83 %) en la sin traza. En dispatches la brecha es 0 en todas las corridas (`DISPATCHES` = ejecutados + `ind_miss`).

Atribución: el filtro de aliasing de resolución de Fase 19 (`vk_swapchain.cpp` L3478–3485), que descarta el draw cuando la superficie ya existe a mayor resolución. Prueba en la captura con lectores, frame 646: `seq 450` pide `0x505c8b0000` a 192x108 y no se ejecuta; `seq 453`, misma VA a 3840x2160, sí. Los otros dos retornos tempranos del helper (pipeline o `cb0` nulo, L3445–3448; superficie no creada, L3486–3489) no tienen casos en la ventana analizada, y ningún draw ejecutado carece de `draw_meta`. Es anterior al bloque y los draws descartados sí dejan `draw_meta`.

---

## 5. Verificación del checkpoint del Bloque 1 (2026-12-24)

Ejecuciones estrictamente secuenciales. Los binarios finales del checkpoint incluyen los contadores `cap_drops` (Debug `2026-12-24 05:13:25`, Release `2026-12-24 05:13:59`).

| Puerta | Resultado |
| --- | --- |
| `cargo test --workspace` | `102/102` (8+53+16+25), `0` warnings, `EXIT=0` |
| Debug `scripts\build.cmd --run` (`VK_LOADER_LAYERS_DISABLE=~implicit~`) | `Validation: ON (VK_LAYER_KHRONOS_validation)`, `SMOKE TEST OK`, `0` warnings, `0` mensajes de validación, `EXIT=0` |
| Build Release `scripts\build.cmd --release` | `EXIT=0`, `[build] OK (Release)`, `102/102`, `0` warnings |
| Release 45 s sin traza *(referencia previa a `cap_drops`, binario 23/12 16:24)* | `EXIT=0`, 4810 frames, `undrained_drops=(0,0,0)`, `snap_miss=(0,0)`, `WASAPI drops=0`, `validation_msgs=0`, `peak=0.533`, `abi=0x9bb5eb20980ef911`, sin archivos de traza |
| Release 45 s con traza `meta4` *(referencia previa a `cap_drops`, binario 23/12 16:24)* | `EXIT=0`, `json_invalid=0`, `undrained_drops=(0,0,0)`, `snap_miss=(0,0)`, `WASAPI drops=0`, `validation_msgs=0`, `CB0_INH` x14 |

Invariantes sin regresión: `LIFTER_ABI_VERSION=20` (`0x9bb5eb20980ef911`), 848 NIDs / 771 handlers, `WASAPI drops=0`, `peak=0.533`, `snap_miss=(0,0)`, `undrained_drops=(0,0,0)`. *(Los archivos rastreados totales tras añadir este informe y el commit local de checkpoint se reportan en `Reporte fin de Fase.MD`.)*

**No ejecutado en este checkpoint (queda para el cierre completo de Fase 22 tras el Bloque 2):** puertas 2 a 4 (`--boot-probe`, `--boot-probe --lle-libc --threads`, `--boot-window-smoke`), Release 120 s con `--lle-libc --threads --max-hle-calls 0 --target-flips 0`, y la actualización de `README.md`, `ESTADO_PROYECTO.md` y `CHANGELOG.md`.

Nota operativa: al redirigir la salida de `build.cmd` desde PowerShell 5.1 puede aparecer un `NativeCommandError` espurio por el `stderr` del proceso nativo; no indica fallo de compilación.

---

## 6. Qué se mantiene y qué no se tocó

- Se mantienen `BLK-063`, `BLK-064`, split-lock APR, GDS GPU-only, `LibAtrac9 h=2`, rutas 3D `b5/b6` y los shaders descartados (`ps_8000417b00`, `ps_80003f9b00`, `ps_80003b0a00`).
- `REG_CB_COLOR0_BASE_EXT` sigue en `0xA394`: las VAs decodificadas coinciden con Fase 21.
- `trace_producers.txt` se mantiene (solo activo con `YOTEI_TRACE_FRAME=1`).
- No se implementó la convivencia `CB0`↔UAV, el intercalado por `op_seq` ni la sonda temporal no-PM4 (Bloque 2).
- No se tocaron `AGENTS.md`, `README.md`, `ESTADO_PROYECTO.md` ni `CHANGELOG.md`.
- No hay sondas temporales en el árbol (ningún marcador `[SONDA` en fuentes). Commit local de checkpoint únicamente: **sin push ni tag**.

---

## 7. Alertas abiertas y frentes priorizados del Bloque 2

1. **Convivencia `CB0/MRT`↔UAV (§3.3 pendiente):** destrabar los `196` `UAV2D_BLOCKED_CB0` (~14/frame), materializar los 5 slots `MRT1..3` con `flags=1` (`0x5061bd0000`, `0x5061f10000`, `0x5062050000`, `0x506e8f0000`, `0x5070120000`) y resolver el draw `CB0_INH` (`0x505cb30000` con `CB_TARGET_MASK=0`) junto con el filtro de resolución (`vk_swapchain.cpp` L3478–3485).
2. **Profundidad y G-Buffer:** auditar por qué `DB_Z_INFO=0x0` (`zvalid=0`) con 126 draws `zen=1` (56 `zwr=1`) y por qué las 5 MRT de `ps_8000417e00` (`0x5066bf0000`, `0x5067be0000`, `0x5069bc0000`, `0x506bba0000`, `0x506cb90000`) y `0x5058b70000` solo acumulan `aw=0` / `flags` sin bit 0.
3. **Sonda acotada no-PM4 (diferida al inicio del Bloque 2, limpiar antes de cerrar fase):** registrar destinos de `DMA_DATA` (fill/copy), `WRITE_DATA`, subidas CPU de `T#` y despacho sin lote (`execute_pm4_compute`) para las 8 VAs sin productor draw/dispatch (incluido el bloque compacto `0x50091c0400/0800/0f00`).
4. **Recorte por tope por frame (contabilizado, pendiente de drenaje si dispara):** `cap_drops=(disp=...,draw=...)` ya mide los recortes sobre `kMaxRdna2SlotsPerFrame=256` / `128` dispatches (`vk_swapchain.cpp` L2260–2273). En la captura con lectores, más lenta, 13 de 14 frames llegaron al tope de 128 dispatches y 3 también al de 128 draws; en las capturas corregidas no ocurrió (105/24). Si dispara >0 en Debug/compilación fría, evaluar drenaje entre frames.
5. **Cierre de Fase 22 (tras Bloque 2):** puertas 2 a 4, Release 120 s, migración a `README.md`, `ESTADO_PROYECTO.md` y `CHANGELOG.md`, y ampliación de este informe.

---

## 8. Salvedades de validez

- **Alcance temporal del descarte.** La tabla se llena desde el frame 1 hasta el cierre de la ventana (frame 1171); los unos 3400 frames posteriores de la corrida no están cubiertos. Las líneas `*_meta` cubren solo los 14 frames de la ventana.
- **Alcance por ruta.** Solo cubre draws y dispatches del lote PM4. No cubre `DMA_DATA`, `WRITE_DATA`, subidas de `T#` ni la ruta de despacho sin lote.
- **Cruce entre corridas.** Los 19 slots `STALE_UNBOUND` provienen de la captura con lectores (binario anterior a las correcciones de este bloque, con recorte por tope activo); la tabla de productores, de la captura final. Se acepta el cruce porque el contenido por frame es idéntico en las tres capturas.
- **«Coste cero apagado» no es literal.** `pm4.rs` rellena el estado MRT/DB por draw decodificado (16 lecturas de contexto) y `main.cpp` copia unos 184 B por draw también sin traza. Con la traza apagada no hay E/S ni asignaciones; es despreciable a 24 draws por frame, pero existe.
- **El coste de la traza no está medido.** En 45 s presentó 4545 a 4811 frames con traza y 3656 a 4810 sin traza; la varianza entre corridas domina y no permite medir diferencias finas.
- **La atribución de la brecha de draws es por ventana**, no un conteo draw a draw de las corridas completas.
