# SESION_ACTUAL — Arranque limpio de Fase 15 (`pre-v0.15`)

> Memoria viva acotada (**máx. 60 líneas**). `Compactaciones: 0/4 | Ciclo: 27`.

## Punto de partida (`pre-v0.15` publicado)

- **Audio ATRAC9 + WASAPI verificado en vivo:** cabecera PS5 `0x30` (12 ch `mono_handles` + salto `0x01`), `ch_cfg=7 -> 1`, acumulador `RunSplit` (64 KiB), `SceAudioOut2DataFormat` SDK 9.04 (`0x880`/`0x800` 8 ch Float32, `0x100` 1 ch Float32), ring WASAPI 600 ms (`prebuffer=64 ms`, `rebuffer=21 ms`, `THREAD_PRIORITY_HIGHEST`) y colchón de 12 granos (`AudioOut2 nonzero=3.067`, `peak=0.533`, `drops=0`, `at9_sf_ok=4.333`).
- **Shaders RDNA2 invitados y GPU Surface Cache `CB0`:** registros SH `PS` (`0x2C08`) / `VS` (`0x2CC8`) corregidos, `rust/shader-lifter` validado con `spirv-val.exe` sobre `VS=0x8000416a00` y `PS=0x80003f9b00`, `VkLiftedPipeline` (`guest_pipes=1/4`) y `Cb0Surface` (`cb0_blits=14.109`, `pm4_draws_vk=533 [guest=533]`, `pm4_dispatches_vk=1.298 [guest=1.298]`, `validation_msgs=0`).
- **Calidad:** `848` NIDs / `771` handlers (`fallbacks=0`), `70/70` tests Rust, 4 puertas Debug y Release 120 s en verde (`libScePad reads=534` tras `load_menu_catalog.log`).

## Objetivo inmediato — Fase 15 (rumbo a `v0.1`)

1. Subir y enlazar las constantes `SMEM` (`s12..s35` > 16 B) y la SRT completa de vértices/constantes del PS/VS (`0x80003f9b00` / `0x8000416a00`) en `pm4.rs`, `shader-lifter` y `VkSwapchain`.
2. Acumular múltiples draws por frame sobre `CB0` sin `LOAD_OP_CLEAR` intermedio para obtener geometría/UI visible no uniforme en `[LIVE-CB0]`.
3. Pulir los fallos residuales de `inst=2` (`ch_cfg=7`) en `LibAtrac9` y verificar navegación de menú con `libScePad`.
