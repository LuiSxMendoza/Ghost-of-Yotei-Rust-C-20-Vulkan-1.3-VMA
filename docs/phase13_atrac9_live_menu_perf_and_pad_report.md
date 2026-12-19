# Informe de Fase 13 — Decodificación ATRAC9 (`LibAtrac9`), Texturas `T#`/`V#` `[LIVE]`, `GuestRangeCache` y `libScePad`

**Fecha:** 2026-12-18  
**Base:** `pre-v0.13` (`c9988c0`) · **Rama:** `master`  
**Objetivo:** Integrar decodificación ATRAC9 real en `libSceAjm`, reducir underruns en WASAPI, subir texturas `T#` (detiling Morton 8x8 + caché VMA) y payloads `V#` al pipeline Vulkan 1.3 con transición post-splash `[LIVE-T#]`, cachear rangos de memoria PM4 con `GuestRangeCache` y conectar entrada `libScePad` (XInput/Steam Input + teclado Win32) en `--boot-window`.

---

## 1. Cambios implementados

### 1.1 Audio: `LibAtrac9` (MIT) en `libSceAjm`, mezcla por grano en `AudioOut2` y `WasapiAudioOut` con pre-buffering
- **Integración nativa de `LibAtrac9` (`CMakeLists.txt`, `cpp/audio/atrac9_host_decoder.{hpp,cpp}`):** añadido `Thealexbarney/LibAtrac9` (commit `efca2e3af35562a09a9bb6deed90e45b4b824dc4`, MIT) como librería estática `libatrac9_static` vía `FetchContent`. El wrapper `Atrac9HostDecoderManager` serializa `InitDecoder`, valida `ChannelConfigIndex < 6` (evitando lecturas OOB en `tables.c`), soporta `configData` BE/LE, adapta el número de canales al ring de SCREAM y emite silencio limpio por superframe ante errores de bitstream.
- **Puente FFI fuera de lock (`rust/hle/src/ajm.rs`, `rust/ffi/src/lib.rs`, `cpp/abi-sys/phase4_probes.cpp`):** expuestos `YoteiAjmAt9Hooks` y `yotei_runtime_set_ajm_at9_hooks` siguiendo el mismo patrón anti-UAF de `MftVideoDecoderManager` (`BLK-015`/`BLK-028`). `AjmDecodeJob` ejecuta `LibAtrac9` fuera de `Mutex<HleDispatcher>` y, ante paquetes parciales o `configData` propietario no soportado por `LibAtrac9` (ver diagnóstico §3), avanza `iSizeConsumed`/`iSizeProduced` con silencio PCM limpio para no frenar el reloj audiovisual de SCREAM ni emitir estática.
- **Mezcla por grano y anillo WASAPI (`rust/hle/src/audio_out2.rs`, `cpp/audio/wasapi_audio_out.{hpp,cpp}`):** añadida mezcla por grano estéreo `float32` en `AudioOut2State` y ampliado `WasapiAudioOut` a ring de `400 ms` (`19.200` frames) con pre-buffering de `48 ms` (`2.304` frames), re-prebuffering automático tras vaciado y rampa fade-in de 32 muestras.

### 1.2 Gráficos RDNA2: decodificación/detiling `T#`, caché VMA, SSBO `V#` y transición `[LIVE-T#]`
- **`Rdna2ImageDesc::decode_to_rgba8` (`rust/hle/src/pm4.rs`):** lectura segura de texturas `T#` desde memoria invitada con detiling Morton 8x8, cálculo de hash `FNV-64` muestreado y detección de píxeles no nulos (`DecodedTSharpInfo`).
- **Subida VMA con caché y SSBO `V#` (`cpp/gpu-vk/vk_swapchain.{hpp,cpp}`, `cpp/main.cpp`):** subida de `T#` (`256x256` RGBA8) a imagen Vulkan con caché por dirección+hash (`tsharp_uploads` / `tsharp_cache_hits`) y payload `V#` de hasta `4032 B` al SSBO de Set 0.
- **Transición post-splash (`cpp/main.cpp`):** al terminar `v_splash_america.bsf` (`vd2.flush_calls > 0` y `>= 1.5 s` sin nuevos cuadros), se libera `has_valid_video_rgba` para dejar de mostrar el último frame negro del vídeo y permitir la promoción `[LIVE-T#]` o `[CLEAR]`.

### 1.3 Rendimiento PM4 (`GuestRangeCache`) y entrada `libScePad`
- **`GuestRangeCache` (`rust/hle/src/guest_heap.rs`):** caché thread-safe de rangos validados de memoria invitada que sustituye llamadas repetitivas a `VirtualQuery` durante la decodificación PM4 de descriptores `V#`/`T#`/`S#` y SRTs.
- **`libScePad` lock-free (`rust/hle/src/subsystems.rs`, `cpp/input/pad_input.{hpp,cpp}`):** `PadSharedState` atómico actualizado en cada tick de `--boot-window` por `PadInputPoller` (carga dinámica de `xinput1_4.dll`/`xinput1_3.dll`/`xinput9_1_0.dll` para mandos XInput/Steam Input + teclado Win32: Enter/Z=Cross, Esc/X=Circle, flechas/WASD=D-Pad, Tab/Space=Options) y leído por `scePadReadState`.

---

## 2. Resultados de verificación

