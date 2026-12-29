Compactaciones: 0/4 | Ciclo: 132 | Actualizado: 2026-12-28 21:51

# SESION_ACTUAL: Fase 29 lista sobre `pre-v0.29`

## 1. Proceso activo

- Corte `pre-v0.29` (Fase 28, `BLK-096`) en publicacion gobernada; punto de partida limpio para iniciar Fase 29.
- Proxima tarea: auditar shaders 3D/postproceso en `rust/shader-lifter/` (`LIFTER_ABI_VERSION=32` + `spirv-val.exe --target-env vulkan1.3`), optimizar coste `mem_ops`/draws 3D para `WASAPI underruns < 15` y registrar stub de `libSceNpUniversalDataSystem::YE4dbtbz6OE`.

## 2. Pendientes

- Investigar y corregir `cs=0x800036ed00` (`480x270x1`, `uav2=0x5000860000`, mosaico en `(0,0)`).
- Investigar y corregir los 4 pares G-Buffer sobre `cb0_va=0x5052bd0000`/`MRT3=0x5000860000` (`vs=0x803fa57100`/`0x803f5a2500`/`0x803fad8400`/`0x803fae4800`, triangulos 3D azul-magenta-rojo).
- Investigar `ps=0x80003b0a00` sobre `0x5000860000` (no-sobreescritura parcial) y reducir `ssbo_cache mem_ops=62543` / `undrained_drops.draw` para devolver `WASAPI underruns < 15` en 3D pesado.
- Anadir handler limpio para `libSceNpUniversalDataSystem::YE4dbtbz6OE` (`fallbacks=0`).

## 3. Informacion recabada

- Base verificada `pre-v0.29`: `LIFTER_ABI_VERSION=31` (`abi=0xd6a05775919bd395`), `cargo test` `141/141` (`0` warnings), Debug Gates 1..4 `EXIT=0` (`Validation: ON`, `validation_msgs=0`), Release build `0` warnings.
- Release 160 s Pass 1 (`p28_close_rel_160s_pass1.log`): `EXIT=0`, `flips=6043`, `frames=7458`, `bcn_native=429`, `WASAPI drops=0`, `underruns=1`, `validation_msgs=0`.
- Release 160 s Pass 2 caliente (`p28_close_rel_160s_pass2.log`): `EXIT=0`, `flips=8029`, `frames=7430`, `pm4_draws_vk=243130` (`z_only=105580`, `ind_vk=13170`, `ind_ssbo=11256`), `pm4_dispatches_vk=562103`, `undrained_drops.disp=668201` (-59.2%), `bcn_native=145`, `WASAPI drops=0`, `underruns=36`, `snap_miss=(0,0)`, `cap_drops=(0,0)`, `validation_msgs=0`.
- Sonda `p28_vport_menu` confirmo `VideoOut` 4K (`0x5005160000`/`0x5007190000`, `ps=0x80003f9b00`) y `0x5000860000` con `pa_vport0=(1920,1920,-1080,1080)` e `ind=0` sanos.

## 4. Descartado

- Fallo de escalado `PA_CL_VPORT`/4K en `VideoOut` y los 5 caminos `NO_SSBO_*`/`NO_MEM_COPY`/`NO_IND_DRAW`/`NO_CS_SSBO24` como causa de artefactos.

## 5. Confirmado

- Informe completo de Fase 28 en `docs/phase28_3d_indirect_zonly_gbuffer_bc6h_report.md` y bloqueo consolidado `BLK-096` en `BLOQUEOS_SUPERADOS.md`.
- Auditorias `@arquitecto` de Fase 28: `ses_d42015befffeTLifjfkQtHGU1n` y `ses_d4131cf39ffe4N5JT017YzMalh`.

## 6. Cambios aplicados

- Documentacion sincronizada para el corte `pre-v0.29` (`CHANGELOG.md`, `ESTADO_PROYECTO.md`, `README.md`, `BLOQUEOS_SUPERADOS.md`, `SIGUIENTE_PASO.md`, `SESION_ACTUAL.md`, `docs/phase28_3d_indirect_zonly_gbuffer_bc6h_report.md`).
