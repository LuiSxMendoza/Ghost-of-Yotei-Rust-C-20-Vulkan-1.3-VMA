# SIGUIENTE_PASO — Fase 2: HLE inicial (Agc) + swapchain + volk

> **Fase:** Fase 2 (activa) · **Base:** Fase 1 completada (`docs/phase1_loader_report.md`) · **Rama:** `master` (sin push).

## 1. Resumen ejecutivo del estado actual

Fase 1 entregó el parser completo de solo lectura:

- **Loader:** `rust/loader` con 4 submódulos (`self_container`, `elf64`, `sce_dynamic`, `image_plan`), `analyze_image_path/bytes` e `ImageSummaryFlat`. Nunca escribe sobre el juego.
- **FFI:** `YoteiImageSummary` + `yotei_runtime_inspect_eboot` — C++ recibe y puede imprimir el resumen real de `eboot.bin` (12 SELF, 5 PT_LOAD, span 122.307.176, 239 dinámicas, 50 NEEDED, 50 import libs, 721 imports, RELA 209.790, JMPREL 715, SDK 5).
- **HLE:** `sync_with_loader_modules` sincroniza el registro con las librerías reales importadas; `register_import` como base de la tabla de imports.
- **Verificación:** 20 tests en verde; `scripts\build.cmd --run` limpio, exit 0, 0 warnings `VK_LAYER_KHRONOS_validation`, `SMOKE TEST OK`.
- **Hallazgo clave de atribución:** el sufijo NID `#<X>#<Y>` usa `X` como índice base64 en la tabla de export libs. Top imports de `eboot.bin`: libc 138, libkernel 109, **libSceAgc 71**, libSceAmpr 60 (Top-20 = 586/721, 81%).

## 2. Siguiente paso recomendado (Fase 2)

### 2.1 HLE de `libSceAgc` primero (contexto GPU + memoria)

1. **Stubs con firma real** para las funciones Agc más importadas (71 imports / 71 JMPREL): creación/destrucción de contexto, asignación de memoria GPU y colas de comandos. Son el camino crítico gráfico: sin Agc no hay render posible aunque el resto siga en stub.
2. Usar la atribución NID (sufijo `#X#Y`) para resolver módulo → función sin heurística de texto; registrar cada import real con `register_import` y despachar con conteo (el `HleContext` ya lo soporta).
3. Validar contra el informe: todo import Agc de `eboot.bin` debe quedar cubierto o explícitamente marcado stub.

### 2.2 `libSceAgcDriver` y `libScePsml` después

- **AgcDriver** (54 imports propios, 51 JMPREL): capa de presentación/driver. Atacar tras Agc porque Agc lo importa directamente (`libSceAgc.sprx` declara `libSceAgcDriver` como primera import lib).
- **Psml** (13 imports en eboot, 328 JMPREL internos, 313 imports propios = 82% de su tabla): capa fina de display sobre Agc/AgcDriver/VideoOut. Mapear presentación/memoria/errores después de tener Agc+AgcDriver en stub funcional.

### 2.3 Swapchain y `volk`

- Integrar **`volk`** (cargador dinámico de Vulkan, MIT) para desacoplar la carga de `vulkan-1.dll` del loader estático actual.
- Swapchain mínima viable sobre el backend existente (instancia 1.3 + VMA + colas dedicadas ya funcionales), pensada para conectar con los stubs Agc/AgcDriver de 2.1–2.2.

### 2.4 Orden de ataque global (por volumen del Top-20)

Agc (71) → AgcDriver (driver) → Psml (13 en eboot, estructural) → Ampr (60) → VideoOut (15) → resto del Top-20 por volumen (Net 25, NpWebApi2 22, AudioOut2 18, Ajm 17, Http 16…). libc/libkernel (138/109) se atienden en paralelo como stubs de soporte, no como LLE inmediato.

> Barandilla: cualquier prueba contra `H:\PC Ports Rooms\PS5\Ghost of Yotei\` se hace abriendo en lectura; sin escrituras en el árbol del juego.

## 3. Por qué este orden

- Agc es el tercer módulo más importado y el primero gráfico real; desbloquea la ruta de render con el menor número de stubs.
- AgcDriver y Psml dependen de Agc (declarado en sus propias tablas dinámicas), así que atacarlos antes sería adivinar contratos.
- `libc.prx` (2.950 definidos / 117 imports) es LLE viable **con reserva** — requiere aplicar 2.888 RELA, resolver ABI SysV↔Win64 y proveer 117 imports de kernel/libc-internal/sysmodule — y queda como objetivo medible de **Fase 4**, no de Fase 2.
- El swapchain necesita superficie Agc real; `volk` reduce el acoplamiento estático antes de crecer el frontend.

## 4. Criterios de salida verificables

- [ ] **Stubs HLE Agc con firma real** cubriendo los 71 imports de `eboot.bin` (o lista explícita de stubs restantes justificados), registrados vía `register_import`.
- [ ] **AgcDriver + Psml** en stub funcional tras Agc, con sus imports declarados y contados.
- [ ] **`volk` integrado** y swapchain mínima en `cpp/` sin romper el smoke test.
- [ ] **`cargo test --workspace`** en verde (20 actuales + nuevos de Fase 2).
- [ ] **`scripts\build.cmd --run`** en verde: compilación limpia, `SMOKE TEST OK`, exit code 0 y **0 warnings** de `VK_LAYER_KHRONOS_validation`.
- [ ] Hechos permanentes migrados a `ESTADO_PROYECTO.md`, `SESION_ACTUAL.md` limpiado para Fase 3, `BLOQUEOS_SUPERADOS.md` actualizado si aplica y nuevo `SIGUIENTE_PASO.md` redactado.
- [ ] Ninguna escritura dentro de `H:\PC Ports Rooms\PS5\Ghost of Yotei\` (solo lectura verificada).
- [ ] Corte `pre-v0.02` solo tras aprobación explícita (§5): CHANGELOG + versión + tag anotado + push gobernados.
