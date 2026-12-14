# Yotei-VK - Fase 0: reconocimiento en solo lectura

> Fecha de generacion automatica: 2026-12-14
> Ruta inspeccionada (solo lectura, sin ninguna escritura en el arbol del juego):
> `H:/PC Ports Rooms/PS5/Ghost of Yotei/Data`
> Total: 95391 archivos, 197767112917 bytes (184.18 GB).

## 1. Arbol de directorios (profundidad 2)

| Directorio | Archivos (recursivo) | Peso |
| --- | ---: | ---: |
| `(root)/` | 2 | 0.04 GB |
| `cache_ps5/` | 67887 | 169.77 GB |
| `fakelib/` | 3 | 0.00 GB |
| `movies/` | 286 | 6.47 GB |
| `playgo-languages/` | 1 | 0.00 GB |
| `sce_module/` | 1 | 0.00 GB |
| `sce_sys/` | 20 | 0.11 GB |
| `sounds/` | 27189 | 7.80 GB |
| `ui/` | 2 | 0.00 GB |

### Subcarpetas directas (profundidad 2, recursivo)

| Subcarpeta (profundidad 2) | Archivos | Peso |
| --- | ---: | ---: |
| `cache_ps5/bitmaps/` | 40779 | 122.84 GB |
| `cache_ps5/loc/` | 4776 | 17.90 GB |
| `cache_ps5/meshes/` | 13346 | 6.12 GB |
| `movies/cinematic2d/` | 10 | 1.54 GB |
| `movies/cutscene/` | 16 | 2.24 GB |
| `movies/tutorial/` | 164 | 0.75 GB |
| `movies/tutorialfullscreen/` | 80 | 1.66 GB |
| `movies/uifullscreen/` | 16 | 0.27 GB |
| `sce_sys/trophy2/` | 2 | 0.02 GB |
| `sce_sys/uds/` | 2 | 0.00 GB |
| `sounds/scream/` | 27189 | 7.80 GB |
| `ui/vshell/` | 2 | 0.00 GB |

## 2. Top 15 archivos mas pesados

| # | Ruta relativa | Tamano bytes | MiB |
| ---: | --- | ---: | ---: |
| 1 | `movies/cutscene/v_credits.bsf` | 1830512428 | 1745.7 MiB |
| 2 | `cache_ps5/loc/noloc.larc` | 504230889 | 480.9 MiB |
| 3 | `cache_ps5/common_sound.sprig.xpps` | 449841952 | 429.0 MiB |
| 4 | `cache_ps5/hok.xpps` | 377604696 | 360.1 MiB |
| 5 | `cache_ps5/bitmaps/frontier_map.msac.d.0.sps` | 357916771 | 341.3 MiB |
| 6 | `cache_ps5/game.sprig.texmeshman` | 249392478 | 237.8 MiB |
| 7 | `movies/cinematic2d/v_fr_gp_sn_start_2d.bsf` | 216823097 | 206.8 MiB |
| 8 | `cache_ps5/core_common_subcore.core_c9_char.sprig.xpps` | 210913192 | 201.1 MiB |
| 9 | `movies/cinematic2d/v_fr_mi_lilies_2d.bsf` | 208223419 | 198.6 MiB |
| 10 | `movies/cinematic2d/v_nv_mi_kimono_2d.bsf` | 201345668 | 192.0 MiB |
| 11 | `cache_ps5/core_common_subcore.core_g2_anim_hero.sprig.xpps` | 191713704 | 182.8 MiB |
| 12 | `movies/cutscene/v_cv_gp_attempt_fathers_death.bsf` | 186419157 | 177.8 MiB |
| 13 | `movies/cutscene/v_cv_gp_attempt_fathers_death_ja.bsf` | 186369667 | 177.7 MiB |
| 14 | `movies/cinematic2d/v_nv_gp_train_2d.bsf` | 178159698 | 169.9 MiB |
| 15 | `movies/cinematic2d/v_hq_gp_lonewolf_2d.bsf` | 165341322 | 157.7 MiB |

### Extensiones principales (por conteo)

| Extension | Archivos | Peso |
| --- | ---: | ---: |
| `.sps` | 40779 | 122.84 GB |
| `.xvag` | 24229 | 2.13 GB |
| `.xmesh` | 13346 | 6.12 GB |
| `.xpps` | 8956 | 22.67 GB |
| `.larc` | 4776 | 17.90 GB |
| `.at9` | 2916 | 5.67 GB |
| `.bsf` | 286 | 6.47 GB |
| `.mid` | 42 | 0.00 GB |
| `(sin extension)` | 24 | 0.00 GB |
| `.dat` | 10 | 0.05 GB |
| `.dds` | 4 | 0.02 GB |
| `.texmeshman` | 3 | 0.23 GB |

## 3. Modulos `.prx` / `.sprx` encontrados

| Ruta relativa | Tamano bytes |
| --- | ---: |
| `fakelib/libSceAgc.sprx` | 326617 |
| `fakelib/libSceAgcDriver.sprx` | 122383 |
| `fakelib/libScePsml.sprx` | 1524286 |
| `sce_module/libc.prx` | 1882570 |

