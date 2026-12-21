# SESION_ACTUAL — Cierre limpio Fase 19 -> arranque Fase 20 (base `pre-v0.19`)

> Memoria viva acotada (**máx. 60 líneas**). `Compactaciones: 1/4 | Ciclo: 85` (cierre limpio de Fase 19; `Ciclo: 85` conservado según §1.4).

## Estado al cierre de Fase 19

- **Consolidado (`BLK-050`..`BLK-058` en `BLOQUEOS_SUPERADOS.md`):** `LIFTER_ABI_VERSION=18` (`abi=0x344f16fefe998b89`), `GATHER4_LZ`/`EXP compr` f16x2, detiling PS5 GFX10 no-RB+ (`PS_SWIZZLE_EQUATIONS` 80 entradas + `kFormatLookup` + `LOAD_*_REG`), 7 opcodes VOP3 GFX10.3, multi-UAV `b3[8]` + predicación `EXEC` + cadena GPU `GDS b4 -> DMA_DATA -> vkCmdDispatchIndirect`, `VS` `V#`/`SMEM`, `agcPublicRegDefaultsV11`/viewport Y-flip/blending real, CFG estructurado (`c_u32_max_steps=1024`), `SyncEngine` lock-free, 3D `b5[4]`/`b6[4]` `RGBA16F` + 10 opcodes GFX10.3 + emulación LDS `Workgroup` (16 KiB)/`s_barrier`, `neg_tex_cache`, snapshots inmutables PM4 (`PM4_IN_SMEM=0`, `PM4_IN_VSH=0`) y separación `cb0_clear_rgba`/`preferred_cb0_va`.
- **Sondas retiradas (`RESIDUAL_HITS=0`):** eliminados `sonda_inspect.rs`, `// [SONDA TEMPORAL P19]`, `g_p19_prof`, `VO_FLIP`, `DRW_B5`, `UAV3D_*`, `CB0_CAP`/`CB0_ALT`, `CHECK_50a94af000`, `IMG3D_DUMP`, `CB2D_DUMP` y `gds_val_u32`. Conservados `YOTEI_TRACE_FRAME=1` y guardado de `phase19_cb0_capture.png`.
- **Verificación final:** `cargo test --workspace` **`96/96`** (`8`+`50`+`16`+`22`, `spirv-val` `vulkan1.3`); 4 puertas Debug `EXIT_CODE=0` (`validation_msgs=0`, `fallbacks=0`, `writes_rejected=0`); Release 120 s sin sondas **`15.656` frames**, `guest_pipes=24/24+cs=95/95`, `uav_writes=56.250`, `chain_hits=118.378`, `AudioOut2 nonzero=3.067`, `peak=0.533`, `at9_sf_ok=4.131`, `WASAPI drops=0`, `phase19_cb0_capture.png` real (`min=(0,0,0,255)`, `max=(2,2,2,255)`, `unique_rgb=3`), `EXIT_CODE=0`, cero `DEVICE_LOST`.
- **Informe:** `docs/phase19_pm4_snapshots_3d_luts_and_green_channel_report.md` · **HLE:** `848` NIDs / `771` handlers.

## Arranque de Fase 20 (ver `SIGUIENTE_PASO.md`)

1. Diagnosticar cadena de ceros que alimenta `0x5000860000` -> `0x5005160000`/`0x5007190000` (`C#19..#25`, `D#17`/`D#18`/`D#44`, escrituras GDS `0xd18`/`0xd28` de `cs_80003f7b00`/`cs_80003a8a00`; referencia positiva `D#25/53/64` `0x5059b60000`).
2. Reducir contención `HLE_LOCK` en APR (`rust/hle/src/kernel.rs:1766-1767`: `qvMUCyyaCSI`, `ASoW5WE-UPo`).
3. Decidir manejo de `h=2` de `LibAtrac9` (`769` superframes residuales) preservando `WASAPI drops=0` y `peak ~0.533`.

## Reglas vigentes

- Solo lectura estricta en `H:\PC Ports Rooms\PS5\Ghost of Yotei\Data\`, `SHA-256.txt` y `.pkg`.
- Logs temporales en `C:\Users\juanl\AppData\Local\Temp\opencode\`. No sostener `Mutex<HleDispatcher>` en shaders/detiling/E/S.
- Sin `git push` ni tags sin aprobación explícita. `AGENTS.md` tiene cambios previos locales: no modificar.
