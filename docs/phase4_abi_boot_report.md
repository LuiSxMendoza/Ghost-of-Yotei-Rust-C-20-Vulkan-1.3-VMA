# Informe Técnico de ABI, TLS, VEH y Sonda de Arranque — Fase 4 (`yotei-vk`, PPSA26344)

> Documento generado en modo **solo lectura estricta** sobre `H:\PC Ports Rooms\PS5\Ghost of Yotei\Data\`. No contiene activos ni binarios comerciales del juego; documenta la redirección de cachés al disco `H:`, la capa de compatibilidad ABI/TLS/VEH en Windows x64, el enlace vivo de los `715` `JMPREL`, la ejecución real controlada de `e_entry` (`base + 0x70`) bajo `VehGuard` y el diagnóstico LLE de `sce_module/libc.prx`.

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
| `abi_trampoline.{hpp,cpp}` | `AbiTrampolinePool` asigna páginas `VirtualAlloc` con transición estricta W^X (`PAGE_READWRITE` -> `PAGE_EXECUTE_READ` + `FlushInstructionCache`). Genera un puente **Win64 -> SysV AMD64** que preserva los 8 GPR no volatiles de Win64 (incluidos `RDI` y `RSI`) y `XMM6..XMM15`, pasando 6 argumentos enteros en registros (`RDI, RSI, RDX, RCX, R8, R9`) y los siguientes en pila con alineamiento de 16 bytes; y un despachador común **SysV -> Win64** con *shadow space* de 32 bytes y thunks individuales de 16 bytes por slot `JMPREL`. El despachador comun pasa `guest_rsp` (direccion de la ranura de pila del invitado con su return address) como 4.o argumento al callback de slot, para que el puente HLE pueda detener la ejecucion limpiamente al agotar `max_hle_calls`. Incluye `call_sysv_on_stack(sysv_target, args, stack_top)` con thunk propio para invocar codigo SysV (p. ej. `e_entry`) sobre la pila dedicada del invitado. Validado con `allocate_synthetic_sysv_sum8_probe` (`1+2+3+4+5+6+7+8 = 36`). |
| `tls_context.{hpp,cpp}` | `TlsContext` construye el bloque TLS Variante II (x86-64 ELF ABI) alineado a 16 bytes con `[tls_start .. TCB)` para `.tdata`/`.tbss` y el *Thread Control Block* en `TCB` (`fs:[0x00]` auto-puntero, `fs:[0x08]` DTV, `fs:[0x10]` *thread self*, `fs:[0x28]` canario de pila `0x594F5445495F474F`, `fs:[0x30]` `errno`). Poblado directamente desde el segmento `PT_TLS` real de `eboot.bin` (`filesz=92`, `memsz=392`, `align=16`). `resolve_fs_offset` interpreta el desplazamiento con signo (`disp8`/`disp32` como `int8_t`/`int32_t`): los desplazamientos negativos (`fs:[-disp]`) apuntan a `.tdata/.tbss` en `[tls_start .. TCB)` (Variante II) y los positivos al TCB y su reserva (`kTcbReserveBytes=512`), validando ambos contra `[tls_start .. tcb + reserve)`. Autotest `fs:[-0x10]` escribe `0xCAFEBABE11223344` en `-0x10` y lo lee de vuelta con `mov rax, fs:[rbx-0x10]` (`tls_count=1`, `tcb_count=0`). |
| `veh_guard.{hpp,cpp}` | `VehGuard` instala un *Vectored Exception Handler* (`AddVectoredExceptionHandler`) filtrado al hilo propietario (`owner_thread_id_`). Decodifica instrucciones con prefijo `0x64` (`FS:`) que producen `EXCEPTION_ACCESS_VIOLATION` en Windows x64 (`mov reg, fs:[disp]`, `mov fs:[disp], reg`, `cmp`, `xor`), con desplazamiento **con signo** (`disp8`/`disp32` o `moffset` via SIB `0x25`), las emula contra `TlsContext` avanzando `RIP` (`emulado FS:[0x28]=1`), y separa contadores `fs_emulated_tls_count` (negativos) y `fs_emulated_tcb_count` (positivos). Captura `EXCEPTION_ACCESS_VIOLATION`, `EXCEPTION_ILLEGAL_INSTRUCTION`, `EXCEPTION_PRIV_INSTRUCTION`, `EXCEPTION_INT_DIVIDE_BY_ZERO` y `EXCEPTION_STACK_OVERFLOW` registrando codigo, RIP absoluto y relativo a `guest_base`, direccion fallida, 16 bytes exactos en RIP validando legibilidad, bandera `is_syscall` y registros `RAX/RDI/RSI/RDX/RCX/R8/R9/RSP`; recupera al host de forma determinista con `RtlRestoreContext`. **Deteccion de `syscall` (`0F 05`):** en Windows x64 el opcode es valido en user-mode y NO genera excepcion, por lo que `arm_syscall_trap` sobreescribe temporalmente el primer byte con `0xCC` (`INT3`) y el VEH clasifica `EXCEPTION_BREAKPOINT` en direccion registrada como `VehStopReason::Syscall` publicando los bytes originales `0F 05`. Parada controlada por limite HLE via `request_hle_limit_stop` (`RaiseException(0xE0000001)` -> `VehStopReason::HleCallLimit`). |
| `phase4_probes.{hpp,cpp}` | Ejecuta los autotests deterministas de ABI/TLS/VEH al arranque y proporciona la sonda `--boot-probe` sobre `eboot.bin`, incluyendo el salto real controlado a `e_entry`. |

---

## 3. Puente vivo de `715` slots `JMPREL` y resultados de `--boot-probe`

1. **Tabla por slot en `rust/loader/src/memory_map.rs`:** `MappedImage` conserva los `715` descriptores `JmprelSlotInfo` (`slot_index`, `got_vaddr`, `module`, `nid`, `symbol`), los `PT_LOAD` mapeados (`LoadSegmentInfo`), y expone `write_u64_at_vaddr` con cambio temporal de proteccion (`VirtualProtect`) para parchear cada entrada GOT tras mapear los 5 segmentos `PT_LOAD`.
2. **Correccion de permisos por pagina (`memory_map.rs`):** al aplicar `VirtualProtect`, los segmentos que comparten pagina combinan sus flags (`OR`) antes de proteger por rangos contiguos. Sin esto, `PT_LOAD[8]` (`vaddr=0x6fc8d50`, flags `R0W0X0` -> `PAGE_READONLY`) degradaba la pagina `0x6fc8000` compartida con la cola de `PT_LOAD[7]` (`RW`), provocando un AV falso en `0x6fc8b00` al arrancar `e_entry`.
3. **Despacho acotado en `rust/hle/`:** se incorporo `libSceSysmodule` (`g8cM39EUZ6o` -> `sceSysmoduleLoadModule`, `eR2bZFAAU0Q` -> `sceSysmoduleUnloadModule`), elevando el catalogo a **`246` NIDs registrados y `72` handlers implementados** en 6 modulos. `HleDispatcher::dispatch_slot` aplica `max_hle_calls` (`64` en `--boot-probe`) y registra `SlotTraceEntry` detallado (`slot_index`, `module`, `nid`, `symbol_name`, `args6`, `value`, `used_fallback`) en `slot_trace_detailed`, expuesto a C++ via `YoteiSlotTraceEntry`.
4. **Ejecucion real de `build\yotei_vk.exe --boot-probe` (exit code 0, `BOOT PROBE OK`):**
   - `715/715` entradas GOT `JMPREL` parcheadas en vivo con thunks W^X del `AbiTrampolinePool`.
   - `PT_TLS` de `eboot.bin` cargado (`filesz=92`, `memsz=392`, `align=16`, `fs:[0x28]=0x594f5445495f474f`).
   - Invocacion SysV -> Win64 sobre el slot `0` (`libc::bzQExy189ZI#2#x`) bajo `VehGuard` (`ok=si`, retorno `0`) y sobre el slot `35` (`libkernel::sceKernelGetDirectMemorySize`) devolviendo `12,884,901,888` bytes (`12 GiB`).
   - **Bytes reales volcados desde la imagen mapeada:**
     - `DT_INIT (0x10)` 32 B: `55 48 89 e5 41 56 53 48 8d 1d ca 9b de 01 48 3b 1d 53 72 de 01 73 1e 4c 8d 35 ba 9b de 01 eb 09`
     - `e_entry (0x70)` 32 B: `55 48 89 e5 41 57 41 56 53 50 44 8b 37 48 89 f3 4c 8d 7f 08 e8 f7 cb 77 01 48 89 df e8 ff cb 77`
   - **Salto real controlado a `e_entry` (`base + 0x70`):** se construye un bloque `entryParams` alineado a 16 B (`argc=1`, `argv[0]="eboot.bin\0"`, `argv[1]=NULL`, `envp[0]=NULL`, `auxv={0,0}`) y una pila dedicada invitada de `256 KiB` + 1 pagina de guarda `PAGE_NOACCESS`, alineada a 16 B. El thunk `call_sysv_on_stack` entra en `e_entry` con `RDI=&entryParams`, `RSI=0` y `RSP % 16 == 8` (SysV). `max_hle_calls=64`, `VehGuard::reset_report()` y `set_guest_base(base_abs)` antes del salto.
   - **Traza HLE completa en orden:** `41` entradas registradas (`slot`, modulo, NID, nombre o `(fallback)`, `RDI`, `RSI`, valor devuelto). Las primeras: `[0] slot=0 libc::bzQExy189ZI`, `[1] slot=1 libc::8G2LB+A3rzg`, `[4] slot=400 libkernel::1j3S3n-tTW4`, `[25] slot=16 libkernel::F8bUHwAG284 name=scePthreadMutexattrInit`, `[27] slot=18 libkernel::cmo1RIYva9o name=scePthreadMutexInit`, `[28] slot=19 libkernel::smWEktiyyG0 name=scePthreadMutexattrDestroy`; el resto son fallbacks de `libc` sin handler (`tsvEmnenz48`, `3GPpjQdAMTw`, `iF1iQHzxBJU`).
   - **Lecturas `FS:` emuladas:** `0` (`TCB positivos=0`, `PT_TLS negativos=0`) durante el salto a `e_entry` (el autotest previo si valido `fs:[-0x10]` y `fs:[0x28]`).
   - **Punto exacto de detencion:** `motivo=1` (`VehStopReason::Fault`), `code=0xc0000005` (`EXCEPTION_ACCESS_VIOLATION`), `rip_offset=0x167348c` (dentro de `PT_LOAD[0]` RX), direccion fallida `addr=0x0`, `is_syscall=no`.
     - Bytes en RIP (16 B): `48 89 08 48 c7 40 08 00 00 00 00 e8 84 98 10 00` (`mov [rax], rcx; mov qword ptr [rax+8], 0; call ...`).
     - Registros clave: `RAX=0x0`, `RDI=...1990`, `RSI=...3da0`, `RDX=...0010`, `RCX=0x100000001`, `R8=0x7ff6de2c04c0`, `R9=0x4`, `RSP=...0f70`.
     - Causa: `RAX=0` como base de escritura; un fallback HLE sin implementar devolvio `0` y el invitado desreferencia ese puntero.
   - **Diagnostico Fase 5:** resolver el primer fallo en `offset 0x167348c` implementando los fallbacks HLE llamados antes (`70` NIDs pendientes de `libc.prx`), ampliar la cobertura de `libkernel`/`libSceLibcInternal` y anadir emulacion de `syscall` PS5/FreeBSD; despues continuar hasta `DT_INIT` y el mapeo LLE de `libc.prx`.

