Compactaciones: 3/4 | Ciclo: 97 | Actualizado: 2026-12-24 13:54

# SESION_ACTUAL — Fase 23 Bloque 1 cerrado (listo para Bloque 2)

## 1. Proceso activo

- Fase 23 Bloque 1 completado y validado localmente sobre `pre-v0.23` (`d4b0035`, `master`, sin push ni tag).
- Siguiente paso: Fase 23 Bloque 2 (intercalado `draw <-> dispatch` por `op_seq`, diagnostico `DB_Z_INFO=0x0` y `CB_BLEND1..7_CONTROL`).

## 2. Pendientes

- Delegar diseno de intercalado `draw <-> dispatch` por `op_seq` a `@arquitecto` (`ask_antigravity.ps1`).
- Diagnosticar `DB_Z_INFO=0x0` (`DIAGNOSTICO PARCIAL`) y evaluar `CB_BLEND1..7_CONTROL` por MRT.
- Higiene secundaria: eviccion LRU en `cb0_surface_cache_` (`256u`), alineacion de reset de slots en `render_frame()`, revision de `ind_miss` aguas arriba.
- Para el cierre completo de Fase 23 (`pre-v0.24`): 4 puertas Debug secuenciales, Release 120 s sin traza y actualizacion de `ESTADO_PROYECTO.md`/`CHANGELOG.md`/`README.md`.

## 3. Informacion recabada

- ABI vigente: `LIFTER_ABI_VERSION=22` (`abi=0x7881d0e6f7692661`, `:uav2d-fmt-unk`, `shaderStorageImageWriteWithoutFormat = VK_TRUE`).
- Informe de fase: `docs/phase23_mrt_hdr_formats_and_opseq_report.md`; bloqueo resuelto: `BLK-071` en `BLOQUEOS_SUPERADOS.md`.
- Baseline validado Bloque 1:
  - `cargo test --workspace`: `106/106` (`8+55+16+27`), `0` warnings.
  - Debug `--run` (`p23_b1_fix_debug_run.log`): `EXIT=0`, `Validation: ON`, `[SelfCheck] cb_format=OK`, `SMOKE TEST OK`.
  - Debug `--boot-window-smoke` caliente (`p23_b1_fix_debug_win_smoke.log`): `EXIT=0`, `YVKC hit: 3745760 B`, `frames=734`, `cb0_surfaces=108`, `guest_pipes=25/25+cs=87/87`, `undrained_drops=(0,0,0)`, `snap_miss=(0,0)`, `cap_drops=(0,0)`, `validation_msgs=0`.
  - Release build (`p23_b1_fix_release_build.log`): `EXIT=0`, `0` warnings.
  - Release 45 s (`p23_b1_fix_release_win45s.log`): `EXIT=0`, `frames=4639`, `cb0_blits=2342`, `cb0_surfaces=117`, `guest_pipes=25/25+cs=95/95`, `WASAPI drops=0` (`pushed=1691648 played=1691648`), `underruns=212`, `undrained_drops=(0,0,0)`, `snap_miss=(0,0)`, `cap_drops=(0,0)`, `validation_msgs=0`.
  - Captura CB0 HDR (`fmt=RGBA16_SFLOAT`): `nonzero_pixels=2027177/2073600`, `linear_nonzero=2073600`, `non_dominant=96851 [4.67067%]`, `unique_rgb=3`, `dom_rgb=(2,2,2)`, `min_lin=-0.000691891`, `max_lin=0.000531197`.

## 4. Descartado

- `R8G8B8A8_UNORM` como formato unico de CB0/MRT (cuantizaba a cero valores `{0,1,2}` sRGB `<= 0.000607` lineal).
- Cuantizacion como causa de los `46423` pixeles negros en la captura HDR: son valores lineales negativos clampeados a `0` al convertir a sRGB.
- `undrained_drops=(0,1346,0)` en `p23_b1_debug_win_smoke.log`: artefacto de compilacion en frio ABI v22 (desaparecio en caliente).
- `WASAPI drops=2400` en `p23_b1_release_win45s.log`: causado por escrituras escalares de 16 bits a staging WC y flush `VK_WHOLE_SIZE` (eliminado al usar buffer `thread_local` cacheable + `memcpy` + flush acotado).

## 5. Confirmado

- La auditoria `git diff` de `@arquitecto` detecto 5 defectos reales + staging WC (`BLK-071`), todos corregidos y revalidados.
- `binding 3` (`image2D[8]`) con `IMAGE_FORMAT_UNKNOWN` y `CAPABILITY_STORAGE_IMAGE_WRITE_WITHOUT_FORMAT = 56` coexiste limpiamente con superficies `RGBA16_SFLOAT` y `validation_msgs=0`.

## 6. Cambios aplicados

- Rust: `rust/hle/src/pm4.rs`, `rust/shader-lifter/src/{cache_key,spirv_emit,lib}.rs`.
- C++: `cpp/gpu-vk/vk_context.cpp`, `cpp/gpu-vk/vk_cb_format.hpp` (nuevo), `cpp/gpu-vk/vk_lifted_pipeline.{hpp,cpp}`, `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`, `cpp/main.cpp`.
- Docs: `docs/phase23_mrt_hdr_formats_and_opseq_report.md`, `BLOQUEOS_SUPERADOS.md` (`BLK-071`), `SIGUIENTE_PASO.md`, `SESION_ACTUAL.md`, `Reporte fin de Fase.MD` (gitignored).
- Checkpoint commit pendiente de ejecutar en esta secuencia (sin push ni tag).
