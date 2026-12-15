# Informe de Reconocimiento de Shaders y Pipeline — Fase 3 (`yotei-vk`, PPSA26344)

> Documento generado en modo **solo lectura estricta** sobre `H:\PC Ports Rooms\PS5\Ghost of Yotei\Data\`. No contiene activos ni binarios del juego; únicamente registra metadatos estructurales, cadenas de ingeniería de gráficos y métricas del lifter RDNA2 -> SPIR-V 1.6 implementado en `yotei-vk`.

---

## 1. Hallazgos en binarios PS5 (`eboot.bin` y `fakelib/`)

### 1.1 `eboot.bin` (`39,327,606` bytes, SELF `0x1D3D154F`, SDK `0x09040001` / 9.04)

- **API gráfica exclusiva PS5 (`libSceAgc`):** en las tablas dinámicas e identificadores internos de `eboot.bin` no aparece ninguna referencia a `Gnm` (PS4); toda la pila gráfica apunta a **AGC (RDNA2 / GFX10.3)**:
  - Cadenas de librería detectadas: `libSceAgc`, `libSceAgcDriver`, `libSceAgc_lto`, `libSceAgcGpuAddress_lto`, `libSceAgc_stub_weak`, `libSceAgcDriver_stub_weak`.
  - Imports dinámicos registrados en `docs/phase2_nid_catalog.md`:
    - `libSceAgc`: **71 NIDs** (`71 JMPREL`).
    - `libSceAgcDriver`: **8 NIDs** directos (`8 JMPREL`, incluyendo `W5z4eZrjEas` -> `sceAgcDriverRegisterResource`) + **29 NIDs** importados por `fakelib/libSceAgc.sprx` (incluyendo `cwbxjPSJ7WQ` -> `sceAgcDriverSetFlip`; 1 NID común `gSRnr79F8tQ`).
- **Cadenas del subsistema de shaders en el motor (Sucker Punch):**
  - Estructuras de shader/usuario: `m_vertex_shader`, `m_vertex_shader_shader`, `m_vertex_shader_user_data`, `m_triangle_shader`, `m_triangle_shader_shader`, `m_triangle_shader_user_data`, `geometry_config_as_shader_mesh_t`, `GeometryShaderMeshConfig`.
  - Soporte de Mesh / Compute / Fan Decompression: `psr_decompress_compute_fan_node_shader_mesh_0..3`, `psr_decompress_compute_fan_node_trinity_shader_mesh_0`.
  - Gestión y live-edit / swap: `all_shaders`, `background_shader`, `FunctionShader`, `FunctionShaderResourceUsage`, `CShaderSwapDictionary`, `SShaderSwapDictionaryData`, `SShader`, `SShaderDecal`, `SShaderUI`, `SetShader`, `SetShaderForNamedGeom`, `SetShaderSwapGroup`, `ReplaceShader`, `ReplaceShaderProxy`, `DevShaderLiveEdit`.

### 1.2 `fakelib/libSceAgc.sprx` y `fakelib/libSceAgcDriver.sprx`

- `fakelib/libSceAgc.sprx`: `326,617` bytes, magic `0xEEF51454` (`54 14 F5 EE` — contenedor SELF/SPRX comprimido/cifrado PS5).
- `fakelib/libSceAgcDriver.sprx`: `122,383` bytes, magic `0xEEF51454`.
- En la raíz de `Data/` también residen copias de `libSceAgc.sprx` (`326,617` B), `libSceAgcDriver.sprx` (`122,383` B) y `libScePsml.sprx` (`1,524,286` B).

---

## 2. Hallazgos en paquetes de shaders (`Data/cache_ps5/` y `.xpps`)

- Total de archivos `.xpps` detectados en `Data/`: **8,956 archivos**.
- Paquete central de shaders localizado en `Data/cache_ps5/`:
  - **`all_shaders.xpps`** (`4,325,956` bytes):
    - Magic de cabecera: `KCAP` (`0x5041434B`).
    - Descriptor de secciones en `+0x40`: `sec0 = [0x50, +0x1314]` (`4,884` B) y `sec1 = [0x1364, +0x41eee0]` (`4,320,992` B); `0x1364 + 0x41eee0 = 4,325,956` bytes exactos.
    - Al inicio de `sec1` (`0x1364`) figuran los valores `u32` `647` (`0x287`) y `647` (`0x287`), seguidos de una tabla de `647` entradas (`u64`) que concluye en `0x27a4`.
    - El bloque posterior presenta baja entropía inicial (`2.126 bits/byte` en los primeros 4 KiB tras la tabla) y no muestra cabeceras estándar sin empaquetar (`zstd`, `lz4`, `zlib`, `oodle`) en los primeros 16 KiB, lo que indica un formato propietario `KCAP` propio del motor (que se abordará en la fase dedicada a descompresión/VFS de `.xpps` antes de inyectar shaders reales del juego).
  - **`all_shaders.texmeshman`** (`426,576` bytes):
    - Magic de cabecera: `FNMS` (`0x534D4E46`).
    - Contiene referencias en claro a LUTs y texturas auxiliares usadas por los shaders (`melanin_lut.psd`, `ambspecbrdflut3d.dds.0.sps`, etc.).

---

## 3. Arquitectura implementada en Fase 3 (`yotei-vk`)

### 3.1 Traductor RDNA2 (GFX10.3) -> IR SSA -> SPIR-V 1.6 (`rust/shader-lifter`)

| Módulo | Responsabilidad |
| --- | --- |
| `rdna2_decode.rs` | Decodificador real de ISA RDNA2 de 32 y 64 bits (palabras literales inline y `0xFF`, `SOPP`, `SOPK`, `SOP2`, `SOP1`, `SOPC`, `VOP1`, `VOP2`, `VOP3A/B`, `EXP` para `pos0`, `param0..N`, `mrt0`). Nunca hace `panic` ante opcodes desconocidos o truncados. |
| `ir.rs` | Construcción de IR tipado en forma SSA (`IrModule`, `IrInst`, `IrType`, `ValueId`) modelando SGPR (`s0..s105`), VGPR (`v0..v255`), `SCC`/`VCC`, `PushConstant` de 16 bytes (`s0..s3`), `VertexIndex` (`v0`), `FragCoord` (`v0..v3`) y exportaciones `EXP`. |
| `spirv_emit.rs` | Emisor binario SPIR-V 1.6 (`OpCapability Shader`, `OpExtInstImport "GLSL.std.450"`, `OpMemoryModel Logical GLSL450`, interfaz completa en `OpEntryPoint`, `PushConstant` y `BuiltIn`/`Location`). Validado formalmente con `spirv-val.exe --target-env vulkan1.3`. |
| `rdna2_asm.rs` | Ensamblador compacto de pruebas unitarias para generar bytecode RDNA2 real de `Vertex` (35 insts, 2 `EXP`), `Fragment` (10 insts, 1 `EXP` MRT0) y `Compute` (4 insts). |
| `cache_key.rs` | Clave determinista FNV-1a 64-bit por `(etapa, bytes_isa)` + `LIFTER_ABI_HASH` (`0xfa404a25bcea4e37`) para invalidación automática de caché ante cambios de ABI. |

### 3.2 FFI y pipeline Vulkan 1.3 (`rust/ffi`, `cpp/vk-cache`, `cpp/gpu-vk`)

- **FFI (`yotei_core`):** añade `YoteiShaderStage`, `YoteiLiftStats`, `yotei_lifter_abi_hash()`, `yotei_lift_shader_stage()`, `yotei_sample_rdna2_shader()` y conserva `yotei_lift_shader()` produciendo un módulo SPIR-V 1.6 completo (`102` palabras para `s_endpgm`).
- **Caché de 3 etapas (`cpp/vk-cache/`):**
  - Cabecera `YvkcHeader` (`"YVKC"`, `48` bytes) con `version`, `lifter_abi_hash`, `vendorID`, `deviceID` y `pipelineCacheUUID`.
  - Pool acotado de hasta 4 workers; cada worker compila sobre una `VkPipelineCache` temporal y fusiona vía `vkMergePipelineCaches` bajo `std::mutex`.
  - Etapas ejecutadas en `cpp/main.cpp`:
    1. **`ColdPrecompile`** (antes de crear la ventana Win32): precompila el Compute Shader RDNA2 (`4/4` insts, `unknown=0`).
    2. **`LoadingScreen`** (tras crear `VkSwapchain` sRGB): compila el pipeline gráfico RDNA2 (`VS=340 words`, `35/35 insts`; `FS=242 words`, `10/10 insts`) con contador atómico `completed/total = 1/1`.
    3. **`AsyncBackground`**: cola asíncrona no bloqueante en segundo plano (`completed=1`, `pending=0` antes de guardar `cache/pipelines.vkcache` con `22,088` bytes).
- **Primer dibujo real (`VkLiftedPipeline`):** `VkPipelineRenderingCreateInfo` sobre `VK_FORMAT_B8G8R8A8_SRGB` sin `VkRenderPass`, `PushConstants` de `16` bytes compartidos entre Vertex y Fragment y `vkCmdDraw(cmd, 3, 1, 0, 0)`.

---

## 4. Nota de entorno sobre capas implícitas (`VK_LAYER_RTSS`)

Durante la verificación en Windows con `VK_LAYER_KHRONOS_validation`, si está activa la capa implícita externa `VK_LAYER_RTSS` (RivaTuner Statistics Server, `RTSSVkLayer64.dll`), esta inyecta `VK_IMAGE_USAGE_STORAGE_BIT | VK_IMAGE_USAGE_TRANSFER_SRC_BIT` en `vkCreateSwapchainKHR`, lo que provoca `VUID-VkSwapchainCreateInfoKHR-imageFormat-01778` sobre `VK_FORMAT_B8G8R8A8_SRGB` (ya que el formato sRGB no soporta `VK_FORMAT_FEATURE_STORAGE_IMAGE_BIT` en NVIDIA). Al deshabilitar únicamente `VK_LAYER_RTSS` (`VK_LOADER_LAYERS_DISABLE=VK_LAYER_RTSS`), tanto el modo smoke (3 frames) como `--window` (`2,160` frames probados) completan con **0 errores y 0 warnings** de `VK_LAYER_KHRONOS_validation`.