**Total: 4 modulo(s).**

## 4. Inspeccion del binario principal (`eboot.bin`)

- Tamano: 39327606 bytes
- Magic (4 primeros bytes): `4f153d1d`

Primeros 64 bytes (hex):

```
4f 15 3d 1d 00 01 01 12 01 01 00 00 60 05 10 05 e0 02 58 02 00 00 00 00 0c 00 22 00 00 00 00 00 04 00 11 00 00 00 00 00 70 0a 00 00 00 00 00 00 00 bc 00 00 00 00 00 00 00 bc 00 00 00 00 00 00
```

### 4.1 Contenedor SELF (outer)

- `header_size` (u16 en 0x0C) = 0x560 (1376 bytes)
- `meta_size` (u16 en 0x0E) = 0x510 (1296 bytes)
- `file_size` (u32 en 0x10) = 0x25802e0 (39322336 bytes)
- `num_entries` = 12, `flags` = 0x22
- ELF embebido en offset `0x1a0`

Entradas SELF de 0x20 bytes (4 campos u64; se alternan entradas de metadatos —segundo byte `0x00`— y de datos —segundo byte `0x28`—, 2 por segmento):

| Entrada SELF | campo0 (u64) | campo1 (u64) | campo2 (u64) | campo3 (u64) |
| ---: | ---: | ---: | ---: | ---: |
| 0 | 0x110004 | 0xa70 | 0xbc00 | 0xbc00 |
| 1 | 0x2804 | 0xc670 | 0x177f97c | 0x177f97c |
| 2 | 0x310004 | 0x178bff0 | 0x2440 | 0x2440 |
| 3 | 0x102804 | 0x178e430 | 0x487820 | 0x487820 |
| 4 | 0x510004 | 0x1c15c50 | 0xf20 | 0xf20 |
| 5 | 0x302804 | 0x1c16b70 | 0x1e1c48 | 0x1e1c48 |
| 6 | 0x710004 | 0x1df87c0 | 0x1560 | 0x1560 |
| 7 | 0x702804 | 0x1df9d20 | 0x2a8960 | 0x2a8960 |
| 8 | 0x910004 | 0x20a2680 | 0x26e0 | 0x26e0 |
| 9 | 0x802804 | 0x20a4d60 | 0x4db518 | 0x4db518 |
| 10 | 0xb10004 | 0x2580280 | 0x20 | 0x20 |
| 11 | 0xb02804 | 0x25802a0 | 0x34 | 0x34 |

### 4.2 ELF embebido (inner)

- ELF magic en `0x1a0`: `7f 45 4c 46` (\x7FELF)
- class=2 (2 = 64-bit), data=1 (1 = little-endian), osabi=9 (9 = FreeBSD), abiver=2
- e_type=0xfe10 (0xFE10 = ET_SCE_EXEC), e_machine=0x3e (0x3E = x86-64)
- e_entry=0x70, e_phoff=0x40, e_phnum=14, e_shnum=0, e_shoff=0x1e296850, e_flags=0x0, e_phentsize=56, e_shentsize=64, e_shstrndx=52

| idx | Segmento | type | flags | p_offset | p_vaddr | p_filesz | p_memsz |
| ---: | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 0 | PT_LOAD | 0x1 | 0x1 | 0x4000 | 0x0 | 0x177f97c | 0x177f97c |
| 1 | PT_LOAD | 0x1 | 0x4 | 0x1784000 | 0x1780000 | 0x487820 | 0x487820 |
| 2 | PT_GNU_EH_FRAME | 0x6474e550 | 0x4 | 0x1784000 | 0x1780000 | 0x69024 | 0x69024 |
| 3 | PT_LOAD | 0x1 | 0x6 | 0x1c0c000 | 0x1c08000 | 0x1e1c48 | 0x1e4000 |
| 4 | PT_GNU_RELRO | 0x6474e552 | 0x4 | 0x1c0c000 | 0x1c08000 | 0x1e1c48 | 0x1e4000 |
| 5 | PT_TLS | 0x7 | 0x4 | 0x1c0c000 | 0x1c08000 | 0x5c | 0x188 |
| 6 | PT_SCE_PROC_PARAM | 0x61000001 | 0x4 | 0x1dedbe8 | 0x1de9be8 | 0x60 | 0x60 |
| 7 | PT_LOAD | 0x1 | 0x6 | 0x1df0000 | 0x1dec000 | 0x2a8960 | 0x51dcd45 |
| 8 | PT_LOAD | 0x1 | 0x0 | 0x2098d50 | 0x6fc8d50 | 0x4db518 | 0x4db518 |
| 9 | PT_NOTE | 0x4 | 0x0 | 0x2573350 | 0x74a3350 | 0x24 | 0x24 |
| 10 | PT_DYNAMIC | 0x2 | 0x6 | 0x2573378 | 0x74a3378 | 0xef0 | 0xef0 |
| 11 | PT_0x6fffff00 | 0x6fffff00 | 0x0 | 0x2574270 | 0x0 | 0x34 | 0x0 |
| 12 | PT_0x6fffff01 | 0x6fffff01 | 0x0 | 0x25742a4 | 0x0 | 0x1496 | 0x1496 |
| 13 | PT_NOTE | 0x4 | 0x0 | 0x257573c | 0x0 | 0x48 | 0x0 |