| Puerta / Prueba | Resultado | Métricas clave |
| --- | --- | --- |
| `cargo test --workspace` | **66/66 OK** | `8` FFI, `34` HLE (incl. ATRAC9, `GuestRangeCache`, `T#` detiling, `PadSharedState`), `16` loader, `8` shader-lifter |
| `build\yotei_vk.exe` (Debug, `VK_LAYER_KHRONOS_validation`) | **Exit 0 (`SMOKE TEST OK`)** | 3 frames Vulkan 1.3, `0` warnings de validación, `848` NIDs / `771` handlers |
| `build\yotei_vk.exe --boot-window-smoke` (Debug) | **Exit 0 (`BOOT WINDOW OK`)** | `473` frames Vulkan, `flips=5`, `tsharp_uploads=10`, `GuestRangeCache hits=43.743`, `libScePad reads=5`, `validation_msgs=0` |
| `build\yotei_vk.exe --boot-probe --lle-libc --threads --timeout-ms 12000 --max-hle-calls 0` (Debug) | **Exit 0 (`BOOT PROBE OK`)** | `1.126.094` despachos, `0` fallbacks, `35` hilos (`fallos=0`), `flips=30`, `55.287` PM4, `frames_decoded=75` (`1920x1080`) |
| `build-release\yotei_vk.exe --boot-window --auto-close --timeout-ms 90000 --max-hle-calls 0` (Release) | **Exit 0 (`BOOT WINDOW OK`)** | `10.863.184` despachos, `flips=381`, `852.296` PM4 (`DRAWS=10.083`, `DISPATCHES=57.210`), `frames_decoded=582/582` (`flush=3`, `reset=2`), `12.246` frames Vulkan, `tsharp_uploads=831` (`cache_hits=67`), `GuestRangeCache hits=2.440.006`, `libScePad reads=382`, `WASAPI drops=5.632 / underruns=324` (`validation_msgs=0`) |
| `build-release\yotei_vk.exe --boot-window --auto-close --timeout-ms 120000 --max-hle-calls 0` (Release) | **Exit 0 (`BOOT WINDOW OK`)** | `15.154.232` despachos (`fallbacks=0`), `flips=554`, `1.262.572` PM4 (`DRAWS=14.751`, `DISPATCHES=84.835`, `V#=172.175`, `T#=78.499`, `S#=338.217`, `SRTs=121.406`), `frames_decoded=582/582` (`flush=3`, `reset=2`), `18.281` frames Vulkan (`tsharp_uploads=1.276`, `cache_hits=69`), `GuestRangeCache hits=3.575.383`, `libScePad reads=555`, `WASAPI drops=24.864 / underruns=481`, transición post-splash `[CLEAR]` verificada (`validation_msgs=0`) |

---

## 3. Diagnóstico técnico de fronteras vigentes (entrada para Fase 14)

1. **Streams ATRAC9 propietarios en `libSceAjm` (`AudioOut2 nonzero=0` tras retirar el parser aproximado):**
   - El parser aproximado inicial producía `peak=1.0` (estática fuerte) al carecer de tablas Huffman/bit allocation reales del estándar ATRAC9.
   - Al activar `LibAtrac9` exacto, la inspección forense de `sceAjmBatchJobControl` y `sceAjmDecAt9ParseConfigData` mostró que `eboot.bin` crea dos instancias durante el splash/arranque:
     - `inst=1` (`ch=12`, `inst_flags=0xC`): pasa `30 72 c0 fe` en `raw[8..12]` (invertido `fe c0 72 30` -> `sr_idx=12`, `ch_cfg=0`, `sf_bytes=3656`, mayor que varios `in_len` parciales y fallando `UnpackFrame` con `0x82000001`).
     - `inst=2` (`ch=2`, `inst_flags=0x2`): pasa `fe 7e 03 f0` (`ch_cfg=7`, fuera de la tabla estándar `0..5` de `LibAtrac9`).
   - **Causa pendiente para Fase 14:** revisar el layout exacto de `pInput` (`16 B`) en `sceAjmBatchJobControl` y el empaquetado de `SceAjmDecAt9InitializeParameters` / `AjmInstanceFlags` en PS5 SDK 9.04 (`ch=12` multicanal / `ch_cfg=7` y buffering de superframes partidos entre llamadas `RunSplit`).
2. **Pantalla negra post-splash (`T# fmt=0x32` y `CB0=0x5056b90000`):**
   - Tras completar `v_splash_america.bsf` (`582/582` frames), `eboot.bin` abre `/app0/cache_ps5/load_menu_catalog.log [UI]` y `/app0/sounds/scream/_streams/music/silence_5sec.at9`, enviando más de `10.083` draws y `57.210` dispatches PM4 hacia `CB0=0x5056b90000 (3840x2160)` y muestreando `T#=0x5000860000 (3840x2160, fmt=0x32)`.
   - Como los shaders de `eboot.bin` aún no se ejecutan realmente sobre `CB0` en Vulkan (solo el pipeline levantado de prueba + subida de `T#`), `VideoOut FB` permanece en ceros (`nonzero=no`). Liberar el último frame negro de `Videodec2` desbloquea la transición de estado, pero obtener imagen real del menú requiere levantar y ejecutar los shaders de composición reales (`VS=0x80003f9b00`, `PS=0x8000416a00`, `CS=0x80003afe00`) sobre un render target `CB0` en Vulkan 1.3.
