# AGENTS.md — Guía técnica y operativa de `yotei-vk`

> Alcance y jerarquía: El `AGENTS.md` global gobierna la conducta de agentes, el criterio de uso y escalamiento de `@arquitecto` (mapeo inicial cuando no exista ya un mapa detallado, hasta 1 intento propio bien fundamentado de `Build` sobre evidencia primaria antes de escalar, prohibido encadenar 2 o más intentos a ciegas), la edición nativa y el ciclo completo de control de sesión. Este archivo define únicamente la arquitectura, rutas, barandillas, continuidad documental y puertas de verificación de `yotei-vk`.
>
> Proyecto: runtime híbrido Rust + C++20 + Vulkan 1.3 + VMA (Windows x64).
> Versión actual: consultar `ESTADO_PROYECTO.md` y `README.md` (única fuente de verdad de versión).
> Rama: `master` · Remoto: `https://github.com/LuiSxMendoza/Ghost-of-Yotei-Rust-C-20-Vulkan-1.3-VMA.git`
> Push y tags: solo gobernados con aprobación explícita (§5).
> Juego (SOLO LECTURA ESTRICTA): `H:\PC Ports Rooms\PS5\Ghost of Yotei\Data\` + `SHA-256.txt` + `.pkg` original.
> Caché de runtime (`pipelines.vkcache`, capturas): `G:\Ghost of Yotei\` (SSD autorizado por el usuario, solo caché de runtime).
> Temporales y artefactos de compilación: `H:\PC Ports Rooms\PS5\Ghost of Yotei\_yotei_vk_cache\` (`build_tmp/`, `cargo_target/`).
> Logs y trazas temporales (NVMe): `C:\Users\juanl\AppData\Local\Temp\opencode\` (nunca dentro del repositorio).

---

## 1. Archivo de trabajo (`SESION_ACTUAL.md`) y continuidad documental

Solo el agente principal (`Build`) crea y actualiza los archivos de control y documentación (`@arquitecto` opera siempre en solo lectura vía Antigravity CLI).

### 1.1 Regla de `SESION_ACTUAL.md`

- Creación obligatoria al inicio: Si `SESION_ACTUAL.md` no existe en la raíz del repositorio, créalo desde el inicio antes de empezar a trabajar, respetando la Línea 1 de texto plano definida en el `AGENTS.md` global (una sola línea sin viñetas, `#`, negritas ni decoraciones).
- Estructura obligatoria del contenido (máx. 60 líneas en total): Cuando se cree, se reconcilie o se actualice al cerrar un bloque/fase, debe vaciar de forma concisa —retirando lo ya obsoleto sin perder nada que siga vigente— exactamente estos 6 puntos:
  1. Proceso activo: fase, bloque y tarea exacta en curso.
  2. Pendientes: pasos concretos que faltan por ejecutar o verificar.
  3. Información recabada: direcciones, offsets, métricas, símbolos y `archivo:línea` verificados.
  4. Descartado: hipótesis, shaders o rutas ya descartadas para no volver a tocarlas.
  5. Confirmado: hechos, causas raíz e invariantes probados con evidencia.
  6. Cambios aplicados: archivos editados, estado de tests/compilación y último commit local.

### 1.2 Continuidad sin omisiones (relevo entre cualquier agente o modelo)

- Nunca pases por alto un bloqueo: Todo bug o bloqueo resuelto debe registrarse en `BLOQUEOS_SUPERADOS.md` (índice + entrada al final; estrictamente append-only, nunca borrar ni reescribir entradas pasadas).
- Sincronización obligatoria: Mantén siempre actualizados `ESTADO_PROYECTO.md` (hechos permanentes, conteo real de tests, cobertura HLE, ABI y versión vigente) y `SIGUIENTE_PASO.md` (plan exacto y criterios de salida del próximo bloque/fase) para que cualquier agente o modelo retome el trabajo en frío sin perder contexto.

### 1.3 Política documental de fases y cierre

