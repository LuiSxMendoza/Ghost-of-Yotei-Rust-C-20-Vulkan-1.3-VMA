# Informe Técnico de ABI, TLS, VEH y Sonda de Arranque — Fase 4 (`yotei-vk`, PPSA26344)

> Documento generado en modo **solo lectura estricta** sobre `H:\PC Ports Rooms\PS5\Ghost of Yotei\Data\`. No contiene activos ni binarios comerciales del juego; documenta la redirección de cachés al disco `H:`, la capa de compatibilidad ABI/TLS/VEH en Windows x64, el enlace vivo de los `715` `JMPREL` y el diagnóstico LLE de `sce_module/libc.prx`.

---

## 1. Redirección de cachés y artefactos de compilación (`H:\...\_yotei_vk_cache\`)

- **Barandilla de solo lectura:** `H:\PC Ports Rooms\PS5\Ghost of Yotei\Data\`, `SHA-256.txt` (`64` B) y `UP9000-PPSA26344_00-GHOST2SHIP000000.pkg` (`118,461,590,624` B) se mantienen intactos y en modo lectura exclusivamente.
- **Directorio aislado autorizado:** `H:\PC Ports Rooms\PS5\Ghost of Yotei\_yotei_vk_cache\` con tres subcarpetas independientes:
  - `runtime\` -> caché de pipelines Vulkan (`pipelines.vkcache`, `22,088` bytes), resuelta en `cpp/main.cpp` (`resolve_cache_dir()`) mediante `YOTEI_CACHE_DIR` > `cache_dir` en `local_config.toml` > `"cache"`.
  - `build_tmp\` -> `TEMP` y `TMP` durante la compilación en `scripts/build.cmd`.
  - `cargo_target\` -> `CARGO_TARGET_DIR` para el workspace Rust, enlazado directamente desde `CMakeLists.txt` (`YOTEI_CARGO_TARGET_DIR`).
- **Artefacto legado en `C:`:** la carpeta anterior `target\` en la raíz del repositorio (`354,328,800` bytes) se conservó intacta para verificación del usuario.

---

## 2. Capa `cpp/abi-sys/` (ABI SysV AMD64 <-> Win64, TLS PS5 y VEH)

| Módulo | Implementación y verificación |
| --- | --- |
| `abi_trampoline.{hpp,cpp}` | `AbiTrampolinePool` asigna páginas `VirtualAlloc` con transición estricta W^X (`PAGE_READWRITE` -> `PAGE_EXECUTE_READ` + `FlushInstructionCache`). Genera un puente **Win64 -> SysV AMD64** que preserva los 8 GPR no volatiles de Win64 (incluidos `RDI` y `RSI`) y `XMM6..XMM15`, pasando 6 argumentos enteros en registros (`RDI, RSI, RDX, RCX, R8, R9`) y los siguientes en pila con alineamiento de 16 bytes; y un despachador común **SysV -> Win64** con *shadow space* de 32 bytes y thunks individuales de 16 bytes por slot `JMPREL`. Validado con `allocate_synthetic_sysv_sum8_probe` (`1+2+3+4+5+6+7+8 = 36`). |
| `tls_context.{hpp,cpp}` | `TlsContext` construye el bloque TLS Variante II (x86-64 ELF ABI) alineado a 16 bytes con `[tls_start .. TCB)` para `.tdata`/`.tbss` y el *Thread Control Block* en `TCB` (`fs:[0x00]` auto-puntero, `fs:[0x08]` DTV, `fs:[0x10]` *thread self*, `fs:[0x28]` canario de pila `0x594F5445495F474F`, `fs:[0x30]` `errno`). Poblado directamente desde el segmento `PT_TLS` real de `eboot.bin` (`filesz=92`, `memsz=392`, `align=16`). |
| `veh_guard.{hpp,cpp}` | `VehGuard` instala un *Vectored Exception Handler* (`AddVectoredExceptionHandler`) filtrado al hilo propietario (`g_active_veh_guard`). Decodifica instrucciones con prefijo `0x64` (`FS:`) que producen `EXCEPTION_ACCESS_VIOLATION` en Windows x64 (`mov reg, fs:[disp]`, `mov fs:[disp], reg`, `cmp`, `xor`), las emula contra `TlsContext` avanzando `RIP` (`emulado FS:[0x28]=1`), y captura cualquier fallo hardware irrecuperable dentro de `execute_guarded(...)` restaurando el contexto de registros hacia un thunk de recuperación determinista. |
| `phase4_probes.{hpp,cpp}` | Ejecuta los autotests deterministas de ABI/TLS/VEH al arranque y proporciona la sonda `--boot-probe` sobre `eboot.bin`. |

---

## 3. Puente vivo de `715` slots `JMPREL` y resultados de `--boot-probe`

1. **Tabla por slot en `rust/loader/src/memory_map.rs`:** `MappedImage` conserva los `715` descriptores `JmprelSlotInfo` (`slot_index`, `got_vaddr`, `module`, `nid`, `symbol`) y expone `write_u64_at_vaddr` con cambio temporal de protección (`VirtualProtect`) para parchear cada entrada GOT tras mapear los 5 segmentos `PT_LOAD`.
2. **Despacho acotado en `rust/hle/`:** se incorporó `libSceSysmodule` (`g8cM39EUZ6o` -> `sceSysmoduleLoadModule`, `eR2bZFAAU0Q` -> `sceSysmoduleUnloadModule`), elevando el catálogo a **`246` NIDs registrados y `72` handlers implementados** en 6 módulos. `HleDispatcher::dispatch_slot` aplica `max_hle_calls` (`64` en `--boot-probe`) y registra una traza acotada.
3. **Ejecución real de `build\yotei_vk.exe --boot-probe`:**
   - `715/715` entradas GOT `JMPREL` parcheadas en vivo con thunks W^X del `AbiTrampolinePool`.
   - `PT_TLS` de `eboot.bin` cargado (`filesz=92`, `memsz=392`, `align=16`, `fs:[0x28]=0x594f5445495f474f`).
   - Invocación SysV -> Win64 sobre el slot `0` (`libc::bzQExy189ZI#2#x`) bajo `VehGuard` (`ok=si`, retorno `0`) y sobre el slot `35` (`libkernel::sceKernelGetDirectMemorySize`) devolviendo `12,884,901,888` bytes (`12 GiB`).
   - Punto de entrada `e_entry` (`base + 0x70`) verificado en memoria sin salto incontrolado a código nativo.

