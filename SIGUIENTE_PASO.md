# SIGUIENTE_PASO — Fase 4: ABI SysV/Win64, TLS, VEH y ejecución controlada

## Objetivo

Preparar el entorno de ejecución controlada en Windows x64 para los stubs HLE y el código PS5 mapeado en memoria virtual (`eboot.bin`): puentes de convención de llamada **System V AMD64 <-> Microsoft x64 (Win64)**, bloque **TLS** (`fs`/`gs`) compatible con `PT_TLS` (`392 B`), manejador **VEH** (*Vectored Exception Handler*) para diagnosticar fallos de forma controlada, enlace de slots `JMPREL` a trampolines ejecutables y preparación del primer bootstrap controlado de `eboot.bin` junto con la evaluación LLE de `libc.prx`.

## Pasos concretos

1. **Trampolines ABI SysV AMD64 <-> Win64 y enlace `JMPREL` -> HLE (`rust/hle` + `rust/loader`):**
   - Generar thunks ejecutables en páginas `VirtualAlloc` (`PAGE_EXECUTE_READWRITE` -> `PAGE_EXECUTE_READ`) para convertir registros de argumentos (`RDI, RSI, RDX, RCX, R8, R9` -> `RCX, RDX, R8, R9` + pila) y preservar registros callee-saved según SysV/Win64 al invocar handlers Rust/HLE desde código invitado.
   - Conectar los `715` slots `JMPREL` del `eboot.bin` mapeado a trampolines ejecutables reales respaldados por `HleDispatcher` (con registro ordenado de cualquier NID aún no implementado).

2. **Inicialización de `PT_TLS` (`fs`/`gs`) y manejador VEH (`rust/loader` + `cpp/`):**
   - Reservar y poblar el bloque TLS inicial desde `PT_TLS` (`memsz=392 B`) y resolver el acceso de registros de segmento `fs`/`gs` en Windows x64 (incluyendo captura/emulación vía VEH de accesos a `FS:` o instrucciones `syscall` de Orbis/PS5).
   - Instalar un *Vectored Exception Handler* acotado al rango `[mapped_base, mapped_base + reserved_bytes)` para capturar `ACCESS_VIOLATION` / `ILLEGAL_INSTRUCTION` / `PRIV_INSTRUCTION`, reportar RIP relativo y contexto sin colgar el proceso.

3. **Consolidación base, primer bootstrap controlado de `eboot.bin` y evaluación LLE de `libc.prx`:**
   - Ampliar handlers HLE clave de `libkernel`, `libSceVideoOut` y `libSceAgc` requeridos por el arranque temprano.
   - Preparar el primer bootstrap controlado hacia `e_entry` (`0x70`) solo tras verificar thunks ABI, contexto TLS y VEH activos; evaluar la carga LLE de `sce_module/libc.prx` una vez cubierta la capa base de `libkernel`.

## Criterios de salida de Fase 4

- Thunks SysV <-> Win64 probados con tests unitarios verificando paso de 6+ argumentos enteros y retorno correcto.
- `PT_TLS` (`392 B`) inicializado y VEH validado ante un fallo controlado dentro de una página de prueba mapeada.
- Slots `JMPREL` enlazados a trampolines ejecutables y trazabilidad limpia del arranque controlado / evaluación LLE de `libc.prx`.
- `cargo test --workspace` y `scripts\build.cmd --run` en verde con código de salida `0`, `SMOKE TEST OK` y 0 warnings/errores de `VK_LAYER_KHRONOS_validation`.