- Informe de fase (`docs/phase<N>_<tema>_report.md`):
  - Al abrir una fase nueva (p. ej. Fase 23+), crea siempre su informe `docs/phase<N>_<tema>_report.md` siguiendo la convención de fases previas.
  - Al trabajar un sub-bloque dentro de una fase abierta, actualiza su `docs/phase<N>_<tema>_report.md` vigente.
- Reporte temporal de corte (`Reporte fin de Fase.MD`):
  - En cada checkpoint o cierre de fase, genera o sobrescribe `Reporte fin de Fase.MD` en la raíz (ignorado por git; verificar con `git check-ignore`) con commits, cambios, bloqueos resueltos, resultados de validación, `git ls-files` y siguiente frontera.
- Cierre completo de fase / release:
  1. Migrar todos los hechos permanentes a `ESTADO_PROYECTO.md`, `BLOQUEOS_SUPERADOS.md` y `CHANGELOG.md`.
  2. Completar `docs/phase<N>_<tema>_report.md` y generar `Reporte fin de Fase.MD`.
  3. Reescribir `SESION_ACTUAL.md` dejando limpio el punto de partida de la siguiente fase (actualizando la Línea 1 conforme al `AGENTS.md` global) y reemplazar `SIGUIENTE_PASO.md`.

---

## 2. Barandillas obligatorias de `yotei-vk`

Estas reglas no son negociables y prevalecen sobre cualquier atajo:

- a) Solo lectura estricta sobre el juego en `H:\PC Ports Rooms\PS5\Ghost of Yotei\`:
  - PROHIBIDO modificar, escribir, crear, borrar, renombrar o mover nada dentro de `H:\PC Ports Rooms\PS5\Ghost of Yotei\Data\`, ni tocar `SHA-256.txt` ni el `.pkg` original.
  - Carpetas autorizadas de escritura para cachés y temporales: `G:\Ghost of Yotei\` exclusivamente para la caché de runtime (`pipelines.vkcache`, capturas) y `H:\PC Ports Rooms\PS5\Ghost of Yotei\_yotei_vk_cache\` (`build_tmp/`, `cargo_target/`) para temporales y compilación. Logs y trazas van siempre en `C:\Users\juanl\AppData\Local\Temp\opencode\`.
- b) Ejecución estrictamente SECUENCIAL:
  - Nunca ejecutes `cargo test`, `scripts\build.cmd` ni corridas de `yotei_vk.exe` en paralelo (evita colisiones de temporales de `spirv-val` en `build_tmp`).
- c) Prohibido colgar corridas con ventana (`--auto-close` obligatorio):
  - Toda ejecución automatizada de `yotei_vk.exe` con ventana (`--boot-window`, `--boot-window-smoke` o capturas de runtime) DEBE incluir siempre `--auto-close` junto con `--timeout-ms=<ms>` (o `--target-flips <n>` con timeout explícito).
  - PROHIBIDO lanzar ventanas sin `--auto-close`: sin ese flag la ventana queda en pausa esperando `ESC` manual y bloquea al agente indefinidamente.
- d) Validación Vulkan y ABI de shaders:
  - Las corridas Debug de validación deben ejecutarse con `VK_LOADER_LAYERS_DISABLE=~implicit~` verificando `Validation: ON` y `0` mensajes/errores de `VK_LAYER_KHRONOS_validation`.
  - Si se modifica la generación SPIR-V en `rust/shader-lifter/`, incrementar `LIFTER_ABI_VERSION` y validar los módulos con `spirv-val.exe --target-env vulkan1.3`.
- e) Archivos autogenerados:
  - `cpp/include/yotei_core.h` se regenera automáticamente por `cbindgen`: nunca lo edites a mano ni lo añadas a git.
- f) Sondas temporales de diagnóstico:
  - Toda sonda temporal debe marcarse explícitamente (`// [SONDA TEMPORAL] ...`) y limpiarse por completo (`RESIDUAL_HITS=0`) antes de cerrar la fase o hacer commit limpio.
