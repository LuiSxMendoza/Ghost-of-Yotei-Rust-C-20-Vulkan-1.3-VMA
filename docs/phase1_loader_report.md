# Fase 1 — Parser SELF/ELF64 + tabla dinámica SCE/NID

> Fecha: 2026-12-14 · Ruta inspeccionada (solo lectura): `H:\PC Ports Rooms\PS5\Ghost of Yotei\Data`
> Evidencia: smoke test de `build\yotei_vk.exe` con salida real FFI (exit 0, 0 warnings `VK_LAYER_KHRONOS_validation`).
> Alcance: parser de solo lectura en `rust/loader`, resumen plano `YoteiImageSummary` por FFI, sincronización HLE y bloque de salida en `cpp/main.cpp`. **Nunca se escribió nada dentro del árbol del juego.**

## 1. Formato SELF real (decodificado)

Cabecera: magic `0x4F153D1D` en `eboot.bin`/`libc.prx`, `0x5414F5EE` en los 3 `.sprx` de fakelib. `header_size=0x0560`, `meta_size=0x0510`, `num_entries=12`, `flags=0x22` (eboot/libc) / `0x32` (sprx). Los `p_offset` del ELF son **lógicos**: el contenido real vive en las entradas SELF de datos (bit `0x800`); entradas pares son bloques de ceros de metadatos. En los 5 archivos `filesz == memsz` en las 12 entradas (sin compresión aparente). El ELF64 empieza en `0x20 + 12*0x20 = 0x1A0`.

### Tabla de 12 entradas SELF de `eboot.bin`

| # | flags | offset | filesz/memsz | Tipo |
| ---: | --- | ---: | ---: | --- |
| 0 | `0x00110004` | `0xA70` | `0xBC00` | metadatos (ceros) |
| 1 | `0x00002804` | `0xC670` | `0x177F97C` | **datos** → PT_LOAD[0] |
| 2 | `0x00310004` | `0x178BFF0` | `0x2440` | metadatos (ceros) |
| 3 | `0x00102804` | `0x178E430` | `0x487820` | **datos** → PT_LOAD[1] |
| 4 | `0x00510004` | `0x1C15C50` | `0xF20` | metadatos (ceros) |
| 5 | `0x00302804` | `0x1C16B70` | `0x1E1C48` | **datos** → PT_LOAD[3] |
| 6 | `0x00710004` | `0x1DF87C0` | `0x1560` | metadatos (ceros) |
| 7 | `0x00702804` | `0x1DF9D20` | `0x2A8960` | **datos** → PT_LOAD[7] |
| 8 | `0x00910004` | `0x20A2680` | `0x26E0` | metadatos (ceros) |
| 9 | `0x00802804` | `0x20A4D60` | `0x4DB518` | **datos** → PT_LOAD[8] |
| 10 | `0x00B10004` | `0x2580280` | `0x20` | metadatos (ceros) |
| 11 | `0x00B02804` | `0x25802A0` | `0x34` | **datos** (segmento extra) |

Estado/banderas: bit `0x800` = bloque de datos real; bit `0x2000` presente solo en bloques de datos; bit `0x4` presente en todas. Tamaño declarado en cabecera `0x025802E0` (39.327.456) vs real `0x02581776` (39.327.606): diferencia de 150 bytes de pie (metadatos/garbage final), sin impacto en el parseo.

## 2. ELF64 embebido y mapa completo de Program Headers

`e_ident=7F 45 4C 46 02 01 01 09`, `e_type=0xFE10` (ET_SCE_EXEC), `e_machine=0x3E`, `e_entry=0x70`, `e_phoff=0x40`, `e_phentsize=56`, `e_phnum=14`. Sin secciones (`e_shnum=0`).