---

## 4. Diagnostico LLE de `sce_module/libc.prx`

El analizador de solo lectura `diagnose_lle_module_path` (expuesto via `yotei_runtime_diagnose_module`) inspecciono `Data/sce_module/libc.prx` con los siguientes resultados:

- **Estructura ELF/SELF:** `5` segmentos `PT_LOAD`, `e_entry = 0x0`, `PT_TLS` con `filesz = 384`, `memsz = 1128`, `align = 16`.
- **Relocalizaciones (`DT_RELA` = `2,888` + `DT_JMPREL` = `114`):**
  - `R_X86_64_RELATIVE` (`0x08`): `2,882` (soportada).
  - `R_X86_64_GLOB_DAT` (`0x06`): `3` (soportada).
  - `R_X86_64_DTPMOD64` (`0x10`): `3` (relocalizacion TLS dinamica de modulo; pendiente para carga LLE).
  - Otros tipos: `0`.
- **Imports NID (`116` simbolos indefinidos en `3` librerias: `libkernel`, `libSceLibcInternal`, `libSceSysmodule`):**
  - **`46` conocidos** en las tablas HLE actuales (`32` con handler especifico implementado).
  - **`70` sin cobertura HLE todavia** (principalmente funciones internas de `libSceLibcInternal` y primitivas de sincronizacion/memoria de `libkernel`).
