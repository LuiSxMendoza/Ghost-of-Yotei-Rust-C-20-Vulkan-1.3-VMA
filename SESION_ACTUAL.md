# SESION_ACTUAL — Punto de partida Fase 14

> Memoria viva acotada (**máx. 60 líneas**). `Compactaciones: 0/4 | Ciclo: 26`.

## Propósito

Iniciar **Fase 14**: desbloquear audio ATRAC9 audible real en `libSceAjm`/`WasapiAudioOut` (resolviendo `configData` PS5 / `ch_cfg=7` y reensamblado de superframes partidos en `sceAjmBatchJobControl`) y levantar/ejecutar shaders reales de composición (`VS=0x80003f9b00`, `PS=0x8000416a00`, `CS=0x80003afe00`) sobre `CB0` en Vulkan 1.3 para renderizar la UI/menú post-splash en `[LIVE]`.

## Mapa de fases

- **Completadas:** Fases `0` a `12` (`pre-v0.01`..`pre-v0.13` en GitHub) + **Fase 13** (cerrada localmente, pendiente push gobernado).
- **Siguiente:** **Fase 14** (ver `SIGUIENTE_PASO.md`).

## Estado vigente al inicio de Fase 14

- **HLE y tests:** `848` NIDs / `771` handlers, **`66/66` tests Rust** en verde, `0` fallbacks.
- **Puertas Debug:** `SMOKE TEST OK`, `--boot-window-smoke` (`validation_msgs=0`) y `--boot-probe --lle-libc --threads` en verde.
- **Release 120 s (`--boot-window`):** `15.154.232` despachos, `flips=554`, `1.262.572` PM4 (`DRAWS=14.751`, `DISPATCHES=84.835`), `frames_decoded=582/582` (`v_splash_america.bsf`), `18.281` frames Vulkan (`tsharp_uploads=1.276`), `GuestRangeCache hits=3.575.383`, `libScePad reads=555`, `AudioOut2 nonzero=0` (silencio limpio sin estática, `WASAPI underruns=481`), transición post-splash al triángulo `[CLEAR]` verificada.

## Pendiente inmediato (Fase 14)

1. Inspeccionar en solo lectura las llamadas de `eboot.bin` a `sceAjmBatchJobControl` y `sceAjmDecAt9ParseConfigData` para decodificar `ch_cfg=7` y reensamblar superframes partidos -> audio audible real en WASAPI.
2. Levantar y ejecutar los shaders de composición post-splash sobre `CB0` en Vulkan 1.3 para mostrar los primeros píxeles reales del menú (`load_menu_catalog.log`).
3. Probar navegación del menú con `libScePad` (XInput/Steam Input o teclado Win32).
