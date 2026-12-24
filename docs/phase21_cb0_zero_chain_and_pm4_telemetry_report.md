# Fase 21 — Emulación LDS `DS_WRITE2`/`DS_READ2` (`ABI v20`), telemetría `undrained_*_dropped` y diagnóstico de la cadena cero en `CB_COLOR0`

> - **Reconstrucción documental:** encabezado y secciones 1 a 3.1 restaurados el 2026-12-24 (el archivo llegó truncado al inicio en `HEAD`/`923f897`) usando exclusivamente `Reporte fin de Fase.MD` (`pre-v0.22`), `git show 923f897` y `BLOQUEOS_SUPERADOS.md` (`BLK-063..BLK-065`).
> - **Commits y tag:** Fase 21 `923f89733f7d0e5e1a76bda0e84928ace9c2a30e`; corte release `940f5e5117b0ab35fbae77a312576ce14a490b37` (`pre-v0.22`, base `f937dee` / `pre-v0.21`).
> - **ABI del lifter:** `LIFTER_ABI_VERSION=20`, `LIFTER_ABI_HASH=0x9bb5eb20980ef911` (`ds-read2-lds`).
> - **Cobertura HLE:** 848 NIDs / 771 handlers · **Rastreo git:** 110 archivos (`git ls-files`).

---

## 1. Resumen ejecutivo

1. **`BLK-063` — Emulación LDS `DS_WRITE2`/`DS_READ2` y fix single-offset de 16 bits.** Implementada emulación LDS para `DS_WRITE2_B32` (`0x0e`), `DS_WRITE2ST64_B32` (`0x0f`), `DS_READ2_B32` (`0x37`) y `DS_READ2ST64_B32` (`0x38`), y corregido el truncamiento de offsets single-offset DS de 16 bits (`LIFTER_ABI_VERSION=20`, `abi=0x9bb5eb20980ef911`).
2. **`BLK-064` — Telemetría honesta de drops PM4.** Separados los contadores `undrained_*_dropped` (eventos perdidos sin drenar) de las expulsiones históricas del ring buffer (`pm4_drops`), además de añadir estado de blending (`REG_CB_BLEND_RED..ALPHA` / `vkCmdSetBlendConstants`) y filtro SRT-vs-`V#`.
3. **`BLK-065` — Diagnóstico consolidado de `CB_COLOR0` en `unique_rgb=3`.** `phase21_cb0_capture.png` permanece en `unique_rgb=3`, `dom_rgb=(1,1,1)`, `max_rgba=(2,2,2,255)`. Se descarta en Fase 21 intercalar `draw/dispatch` por `op_seq` hasta instrumentar productores de `CB_COLOR1..7`/`DB_Z`, corregir el gating de traza y resolver el conflicto estructural `CB0`↔UAV.

---

## 2. Hallazgos y bloqueos consolidados (`BLK-063`..`BLK-065`)

### 2.1 `BLK-063` — LDS `DS_WRITE2`/`DS_READ2` (`0x0e`/`0x0f`/`0x37`/`0x38`) y `ABI v20`

- **Problema:** los compute shaders reales con operaciones LDS de escritura/lectura doble (`cs_8000399500`, `cs_8000403100` y otros) no tenían emulación LDS (`DecodedKind::Ds` no transportaba `data1`), y persistía truncamiento de offsets single-offset DS de 16 bits.
- **Cambio:** añadido `data1: Vgpr` en `rust/shader-lifter/src/rdna2_decode.rs`, emulación LDS de `0x0E`/`0x0F`/`0x37`/`0x38` (offsets `offset0`/`offset1` en dwords ×4 B, stride `st64` = 64 dwords / 256 B) en `rust/shader-lifter/src/ir.rs`, bump `LIFTER_ABI_VERSION=20` (`ds-read2-lds`) en `cache_key.rs` y tests `fase21_ds_write2_read2_b32_and_st64_lift_to_valid_spirv` y `fase21_ds_single_offset_16bit_is_not_truncated` en `lib.rs` (Fase 21.1).

### 2.2 `BLK-064` — `undrained_*_dropped`, blend constants y filtro SRT-vs-`V#`

- **Problema:** `pm4_drops` mezclaba expulsiones históricas (`total - 1024`) con pérdidas reales sin drenar; faltaba `REG_CB_BLEND_RED..ALPHA` y el escaneo inline de `USER_DATA_*` podía interpretar falsos `V#` al mezclar punteros SRT con palabras contiguas.
- **Cambio:** contadores `undrained_*_dropped` y `last_drained_*_seq` en `rust/hle/src/pm4.rs`, API `yotei_runtime_pm4_undrained_drop_counts` en `rust/ffi/src/lib.rs`, `VK_DYNAMIC_STATE_BLEND_CONSTANTS` / `vkCmdSetBlendConstants` en `cpp/gpu-vk/{vk_lifted_pipeline.cpp,vk_swapchain.{hpp,cpp}}`, log `undrained_drops` en `cpp/main.cpp`, `scan_descriptor_words_filtered` y gating `write_gen`/`uav3d`/`cs_to_cs` por `dispatched_any`.
- **Evidencia previa de referencia (`BLK-064`):** Release 25 s sin traza con caché fría (`p21_notrace3_25s.log`): `undrained_drops=(draw=0,disp=56,gds=0)` frente a `pm4_drops=(draw=1233,disp=9830,gds=0)`; Release 120 s con caché caliente (`p21_fix_release120.log`): `undrained_drops=(draw=0,disp=0,gds=0)` y `snap_miss=(disp=0,draw=0)`.

