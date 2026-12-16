# Informe Técnico — Fase 5: Cobertura HLE real, `R_X86_64_DTPMOD64`, DTV multimódulo, LLE `libc.prx` y despachador `sysvec`

> **Fecha:** 2026-12-16 · **Rama:** `master` · **Política de juego:** solo lectura estricta sobre `H:\PC Ports Rooms\PS5\Ghost of Yotei\Data\` (`SHA-256.txt` y `.pkg` intactos).

---

## 1. Resumen ejecutivo

La Fase 5 supera la parada de Fase 4 en `rip_offset=0x167348c` (`mov [rax], rcx` con `RAX=0x0` tras 41 llamadas HLE) y habilita la ejecución controlada de `eboot.bin` tanto en modo **HLE** (`--boot-probe`) como en modo híbrido **LLE** cargando y enlazando el módulo real `sce_module/libc.prx` (`--boot-probe --lle-libc`):

- **Cobertura HLE ampliada (`rust/hle/`):** de `246` NIDs (`72` handlers) en Fase 4 a **`641` NIDs registrados (`442` handlers implementados)** en 8 módulos (`libSceAgc`, `libSceAgcDriver`, `libScePsml`, `libSceVideoOut`, `libkernel`, `libSceSysmodule`, `libc`/`libSceLibcInternal`, `libSceLibcInternalExt`). Los `116` imports de `sce_module/libc.prx` quedan cubiertos al **100% (`116/116` conocidos, `84` implementados, `0` sin HLE)**.
- **Asignador de memoria invitada (`GuestAllocator`):** heap real respaldado por `VirtualAlloc` (arenas de `4 MiB`, mapeos dedicados/fijos `sceKernelBatchMap`, página de globals `errno`/`SceProcParam`/`_sceLibcParam`/`stdin..stderr` y liberación RAII `Drop`).
- **`R_X86_64_DTPMOD64` y DTV multimódulo:** el loader soporta `module_id` (`eboot.bin = 1`, `libc.prx = 2`), aplica las `3` relocalizaciones `R_X86_64_DTPMOD64` de `libc.prx` (`0x1921e0`, `0x192220`, `0x192230`) y `TlsContext` gestiona la tabla DTV en `fs:[0x08]` (`dtv[0]=generación`, `dtv[1]=eboot PT_TLS 392 B`, `dtv[2]=libc.prx PT_TLS 1128 B`), sincronizada con `__tls_get_addr` (`libkernel::vNe1w4diLCs`).
- **Carga y enlace LLE de `sce_module/libc.prx`:** `2.882` `R_X86_64_RELATIVE`, `3` `GLOB_DAT`, `3` `DTPMOD64`, `2.949` exports indexados en `DT_SYMTAB`, `134` entradas GOT `JMPREL` y `123` relocalizaciones de datos de `eboot.bin` enlazadas directamente al código nativo de `libc.prx` (`0` faltantes), más un segundo `AbiTrampolinePool` W^X para los `114` slots `JMPREL` propios de `libc.prx`.
- **Despachador `sysvec` PS5/FreeBSD (`cpp/abi-sys/sysvec.{hpp,cpp}`):** intercepta `syscall` (`0F 05`) mediante trampas `INT3` en `VehGuard` (`36/36` armadas en `eboot.bin` y `4/4` en `libc.prx`) y emula `getpid (20)`, `munmap (73)`, `mprotect (74)`, `sysarch (165)`, `clock_gettime (232)`, `issetugid (253)`, `sigprocmask (340)`, `thr_self (432)` y `mmap (477)`.
- **Avance de arranque verificado:** ambos modos (`--boot-probe` y `--boot-probe --lle-libc`) completan limpiamente el límite por defecto de **`1.024` llamadas** sin ningún fallo ni bucle (`HleCallLimit`, exit code `0`). Con `--max-hle-calls 8192`, ambos modos convergen en la nueva frontera de Fase 6 en **`rip_offset=0x16cbf19`** (superando en miles de llamadas y 8 accesos `FS:` emulados la parada anterior de `0x167348c`).

---

## 2. Arquitectura implementada en Fase 5

### 2.1 Cobertura HLE y `GuestAllocator` (`rust/hle/`)

| Módulo | NIDs registrados | Destacados de Fase 5 |
| --- | ---: | --- |
| `libc` + alias `libSceLibcInternal` | 138 (×2) | `malloc`/`calloc`/`realloc`/`free`/`memalign`/`posix_memalign`, `sceLibcMspaceCreate`/`Memalign`/`Malloc`/`Calloc`/`Realloc`/`Free`, `memcpy`/`memmove`/`memset`/`memcmp`/`strlen`/`strcmp`/`strncmp`/`strcpy`/`strncpy`/`snprintf`, `__cxa_guard_acquire`/`release`/`abort`, `__cxa_atexit`/`atexit`, `_init_env`, `_sceLibcParam`, matemática y stdio base. |
| `libkernel` | 192 | `sceKernelGetDirectMemorySize`, `sceKernelAllocateDirectMemory`, `sceKernelConfiguredFlexibleMemorySize`, `sceKernelBatchMap`/`2`, `sceKernelMap*FlexibleMemory`/`DirectMemory`, `sceKernelIsAddressSanitizerEnabled`, `sceKernelGetProcParam`, `__error`, `__tls_get_addr` (`vNe1w4diLCs`), relojes (`sceKernelGetTscFrequency`, `clock_gettime`, `gettimeofday`), y primitivas `scePthread*`/`pthread_*` respaldadas por objetos de 128 B en `GuestAllocator`. |
| `libSceLibcInternalExt` | 6 | Integración de inicialización/heap extendido de `libc.prx`. |
| `libSceSysmodule` | 4 | Carga y consulta de estado de módulos de sistema. |
| `libSceAgc` / `AgcDriver` / `Psml` / `VideoOut` | 135 | Mantenidos de Fases 2-4 sin regresiones. |

### 2.2 Loader multimódulo, `R_X86_64_DTPMOD64` y enlace LLE (`rust/loader/src/memory_map.rs`)

- Cada imagen mapeada recibe un `module_id` (`1` para `eboot.bin`, `2` para `sce_module/libc.prx`).
- `R_X86_64_DTPMOD64` (`tipo 16`) escribe `module_id` (64 bits) en el slot GOT/datos; `R_X86_64_DTPOFF64` (`tipo 17`) escribe `st_value + addend`.
- Los símbolos definidos (`st_shndx != 0 && st_value != 0`) de `DT_SYMTAB` se indexan por NID normalizado (11 caracteres base64 URL) y se enlazan hacia las entradas `JMPREL` y relocalizaciones de datos (`R_X86_64_64` / `R_X86_64_GLOB_DAT`) de `eboot.bin` mediante `bind_imports_from_module("libc", &libc)`.
- Los slots `JMPREL` de `eboot.bin` ya enlazados directamente a `libc.prx` (`134/715`) se marcan (`yotei_runtime_is_slot_lle_linked`) para no ser sobrescritos por thunks HLE.

### 2.3 DTV multimódulo (`TlsContext`) y tabla `sysvec` (`VehGuard`)

- `TlsContext` mantiene `fs:[0x08] -> DTV` con capacidad para hasta 31 módulos (`kDtvReserveBytes = 256`): `dtv[0]` almacena la generación, `dtv[1]` apunta al `PT_TLS` de `eboot.bin` (`392 B`) y `add_tls_module(2, ...)` reserva y puebla `dtv[2]` con el `PT_TLS` real de `libc.prx` (`filesz=384 B`, `memsz=1.128 B`, `align=16`).
- `VehGuard` integra:
  - Callback configurable `SyscallDispatchFn` (`dispatch_ps5_sysvec`): sobre una trampa `INT3` armada en un `0F 05`, traduce los argumentos FreeBSD amd64 (`RAX`, `RDI`, `RSI`, `RDX`, `R10`, `R8`, `R9`), escribe `RAX` y el bit `CF` de `EFlags`, avanza `RIP += 2` y reanuda.
  - Restauración limpia de los bytes `0F 05` en `uninstall()`.
  - Paginado bajo demanda seguro (`demand_commits`) para regiones `MEM_RESERVE` privadas `PAGE_READWRITE` creadas por `sceKernelBatchMap` (p. ej. el rango DirectMemory en `0x10_0000_0000`).

---

## 3. Resultados comparativos de `--boot-probe` (HLE vs LLE `libc.prx`)

| Métrica | Fase 4 (`--boot-probe`) | Fase 5 (`--boot-probe`, 1024) | Fase 5 (`--boot-probe --lle-libc`, 1024) | Fase 5 extendido (`--max-hle-calls 8192`, HLE / LLE) |
| --- | --- | --- | --- | --- |
| Código de salida | `0` (`BOOT PROBE OK`) | `0` (`BOOT PROBE OK`) | `0` (`BOOT PROBE OK`) | `0` (`BOOT PROBE OK`) |
| GOT `eboot.bin` | 715 HLE | 715 HLE | 581 HLE + 134 LLE (`libc.prx`) | 715 HLE / 581 HLE + 134 LLE |
| GOT `libc.prx` | N/A | N/A | 114/114 HLE W^X | N/A / 114/114 HLE W^X |
| Trampas `0F 05` | 0 (solo autotest) | 36/36 (`eboot.bin`) | 36/36 + 4/4 (`libc.prx`) | 36/36 (+ 4/4 en LLE) |
| Llamadas HLE trazadas | 41 | **1.024** (0 fallos, 0 bucles) | **1.024** (0 fallos, 0 bucles) | >1.024 (llega a nueva frontera) |
| `GuestAllocator` | N/A | 466 allocs / 23 frees / 72,7 MiB | 59 allocs / 26 frees / 67,1 MiB (heap real en mspace LLE `0x10_0000_0000`) | HLE: 1.371 allocs (89,9 MiB) · LLE: 147 allocs (67,1 MiB) |
| Accesos `FS:` emulados | 0 | 0 | 0 | **8** (TCB positivos) en ambos modos |
| Motivo de parada | AV nulo (`0x0`) | `HleCallLimit` (`1024`) | `HleCallLimit` (`1024`) | AV controlado en nueva frontera (`0x38`) |
| Punto de parada (`RIP`) | `offset 0x167348c` | `offset 0x169062e` | `offset_libc 0x70fe` (dentro de `libc.prx`) | **`offset 0x16cbf19`** (idéntico en HLE y LLE) |

### Nueva frontera para Fase 6 (`rip_offset=0x16cbf19`)

Tanto el modo HLE puro como el modo LLE con `libc.prx` nativo convergen en el mismo punto tras completar la inicialización temprana de constructores estáticos y `mspace`:

- **Offset:** `0x16cbf19` (`PT_LOAD[0]` RX de `eboot.bin`).
- **Bytes en RIP:** `8b 48 38 48 85 c9 74 3a 48 8d 34 8d 00 00 00 00` (`mov ecx, dword ptr [rax + 0x38]; test rcx, rcx; je +0x3a`).
- **Registros:** `RAX=0x0`, `RDI=0xd`, `RSI=0xd`, `RDX=0x4`, `addr=0x38`.
- **Interpretación:** el constructor estático avanzado consulta una tabla/objeto de subsistema aún devuelto como `0` por un stub `libkernel`/`libSce*` (p. ej. el NID pendiente `libkernel::tU5e3f9gSiU` o una consulta de memoria/entorno posterior). Resolver ese punto constituye el objetivo directo de Fase 6.

---

## 4. Verificación ejecutada

- `cargo test --workspace`: **37/37 tests en verde** (`16` en `yotei-loader`, `8` en `yotei-shader-lifter`, `6` en `yotei-hle`, `7` en `yotei-ffi`).
- `scripts\build.cmd --run` (con `VK_LOADER_LAYERS_DISABLE=VK_LAYER_RTSS`): compilación limpia, autotests C++ (`ABI`, `FS:[-0x10]`, `VEH syscall`, `TLS`, `VEH AV`, `DTV multimodulo`, `SYSVEC`), 3 frames Vulkan 1.3 con dibujo RDNA2, **0 warnings/errores de `VK_LAYER_KHRONOS_validation`**, `SMOKE TEST OK`, exit code `0`.
- `build\yotei_vk.exe --boot-probe`: `BOOT PROBE OK`, exit code `0`.
- `build\yotei_vk.exe --boot-probe --lle-libc`: `BOOT PROBE OK`, exit code `0`.
