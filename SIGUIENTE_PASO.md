# SIGUIENTE_PASO: Fase 34 (reducciones wavefront Compute `ind16`, deferred lighting `0x504ec10000 -> 0x5063c20000`, clear de depth `f=10131` y pulido WASAPI)

## Base publicada (`pre-v0.34`, cierre completo de Fase 33)

- Consolidados `BLK-110`..`BLK-112` sobre `pre-v0.33` (`69defdd`, rama `master`), elevando el shader lifter a `LIFTER_ABI_VERSION=35` (`abi=0x3144fb9f19a269b5`, `G:\Ghost of Yotei\pipelines.vkcache` bit-estable en `71001326 B` con `0 B` de deriva en 2 pasadas).
- Logros validados en Fase 33:
  - `DepthSurface 0x5002870000` ya contiene profundidad 3D real no constante (`z_mean=0.43433..0.61515`, `nan_inf=0`) y el G-Buffer 3D `0x5052bd0000` rasteriza geometria real (`nz=5447/518400`, `max=253`).
  - `MAX_SSBO_SLOTS = 32` (`VS 0..19` / `FS 20..31`), `SgprOriginState` por bloque CFG, `is_vgpr_unwritten`, modificadores F32, opcodes NGG/VS, snapshots submit-time `kind:3`/`kind:4`, `deferred_drain_db_clears` + `pending_vk_db_clear_`, `USER_SGPR` + `V#` inline en `DBCLR_CS`, `uav_alias_clear` sobre `0x5063c20000` (`uav_alias=190..952`) y `pick_indirect_anchor` (`draw/disp ind_miss buf=0` en 160 s y `--auto-wizard` 240 s).
  - Puertas en verde: `RESIDUAL_HITS=0`, `LEAKED_FILES=0`, `cargo test --workspace` 155/155 (`11+87+16+41`, 0 warnings), Debug Gates 1..4 `EXIT=0` (`Validation: ON`, `validation_msgs=0`, `undrained_drops=(0,0,0)`), Release build 0 warnings, Release 160 s (`WASAPI drops=0`, `underruns=1..2`, UI 4K `unique_rgb=5622..7579`) y Release `--auto-wizard` 240/280 s (`EXIT=0`, `0` timeouts, `701+400` pipelines, `validation_msgs=0`).

## Frentes prioritarios de Fase 34

1. Reducciones Compute wavefront y productores de `ind16` en cero:
   - Auditar via `@arquitecto` el lowering de reducciones DPP (`273..280`, `228`), `Permlanex16B32`, `ReadlaneB32` y eleccion de lane (`s_sub_u32 0, vcc` + `s_and_b64 exec, vcc, exec`) en `rust/shader-lifter/src/ir.rs` sobre los productores `0x80003fec00` (`grid=[480,270,1]`), `0x8000400700` (`grid=[3,1,1]`), `0x80003f7b00` y `0x8000404c00`.
   - Verificar por que `ind16 #0..#16` y `#19..#30` (`0x5052bd0000`, `0x505cb30000`, `0x504ec10000`) mantienen `gpu=[0,0,0]` mientras `0x8000414800` (`[65535,1,1]`) y `0x80003a2e00` (`[22959,1,1]`) ejecutan.

2. Cadena de iluminacion diferida y composicion 3D final (`0x504ec10000 -> 0x5063c20000 -> 0x5000860000 -> 0x5007190000`):
   - Investigar por que `f=10131` ejecuta un clear `ds_clr=1` sobre `0x5002870000` en `dm=1` (`db_dc=0x767`, `vs=0x802120c300`) que deja `z_mean=0.0` al cierre de ese sub-lote, afectando a pases dependientes del Z-prepass.
   - Trazar los pases finales de iluminacion diferida (`0x80003e9000`, `0x80003bc700`, `0x80003b0a00`, `0x80003f9b00`) para poblar la escena 3D con color real sin salida oscura (`unique_rgb=3`) ni flashes blancos puntuales.

3. Estabilidad bajo carga extrema (`701+400` pipelines):
   - Reducir los `4` `draw ind_miss buf` residuales observados en `--auto-wizard` 280 s (`p33_close2_wizard_280s.log`) y devolver `WASAPI underruns` por debajo de `10` durante la rafaga de compilacion `CROSS #9/#10` (`drops=0`).

## Criterios de salida de Fase 34

- Escena 3D post-`CROSS` con iluminacion diferida no vacia y `DepthSurface 0x5002870000` consistente entre frames consecutivos, preservando la UI 4K intacta.
- `RESIDUAL_HITS=0`, `LEAKED_FILES=0`, `cargo test --workspace` >= 155/155 (`0` warnings), Debug Gates 1..4 `EXIT=0` (`Validation: ON`, `validation_msgs=0`, `undrained_drops=(0,0,0)`), `pipelines.vkcache` bit-estable (`0 B` de deriva), `draw/disp ind_miss buf=0`, `WASAPI drops=0` y `underruns < 10`.
