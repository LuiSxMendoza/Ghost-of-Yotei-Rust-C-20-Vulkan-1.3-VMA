# BLOQUEOS_SUPERADOS — historial acumulativo (append-only)

> **Regla de oro:** este archivo es **estrictamente acumulativo**. Solo se **añaden entradas al final**. **Nunca** se borra nada ni se reescriben registros pasados. Si una entrada antigua necesita aclaración, se añade una entrada nueva que la referencie.
>
> Para entradas antiguas, usar **búsqueda por texto** (p. ej. `[BLK-00N]`, `futex`, `NID`) en lugar de volcar el archivo entero, para no saturar el contexto.

## Índice resumido

| ID | Fecha | Categoría | Título | Commit |
| --- | --- | --- | --- | --- |
| [BLK-001](#blk-001) | 2026-12-14 | Build/Link (Windows SDK 10.0.26100 + Rust std) | Símbolos futex `__imp_WaitOnAddress` sin resolver al enlazar `yotei_core.lib` | `2e38b15` |
| [BLK-002](#blk-002) | 2026-12-14 | Build/Script (`cmd.exe` `shift` + `%~dp0`) | Ruta raíz truncada al ejecutar `scripts\build.cmd --run` | `917a705` |
| [BLK-003] | 2026-12-14 | Loader/ELF (`PT_SCE_PROC_PARAM`, endianness) | SDK leído como `0x05000000` en vez de `5` | (Fase 1) |

---

## Entradas

### [BLK-001] Símbolos futex `__imp_WaitOnAddress` sin resolver al enlazar `yotei_core.lib`

- **ID:** `BLK-001`
- **Fecha:** 2026-12-14
- **Categoría:** Build/Link (Windows SDK 10.0.26100 + Rust std)
- **Commit:** `2e38b15`
- **Síntoma:** símbolos externos sin resolver `__imp_WaitOnAddress`, `__imp_WakeByAddressSingle` y `__imp_WakeByAddressAll` al enlazar `yotei_core.lib` con MSVC.
- **Causa raíz:** Windows SDK 10.0.26100 no expone esos símbolos en `kernel32.lib`/`ntdll.lib` de la forma esperada por Rust std.
- **Solución:** agregado `cpp/futex_shim.cpp` delegando a `RtlWaitOnAddress`, `RtlWakeAddressSingle` y `RtlWakeAddressAll` de `ntdll`.
- **Archivos afectados:** `cpp/futex_shim.cpp`, `CMakeLists.txt` (enlace de `ntdll` al final).
- **Verificación:** `scripts\build.cmd --run` enlaza y el smoke test termina con `SMOKE TEST OK` y código 0.

### [BLK-002] Ruta raíz truncada al ejecutar `scripts\build.cmd --run`

- **ID:** `BLK-002`
- **Fecha:** 2026-12-14
- **Categoría:** Build/Script (`cmd.exe` `shift` + `%~dp0`)
- **Commit:** `917a705`
- **Síntoma:** al ejecutar `scripts\build.cmd --run`, CMake recibía la ruta fuente truncada en el primer espacio (`"C:/Desarrollo con IA"`) y fallaba con `does not appear to contain CMakeLists.txt`.
- **Causa raíz:** en `cmd.exe`, `shift` también desplaza `%0`; el script calculaba `ROOT` con `%~dp0` después de parsear argumentos, por lo que con `--run` `%0` ya no apuntaba al script.
- **Solución:** capturar `ROOT` con `%~dp0..` antes de iniciar el parseo de argumentos (y antes de cualquier `shift`); `scripts/build.cmd` se guarda con CRLF.
- **Archivos afectados:** `scripts/build.cmd`.
- **Verificación:** `scripts\build.cmd --run` con compilación limpia desde cero, 10 tests en verde, `SMOKE TEST OK`, exit code 0 y 0 warnings de validación.

### [BLK-003] SDK version leída como `0x05000000` en vez de `5` (endianness del campo)

- **ID:** `BLK-003`
- **Fecha:** 2026-12-14
- **Categoría:** Loader/ELF (PT_SCE_PROC_PARAM)
- **Commit:** (Fase 1, pendiente de commit local)
- **Síntoma:** el test de integración condicional esperaba `sdk_version == 0x05000000` porque la inspección Python inicial mostraba el u32 como `0x05000000` (leído en BE por error de formato), pero el parser Rust devolvía `5` y la aserción fallaba.
- **Causa raíz:** los bytes reales del campo son `05 00 00 00` (LE) → u32 = `5`. La lectura inicial en Python con formato incorrecto invirtió el orden.
- **Solución:** corregir la aserción y el test sintético a `5` (`0x00000005`), documentando que el SDK real de `eboot.bin` es 5 (en `param.json` venía 0) y el de los PRX es 3.
- **Archivos afectados:** `rust/loader/src/lib.rs`, `rust/loader/src/elf64.rs`.
- **Verificación:** `cargo test --workspace` en verde (20 tests) y smoke test con `sdk_version (PT_SCE_PROC_PARAM): 0x5`, exit 0, 0 warnings VK_LAYER.
