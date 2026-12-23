|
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

