# SIGUIENTE_PASO — Fase 22: cerrar productores reales de `CB_COLOR0` y rediseñar convivencia `CB0`↔UAV

## Punto de partida exacto (cierre Fase 21)

- `BLK-063`/`BLK-064` aplicados y verificados (`LIFTER_ABI_VERSION=20`, `abi=0x9bb5eb20980ef911`, `undrained_*_dropped` separado de expulsiones históricas).
- `BLK-065` consolidado: `phase21_cb0_capture.png` sigue en `unique_rgb=3` por cadena aguas arriba en cero + `ind_miss` + slot sin productor (`0x5004850000`) + conflicto estructural `CB0`↔UAV.
- Validación de fase: `cargo test --workspace` `100/100`, 4 puertas Debug reales (Puertas 1..4) con `Validation: ON` donde aplica, y Release 120 s de recheck aislado (`validation_msgs=0`, `snap_miss=(0,0)`, bloqueo visual persiste, `WASAPI drops=0`).

## Plan concreto para Fase 22

1. **Instrumentar productores faltantes de superficies hermanas (`CB_COLOR1..7`/`DB_Z`):**
   - Extender trazado PM4 para registrar bases `CB_COLOR1..7` y `DB_Z` por draw.
   - Correlacionar específicamente `0x5004850000` (slot 4 de `cs_8000399500`) y los slots de `ps_80003b0a00` (`0x50091c0800`, `0x50633b0000`, `0x5062be0000`, `0x5039a40000`).
2. **Corregir comparabilidad de trazas draw+dispatch del mismo frame:**
   - Ajustar gating de `YOTEI_TRACE_AFTER` para no separar artificialmente frames de draw y dispatch.
   - Repetir captura única post-splash (mismo rango de frames para ambas clases de eventos).
3. **Diseñar convivencia segura `CB0`↔UAV antes de cualquier reordenamiento temporal:**
   - Resolver asimetría `ensure_cb0_surface` / `ensure_uav_surface` sin invalidar descriptores ya enlazados.
   - Validar barreras/layouts (`COLOR_ATTACHMENT_OPTIMAL` ↔ `GENERAL`) y luego recién evaluar intercalado por `op_seq`.
4. **Revisar `ind_miss` aguas arriba con evidencia nueva:**
   - Ubicar escritor de `groups_x > 0` en `0x20028ac6*`, `0x200292af*`, `0x200962af*` sin forzar `grid` ni CPU readback GDS.


## No tocar sin evidencia nueva

- `ps_8000417b00`, `ps_80003f9b00`, `ps_80003b0a00`.
- Split-lock APR, decisión `LibAtrac9 h=2`, rutas 3D `b5/b6`.
- Cadena GDS GPU-only (sin readback CPU ni `grid` forzado).

## Criterios de salida

- Identificación explícita del productor real de `0x5004850000` (o descarte formal con instrumentación suficiente).
- Propuesta de cambio mínimo en `CB0`↔UAV validada sin warnings de `VK_LAYER_KHRONOS_validation`.
- `cargo test --workspace` en verde + 4 puertas Debug + Release 120 s (`EXIT=0`, `validation_msgs=0`, `snap_miss=(0,0)`, `fallbacks=0`, `writes_rejected=0`, `WASAPI drops=0`).
