# Fase 33: Diagnostico VS Z-prepass/G-Buffer, ABI v35 (32 SSBOs y CFG SGPR), DepthSurface no constante y aliasing UAV2D->CB0

- Base de trabajo: `pre-v0.33` (`69defdd`, rama `master`, pendiente de corte de version y aprobacion de usuario)
- ABI de shaders vigente: `LIFTER_ABI_VERSION=35` (`abi=0x3144fb9f19a269b5`, validado con `spirv-val.exe --target-env vulkan1.3`)
- Auditorias `@arquitecto`: `ses_d31b8420effeAL4nuDDG9X3Rc9` (auditoria inicial Fase 33), `ses_d30c5bb25ffe55RLww7A4bMB6N` (diagnostico raiz Frente 2 / ABI v34), `ses_d30799f64ffeyn8ErQWglIQJOc` (diagnostico raiz depth 1.0 y 3D en ABI v34) y `ses_d303be4b8ffeZXAVnnYso1jEJt` (diagnostico raiz `DBCLR_CS` y `USER_SGPR` post-ABI v35)
- Tests Rust: 155/155 (11 `yotei-ffi` + 87 `yotei-hle` + 16 `yotei-loader` + 41 `yotei-shader-lifter`, 0 fallos, 0 warnings)
- Ultima actualizacion: 2027-01-01

## 1. Resumen ejecutivo

La Fase 33 resuelve la cadena raiz que dejaba `DepthSurface 0x5002870000` atascada en constante `1.0` y el G-Buffer 3D vacio tras `CROSS #8/#9`, llevando el shader lifter a `LIFTER_ABI_VERSION=35` (`abi=0x3144fb9f19a269b5`) con 4 nuevos tests unitarios y validacion bit-determinista de `G:\Ghost of Yotei\pipelines.vkcache`:

- Frente 1 (preservacion de clears PM4, viewport Z y aliasing `UAV2D -> CB0`):
  - Preservacion de `pending_db_clear_flags` ante `undrained_drops` y propagacion mediante `deferred_drain_db_clears` en `rust/hle/src/pm4.rs` y `rust/ffi/src/lib.rs`, mas comprobacion `vs_pgm != 0` para elegibilidad de clear y `pending_vk_db_clear_` en `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`.
  - Seguimiento de `PA_CL_VPORT_ZSCALE`, `PA_CL_VPORT_ZOFFSET` y `PA_CL_CLIP_CNTL`, acotado de `decode_user_data_resources` por `USER_SGPR` (`COMPUTE_PGM_RSRC2`), comprobacion de `V#` inline en `DBCLR_CS` (`cs=...8200`) y filtro `cs_res.buffers.len() <= 1` para excluir shaders multi-buffer.
  - Limpieza selectiva `uav_alias_clear` al pasar de `UAV2D` a `CB0` (`0x5063c20000`, `uav_alias=190..952`) respetando `CB -> CB` con `LOAD_OP_LOAD` y separando `primary_va` de `dc.cb0_addr`, junto con `guest_active_w/h` en `DepthSurface` para evitar falsos `ds_res_changed`.

- Frente 2 (ABI v34 -> v35 en `rust/shader-lifter/` y snapshots submit-time):
  - Evolucion a `LIFTER_ABI_VERSION=35` (`abi=0x3144fb9f19a269b5`): `is_vgpr_unwritten` para preservar VGPRs iniciales en `cfg_mode`, modificadores F32 (`neg`/`abs`/`clamp`) en `v_mov_b32`, opcodes NGG/VS de Z-prepass y G-Buffer en `rust/shader-lifter/src/rdna2_decode.rs` y `rust/shader-lifter/src/spirv_emit.rs`.
  - Snapshot/restauracion/interseccion por bloque CFG de `SgprOriginState` en `rust/shader-lifter/src/ir.rs`, evitando que ramas condicionales contaminen la resolucion de tablas `fetch-table` y sub-SRTs.
  - Ampliacion disjunta a `MAX_SSBO_SLOTS = 32` (`VS 0..19` / `FS 20..31`) en `rust/shader-lifter/`, `rust/ffi/src/lib.rs`, `cpp/gpu-vk/vk_lifted_pipeline.{hpp,cpp}`, `cpp/gpu-vk/vk_swapchain.{hpp,cpp}` y `cpp/main.cpp` (`is_fs_slot = (k >= 20u)`), mas snapshots submit-time `kind:3` y `kind:4` en `rust/hle/src/pm4.rs`.

