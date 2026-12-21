# AGENTS.md — Constitución operativa compartida (OpenCode + Antigravity)

> **Única fuente de verdad operativa de `yotei-vk`.** Toda sesión de agente (OpenCode, Antigravity o cualquier otro) debe leer este archivo al inicio y obedecerlo por encima de cualquier hábito o instrucción puntual que lo contradiga.
>
> **Proyecto:** runtime híbrido Rust + C++20 + Vulkan 1.3 + VMA (Windows x64).
> **Versión actual:** `pre-v0.19` · **Rama:** `master` · **Remoto:** `https://github.com/LuiSxMendoza/Ghost-of-Yotei-Rust-C-20-Vulkan-1.3-VMA.git`
> **Push:** solo gobernado con aprobación explícita (§5).
> **Juego (SOLO LECTURA ESTRICTA):** `H:\PC Ports Rooms\PS5\Ghost of Yotei\Data\` + `SHA-256.txt` + `.pkg` original.
> **Cachés y temporales autorizados:** `H:\PC Ports Rooms\PS5\Ghost of Yotei\_yotei_vk_cache\` (`runtime/`, `build_tmp/`, `cargo_target/`).

---

## 1. Control de compactaciones de contexto

El marcador de control vive **únicamente en `SESION_ACTUAL.md`** (`AGENTS.md` permanece de solo lectura para este conteo):

```
Compactaciones: 0/4 | Ciclo: 1
```

### 1.1 Regla principal

El contador `Compactaciones: X/4` **solo suma +1 por compactaciones reales de historial dentro de la sesión activa** (`0/4 -> 1/4 -> 2/4 -> 3/4 -> 4/4`). No se incrementa por iniciar sesión ni por relevo entre OpenCode y Antigravity: esos eventos **reinician** el contador según §1.4.

El incremento se hace **en `SESION_ACTUAL.md` antes de continuar** con la tarea en curso (es lo primero que se hace tras tomar conciencia de la compactación).

### 1.2 Al llegar a 4/4: Reconciliación Completa obligatoria

Cuando la línea marque `4/4` en `SESION_ACTUAL.md`, el agente **no puede continuar** hasta ejecutar una **Reconciliación Completa**:

- **a) Leer** `AGENTS.md`, `SESION_ACTUAL.md`, `ESTADO_PROYECTO.md`, `SIGUIENTE_PASO.md` y **el índice + las últimas 10 entradas** de `BLOQUEOS_SUPERADOS.md`. Para entradas más antiguas, usar **búsqueda por texto** (no volcar el archivo entero) para no saturar el contexto.
- **b) Actualizar** `SESION_ACTUAL.md` con: lo probado, lo descartado, lo descubierto y lo pendiente.
- **c) Registrar** en `BLOQUEOS_SUPERADOS.md` (al final, nunca reescribiendo) cualquier bloqueo nuevo resuelto que falte.
- **d) Reiniciar** la línea en `SESION_ACTUAL.md` a `Compactaciones: 0/4` e **incrementar** `Ciclo` en `+1` (p. ej. `Ciclo: 1` -> `Ciclo: 2`).

### 1.3 Formato exacto de la línea de control

El marcador debe mantenerse en `SESION_ACTUAL.md` con este formato exacto (los números cambian):

```
Compactaciones: <0..4>/4 | Ciclo: <n>
```

### 1.4 Reinicio al cerrar limpio o iniciar sesión nueva

Cada vez que se cierre limpiamente una sesión/fase o se inicie una sesión nueva de OpenCode o Antigravity, la línea de control en `SESION_ACTUAL.md` debe quedar reiniciada a `Compactaciones: 0/4` (sin heredar compactaciones de sesiones anteriores). El valor de `Ciclo` se conserva salvo reconciliación §1.2, que lo incrementa en `+1` al reiniciar tras `4/4`.

### 1.5 Regla de Cierre de Fase y Release

Antes de cerrar fase o publicar release:

1. Todo hallazgo permanente se migra a `ESTADO_PROYECTO.md`, `BLOQUEOS_SUPERADOS.md` y `CHANGELOG.md`.
2. `SESION_ACTUAL.md` se reescribe desde cero dejando solo el punto de partida de la siguiente fase.
3. Al finalizar el cierre se genera o sobrescribe el archivo temporal local `Reporte fin de Fase.MD` (ignorado en git vía `.gitignore`) con el reporte completo del corte.
4. La línea de control en `SESION_ACTUAL.md` queda en `Compactaciones: 0/4` (§1.4).

---

## 2. Barandillas obligatorias

Estas reglas no son negociables y prevalecen sobre cualquier atajo:

- **a) Solo lectura estricta sobre los archivos del juego en `H:\PC Ports Rooms\PS5\Ghost of Yotei\`:**
  - **PROHIBIDO** modificar, escribir, crear, borrar, renombrar o mover nada dentro de `H:\PC Ports Rooms\PS5\Ghost of Yotei\Data\`, ni tocar `SHA-256.txt` ni el archivo `.pkg` original. Toda inspección sobre el juego se realiza exclusivamente en modo de lectura.
  - **Carpeta autorizada de escritura para cachés y temporales de `yotei-vk`:** únicamente `H:\PC Ports Rooms\PS5\Ghost of Yotei\_yotei_vk_cache\` (con subcarpetas aisladas `runtime/`, `build_tmp/` y `cargo_target/`).
- **b) Ningún commit sin pasar las tres puertas:** `cargo test --workspace`, compilación limpia con `scripts/build.cmd` y smoke test de `yotei_vk.exe` con **código de salida 0** y **0 warnings/errores de `VK_LAYER_KHRONOS_validation`**.
- **c) Toda sonda temporal de diagnóstico debe etiquetarse claramente** (p. ej. `// [SONDA TEMPORAL] ...`) y **limpiarse antes de cerrar la fase**. No debe quedar código de sondeo en el árbol.
- **d) Push y tags gobernados:** ningún agente puede ejecutar `git push` ni crear tags por iniciativa propia; solo se permite tras aprobación explícita del usuario/coordinador y siguiendo el flujo de §5.