| PH | Tipo | flags | p_offset (lógico) | vaddr | filesz | memsz | align |
| ---: | --- | --- | ---: | ---: | ---: | ---: | ---: |
| 0 | PT_LOAD | 1 (X) | `0x4000` | `0x0` | `0x177F97C` | `0x177F97C` | `0x4000` |
| 1 | PT_LOAD | 4 (R) | `0x1784000` | `0x1780000` | `0x487820` | `0x487820` | `0x4000` |
| 2 | PT_GNU_EH_FRAME | 4 (R) | `0x1784000` | `0x1780000` | `0x69024` | `0x69024` | 4 |
| 3 | PT_LOAD | 6 (RW) | `0x1C0C000` | `0x1C08000` | `0x1E1C48` | `0x1E4000` | `0x4000` |
| 4 | PT_GNU_RELRO | 4 (R) | `0x1C0C000` | `0x1C08000` | `0x1E1C48` | `0x1E4000` | 1 |
| 5 | PT_TLS | 4 (R) | `0x1C0C000` | `0x1C08000` | `0x5C` | `0x188` | `0x10` |
| 6 | PT_SCE_PROC_PARAM | 4 (R) | `0x1DEDBE8` | `0x1DE9BE8` | `0x60` | `0x60` | 8 |
| 7 | PT_LOAD | 6 (RW) | `0x1DF0000` | `0x1DEC000` | `0x2A8960` | `0x51DCD45` | `0x4000` |
| 8 | PT_LOAD | 0 | `0x2098D50` | `0x6FC8D50` | `0x4DB518` | `0x4DB518` | `0x4000` |
| 9 | PT_NOTE | 0 | `0x2573350` | `0x74A3350` | `0x24` | `0x24` | 4 |
| 10 | PT_DYNAMIC | 6 (RW) | `0x2573378` | `0x74A3378` | `0xEF0` | `0xEF0` | 8 |
| 11 | `0x6FFFFF00` | 0 | `0x2574270` | `0x0` | `0x34` | `0x0` | `0x10` |
| 12 | `0x6FFFFF01` | 0 | `0x25742A4` | `0x0` | `0x1496` | `0x1496` | 1 |
| 13 | PT_NOTE | 0 | `0x257573C` | `0x0` | `0x48` | `0x0` | 4 |

Layout virtual: base `0x0`, fin `0x74A4268` (fin de PH8) → **span total 122.307.176 bytes (`0x74A4268`)**, alineado a 4 KiB `0x74A5000`, a 16 KiB `0x74A8000`. PT_LOAD[7] tiene BSS enorme (`memsz 0x51DCD45` ≈ 84 MB, con solo `0x2A8960` en archivo); PH8 (flags 0) contiene STRTAB/SYMTAB/RELA/JMPREL/HASH y PT_DYNAMIC.

### PT_SCE_PROC_PARAM (en plano, vía PT_LOAD[3]/E7)

`u64[0]=0x60` (tamaño), `u32@+0x08=0x4942524F` ("ORBI"), `u32@+0x0C=5` (**entry_count**), `u32@+0x10=0x09040001` (**sdk_version real = SDK 9.04**; en `param.json` venía 0), `u32@+0x14=0x04000031`, `u32@+0x58=1`, resto 0. En los PRX es de `0x20` bytes con entry_count `3`, mismo sdk_version `0x09040001` y magic distinto (`0x3C13F4BF`).

## 3. PT_DYNAMIC SCA — codificación y conteos exactos

239 entradas × 16 B (`tag u64, val u64`). Tags estándar: `DT_NEEDED`×50, `DT_PLTRELSZ=0x4308`, `DT_PLTGOT=0x1DE7280`, `DT_HASH=0x74A1CB8`, `DT_STRTAB=0x6FC8D50` (sz `0x34DA`), `DT_SYMTAB=0x6FCC230` (ent 24), `DT_RELA=0x6FD48E8` (sz `0x4CD3D0`, ent 24), `DT_RELAENT=0x18`, `DT_STRSZ`, `DT_SYMENT=0x18`, `DT_INIT=0x10`, `DT_FINI=0x177F930`, `DT_PLTREL=DT_RELA`, `DT_JMPREL=0x6FD05E0` (sz `0x4308`), `DT_PREINIT_ARRAY=0x1DE9BE8`, `DT_RELACOUNT(0x6FFFFFF9)=209.666`.

Tags SCE (offset en STRTAB en bits bajos; campo alto `id<<16 | attr`):
- `DT_SCE_IMPORT_LIB (0x61000045)` ×50: ids 1..50, attr `0x0101`. Nombres: `libSceAcm`, `libSceAgc`, `libSceAgcDriver`, `libSceAjm`, …, `libSceVideoOut`, `libSceVoiceQoS`, `libSceWebBrowserDialog`, `libc`, `libSceAmpr`.
- `DT_SCE_EXPORT_LIB (0x61000049)` ×56: ids 0..55, attr `0x0001` (incluye `libSceAudioOut2`, `libSceCoredump`, etc.).
- `DT_SCE_MODULE_INFO (0x61000019)` ×56: valor `idx<<48 | 9` (idx 0..55).
- `0x61000041` = fingerprint `"d:/projects/g2/code/bin/ne_ps5_ship.elf"`; `0x61000043` = nombre propio `"ne_ps5_ship"`; `0x6100003D=0x1698`, `0x6100003F=0x43B0` (tamaños de datos SCE).