### 2.3 `BLK-065` — Causas del bloqueo `unique_rgb=3` y descarte del intercalado temprano

- `cs_8000399500` (`seq=23/24`, `uav=0x5062b40000`) sigue leyendo 5 slots `STALE_UNBOUND` (`0x5052bd0000`, `0x5054bb0000`, `0x5056b90000`, `0x5002870000`, `0x5004850000`).
- Productores tempranos existentes continúan en cero (`0x5052bd0000` por `ps_8000417e00`).
- Rutas compute críticas llegan por `ind_miss` (`groups_x=0`) en `0x20028ac6*`, `0x200292af*`, `0x200962af*`.
- `0x5004850000` no presenta productor PM4 en las trazas de Fase 21.
- Incompatibilidad estructural entre `ensure_cb0_surface` (retira superficies UAV al promover a RT) y `ensure_uav_surface` (devuelve `nullptr` si esa VA ya es CB0).

---

## 3. Verificación completa

### 3.1 Pruebas Rust (`cargo test --workspace`)

- **`100/100` OK** (incluye `fase21_ds_write2_read2_b32_and_st64_lift_to_valid_spirv` y `fase21_ds_single_offset_16bit_is_not_truncated`, validados con `spirv-val.exe --target-env vulkan1.3`).
- *(Nota histórica: la fila de Fase 21 en `ESTADO_PROYECTO.md` dentro de `923f897` citaba `99/99`, previo al test de Fase 21.1 reflejado en `BLK-063`, `SESION_ACTUAL.md` y `Reporte fin de Fase.MD`.)*

### 3.2 Cuatro puertas Debug (reales, secuenciales)

- **Puerta 1:** `scripts\build.cmd --run` con `VK_LOADER_LAYERS_DISABLE=~implicit~` -> `Validation: ON`, `SMOKE TEST OK`, exit `0`.
- **Puerta 2:** `build\yotei_vk.exe --boot-probe` -> `BOOT PROBE OK`, `fallbacks=0`, `writes_rejected=0`, exit `0`.
- **Puerta 3:** `build\yotei_vk.exe --boot-probe --lle-libc --threads --max-hle-calls 0 --timeout-ms 15000 --target-flips 30` -> `BOOT PROBE OK`, `flips=30`, `at9_sf_ok=574`, `at9_sf_fail=0`, exit `0`.
- **Puerta 4:** `build\yotei_vk.exe --boot-window-smoke --lle-libc --threads --max-hle-calls 0 --timeout-ms 15000 --target-flips 20` con `VK_LOADER_LAYERS_DISABLE=~implicit~` -> `Validation: ON`, `BOOT WINDOW OK`, `validation_msgs=0`, `snap_miss=(disp=0,draw=0)`, `guest_pipes=24/24+cs=87/87`, exit `0`.

### 3.3 Release 120 s sin sondas

Comando: `build-release\yotei_vk.exe --boot-window --auto-close --lle-libc --threads --max-hle-calls 0 --timeout-ms 120000 --target-flips 0`

- `EXIT=0`, `BOOT WINDOW OK`, `validation_msgs=0` *(Release corre con `Validation: OFF`; la validación Vulkan activa queda cubierta por Puerta 4)*.
- `snap_miss=(disp=0,draw=0)`
- `undrained_drops=(draw=0,disp=0,gds=0)`
- `guest_pipes=24/24+cs=95/95`
- `WASAPI drops=0` (`underruns=914`) con `peak=0.533` en recheck aislado de 120 s (`p21_wasapi_recheck.log`).
- Captura final: `phase21_cb0_capture.png` con `unique_rgb=3` (bloqueo persiste).

> Nota operativa: cuando se lanzaron builds/tests en paralelo se reprodujo colisión de archivos temporales de `spirv-val` en `build_tmp` (fallos 101). La evidencia válida de puertas usa corridas secuenciales.

---

## 4) Qué se mantiene y qué no se tocó

- Se mantienen: `BLK-063`, `BLK-064`, split-lock APR, GDS GPU-only, `LibAtrac9 h=2`, rutas 3D `b5/b6`, y shaders descartados (`ps_8000417b00`, `ps_80003f9b00`, `ps_80003b0a00`).
- No se forzó `grid`, no se añadió readback CPU de GDS, no se hizo `push`/tag.

---

## 5) Frontera para la siguiente fase

1. Instrumentar productores de `CB_COLOR1..7`/`DB_Z` para cerrar el origen de `0x5004850000` y slots hermanos.
2. Corregir el gating de traza para correlacionar draw+dispatch del mismo frame tardío.
3. Rediseñar convivencia `CB0`↔UAV antes de intentar intercalado temporal por `op_seq`.

