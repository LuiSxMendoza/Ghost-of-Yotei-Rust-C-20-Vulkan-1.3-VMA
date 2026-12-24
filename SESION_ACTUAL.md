Compactaciones: 2/4 | Ciclo: 99 | Actualizado: 2026-12-24 16:58

# SESION_ACTUAL — Fase 24 Bloque 1 cerrado (listo para Bloque 2)

## 1. Proceso activo

- Fase 24 Bloque 1 completado y validado localmente sobre `pre-v0.24` (`29d1f2a`); sin push ni tag.
- Siguiente paso: Fase 24 Bloque 2 segun `SIGUIENTE_PASO.md` (fix crop/clear `~0.998` en `vk_swapchain.cpp` + `LIFTER_ABI_VERSION=23` en `rust/shader-lifter/`).

## 2. Pendientes

- Fix de aliasing `active_w/h` / `T# 960x540` (clamp `3840x2160 -> 1920x1080` y llave `(src_w, src_h)`) y `LOAD_OP_CLEAR` parcial en `cpp/gpu-vk/vk_swapchain.cpp`.
- Opcodes en `rust/shader-lifter/` (`MIMG 0x37/0x4f/0x24/0x1f`, `DS 0xdf`) subiendo `LIFTER_ABI_VERSION=23` + `spirv-val.exe --target-env vulkan1.3`.
- Resolver `UAV2D_IND_MISS` (`ind_miss=732` en 45 s), materializar depth/stencil Vulkan cuando `zvalid=1` y eviccion LRU en `cb0_surface_cache_`.
- Verificar `WASAPI drops=13152` (45 s) en Release 120 s al cerrar Fase 24 (frente a `drops=0` en `pre-v0.24`).

## 3. Informacion recabada

- ABI vigente: `LIFTER_ABI_VERSION=22` (`abi=0x7881d0e6f7692661`, sin cambios en `rust/shader-lifter/`).
- Validacion B1: `cargo test --workspace` `112/112` (`9+60+16+27`, `0` warnings); Debug `--run` (`Validation: ON`, `SMOKE TEST OK`); Debug Gate 4 (`frames=703`, `undrained_drops=(0,0,0)`, `snap_miss=(0,0)`, `cap_drops=(0,0)`, `at9_sf_ok=126`, `validation_msgs=0`); Release build (`0` warnings, `yotei_vk.exe` `3604992 B`).
- Release 45 s sin traza (`p24_b1_rel_notrace_45.log`): `frames=4750`, `cb0_blits=2473`, `cb0_surfaces=117`, `guest_pipes=24/24+cs=95/95 hits=30148`, `undrained_drops=(0,0,0)`, `snap_miss=(0,0)`, `cap_drops=(0,0)`, `fallbacks=0`, `writes_rejected=0`, `validation_msgs=0`, `WASAPI drops=13152`, `CB0 unique_rgb=1` (`[0.997559..0.999023]`).
- Traza `p24_b1_dbverify\trace.jsonl`: `ZVALID_DIMS={(3840, 2160): 1}`, `ZOFF_DIMS={(0, 0): 1}` (`zr=zw=0x5002870000`, `info=0xa0000183`).
- Causa raiz `~0.998` (`p24_b1_trace\trace.jsonl`, frame `3216`): `CS=0x80003ed700` llena `0x5062b40000` (`1920x1080`) con `G=65024`; `CS=0x80003d0000` limpia solo `960x540`; `vk_swapchain.cpp:3204-3209,2171-2177` ignora `T# 960x540` en `DRAW#19` (`PS=0x8000415e00`) y filtra `65024` al bloom (`t2=0x508df50000` -> `DRAW#20` -> `DRAW#09` con `AO=1.0` -> `DRAW#21`).

## 4. Descartado

- `PS=0x80003f9b00` (`DRAW#21`) como bug de tonemap: emite `[0.997559..0.999023]` fielmente desde `1.0`.
- `REG_DB_DEPTH_SIZE_XY = 0xA00F` como registro primario de depth en PS5 Oberon (ausente en `AGC_V11_BANK0_REGS`).
- `undrained_drops=448` y `WASAPI drops=208224` de `p24_b1_trace2.log` como fallos normales (son artefactos del readback sincrono de traza).

## 5. Confirmado

- `BLK-074` (`0xA007` + guarda `zvalid`) y `BLK-075` (`yotei_runtime_pm4_drain_batch` + `checked_mul` + tests SH) registrados en `BLOQUEOS_SUPERADOS.md`.
- Contra-auditoria `@arquitecto` (`ses_d55c54fc5ffexrBDb6XwKXRzeN`) aplicada integra antes de validar; `cpp/main.cpp` aprobado sin cambios adicionales.
- `RESIDUAL_HITS=0` (`cpp=0`, `rust=0`) para `[SONDA`; `cpp/include/yotei_core.h` y `Reporte fin de Fase.MD` fuera de git.

## 6. Cambios aplicados

- Codigo B1: `rust/hle/src/pm4.rs`, `rust/ffi/src/lib.rs`, `cpp/main.cpp`.
- Docs B1: `docs/phase24_opseq_readback_depth_and_atomic_pm4_report.md`, `BLOQUEOS_SUPERADOS.md`, `SIGUIENTE_PASO.md`, `SESION_ACTUAL.md`, `Reporte fin de Fase.MD` (ignorado).
- Sin tocar `README.md`, `ESTADO_PROYECTO.md`, `CHANGELOG.md`, `rust/shader-lifter/` ni `vk_swapchain.cpp`.