# SESION_ACTUAL — Cierre Fase 21 (diagnóstico consolidado, pendiente de commit)

> Memoria viva acotada (**máx. 60 líneas**). `Compactaciones: 0/4 | Ciclo: 92`

## Estado vigente

- **Base y alcance:** Fase 21 sobre `pre-v0.21` (`f937dee`) con cambios locales en `shader-lifter`/PM4/FFI/`vk_swapchain`/`main` + documentos de cierre.
- **Dictamen técnico consolidado:** `BLK-065` añadido. Se **descarta en esta fase** intercalar `draw/dispatch` por `op_seq`; primero hay que resolver convivencia estructural `CB0`↔UAV y productores faltantes (`0x5004850000` y familia).
- **Cadena visual actual:** `phase21_cb0_capture.png` sigue en `unique_rgb=3`, `dom_rgb=(1,1,1)`, `max_rgba=(2,2,2,255)`.

## Verificaciones ejecutadas

- `cargo test --workspace`: **100/100 OK**.
- **4 puertas Debug reales (secuenciales):** Gate1 `scripts\build.cmd --run`, Gate2 `--boot-probe`, Gate3 `--boot-probe ... --target-flips 30`, Gate4 `--boot-window-smoke ... --target-flips 20`; todas `EXIT=0` y Gate4 con `Validation: ON`, `validation_msgs=0`.
- **Release 120 s** (`--boot-window --auto-close --timeout-ms 120000`): `EXIT=0`, `validation_msgs=0`, `snap_miss=(disp=0,draw=0)`, `undrained_drops=(draw=0,disp=0,gds=0)`, `guest_pipes=24/24+cs=95/95`, `WASAPI drops=266752` (alerta abierta).
- **Advertencia operativa confirmada:** correr dos builds/tests en paralelo provoca colisión de `spirv-val` en `build_tmp` (fallos 101); mantener validación secuencial.

## Cambios documentales hechos en esta sesión

- `BLOQUEOS_SUPERADOS.md`: índice + entrada `BLK-065` (append-only).
- Nuevo reporte: `docs/phase21_cb0_zero_chain_and_pm4_telemetry_report.md`.
- `ESTADO_PROYECTO.md`: fila de Fase 21 añadida.
- `SIGUIENTE_PASO.md`: reenfocado a Fase 22 (productores reales + rediseño `CB0`↔UAV + trazas comparables).
- Corrección Fase 21.1: fix de truncamiento LDS single-offset (16 bits completos) + test `fase21_ds_single_offset_16bit_is_not_truncated`.

## Restricciones activas

- No tocar `ps_8000417b00`, `ps_80003f9b00`, `ps_80003b0a00`; no forzar `grid`; no readback CPU de GDS; no tocar `b5/b6` 3D, APR split-lock ni `LibAtrac9 h=2`.
- Solo lectura estricta en `H:\PC Ports Rooms\PS5\Ghost of Yotei\Data\` + `SHA-256.txt` + `.pkg`.
- Sin `git push`/tags.

## Pendiente inmediato

1. Revisar `git diff` final de docs/estado, ajustar `README.md`/`CHANGELOG.md` solo si se confirma corte de versión.
2. Preparar `Reporte fin de Fase.MD` y commit local de cierre (sin push/tag) cuando se autorice el mensaje final de commit.
