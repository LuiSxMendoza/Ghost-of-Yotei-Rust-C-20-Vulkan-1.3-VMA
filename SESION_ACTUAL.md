# SESION_ACTUAL — punto de partida limpio (inicio de Fase 3)

> Memoria viva acotada (**máx. 60 líneas**). La Fase 2 cerró limpia con todas las puertas en verde (`23` tests Rust, build limpio, `3` frames presentados, `0` warnings de validación Vulkan y `SMOKE TEST OK`).

## Estado actual al iniciar Fase 3

- **Rama:** `master` · **Versión base etiquetada:** `pre-v0.02` (Fase 2 commiteada en local; push/tag pendientes de aprobación explícita).
- **Lo que ya funciona end-to-end:**
  - Backend Vulkan 1.3 + VMA + `volk` (`vulkan-sdk-1.4.363.0`, sin `vulkan-1.lib`), ventana Win32 `1280x720` (`--window` opcional) y swapchain Vulkan 1.3 Dynamic Rendering + `synchronization2`.
  - Mapeo virtual en Windows (`rust/loader/src/memory_map.rs`) de `eboot.bin`: reserva `122.355.712 B` (`64 KiB` aligned), copia los `5 PT_LOAD` y limpia BSS, aplica `209.666` `R_X86_64_RELATIVE`, `121` `R_X86_64_64`, `3` `R_X86_64_GLOB_DAT` y `715` `JMPREL`, aplica `VirtualProtect` por segmento y libera con `VirtualFree` en `Drop`.
  - Catálogo completo de 721 NIDs en `docs/phase2_nid_catalog.md` y despachador HLE (`rust/hle/src/dispatcher.rs`) con `244` NIDs registrados (`70` handlers implementados) en `libSceAgc`, `libSceAgcDriver`, `libScePsml`, `libSceVideoOut` y `libkernel`.
- **Lo que NO está hecho todavía (objetivo de Fase 3):**
  - Trampolines individuales por entrada `JMPREL` que conviertan la convención de llamada System V AMD64 (PS5: `rdi, rsi, rdx, rcx, r8, r9`) a Windows x64 (`rcx, rdx, r8, r9` + shadow space) e invoquen `HleDispatcher::dispatch_nid` con el `(módulo, nid)` real de cada slot.
  - Inicialización de `PT_TLS` (`392 B`) y salto controlado o ejecución inicial de `.init_array` / `e_entry` (`0x70`) en entorno acotado.
  - Expansión de `rust/shader-lifter` con más instrucciones RDNA2 y primer envío real de command buffers `libSceAgc`/`libSceAgcDriver` hacia Vulkan 1.3.
- **Plan detallado:** ver `SIGUIENTE_PASO.md`.