---

## 3. Mapa documental (quién es quién)

| Archivo | Rol | Regla de mantenimiento |
| --- | --- | --- |
| `AGENTS.md` | Constitución operativa compartida. | Solo lectura salvo cambios explícitos de gobernanza (el contador no vive aquí; ver `SESION_ACTUAL.md` y §1). |
| `ESTADO_PROYECTO.md` | Hechos permanentes del proyecto (arquitectura, entorno, crates, smoke test, resumen de fases, versión actual). | Se actualiza al cerrar cada fase y en cada corte de versión. |
| `SESION_ACTUAL.md` | Memoria viva acotada de la sesión/fase actual (**máx. 60 líneas**) y único marcador `Compactaciones: X/4 | Ciclo: Y` (§1). | Se reescribe desde cero al cerrar fase (§1.5); los hechos permanentes migran a `ESTADO_PROYECTO.md`. |
| `SIGUIENTE_PASO.md` | Plan concreto y criterios de salida del siguiente paso. | Se reemplaza cuando se completa el paso. |
| `Reporte fin de Fase.MD` | Reporte temporal local de cierre de fase/release (ignorado por git). | Se genera o sobrescribe al cerrar (§1.5); nunca se sube a GitHub. |
| `BLOQUEOS_SUPERADOS.md` | Historial **append-only** de bloqueos resueltos (índice + entradas). | Solo se añaden entradas al final; **nunca** se borran ni reescriben registros pasados. |
| `CHANGELOG.md` | Historial de cambios por corte de versión (`pre-v0.01`, `pre-v0.02`, ...). | Se añade una entrada nueva al inicio en cada corte; no se borra el histórico. |
| `docs/phase0_recon.md` | Informe de reconocimiento de Fase 0. | Evidencia histórica; no se edita salvo corrección factual documentada. |

---

## 4. Flujo de trabajo estándar

