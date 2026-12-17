# SESION_ACTUAL — Punto de partida Fase 11 (PM4 -> Vulkan 1.3 `[LIVE]` y Menú)

> Memoria viva acotada (**máx. 60 líneas**). `Compactaciones: 0/4 | Ciclo: 11`.

## Estado tras cierre limpio de Fase 10

- **Completadas:** Fases `0` a `9` publicadas (`pre-v0.01`..`pre-v0.10`) + **Fase 10** completada y commiteada localmente (pendiente de aprobación explícita para corte/push `pre-v0.11`).
- **Hito de Fase 10 verificado:**
  - `libSceSystemService::3RQ5aQfnstU` (`out_skip_splash=0`), **`libSceVideodec2` (9/9 NIDs)** fuera de `Mutex<HleDispatcher>` (`PendingBlockingOp::Videodec2Decode`), decodificador nativo **Windows Media Foundation MFT** (`cpp/media/mft_video_decoder.{hpp,cpp}`), `libkernel::tU5e3f9gSiU` (`sceKernelIsTrinityMode`) y `libSceAmpr::j0+3uJMxYJY` (**847 NIDs / 759 handlers**, `0` fallbacks).
  - `--boot-probe --lle-libc --threads --target-flips 20 --timeout-ms 25000 --max-hle-calls 1500000`: **`flips=20`**, `116.473` despachos, `17.500` PM4 (`13` opcodes), `53.545.122 B` leídos en solo lectura (`/app0/movies/cutscene/v_splash_america.bsf`), **`10` cuadros H.264 reales `1920x1080`** vía MFT (`fnv64=0x982e13d2d03903ed`), `34` hilos sin fallos, `0` fallbacks.
  - Sonda extendida (`--target-flips 60`): **`flips=37`**, `33.958` PM4, `0` fallos.
  - `--boot-window-smoke` (con `VK_LOADER_LAYERS_DISABLE=VK_LAYER_RTSS`): **`2.642` frames Vulkan presentados (`1.797` blits `[VIDEO]`)**, **`validation_msgs=0`**, `BOOT WINDOW OK`, exit code `0`.
  - `cargo test --workspace`: **55/55** tests en verde; `scripts\build.cmd --run`: `SMOKE TEST OK`.

## Próximo objetivo (Fase 11)

Ver `SIGUIENTE_PASO.md`: ejecutar comandos PM4 reales (`DMA_COPY`/shaders/draws/dispatches) sobre Vulkan 1.3 para producir los primeros píxeles `[LIVE]` en framebuffers `VideoOut`, cubrir el `5.7%` de instrucciones RDNA2 pendientes y avanzar hacia el menú principal.

## Barandillas vigentes

- Solo lectura estricta en `H:\PC Ports Rooms\PS5\Ghost of Yotei\Data\`, `SHA-256.txt` y `.pkg` (`writes_rejected=0`).
- Cachés y temporales solo en `H:\PC Ports Rooms\PS5\Ghost of Yotei\_yotei_vk_cache\`.
- Validar Vulkan con `VK_LOADER_LAYERS_DISABLE=VK_LAYER_RTSS` (`0` warnings `VK_LAYER_KHRONOS_validation`).
- Prohibido `git push` o tags sin aprobación explícita (`AGENTS.md` §5).
