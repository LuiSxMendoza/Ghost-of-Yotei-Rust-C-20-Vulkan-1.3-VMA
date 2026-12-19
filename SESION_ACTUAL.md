# SESION_ACTUAL — Arranque de Fase 13 (Fase 12 cerrada localmente)

> Memoria viva acotada (**máx. 60 líneas**). `Compactaciones: 0/4 | Ciclo: 25`.

## Propósito

Iniciar **Fase 13**: implementar decodificación real **ATRAC9** en `libSceAjm` (`codecs_mask=0x2`) para producir audio audible por WASAPI, investigar la pantalla negra post-splash (`nonzero=no` en `CB0`) levantando shaders de composición y lectura real de texturas `T#` hacia render `[LIVE]`, y habilitar entrada `libScePad`.

## Mapa de fases

- **Completadas:** Fases `0` a `11` (`pre-v0.01`..`pre-v0.12` publicadas) + **Fase 12** cerrada localmente (pendiente de aprobación explícita para `pre-v0.13` / push).
- **Activa / siguiente:** **Fase 13** (ver `SIGUIENTE_PASO.md`).

## Activo en este momento

- Fase 12 cerrada con commit local limpio; esperando inicio de Fase 13 o autorización de push/tag `pre-v0.13`.

## Datos clave vigentes

- **HLE y tests:** `847` NIDs registrados / `770` handlers implementados (`fallbacks=0`), **`60/60` tests Rust** en verde.
- **Audio WASAPI + `AudioOut2` + `AJM`:** `WasapiAudioOut` (`48000 Hz`, 2 ch, ring 150 ms) activo en `--boot-window` (`pushed_frames=435.712`, `played_frames=420.896`, silenciado con `--mute` y en smoke/probe). `AudioOut2` captura bloques reales `48000Hz/2ch/f32 (2048 B)` fuera de lock (`PendingBlockingOp::AudioOut2Push`), pero en silencio porque `libSceAjm` (`codecs_mask=0x2`, ATRAC9) devuelve buffers en cero.
- **PM4 Descriptores RDNA2 + Vulkan 1.3:** `SPI_SHADER_USER_DATA_*` + `V#`/`T#`/`S#` + SRTs decodificados en el 100% de draws/dispatches (`T#=0x5000860000 3840x2160 fmt=0x32`, `CB0=0x5056b90000 3840x2160`), enlazados en `VkLiftedPipeline`/`VkSwapchain` Set 0 (`pm4_desc_binds=40`, `validation_msgs=0`).
- **Cruce post-splash (Release 160 s):** `v_splash_america.bsf` decodificado por completo (`frames_decoded=582`, `flush=3`, `reset=2`, `flips=109`), `16` archivos `/app0/` (`77.915.737 B`, incluyendo `/app0/cache_ps5/load_menu_catalog.log [UI]` y `/app0/sounds/scream/_streams/music/silence_5sec.at9`), `35` hilos sin fallos.

## Probado y visto

- Limpio (listo para arrancar Fase 13).

## Descartado vigente (barandillas obligatorias)

- Solo lectura estricta en `H:\PC Ports Rooms\PS5\Ghost of Yotei\Data\`, `SHA-256.txt` y `.pkg` (cachés/temporales solo en `_yotei_vk_cache\`).
- Mantener `PendingBlockingOp` fuera de `Mutex<HleDispatcher>` (`BLK-015`), anti-UAF `SuspendThread`/`RwLock` (`BLK-028`), filtro `mov r10, rcx; syscall` (`BLK-031`) y validación acotada `VirtualQuery` en SRTs (`BLK-032`).
