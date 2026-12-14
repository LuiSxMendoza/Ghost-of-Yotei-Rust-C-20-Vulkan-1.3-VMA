# BLOQUEOS_SUPERADOS — historial acumulativo (append-only)

> **Regla de oro:** este archivo es **estrictamente acumulativo**. Solo se **añaden entradas al final**. **Nunca** se borra nada ni se reescriben registros pasados. Si una entrada antigua necesita aclaración, se añade una entrada nueva que la referencie.
>
> Para entradas antiguas, usar **búsqueda por texto** (p. ej. `[BLK-00N]`, `futex`, `NID`) en lugar de volcar el archivo entero, para no saturar el contexto.

## Índice resumido

| ID | Fecha | Categoría | Título | Commit |
| --- | --- | --- | --- | --- |
| [BLK-001](#blk-001) | 2026-12-14 | Build/Link (Windows SDK 10.0.26100 + Rust std) | Símbolos futex `__imp_WaitOnAddress` sin resolver al enlazar `yotei_core.lib` | `2e38b15` |
| [BLK-002](#blk-002) | 2026-12-14 | Build/Script (`cmd.exe` `shift` + `%~dp0`) | Ruta raíz truncada al ejecutar `scripts\build.cmd --run` | `917a705` |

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