- Frente 3 (verificacion 3D real y ajuste `draw ind_miss buf`):
  - Confirmada profundidad 3D real no constante en `DepthSurface 0x5002870000` (frame `7565`: `post_dm53_z20` `z=[0.005612, 1.0]` `mean=0.592699`, `end_of_frame` `mean=0.61515`; frame `10130`: `pre_dm30` limpio en `0.0`, `post_dm49_z20` `mean=0.183379`, `post_dm87_z56` y `end_of_frame` `mean=0.43433`, `in_0_05=287235`, `in_05_099=964435`, `in_099_1=15793`, `nan_inf=0`) y geometria rasterizada en el G-Buffer 3D `0x5052bd0000` (`draw_006`/`draw_007`, `ps=0x8030cc3200`, `nz=5447/518400`, `max=253`).
  - Confirmada la ejecucion de los dos dispatches indirectos principales sobre `0x504ec10000` (`0x8000414800` con `gpu=[65535,1,1]` y `0x80003a2e00` con `gpu=[22959,1,1]`) y el disparo de `uav_alias_clear` sobre `0x5063c20000` (`f=10131 dm=113`).
  - Corregido el fallback `CPU->SSBO` de `want_cnt` y `pick_indirect_anchor` en `cpp/gpu-vk/vk_swapchain.cpp` para evitar truncamiento por `gap` en `ssbo_buffer_cache_` y falsos `draw ind_miss buf` cuando `probe_cnt == 0` o `eff_max_draws == 0` (`draw ind_miss buf`: `42 -> 0` en `--auto-wizard` 240 s y `0` en 160 s; `4` residuales en `--auto-wizard` 280 s con 701 pipelines).

## 2. Hallazgos para Fase 34 (deferred lighting e `ind16` en cero)

El analisis de las trazas ABI v35 (`p33_f3_trace/trace.jsonl`, `p33_f3_trace2/trace.jsonl` y `p33_vs_probe.log`) aisla la siguiente frontera visual y de rendimiento para Fase 34:

- Reducciones Compute wavefront y `ind16` en cero:
  - Aunque `0x8000414800` y `0x80003a2e00` ejecutan con grillas reales sobre `0x504ec10000`, los demas dispatches indirectos del frame (`ind16 #0..#16` y `#19..#30`, incluyendo pasadas sobre `0x5052bd0000`, `0x505cb30000` y `0x504ec10000`) mantienen `gpu=[0,0,0]`.
  - Los productores Compute `0x80003fec00` (`grid=[480,270,1]`) y `0x8000400700` (`grid=[3,1,1]`) utilizan reducciones wavefront DPP (`273..280`, `228`), `Permlanex16B32`, `ReadlaneB32` y eleccion de lane (`s_sub_u32 0, vcc` + `s_and_b64 exec, vcc, exec`) antes de `AtomicOr`/`StoreDword` hacia SSBOs.

- Composicion 3D final y sincronizacion de clears de profundidad:
  - En `f=10131` se observa un clear `ds_clr=1` sobre `0x5002870000` en `dm=1` (`db_dc=0x767`, `vs=0x802120c300`) que deja `z_mean=0.0` al cierre de `f=10131`, y la cadena `0x504ec10000 -> 0x5063c20000 -> 0x5000860000 -> 0x5007190000` alterna entre salida oscura (`unique_rgb=3`, `dom_rgb=(2,2,2)`, `non_dominant=26.23%`) y flashes blancos en cambios de camara/escena (`unique_rgb=1598` en 280 s).
  - Bajo rafagas intensas de compilacion en `--auto-wizard` (`315..701` pipelines graficos), `WASAPI underruns` sube a `12` (`drops=0`) y quedan `4` `draw ind_miss buf` residuales en 280 s.

## 3. Cambios por archivo (12 archivos de codigo)