- g) Puertas mínimas antes de commitear:
  - Checkpoint intermedio: `cargo test --workspace` (`0` fallos, `0` warnings, sin bajar del baseline vigente en `ESTADO_PROYECTO.md`), Debug `scripts\build.cmd --run` (`Validation: ON`, `SMOKE TEST OK`, exit `0`, `0` mensajes Vulkan) y `scripts\build.cmd --release` (`0` warnings, exit `0`).
  - Cierre completo de fase: las 4 puertas Debug secuenciales (`--run`, `--boot-probe`, `--boot-probe --lle-libc --threads`, `--boot-window-smoke`), corrida Release extendida (120 s con `--auto-close`, sin regresión de `WASAPI drops=0`, `snap_miss=(0,0)`, `undrained_drops=(0,0,0)` ni `validation_msgs=0`), `RESIDUAL_HITS=0` para `[SONDA` y `git ls-files` limpio.
- h) Push y tags gobernados: Ningún agente puede ejecutar `git push` ni crear tags por iniciativa propia; solo tras aprobación explícita del usuario y siguiendo §5.

---

## 3. Mapa documental (quién es quién)

| Archivo | Rol | Regla de mantenimiento |
| --- | --- | --- |
| `AGENTS.md` | Guía técnica y operativa de `yotei-vk`. | Solo lectura salvo cambios explícitos de gobernanza aprobados por el usuario. |
| `SESION_ACTUAL.md` | Archivo de trabajo vivo de la sesión (máx. 60 líneas) con Línea 1 plana de control y los 6 bloques de estado (§1.1). | Se crea si no existe; se actualiza en reconciliación y en cada corte/cierre de bloque o fase. |
| `ESTADO_PROYECTO.md` | Hechos permanentes (arquitectura, entorno, crates, cobertura HLE, tests, ABI, resumen de fases, versión actual). | Se actualiza obligatoriamente al cerrar cada fase y en cada corte de versión. |
| `SIGUIENTE_PASO.md` | Plan concreto y criterios de salida del siguiente bloque/fase. | Se actualiza al completar cada bloque o fase para permitir relevo en frío. |
| `BLOQUEOS_SUPERADOS.md` | Historial append-only de bloqueos resueltos (índice + entradas `BLK-XXX`). | Obligatorio registrar cada bloqueo resuelto al final; nunca borrar ni reescribir registros pasados. |
| `docs/phase<N>_<tema>_report.md` | Informe técnico detallado de cada fase (`phase0` en adelante). | Se crea uno nuevo al abrir cada fase y se actualiza en sus sub-bloques; los de fases cerradas solo se corrigen por error factual documentado. |
| `Reporte fin de Fase.MD` | Reporte temporal local de corte/cierre (ignorado por git). | Se genera o sobrescribe en cada checkpoint y cierre de fase; nunca se sube a GitHub. |
| `CHANGELOG.md` | Historial de cambios por corte de versión (`pre-v0.01`, `pre-v0.02`, ...). | Nueva entrada al inicio en cada corte; nunca borrar histórico. |

---

## 4. Flujo de trabajo estándar

1. Al arrancar sesión: leer `AGENTS.md`, `SESION_ACTUAL.md` (creándolo si no existe y aplicando la Línea 1 del `AGENTS.md` global) y `SIGUIENTE_PASO.md`. Consultar `ESTADO_PROYECTO.md` para invariantes permanentes y `BLOQUEOS_SUPERADOS.md` por índice + últimas 10 entradas (o búsqueda por texto).
2. Antes de tocar código: confirmar que el cambio corresponde a `SIGUIENTE_PASO.md` (o justificar el desvío), seguir el criterio de `@arquitecto` del `AGENTS.md` global (mapeo inicial solo si la orden no trae ya el mapa detallado; ante fallos, `DEVICE_LOST` o bugs de bajo nivel, analizar primero la evidencia primaria —logs, trazas, `git diff` propio y descartes— y aplicar hasta 1 intento de fix bien fundamentado antes de escalar, sin encadenar 2 o más intentos a ciegas) y respetar la solo lectura sobre el juego.
3. Durante la sesión: registrar cualquier bloqueo resuelto en `BLOQUEOS_SUPERADOS.md` sin omitir ninguno; dejar la actualización de `SESION_ACTUAL.md` al protocolo del `AGENTS.md` global y al cierre de bloque/fase.
4. Antes de commitear: correr secuencialmente las puertas de §2g (checkpoint o cierre completo según corresponda), comprobar `git status` y `git ls-files` limpios y actualizar los documentos de fase (§1.3). No ejecutar contra-auditorías finales duplicadas vía `@arquitecto` salvo solicitud explícita en la orden.
5. Nunca ejecutar `git push` ni crear tags por iniciativa propia; solo tras aprobación explícita y según §5.