DT_NEEDED (50): `libSceAcm.prx … libSceAmpr.prx` (mismos nombres que import libs + `.prx`).

### Símbolos, RELA y JMPREL

HASH: `nbucket=nchain=722` → 722 símbolos (24 B). Todos `shndx=0`: **721 indefinidos (imports) + 1 nulo**. `st_info`: `0x12`×717, `0x11`×4, `0x0`×1.
Nombres NID: `<11 chars base64>#<X>#<Y>` (ej. `bzQExy189ZI#2#x`). `X` = índice base64 en la tabla de export libs (p. ej. `2` → export idx 54 = `libc`).
**RELA: 209.790** (`0x4CD3D0/24`): tipo 8 RELATIVE ×209.666, tipo 1 ×121, tipo 6 GLOB_DAT ×3. sym idx 0..660.
**JMPREL: 715** (`0x4308/24`), todos tipo 7 `R_X86_64_JUMP_SLOT`, sym 1..721, addend 0.

### Top 20 librerías por símbolos importados (atribución por sufijo `#X#Y`)

| # | Librería | Imports (símbolos) | JMPREL |
| ---: | --- | ---: | ---: |
| 1 | `libc` | 138 | 134 |
| 2 | `libkernel` | 109 | 107 |
| 3 | `libSceAgc` | 71 | 71 |
| 4 | `libSceAmpr` | 60 | 60 |
| 5 | `libSceNet` | 25 | 25 |
| 6 | `libSceNpWebApi2` | 22 | 22 |
| 7 | `libSceAudioOut2` | 18 | 18 |
| 8 | `libSceAjm` | 17 | 17 |
| 9 | `libSceHttp` | 16 | 16 |
| 10 | `libSceVideoOut` | 15 | 15 |
| 11 | `libSceNpManager` | 15 | 15 |
| 12 | `libSceSaveData_native` | 14 | 14 |
| 13 | `libScePsml` | 13 | 13 |
| 14 | `libSceNpUniversalDataSystem` | 12 | 12 |
| 15 | `libSceVoiceQoS` | 12 | 12 |
| 16 | `libSceSystemService` | 11 | 11 |
| 17 | `libScePad` | 11 | 11 |
| 18 | `libSceNpSessionSignaling` | 10 | 10 |
| 19 | `libSceVideodec2` | 9 | 9 |
| 20 | `libScePlayGo` | 9 | 9 |

Suma Top-20: 586 de 721 imports (81%). Los 4 pases por llamadas concentran libc+kernel+Agc+Ampr = 378 (52%).

## 4. Análisis de los 4 módulos locales

Patrón común: SELF (12 entradas alternas, ELF en `0x1A0`, `e_type=0xFE18`, 14 PH, sin secciones). El sufijo de símbolo `#<b64>#<b64>` usa el primer carácter como índice base64 en la tabla **de export libs del propio archivo**: en `libc.prx` el índice 3 (`D`) = propio `libc` (2.948 símbolos definidos); en `libSceAgc.sprx` el índice 6 (`G`) = propio `libSceAgc` (249 definidos). Esto permite atribuir exports e imports sin heurística ambigua.

### `sce_module/libc.prx` — 1.882.570 B

5 PT_LOAD (vaddr `0, 0x118000, 0x18C000, 0x194000, 0x19CF40`). PT_TLS fs `0x180` ms `0x468`. PT_SCE_PROC_PARAM `0x61000002` 0x20 B (SDK 3). PT_DYNAMIC 43 entradas. NEEDED/import_lib (3): `libkernel`, `libSceLibcInternal`, `libSceSysmodule`. Export_lib (3): `libkernel`, `libSceLibcInternalExt`, `libSceSysmodule`. Nombre propio `"libc"`, build `W:/Build/J03547016/sys/internal/usermode/src/libc/Prospero_Release/libc.prx`.
SYMTAB 3067 (HASH 3067): **117 indefinidos, 2950 definidos**; info `0x12`×1629, `0x11`×422, `0x22`×652, `0x21`×359. JMPREL 114. RELA 2888 (tipo 8×2882, 0x10×3, 6×3). Tags extra `0x61000017`×2, `0x61000047`×2.

### `fakelib/libSceAgc.sprx` — 326.617 B

5 PT_LOAD (vaddr `0, 0x18000, 0x28000, 0x2C000, 0x461A0`). PT_TLS vacío. PT_DYNAMIC 53. NEEDED/import_lib/export_lib (6): `libSceAgcDriver`, `libSceSysmodule`, `libSceRegMgr`, `libSceLibcInternal`, `libkernel`, `libSceShaderTranscode_minimal`. Nombre `"libSceAgc"`.
SYMTAB 347: **90 indefinidos, 257 definidos**. JMPREL 95. RELA 1777 (8×1774, 6×2, 1×1).