- `rust/shader-lifter/src/cache_key.rs`: `LIFTER_ABI_VERSION = 35` (`abi=0x3144fb9f19a269b5`).
- `rust/shader-lifter/src/rdna2_decode.rs`: decodificacion de opcodes NGG/VS adicionales detectados en Z-prepass y G-Buffer.
- `rust/shader-lifter/src/ir.rs`: `MAX_SSBO_SLOTS = 32` (`VS 0..19` / `FS 20..31`), `is_vgpr_unwritten`, modificadores F32 en `v_mov_b32` y estado `SgprOriginState` por bloque CFG con snapshot/restauracion/interseccion.
- `rust/shader-lifter/src/spirv_emit.rs`: soporte de emision SPIR-V 1.6 para el banco ampliado de 32 SSBOs y opcodes ABI v35.
- `rust/shader-lifter/src/lib.rs`: tests `fase33_v34_cfg_vgpr_preserve_mov_f32_mods_and_ngg_opcodes` y `fase33_v35_cfg_sgpr_origin_preserve_fetch_table_and_merge_block` validados con `spirv-val.exe --target-env vulkan1.3`.
- `rust/hle/src/pm4.rs`: `USER_SGPR`-bounded `decode_user_data_resources`, comprobacion de `V#` inline en `DBCLR_CS`, `deferred_drain_db_clears`, preservacion de `pending_db_clear_flags` en `undrained_drops`, seguimiento `PA_CL_VPORT_Z*`/`PA_CL_CLIP_CNTL`, snapshots submit-time `kind:3`/`kind:4` y tests `fase33_db_clear_cs_bufs_limit_and_undrained_preservation_and_pa_cl_z` y `fase33_vs_fetch_table_and_sub_srt_submit_time_snapshots`.
- `rust/ffi/src/lib.rs`: propagacion FFI `[..; 32]` para SSBOs, `deferred_drain_db_clears` y campos de viewport Z / clip control.
- `cpp/gpu-vk/vk_lifted_pipeline.{hpp,cpp}`: `LiftedSsboMeta` `[..; 32]`, `bindings[7].descriptorCount = 32` y mezcla disjunta VS `0..19` / FS `20..31`.
- `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`: `kMaxSsboSlots = 32`, `pending_vk_db_clear_`, `uav_alias_clear`, `guest_active_w/h` en `DepthSurface`, fix `want_cnt` y `pick_indirect_anchor` para buffers indirectos.
- `cpp/main.cpp`: mapeo `is_fs_slot = (k >= 20u)`, propagacion de `deferred_drain_db_clears` y telemetria `uav_alias=`.
- Archivos intocables preservados sin cambios: `cpp/abi-sys/guest_threads.cpp`, `cpp/audio/wasapi_audio_out.{hpp,cpp}`, `rust/hle/src/video_out.rs`, `cpp/include/yotei_core.h` (autogenerado).

## 4. Validacion y comparativa A/B frente a `pre-v0.33`

### Puertas secuenciales de cierre

- Higiene: `RESIDUAL_HITS=0` para sondas temporales (`[SONDA`, `SONDA_`, `sonda_`, `YOTEI_DISABLE_`, `YOTEI_P33_`, `YOTEI_TRACE_WAIT_3D`, `yotei_runtime_probe_guest_shader`) en `cpp/` y `rust/`, `git ls-files` limpio (`LEAKED_FILES=0`), `Reporte fin de Fase.MD` ignorado por `.gitignore:25`.
- `cargo test --workspace`: 155/155 ok (`11 ffi + 87 hle + 16 loader + 41 shader-lifter`), 0 fallos, 0 warnings (`p33_close_cargo_test.log`).
- Debug Gate 1 (`scripts\build.cmd --run`, `VK_LOADER_LAYERS_DISABLE=~implicit~`): `Validation: ON`, `SMOKE TEST OK`, `abi=0x3144fb9f19a269b5`, 0 warnings, `EXIT=0` (`p33_final_gate1_debug.log`).
- Debug Gate 2 (`--boot-probe`): `BOOT PROBE OK`, `fallbacks=0`, `EXIT=0` (`p33_final_gate2_debug.log`).
- Debug Gate 3 (`--boot-probe --lle-libc --threads`): `BOOT PROBE OK`, `fallbacks=0`, `EXIT=0` (`p33_final_gate3_debug.log`).
- Debug Gate 4 (`--boot-window-smoke --auto-close --timeout-ms=45000`): `Validation: ON`, `validation_msgs=0`, `fallbacks=0`, `undrained_drops=(0,0,0)`, `snap_miss=(0,0)`, `cap_drops=(0,0)`, `cap_hits=(0,0)`, `ind_miss=0(buf=0,zero=0,idx0=0)`, `EXIT=0` (`p33_final_gate4_debug.log`).
- Release build (`scripts\build.cmd --release`): 0 warnings, `EXIT=0` (`p33_close2_build_release.log`).
- Determinismo bit-a-bit de `G:\Ghost of Yotei\pipelines.vkcache` (`abi=0x3144fb9f19a269b5`): `0 B` de deriva en pares consecutivos: `55008797 B` (`sha256=d8933492721143ffeb01df772a7ce19944c71185b19d5e3def8ca56bcfbb09cb`), `55455855 B` (`sha256=5bce67772dae2b7b45587770d182657a7d7f85298504288f8321124d0e17175b`) y `71001326 B` (`sha256=593b781c325973e8f6a444a0288d7448bdb540441e31e214a05c7a20d98600ec` entre `p33_close2_wizard_280s.log` y `p33_final_rel_160s.log`).

### Tabla A/B Release (`pre-v0.33` vs Fase 33)

