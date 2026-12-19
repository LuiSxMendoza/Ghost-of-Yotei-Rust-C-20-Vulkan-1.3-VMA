# SIGUIENTE_PASO — Fase 15: Constantes `SMEM`/SRT Completas para Geometría UI Visible en `CB0`

## Punto de partida exacto (cierre de Fase 14)

Al cierre de la Fase 14, `yotei-vk` cuenta con:

- **Audio ATRAC9 real, limpio y continuo en WASAPI:** soporte completo de cabecera extendida PS5 `0x30` (12 ch con `mono_handles` y salto de relleno `0x01`), remapeo seguro `ch_cfg=7 -> 1`, acumulador `RunSplit` (`pending_in` 64 KiB), decodificación real de `SceAudioOut2DataFormat` (`0x880`/`0x800` = 8 ch Float32, `0x100` = 1 ch Float32), colchón de 12 granos en `AudioOut2Context::consumed_grains` y ring WASAPI de 600 ms (`kPrebufferFrames=3072`, `kRebufferFrames=1024`, `THREAD_PRIORITY_HIGHEST`). En Release 120 s: `AudioOut2 nonzero=3.067`, `peak=0.533`, `drops=0`, `at9_sf_ok=4.333`.
- **Shaders RDNA2 invitados compilados y ejecutados en Vulkan 1.3 sobre `CB0`:** registros SH `PS` (`0x2C08`) y `VS/NGG` (`0x2CC8`) corregidos, `rust/shader-lifter` ampliado (`MUBUF`/`MIMG`/`VINTRP`/`EXP compr`/`NonWritable` SSBO) y validado con `spirv-val.exe`, `VkLiftedPipeline` con caché de pipelines invitados (`guest_pipes=1/4`) y `Cb0Surface` con blit `[LIVE-CB0]` (`cb0_blits=14.109`, `pm4_draws_vk=533 [guest=533]`, `pm4_dispatches_vk=1.298 [guest=1.298]`, `validation_msgs=0`).
- **Pruebas y validación:** `70/70` tests Rust, 4 puertas Debug en verde con `validation_msgs=0` y Release 120 s limpio con `libScePad reads=534` tras `load_menu_catalog.log`.

## Pasos concretos de Fase 15

1. **Pasar constantes `SMEM` (>16 B) y SRT reales de PS/VS al SSBO de Vulkan 1.3:**
   - Leer en `pm4.rs` el bloque de constantes de la SRT apuntada por `s0..s1` del PS (`0x80003f9b00` carga `s12..s35` mediante `s_load_dwordx16`/`x8` a offsets `0`/`64`/`96`) y subirlo a un binding dedicado o región conocida del SSBO.
   - Actualizar `DecodedKind::Smem` en `rust/shader-lifter/src/ir.rs` para leer offsets `>= 16 B` desde ese buffer de constantes en lugar de emitir `0.0`, preservando las constantes sRGB y de transformación del PS.
2. **Completar el enlazado del vertex buffer `V#` y topología de draws NGG/UI:**
   - Inspeccionar los `V#` de `vs_res`/`gs_res` y `count` en los draws post-splash (`0x8000416a00` y `0x8000410c00`) para garantizar coordenadas de vértice en NDC válidas y geometría visible no uniforme en `phase14_cb0_capture.png` (pasando a `phase15_cb0_capture.png`).
   - Reproducir el secuencia completa de draws por frame en `CB0` (sin limpiar `CB0` con `LOAD_OP_CLEAR` en cada draw individual cuando un mismo frame acumula múltiples draws).
3. **Pulido residual de audio (`inst=2`) e interacción `libScePad`:**
   - Revisar los superframes no silenciosos de `inst=2` (`fe 7e 03 f0`) que aún devuelven `ERR_UNPACK_*` en `LibAtrac9` y verificar respuesta visual del menú al pulsar `Cross`/`Enter` vía `libScePad`.

## Criterios de salida de Fase 15

- Captura PNG de `CB0` post-splash con geometría/UI no uniforme real (`extrema` distintos por canal y contenido visible de menú/composición).
- Mantenimiento estricto de audio ATRAC9 limpio sin regresiones, `validation_msgs=0`, `fallos=0`, `fallbacks=0` y `cargo test --workspace` + 4 puertas Debug + Release 120 s en verde.
