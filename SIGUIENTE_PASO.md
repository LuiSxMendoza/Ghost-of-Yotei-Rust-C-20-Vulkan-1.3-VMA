# SIGUIENTE_PASO — Fase 16: Escritura GPU en Compute (`storageImage` / `MUBUF` RW) y Encadenado de Render Targets Intermedios hacia `CB0`

## Punto de partida exacto (cierre de Fase 15)

Al cierre de la Fase 15, `yotei-vk` cuenta con:

- **Constantes `SMEM`/SRT completas y `22/95` pipelines invitados RDNA2 estables en Vulkan 1.3:** `Set 0` ampliado a 3 bindings (`V#` SSBO 64 KiB + `T#`/`S#` sampler + `SMEM`/SRT SSBO 4 KiB), `LIFTER_ABI_VERSION=4`, `MimgOp::SampleExt(33..=63)`, preservación de `VertexIndex` en multi-`MUBUF`, interfaz `Output Location 0..=3` + single-RT `Color(0)`, colas cronológicas PM4 de 256 eventos con `blend_enable`/`cull_mode`/`cb0_cleared_before`, retiro diferido de `Cb0Surface`, acumulación `LOAD_OP_LOAD` y encadenamiento GPU-to-GPU `cb0_surface_cache_ -> rdna2_tex_image_`.
- **Validación y audio sin regresiones:** `73/73` tests Rust (validados con `spirv-val.exe --target-env vulkan1.3`), 4 puertas Debug en verde con `validation_msgs=0`, y Release 120 s con `13.649` frames (`pm4_draws_vk=12.364`, `pm4_dispatches_vk=70.436`, `guest_pipes=22/95`, `pm4_desc_binds=82.800`), `AudioOut2 nonzero=3.067`, `peak=0.533`, `at9_sf_ok=4.085` y `WASAPI drops=0`.
- **Diagnóstico aislado en `phase15_cb0_capture.png`:** al filtrar las texturas auxiliares `1x1` (`0x50091c0800`), `PS=0x80003f9b00` dejó de emitir gris plano `(166,166,166)` y pasó a negro `(0,0,0)` porque las texturas 2D que muestrea (`0x5000860000`, `0x5002870000`, `0x50a70ab000`) son render targets escritos en GPU por Compute Shaders (`MimgOp::Store`) o pases previos con `cb0=0x0`.

## Pasos concretos de Fase 16

1. **Habilitar escritura GPU en `rust/shader-lifter/` para Compute Shaders:**
   - Emitir `OpTypeImage` (`StorageImage` / `RGBA16F` o `RGBA8`) + `OpImageWrite` para `MimgOp::Store` y SSBO de lectura/escritura para `MubufOp::StoreDword*` en Compute Shaders (incrementando `LIFTER_ABI_VERSION`).
   - Validar con `spirv-val.exe --target-env vulkan1.3` sobre los Compute Shaders reales capturados (`(480,270,1)`, `(240,135,1)`, `(120,68,1)`).
2. **Registrar y poblar superficies intermedias en el GPU Surface Cache (`pm4.rs` + `vk_swapchain.cpp`):**
   - Decodificar todos los destinos `T#` de escritura de Compute Shaders y los registros de render target Oberon en draws con `cb0=0x0`.
   - Crear/enlazar dichas superficies (`0x5000860000`, `0x5002870000`, `0x50a70ab000`) como `VK_IMAGE_USAGE_STORAGE_BIT | SAMPLED_BIT | COLOR_ATTACHMENT_BIT` en `VkSwapchain` con barreras `synchronization2` CS -> FS para que `PS=0x80003f9b00` muestree contenido real no uniforme.
3. **Verificar UI/menú no uniforme y pulido residual de audio (`inst=2`):**
   - Confirmar en `phase16_cb0_capture.png` variación espacial real (`unique_rgb > 1`, `non_dominant > 0`) e interacción vía `libScePad` (`Cross`/`Enter`), manteniendo `WASAPI drops=0` y revisando los superframes restantes de `inst=2` (`ch_cfg=7`).

## Criterios de salida de Fase 16

- Captura PNG de `CB0` post-splash con geometría/UI no uniforme real (`unique_rgb > 1`, `non_dominant > 0`).
- Cero regresiones en audio ATRAC9/WASAPI (`drops=0`, `peak ~0.53`), `validation_msgs=0`, `fallbacks=0`, `writes_rejected=0`, `cargo test --workspace` + 4 puertas Debug + Release 120 s en verde.
