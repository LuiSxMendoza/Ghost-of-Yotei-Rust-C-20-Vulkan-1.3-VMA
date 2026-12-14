# SESION_ACTUAL — pizarra viva (máx. 100 líneas)

> Pizarra concisa de la sesión/fase actual. **Nunca debe inflarse.** Si un hecho es permanente, vive en `ESTADO_PROYECTO.md`, no aquí.

## Propósito de la sesión actual

Fase 1 **completada**: parser de solo lectura SELF/ELF64 + tabla dinámica SCE/NID en `rust/loader`, resumen plano `YoteiImageSummary` por FFI, sincronización HLE con módulos reales, bloque de salida en `cpp/main.cpp`, tests sintéticos + integración condicional e informe `docs/phase1_loader_report.md`. **Sin push ni tags** (gobernado, §5).

## Mapa de fases activas

| Fase | Nombre | Estado |
| --- | --- | --- |
| **Fase 0** | Reconocimiento (solo lectura del árbol del juego) | **Completada** (`docs/phase0_recon.md`) |
| **Fase 1** | Loader SELF/ELF + tabla dinámica SCE | **Completada** (`docs/phase1_loader_report.md`) |
| **Fase 2** | HLE inicial + swapchain + volk | **Activa** (ver `SIGUIENTE_PASO.md`) |
| **Fase 3** | Shader lifter RDNA2 -> SPIR-V + pipeline cache en 3 etapas | Planificada |
| **Fase 4** | ABI SysV/Win64 + TLS + VEH | Planificada |

## Qué está activo en este momento

- Fase 1 cerrada y verificada: parser completo, FFI `yotei_runtime_inspect_eboot`, HLE sincronizado, salida real en smoke test, 20 tests en verde.
- Contador: `Compactaciones: 2/4 | Ciclo: 1` (incrementado al iniciar esta sesión).
- **Pendiente inmediato:** Fase 2 — HLE de `libSceAgc` primero (contexto GPU + memoria), luego AgcDriver y Psml; integración de `volk`; evaluación LLE de `libc.prx` ya documentada en el informe (viable con reserva, objetivo Fase 4).

## Descubrimientos confirmados (resumen Fase 1)

- SELF: 12 entradas alternas (6 metadatos en cero + 6 datos con bit `0x800`); `p_offset` del ELF es lógico, contenido real vía entradas de datos por `filesz` coincidente. ELF en `0x1A0`, `e_type=0xFE10`, 14 PH, 5 PT_LOAD.
- Span virtual `eboot.bin`: `0x74A4268` (122.307.176 B); 4 KiB → `0x74A5000`, 16 KiB → `0x74A8000`.
- `PT_SCE_PROC_PARAM`: SDK real **5** (PRX: 3), magic `"ORBI"`; en `param.json` venía 0.
- PT_DYNAMIC SCE: 239 entradas, 50 NEEDED, 50 import libs (ids 1..50), 56 export libs; símbolos NID `<11 b64>#<X>#<Y>` con `X` = índice base64 en export libs → Top: libc 138, libkernel 109, Agc 71, Ampr 60.
- Conteos exactos: 721 imports, RELA 209.790, JMPREL 715.
- 4 módulos locales analizados; `libc.prx` = 3.067 símbolos (2.950 def / 117 undef), candidato LLE viable con reserva.

## Probado y visto

- `cargo test --workspace`: **20 tests en verde** (3 ffi, 3 hle, 12 loader, 2 shader-lifter).
- `scripts\build.cmd --run`: compilación limpia, `SMOKE TEST OK`, exit code 0, 0 warnings de validación.
- Salida FFI real: `is_self: yes (12)`, `PT_LOAD: 5`, `virtual_span: 122307176`, `e_entry: 0x70`, `PT_TLS: 392`, `PT_DYNAMIC: 239`, `needed: 50`, `import_libs: 50`, `undefined: 721`, `RELA: 209790`, `JMPREL: 715`, `sdk_version: 0x5`.

## Descartado (con motivo)

- **No asignar símbolos por nombre de función visible:** los NIDs en PS5 son hashes base64 (`<11>#<X>#<Y>`); la atribución real sale del sufijo `#X#Y`, no de heurística de texto.
- **No leer `p_offset` como offset directo del SELF:** es lógico; sin el cruce PT_LOAD↔entradas de datos el PT_DYNAMIC se leería mal (probado en inspección).
- **No escribir nada en `H:\PC Ports Rooms\PS5\Ghost of Yotei\`:** barandilla de solo lectura estricta (ni caches ni temporales).
- **No hacer `git push` ni tags por iniciativa propia:** solo con aprobación explícita del usuario/coordinador y según `AGENTS.md` §5; nunca `--force`.

## Pendiente

- Fase 2: stubs HLE con firma real de Agc/AgcDriver/Psml (orden en `SIGUIENTE_PASO.md`), swapchain y `volk`.
- Corte `pre-v0.02`: pendiente de aprobación explícita (CHANGELOG + versión + tag + push gobernados).

## Regla de mantenimiento

Al **cerrar una fase**: migrar los hechos permanentes a `ESTADO_PROYECTO.md`, actualizar `SIGUIENTE_PASO.md`, registrar bloqueos resueltos en `BLOQUEOS_SUPERADOS.md` y **limpiar este archivo** para la fase siguiente. Máximo 100 líneas siempre.