### `fakelib/libSceAgcDriver.sprx` — 122.383 B

5 PT_LOAD (vaddr `0, 0xC000, 0x14000, 0x18000, 0x230A0`). PT_TLS vacío. PT_DYNAMIC 61. NEEDED/import_lib (6): `libSceVideoOut`, `libSceSysmodule`, `libSceRegMgr`, `libSceDbgThreadSanitizer`, `libSceLibcInternal`, `libkernel`. Nombre `"libSceAgcDriver"`.
SYMTAB 232: **54 indefinidos, 178 definidos**. JMPREL 51. RELA 25 (8×19, 6×5, 1×1).

### `fakelib/libScePsml.sprx` — 1.524.286 B

5 PT_LOAD (vaddr `0, 0x5C000, 0xF0000, 0xF4000, 0x16EF10`). PT_TLS vacío. PT_DYNAMIC 72. NEEDED/import_lib/export_lib (8): `libSceAgc`, `libSceAgcDriver`, `libSceVideoOut`, `libSceSysmodule`, `libSceDeci5`, `libSceLibcInternal`, `libkernel`, `libSceRegMgr`. Nombre `"libScePsml"`.
SYMTAB 382: **313 indefinidos, 69 definidos**. JMPREL 328. RELA 120 (8×101, 6×10, 1×9).

## 5. Veredicto LLE de `sce_module/libc.prx`

**Viable como candidato LLE de Fase 4, con reserva.** Pros: 2.950 funciones definidas legibles en plano (sin cifrado evidente; bloques de datos reales en claro), solo 117 imports de 3 módulos (`libkernel` 109 símbolos vía sufijo `A`, `libSceLibcInternalExt` 6, `libSceSysmodule` 1) y 114 JMPREL. Contras que bloquean LLE inmediata: hay que aplicar 2.888 RELA (RELATIVE/GLOB_DAT) sobre una imagen mapeada, resolver el ABI SysV↔Win64 (registros, stack, shadow space) y proveer los 117 imports de kernel/libc-internal/sysmodule en HLE. El coste/beneficio mejora mucho si primero se completan stubs HLE de `libkernel` (el 93% de sus imports) y solo después se intenta cargar `libc.prx` tal cual. **No recomendado como primer paso de Fase 2**; sí como objetivo medible de Fase 4.

## 6. Funciones de `libSceAgc` / `libScePsml` a atacar primero en Fase 2

Por volumen de uso desde `eboot.bin` y por dependencia estructural:
1. **`libSceAgc` (71 imports, 71 JMPREL)** — inicialización de contexto GPU y gestión de memoria: es el tercer módulo más importado tras libc/libkernel y el primero gráfico real. Atacar primero sus funciones de creación/destrucción de contexto, asignación de memoria GPU y colas de comandos: desbloquea cualquier ruta de render aunque el resto siga en stub.
2. **`libScePsml` (13 imports en eboot, pero 328 JMPREL internos)** — capa de presentación/display sobre Agc/AgcDriver/VideoOut. Tiene 313 imports propios (el 82% de su tabla): es un *shadower* fino. Conviene atacar después de Agc, mapeando presentación/memoria/errores.
3. **`libSceAgcDriver` (54 imports propios, 51 JMPREL)** — driver bajo nivel: solo tras tener Agc, porque Agc lo importa directamente.

Secuencia propuesta Fase 2: stubs HLE con firma real para Agc (contexto+memoria) → AgcDriver (presentación) → Psml (display) → Ampr/audio y resto del Top-20 por volumen.

## 7. Verificación

- `cargo test --workspace`: **20 tests, todos ok** (ffi 3, hle 3, loader 12, shader-lifter 2). Incluye test de integración condicional contra la carpeta real (se omite limpio si no existe).
- `scripts\build.cmd --run`: compilación limpia, exit code 0, **0 warnings** de `VK_LAYER_KHRONOS_validation`, `SMOKE TEST OK`.
- Salida del resumen real: `is_self: yes (12)`, `PT_LOAD: 5`, `virtual_span: 122307176`, `e_entry: 0x70`, `PT_TLS: 392`, `PT_DYNAMIC: 239`, `needed: 50`, `import_libs: 50`, `undefined: 721`, `RELA: 209790`, `JMPREL: 715`, `entry_count: 5`, `sdk_version: 0x09040001` (SDK 9.04).
