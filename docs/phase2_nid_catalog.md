# Catálogo Real de NIDs — Fase 2 (`eboot.bin`, PPSA26344)

> Documento generado en modo **solo lectura** a partir de la tabla dinámica SCE de `eboot.bin` (y apéndice de `fakelib/libSceAgc.sprx`). No contiene código ni activos del juego; únicamente registra los identificadores NID (`<11 base64>#<X>#<Y>`), conteos de relocalización (`JMPREL`/`RELA`) y nombres resueltos matemáticamente mediante hash SHA-1 NID de Orbis/Prospero.

## 1. Resumen global

- **Módulos con imports en `eboot.bin`:** 51
- **Símbolos indefinidos (imports totales en `eboot.bin`):** 721
- **Entradas `JMPREL` (`R_X86_64_JUMP_SLOT`, tipo 7):** 715
- **Entradas `RELA` referenciando símbolos importados:** 121 (`R_X86_64_64`, tipo 1) + 3 (`R_X86_64_GLOB_DAT`, tipo 6)
- **NIDs resueltos por hash SHA-1 verificado:** 136 / 721
- **Nota sobre `libSceAgcDriver`:** `eboot.bin` importa 8 NIDs directamente (`8 JMPREL`) y `fakelib/libSceAgc.sprx` importa además 29 NIDs propios (listados en el apéndice; 1 común: `gSRnr79F8tQ`).

## 2. Distribución por librería (`eboot.bin`)

| # | Librería | Imports | JMPREL | RELA (1/6) | Resueltos SHA-1 |
| --- | --- | ---: | ---: | ---: | ---: |
| 1 | `libc` | 138 | 134 | 123 | 54 |
| 2 | `libkernel` | 109 | 107 | 1 | 58 |
| 3 | `libSceAgc` | 71 | 71 | 0 | 0 |
| 4 | `libSceAmpr` | 60 | 60 | 0 | 0 |
| 5 | `libSceNet` | 25 | 25 | 0 | 0 |
| 6 | `libSceNpWebApi2` | 22 | 22 | 0 | 0 |
| 7 | `libSceAudioOut2` | 18 | 18 | 0 | 1 |
| 8 | `libSceAjm` | 17 | 17 | 0 | 0 |
| 9 | `libSceHttp` | 16 | 16 | 0 | 0 |
| 10 | `libSceNpManager` | 15 | 15 | 0 | 0 |
| 11 | `libSceVideoOut` | 15 | 15 | 0 | 10 |
| 12 | `libSceSaveData_native` | 14 | 14 | 0 | 0 |
| 13 | `libScePsml` | 13 | 13 | 0 | 0 |
| 14 | `libSceNpUniversalDataSystem` | 12 | 12 | 0 | 0 |
| 15 | `libSceVoiceQoS` | 12 | 12 | 0 | 0 |
| 16 | `libScePad` | 11 | 11 | 0 | 6 |
| 17 | `libSceSystemService` | 11 | 11 | 0 | 3 |
| 18 | `libSceNpSessionSignaling` | 10 | 10 | 0 | 0 |
| 19 | `libScePlayGo` | 9 | 9 | 0 | 0 |
| 20 | `libSceVideodec2` | 9 | 9 | 0 | 0 |
| 21 | `libSceAgcDriver` | 8 | 8 | 0 | 1 |
| 22 | `libSceNpCommerce` | 8 | 8 | 0 | 0 |
| 23 | `libSceRtc` | 8 | 8 | 0 | 0 |
| 24 | `libSceNpTrophy2` | 7 | 7 | 0 | 0 |
| 25 | `libSceCoredump` | 6 | 6 | 0 | 0 |
| 26 | `libSceMsgDialog.native` | 6 | 6 | 0 | 0 |
| 27 | `libScePlayGoDialog` | 6 | 6 | 0 | 0 |
| 28 | `libSceAcm` | 5 | 5 | 0 | 0 |
| 29 | `libSceNetCtl` | 5 | 5 | 0 | 0 |
| 30 | `libSceSaveDataDialog.native` | 5 | 5 | 0 | 0 |
| 31 | `libSceUserService` | 5 | 5 | 0 | 0 |
| 32 | `libSceAudioIn` | 4 | 4 | 0 | 0 |
| 33 | `libSceErrorDialog` | 4 | 4 | 0 | 0 |
| 34 | `libSceGameUpdate` | 4 | 4 | 0 | 0 |
| 35 | `libSceWebBrowserDialog` | 4 | 4 | 0 | 0 |
| 36 | `libSceNpAuth` | 3 | 3 | 0 | 0 |
| 37 | `libSceNpEntitlementAccess` | 3 | 3 | 0 | 0 |
| 38 | `libSceNpGameIntent` | 3 | 3 | 0 | 0 |
| 39 | `libSceAppContent` | 2 | 2 | 0 | 0 |
| 40 | `libScePosix` | 2 | 2 | 0 | 1 |
| 41 | `libSceRazorCpu` | 2 | 2 | 0 | 0 |
| 42 | `libSceShare` | 2 | 2 | 0 | 0 |
| 43 | `libSceSsl` | 2 | 2 | 0 | 0 |
| 44 | `libSceSysmodule` | 2 | 2 | 0 | 2 |
| 45 | `libSceVideoOutVrrStatus` | 2 | 2 | 0 | 0 |
| 46 | `libSceCommonDialog` | 1 | 1 | 0 | 0 |
| 47 | `libSceGameLiveStreaming` | 1 | 1 | 0 | 0 |
| 48 | `libSceHttp2` | 1 | 1 | 0 | 0 |
| 49 | `libSceOpenPsId` | 1 | 1 | 0 | 0 |
| 50 | `libSceRandom` | 1 | 1 | 0 | 0 |
| 51 | `libSceUserServicePlatformPrivacyWs1` | 1 | 1 | 0 | 0 |

## 3. Catálogo completo de los 721 NIDs de `eboot.bin` por librería

### `libc` (138 imports, 134 JMPREL)

