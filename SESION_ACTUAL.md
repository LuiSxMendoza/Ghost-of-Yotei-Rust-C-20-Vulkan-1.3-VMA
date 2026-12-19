# SESION_ACTUAL — Inicio de Fase 15 (tras cierre limpio de Fase 14)

> Memoria viva acotada (**máx. 60 líneas**). `Compactaciones: 0/4 | Ciclo: 27`.

## Punto de partida

- **Fase 14 completada localmente** (base `pre-v0.14`, pendiente de aprobación explícita para corte `pre-v0.15` y push según `AGENTS.md` §5).
- **Audio ATRAC9 + WASAPI resuelto y validado por el usuario:** cabecera extendida PS5 `0x30` (12 ch `mono_handles` + salto de relleno `0x01`), `ch_cfg=7 -> 1`, acumulador `RunSplit` (`pending_in` 64 KiB), `SceAudioOut2DataFormat` SDK 9.04 (`0x880`/`0x800`/`0x100`), colchón de 12 granos y ring WASAPI 600 ms (`rebuffer=21 ms`, `THREAD_PRIORITY_HIGHEST`). En Release 120 s: `AudioOut2 nonzero=3.067`, `peak=0.533`, `drops=0`, `at9_sf_ok=4.333`.
- **Shaders RDNA2 invitados y GPU Surface Cache `CB0` operativos:** registros SH `PS`/`VS` corregidos, `shader-lifter` ampliado y validado con `spirv-val.exe` (`0x8000416a00` VS + `0x80003f9b00` PS), `VkLiftedPipeline` (`guest_pipes=1/4`) y `Cb0Surface` (`cb0_blits=14.109`, `pm4_draws_vk=533 [guest=533]`, `pm4_dispatches_vk=1.298 [guest=1.298]`, `validation_msgs=0`).
- **Pruebas en verde:** `cargo test --workspace` (`70/70`), 4 puertas Debug con `VK_LOADER_LAYERS_DISABLE=~implicit~` y Release 120 s (`BOOT WINDOW OK`, `libScePad reads=534`).

## Pendiente para Fase 15

1. Subir y enlazar el bloque de constantes `SMEM` (>16 B) de la SRT del PS/VS (`s12..s35` en `0x80003f9b00`) y acumular múltiples draws por frame sobre `CB0` sin `LOAD_OP_CLEAR` intermedio para obtener geometría/UI no uniforme visible.
2. Reducir los `at9_sf_fail` residuales en `inst=2` (`fe 7e 03 f0`) y probar navegación de menú con `libScePad`.
