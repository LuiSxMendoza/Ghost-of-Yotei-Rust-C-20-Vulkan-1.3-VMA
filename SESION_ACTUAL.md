# SESION_ACTUAL — pizarra viva (máx. 60 líneas)

> Pizarra limpia de la sesión/fase actualn en el cierre limpio de Fase 1 (`pre-v0.02`). **Nunca debe inflarse.** Los hechos permanentes viven en `ESTADO_PROYECTO.md`, no aquí.

## Propósito de la sesión actual

Iniciar **Fase 2** tras el cierre limpio de Fase 1 (`pre-v0.02`): HLE inicial (`libSceAgc` primero), swapchain y `volk` (plan en `SIGUIENTE_PASO.md`).

## Mapa de fases activas

| Fase | Nombre | Estado |
| --- | --- | --- |
| **Fase 0** | Reconocimiento (solo lectura del árbol del juego) | **Completada** (`docs/phase0_recon.md`) |
| **Fase 1** | Loader SELF/ELF + tabla dinámica SCE | **Completada** (`docs/phase1_loader_report.md`) |
| **Fase 2** | HLE inicial + swapchain + volk | **Activa / siguiente** (`SIGUIENTE_PASO.md`) |
| **Fase 3** | Shader lifter RDNA2 -> SPIR-V + pipeline cache en 3 etapas | Pendiente |
| **Fase 4** | ABI SysV/Win64 + TLS + VEH | Pendiente |

## Qué está activo en este momento

- Esperando arranque de Fase 2 en nueva sesión (sin tareas cerradas de Fase 0 ni Fase 1).
- Pizarra reseteada desde cero en el cierre limpio §1.5; contador `Compactaciones: 0/4 | Ciclo: 1`.

## Datos clave vigentes para Fase 2

- `eboot.bin`: 116,6 MiB virtuales (span `0x74A4268`), 5 `PT_LOAD`, RELA 209.790, JMPREL 715, `PT_TLS` 392 B.
- `PT_SCE_PROC_PARAM`: entry_count 5 (`+0x0C`), **SDK 9.04** (`0x09040001` en `+0x10`).
- Top imports: libc 138 · libkernel 109 · libSceAgc 71 · libSceAmpr 60.

## Probado y visto

- (Limpio: pendiente de iniciar Fase 2.)

## Descartado (con motivo)

- **No cargar `libc.prx` en LLE todavía:** pospuesto a Fase 4 hasta cubrir `libkernel` en HLE y el ABI SysV/Win64 (requiere aplicar 2.888 RELA y proveer 117 imports).

## Regla de mantenimiento

Al **cerrar fase** (cierre limpio §1.5): migrar hechos permanentes a `ESTADO_PROYECTO.md`, reescribir esta pizarra desde cero, generar `Reporte fin de Fase.MD` (ignorado) y dejar el contador en `0/4`. Máximo 60 líneas siempre.
