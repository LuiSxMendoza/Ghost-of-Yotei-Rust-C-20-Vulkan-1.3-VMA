Compactaciones: 0/4 | Ciclo: 1

# AGENTS.md — Constitución operativa compartida (OpenCode + Antigravity)

> **Única fuente de verdad operativa de `yotei-vk`.** Toda sesión de agente (OpenCode, Antigravity o cualquier otro) debe leer este archivo al inicio y obedecerlo por encima de cualquier hábito o instrucción puntual que lo contradiga.
>
> **Proyecto:** runtime híbrido Rust + C++20 + Vulkan 1.3 + VMA (Windows x64).
> **Commit base:** `2e38b15` · **Rama:** `master` (sin remoto configurado; nunca hacer push).
> **Juego (SOLO LECTURA ESTRICTA):** `H:\PC Ports Rooms\PS5\Ghost of Yotei\`

---

## 1. Control de compactaciones de contexto

La primera línea de este archivo es el marcador de control:

```
Compactaciones: 0/4 | Ciclo: 1
```

### 1.1 Regla principal

Cada **compactación de historial**, **inicio de nueva sesión** o **relevo entre OpenCode y Antigravity** obliga al agente a **actualizar la línea de control en este archivo sumando +1**:

```
0/4 -> 1/4 -> 2/4 -> 3/4 -> 4/4
```

El incremento se hace **antes de continuar** con la tarea en curso (es lo primero que se hace tras tomar conciencia de la compactación, inicio o relevo).

### 1.2 Al llegar a 4/4: Reconciliación Completa obligatoria

Cuando la línea marque `4/4`, el agente **no puede continuar** hasta ejecutar una **Reconciliación Completa**:

- **a) Leer** `AGENTS.md`, `SESION_ACTUAL.md`, `ESTADO_PROYECTO.md`, `SIGUIENTE_PASO.md` y **el índice + las últimas 10 entradas** de `BLOQUEOS_SUPERADOS.md`. Para entradas más antiguas, usar **búsqueda por texto** (no volcar el archivo entero) para no saturar el contexto.
- **b) Actualizar** `SESION_ACTUAL.md` con: lo probado, lo descartado, lo descubierto y lo pendiente.
- **c) Registrar** en `BLOQUEOS_SUPERADOS.md` (al final, nunca reescribiendo) cualquier bloqueo nuevo resuelto que falte.
- **d) Reiniciar** la línea a `Compactaciones: 0/4` e **incrementar** `Ciclo` en `+1` (p. ej. `Ciclo: 1` -> `Ciclo: 2`).

### 1.3 Formato exacto de la línea de control

La línea debe permanecer como **primera línea** de este archivo, con este formato exacto (los números cambian):

```
Compactaciones: <0..4>/4 | Ciclo: <n>
```

---

## 2. Barandillas obligatorias

Estas reglas no son negociables y prevalecen sobre cualquier atajo:

- **a) Solo lectura estricta sobre `H:\PC Ports Rooms\PS5\Ghost of Yotei\`.** Nunca crear, modificar, borrar, renombrar ni mover nada dentro de esa ruta (ni siquiera archivos temporales, caches o logs). Toda inspección se hace abriendo en lectura.
- **b) Ningún commit sin pasar las tres puertas:** `cargo test --workspace`, compilación limpia con `scripts/build.cmd` y smoke test de `yotei_vk.exe` con **código de salida 0** y **0 warnings/errores de `VK_LAYER_KHRONOS_validation`**.
- **c) Toda sonda temporal de diagnóstico debe etiquetarse claramente** (p. ej. `// [SONDA TEMPORAL] ...`) y **limpiarse antes de cerrar la fase**. No debe quedar código de sondeo en el árbol.
- **d) Prohibido ejecutar `git push`** sin instrucción explícita del usuario. El trabajo se consolida en commits locales.

---

## 3. Mapa documental (quién es quién)

| Archivo | Rol | Regla de mantenimiento |
| --- | --- | --- |
| `AGENTS.md` | Constitución operativa y control de compactaciones. | Solo se cambia para gobernar; la primera línea se actualiza según §1. |
| `ESTADO_PROYECTO.md` | Hechos permanentes del proyecto (arquitectura, entorno, crates, smoke test, resumen de fases). | Se actualiza al cerrar cada fase. |
| `SESION_ACTUAL.md` | Memoria viva acotada de la sesión/fase actual (**máx. 100 líneas**). | Se reescribe al cerrar fase; los hechos permanentes migran a `ESTADO_PROYECTO.md`. |
| `SIGUIENTE_PASO.md` | Plan concreto y criterios de salida del siguiente paso. | Se reemplaza cuando se completa el paso. |
| `BLOQUEOS_SUPERADOS.md` | Historial **append-only** de bloqueos resueltos (índice + entradas). | Solo se añaden entradas al final; **nunca** se borran ni reescriben registros pasados. |
| `docs/phase0_recon.md` | Informe de reconocimiento de Fase 0. | Evidencia histórica; no se edita salvo corrección factual documentada. |

---

## 4. Flujo de trabajo estándar

1. **Al iniciar sesión / tras compactación / tras relevo:** leer este archivo y aplicar §1 (incrementar contador; si toca `4/4`, Reconciliación Completa).
2. **Leer contexto acotado:** `SESION_ACTUAL.md` y `SIGUIENTE_PASO.md`. Consultar `ESTADO_PROYECTO.md` solo para hechos permanentes y `BLOQUEOS_SUPERADOS.md` por índice/búsqueda.
3. **Antes de tocar código:** confirmar que el paso está en `SIGUIENTE_PASO.md` o justificar el desvío; respetar la barandilla de solo lectura sobre el juego.
4. **Antes de commitear:** ejecutar `scripts\build.cmd --run` y comprobar `cargo test --workspace` (10 tests), build limpio, `SMOKE TEST OK`, exit code 0 y 0 warnings de validación.
5. **Al cerrar fase:** migrar hechos permanentes a `ESTADO_PROYECTO.md`, limpiar `SESION_ACTUAL.md`, actualizar `SIGUIENTE_PASO.md` y registrar bloqueos resueltos en `BLOQUEOS_SUPERADOS.md`.
6. **Nunca** ejecutar `git push`.

---

## 5. Arquitectura y comandos de referencia

- **Capas:** frontend/GPU/ventana en C++20 + Vulkan 1.3 + VMA (`cpp/`); core FFI en Rust `staticlib` `yotei_core` + cbindgen 0.27 (`rust/ffi/`); loader (`rust/loader/`); HLE (`rust/hle/`); shader lifter (`rust/shader-lifter/`); pipeline cache (`cpp/vk-cache/`).
- **Build unificado:** `scripts\build.cmd` (Debug por defecto), `scripts\build.cmd Release`, `scripts\build.cmd --run`.
- **Config local:** `local_config.toml` (ignorado por git) define `game_data_dir`; el ejecutable también acepta la ruta como `argv[1]`.
- **Rutas de herramientas en esta máquina:** `vcvars64.bat` en `H:\Archivos de Programa\Visual Studio\Productos\VC\Auxiliary\Build\vcvars64.bat`, CMake en `H:\Archivos de Programa\CMake\bin\cmake.exe`, Ninja en `H:\Archivos de Programa\Ninja\ninja.exe` (el script tiene fallbacks).

---

## 6. Aviso legal

`yotei-vk` es un proyecto independiente de investigación técnica, sin afiliación con Sony Interactive Entertainment ni Sucker Punch Productions. No incluye ni distribuye activos, claves ni binarios de juegos comerciales. Licencia en `LICENSE`.
