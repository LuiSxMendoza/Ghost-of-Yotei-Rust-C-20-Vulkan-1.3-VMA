# SIGUIENTE_PASO — Fase 12: Render Targets `[LIVE]` Reales en Vulkan 1.3, Audio WASAPI y Control `libScePad`

## Punto de partida exacto (cierre de Fase 11)

Tras completar la Fase 11 (`BLK-026`..`BLK-031`), `yotei-vk` alcanza en Debug:

- **Reproducción continua `Videodec2` (MFT H.264):** `frames_decoded=26` (`1920x1080`, `aus=28`, `fnv64=0xc1ed3fa1a4d187a8`) sincronizada con SCREAM (`AudioOut2: pushes=419, advances=419`, `libSceAjm` 17 NIDs, `libkernel` AIO, `libSceAmpr` ordenado) y `0` fallos en `35` hilos Win32.
- **Stream PM4 RDNA2/Oberon completo:** `20.668` paquetes en **19 opcodes únicos**, **`DRAWS=261 (sh_match=261)`**, **`DISPATCHES=1.396 (sh_match=1.396)`**, **`CB0=0x5056b90000 (3840x2160)`**, `VS=0x80003f9b00`, `PS=0x8000416a00`, `CS=0x142c7acad00`.
- **Puente Vulkan 1.3 (`--boot-window-smoke`):** `1.647` frames presentados (`guest_blits=209`, `pm4_draws_vk=8`, `pm4_dispatches_vk=32`, `validation_msgs=0`), `58/58` tests y `0` fallbacks.

## Pasos concretos de Fase 12

1. **Composición `[LIVE]` real sobre `CB0` en Vulkan 1.3:**
   - Resolver las tablas de descriptores/SRD (`V#`/`T#`/`S#`) vinculadas a los registros SH (`SET_SH_REG`/`LOAD_SH_REG_INDEX`) de los primeros `DRAW_INDEX_AUTO` y `DISPATCH_DIRECT` capturados.
   - Levantar y cachear en `VkLiftedPipeline` los shaders reales del juego (`VS=0x80003f9b00`, `PS=0x8000416a00`, `CS=0x142c7acad00`) cubriendo el `5.7%` de instrucciones RDNA2 pendientes, y volcar el resultado hacia el render target `CB0` (`3840x2160`) para habilitar la transición `[VIDEO]` -> `[LIVE]` (`nonzero=si`).
2. **Salida de audio PCM real (WASAPI) y decodificación ATRAC9:**
   - Sustituir el silencio S16LE en `rust/hle/src/ajm.rs` por decodificación ATRAC9/Opus real o puente de mezcla hacia un sink WASAPI no bloqueante en `cpp/media/` alimentado por `AudioOut2`.
3. **Entrada interactiva `libScePad` y transición al menú principal:**
   - Mapear teclado/gamepad Win32 en `--boot-window` hacia `libScePad` (`scePadReadState`) para permitir saltar el vídeo de intro (`v_splash_america.bsf`) y avanzar hasta las pantallas de aviso/menú principal.

## Criterios de salida de Fase 12

- Primer render target `[LIVE]` (`nonzero=si`) producido por `DRAW_*`/`DISPATCH_*` reales con shaders levantados del juego en Vulkan 1.3 y `validation_msgs=0`.
- Avance más allá del splash mediante reproducción completa o salto interactivo vía `libScePad`, sin regresiones en `Videodec2` ni en estabilidad multihilo (`fallos=0`).
- `cargo test --workspace` ampliado y en verde, informe `docs/phase12_*.md` y actualización append-only de `BLOQUEOS_SUPERADOS.md`.
