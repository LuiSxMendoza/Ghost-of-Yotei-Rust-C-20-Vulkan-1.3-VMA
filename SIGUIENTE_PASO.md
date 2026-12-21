# SIGUIENTE_PASO — Fase 20: cadena de ceros en `CB_COLOR0`, contención `HLE_LOCK` en APR y `LibAtrac9` `h=2`

## Punto de partida exacto (cierre Fase 19)

Al cierre de la Fase 19 (`BLK-050`..`BLK-058`, sondas P19 retiradas, commit local sobre `pre-v0.19`):

- **Shader Lifter (`LIFTER_ABI_VERSION=18`, `abi=0x344f16fefe998b89`):** `GATHER4_LZ`/`EXP compr` f16x2, 7 opcodes VOP3 corregidos, 10 opcodes GFX10.3 + `SoppOp::Barrier`, CFG estructurado (`c_u32_max_steps=1024`, bounds-check `LoadSmemU32`), multi-UAV `b3[8]`, predicación `EXEC`/`OpPhi`, GDS `b4`, y cableado 3D `b5[4]` (`sampler3D`) / `b6[4]` (`image3D` `RGBA16F`).
- **PM4 / Vulkan / Concurrencia:** detiling PS5 GFX10 no-RB+ (`PS_SWIZZLE_EQUATIONS` 80 entradas, `kFormatLookup` BC1..BC7/HDR), `LOAD_*_REG` `0x5E..0x61`, `agcPublicRegDefaultsV11`/viewport Y-flip/blending real, `SyncEngine` lock-free, `neg_tex_cache`, **snapshots inmutables PM4** (`PM4_IN_SMEM=0`, `PM4_IN_VSH=0`) y separación `cb0_clear_rgba`/`preferred_cb0_va` sin fondo artificial `(48,69,93)`.
- **Métricas base (Release 120 s sin sondas):** `15.656` frames (`guest_blits=2.549`, `cb0_blits=12.871`, `cb0_surfaces=107`, `pm4_draws_vk=12.726 [guest=12.726]`, `pm4_dispatches_vk=73.347 [guest=73.347, ind_vk=9.218, ind_miss=1.988]`, `gds_vk=(fill=2.415, copy=8.739)`, `guest_pipes=24/24+cs=95/95 hits=88.438`, `uav_writes=56.250`, `chain_hits=118.378`, `tsharp_uploads=5.746`, `tsharp_cache_hits=32.686`), `phase19_cb0_capture.png` real (`1920x1080`, `min=(0,0,0,255)`, `max=(2,2,2,255)`, `unique_rgb=3`, `non_dominant=1.53183%`), `AudioOut2 nonzero=3.067`, `peak=0.533`, `at9_sf_ok=4.131`, `at9_sf_fail=769`, `WASAPI drops=0`, `validation_msgs=0`, `fallbacks=0`, `writes_rejected=0`, `96/96` tests Rust, `848` NIDs / `771` handlers.

## Plan concreto para Fase 20

1. **Diagnosticar y romper la cadena de ceros que alimenta `CB_COLOR0` real (`0x5005160000`/`0x5007190000`):**
   - Ambas superficies de salida leen `0x5000860000` (`D#10/33/61/72` `ps=0x80003d6400`, `D#18/46` `ps=0x80003b0a00`, `D#19/47` `ps=0x8000417b00`), con `t0=0x5063c20000` (`D#44 ps=0x80003bc700`=0) y `t2=0x508df50000` (`D#17/45 ps=0x8000415e00`=0).
   - Revisar `C#19..#25` (`cs_80003b2200`, `cs_800035c900`, `cs_8000321e00`, `cs_80003dc400`, `cs_8000413c00`, `cs_800036ed00`), que devuelven `nz=0`, y por qué `cs_80003f7b00` (`DMA_DATA` GDS `0xd18` -> `0x5000855200..240`, `DISPATCH_IND raw=(0,1,1) dims=(0,0,0)`) y `cs_80003a8a00` (GDS `0xd28`) dejan GDS en `0`.
   - Usar como referencia positiva `D#25/53/64` (`0x5059b60000`, `ps=0x8000405200`), que sí genera `uniq=4096 max=[255,255,255,255]`.
   - **No tocar sin evidencia nueva:** `emit_gds_op`, `resolve_indirect_slot`, barreras `vkCmdDispatchIndirect`, `cs_8000413c00`, `BfiB32`, `StoreImage3D`, flujo `%119` de `cs_80003c7b00`, `EXP MRT0`/`tmask=0x7` de `ps_3b0a00`, `clear_tex_slot_if_dirty`, `bind_sampled_tex_slots`, `has_cb0_surface(taddr)` ni `exclude_vas`.
2. **Reducir contención de `HLE_LOCK` en APR (`rust/hle/src/kernel.rs:1766-1767`):**
   - `qvMUCyyaCSI` (`sceKernelAprSubmitCommandBufferAndGetId`, `74..594 ms`).
   - `ASoW5WE-UPo` (`sceKernelAprSubmitCommandBufferAndGetResult`, `53..154 ms`).
3. **Cerrar decisión sobre `h=2` de `LibAtrac9` (`769` superframes residuales):**
   - Decodificar o descartar limpiamente en `cpp/audio/atrac9_host_decoder.cpp` tras cerrar `CB_COLOR0`/indirectos, preservando `WASAPI drops=0` y `peak ~0.533`.
4. **Higiene opcional:** limpiar warnings menores residuales (`srt_ptr` en `cpp/main.cpp`, `gs_ok`/`gs_hdr`/`gs_type`/`raw_xyz` en `rust/hle/src/pm4.rs`).

## Criterios de salida

- Cadena de ceros resuelta con contenido no trivial visible en `CB_COLOR0` real (`0x5005160000`/`0x5007190000`, `unique_rgb >> 3`).
- `cargo test --workspace` (>=96 tests con `spirv-val.exe --target-env vulkan1.3`), 4 puertas Debug + Release 120 s con `EXIT_CODE=0`, `validation_msgs=0`, `fallbacks=0`, `writes_rejected=0` y cero regresiones de audio (`WASAPI drops=0`, `peak ~0.533`).