| sym_idx | NID (11 chars) | Sufijo | st_info | JMPREL | RELA1 | RELA6 | Nombre resuelto (SHA-1) |
| ---: | --- | --- | --- | ---: | ---: | ---: | --- |
| 1 | `bzQExy189ZI` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 2 | `8G2LB+A3rzg` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 3 | `XKRegsFpEpk` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 4 | `uMei1W9uyNo` | `2#x` | `0x12` | 1 | 0 | 0 | `exit` |
| 5 | `P330P3dFF68` | `2#x` | `0x11` | 0 | 2 | 0 | *(pendiente)* |
| 6 | `EH-x713A99c` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 7 | `j4ViWNHEgww` | `2#x` | `0x12` | 1 | 0 | 0 | `strlen` |
| 8 | `tcVi5SivF7Q` | `2#x` | `0x12` | 1 | 0 | 0 | `sprintf` |
| 9 | `5TjaJwkLWxE` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 11 | `cpCOXWMgha0` | `2#x` | `0x12` | 1 | 0 | 0 | `rand` |
| 12 | `tsvEmnenz48` | `2#x` | `0x12` | 1 | 0 | 0 | `__cxa_atexit` |
| 13 | `3GPpjQdAMTw` | `2#x` | `0x12` | 1 | 0 | 0 | `__cxa_guard_acquire` |
| 14 | `9rAeANT2tyE` | `2#x` | `0x12` | 1 | 0 | 0 | `__cxa_guard_release` |
| 15 | `zr094EQ39Ww` | `2#x` | `0x12` | 0 | 119 | 0 | `__cxa_pure_virtual` |
| 16 | `AEJdIVZTEmo` | `2#x` | `0x12` | 1 | 0 | 0 | `qsort` |
| 17 | `3m2ro+Di+Ck` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 18 | `DfivPArhucg` | `2#x` | `0x12` | 1 | 0 | 0 | `memcmp` |
| 28 | `NesIgTmfF0Q` | `2#x` | `0x12` | 1 | 0 | 0 | `bsearch` |
| 34 | `Q8pvJimUWis` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 35 | `AV6ipCNa4Rw` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 40 | `yPPtp1RMihw` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 41 | `XJp2C-b0tRU` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 42 | `cPGyc5FGjy0` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 43 | `SRI6S9B+-a4` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 44 | `IvF98yl5u4s` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 45 | `zlfEH8FmyUA` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 52 | `RePA3bDBJqo` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 62 | `aesyjrHVWy4` | `2#x` | `0x12` | 1 | 0 | 0 | `strncmp` |
| 101 | `9yDWMxEFdJU` | `2#x` | `0x12` | 1 | 0 | 0 | `strrchr` |
| 102 | `1Pk0qZQGeWo` | `2#x` | `0x12` | 1 | 0 | 0 | `sscanf` |
| 103 | `pXvbDfchu6k` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 104 | `3+UPM-9E6xY` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 109 | `Ovb2dSJOAuE` | `2#x` | `0x12` | 1 | 0 | 0 | `strcmp` |
| 110 | `kiZSXIWd9vg` | `2#x` | `0x12` | 1 | 0 | 0 | `strcpy` |
| 111 | `eLdDw6l0-bU` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 131 | `pztV4AF18iI` | `2#x` | `0x12` | 1 | 0 | 0 | `sincosf` |
| 169 | `sUP1hBaouOw` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 170 | `8u8lPzUEq+U` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 190 | `ob5xAW4ln-0` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 193 | `6sJWiWSRuqk` | `2#x` | `0x12` | 1 | 0 | 0 | `strncpy` |
| 219 | `rcQCUr0EaRU` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 244 | `-hn1tcVHq5Q` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 245 | `W6SiVSiCDtI` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 246 | `iF1iQHzxBJU` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 247 | `p6lrRW8-MLY` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 248 | `Vla-Z+eXlxo` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 249 | `mfHdJTIvhuo` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 250 | `k04jLXu3+Ic` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 251 | `fEoW6BJsPt4` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 252 | `kn0yiYeExgA` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 259 | `rQFVBXp-Cxg` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 260 | `Qazy8LmXTvw` | `2#x` | `0x12` | 1 | 0 | 0 | `ftell` |
| 261 | `uodLYyUip20` | `2#x` | `0x12` | 1 | 0 | 0 | `fclose` |
| 262 | `lbB+UlZqVG0` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 318 | `lA94ZgT+vMM` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 321 | `Q2V+iqvjgC0` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 322 | `hcuQgD53UxM` | `2#x` | `0x12` | 1 | 0 | 0 | `printf` |
| 325 | `YQ0navp+YIc` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 326 | `0WMHDb5Dt94` | `2#x` | `0x12` | 1 | 0 | 0 | `modf` |
| 372 | `WkkeywLJcgU` | `2#x` | `0x12` | 1 | 0 | 0 | `wcslen` |
| 373 | `xeYO4u7uyJ0` | `2#x` | `0x12` | 1 | 0 | 0 | `fopen` |
| 374 | `MpxhMh8QFro` | `2#x` | `0x12` | 1 | 0 | 0 | `fwrite` |
| 375 | `MUjC4lbHrK4` | `2#x` | `0x12` | 1 | 0 | 0 | `fflush` |
| 376 | `AHxyhN96dy4` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 377 | `LxcEU+ICu8U` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 378 | `-kU6bB4M-+k` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 379 | `VOBg+iNwB-4` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 380 | `wLlFkwG9UcQ` | `2#x` | `0x12` | 1 | 0 | 0 | `time` |
| 385 | `mXlxhmLNMPg` | `2#x` | `0x12` | 1 | 0 | 0 | `strtol` |
| 386 | `xENtRue8dpI` | `2#x` | `0x12` | 1 | 0 | 0 | `strtof` |
| 387 | `HUbZmOnT-Dg` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 401 | `viiwFMaNamA` | `2#x` | `0x12` | 1 | 0 | 0 | `strstr` |
| 402 | `o+ok6Y+DtgY` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 406 | `QrZZdJ8XsX0` | `2#x` | `0x12` | 1 | 0 | 0 | `fputs` |
| 407 | `fffwELXNVFA` | `2#x` | `0x12` | 1 | 0 | 0 | `fprintf` |
| 408 | `pDBDcY6uLSA` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 409 | `aZK8lNei-Qw` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 410 | `1uJgoVq3bQU` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 414 | `gQX+4GDQjpM` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 415 | `8zTFvBIAIN8` | `2#x` | `0x12` | 1 | 0 | 0 | `memset` |
| 416 | `tIhsqj0qsFE` | `2#x` | `0x12` | 1 | 0 | 0 | `free` |
| 417 | `nJz16JE1txM` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 418 | `Q3VBxCXhUHs` | `2#x` | `0x12` | 1 | 0 | 0 | `memcpy` |
| 419 | `6f5f-qx4ucA` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 420 | `sZLrjx-yEx4` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 421 | `tdcAqgCS+uI` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 433 | `ZE6RNL+eLbk` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 434 | `weDug8QD-lE` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 435 | `hsi9drzHR2k` | `2#x` | `0x12` | 1 | 0 | 0 | `log2f` |
| 436 | `pNtJdE3x49E` | `2#x` | `0x12` | 1 | 0 | 0 | `wcscmp` |
| 437 | `Q4rRL34CEeE` | `2#x` | `0x12` | 1 | 0 | 0 | `sinf` |
| 438 | `wuAQt-j+p4o` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 439 | `Im55VJ-Bekc` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 440 | `Noj9PsJrsa8` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 441 | `fL3O02ypZFE` | `2#x` | `0x12` | 1 | 0 | 0 | `wmemcpy` |
| 442 | `tQIo+GIPklo` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 443 | `ozMAr28BwSY` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 444 | `eT2UsmTewbU` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 524 | `2X5agFjKxMc` | `2#x` | `0x12` | 1 | 0 | 0 | `calloc` |
| 525 | `+P6FRGH4LfA` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 526 | `802pFCwC9w0` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 527 | `h8GwqPFbu6I` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 528 | `1mecP7RgI2A` | `2#x` | `0x12` | 1 | 0 | 0 | `gmtime` |
| 530 | `vZMcAfsA31I` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 659 | `2sWzhYqFH4E` | `2#x` | `0x11` | 0 | 0 | 1 | `_Stdout` |
| 660 | `H8AprKeZtNg` | `2#x` | `0x11` | 0 | 0 | 1 | `_Stderr` |
| 662 | `YaHc3GS7y7g` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 663 | `bRujIheWlB0` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 664 | `5Lf51jvohTQ` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 665 | `iS4aWbUonl0` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 666 | `gTuXQwP9rrs` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 667 | `rDMyAf1Jhug` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 668 | `bZx+FFSlkUM` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 669 | `dhK16CKwhQg` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 670 | `m5wN+SwZOR4` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 680 | `1D0H2KNjshE` | `2#x` | `0x12` | 1 | 0 | 0 | `powf` |
| 681 | `8zsu04XNsZ4` | `2#x` | `0x12` | 1 | 0 | 0 | `expf` |
| 682 | `-P6FNMzk2Kc` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 683 | `lhpd6Wk6ccs` | `2#x` | `0x12` | 1 | 0 | 0 | `log10f` |
| 684 | `QI-x0SL8jhw` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 688 | `Y7aJ1uydPMo` | `2#x` | `0x12` | 1 | 0 | 0 | `realloc` |
| 689 | `St9nbxSoezk` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 695 | `5jNubw4vlAA` | `2#x` | `0x12` | 1 | 0 | 0 | `strnlen` |
| 696 | `RIa6GnWp+iU` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 707 | `1t1-JoZ0sZQ` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 708 | `H8ya2H00jbI` | `2#x` | `0x12` | 1 | 0 | 0 | `sin` |
| 709 | `RQXLbdT2lc4` | `2#x` | `0x12` | 1 | 0 | 0 | `logf` |
| 710 | `jMB7EFyu30Y` | `2#x` | `0x12` | 1 | 0 | 0 | `sincos` |
| 711 | `88Vv-AzHVj8` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 712 | `2WE3BTYVwKM` | `2#x` | `0x12` | 1 | 0 | 0 | `cos` |
| 713 | `Ujf3KzMvRmI` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 715 | `GZWjF-YIFFk` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 716 | `RCQAffkEh9A` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 717 | `NVadfnzQhHQ` | `2#x` | `0x12` | 1 | 0 | 0 | `exp` |
| 718 | `T7uyNqP7vQA` | `2#x` | `0x12` | 1 | 0 | 0 | `tan` |
| 719 | `SAd0Z3wKwLA` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 720 | `H+8UBOwfScI` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 721 | `EiMkgQsOfU0` | `2#x` | `0x12` | 1 | 0 | 0 | *(pendiente)* |

### `libkernel` (109 imports, 107 JMPREL)

