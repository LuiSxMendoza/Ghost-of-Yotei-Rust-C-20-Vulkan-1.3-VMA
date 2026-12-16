# SIGUIENTE_PASO — Fase 9: Decodificación PM4 Real, Inspección de Frame 1 y Puente `libSceVideoOut` -> Vulkan 1.3

## Punto de partida exacto (corte `pre-v0.09`, cierre de Fase 8)

Tras resolver `BLK-016`..`BLK-019` (`2JtWUUiYBXs` 51 hashes, `sce::Agc::Shader` 512 B + validación de cabecera `"1234"`, pila principal de 4 MiB, `AudioOut2` con firmas PS5 reales, emisión PM4 + encadenado DCB `VEGu4dixjUg`/`xSAR0LTcRKM`/`i1jyy49AjXU`/`YUeqkyT7mEQ`), `--boot-probe --lle-libc --threads --max-hle-calls 32768 --timeout-ms 5000` completa el primer frame GPU y el primer flip 4K:

- **34 hilos reales activos** (`main` + 33 workers Win32, `fallos=0`, `0` en spin-wait).
- **`31.330` despachos HLE** sobre **`221` NIDs únicos** (`0` fallbacks genéricos; `823` NIDs registrados / `709` handlers).
- **Primer frame GPU y primer flip 4K:** `VideoOut: ports=1 reg_calls=4 buffers=8 flips=1 last_fb=3840x2160`, `AGC/AgcDriver: config_entries=51 shaders=1482 dcb_submits=1 acb_submits=2 cmd_bytes=448 pm4_pkts=606 suspend_pts=5`, `AudioOut2: contexts=1 ports=1`.
- **VFS/APR solo lectura:** `15` aperturas (`12` únicos) y `26.906.034 B` leídos desde `/app0/` (`writes_rejected=0`).
- **Parada limpia vigente:** timeout cooperativo (`--timeout-ms`) en `offset=0xe245b2` (`caller_offset=0xec76fa`) tras completar el primer flip.

## Pasos concretos de Fase 9

1. **Decodificador / desensamblador real de los 606 paquetes PM4 (`SubmitDcb` / `SubmitAcb`):**
   - Decodificar e inspeccionar todos los paquetes PM4 Type-3 capturados en el primer DCB y los 2 ACB (`SET_CONTEXT_REG`, `SET_SH_REG`, `SET_UCONFIG_REG`, `DRAW_INDEX_*`, `DISPATCH_DIRECT`, `COPY_DATA`, `DMA_DATA`, `EVENT_WRITE`, `RELEASE_MEM`, `INDIRECT_BUFFER`).
   - Generar un volcado estructurado/histograma de opcodes y registros escritos en el frame 1.
2. **Identificación de render targets, shaders y draws emitidos en el frame 1:**
   - Mapear los registros de color target (`CB_COLOR0_BASE` / dimensiones / formato), depth target, viewports y punteros de programa de shaders (cruzados con los `1.482` shaders AGC creados en `libSceAgc` con cabecera `"1234"`) emitidos antes del primer `setFlip`.
   - Analizar la espera en `offset=0xe245b2` (`caller_offset=0xec76fa`) para sostener múltiples frames consecutivos (`dcb_submits > 1`, `flips > 1`) sin agotar presupuesto.
3. **Puente en vivo `libSceVideoOut` (`3840x2160` + `setFlip`) + PM4 -> ventana Vulkan 1.3:**
   - Conectar los buffers registrados de `libSceVideoOut` y el evento `setFlip` con el swapchain Vulkan 1.3 (`--window`) para ejecutar los primeros clears/draws reales del juego (o blit directo del render target) y mostrar los primeros píxeles reales en pantalla.

## Criterios de salida de Fase 9

- Decodificador/desensamblador PM4 operativo sobre los `606+` paquetes reales con identificación de render targets, shaders y comandos clear/draw/compute del frame 1.
- Puente `libSceVideoOut` (`setFlip`) + ejecución inicial de comandos PM4 acoplado a la ventana Vulkan 1.3 sin warnings ni errores de `VK_LAYER_KHRONOS_validation`.
- Solo lectura estricta preservada en `/app0/`, tests unitarios ampliados en `cargo test --workspace`, informe `docs/phase9_*.md` y actualización append-only de `BLOQUEOS_SUPERADOS.md`.
