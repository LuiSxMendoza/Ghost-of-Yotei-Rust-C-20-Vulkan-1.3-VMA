# SIGUIENTE_PASO — Fase 9: Bucle Sostenido de Frames, Carga de Intro/UI y Puente PM4 -> Vulkan 1.3

## Punto de partida exacto (cierre de Fase 8)

Tras resolver `BLK-016`..`BLK-019` (`2JtWUUiYBXs` 51 hashes, `sce::Agc::Shader` 512 B + `m_stage`, pila principal de 4 MiB, `AudioOut2` con firmas PS5 reales, emisión PM4 + encadenado DCB `VEGu4dixjUg`/`xSAR0LTcRKM`/`i1jyy49AjXU`/`YUeqkyT7mEQ`), `--boot-probe --lle-libc --threads --max-hle-calls 32768 --timeout-ms 5000` alcanza su primer ciclo completo de renderizado y presentación:

- **34 hilos reales activos** (`main` + 33 workers Win32, `fallos=0`, `0` hilos bloqueados en spin-wait).
- **`31.330` despachos HLE** sobre **`221` NIDs únicos** (`0` fallbacks genéricos; `823` NIDs registrados / `709` handlers).
- **Primer frame GPU y primer flip reales:** `VideoOut: ports=1 reg_calls=4 buffers=8 flips=1 last_fb=3840x2160`, `AGC/AgcDriver: config_entries=51 shaders=1482 dcb_submits=1 acb_submits=2 cmd_bytes=448 pm4_pkts=606 suspend_pts=5`, `AudioOut2: contexts=1 ports=1`.
- **VFS/APR solo lectura:** `15` aperturas (`12` únicos) y `26.906.034 B` leídos desde `/app0/` (`writes_rejected=0`).
- **Nueva frontera limpia:** parada cooperativa por `--timeout-ms` en `offset=0xe245b2` (`caller_offset=0xec76fa`), ya dentro del bucle principal posterior al primer flip.

## Pasos concretos de Fase 9

1. **Sostener múltiples frames consecutivos tras `caller_offset=0xec76fa`:**
   - Analizar la espera `0xe245b2` llamada desde `0xec76fa` y los 20 `stub0` restantes de `libSceAgc` (`-HOOCn0JY48`, `z2duB-hHQSM`, `UZbQjYAwwXM`, `H7uZqCoNuWk`, `VmW0Tdpy420`, etc.) para habilitar múltiples `SubmitDcb`/`SubmitAcb` y flips consecutivos (`flips > 1`) sin agotar el presupuesto en `rdtsc`.
2. **Avanzar hacia video de intro, UI y bombeo de audio:**
   - Rastrear actividad de `MovieDecoder`, `snd_stream_*` / `AudioOut2` (`pushes`/`advances`) y nuevas aperturas en `/app0/` (UI, streams de video/intro, fuentes y audio).
3. **Decodificación PM4 de comandos gráficos y puente a Vulkan 1.3:**
   - Extraer opcodes PM4 de estado/draw/clear/copy de los DCB reales (`606+` paquetes) y preparar el puente hacia el swapchain Vulkan 1.3 para presentar el framebuffer registrado en `libSceVideoOut`.

## Criterios de salida de Fase 9

- Múltiples frames GPU y flips consecutivos (`dcb_submits > 1`, `flips > 1`) en `--boot-probe --lle-libc --threads` con `fallos=0` y solo lectura estricta en `/app0/`.
- Decodificación e inspección estructurada de paquetes PM4 de draw/clear/compute + primeros comandos traducidos al backend Vulkan 1.3.
- Tests unitarios ampliados en `cargo test --workspace`, informe `docs/phase9_*.md`, actualización append-only de `BLOQUEOS_SUPERADOS.md` y todas las puertas en verde con `0` warnings de validación Vulkan.