---

## 5. Política de Versionado y Push Gobernado

- Versionado progresivo: versiones incrementales (`pre-v0.01`, `pre-v0.02`, ..., rumbo a `v0.1`). No se usa SemVer estricto en esta etapa.
- Sin iniciativa propia: ningún agente puede ejecutar `git push` ni crear tags sin aprobación explícita del usuario.
- Flujo obligatorio para cada subida:
  1. Hito terminado y reporte: ejecutar todas las puertas de cierre (§2g) y entregar `Reporte fin de Fase.MD` con cambios, tests y bloqueos superados.
  2. Aprobación explícita: esperar autorización directa del usuario para cortar versión y publicar.
  3. Corte y publicación: antes de hacer push:
     - añadir entrada nueva al inicio de `CHANGELOG.md` (sin borrar histórico);
     - actualizar la versión vigente en `ESTADO_PROYECTO.md` y `README.md`;
     - obligatorio en cada release: actualizar la sección "Estado Actual y Progreso de Arranque" de `README.md` con el punto exacto de arranque y el motivo de parada vigentes antes de etiquetar;
     - verificar con `git ls-files` que no haya archivos locales ni protegidos (`local_config.toml`, `build/`, `build-release/`, `target/`, `cache/`, `cpp/include/yotei_core.h`, `.log`, `.png`, `Reporte fin de Fase.MD`, binarios ni assets del juego);
     - crear tag anotado (`git tag -a <version> -m "..."`);
     - subir rama y tag (`git push -u origin master` y `git push origin <version>`).
- Nunca usar `--force`: ante fallo de autenticación o divergencia remota, detener y reportar el error literal.

---

## 6. Arquitectura y comandos de referencia

- Capas: frontend/GPU/ventana en C++20 + Vulkan 1.3 + VMA (`cpp/`); core FFI en Rust `staticlib` `yotei_core` + cbindgen 0.27 (`rust/ffi/`); loader (`rust/loader/`); HLE (`rust/hle/`); shader lifter (`rust/shader-lifter/`); pipeline cache (`cpp/vk-cache/`).
- Build unificado (siempre secuencial): `scripts\build.cmd` (Debug), `scripts\build.cmd --release` (Release), `scripts\build.cmd --run` (Debug + smoke test).
- Corridas con ventana (siempre con cierre automático): incluir obligatoriamente `--auto-close --timeout-ms=<ms>` en toda ejecución de `--boot-window` / `--boot-window-smoke` (ej. `build-release\yotei_vk.exe --boot-window --auto-close --timeout-ms=45000`).
- Config local: `local_config.toml` (ignorado por git) define `game_data_dir`; el ejecutable también acepta la ruta como `argv[1]`.
- Rutas de herramientas en esta máquina: `vcvars64.bat` en `H:\Archivos de Programa\Visual Studio\Productos\VC\Auxiliary\Build\vcvars64.bat`, CMake en `H:\Archivos de Programa\CMake\bin\cmake.exe`, Ninja en `H:\Archivos de Programa\Ninja\ninja.exe` (el script tiene fallbacks).

---

## 7. Aviso legal

`yotei-vk` es un proyecto independiente de investigación técnica, sin afiliación con Sony Interactive Entertainment ni Sucker Punch Productions. No incluye ni distribuye activos, claves ni binarios de juegos comerciales. Licencia en `LICENSE`.
