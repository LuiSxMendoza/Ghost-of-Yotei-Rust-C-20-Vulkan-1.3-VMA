Compactaciones: 0/4 | Ciclo: 127 | Actualizado: 2026-12-28 12:17

# SESION_ACTUAL: Punto de partida Fase 28 (sobre `pre-v0.28`)

## 1. Proceso activo

- Corte de version `pre-v0.28` (cierre de Fase 27) publicado sobre `master`; sesion limpia lista para iniciar la Fase 28 segun `SIGUIENTE_PASO.md`.

## 2. Pendientes

- Draws indirectos `0x24`/`0x25` (`ind_ssbo`/`ind_miss`) y reduccion de `undrained_drops` de compute en corridas largas calientes.
- Pases Null-PS Z-only (`ps_pgm == 0`, `0x5002870000`) y productores G-Buffer (`0x5052bd0000`..`0x5056b90000`, `cs=0x80003d5e00`).
- Texturas e iluminacion HDR `BC6H` y validacion de `mip0_byte_offset` sobre atlas `BC7` (`atlas_91e72c0000`).

## 3. Informacion recabada

- Baseline `pre-v0.28`: `LIFTER_ABI_VERSION=31` (`abi=0xd6a05775919bd395`), `cargo test --workspace` 139/139 (`11 + 77 + 16 + 35`, 0 fallos, 0 warnings), Debug Gates 1..4 `EXIT=0` (`Validation: ON`, `validation_msgs=0`), Release build 0 warnings.
- Release 160 s caliente (`p27_final_rel_160s_warm.log`): `EXIT=0`, `VFS unique=6402` (6.31 GB), `flips=8267`, `frames=6423`, `swaps=6148`, `pm4_draws_vk=107653`, `pm4_dispatches_vk=431160` (`ind_ssbo=5180`, `ind_miss=5420`), `undrained_drops=(206805, 1639724, 67957)`, `guest_pipes=122/122+cs=165/165`, `WASAPI drops=0`, `underruns=9`, `snap_miss=(0,0)`, `validation_msgs=0`.
- Captura `CB0` (`G:\Ghost of Yotei\phase21_cb0_capture.png`): `3840x2160`, `va=0x5007190000`, `unique_rgb=901`, `bright_bbox=(1369, 624, 2469, 1519)`, texto SDF 100% legible e icono `BC3` con alfa limpio.

## 4. Descartado

- Error en `PsDetileGeom`/`ps_standard_offset` (`Standard4KB` 1 BPP `sw_mode=5`) y en `rust/shader-lifter/`.
- `SwitchToThread()` en lotes offscreen (dispara `WASAPI underruns` a 201 frente a 9 con `Sleep(1)`).
- 4K incondicional en intermedias y pool `vs_srt_vb` de 128 MiB.

## 5. Confirmado

- `BLK-093`: ventana ISA `+4096 B`, pool compacto `vs_srt_vb` (256 slots / 8 MiB) sin `staged_ro_ssbo_map`, `Rdna2ImageDesc::mip0_byte_offset` (`dw5[7:4]`) y preservacion alfa en `BC1`/`BC2`/`BC3`/`BC7` resuelven texto UI SDF e icono X.
- `BLK-094`: `IT_NOP` `"FLIP"` + `flip_fb_va` con fallback a 2 dwords, corte `compute_drain_batch_cutoff` al ultimo `FLIP <= cutoff`, lotes offscreen `!present_commit` y `Sleep(1)` estabilizan Ruta 1B y `WASAPI underruns=9`.
- `BLK-095`: 4K selectivo en presentables, intermedias 1080p, escalado proporcional `vp`/`sc` (`CCW` + `-H`) y LRU `evict_one_lru_depth_surface` alinean el viewport sin disparar VRAM.

## 6. Cambios aplicados

- Corte `pre-v0.28` sincronizado en `CHANGELOG.md`, `ESTADO_PROYECTO.md`, `README.md`, `BLOQUEOS_SUPERADOS.md`, `SIGUIENTE_PASO.md`, `SESION_ACTUAL.md` y `docs/phase27_ui_detile_present_sync_viewport_report.md`.