| sym_idx | NID (11 chars) | Sufijo | st_info | JMPREL | RELA1 | RELA6 | Nombre resuelto (SHA-1) |
| ---: | --- | --- | --- | ---: | ---: | ---: | --- |
| 19 | `F8bUHwAG284` | `1#J` | `0x12` | 1 | 0 | 0 | `scePthreadMutexattrInit` |
| 20 | `iMp8QpE+XO4` | `1#J` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 21 | `cmo1RIYva9o` | `1#J` | `0x12` | 1 | 0 | 0 | `scePthreadMutexInit` |
| 22 | `smWEktiyyG0` | `1#J` | `0x12` | 1 | 0 | 0 | `scePthreadMutexattrDestroy` |
| 23 | `6ULAa0fq4jA` | `1#J` | `0x12` | 1 | 0 | 0 | `scePthreadRwlockInit` |
| 24 | `BB+kb08Tl9A` | `1#J` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 25 | `mqdNorrB+gI` | `1#J` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 26 | `+L98PIbGttk` | `1#J` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 27 | `Ox9i0c7L5w0` | `1#J` | `0x12` | 1 | 0 | 0 | `scePthreadRwlockRdlock` |
| 36 | `n1-v6FgU7MQ` | `1#J` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 37 | `tU5e3f9gSiU` | `1#J` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 38 | `pO96TwzOm5E` | `1#J` | `0x12` | 1 | 0 | 0 | `sceKernelGetDirectMemorySize` |
| 39 | `rTXw65xmLIA` | `1#J` | `0x12` | 1 | 0 | 0 | `sceKernelAllocateDirectMemory` |
| 74 | `NH6xARDOVv8` | `1#J` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 81 | `2Of0f+3mhhE` | `1#J` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 82 | `9UK1vLZQft4` | `1#J` | `0x12` | 1 | 0 | 0 | `scePthreadMutexLock` |
| 83 | `tn3VlD0hG60` | `1#J` | `0x12` | 1 | 0 | 0 | `scePthreadMutexUnlock` |
| 84 | `1-LFLmRFxxM` | `1#J` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 85 | `naInUjYt3so` | `1#J` | `0x12` | 1 | 0 | 0 | `sceKernelRmdir` |
| 86 | `AUXVxWeJU-A` | `1#J` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 87 | `2Tb92quprl0` | `1#J` | `0x12` | 1 | 0 | 0 | `scePthreadCondInit` |
| 88 | `UK2Tl2DWUns` | `1#J` | `0x12` | 1 | 0 | 0 | `sceKernelClose` |
| 89 | `kDh-NfxgMtE` | `1#J` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 90 | `JGgj7Uvrl+A` | `1#J` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 91 | `WKAXJ4XBPQ4` | `1#J` | `0x12` | 1 | 0 | 0 | `scePthreadCondWait` |
| 92 | `g+PZd2hiacg` | `1#J` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 93 | `1G3lF1Gg1k8` | `1#J` | `0x12` | 1 | 0 | 0 | `sceKernelOpen` |
| 94 | `kBwCPsYX-m4` | `1#J` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 95 | `j2AIqSqJP0w` | `1#J` | `0x12` | 1 | 0 | 0 | `sceKernelGetdents` |
| 96 | `oib76F-12fk` | `1#J` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 97 | `Cg4srZ6TKbU` | `1#J` | `0x12` | 1 | 0 | 0 | `sceKernelRead` |
| 98 | `4wSze92BhLI` | `1#J` | `0x12` | 1 | 0 | 0 | `sceKernelWrite` |
| 99 | `52NcYU9+lEo` | `1#J` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 100 | `eV9wAD2riIA` | `1#J` | `0x12` | 1 | 0 | 0 | `sceKernelStat` |
| 122 | `9BcDykPmo1I` | `1#J` | `0x12` | 1 | 0 | 0 | `__error` |
| 133 | `B+vc2AO2Zrc` | `1#J` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 140 | `1jfXLRVzisc` | `1#J` | `0x12` | 1 | 0 | 0 | `sceKernelUsleep` |
| 171 | `4czppHBiriw` | `1#J` | `0x12` | 1 | 0 | 0 | `sceKernelSignalSema` |
| 172 | `Zxa0VhQVTsk` | `1#J` | `0x12` | 1 | 0 | 0 | `sceKernelWaitSema` |
| 173 | `188x57JYp0g` | `1#J` | `0x12` | 1 | 0 | 0 | `sceKernelCreateSema` |
| 241 | `2SKEx6bSq-4` | `1#J` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 242 | `vSMAm3cxYTY` | `1#J` | `0x12` | 1 | 0 | 0 | `sceKernelMprotect` |
| 243 | `MBuItvba6z8` | `1#J` | `0x12` | 1 | 0 | 0 | `sceKernelReleaseDirectMemory` |
| 272 | `D0OdFMjp46I` | `1#J` | `0x12` | 1 | 0 | 0 | `sceKernelCreateEqueue` |
| 273 | `fzyMKs9kim0` | `1#J` | `0x12` | 1 | 0 | 0 | `sceKernelWaitEqueue` |
| 312 | `4R6-OvI2cEA` | `1#J` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 313 | `F6e0kwo4cnk` | `1#J` | `0x12` | 1 | 0 | 0 | `sceKernelTriggerUserEvent` |
| 314 | `LJDwdSNTnDg` | `1#J` | `0x12` | 1 | 0 | 0 | `sceKernelDeleteUserEvent` |
| 319 | `L-Q3LEjIbgA` | `1#J` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 327 | `kBJzF8x4SyE` | `1#J` | `0x12` | 1 | 0 | 0 | `sceKernelBatchMap2` |
| 328 | `nsYoNRywwNg` | `1#J` | `0x12` | 1 | 0 | 0 | `scePthreadAttrInit` |
| 329 | `x1X76arYMxU` | `1#J` | `0x12` | 1 | 0 | 0 | `scePthreadAttrGet` |
| 330 | `UTXzJbWhhTE` | `1#J` | `0x12` | 1 | 0 | 0 | `scePthreadAttrSetstacksize` |
| 331 | `62KCwEMmzcM` | `1#J` | `0x12` | 1 | 0 | 0 | `scePthreadAttrDestroy` |
| 332 | `W0Hpm2X0uPE` | `1#J` | `0x12` | 1 | 0 | 0 | `scePthreadSetprio` |
| 403 | `1j3S3n-tTW4` | `1#J` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 412 | `f7uOxY9mM1U` | `1#J` | `0x11` | 0 | 0 | 1 | `__stack_chk_guard` |
| 413 | `Ou3iL1abvng` | `1#J` | `0x12` | 1 | 0 | 0 | `__stack_chk_fail` |
| 422 | `onNY9Byn-W8` | `1#J` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 424 | `1FGvU0i9saQ` | `1#J` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 425 | `m5-2bsNfv7s` | `1#J` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 426 | `waPcxYiR3WA` | `1#J` | `0x12` | 1 | 0 | 0 | `scePthreadCondattrDestroy` |
| 427 | `DzES9hQF4f4` | `1#J` | `0x12` | 1 | 0 | 0 | `scePthreadAttrSetschedparam` |
| 428 | `-Wreprtu0Qs` | `1#J` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 429 | `6UgtwV+0zb4` | `1#J` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 430 | `-2IRUCO--PM` | `1#J` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 592 | `WT-5NKy42fw` | `1#J` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 593 | `gEpBkcwxUjw` | `1#J` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 594 | `i3HWvW35jao` | `1#J` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 595 | `w5fcCG+t31g` | `1#J` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 596 | `eYAh2vlCY-U` | `1#J` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 597 | `QzB4O+bJQyA` | `1#J` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 598 | `VB-BtuIW8Xc` | `1#J` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 599 | `C+Khtbbx2g8` | `1#J` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 600 | `WvEu7yl3Ivg` | `1#J` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 601 | `ApkYaHb8Sek` | `1#J` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 602 | `eE4Szl8sil8` | `1#J` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 603 | `qvMUCyyaCSI` | `1#J` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 604 | `ASoW5WE-UPo` | `1#J` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 605 | `rqwFKI4PAiM` | `1#J` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 661 | `4J2sUJmuHZQ` | `1#J` | `0x12` | 1 | 0 | 0 | `sceKernelGetProcessTime` |
| 671 | `ejekcaNQNq0` | `1#J` | `0x12` | 1 | 0 | 0 | `sceKernelGettimeofday` |
| 672 | `QvsZxomvUHs` | `1#J` | `0x12` | 1 | 0 | 0 | `sceKernelNanosleep` |
| 673 | `eXbUSpEaTsA` | `1#J` | `0x12` | 1 | 0 | 0 | `scePthreadAttrSetinheritsched` |
| 674 | `3qxgM4ezETA` | `1#J` | `0x12` | 1 | 0 | 0 | `scePthreadAttrSetaffinity` |
| 675 | `aI+OeCz8xrQ` | `1#J` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 676 | `3PtV6p3QNX4` | `1#J` | `0x12` | 1 | 0 | 0 | `scePthreadEqual` |
| 677 | `1tKyG7RlMJo` | `1#J` | `0x12` | 1 | 0 | 0 | `scePthreadGetprio` |
| 678 | `bt3CTBKmGyI` | `1#J` | `0x12` | 1 | 0 | 0 | `scePthreadSetaffinity` |
| 679 | `rcrVFJsQWRY` | `1#J` | `0x12` | 1 | 0 | 0 | `scePthreadGetaffinity` |
| 685 | `NcaWUxfMNIQ` | `1#J` | `0x12` | 1 | 0 | 0 | `sceKernelMapNamedDirectMemory` |
| 686 | `rVjRvHJ0X6c` | `1#J` | `0x12` | 1 | 0 | 0 | `sceKernelVirtualQuery` |
| 687 | `cQke9UuBQOk` | `1#J` | `0x12` | 1 | 0 | 0 | `sceKernelMunmap` |
| 690 | `EI-5-jlq2dE` | `1#J` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 691 | `Ru36fiTtJzA` | `1#J` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 692 | `3kg7rT0NQIs` | `1#J` | `0x12` | 1 | 0 | 0 | `scePthreadExit` |
| 693 | `upoVrzMHFeE` | `1#J` | `0x12` | 1 | 0 | 0 | `scePthreadMutexTrylock` |
| 694 | `R1Jvn8bSCW8` | `1#J` | `0x12` | 1 | 0 | 0 | `sceKernelDeleteSema` |
| 697 | `HgX7+AORI58` | `1#J` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 698 | `2pOuoWoCxdk` | `1#J` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 699 | `5TgME6AYty4` | `1#J` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 700 | `IafI2PxcPnQ` | `1#J` | `0x12` | 1 | 0 | 0 | `scePthreadMutexTimedlock` |
| 701 | `BmMjYxmew1w` | `1#J` | `0x12` | 1 | 0 | 0 | `scePthreadCondTimedwait` |
| 702 | `KOF-oJbQVvc` | `1#J` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 703 | `fTx66l5iWIA` | `1#J` | `0x12` | 1 | 0 | 0 | `sceKernelFsync` |
| 704 | `nu4a0-arQis` | `1#J` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 705 | `vYU8P9Td2Zo` | `1#J` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 706 | `XQ8C8y+de+E` | `1#J` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 714 | `vNe1w4diLCs` | `1#J` | `0x12` | 0 | 0 | 0 | `__tls_get_addr` |

### `libSceAgc` (71 imports, 71 JMPREL)

