# SESION_ACTUAL — Arranque de Fase 9

> Memoria viva acotada (**máx. 60 líneas**). `Compactaciones: 0/4 | Ciclo: 7`.

## Propósito

Iniciar la **Fase 9** (decodificación de paquetes PM4 reales en `SubmitDcb`/`SubmitAcb`, conexión de `libSceVideoOut` `3840x2160` y `setFlip` hacia el swapchain Vulkan 1.3 para renderizar los primeros píxeles reales del juego en ventana) tras el cierre y publicación de Fase 8 (`pre-v0.09`).

## Mapa de fases

- **Completadas:** Fases 0 a 8 (`pre-v0.01` .. `pre-v0.09`).
- **Activa / siguiente:** Fase 9 (plan detallado en `SIGUIENTE_PASO.md`).

## Activo en este momento

Esperando arranque de Fase 9 en nueva sesión limpia.

## Datos clave vigentes

- **HLE:** `823` NIDs registrados / `709` handlers implementados (`0` fallbacks genéricos).
- **Ejecución `--boot-probe --lle-libc --threads --max-hle-calls 32768 --timeout-ms 5000`:** `34` hilos reales activos (`main` + `33` workers, `0` fallos, `0` spin-wait), `31.330` despachos (`221` NIDs únicos).
- **Gráficos y presentación:** `1` puerto `libSceVideoOut` con `8` buffers `3840x2160`, `1.482` shaders AGC (cabecera `"1234"`, `m_stage`/`m_codeSize`), `1 DCB + 2 ACB` con `606` paquetes PM4 reales y `flips=1` completado antes del timeout cooperativo limpio en `offset=0xe245b2` (`caller_offset=0xec76fa`).
- **Audio y VFS/APR:** `libSceAudioOut2` (`contexts=1`, `ports=1`), `15` opens (`12` únicos) y `26.906.034 B` leídos en solo lectura (`writes_rejected=0`).
- **Tests y Vulkan:** `47/47` tests en `cargo test --workspace`; smoke test Vulkan 1.3 con `0` warnings de `VK_LAYER_KHRONOS_validation`.

## Probado y visto

Limpio (pendiente de iniciar Fase 9).

## Descartado vigente (barandillas)

- Mantener **solo lectura estricta** en `H:\PC Ports Rooms\PS5\Ghost of Yotei\Data\` (`/app0/`), `SHA-256.txt` y `.pkg` (cachés únicamente en `_yotei_vk_cache\`).
- Nunca sostener `Mutex<HleDispatcher>` durante esperas bloqueantes (`PendingBlockingOp` fuera de lock).
- Validar siempre memoria invitada con `ensure_guest_range_writable` / `ensure_guest_range_readable` antes de acceder desde Rust.
- Mantener `libkernel::tU5e3f9gSiU` sin marcar implementado (aserción en `rust/hle/src/lib.rs`).
