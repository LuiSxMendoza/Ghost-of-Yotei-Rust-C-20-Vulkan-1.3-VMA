Compactaciones: 0/4 | Ciclo: 148 | Actualizado: 2027-01-01 13:30

# SESION_ACTUAL: Inicio limpio de Fase 34 (base `pre-v0.34`)

## 1. Proceso activo

- Corte `pre-v0.34` (cierre completo de Fase 33 bajo `LIFTER_ABI_VERSION=35`, `abi=0x3144fb9f19a269b5`) listo para publicacion y relevo limpio a Fase 34.

## 2. Pendientes

- Auditar y bajar reducciones wavefront Compute DPP (`273..280`/`228`), `Permlanex16B32`, `ReadlaneB32` y eleccion de lane en `0x80003fec00`/`0x8000400700` para poblar los `ind16` en cero.
- Diagnosticar el clear de profundidad en `f=10131 dm=1` (`0x5002870000`) y trazar la cadena de iluminacion diferida `0x504ec10000 -> 0x5063c20000 -> 0x5000860000 -> 0x5007190000`.
- Bajar `WASAPI underruns` (`12 -> <10`) y eliminar los `4` `draw ind_miss buf` residuales en `--auto-wizard` 280 s (`701+400` pipelines).

## 3. Informacion recabada

- `DepthSurface 0x5002870000` poblada (`z=[0.005612, 1.0]`, `mean=0.43433..0.61515`, `nan_inf=0`) y G-Buffer `0x5052bd0000` con geometria 3D (`ps=0x8030cc3200`, `nz=5447/518400`, `max=253`).
- `IND16` activos sobre `0x504ec10000`: `0x8000414800` (`[65535,1,1]`) y `0x80003a2e00` (`[22959,1,1]`); `uav_alias_clear` activo sobre `0x5063c20000` (`uav_alias=190..655`).
- `G:\Ghost of Yotei\pipelines.vkcache` bit-determinista en `71001326 B` (`sha256=593b781c325973e8f6a444a0288d7448bdb540441e31e214a05c7a20d98600ec`).

## 4. Descartado

- Retocar `REG_DB_DEPTH_CLEAR` (`0.0f`), `decode_pm4_compare_op`, `depth_att_info.loadOp=LOAD`, `kDepthToRgba16fSpv` o `SMEM_SSBO_MAX_DWORDS=2048`.
- Asumir que `0x80003b0a00` fallaba por `IrExport.components=[None; 4]` (usa `StoreOutput` en `cfg_mode` y slot FS 20).

## 5. Confirmado

- Fase 33 consolidada (`BLK-110`..`BLK-112`, 4 auditorias `@arquitecto`: `ses_d31b8420effeAL4nuDDG9X3Rc9`, `ses_d30c5bb25ffe55RLww7A4bMB6N`, `ses_d30799f64ffeyn8ErQWglIQJOc`, `ses_d303be4b8ffeZXAVnnYso1jEJt`).
- Puertas en verde: `RESIDUAL_HITS=0`, `155/155` tests Rust (0 warnings), Debug Gates 1..4 `EXIT=0` (`Validation: ON`, `validation_msgs=0`, `undrained_drops=(0,0,0)`), Release build 0 warnings, Release 160 s (`WASAPI drops=0`, `underruns=2`, `disp ind_miss` -46.7%, `ind_miss buf=0`, UI 4K intacta) y `--auto-wizard` 240/280 s (`EXIT=0`, `0` timeouts, `701+400` pipelines, `validation_msgs=0`).

## 6. Cambios aplicados

- Migracion documental de release `pre-v0.34` completa (`CHANGELOG.md`, `ESTADO_PROYECTO.md`, `README.md`, `BLOQUEOS_SUPERADOS.md`, `SIGUIENTE_PASO.md`, `SESION_ACTUAL.md`, `docs/phase33_vs_probe_depth_aliasing_3d_report.md`).
- Base de trabajo siguiente: tag `pre-v0.34` en rama `master`.