| sym_idx | NID (11 chars) | Sufijo | st_info | JMPREL | RELA1 | RELA6 | Nombre resuelto (SHA-1) |
| ---: | --- | --- | --- | ---: | ---: | ---: | --- |
| 445 | `2JtWUUiYBXs` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 446 | `23LRUSvYu1M` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 447 | `wRbq6ZjNop4` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 448 | `BfBDZGbti7A` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 453 | `h9z6+0hEydk` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 454 | `AAeX-U5-P3M` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 455 | `Qrj4c+61z4A` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 456 | `z2duB-hHQSM` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 457 | `vcmNN+AAXnY` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 458 | `d-6uF9sZDIU` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 459 | `6lNcCp+fxi4` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 460 | `vRoArM9zaIk` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 461 | `V++UgBtQhn0` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 462 | `3KDcnM3lrcU` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 463 | `0fWWK5uG9rQ` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 464 | `fPSCdQxgpSw` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 469 | `T6xuVw0KUJo` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 470 | `f3dg2CSgRKY` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 471 | `dolOmWH+huQ` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 472 | `fd5Bp5tGTgo` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 473 | `dbOlWdppb4o` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 474 | `D9sr1xGUriE` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 475 | `NKIzURsgV7I` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 476 | `k3GhuSNmBLU` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 477 | `wr23dPKyWc0` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 478 | `LtTouSCZjHM` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 479 | `n2fD4A+pb+g` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 480 | `UZbQjYAwwXM` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 481 | `Abendgtz+3o` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 482 | `t7PlZ9nt5Lc` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 483 | `bxGoVxpdSPQ` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 484 | `KT-hTp-Ch14` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 485 | `j3EtxFkSIhQ` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 486 | `-RnpfpxIhec` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 487 | `cFazmnXpJOE` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 488 | `e1DFTg+Sd8U` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 489 | `eZ4+17OQz4Q` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 490 | `htn36gPnBk4` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 491 | `GPbUp9jXQa8` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 492 | `cpCILPya5Zk` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 493 | `6mFxkVqdmbQ` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 494 | `ebixW91gpPw` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 495 | `57labkp+rSQ` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 496 | `qj7QZpgr9Uw` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 497 | `BIPexNBSGog` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 498 | `xSAR0LTcRKM` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 499 | `WmAc2MEj6Io` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 500 | `i1jyy49AjXU` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 501 | `-HOOCn0JY48` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 502 | `ZvwO9euwYzc` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 503 | `hvUfkUIQcOE` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 504 | `CtB+A9-VxO0` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 505 | `Yw0jKSqop+E` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 506 | `q88lQ+GP5Yk` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 507 | `1q1titRBL6o` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 508 | `ypVBz4uPKcQ` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 509 | `t1vNu082-jM` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 510 | `aJf+j5yntiU` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 511 | `RmaJwLtc8rY` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 512 | `-KRzWekV120` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 513 | `l4fM9K-Lyks` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 514 | `8N2tmT3jmC8` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 515 | `tSBxhAPyytQ` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 516 | `u2T2DiA5hRI` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 517 | `VmW0Tdpy420` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 518 | `TRO721eVt4g` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 519 | `MWiElSNE8j8` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 520 | `+kSrjIVxKFE` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 521 | `H7uZqCoNuWk` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 522 | `YUeqkyT7mEQ` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 523 | `VEGu4dixjUg` | `B#C` | `0x12` | 1 | 0 | 0 | *(pendiente)* |

### `libSceAmpr` (60 imports, 60 JMPREL)

| sym_idx | NID (11 chars) | Sufijo | st_info | JMPREL | RELA1 | RELA6 | Nombre resuelto (SHA-1) |
| ---: | --- | --- | --- | ---: | ---: | ---: | --- |
| 555 | `8aI7R7WaOlc` | `3#y` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 556 | `GuchCTefuZw` | `3#y` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 557 | `baQO9ez2gL4` | `3#y` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 558 | `N-FSPA4S3nI` | `3#y` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 559 | `ULvXMDz56po` | `3#y` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 560 | `VEDMaQmJZng` | `3#y` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 561 | `tZDDEo2tE5k` | `3#y` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 562 | `RPCAhx-aabE` | `3#y` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 563 | `gzndltBEzWc` | `3#y` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 564 | `GnxKOHEawhk` | `3#y` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 565 | `DLfoNxTFNVk` | `3#y` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 566 | `cQb8Zr8Q0Y0` | `3#y` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 567 | `j0+3uJMxYJY` | `3#y` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 568 | `bt3LHR9xjK4` | `3#y` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 569 | `t4ExS+SwLjs` | `3#y` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 570 | `enZm-6GjWqw` | `3#y` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 571 | `jK+yuYCI7MA` | `3#y` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 572 | `H896Pt-yB4I` | `3#y` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 573 | `GmOguNIsuKk` | `3#y` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 574 | `tNn5WBkta60` | `3#y` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 575 | `pFQ9UHpO52s` | `3#y` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 576 | `4UkZbYKVF7c` | `3#y` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 577 | `sWbST0oQKsc` | `3#y` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 578 | `4quckD2y7Pg` | `3#y` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 579 | `f12ObAMEi9A` | `3#y` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 580 | `dXPaz65HNmk` | `3#y` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 581 | `mv0O8Zg0woU` | `3#y` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 582 | `a8uLzYY--tM` | `3#y` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 583 | `Qs1xtplKo0U` | `3#y` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 584 | `mQ16-QdKv7k` | `3#y` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 585 | `mZSbNJVJpV8` | `3#y` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 586 | `Jg-AgkdJHkk` | `3#y` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 587 | `BVmR1H8l+XI` | `3#y` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 588 | `YPxkUDhgoNI` | `3#y` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 589 | `Eul7AGEpjLo` | `3#y` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 590 | `bFEs0Gs6D2A` | `3#y` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 591 | `X169CE6G3Y4` | `3#y` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 606 | `0BMj1hgG+kE` | `3#y` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 607 | `ClnsFLLLcss` | `3#y` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 608 | `4fgtGfXDrFc` | `3#y` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 609 | `gAtc79UTt5E` | `3#y` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 610 | `JYd9g9L+TmE` | `3#y` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 611 | `2Hw8gjMdwSY` | `3#y` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 612 | `I-Qm+MEso5c` | `3#y` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 613 | `sSAUCCU1dv4` | `3#y` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 614 | `NNIZ-FMyz3M` | `3#y` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 615 | `Xp85BP3+BBI` | `3#y` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 616 | `vWU-odnS+fU` | `3#y` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 617 | `qesF88X4DRg` | `3#y` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 618 | `7nXGDGMXSqo` | `3#y` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 619 | `DXmgc5op8Yw` | `3#y` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 620 | `rddQYXM0CjM` | `3#y` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 621 | `kdFImtTD0hc` | `3#y` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 622 | `qvbdJc7bG+s` | `3#y` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 623 | `iwTNhyaemnw` | `3#y` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 624 | `tmfr97+ED5I` | `3#y` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 625 | `VGkEj4d6-Kg` | `3#y` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 626 | `3OfeY4pzDV0` | `3#y` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 627 | `0RdLmAh7WVo` | `3#y` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 628 | `pbnNnahE8vk` | `3#y` | `0x12` | 1 | 0 | 0 | *(pendiente)* |

### `libSceNet` (25 imports, 25 JMPREL)

| sym_idx | NID (11 chars) | Sufijo | st_info | JMPREL | RELA1 | RELA6 | Nombre resuelto (SHA-1) |
| ---: | --- | --- | --- | ---: | ---: | ---: | --- |
| 153 | `dgJBaeJnGpo` | `T#T` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 224 | `Q4qBuN-c0ZM` | `T#T` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 225 | `2mKX2Spso7I` | `T#T` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 226 | `45ggEzakPJQ` | `T#T` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 227 | `Inp1lfL+Jdw` | `T#T` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 228 | `iWQWrwiSt8A` | `T#T` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 229 | `bErx49PgxyY` | `T#T` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 230 | `SF47kB2MNTo` | `T#T` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 231 | `ZVw46bsasAk` | `T#T` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 236 | `drjIbDbA7UQ` | `T#T` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 237 | `304ooNZxWDY` | `T#T` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 238 | `gvD1greCu0A` | `T#T` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 388 | `OXXX4mUk3uk` | `T#T` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 389 | `xphrZusl78E` | `T#T` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 390 | `9wO9XrMsNhc` | `T#T` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 391 | `beRjXBn-z+o` | `T#T` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 392 | `6Oc0bLsIYe0` | `T#T` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 393 | `v6M4txecCuo` | `T#T` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 394 | `C4UgDHHPvdw` | `T#T` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 395 | `Nd91WaWmG2w` | `T#T` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 396 | `kJlYH5uMAWI` | `T#T` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 397 | `K7RlrTkI-mw` | `T#T` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 398 | `8Kcp5d-q1Uo` | `T#T` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 399 | `9vA2aW+CHuA` | `T#T` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 400 | `HQOwnfMGipQ` | `T#T` | `0x12` | 1 | 0 | 0 | *(pendiente)* |

### `libSceNpWebApi2` (22 imports, 22 JMPREL)

| sym_idx | NID (11 chars) | Sufijo | st_info | JMPREL | RELA1 | RELA6 | Nombre resuelto (SHA-1) |
| ---: | --- | --- | --- | ---: | ---: | ---: | --- |
| 194 | `QafxeZM3WK4` | `c#c` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 195 | `PmyrbbJSFz0` | `c#c` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 196 | `KJdPcOGmK58` | `c#c` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 197 | `hOnIlcGrO6g` | `c#c` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 198 | `fIATVMo4Y1w` | `c#c` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 199 | `9X9+cneTGUU` | `c#c` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 200 | `bEvXpcEk200` | `c#c` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 201 | `+o9816YQhqQ` | `c#c` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 202 | `sk54bi6FtYM` | `c#c` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 203 | `WV1GwM32NgY` | `c#c` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 204 | `MsaFhR+lPE4` | `c#c` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 205 | `fY3QqeNkF8k` | `c#c` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 206 | `lxtHJMwBsaU` | `c#c` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 207 | `3EI-OSJ65Xc` | `c#c` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 208 | `egOOvrnF6mI` | `c#c` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 209 | `lQOCF84lvzw` | `c#c` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 210 | `hksbskNToEA` | `c#c` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 211 | `zpiPsH7dbFQ` | `c#c` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 212 | `vvzWO-DvG1s` | `c#c` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 213 | `OOY9+ObfKec` | `c#c` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 214 | `NNVf18SlbT8` | `c#c` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 215 | `AAj9X+4aGYA` | `c#c` | `0x12` | 1 | 0 | 0 | *(pendiente)* |