1. **Al iniciar sesión / tras compactación:** leer `AGENTS.md` y `SESION_ACTUAL.md`, y aplicar §1 sobre el contador de `SESION_ACTUAL.md` (solo suma por compactaciones reales dentro de la sesión activa; al iniciar sesión nueva o cerrar limpio queda en `0/4` según §1.4; si toca `4/4`, Reconciliación Completa).
2. **Leer contexto acotado:** `SESION_ACTUAL.md` y `SIGUIENTE_PASO.md`. Consultar `ESTADO_PROYECTO.md` solo para hechos permanentes y `BLOQUEOS_SUPERADOS.md` por índice/búsqueda.
3. **Antes de tocar código:** confirmar que el paso está en `SIGUIENTE_PASO.md` o justificar el desvío; respetar la barandilla de solo lectura sobre el juego.
4. **Antes de commitear:** ejecutar `scripts\build.cmd --run` y comprobar `cargo test --workspace` (10 tests), build limpio, `SMOKE TEST OK`, exit code 0 y 0 warnings de validación.
5. **Al cerrar fase (cierre limpio, §1.5):** migrar hechos permanentes a `ESTADO_PROYECTO.md`/`BLOQUEOS_SUPERADOS.md`/`CHANGELOG.md`, reescribir `SESION_ACTUAL.md` desde cero, actualizar `SIGUIENTE_PASO.md`, generar `Reporte fin de Fase.MD` (ignorado) y dejar el contador de `SESION_ACTUAL.md` en `0/4`.
6. **Nunca** ejecutar `git push` ni crear tags por iniciativa propia; solo tras aprobación explícita y según §5.

---

## 5. Política de Versionado y Push Gobernado

- **Versionado progresivo:** el repositorio usa versiones incrementales comenzando en `pre-v0.01` (`pre-v0.01`, `pre-v0.02`, `pre-v0.03`, etc.). No se usa SemVer estricto en esta etapa.
- **Sin iniciativa propia:** ningún agente (OpenCode ni Antigravity) puede ejecutar `git push` ni crear tags por iniciativa propia.
- **Flujo obligatorio para cada subida:**
  1. **Hito terminado y reporte:** el agente termina el hito, ejecuta todas las verificaciones (`cargo test --workspace`, compilación limpia con `scripts\build.cmd` y smoke test con código 0 y 0 warnings de validación) y entrega un reporte claro de cambios, tests y bloqueos superados.
  2. **Aprobación explícita:** solo tras aprobación explícita del usuario/coordinador se autoriza el corte de versión.
  3. **Corte y publicación:** antes de hacer push:
     - documentar los cambios en `CHANGELOG.md` (nueva entrada al inicio, sin borrar el histórico);
     - actualizar la versión actual en `ESTADO_PROYECTO.md` y `README.md`;
     - **obligatorio en cada release:** actualizar la seccion "Estado Actual y Progreso de Arranque" de `README.md` con el punto exacto de arranque y el motivo de parada vigentes antes de etiquetar y hacer push;
     - verificar con `git ls-files` que no exista ningún archivo local ni protegido (`local_config.toml`, `build/`, `target/`, `cache/`, `cpp/include/yotei_core.h`, binarios o assets del juego);
     - crear el tag anotado correspondiente (`git tag -a <version> -m "..."`);
     - subir la rama actual y el tag (`git push -u origin <rama>` y `git push origin <version>`).
- **Nunca usar `--force`:** si falla la autenticación o la rama remota no está vacía, detener el push y reportar el error exacto.
- **Remoto oficial:** `https://github.com/LuiSxMendoza/Ghost-of-Yotei-Rust-C-20-Vulkan-1.3-VMA.git`.

---

## 6. Arquitectura y comandos de referencia

- **Capas:** frontend/GPU/ventana en C++20 + Vulkan 1.3 + VMA (`cpp/`); core FFI en Rust `staticlib` `yotei_core` + cbindgen 0.27 (`rust/ffi/`); loader (`rust/loader/`); HLE (`rust/hle/`); shader lifter (`rust/shader-lifter/`); pipeline cache (`cpp/vk-cache/`).
- **Build unificado:** `scripts\build.cmd` (Debug por defecto), `scripts\build.cmd Release`, `scripts\build.cmd --run`.
- **Config local:** `local_config.toml` (ignorado por git) define `game_data_dir`; el ejecutable también acepta la ruta como `argv[1]`.
- **Rutas de herramientas en esta máquina:** `vcvars64.bat` en `H:\Archivos de Programa\Visual Studio\Productos\VC\Auxiliary\Build\vcvars64.bat`, CMake en `H:\Archivos de Programa\CMake\bin\cmake.exe`, Ninja en `H:\Archivos de Programa\Ninja\ninja.exe` (el script tiene fallbacks).

---

## 7. Aviso legal

`yotei-vk` es un proyecto independiente de investigación técnica, sin afiliación con Sony Interactive Entertainment ni Sucker Punch Productions. No incluye ni distribuye activos, claves ni binarios de juegos comerciales. Licencia en `LICENSE`.