- **Conclusion tecnica para Fase 5:** antes de cargar `libc.prx` en modo LLE o avanzar desde `e_entry` mas alla de `offset 0x167348c`, es necesario implementar la relocalizacion `R_X86_64_DTPMOD64` en el mapeador, cubrir los NIDs faltantes de `libkernel` y `libSceLibcInternal`, y emular los `syscall` PS5/FreeBSD.

---

## 5. Verificacion ejecutada

- `cargo test --workspace`: **32 tests pasando** (`15` loader, `8` shader-lifter, `4` hle, `5` ffi) + `0` doc-tests.
- `scripts\build.cmd --run`: compilacion limpia sin warnings, autotests `ABI` (`sum8=36`, `slot_thunk=3000210`), `FS:[-0x10]` (`tls_count=1`, `tcb_count=0`, `0xcafebabe11223344`), `VEH syscall 0F 05` y `VEH FS:[0x28]`/AV OK, `3` frames Vulkan 1.3 Dynamic Rendering + RDNA2 draw, `Validation: ON` con **0 warnings/errores**, `pipelines.vkcache` (`22,088` B) en `H:\...\_yotei_vk_cache\runtime\`, `SMOKE TEST OK`, exit code `0`.
- `build\yotei_vk.exe --boot-probe`: salto real a `e_entry`, `41` llamadas HLE en traza, `0` emulaciones `FS:` durante el salto, parada forense recuperada en `offset 0x167348c`, `BOOT PROBE OK`, exit code `0`.
