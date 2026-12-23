# SESION_ACTUAL — Apertura Fase 22 (base `pre-v0.22`)

> Memoria viva acotada (**máx. 60 líneas**). `Compactaciones: 0/4 | Ciclo: 92`

## Punto de partida exacto

- Fase 21 cerrada localmente en `923f897`; release `pre-v0.22` preparado sobre `master`.
- `LIFTER_ABI_VERSION=20` (`abi=0x9bb5eb20980ef911`), `100/100` tests Rust, `848` NIDs / `771` handlers, `fallbacks=0`.
- `BLK-063`..`BLK-065` consolidados: LDS `DS_*2` + fix offset LDS single 16-bit, telemetría `undrained_drops`, y bloqueo documentado de `CB_COLOR0`.

## Invariantes verificados

- `undrained_drops=(draw=0,disp=0,gds=0)`, `snap_miss=(disp=0,draw=0)`, `guest_pipes=24/24+cs=95/95`.
- 4 puertas Debug secuenciales en exit `0`; Gate4 con `Validation: ON`, `validation_msgs=0`.
- Recheck Release 120 s: `WASAPI drops=0`, `peak=0.533`, `underruns=914`, `validation_msgs=0`, `writes_rejected=0`.
- `phase21_cb0_capture.png` permanece únicamente en la caché autorizada; no hay binarios/assets del juego rastreados.

## Objetivo de Fase 22 (rumbo a `v0.1`)

1. Instrumentar productores de `CB_COLOR1..7`/`DB_Z` y cerrar el origen de `0x5004850000` y slots hermanos.
2. Corregir gating de traza para capturar draw+dispatch del mismo frame tardío.
3. Resolver convivencia `CB0`↔UAV sin invalidar descriptores antes de evaluar intercalado por `op_seq`.

## Restricciones activas

- No tocar `ps_8000417b00`, `ps_80003f9b00`, `ps_80003b0a00` ni bindings 3D `b5/b6`.
- No forzar `grid`; no añadir CPU readback GDS; preservar split-lock APR y `LibAtrac9 h=2`.
- Mantener solo lectura estricta en `H:\PC Ports Rooms\PS5\Ghost of Yotei\Data\`, `SHA-256.txt` y `.pkg`.
- Builds/tests siempre secuenciales; nunca modificar ni stage `AGENTS.md`; sin push/tag salvo aprobación explícita.