---

## 4. Diagnóstico LLE de `sce_module/libc.prx`

El analizador de solo lectura `diagnose_lle_module_path` (expuesto vía `yotei_runtime_diagnose_module`) inspeccionó `Data/sce_module/libc.prx` con los siguientes resultados:

- **Estructura ELF/SELF:** `5` segmentos `PT_LOAD`, `e_entry = 0x0`, `PT_TLS` con `filesz = 384`, `memsz = 1128`, `align = 16`.
- **Relocalizaciones (`DT_RELA` = `2,888` + `DT_JMPREL` = `114`):**
  - `R_X86_64_RELATIVE` (`0x08`): `2,882` (soportada).
  - `R_X86_64_GLOB_DAT` (`0x06`): `3` (soportada).
  - `R_X86_64_DTPMOD64` (`0x10`): `3` (relocalización TLS dinámica de módulo; pendiente para carga LLE).
  - Otros tipos: `0`.
- **Imports NID (`116` símbolos indefinidos en `3` librerías: `libkernel`, `libSceLibcInternal`, `libSceSysmodule`):**
  - **`46` conocidos** en las tablas HLE actuales (`32` con handler específico implementado).
  - **`70` sin cobertura HLE todavía** (principalmente funciones internas de `libSceLibcInternal` y primitivas de sincronización/memoria de `libkernel`).
- **Conclusión técnica para Fase 5:** antes de cargar `libc.prx` en modo LLE o avanzar desde `e_entry`, es necesario implementar la relocalización `R_X86_64_DTPMOD64` en el mapeador y cubrir los NIDs faltantes de `libkernel` y `libSceLibcInternal`.