| Metrica | `pre-v0.33` 160 s (`p32_close_rel_160s.log`) | Fase 33 160 s (`p33_final_rel_160s.log`) | `pre-v0.33` `--auto-wizard` 240 s (`p32_close2_wizard_240s.log`) | Fase 33 `--auto-wizard` 240 s (`p33_close2_wizard_240s.log`) | `pre-v0.33` `--auto-wizard` 280 s (`p32_close2_wizard_280s.log`) | Fase 33 `--auto-wizard` 280 s (`p33_close2_wizard_280s.log`) |
| --- | --- | --- | --- | --- | --- | --- |
| `EXIT` / `validation_msgs` | `0` / `0` | `0` / `0` | `0` / `0` | `0` / `0` | `0` / `0` | `0` / `0` |
| `fallbacks` (traza) | `0` | `0` | `0` | `0` | `0` | `0` |
| Pulsos `CROSS` / `frames` / `swaps` | `0` / `6584` / `6582` | `0` / `6068` / `6054` | `5` / `8219` / `8131` | `10` / `7566` / `7368` | `9` / `6976` / `6705` | `9` / `6945` / `6796` |
| `pm4_draws_vk` (`z_only`, `ind_vk`, `ind_multi`) | `115037` (`22815`, `0`, `0`) | `143498` (`52572`, `3316`, `4`) | `262457` (`104866`, `15116`, `965`) | `311727` (`123371`, `30395`, `2803`) | `255987` (`113420`, `41321`, `3353`) | `261882` (`101646`, `22870`, `1976`) |
| `ds_clr` (`init`, `pm4`, `uav_alias`, `hits[2]`) | `4247` (`3302`, `945`, n/d, `11370`) | `5341` (`2887`, `2454`, `190`, `14582`) | `6792` (`4611`, `2181`, n/d, `17153`) | `10359` (`4042`, `6317`, `655`, `25351`) | `2921` (`1832`, `1089`, n/d, `6804`) | `8813` (`3609`, `5204`, `518`, `24183`) |
| `draw ind_miss` (`buf`, `zero`, `idx0`) | `0` (`0`, `0`, `0`) | `3` (`0`, `3`, `0`) | `10` (`0`, `10`, `0`) | `2263` (`0`, `2263`, `0`) | `1627` (`0`, `1627`, `0`) | `1925` (`4`, `1921`, `0`) |
| `pm4_dispatches_vk` (`ind_vk`, `disp ind_miss`) | `710140` (`73474`, `1593` `buf=0`) | `599341` (`62741`, `849` `buf=0`) | `1128877` (`103175`, `1607` `buf=0`) | `1014935` (`88839`, `1656` `buf=0`) | `614000` (`47016`, `829` `buf=0`) | `851969` (`77148`, `1350` `buf=0`) |
| `ssbo_cache (bufs, mem_ops)` | `(348, 23439)` | `(529, 53044)` | `(630, 70878)` | `(1786, 79267)` | `(1146, 56222)` | `(1681, 53830)` |
| `undrained_drops (draw, disp, gds)` | `(0, 59356, 0)` | `(35417, 129479, 0)` | `(31055, 249957, 0)` | `(225968, 390974, 0)` | `(205807, 272792, 0)` | `(255547, 505354, 0)` |
| `guest_pipes` (`gfx + cs`) / `cap_hits` | `92+128` / `(0,0)` | `159+167` / `(0,0)` | `184+382` / `(0,0)` | `315+402` / `(0,0)` | `315+399` / `(0,0)` | `701+400` / `(0,0)` |
| `WASAPI drops` / `underruns` | `0` / `1` | `0` / `2` | `0` / `5` | `0` / `12` | `0` / `6` | `0` / `12` |
| `snap_miss` / `cap_drops` | `(0,0)` / `(0,0)` | `(0,0)` / `(0,0)` | `(0,0)` / `(0,0)` | `(0,0)` / `(0,0)` | `(0,0)` / `(0,0)` | `(0,0)` / `(0,0)` |

Nota comparativa: en Release 160 s (`p33_final_rel_160s.log`, asi como en `p33_close_rel_160s.log` con `underruns=1` y `unique_rgb=5622`), la UI 4K se mantiene intacta (`unique_rgb=7579`, `max_lin=0.999`, `WASAPI drops=0`, `ind_miss buf=0`, `disp ind_miss` baja de `1593` a `849` [-46.7%]) y se duplica la actividad `z_only` y de clears PM4 (`ds_clr pm4`: `945 -> 2454`). En `--auto-wizard`, la corrida de 240 s alcanza 10 pulsos `CROSS` con `draw/disp ind_miss buf=0`, `ds_clr pm4=6317` y `uav_alias=655` sin lavado blanco, y la de 280 s compila `701/701` pipelines graficos + `400/400` compute con `0` timeouts GPU, `validation_msgs=0` y `pipelines.vkcache` bit-estable en `71001326 B`.
