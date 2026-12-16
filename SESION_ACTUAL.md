# SESION_ACTUAL — Arranque de Fase 9

> Memoria viva acotada (**máx. 60 líneas**). `Compactaciones: 0/4 | Ciclo: 7`.

## Punto de partida (cierre limpio de Fase 8)

- **Commit local de Fase 8:** `feat(phase8): implement stateful libSceVideoOut, AudioOut2, Rtc, Net and Agc submit telemetry` (sin push ni tags; versión publicada vigente `pre-v0.08`, lista para corte `pre-v0.09` tras aprobación explícita).
- **Puertas en verde:** `47/47` tests en `cargo test --workspace`, `scripts\build.cmd --run` (`SMOKE TEST OK`, exit 0, 0 warnings `VK_LAYER_KHRONOS_validation`), `--boot-probe` (`BOOT PROBE OK`, exit 0) y `--boot-probe --lle-libc --threads --max-hle-calls 32768 --timeout-ms 5000` (`BOOT PROBE OK`, exit 0).
- **Hito alcanzado en `--boot-probe --lle-libc --threads`:**
  - **34 hilos activos** (`main` + 33 workers Win32, `fallos=0`, `0` en spin-wait).
  - **`31.330` despachos HLE**, **`221` NIDs únicos**, **`0` fallbacks genéricos** (`823` NIDs / `709` handlers).
  - **`VideoOut`:** `ports=1`, `reg_calls=4`, `buffers=8`, **`flips=1`**, `last_fb=3840x2160`.
  - **`AGC/AgcDriver`:** `config_entries=51`, `shaders=1.482`, **`dcb_submits=1`**, **`acb_submits=2`**, `cmd_bytes=448`, **`pm4_pkts=606`**, `suspend_pts=5`.
  - **`AudioOut2`:** `contexts=1`, `ports=1`.
  - **`VFS/APR` (`/app0/` solo lectura):** `15` opens (`12` únicos), `26.906.034 B` leídos, `writes_rejected=0`.
  - **Frontera actual:** parada cooperativa limpia (`--timeout-ms`) en `offset=0xe245b2` (`caller_offset=0xec76fa`) tras completar el primer frame GPU y el primer flip.

## Restricciones vigentes

- Solo lectura estricta en `H:\PC Ports Rooms\PS5\Ghost of Yotei\Data\`, `SHA-256.txt` y `.pkg`; cachés solo en `_yotei_vk_cache\`.
- Nunca sostener `Mutex<HleDispatcher>` durante esperas bloqueantes (`PendingBlockingOp` fuera de lock) ni desreferenciar punteros invitados sin `ensure_guest_range_writable`/`readable`.
- Preservar `libkernel::tU5e3f9gSiU` sin marcar implementado para mantener `rust/hle/src/lib.rs:403`.

## Próximo foco (Fase 9)

Ver `SIGUIENTE_PASO.md`: analizar `caller_offset=0xec76fa` y las esperas posteriores al primer flip para sostener múltiples frames consecutivos, despertar carga de video/UI/audio (`MovieDecoder`, `AudioOut2` push/advance) e iniciar la decodificación PM4 -> Vulkan 1.3.