### 4.3 PT_DYNAMIC (formato PS5)

Primeros 64 bytes del segmento `PT_DYNAMIC` (offset `0x2573378`):

```
08 00 00 00 00 00 00 00 80 32 da 01 00 00 00 00 a0 fa 08 02 00 00 00 00 08 00 00 00 00 00 00 00 60 20 cf 01 00 00 00 00 a8 fa 08 02 00 00 00 00 08 00 00 00 00 00 00 00 a0 31 da 01 00 00 00 00
```

La tabla tiene 239 entradas de 16 bytes (u64 tag + u64 valor) sin `DT_NULL` normalizado; es el formato SCE especifico (`DT_SCE_*` + `DT_REL` encadenado). Las entradas apuntan a estructuras de importacion con NIDs SHA1 de 20 bytes y tablas de modulos; es decir, NO es un `.dynamic` ELF estandar.

### 4.4 Librerias `libSce*` importadas (strings en el binario)

- Ocurrencias totales de patron `libSce[A-Za-z0-9_]+`: 232
- Nombres unicos: 119
- Modulos principales (sin sufijos `_stub_weak`/`_lto`/`_debug`/`_native`): 60

```
libSceAcm
libSceAgc
libSceAgcDriver
libSceAjm
libSceAmpr
libSceAppContent
libSceAppContentUtil
libSceAudioIn
libSceAudioOut
libSceAudioOut2
libSceCommonDialog
libSceCoredump
libSceCoredumpStructuredData
libSceErrorDialog
libSceGameLiveStreaming
libSceGameUpdate
libSceHmac
libSceHttp
libSceHttp2
libSceIme
libSceImeDialog
libSceMouse
libSceMsgDialog
libSceNet
libSceNetCtl
libSceNpAuth
libSceNpCommerce
libSceNpEntitlementAccess
libSceNpGameIntent
libSceNpManager
libSceNpSessionSignaling
libSceNpTrophy2
libSceNpUniversalDataSystem
libSceNpWebApi2
libSceOpenPsId
libScePad
libScePlayGo
libScePlayGoDialog
libScePosix
libScePsml
libScePsr
libSceRandom
libSceRazorCpu
libSceRtc
libSceSaveData
libSceSaveDataDialog
libSceSha1
libSceSha256
libSceShare
libSceSsl
libSceSysmodule
libSceSystemService
libSceUsbd
libSceUserService
libSceUserServicePlatformPrivacyWs1
libSceVideoOut
libSceVideoOutVrrStatus
libSceVideodec2
libSceVoiceQoS
libSceWebBrowserDialog
```

Variantes con sufijo observadas (mismo modulo, distinto simbolo): `libSceAgc_lto`, `libSceAgcGpuAddress_lto`, `libScePsml_debug`, `libSceSaveData_native`, mas ~60 simbolos `*_stub_weak` (una entrada por modulo).

### 4.5 `sce_sys/param.json`

- titleId: `PPSA26344`
- contentId: `UP9000-PPSA26344_00-GHOST2SHIP000000`
- masterVersion: `01.00`
- sdkVersion: `0x0000000000000000`
- attribute: `536870912`
- Claves disponibles: addcont, ageLevel, applicationCategoryType, applicationDrmType, attribute, attribute2, attribute3, attribute4, conceptId, contentBadgeType, contentId, contentVersion, downloadDataSize, gameIntent, kernel, localizedParameters, masterVersion, psml, pubtools, requiredSystemSoftwareVersion, sdkVersion, titleId, userDefinedParam1, versionFileUri

## 5. Resumen para el ingeniero (Fase 0)

- Arbol: `95391` archivos, 184.18 GB. Directorio dominante: `cache_ps5/` (bitmaps `.sps` + loc `.larc` + meshes `.xmesh` + paquetes `.xpps`).
- `eboot.bin` es un SELF PS5 (`4F 15 3D 1D`) con ELF64 embebido en `0x1a0`. El ELF es ET_SCE_EXEC x86-64 con 14 program headers, 1 x `PT_SCE_PROC_PARAM` y `PT_DYNAMIC` en formato SCE de 239 entradas.
- Hay 60 librerias `libSce*` principales distintas por nombre (mas `libkernel`, `libc` y los stubs/lto). Superficie HLE prioritaria: Agc/AgcDriver (GPU RDNA2), Psml/Psr (memoria/shader), VideoOut, Pad, AudioOut2, Net.
- No se modifico ningun archivo dentro de `H:/PC Ports Rooms/PS5/Ghost of Yotei/`; toda la inspeccion fue de solo lectura.