### `libSceAudioOut2` (18 imports, 18 JMPREL)

| sym_idx | NID (11 chars) | Sufijo | st_info | JMPREL | RELA1 | RELA6 | Nombre resuelto (SHA-1) |
| ---: | --- | --- | --- | ---: | ---: | ---: | --- |
| 316 | `g2tViFIohHE` | `H#H` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 317 | `XHl38ZNknbs` | `H#H` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 320 | `DImz2Ft9E2g` | `H#H` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 629 | `TViD1EZXkNI` | `H#H` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 630 | `pDmme7Bgm6E` | `H#H` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 631 | `0x6o1VVAYSY` | `H#H` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 632 | `on6ZH7Abo10` | `H#H` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 633 | `4dq2rblWlg0` | `H#H` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 634 | `PE2zHMqLSHs` | `H#H` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 635 | `aII9h5nli9U` | `H#H` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 636 | `R7d0F1g2qsU` | `H#H` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 637 | `JK2wamZPzwM` | `H#H` | `0x12` | 1 | 0 | 0 | `sceAudioOut2PortCreate` |
| 638 | `cd+Rtw+D1x8` | `H#H` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 639 | `8XTArSPyWHk` | `H#H` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 640 | `gatEUKG+Ea4` | `H#H` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 641 | `xywYcRB7nbQ` | `H#H` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 642 | `IaZXJ9M79uo` | `H#H` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 643 | `t5YrizufpQc` | `H#H` | `0x12` | 1 | 0 | 0 | *(pendiente)* |

### `libSceAjm` (17 imports, 17 JMPREL)

| sym_idx | NID (11 chars) | Sufijo | st_info | JMPREL | RELA1 | RELA6 | Nombre resuelto (SHA-1) |
| ---: | --- | --- | --- | ---: | ---: | ---: | --- |
| 538 | `WfAiBW8Wcek` | `D#E` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 539 | `MmpF1XsQiHw` | `D#E` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 540 | `5tOfnaClcqM` | `D#E` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 541 | `-qLsfDAywIY` | `D#E` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 542 | `MHur6qCsUus` | `D#E` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 543 | `dl+4eHSzUu4` | `D#E` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 544 | `AxoDrINp4J8` | `D#E` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 545 | `RbLbuKv8zho` | `D#E` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 546 | `bkRHEYG6lEM` | `D#E` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 547 | `pIpGiaYkHkM` | `D#E` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 548 | `Q3dyFuwGn64` | `D#E` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 549 | `Wi7DtlLV+KI` | `D#E` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 550 | `3cAg7xN995U` | `D#E` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 551 | `7FZsbyVRM4U` | `D#E` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 552 | `Z9NVCesiP0Q` | `D#E` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 553 | `eDFeTyi+G3Y` | `D#E` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 554 | `1t3ixYNXyuc` | `D#E` | `0x12` | 1 | 0 | 0 | *(pendiente)* |

### `libSceHttp` (16 imports, 16 JMPREL)

| sym_idx | NID (11 chars) | Sufijo | st_info | JMPREL | RELA1 | RELA6 | Nombre resuelto (SHA-1) |
| ---: | --- | --- | --- | ---: | ---: | ---: | --- |
| 150 | `EY28T2bkN7k` | `N#N` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 151 | `aCYPMSUIaP8` | `N#N` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 152 | `Qq8SfuJJJqE` | `N#N` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 155 | `A9cVMUtEp4Y` | `N#N` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 157 | `0gYjPTR-6cY` | `N#N` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 158 | `0S9tTH0uqTU` | `N#N` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 159 | `yigr4V0-HTM` | `N#N` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 160 | `xegFfZKBVlw` | `N#N` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 161 | `DK+GoXCNT04` | `N#N` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 162 | `P6A3ytpsiYc` | `N#N` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 163 | `qgxDBjorUxs` | `N#N` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 164 | `Aeu5wVKkF9w` | `N#N` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 165 | `1e2BNwI-XzE` | `N#N` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 166 | `0a2TBNfE3BU` | `N#N` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 167 | `P5pdoykPYTk` | `N#N` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 168 | `qe7oZ+v4PWA` | `N#N` | `0x12` | 1 | 0 | 0 | *(pendiente)* |

### `libSceNpManager` (15 imports, 15 JMPREL)

| sym_idx | NID (11 chars) | Sufijo | st_info | JMPREL | RELA1 | RELA6 | Nombre resuelto (SHA-1) |
| ---: | --- | --- | --- | ---: | ---: | ---: | --- |
| 274 | `eQH7nWPcAgc` | `Z#Z` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 275 | `qQJfO8HAiaY` | `Z#Z` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 276 | `hw5KNqAAels` | `Z#Z` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 277 | `3Zl8BePTh9Y` | `Z#Z` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 278 | `GpLQDNKICac` | `Z#Z` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 279 | `KfGZg2y73oM` | `Z#Z` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 280 | `S7QTn72PrDw` | `Z#Z` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 287 | `3Tcz5bNCfZQ` | `Z#Z` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 288 | `O80NrhUOPGY` | `Z#Z` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 290 | `JT+t00a3TxA` | `Z#Z` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 291 | `rbknaUjpqWo` | `Z#Z` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 292 | `XDncXQIJUSk` | `Z#Z` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 293 | `+yqjab2fUJA` | `Z#Z` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 294 | `-Rjp3-YViXc` | `Z#Z` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 295 | `P6piso307SE` | `Z#Z` | `0x12` | 1 | 0 | 0 | *(pendiente)* |

### `libSceVideoOut` (15 imports, 15 JMPREL)

| sym_idx | NID (11 chars) | Sufijo | st_info | JMPREL | RELA1 | RELA6 | Nombre resuelto (SHA-1) |
| ---: | --- | --- | --- | ---: | ---: | ---: | --- |
| 106 | `utPrVdxio-8` | `x#u` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 134 | `Up36PTk687E` | `x#u` | `0x12` | 1 | 0 | 0 | `sceVideoOutOpen` |
| 135 | `rKBUtgRrtbk` | `x#u` | `0x12` | 1 | 0 | 0 | `sceVideoOutRegisterBuffers2` |
| 136 | `w0hLuNarQxY` | `x#u` | `0x12` | 1 | 0 | 0 | `sceVideoOutConfigureOutput` |
| 138 | `Nv8c-Kb+DUM` | `x#u` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 139 | `SbU3dwp80lQ` | `x#u` | `0x12` | 1 | 0 | 0 | `sceVideoOutGetFlipStatus` |
| 141 | `N5KDtkIjjJ4` | `x#u` | `0x12` | 1 | 0 | 0 | `sceVideoOutUnregisterBuffers` |
| 142 | `CBiu4mCE1DA` | `x#u` | `0x12` | 1 | 0 | 0 | `sceVideoOutSetFlipRate` |
| 143 | `zgXifHT9ErY` | `x#u` | `0x12` | 1 | 0 | 0 | `sceVideoOutIsFlipPending` |
| 145 | `5tRaBjtdTzY` | `x#u` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 146 | `T4ucGB8CsnM` | `x#u` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 148 | `DYhhWbJSeRg` | `x#u` | `0x12` | 1 | 0 | 0 | `sceVideoOutColorSettingsSetGamma_` |
| 149 | `pv9CI5VC+R0` | `x#u` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 411 | `PjS5uASwcV8` | `x#u` | `0x12` | 1 | 0 | 0 | `sceVideoOutSetBufferAttribute2` |
| 423 | `U46NwOiJpys` | `x#u` | `0x12` | 1 | 0 | 0 | `sceVideoOutSubmitFlip` |

### `libSceSaveData_native` (14 imports, 14 JMPREL)

| sym_idx | NID (11 chars) | Sufijo | st_info | JMPREL | RELA1 | RELA6 | Nombre resuelto (SHA-1) |
| ---: | --- | --- | --- | ---: | ---: | ---: | --- |
| 107 | `TywrFKCoLGY` | `m#k` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 112 | `dyIhnXq-0SM` | `m#k` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 118 | `oQySEUfgXRA` | `m#k` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 119 | `cduy9v4YmT4` | `m#k` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 120 | `wiT9jeC7xPw` | `m#k` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 121 | `QwOO7vegnV8` | `m#k` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 123 | `gjRZNnw0JPE` | `m#k` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 124 | `ZP4e7rlzOUk` | `m#k` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 125 | `S1GkePI17zQ` | `m#k` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 126 | `sDCBrmc61XU` | `m#k` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 127 | `85zul--eGXs` | `m#k` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 128 | `ie7qhZ4X0Cc` | `m#k` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 129 | `uW4vfTwMQVo` | `m#k` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 130 | `lJUQuaKqoKY` | `m#k` | `0x12` | 1 | 0 | 0 | *(pendiente)* |

### `libScePsml` (13 imports, 13 JMPREL)

| sym_idx | NID (11 chars) | Sufijo | st_info | JMPREL | RELA1 | RELA6 | Nombre resuelto (SHA-1) |
| ---: | --- | --- | --- | ---: | ---: | ---: | --- |
| 646 | `3WVD91e12ZQ` | `i#g` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 647 | `+2KpvixvL6E` | `i#g` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 648 | `eWoKNeB6V-k` | `i#g` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 649 | `jEevBXmagOQ` | `i#g` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 650 | `VGjrQa-WqdU` | `i#g` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 651 | `fccGInHrj8A` | `i#g` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 652 | `JaLBe0P3jSU` | `i#g` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 653 | `AHalTX9wFZY` | `i#g` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 654 | `94iBp3KvIuI` | `i#g` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 655 | `GHna9-DvnUk` | `i#g` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 656 | `GJY0MvuTcs8` | `i#g` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 657 | `LXq+6mIxpCw` | `i#g` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 658 | `FSGaTQze0UY` | `i#g` | `0x12` | 1 | 0 | 0 | *(pendiente)* |

