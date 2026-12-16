# SESION_ACTUAL — Punto de partida Fase 6 (tras cierre limpio de Fase 5)

> Memoria viva acotada (**máx. 60 líneas**). `Compactaciones: 0/4 | Ciclo: 4` (cierre limpio de Fase 5).

## Estado al inicio de Fase 6

- **Fase 5 cerrada localmente en `master`** (pendiente de aprobación explícita del usuario para corte/publicación `pre-v0.06` según `AGENTS.md` §5).
- **Tests y puertas en verde:** `37/37` tests Rust (`cargo test --workspace`), `scripts\build.cmd --run` (`SMOKE TEST OK`, 0 warnings `VK_LAYER_KHRONOS_validation` con `VK_LOADER_LAYERS_DISABLE=VK_LAYER_RTSS`), `--boot-probe` (`BOOT PROBE OK`, 1.024 llamadas limpias) y `--boot-probe --lle-libc` (`BOOT PROBE OK`, `libc.prx` LLE nativo con 1.024 llamadas limpias).
- **Nueva frontera exacta (`--max-hle-calls 8192`):** ambos modos (HLE y LLE `libc.prx`) ejecutan `8` accesos `FS:` emulados y convergen en **`rip_offset=0x16cbf19`** (`mov ecx, [rax+0x38]` con `RAX=0x0`, `addr=0x38`, `RDI=0xd`).

## Próximo objetivo inmediato

1. Convertir `slot_trace_detailed` en búfer circular para inspeccionar las últimas llamadas HLE justo antes de `0x16cbf19`.
2. Identificar qué stub devolvió `RAX=0x0` antes de `0x16cbf19` (y resolver `libkernel::tU5e3f9gSiU`).
3. Avanzar `e_entry` más allá de `0x16cbf19` hacia el cierre de `.init_array` y `main`.

## Reglas activas

- Solo lectura estricta en `H:\PC Ports Rooms\PS5\Ghost of Yotei\Data\`, `SHA-256.txt` y `.pkg`.
- Cachés y temporales solo en `H:\PC Ports Rooms\PS5\Ghost of Yotei\_yotei_vk_cache\`.
- Sin `git push` ni tags sin aprobación explícita.
