# SESION_ACTUAL — Release `pre-v0.20` -> arranque Fase 20 (rumbo a `v0.1`)

> Memoria viva acotada (**máx. 60 líneas**). `Compactaciones: 0/4 | Ciclo: 85` (reinicio limpio al publicar `pre-v0.20`; `Ciclo: 85` conservado según §1.4).

## Estado publicado (`pre-v0.20`, Fase 19)

- **Commit Fase 19:** `48b37be` · **Docs previas:** `4d4b544` · **Tag:** `pre-v0.20` · **Informe:** `docs/phase19_pm4_snapshots_3d_luts_and_green_channel_report.md`.
- **Consolidado (`BLK-050`..`BLK-058`):** `LIFTER_ABI_VERSION=18` (`abi=0x344f16fefe998b89`), snapshots inmutables PM4 (`PM4_IN_SMEM=0`, `PM4_IN_VSH=0`), fin del clear artificial `(48,69,93)` y detección real `VO_FLIP` 4K (`0x5005160000`/`0x5007190000`), canal verde y RGB completo en `0x5059b60000`, detiling PS5 GFX10 de 80 ecuaciones (`PS_SWIZZLE_EQUATIONS`) + `kFormatLookup` + `LOAD_*_REG` `0x5E..0x61`, 7 opcodes VOP3 + 10 GFX10.3 + `SoppOp::Barrier`, LUTs 3D `sampler3D[4]` (`b5`) / `image3D[4]` (`b6`) `RGBA16F`, emulación LDS `Workgroup` 16 KiB, CFG estructurado (`c_u32_max_steps=1024`), multi-UAV `b3[8]`, cadena GPU `GDS b4 -> DMA_DATA -> vkCmdDispatchIndirect`, `SyncEngine` lock-free y `neg_tex_cache`.
- **Verificación (`pre-v0.20`):** `cargo test --workspace` **`96/96`** (`8`+`50`+`16`+`22`, `spirv-val.exe --target-env vulkan1.3`), `848` NIDs / `771` handlers (`fallbacks=0`, `writes_rejected=0`), 4 puertas Debug en `EXIT_CODE=0` (`validation_msgs=0`), Release 120 s sin sondas **`15.656` frames**, `guest_pipes=24/24+cs=95/95`, `uav_writes=56.250`, `chain_hits=118.378`, `ind_vk=9.218`, `AudioOut2 nonzero=3.067`, `peak=0.533`, `at9_sf_ok=4.131`, `WASAPI drops=0`, `phase19_cb0_capture.png` real (`min=(0,0,0,255)`, `max=(2,2,2,255)`, `unique_rgb=3`).

## Arranque de Fase 20 (ver `SIGUIENTE_PASO.md`)

1. Romper la cadena de ceros `C#19..#25` / `D#17` / `D#18` / `D#44` hacia `0x5000860000 -> 0x5005160000/0x5007190000` y las escrituras GDS `0xd18`/`0xd28` de `cs_80003f7b00`/`cs_80003a8a00` (referencia positiva `D#25/53/64` `0x5059b60000`, `uniq=4096 max=[255,255,255,255]`).
2. Reducir contención `HLE_LOCK` en APR (`rust/hle/src/kernel.rs:1766-1767`: `qvMUCyyaCSI`, `ASoW5WE-UPo`).
3. Decidir manejo final de `h=2` en `LibAtrac9` (`769` superframes residuales) preservando `WASAPI drops=0` y `peak ~0.533`.

## Reglas vigentes

- Solo lectura estricta en `H:\PC Ports Rooms\PS5\Ghost of Yotei\Data\`, `SHA-256.txt` y `.pkg`.
- Logs temporales en `C:\Users\juanl\AppData\Local\Temp\opencode\`. No sostener `Mutex<HleDispatcher>` en shaders/detiling/E/S.
- Sin `git push` ni tags sin aprobación explícita (`AGENTS.md` §5).