### `libSceNpUniversalDataSystem` (12 imports, 12 JMPREL)

| sym_idx | NID (11 chars) | Sufijo | st_info | JMPREL | RELA1 | RELA6 | Nombre resuelto (SHA-1) |
| ---: | --- | --- | --- | ---: | ---: | ---: | --- |
| 29 | `p+GcLqwpL9M` | `t#r` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 30 | `MfDb+4Nln64` | `t#r` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 31 | `CzkKf7ahIyU` | `t#r` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 32 | `wG+84pnNIuo` | `t#r` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 33 | `YE4dbtbz6OE` | `t#r` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 306 | `sjaobBgqeB4` | `t#r` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 307 | `hT0IAEvN+M0` | `t#r` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 308 | `47UAEuQl+iI` | `t#r` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 309 | `5zBnau1uIEo` | `t#r` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 310 | `AUIHb7jUX3I` | `t#r` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 311 | `wB7IWzGp2v0` | `t#r` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 315 | `tpFJ8LIKvPw` | `t#r` | `0x12` | 1 | 0 | 0 | *(pendiente)* |

### `libSceVoiceQoS` (12 imports, 12 JMPREL)

| sym_idx | NID (11 chars) | Sufijo | st_info | JMPREL | RELA1 | RELA6 | Nombre resuelto (SHA-1) |
| ---: | --- | --- | --- | ---: | ---: | ---: | --- |
| 356 | `U8IfNl6-Css` | `z#v` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 357 | `ATRGkmbolVM` | `z#v` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 358 | `iqQQW2cBmWU` | `z#v` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 359 | `kLU6hhXsa2A` | `z#v` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 360 | `j9Xt85krooc` | `z#v` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 361 | `H4zqFaDhHW4` | `z#v` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 362 | `lvNClhNHzxI` | `z#v` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 363 | `kE0kdvcHTiY` | `z#v` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 364 | `PWokFqab5q4` | `z#v` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 365 | `SpxLratrO1Q` | `z#v` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 366 | `F7wS7FbfumQ` | `z#v` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 367 | `cpC-zyHoMik` | `z#v` | `0x12` | 1 | 0 | 0 | *(pendiente)* |

### `libScePad` (11 imports, 11 JMPREL)

| sym_idx | NID (11 chars) | Sufijo | st_info | JMPREL | RELA1 | RELA6 | Nombre resuelto (SHA-1) |
| ---: | --- | --- | --- | ---: | ---: | ---: | --- |
| 341 | `YndgXqQVV7c` | `e#d` | `0x12` | 1 | 0 | 0 | `scePadReadState` |
| 342 | `gjP9-KQzoUk` | `e#d` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 343 | `DscD1i9HX1w` | `e#d` | `0x12` | 1 | 0 | 0 | `scePadResetLightBar` |
| 344 | `RR4novUEENY` | `e#d` | `0x12` | 1 | 0 | 0 | `scePadSetLightBar` |
| 345 | `2JgFB2n9oUM` | `e#d` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 346 | `xk0AcarP3V4` | `e#d` | `0x12` | 1 | 0 | 0 | `scePadOpen` |
| 347 | `W2G-yoyMF5U` | `e#d` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 348 | `6ncge5+l5Qs` | `e#d` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 349 | `vDLMoJLde8I` | `e#d` | `0x12` | 1 | 0 | 0 | `scePadSetTiltCorrectionState` |
| 350 | `rIZnR6eSpvk` | `e#d` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 351 | `hv1luiJrqQM` | `e#d` | `0x12` | 1 | 0 | 0 | `scePadInit` |

### `libSceSystemService` (11 imports, 11 JMPREL)

| sym_idx | NID (11 chars) | Sufijo | st_info | JMPREL | RELA1 | RELA6 | Nombre resuelto (SHA-1) |
| ---: | --- | --- | --- | ---: | ---: | ---: | --- |
| 68 | `fZo48un7LK4` | `r#p` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 69 | `SsC-m-S9JTA` | `r#p` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 79 | `rPo6tV8D9bM` | `r#p` | `0x12` | 1 | 0 | 0 | `sceSystemServiceGetStatus` |
| 80 | `656LMQSrg6U` | `r#p` | `0x12` | 1 | 0 | 0 | `sceSystemServiceReceiveEvent` |
| 144 | `1n37q1Bvc5Y` | `r#p` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 147 | `mPpPxv5CZt4` | `r#p` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 184 | `Vo5V8KAwCmk` | `r#p` | `0x12` | 1 | 0 | 0 | `sceSystemServiceHideSplashScreen` |
| 217 | `m5CYKX20wfg` | `r#p` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 218 | `uaieF+glFPs` | `r#p` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 323 | `3RQ5aQfnstU` | `r#p` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 324 | `3s8cHiCBKBE` | `r#p` | `0x12` | 1 | 0 | 0 | *(pendiente)* |

### `libSceNpSessionSignaling` (10 imports, 10 JMPREL)

| sym_idx | NID (11 chars) | Sufijo | st_info | JMPREL | RELA1 | RELA6 | Nombre resuelto (SHA-1) |
| ---: | --- | --- | --- | ---: | ---: | ---: | --- |
| 220 | `ysmw6J-P8Ak` | `a#a` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 221 | `aBuX0PX-T7I` | `a#a` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 222 | `r8mVMwlafF8` | `a#a` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 223 | `OTilStjd9L8` | `a#a` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 232 | `Z9Q9LzQDXf0` | `a#a` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 233 | `yJw2m6UWDYU` | `a#a` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 234 | `9r7dM3puxMk` | `a#a` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 235 | `cQkBH-pXhF0` | `a#a` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 239 | `DicBhsm2iR4` | `a#a` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 240 | `n1fn2KFeLDA` | `a#a` | `0x12` | 1 | 0 | 0 | *(pendiente)* |

### `libScePlayGo` (9 imports, 9 JMPREL)

| sym_idx | NID (11 chars) | Sufijo | st_info | JMPREL | RELA1 | RELA6 | Nombre resuelto (SHA-1) |
| ---: | --- | --- | --- | ---: | ---: | ---: | --- |
| 253 | `g4AZyxpSAlA` | `f#e` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 254 | `-RJWNMK3fC8` | `f#e` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 255 | `v6EZ-YWRdMs` | `f#e` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 256 | `uWIYLFkkwqk` | `f#e` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 257 | `ts6GlZOKRrE` | `f#e` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 258 | `M1Gma1ocrGE` | `f#e` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 263 | `73fF1MFU8hA` | `f#e` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 264 | `gUPGiOQ1tmQ` | `f#e` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 265 | `Nn7zKwnA5q0` | `f#e` | `0x12` | 1 | 0 | 0 | *(pendiente)* |

### `libSceVideodec2` (9 imports, 9 JMPREL)

| sym_idx | NID (11 chars) | Sufijo | st_info | JMPREL | RELA1 | RELA6 | Nombre resuelto (SHA-1) |
| ---: | --- | --- | --- | ---: | ---: | ---: | --- |
| 174 | `wJXikG6QFN8` | `w#t` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 175 | `jwImxXRGSKA` | `w#t` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 176 | `UvtA3FAiF4Y` | `w#t` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 177 | `RnDibcGCPKw` | `w#t` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 178 | `eD+X2SmxUt4` | `w#t` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 179 | `qqMCwlULR+E` | `w#t` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 180 | `CNNRoRYd8XI` | `w#t` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 181 | `852F5+q6+iM` | `w#t` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 182 | `l1hXwscLuCY` | `w#t` | `0x12` | 1 | 0 | 0 | *(pendiente)* |

### `libSceAgcDriver` (8 imports, 8 JMPREL)

| sym_idx | NID (11 chars) | Sufijo | st_info | JMPREL | RELA1 | RELA6 | Nombre resuelto (SHA-1) |
| ---: | --- | --- | --- | ---: | ---: | ---: | --- |
| 449 | `UglJIZjGssM` | `C#D` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 450 | `AhGvpITrf4M` | `C#D` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 451 | `gSRnr79F8tQ` | `C#D` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 452 | `w2rJhmD+dsE` | `C#D` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 465 | `X-Nm5KLREeg` | `C#D` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 466 | `W5z4eZrjEas` | `C#D` | `0x12` | 1 | 0 | 0 | `sceAgcDriverRegisterResource` |
| 467 | `XlNp7jzGiPo` | `C#D` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 468 | `MM4IZSEYytQ` | `C#D` | `0x12` | 1 | 0 | 0 | *(pendiente)* |

### `libSceNpCommerce` (8 imports, 8 JMPREL)

| sym_idx | NID (11 chars) | Sufijo | st_info | JMPREL | RELA1 | RELA6 | Nombre resuelto (SHA-1) |
| ---: | --- | --- | --- | ---: | ---: | ---: | --- |
| 54 | `uKTDW8hk-ts` | `W#W` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 55 | `DHmwsa6S8Tc` | `W#W` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 56 | `dsqCVsNM0Zg` | `W#W` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 57 | `0aR2aWmQal4` | `W#W` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 58 | `DfSCDRA3EjY` | `W#W` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 59 | `LR5cwFMMCVE` | `W#W` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 60 | `r42bWcQbtZY` | `W#W` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 61 | `m-I92Ab50W8` | `W#W` | `0x12` | 1 | 0 | 0 | *(pendiente)* |

### `libSceRtc` (8 imports, 8 JMPREL)

