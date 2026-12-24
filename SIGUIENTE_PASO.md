# SIGUIENTE_PASO — Fase 24 Bloque 2

## Punto de partida exacto

- Ultima version cortada: `pre-v0.24` (`29d1f2a`); encima queda el checkpoint local de Fase 24 Bloque 1 (sin push ni tag).
- Informe de fase vigente: `docs/phase24_opseq_readback_depth_and_atomic_pm4_report.md`.
- ABI vigente: `LIFTER_ABI_VERSION=22` (`abi=0x7881d0e6f7692661`, sin cambios en `rust/shader-lifter/` en Bloque 1).
- Bloqueos cerrados en Fase 24 Bloque 1: `BLK-074` (`REG_DB_DEPTH_SIZE_XY_OBERON = 0xA007` + guarda `zvalid`) y `BLK-075` (drenado atomico `yotei_runtime_pm4_drain_batch` + guarda `isize::MAX` + tests SH).
- Baseline validado tras Bloque 1:
  - `cargo test --workspace`: `112/112` (`9+60+16+27`), `0` warnings.
  - Debug `--run` (`VK_LOADER_LAYERS_DISABLE=~implicit~`): `EXIT=0`, `Validation: ON`, `[SelfCheck] cb_format=OK`, `SMOKE TEST OK`.
  - Debug Gate 4 (`--boot-window-smoke --auto-close --timeout-ms=45000 --target-flips 20`): `EXIT=0`, `frames=703`, `guest_pipes=24/24+cs=87/87`, `undrained_drops=(0,0,0)`, `snap_miss=(0,0)`, `cap_drops=(0,0)`, `at9_sf_ok=126`, `at9_sf_fail=0`, `validation_msgs=0`.
  - Release build: `EXIT=0`, `0` warnings.
  - Release 45 s sin traza (`p24_b1_rel_notrace_45.log`): `EXIT=0`, `frames=4750`, `cb0_blits=2473`, `cb0_surfaces=117`, `guest_pipes=24/24+cs=95/95 hits=30148`, `undrained_drops=(0,0,0)`, `snap_miss=(0,0)`, `cap_drops=(0,0)`, `fallbacks=0`, `writes_rejected=0`, `validation_msgs=0`, `WASAPI drops=13152` (alerta abierta frente a `drops=0` en `pre-v0.24` 120 s).
  - Traza acotada `p24_b1_dbverify\trace.jsonl`: `ZVALID_DIMS={(3840, 2160): 1}`, `ZOFF_DIMS={(0, 0): 1}`.
  - Higiene: `RESIDUAL_HITS=0` (`cpp=0`, `rust=0`) para `[SONDA`.

## Plan de Fase 24 Bloque 2 (en orden de prioridad)

1. Corregir el aliasing de crop/clear que satura `CB0` a `~0.998` en `cpp/gpu-vk/vk_swapchain.cpp`:
   - Lineas `3204-3209` y `2171-2177`: respetar `req_w`/`req_h` del descriptor `T#` (ej. `960x540` en `DRAW#19`, `PS=0x8000415e00`) en lugar de leer el `active_w/h=1920x1080` con `G=65024` residual.
   - Clamping obligatorio: acotar `T# 3840x2160` a `1920x1080` para coincidir con `att_req_w` (linea `3497`).
   - Lineas `2117-2120`: incluir `(src_w, src_h)` en la llave de cache `rdna2_tex_cached_*`.
   - Lineas `3579-3648`: corregir `LOAD_OP_CLEAR` cuando `renderArea=960x540` solo limpia el 25% de superficies `1920x1080` en `DRAW#10`/`#11`.
2. Corregir opcodes faltantes en `rust/shader-lifter/` (subir `LIFTER_ABI_VERSION` de `22` a `23` y validar con `spirv-val.exe --target-env vulkan1.3`):
   - `MIMG op=0x37` (`PS=0x80003ea900`/`0x80003df400`).
   - `MIMG op=0x4f` (`CS=0x80003d0000`).
   - `MIMG op=0x24` (`CS=0x80003f5300`).
   - `MIMG op=0x1f` ignorado (`CS=0x80003ed300`).
   - `DS op=0xdf` ignorado (`CS=0x80003edb00`).
3. Investigar y resolver `ind_miss` (`op=19016..19018` `UAV2D_IND_MISS` en `AO`; `732` en 45 s) y disenar/materializar depth/stencil Vulkan real cuando `zvalid=1` (`3840x2160`).
4. Higiene y verificacion de cierre de Fase 24:
   - Revisar `WASAPI drops=13152` (45 s) y `3424` (`dbverify`) contra una corrida Release 120 s sin traza.
   - Eviccion LRU en `cb0_surface_cache_` (`256u`).

## Criterios de salida de Fase 24

- `CB0` deja de saturar a blanco uniforme `[0.997559..0.999023]` y los pases `bloom`/`AO`/`tonemap` muestran senal real tras los logos.
- `LIFTER_ABI_VERSION=23` con `spirv-val.exe --target-env vulkan1.3` en verde (si se toca `rust/shader-lifter/`).
- `cargo test --workspace` (`>=112`, `0` warnings), 4 puertas Debug secuenciales (`VK_LOADER_LAYERS_DISABLE=~implicit~`, `Validation: ON`, `validation_msgs=0`), Release build (`0` warnings), Release 120 s sin traza (`WASAPI drops=0`, `snap_miss=(0,0)`, `undrained_drops=(0,0,0)`, `cap_drops=(0,0)`), `RESIDUAL_HITS=0` y `git ls-files` limpio.
- Documentacion de cierre completa (`ESTADO_PROYECTO.md`, `CHANGELOG.md`, `README.md`, `docs/phase24_opseq_readback_depth_and_atomic_pm4_report.md`, `BLOQUEOS_SUPERADOS.md`, `SIGUIENTE_PASO.md`, `SESION_ACTUAL.md`, `Reporte fin de Fase.MD`).
