# SIGUIENTE_PASO — Fase 3: Shader lifter RDNA2 -> SPIR-V 1.6 y pipeline cache en 3 etapas

## Objetivo

Ampliar `rust/shader-lifter` para traducir subconjuntos reales de ISA RDNA2 (PS5) a módulos SPIR-V 1.6 válidos y conectar la compilación de pipelines Vulkan 1.3 con el `PipelineCacheManager` en sus 3 etapas (`ColdPrecompile`, `LoadingScreen`, `AsyncBackground`), apoyándose en `VK_EXT_descriptor_buffer` y los stubs HLE gráficos (`libSceAgc` / `libSceAgcDriver`).

## Pasos concretos

1. **Decodificador e IR de instrucciones RDNA2 (`rust/shader-lifter`):**
   - Ampliar la decodificación de instrucciones RDNA2 de 32 y 64 bits (SOP1/SOP2/SOPC/SOPK, VOP1/VOP2/VOP3, SMRD/MUBUF/IMG, `s_waitcnt`, `exp` y `s_endpgm`) hacia una representación intermedia tipada.
   - Emitir módulos SPIR-V 1.6 completos (capacidades `Shader`, `PhysicalStorageBufferAddresses`, entradas/salidas de etapa, bindings descriptor buffer y cuerpo de instrucciones) validando encabezados, IDs y flujo de control.

2. **Compilación y caché de pipelines en 3 etapas (`cpp/vk-cache/` + `cpp/gpu-vk/`):**
   - Conectar `PipelineCacheManager` con la creación real de `VkShaderModule` y pipelines gráficos/compute Vulkan 1.3 (Dynamic Rendering).
   - Implementar la planificación por etapas `ColdPrecompile` (precarga offline/arranque), `LoadingScreen` (lotes prioritarios en pantallas de carga) y `AsyncBackground` (compilación asíncrona sin tartamudeo) persistiendo en `cache/pipelines.vkcache`.

3. **Puente gráfico `libSceAgc` / `libSceAgcDriver` -> Vulkan 1.3 (`rust/hle` + `rust/ffi`):**
   - Exponer métricas de shaders traducidos y pipelines cacheados en el reporte FFI hacia `cpp/main.cpp`, manteniendo la barandilla de solo lectura sobre el juego y sin ejecutar `e_entry` hasta Fase 4.

## Criterios de salida de Fase 3

- `rust/shader-lifter` traduce programas RDNA2 representativos (compute y vertex/fragment mínimos) a SPIR-V 1.6 válido aceptado por `vkCreateShaderModule` bajo `VK_LAYER_KHRONOS_validation`.
- `PipelineCacheManager` ejercita las 3 etapas (`ColdPrecompile`, `LoadingScreen`, `AsyncBackground`) creando y persistiendo pipelines reales en `cache/pipelines.vkcache`.
- `cargo test --workspace` y `scripts\build.cmd --run` en verde con código de salida `0`, `0` warnings de `VK_LAYER_KHRONOS_validation` y `SMOKE TEST OK`.