| sym_idx | NID (11 chars) | Sufijo | st_info | JMPREL | RELA1 | RELA6 | Nombre resuelto (SHA-1) |
| ---: | --- | --- | --- | ---: | ---: | ---: | --- |
| 46 | `NR1J0N7L2xY` | `l#j` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 47 | `ueega6v3GUw` | `l#j` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 48 | `8w-H19ip48I` | `l#j` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 49 | `zO9UL3qIINQ` | `l#j` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 50 | `18B2NS1y9UU` | `l#j` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 51 | `M1TvFst-jrM` | `l#j` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 404 | `bDEVVP4bTjQ` | `l#j` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 405 | `8Yr143yEnRo` | `l#j` | `0x12` | 1 | 0 | 0 | *(pendiente)* |

### `libSceNpTrophy2` (7 imports, 7 JMPREL)

| sym_idx | NID (11 chars) | Sufijo | st_info | JMPREL | RELA1 | RELA6 | Nombre resuelto (SHA-1) |
| ---: | --- | --- | --- | ---: | ---: | ---: | --- |
| 333 | `Gz1rmUZpROM` | `b#b` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 334 | `Bagshr7OQ6Q` | `b#b` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 335 | `d8P11CI40KE` | `b#b` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 336 | `sUXGfNMalIo` | `b#b` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 337 | `sysY2FHYff4` | `b#b` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 338 | `bIDov3wBu5Q` | `b#b` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 339 | `y3zHpdZO6ME` | `b#b` | `0x12` | 1 | 0 | 0 | *(pendiente)* |

### `libSceCoredump` (6 imports, 6 JMPREL)

| sym_idx | NID (11 chars) | Sufijo | st_info | JMPREL | RELA1 | RELA6 | Nombre resuelto (SHA-1) |
| ---: | --- | --- | --- | ---: | ---: | ---: | --- |
| 185 | `8zLSfEfW5AU` | `J#J` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 186 | `kK0DUW1Ukgc` | `J#J` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 187 | `Jrs7UUkGOFo` | `J#J` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 188 | `MEJ7tc7ThwM` | `J#J` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 644 | `Dbbkj6YHWdo` | `J#J` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 645 | `Uxqkdta7wEg` | `J#J` | `0x12` | 1 | 0 | 0 | *(pendiente)* |

### `libSceMsgDialog.native` (6 imports, 6 JMPREL)

| sym_idx | NID (11 chars) | Sufijo | st_info | JMPREL | RELA1 | RELA6 | Nombre resuelto (SHA-1) |
| ---: | --- | --- | --- | ---: | ---: | ---: | --- |
| 300 | `ePw-kqZmelo` | `S#S` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 301 | `lDqxaY1UbEo` | `S#S` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 302 | `b06Hh0DPEaE` | `S#S` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 303 | `6fIC3XKt2k0` | `S#S` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 304 | `HTrcDKlFKuM` | `S#S` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 305 | `Lr8ovHH9l6A` | `S#S` | `0x12` | 1 | 0 | 0 | *(pendiente)* |

### `libScePlayGoDialog` (6 imports, 6 JMPREL)

| sym_idx | NID (11 chars) | Sufijo | st_info | JMPREL | RELA1 | RELA6 | Nombre resuelto (SHA-1) |
| ---: | --- | --- | --- | ---: | ---: | ---: | --- |
| 266 | `fbigNQiZpm0` | `g#f` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 267 | `okgIGdr5Iz0` | `g#f` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 268 | `fECamTJKpsM` | `g#f` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 269 | `kHd72ukqbxw` | `g#f` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 270 | `Yb60K7BST48` | `g#f` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 271 | `wx9TDplJKB4` | `g#f` | `0x12` | 1 | 0 | 0 | *(pendiente)* |

### `libSceAcm` (5 imports, 5 JMPREL)

| sym_idx | NID (11 chars) | Sufijo | st_info | JMPREL | RELA1 | RELA6 | Nombre resuelto (SHA-1) |
| ---: | --- | --- | --- | ---: | ---: | ---: | --- |
| 533 | `ZIXln2K3XMk` | `A#B` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 534 | `jBgBjAj02R8` | `A#B` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 535 | `8fe55ktlNVo` | `A#B` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 536 | `RLN3gRlXJLE` | `A#B` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 537 | `u70oWo92SYQ` | `A#B` | `0x12` | 1 | 0 | 0 | *(pendiente)* |

### `libSceNetCtl` (5 imports, 5 JMPREL)

| sym_idx | NID (11 chars) | Sufijo | st_info | JMPREL | RELA1 | RELA6 | Nombre resuelto (SHA-1) |
| ---: | --- | --- | --- | ---: | ---: | ---: | --- |
| 10 | `obuxdTiwkF8` | `U#U` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 381 | `gky0+oaNM4k` | `U#U` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 382 | `uBPlr0lbuiI` | `U#U` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 383 | `UJ+Z7Q+4ck0` | `U#U` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 384 | `iQw3iQPhvUQ` | `U#U` | `0x12` | 1 | 0 | 0 | *(pendiente)* |

### `libSceSaveDataDialog.native` (5 imports, 5 JMPREL)

| sym_idx | NID (11 chars) | Sufijo | st_info | JMPREL | RELA1 | RELA6 | Nombre resuelto (SHA-1) |
| ---: | --- | --- | --- | ---: | ---: | ---: | --- |
| 113 | `s9e3+YpRnzw` | `n#l` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 114 | `4tPhsP6FpDI` | `n#l` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 115 | `KK3Bdg1RWK0` | `n#l` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 116 | `yEiJ-qqr6Cg` | `n#l` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 117 | `YuH2FA7azqQ` | `n#l` | `0x12` | 1 | 0 | 0 | *(pendiente)* |

### `libSceUserService` (5 imports, 5 JMPREL)

| sym_idx | NID (11 chars) | Sufijo | st_info | JMPREL | RELA1 | RELA6 | Nombre resuelto (SHA-1) |
| ---: | --- | --- | --- | ---: | ---: | ---: | --- |
| 70 | `j3YMu1MVNNo` | `u#s` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 71 | `CdWp0oHWGr0` | `u#s` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 72 | `fPhymKNvK-A` | `u#s` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 73 | `-sD02mFDBh4` | `u#s` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 78 | `yH17Q6NWtVg` | `u#s` | `0x12` | 1 | 0 | 0 | *(pendiente)* |

### `libSceAudioIn` (4 imports, 4 JMPREL)

| sym_idx | NID (11 chars) | Sufijo | st_info | JMPREL | RELA1 | RELA6 | Nombre resuelto (SHA-1) |
| ---: | --- | --- | --- | ---: | ---: | ---: | --- |
| 352 | `5NE8Sjc7VC8` | `F#G` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 353 | `BohEAQ7DlUE` | `F#G` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 354 | `X+4jdIS75P0` | `F#G` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 355 | `LozEOU8+anM` | `F#G` | `0x12` | 1 | 0 | 0 | *(pendiente)* |

### `libSceErrorDialog` (4 imports, 4 JMPREL)

| sym_idx | NID (11 chars) | Sufijo | st_info | JMPREL | RELA1 | RELA6 | Nombre resuelto (SHA-1) |
| ---: | --- | --- | --- | ---: | ---: | ---: | --- |
| 296 | `I88KChlynSs` | `K#K` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 297 | `9XAxK2PMwk8` | `K#K` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 298 | `M2ZF-ClLhgY` | `K#K` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 299 | `WWiGuh9XfgQ` | `K#K` | `0x12` | 1 | 0 | 0 | *(pendiente)* |

### `libSceGameUpdate` (4 imports, 4 JMPREL)

| sym_idx | NID (11 chars) | Sufijo | st_info | JMPREL | RELA1 | RELA6 | Nombre resuelto (SHA-1) |
| ---: | --- | --- | --- | ---: | ---: | ---: | --- |
| 281 | `UvcvKaFvupA` | `M#M` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 282 | `LYVV9z8+owM` | `M#M` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 283 | `bcCyjHN5sn0` | `M#M` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 289 | `YJtKLttI9fM` | `M#M` | `0x12` | 1 | 0 | 0 | *(pendiente)* |

### `libSceWebBrowserDialog` (4 imports, 4 JMPREL)

| sym_idx | NID (11 chars) | Sufijo | st_info | JMPREL | RELA1 | RELA6 | Nombre resuelto (SHA-1) |
| ---: | --- | --- | --- | ---: | ---: | ---: | --- |
| 368 | `jqb7HntFQFc` | `0#w` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 369 | `FraP7debcdg` | `0#w` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 370 | `h1dR-t5ISgg` | `0#w` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 371 | `ocHtyBwHfys` | `0#w` | `0x12` | 1 | 0 | 0 | *(pendiente)* |

### `libSceNpAuth` (3 imports, 3 JMPREL)

| sym_idx | NID (11 chars) | Sufijo | st_info | JMPREL | RELA1 | RELA6 | Nombre resuelto (SHA-1) |
| ---: | --- | --- | --- | ---: | ---: | ---: | --- |
| 284 | `6bwFkosYRQg` | `V#V` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 285 | `RdsFVsgSpZY` | `V#V` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 286 | `H8wG9Bk-nPc` | `V#V` | `0x12` | 1 | 0 | 0 | *(pendiente)* |

### `libSceNpEntitlementAccess` (3 imports, 3 JMPREL)

| sym_idx | NID (11 chars) | Sufijo | st_info | JMPREL | RELA1 | RELA6 | Nombre resuelto (SHA-1) |
| ---: | --- | --- | --- | ---: | ---: | ---: | --- |
| 63 | `lPDO62PpJIA` | `X#X` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 65 | `jO8DM8oyego` | `X#X` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 340 | `xddD23+8TfQ` | `X#X` | `0x12` | 1 | 0 | 0 | *(pendiente)* |

### `libSceNpGameIntent` (3 imports, 3 JMPREL)

