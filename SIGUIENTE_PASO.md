# SIGUIENTE_PASO — Fase 12: Descriptores Reales (`V#`/`T#`/`S#`) en PM4 -> Vulkan 1.3 (`[LIVE]`) y Transición Post-Splash

## Punto de partida exacto (`pre-v0.12`, cierre de Fase 11)

Tras publicar `pre-v0.12` (`BLK-026`..`BLK-031`), `yotei-vk` alcanza en Debug:

- **Reproducción continua `Videodec2` (MFT H.264 baja latencia, `DPB=2 AUs`):** `frames_decoded=26` en 15 s Debug (`1920x1080`, `aus=28`, >120 cuadros continuos en corrida extendida) sincronizada con SCREAM (`AudioOut2: pushes=419, advances=419`, `libSceAjm` 17 NIDs, `libkernel` AIO, `libSceAmpr` ordenado) y `0` fallos en `35` hilos Win32 (`388.752` despachos, `847` NIDs / `770` handlers, `fallbacks=0`).
- **Stream PM4 RDNA2/Oberon completo:** `20.668` paquetes en **19 opcodes únicos**, **`DRAWS=261 (sh_match=261)`**, **`DISPATCHES=1.396 (sh_match=1.396)`**, **`CB0=0x5056b90000 (3840x2160)`**, `VS=0x80003f9b00`, `PS=0x8000416a00`, `CS=0x142c7acad00`.
- **Puente Vulkan 1.3 (`--boot-window-smoke`):** `1.647` frames presentados (`guest_blits=209`, `pm4_draws_vk=8`, `pm4_dispatches_vk=32`, `validation_msgs=0`) y `58/58` tests en verde.

## Pasos concretos de Fase 12

1. **Enlazar recursos y descriptores reales (`V#`/`T#`/`S#`) desde `USER_DATA` SGPRs hacia Vulkan 1.3:**
   - Decodificar los registros `SPI_SHADER_USER_DATA_*` (`SET_SH_REG`/`LOAD_SH_REG_INDEX`) asociados a los `261` `DRAWS` y `1.396` `DISPATCHES` reales para resolver buffers (`V#`), texturas (`T#`) y samplers (`S#`) en memoria invitada.
   - Levantar y cachear en `VkLiftedPipeline` los shaders reales (`VS=0x80003f9b00`, `PS=0x8000416a00`, `CS=0x142c7acad00`) cubriendo las instrucciones RDNA2 restantes (`5.7%`) y enlazarlos con `VK_EXT_descriptor_buffer` / BDA para escribir píxeles reales de GPU en `CB0` (`3840x2160`) y activar composición **`[LIVE]` (`nonzero=si`)**.
2. **Cruzar el final de `v_splash_america.bsf` hacia las pantallas de UI/título:**
   - Evaluar el uso de builds **Release** (`scripts\build.cmd Release`) en corridas largas de splash para acelerar la reproducción hasta el final del vídeo sin saturar los timeouts de Debug.
   - Habilitar entrada básica `libScePad` (`scePadReadState`) desde teclado Win32 en `--boot-window` para permitir saltar la intro y avanzar hacia pantallas de aviso/menú principal, y diagnosticar cualquier nuevo NID/estado al cruzar el splash.
3. **Audio PCM real (opcional/complementario):**
   - Preparar el puente no bloqueante WASAPI desde `AudioOut2`/`AJM` sin introducir bloqueos en `ScreamWorker1/2`.

## Criterios de salida de Fase 12

- Descriptores reales (`USER_DATA` SGPRs, `V#`/`T#`/`S#`) resueltos en los `DRAW_*`/`DISPATCH_*` PM4 y primer render `[LIVE]` (`nonzero=si`) escrito en el framebuffer Vulkan 1.3 con `validation_msgs=0`.
- Cruce verificado del final de `v_splash_america.bsf` hacia las primeras pantallas de UI/título, manteniendo `0` fallos en hilos Win32 y `0` fallbacks sin implementar.
- `cargo test --workspace` ampliado y en verde, informe `docs/phase12_*.md` y actualización append-only de `BLOQUEOS_SUPERADOS.md`.