| sym_idx | NID (11 chars) | Sufijo | st_info | JMPREL | RELA1 | RELA6 | Nombre resuelto (SHA-1) |
| ---: | --- | --- | --- | ---: | ---: | ---: | --- |
| 191 | `jEIXUAr9XE8` | `Y#Y` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 192 | `rPl0INNc-M8` | `Y#Y` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 216 | `m87BHxt-H60` | `Y#Y` | `0x12` | 1 | 0 | 0 | *(pendiente)* |

### `libSceAppContent` (2 imports, 2 JMPREL)

| sym_idx | NID (11 chars) | Sufijo | st_info | JMPREL | RELA1 | RELA6 | Nombre resuelto (SHA-1) |
| ---: | --- | --- | --- | ---: | ---: | ---: | --- |
| 64 | `R9lA82OraNs` | `E#F` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 66 | `99b82IKXpH4` | `E#F` | `0x12` | 1 | 0 | 0 | *(pendiente)* |

### `libScePosix` (2 imports, 2 JMPREL)

| sym_idx | NID (11 chars) | Sufijo | st_info | JMPREL | RELA1 | RELA6 | Nombre resuelto (SHA-1) |
| ---: | --- | --- | --- | ---: | ---: | ---: | --- |
| 529 | `lLMT9vJAck0` | `h#J` | `0x12` | 1 | 0 | 0 | `clock_gettime` |
| 532 | `4n51s0zEf0c` | `h#J` | `0x12` | 1 | 0 | 0 | *(pendiente)* |

### `libSceRazorCpu` (2 imports, 2 JMPREL)

| sym_idx | NID (11 chars) | Sufijo | st_info | JMPREL | RELA1 | RELA6 | Nombre resuelto (SHA-1) |
| ---: | --- | --- | --- | ---: | ---: | ---: | --- |
| 431 | `uZrOwuNJX-M` | `k#i` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 432 | `YpkGsMXP3ew` | `k#i` | `0x12` | 1 | 0 | 0 | *(pendiente)* |

### `libSceShare` (2 imports, 2 JMPREL)

| sym_idx | NID (11 chars) | Sufijo | st_info | JMPREL | RELA1 | RELA6 | Nombre resuelto (SHA-1) |
| ---: | --- | --- | --- | ---: | ---: | ---: | --- |
| 76 | `nBDD66kiFW8` | `o#m` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 77 | `7QZtURYnXG4` | `o#m` | `0x12` | 1 | 0 | 0 | *(pendiente)* |

### `libSceSsl` (2 imports, 2 JMPREL)

| sym_idx | NID (11 chars) | Sufijo | st_info | JMPREL | RELA1 | RELA6 | Nombre resuelto (SHA-1) |
| ---: | --- | --- | --- | ---: | ---: | ---: | --- |
| 154 | `hdpVEUDFW3s` | `p#n` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 189 | `TDfQqO-gMbY` | `p#n` | `0x12` | 1 | 0 | 0 | *(pendiente)* |

### `libSceSysmodule` (2 imports, 2 JMPREL)

| sym_idx | NID (11 chars) | Sufijo | st_info | JMPREL | RELA1 | RELA6 | Nombre resuelto (SHA-1) |
| ---: | --- | --- | --- | ---: | ---: | ---: | --- |
| 53 | `g8cM39EUZ6o` | `q#o` | `0x12` | 1 | 0 | 0 | `sceSysmoduleLoadModule` |
| 108 | `eR2bZFAAU0Q` | `q#o` | `0x12` | 1 | 0 | 0 | `sceSysmoduleUnloadModule` |

### `libSceVideoOutVrrStatus` (2 imports, 2 JMPREL)

| sym_idx | NID (11 chars) | Sufijo | st_info | JMPREL | RELA1 | RELA6 | Nombre resuelto (SHA-1) |
| ---: | --- | --- | --- | ---: | ---: | ---: | --- |
| 132 | `kP2L8t3j-aM` | `y#u` | `0x12` | 1 | 0 | 0 | *(pendiente)* |
| 137 | `gWT7X8H0bYs` | `y#u` | `0x12` | 1 | 0 | 0 | *(pendiente)* |

### `libSceCommonDialog` (1 imports, 1 JMPREL)

| sym_idx | NID (11 chars) | Sufijo | st_info | JMPREL | RELA1 | RELA6 | Nombre resuelto (SHA-1) |
| ---: | --- | --- | --- | ---: | ---: | ---: | --- |
| 183 | `uoUpLGNkygk` | `I#I` | `0x12` | 1 | 0 | 0 | *(pendiente)* |

### `libSceGameLiveStreaming` (1 imports, 1 JMPREL)

| sym_idx | NID (11 chars) | Sufijo | st_info | JMPREL | RELA1 | RELA6 | Nombre resuelto (SHA-1) |
| ---: | --- | --- | --- | ---: | ---: | ---: | --- |
| 75 | `kvYEw2lBndk` | `L#L` | `0x12` | 1 | 0 | 0 | *(pendiente)* |

### `libSceHttp2` (1 imports, 1 JMPREL)

| sym_idx | NID (11 chars) | Sufijo | st_info | JMPREL | RELA1 | RELA6 | Nombre resuelto (SHA-1) |
| ---: | --- | --- | --- | ---: | ---: | ---: | --- |
| 156 | `3JCe3lCbQ8A` | `O#O` | `0x12` | 1 | 0 | 0 | *(pendiente)* |

### `libSceOpenPsId` (1 imports, 1 JMPREL)

| sym_idx | NID (11 chars) | Sufijo | st_info | JMPREL | RELA1 | RELA6 | Nombre resuelto (SHA-1) |
| ---: | --- | --- | --- | ---: | ---: | ---: | --- |
| 67 | `DLORcroUqbc` | `d#J` | `0x12` | 1 | 0 | 0 | *(pendiente)* |

### `libSceRandom` (1 imports, 1 JMPREL)

| sym_idx | NID (11 chars) | Sufijo | st_info | JMPREL | RELA1 | RELA6 | Nombre resuelto (SHA-1) |
| ---: | --- | --- | --- | ---: | ---: | ---: | --- |
| 531 | `PI7jIZj4pcE` | `j#h` | `0x12` | 1 | 0 | 0 | *(pendiente)* |

### `libSceUserServicePlatformPrivacyWs1` (1 imports, 1 JMPREL)

| sym_idx | NID (11 chars) | Sufijo | st_info | JMPREL | RELA1 | RELA6 | Nombre resuelto (SHA-1) |
| ---: | --- | --- | --- | ---: | ---: | ---: | --- |
| 105 | `D-CzAxQL0XI` | `v#s` | `0x12` | 1 | 0 | 0 | *(pendiente)* |

## 4. Apéndice: `libSceAgcDriver` (importado por `fakelib/libSceAgc.sprx`, 29 NIDs)

| # | NID (11 chars) | Sufijo | st_info | Nombre resuelto (SHA-1) |
| ---: | --- | --- | --- | --- |
| 1 | `VhLnEiTuuWo` | `A#B` | `0x12` | *(pendiente)* |
| 2 | `-vc-xL+G8u0` | `A#B` | `0x12` | *(pendiente)* |
| 3 | `zmw2uVSEj94` | `A#B` | `0x12` | *(pendiente)* |
| 4 | `+b34-CLWc0s` | `A#B` | `0x12` | *(pendiente)* |
| 5 | `LEnn-4ARRJM` | `A#B` | `0x12` | *(pendiente)* |
| 6 | `2PrsbRYyZi4` | `A#B` | `0x12` | *(pendiente)* |
| 7 | `cwbxjPSJ7WQ` | `A#B` | `0x12` | `sceAgcDriverSetFlip` |
| 8 | `0MtUJ3BpGhE` | `A#B` | `0x12` | *(pendiente)* |
| 9 | `u8BkdHb1+Po` | `A#B` | `0x12` | *(pendiente)* |
| 10 | `gyVTZWyySpM` | `A#B` | `0x12` | *(pendiente)* |
| 11 | `UM9b9NunSrE` | `A#B` | `0x12` | *(pendiente)* |
| 12 | `WNyjOWq8-Vk` | `A#B` | `0x12` | *(pendiente)* |
| 13 | `i6bfTi13ApA` | `A#B` | `0x12` | *(pendiente)* |
| 14 | `k8rLr8nq-hE` | `A#B` | `0x12` | *(pendiente)* |
| 15 | `AU87qNukGi4` | `A#B` | `0x12` | *(pendiente)* |
| 16 | `aCfbPzyjU90` | `A#B` | `0x12` | *(pendiente)* |
| 17 | `kAPt2J4U3v8` | `A#B` | `0x12` | *(pendiente)* |
| 18 | `oFb2hMcoJa4` | `A#B` | `0x12` | *(pendiente)* |
| 19 | `xDPdCurOujQ` | `A#B` | `0x12` | *(pendiente)* |
| 20 | `KtIXf8La96k` | `A#B` | `0x12` | *(pendiente)* |
| 21 | `UM8rn9hRWrY` | `A#B` | `0x12` | *(pendiente)* |
| 22 | `lYz7vbL4W4A` | `A#B` | `0x12` | *(pendiente)* |
| 23 | `nR6xhiFsOoc` | `A#B` | `0x12` | *(pendiente)* |
| 24 | `SFB48L57OKQ` | `A#B` | `0x12` | *(pendiente)* |
| 25 | `gSRnr79F8tQ` | `A#B` | `0x12` | *(pendiente)* |
| 26 | `yuO+lNrj+Do` | `A#B` | `0x12` | *(pendiente)* |
| 27 | `Um-jkyDy9rI` | `A#B` | `0x12` | *(pendiente)* |
| 28 | `HMnVBVUyajk` | `A#B` | `0x12` | *(pendiente)* |
| 29 | `+ADiO6FQvEA` | `A#B` | `0x12` | *(pendiente)* |
