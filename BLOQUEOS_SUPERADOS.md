# BLOQUEOS_SUPERADOS — historial acumulativo (append-only)

> Regla de oro: este archivo es estrictamente acumulativo. Solo se añaden entradas al final. Nunca se borra nada ni se reescriben registros pasados. Si una entrada antigua necesita aclaración, se añade una entrada nueva que la referencie.
>
> Para entradas antiguas, usar búsqueda por texto (p. ej. `[BLK-00N]`, `futex`, `NID`) en lugar de volcar el archivo entero, para no saturar el contexto.

## Índice resumido

| ID | Fecha | Categoría | Título | Commit |
| --- | --- | --- | --- | --- |
| [BLK-001](#blk-001) | 2026-12-14 | Build/Link (Windows SDK 10.0.26100 + Rust std) | Símbolos futex `__imp_WaitOnAddress` sin resolver al enlazar `yotei_core.lib` | `2e38b15` |
| [BLK-002](#blk-002) | 2026-12-14 | Build/Script (`cmd.exe` `shift` + `%~dp0`) | Ruta raíz truncada al ejecutar `scripts\build.cmd --run` | `917a705` |
| [BLK-003] | 2026-12-14 | Loader/ELF (`PT_SCE_PROC_PARAM`, endianness) | SDK leído como `0x05000000` en vez de `5` | (Fase 1) |
| [BLK-004] | 2026-12-14 | Loader/ELF (`PT_SCE_PROC_PARAM`, layout) | `+0x0C` es `entry_count`, no `sdk_version` (SDK 9.04 en `+0x10`) | `pre-v0.02` |
| [BLK-005](#blk-005) | 2026-12-15 | Vulkan WSI / Swapchain (`volk` + Dynamic Rendering) | Semáforo `render_finished` reutilizado por frame-in-flight y orden de destrucción `VkSurfaceKHR` vs `HWND` | (Fase 2) |
| [BLK-006](#blk-006) | 2026-12-15 | Vulkan WSI / Capas implícitas (`VK_LAYER_RTSS`) | Capa implícita externa `VK_LAYER_RTSS` inyecta `STORAGE_BIT` en swapchain `B8G8R8A8_SRGB` | (Fase 3) |
| [BLK-007](#blk-007) | 2026-12-15 | ABI/VEH & Build (`<excpt.h>` macro + `CARGO_TARGET_DIR`) | Colisión de macro `exception_code` en Windows SDK y aislamiento de cachés de compilación en disco `H:` | (Fase 4) |
| [BLK-008](#blk-008) | 2026-12-15 | VEH / Windows x64 + Mapeador de segmentos | `syscall` (`0F 05`) sin excepción en Windows x64 y degradación de página compartida entre `PT_LOAD[7]` y `PT_LOAD[8]` | `pre-v0.05` |
| [BLK-009](#blk-009) | 2026-12-15 | ABI Trampolines (`abi_trampoline.cpp`) | `{49, 0xB8}` decimal emitía `xor` en vez de `REX.WB` (`0x49`) | `pre-v0.05` |
| [BLK-010](#blk-010) | 2026-12-16 | HLE / `GuestAllocator` + `VehGuard` (`--lle-libc`) | Falso positivo de detector de bucles sobre `sceLibcMspaceMemalign` y commit parcial de `sceKernelBatchMap` en `0x10_0000_0000` | (Fase 5) |
| [BLK-011](#blk-011) | 2026-12-16 | HLE `libkernel` + ABI `libc.prx` LLE | `ScePthreadMutex*` devolvía handle entero (`0x1`) y `libc.prx` LLE accedía a `[mutex + 0x20]` | (Fase 5) |
| [BLK-012](#blk-012) | 2026-12-16 | Forense HLE + `libSceAgc` | Traza cortada en `1.024` entradas y AV convergente en `rip_offset=0x16cbf19` (`RAX=0x0`) por `libSceAgc::2JtWUUiYBXs` | (Fase 6) |
| [BLK-013](#blk-013) | 2026-12-16 | `libSceAgc` + VFS `/app0/` + Subsistemas `libSce*` | AV convergente en `rip_offset=0x16b4e19` (`[rax+0x10]`/`[rax+0x44]`) por `libSceAgc::f3dg2CSgRKY` y falta de VFS solo lectura | (Fase 6) |
| [BLK-014](#blk-014) | 2026-12-16 | Multihilo Win32 + `SyncEngine` + `VehGuard` | Bucle sin espera en `Equeue`, auto-deadlock en `MutexKind::Adaptive` (`0x16818d3`) y spinlock sin HLE bajo `--timeout-ms` | (Fase 7) |
| [BLK-015](#blk-015) | 2026-12-16 | HLE APR / `libSceAmpr` + `GuestAllocator` | Deadlock AV bajo `Mutex<HleDispatcher>` en `sceKernelAprWaitCommandBuffer` y subrangos de `16 KiB` en `sceKernelBatchMap` | (Fase 7) |
| [BLK-016](#blk-016) | 2026-12-16 | `libSceAgc` (ConfigTable + `sce::Agc::Shader`) | `R9=0xffffffff` en `0x16c2884` por tabla `2JtWUUiYBXs` vacía y AVs en `0x16c9c63`/`0x16bd0a6` por `Shader` incompleto | (Fase 8) |
| [BLK-017](#blk-017) | 2026-12-16 | `libSceAudioOut2` + `libSceAgc`/`AgcDriver` (PM4) | Polling infinito en `sceAudioOut2PortGetState` (`0x344bcc`) y spin-wait GPU label (`0x15ca51e`/`0x15cad12`) por PM4 omitidos | (Fase 8) |
| [BLK-018](#blk-018) | 2026-12-16 | `libSceAgc` (`Shader`/`Register`) + `libSceAudioOut2` + Pila 4 MiB / `VehGuard` | AVs por `m_stage` ausente (`0xa74fd4`), `sce::Agc::Register` sin inicializar, handles u64 de `AudioOut2` y desbordamiento de pila principal en `0xb50714` | (Fase 8) |
| [BLK-019](#blk-019) | 2026-12-16 | `libSceAgc` / `libSceAgcDriver` (Encadenado DCB PM4 + Flip) | Spin-wait de GPU label en `0x15cad12` y `0xd62b02` por `VEGu4dixjUg`/`xSAR0LTcRKM`/`i1jyy49AjXU`/`YUeqkyT7mEQ` en `stub0` | (Fase 8) |
| [BLK-020](#blk-020) | 2026-12-17 | `SyncEngine` (`GuestEqueue` + `ThreadJoin`) / `libSceAgcDriver` | Bloqueo tras flip #2 por colapso booleano de `EVFILT_GRAPHICS_CORE`, EOP espurios y verificación invertida de `rc == 0` en `ThreadJoin`/`spawn` | (Fase 9) |
| [BLK-021](#blk-021) | 2026-12-17 | `GuestAllocator` + ABI `jmprel_slot_bridge` + `libSceAgc` | Framebuffers `MEM_RESERVE` ilegibles en `VideoOut` y truncado a 6 argumentos SysV en emisores PM4 de `libSceAgc` | (Fase 9) |
| [BLK-022](#blk-022) | 2026-12-17 | Vulkan 1.3 WSI (`VkSwapchain` + VMA + `--boot-window`) | Validación `VUID-VkSwapchainCreateInfoKHR-imageFormat-01778` y `nonCoherentAtomSize` al añadir `TRANSFER_DST` + staging RGBA8 | (Fase 9) |
| [BLK-023](#blk-023) | 2026-12-17 | `libSceVideodec2` + `MovieDecoder` (`eboot.bin`) | Excepción `0xc0000094` (`div r15d`) en `0xeb242a` por `maxFrameBufferSize = 0` e inversión lógica en `3RQ5aQfnstU` | (Fase 10) |
| [BLK-024](#blk-024) | 2026-12-17 | `libSceVideodec2` + Windows MFT (`mft_video_decoder.cpp`) | `codec=HEVC` y `frames_decoded=0` por mapeo invertido de `SCE_VIDEODEC2_TYPE_AVC = 1` y ausencia de `mfuuid.dll` | (Fase 10) |
| [BLK-025](#blk-025) | 2026-12-17 | HLE `libkernel` / `libSceAmpr` + Capas Vulkan implícitas | Fallbacks `libkernel::tU5e3f9gSiU` (`sceKernelIsTrinityMode`) y `libSceAmpr::j0+3uJMxYJY` tras activar `MovieDecoder` | (Fase 10) |
| [BLK-026](#blk-026) | 2026-12-17 | `libSceAudioOut2` + `libkernel` (`DirectMemory`) + `MovieDecoder` | Techo de 10 cuadros en `MovieDecoder` por pila pisada en `sceAudioOut2ContextQueryMemory` y alineación <2 MiB en `MapNamedDirectMemory` | (Fase 11) |
| [BLK-027](#blk-027) | 2026-12-18 | `libSceAgc` + PM4 RDNA2 (`pm4.rs`, `agc.rs`, `guest_threads.cpp`) | `DRAWS=0`/`DISPATCHES=0`, `SET_UCONFIG uniq=0` y `VS=0x6600`/`PS=0x0` por `CommandBuffer` sin expandir e intercambio de opcodes `0x63`/`0x64`/`0x9F` | (Fase 11) |
| [BLK-028](#blk-028) | 2026-12-18 | PM4 Oberon + MT Win32 (`veh_guard.cpp`, `guest_threads.cpp`) + MFT + HLE Lock-Free | `CB0=0x0`, deadlock ocasional en `SuspendThread`/UAF al cerrar hilos, DPB de 38 AUs en MFT y contención global en `Mutex<HleDispatcher>` | (Fase 11) |
| [BLK-029](#blk-029) | 2026-12-18 | HLE `libSceAjm` (`ajm.rs`, `subsystems.rs`) | `libSceAjm` con 17 NIDs en `stub_return_zero` y `AxoDrINp4J8` devolviendo handle en `RAX` en vez de escribir `*pInstance` | (Fase 11) |
| [BLK-030](#blk-030) | 2026-12-18 | HLE `libkernel` AIO + `libSceAmpr` (`vfs.rs`, `ampr.rs`, `kernel.rs`) | Anillo APR de SCREAM bloqueado (`vidx=-1`, `play_t=0`) por AIO en stub y falta de `sceAmprCommandBufferWriteAddress_04_00` ordenado | (Fase 11) |
| [BLK-031](#blk-031) | 2026-12-18 | Escáner `syscall` (`rust/ffi/src/lib.rs`) + `libSceAjm` (`ajm.rs`) | Falsos positivos `0F 05` corrompiendo `call 0x313550` (`#UD` en `ScreamWorker1`) y `numChannels`/alineación en `RunSplit` (`AV` en `ScreamWorker2`) | (Fase 11) |
| [BLK-032](#blk-032) | 2026-12-18 | PM4 Descriptores RDNA2 (`pm4.rs`) + `libSceAudioOut2` (`audio_out2.rs`) | Overhead de `VirtualQuery` por descriptor en `decode_user_data_resources` y captura PCM vacía (`blocks=0`) en `sceAudioOut2ContextPush`/`PortSetAttributes` | (Fase 12) |
| [BLK-033](#blk-033) | 2026-12-18 | `libSceAjm` (`LibAtrac9`) + `WasapiAudioOut` | Estática fuerte (`peak=1.0`) por parser aproximado, `ChannelConfigIndex=7` OOB en `LibAtrac9`, atasco en `frame 13` al devolver `(0, 0)` y `2.192` underruns WASAPI | (Fase 13) |
| [BLK-034](#blk-034) | 2026-12-18 | Puente visual `--boot-window` (`cpp/main.cpp`) + `libSceVideodec2` | Último frame negro de `v_splash_america.bsf` retenido indefinidamente tras `flush > 0`, bloqueando la transición post-splash `[LIVE-T#]`/`[CLEAR]` | (Fase 13) |
| [BLK-035](#blk-035) | 2026-12-19 | `libSceAjm` (`LibAtrac9`) + `libSceAudioOut2` | Audio ATRAC9 silencioso o con aliasing 4x por cabecera PS5 `0x30` (12 ch), relleno `0x01`, `ch_cfg=7`, `RunSplit` partido y `SceAudioOut2DataFormat` (`0x880`/`0x800`) | (Fase 14) |
| [BLK-036](#blk-036) | 2026-12-19 | `WasapiAudioOut` + `libSceAudioOut2` | Micro-cortes audibles en WASAPI por re-prebuffering largo (80 ms) y falta de colchón en `AudioOut2Context::consumed_grains` | (Fase 14) |
| [BLK-037](#blk-037) | 2026-12-19 | PM4 RDNA2 + `shader-lifter` + Vulkan 1.3 `CB0` | Intercambio de registros SH `PS` (`0x2C08`) vs `VS/NGG` (`0x2CC8`), opcodes RDNA2 reales (`MUBUF`/`MIMG`/`VINTRP`/`EXP compr`) y ejecución de pipelines invitados sobre `CB0` | (Fase 14) |
| [BLK-038](#blk-038) | 2026-12-20 | `shader-lifter` + Vulkan 1.3 (`VUID-08743` / `SMEM` / `MUBUF`) | `117` errores de validación SPIR-V (`Output Location`/MRT1+), pérdida de `VertexIndex` en multi-`MUBUF` y constantes `SMEM`/SRT truncadas a 16 B | (Fase 15) |
| [BLK-039](#blk-039) | 2026-12-20 | Vulkan 1.3 `VkSwapchain` (`Cb0Surface` + `LOAD_OP_LOAD`) | `DEVICE_LOST` al redimensionar `Cb0Surface` en vuelo, parpadeo entre `CB0` de distinta resolución y borrado intermedio por `LOAD_OP_CLEAR` | (Fase 15) |
| [BLK-040](#blk-040) | 2026-12-20 | PM4 `T#`/SRT + `GuestRangeCache` + `WasapiAudioOut` | Textura auxiliar `1x1` (`0x50091c0800`) tiñendo `CB0` en gris `(166,166,166)` y desbordamiento WASAPI por cacheo `MEM_COMMIT` | (Fase 15) |
| [BLK-041](#blk-041) | 2026-12-20 | `shader-lifter` (`ABI v5`) + RDNA2 Compute UAV | Ausencia de `OpImageWrite`/`StoreSsboU32`, `sgpr` sin `VCC_LO`/`VCC_HI` y mapeo VOP2 `32`/`33` en Compute Shaders reales | (Fase 16) |
| [BLK-042](#blk-042) | 2026-12-20 | Vulkan 1.3 `VkSwapchain` + `VkLiftedPipeline` | Retiro y `LOAD_OP_CLEAR` de `CB0=0x5056b90000` en pases auxiliares y sobrescritura en negro por PS con `export_count == 0` | (Fase 16) |
| [BLK-043](#blk-043) | 2026-12-20 | PM4 `record_dispatch` + GPU Surface Cache (`cb0_surface_cache_`) | Secuestro de textura RAM poblada (`0x9000020000`) como UAV vacía por Compute Shaders sin `OpImageWrite` | (Fase 16) |
| [BLK-044](#blk-044) | 2026-12-20 | `shader-lifter` (`ABI v6`) + PM4 SRT + Vulkan 1.3 | Colapso de multi-textura sobre blue-noise `0x9000020000` en `Set 0` binding 1 y `LocalSize(1,1,1)` fijo en Compute Shaders | (Fase 17) |
| [BLK-045](#blk-045) | 2026-12-20 | Vulkan 1.3 `VkSwapchain` + `VkLiftedPipeline` | Flashes rojo/amarillo iniciales por secuestro de `last_cb0_rendered_va_` y blits GPU-to-GPU redundantes sin deduplicación `write_gen` | (Fase 17) |
| [BLK-046](#blk-046) | 2026-12-20 | `GuestRangeCache` (`guest_heap.rs`) + PM4 SRT `256 B` (`pm4.rs`) | Falsos positivos `T#` y `CB0` intermedios vacíos (`0x506fca0000`, `0x506e8f0000`) por `VirtualQuery` sobre `MEM_RESERVE` | (Fase 17) |
| [BLK-047](#blk-047) | 2026-12-20 | `shader-lifter` (`ABI v7`, `MIMG` `Load`/`GetResInfo`/NSA) | `MimgOp::Load` emitido como muestreo normalizado, `0x0E` confundido con `Store` y `vaddr_y` NSA omitido | (Fase 18) |
| [BLK-048](#blk-048) | 2026-12-20 | PM4 `T#` (`pm4.rs`) + FFI (`rust/ffi/src/lib.rs`) + `main.cpp` | Texturas `BCn`/HDR sin decodificar, swizzle `DST_SEL` ignorado y desalineación de slots SRT > 256 B | (Fase 18) |
| [BLK-049](#blk-049) | 2026-12-20 | PM4 `VGT_PRIMITIVE_TYPE` + Vulkan 1.3 (`vk_swapchain`/`vk_lifted_pipeline`) | Topología `DI_PT_RECTLIST` (`0x11`) dibujada como triángulo único de 3 vértices y falta de `<array>` en cabecera | (Fase 18) |
| [BLK-050](#blk-050) | 2026-12-20 | `shader-lifter` (`ABI v8`, `MIMG 0x47` + `EXP compr` f16x2) | `GATHER4_LZ` sin soporte y `EXP compr` leyendo F32 escalar sin `en_mask`, perdiendo el canal verde `G` en `CB0` | (Fase 19) |
| [BLK-051](#blk-051) | 2026-12-20 | PM4 `T#`/detiling PS5 (`pm4.rs`) + opcodes Oberon `LOAD_*_REG` | Detiling PS5 GFX10 no-RB+ ausente, formatos `T#` desalineados de `kFormatLookup` y `LOAD_*_REG` (`0x5E..0x61`) ignorados en Oberon | (Fase 19) |
| [BLK-052](#blk-052) | 2026-12-21 | `shader-lifter` (`ABI v9`, tabla VOP3 GFX10.3) | 7 opcodes VOP3 GFX10.3 permutados (`0x346` como `AddLshlU32` en vez de `LshlAddU32`) generando patrón rojo diádico en CS | (Fase 19) |
| [BLK-053](#blk-053) | 2026-12-21 | `shader-lifter` (`ABI v10..v14`) + PM4/AGC + `VkSwapchain` | Multi-UAV, predicación `EXEC`, cadena GPU `GDS -> DMA_DATA -> vkCmdDispatchIndirect`, `VS` `V#`/`SMEM` y estado AGC/viewport PS5 | (Fase 19) |
| [BLK-054](#blk-054) | 2026-12-21 | `shader-lifter` (`ABI v15`, CFG + `LoadSmemU32` + `ds_read_*` LDS) | Regresión GPU en `cs_8000375600` (`1926.55 ms` -> eliminado) por wraparound `& 0x3FF`, bucle CFG `16384` y `ds_read_*` LDS sin cero | (Fase 19) |
| [BLK-055](#blk-055) | 2026-12-21 | Concurrencia / E/S (`sync.rs` + logging sondas en HDD `H:`) | Stalls multi-segundo bajo `Mutex<HleDispatcher>` hacia HDD SATA `H:` y deadlock de apagado en `SyncEngine::wake_all_waiters()` | (Fase 19) |
| [BLK-056](#blk-056) | 2026-12-21 | `shader-lifter` (`ABI v18` 3D) + Vulkan 1.3 (`vk_swapchain.cpp`) | `OpTypeVector %uint 3` duplicado en `spirv_emit.rs`, `VkQueryPool` sin destruir (`VUID-05137`) y cableado 3D `b5`/`b6` validado | (Fase 19) |
| [BLK-057](#blk-057) | 2026-12-21 | `shader-lifter` (GFX10.3 + LDS/`s_barrier`) + CPU `neg_tex_cache` | Emulación LDS `Workgroup` (16 KiB) + `s_barrier` y 10 opcodes GFX10.3 recuperan canal G en `0x50c0810000`; `neg_tex_cache` evita misses repetidos | (Fase 19) |
| [BLK-058](#blk-058) | 2026-12-21 | PM4/FFI/`cpp` (snapshots inmutables) + `VkSwapchain` (`cb0_clear_rgba`/`preferred_cb0_va`) | Carrera TOCTOU entre `signal_agc_eop_events` y drain eliminada (`PM4_IN_SMEM=0`, `PM4_IN_VSH=0`); eliminado clear por defecto `(48,69,93)` y priorizado `vo.buffer_addr` | (Fase 19) |
| [BLK-059](#blk-059) | 2026-12-21 | `shader-lifter` (`ABI v19`, prólogo `cfg_mode`) | Shaders compute GDS en `cfg_mode` sin precarga `PushConstF32` en `s0..s2` (`s2` leía `0` en vez de push constant) | (Fase 20) |
| [BLK-060](#blk-060) | 2026-12-21 | Concurrencia / APR (`vfs.rs`, `sync.rs`, `kernel.rs`, `ffi`) | Retención prolongada de `Mutex<HleDispatcher>` durante `hle_apr_submit_common`; split-lock vía `PendingBlockingOp::AprExecute` y `apr_bytes_read` atómico | (Fase 20) |
| [BLK-061](#blk-061) | 2026-12-21 | PM4/FFI/`cpp` (`dispatch_snaps`/`draw_snaps` y ring buffers) | Lock-gap entre drain de eventos y copia de snapshots eliminado (`snap_miss=(disp=0,draw=0)`), `PM4_SNAPSHOT_POOL_LEN=1024`, `MAX_GDS_OPS=2048` y diagnóstico de `ind_miss`/`pm4_drops`/`GDS` | (Fase 20) |
| [BLK-062](#blk-062) | 2026-12-21 | Audio (`LibAtrac9` `h=2`) + Higiene warnings | Decisión final para ~`769` superframes `h=2` (`ch_cfg=7 -> 1`: silencio limpio + resync + conteo honesto en `superframes_failed_`) y limpieza de warnings MSVC/Rust | (Fase 20) |
| [BLK-063](#blk-063) | 2026-12-22 | `shader-lifter` (`ABI v20`, LDS `DS_WRITE2`/`DS_READ2`) | Emulación LDS de `DS_WRITE2_B32`/`DS_WRITE2ST64_B32`/`DS_READ2_B32`/`DS_READ2ST64_B32` (`0x0e`/`0x0f`/`0x37`/`0x38`) con `data1` en `DecodedKind::Ds` | (Fase 21) |
| [BLK-064](#blk-064) | 2026-12-22 | PM4/FFI/`cpp` (telemetría de drops) | Separación de `undrained_*_dropped` reales frente a expulsiones históricas del ring buffer y reducción de `uav_writes`/`chain_hits` espurios | (Fase 21) |
| [BLK-065](#blk-065) | 2026-12-22 | PM4/Vulkan (`CB0`/UAV/`ind_miss`) | `CB_COLOR0` se mantiene en `unique_rgb=3` por productores aguas arriba en cero, `ind_miss`, slot sin productor (`0x5004850000`) y conflicto estructural `CB0`↔UAV | (Fase 21) |
| [BLK-066](#blk-066) | 2026-12-23 | Traza `YOTEI_TRACE_FRAME` (`vk_swapchain.cpp`) + PM4 (`pm4.rs`) | Traza encendida provocaba `undrained_drops=(0,528,0)` y ventana no comparable draw+dispatch; tabla de productores solo en ventana y UAVs filtrados | (Fase 22) |
| [BLK-067](#blk-067) | 2026-12-23 | Traza JSONL (`draw_meta` en `vk_swapchain.cpp`) | Líneas `draw_meta` JSON inválido por llave sobrante y `info` en hex sin comillas; validador estricto obligatorio | (Fase 22) |
| [BLK-068](#blk-068) | 2026-12-23 | Traza de productores (`vk_swapchain.cpp`) | Tabla de productores incompleta: no registraba los draws sobre `CB_COLOR0` heredado (`CB0_INH`); columna `prev_shader` del TSV impresa en decimal | (Fase 22) |
| [BLK-069](#blk-069) | 2026-12-24 | Vulkan 1.3 / `shader-lifter` (`ABI v21`) / PM4 | Convivencia `CB0/MRT`↔UAV (`UAV2D_BLOCKED_CB0: 196→0`), `MRT1..8` con `independentBlend`/`active_mrt_mask` y no-herencia `CB0_INH` (`14→0`) | (Fase 22 B2) |
| [BLK-070](#blk-070) | 2026-12-24 | Vulkan 1.3 (`UNORM` Opción A) / PM4 / `shader-lifter` | Doble codificación sRGB en blits RT→RT y `present`, `UAV2D` sin `initialized`/`active_w,h`, techo `128→256` en `cb0_surface_cache_` y consumo prematuro de `pending_cb0_clear_addr` | (Fase 22 B2) |
| [BLK-071](#blk-071) | 2026-12-24 | Vulkan 1.3 (HDR `FP16` / MRT / staging WC) | 5 defectos de auditoria en formatos por MRT, invalidacion `T#` (`1ULL`), carry `f32_to_f16`, `trace_pending`/`any_finite`, y `WASAPI drops=2400` por escrituras 16-bit a memoria WC | (Fase 23 B1) |
| [BLK-072](#blk-072) | 2026-12-24 | `libSceAgc` (`dbOlWdppb4o`, `rust/hle/src/agc.rs`) | `DB_Z_INFO=0x0` por sobreescritura de `0xA001..=0xA020` en lugar de `SPI_PS_INPUT_CNTL_0..31` (`0x0191..=0x01B0`) | (Fase 23 B2) |
| [BLK-073](#blk-073) | 2026-12-24 | PM4 / Vulkan 1.3 (`op_seq`, `CB_BLEND0..7`, `synchronization2`, productores) | Intercalado cronologico `draw <-> dispatch <-> gds`, blend independiente por MRT y 6 hallazgos de contra-auditoria `git diff` | (Fase 23 B2) |
| [BLK-074](#blk-074) | 2026-12-24 | PM4 Oberon (`rust/hle/src/pm4.rs`) | `db_width`/`db_height` siempre en cero por leer solo `0xA00F` en lugar de `REG_DB_DEPTH_SIZE_XY_OBERON = 0xA007` con guarda `zvalid` | (Fase 24 B1) |
| [BLK-075](#blk-075) | 2026-12-24 | FFI / PM4 (`rust/hle/src/pm4.rs`, `rust/ffi/src/lib.rs`, `cpp/main.cpp`) | Ventana teorica de torn snapshot entre 3 locks PM4 reemplazada por `yotei_runtime_pm4_drain_batch` + guarda `isize::MAX` y correccion de offsets SH en tests | (Fase 24 B1) |
| [BLK-076](#blk-076) | 2026-12-24 | Vulkan 1.3 (`cpp/gpu-vk/vk_swapchain.{hpp,cpp}`, `cpp/main.cpp`) | Saturacion blanca uniforme `~0.998` en `CB0` por aliasing `T# 960x540` sobre `1920x1080` (`G=65024`) y `LOAD_OP_CLEAR` parcial en `res_changed` | (Fase 24 B2) |
| [BLK-077](#blk-077) | 2026-12-24 | `shader-lifter` (`ABI v23`, `MIMG 0x37/0x4f/0x24/0x1f`, `DS 0xdf`) | Opcodes RDNA2 reales faltantes o ignorados en shaders de bloom/AO/compute (`PS_3ea900`/`3df400`, `CS_3d0000`/`3f5300`/`3ed300`/`3edb00`) | (Fase 24 B2) |
| [BLK-078](#blk-078) | 2026-12-24 | `libScePad` ABI PS5 (`rust/hle/src/subsystems.rs`) | Offsets erroneos en `ScePadData` y `ScePadControllerInformation` hacian que `CJoy::UpdatePad` viera el mando desconectado | (Fase 25) |
| [BLK-079](#blk-079) | 2026-12-25 | ABI/TLS/HLE (`veh_guard.cpp`, `guest_threads.cpp`, `rust/hle/`) | `CSwReqWarp` bloqueado antes del menu, UAF al cerrar hilos activos y lectura peligrosa en bordes de pagina | (Fase 25) |
| [BLK-080](#blk-080) | 2026-12-25 | Audio `LibAtrac9` (`third_party/libatrac9/`, `atrac9_host_decoder.cpp`) | Stack/heap corruption `0xC0000409`/`0xC0000374` por OOB `BexGroupInfo[QU-13]` (80 B en `scales[6]`) y punteros HLE sin validar | (Fase 25) |
| [BLK-081](#blk-081) | 2026-12-25 | Memoria virtual / VEH (`veh_guard.cpp`, `guest_heap.rs`, `kernel.rs`) | `FAULT(0xC0000005)` en `JobWorker9` (`0x50096c0290`) por carrera en `demand-commit` y `unmap_range` parcial con `MEM_RELEASE` | (Fase 25) |
| [BLK-082](#blk-082) | 2026-12-25 | VEH PS5 retail (`veh_guard.{hpp,cpp}`, `phase4_probes.cpp`) | Aborto de `ScreamWorker1` en `int 0x41` (`curve.cpp`) provocando cascada de overflow de batch NCA (`int 0x42` en `0x33b8e2`) | (Fase 25) |
| [BLK-083](#blk-083) | 2026-12-25 | VFS / PM4 / Cache SSD (`vfs.rs`, `pm4.rs`, `ffi/lib.rs`, `main.cpp`, `vk_swapchain.cpp`) | Tirones en intro (`guest_blits=122..164`), audio de menu cortado por contencion VFS/PM4 y regresion `snap_miss.draw=221218` entre drenaje y compilacion | (Fase 25) |
| [BLK-084](#blk-084) | 2026-12-25 | Vulkan 1.3 `VkSwapchain` (`vk_swapchain.{hpp,cpp}`, `main.cpp`) | Saturacion `cb0_surfaces=256/256`, secuestro de `last_cb0_rendered_va_` por `0x5000860000` y asimetria entre presentacion Ruta 1B y `capture_last_cb0_to_png` | (Fase 26 B1) |
| [BLK-085](#blk-085) | 2026-12-25 | `shader-lifter` (`ABI v25`, `rdna2_decode.rs`, `ir.rs`, `spirv_emit.rs`) | Opcodes RDNA2 reales faltantes (`MUBUF` fmt/sub-dword/`AtomicAdd`/`offen`/`idxen`/`soffset`, `MIMG 0x22`/`0x2F`, `DS 0xB0`/`0xB1`), acarreo byte->dword y `glc` | (Fase 26 B1) |
| [BLK-086](#blk-086) | 2026-12-25 | PM4 HLE (`rust/hle/src/pm4.rs`) + diagnostico `ind_miss` | Herencia espuria de `ps_srt_ptr` y perdida de descriptores inline `ps_ud` en `UI_DRAW`; productor real de `ind_miss` aislado en `CS -> V# SSBO` (`cs_80003aa400`) | (Fase 26 B1) |
| [BLK-087](#blk-087) | 2026-12-26 | Vulkan WSI / Pacing HLE (`rust/hle/src/agc.rs`, `cpp/main.cpp`) | Hang en arranque Release por capas Vulkan implicitas (`VK_LAYER_RTSS`/`VK_LAYER_OBS_HOOK`) y pacing VSync previo a `emit_pm4_or_expand` | (Fase 26 B2) |
| [BLK-088](#blk-088) | 2026-12-26 | Vulkan 1.3 / Lifter ABI v27 (`vk_swapchain.{hpp,cpp}`, `spirv_emit.rs`) | Hang `[LIVE-CB0]` por `DISPATCH_INDIRECT` sin sanitizar, esperas `UINT64_MAX`, eviccion LRU SSBO y `AtomicInc`/`Dec` sin acotar | (Fase 26 B2) |
| [BLK-089](#blk-089) | 2026-12-26 | Vulkan 1.3 / Lifter ABI v29 / PM4 (`vk_swapchain.{hpp,cpp}`, `ir.rs`, `pm4.rs`, `ffi/lib.rs`) | Thrashing SSBO `512/512` (`mem_ops=23669`, `WASAPI underruns=21`) y bugs VS A1..A5 (`vcc` bool, `s_buffer_load`, `vs_srt_ptr`, `kRdna2IndexBufferBytes`) | (Fase 26 B3) |
| [BLK-090](#blk-090) | 2026-12-27 | Lifter ABI v30 / PM4 Snapshots (`ir.rs`, `cache_key.rs`, `pm4.rs`, `ffi/lib.rs`, `main.cpp`) | `CB0` plano (`unique_rgb=1..3`) por `vgpr[5]` sin `VertexIndex`, `inline_ud` Fragment y CBVs efimeros VS/PS leidos en vivo | (Fase 26 B3) |
| [BLK-091](#blk-091) | 2026-12-27 | Lifter ABI v31 / FFI Snapshot VS (`rust/shader-lifter/`, `rust/ffi/src/lib.rs`, `cpp/main.cpp`) | Texto UI invisible en `vs=0x80003f9700`/`ps=0x80003e2700` por 5 defectos de lifting y lectura en vivo de SRT reciclado | (Fase 26 B3) |
| [BLK-092](#blk-092) | 2026-12-27 | Vulkan 1.3 / PM4 / FFI (`vk_swapchain.{hpp,cpp}`, `main.cpp`, `pm4.rs`, `ffi/lib.rs`) | Doble submuestreo `256x256` en composicion `CB0` y atlas `T#` UI resuelto con muestreo nativo directo y cache GPU HD (`<= 2048x2048`) | (Fase 26 B3) |
| [BLK-093](#blk-093) | 2026-12-28 | PM4 / FFI / Vulkan (`pm4.rs`, `ffi/lib.rs`, `vk_swapchain.cpp`, `main.cpp`) | Texto UI SDF desplazado/multi-glifo e icono `BC3` con recuadro blanco por recorte ISA, `VS_SRT` `V#` reciclado, prefijo `mip_tail..mip1` (`mip0_byte_offset`) y forzado alfa en `BCn` | (Fase 27) |
| [BLK-094](#blk-094) | 2026-12-28 | AGC / PM4 / Present Sync (`agc.rs`, `pm4.rs`, `vk_swapchain.{hpp,cpp}`, `main.cpp`) | Presentacion de frames a medio hornear y regresion de `WASAPI underruns` resueltos con `IT_NOP` `FLIP` compacto, corte al ultimo `FLIP <= cutoff`, lotes offscreen y `Sleep(1)` | (Fase 27) |
| [BLK-095](#blk-095) | 2026-12-28 | Vulkan 1.3 Viewport / VRAM (`vk_swapchain.{hpp,cpp}`, `pm4.rs`, `main.cpp`) | Desalineacion de resolucion/viewport `1920x1080` vs `3840x2160` y `depth_surface_cache_` sin LRU resueltos con 4K selectivo, escalado proporcional `vp`/`sc` y LRU de profundidad | (Fase 27) |
| [BLK-096](#blk-096) | 2026-12-28 | PM4 / Vulkan 1.3 3D (`pm4.rs`, `ffi/lib.rs`, `vk_swapchain.{hpp,cpp}`, `vk_lifted_pipeline.cpp`, `vk_cb_format.hpp`, `vk_context.{hpp,cpp}`, `main.cpp`) | Pipeline 3D indirecto `0x24`/`0x25`, Null-PS Z-only (`ps_pgm == 0`), `BC6H`/`BC7` nativo Vulkan y corte al primer `FLIP` para evitar mezclar frames y saturar `cb0_surfaces`/`UPLOAD_CAP` | (Fase 28) |
| [BLK-097](#blk-097) | 2026-12-29 | `shader-lifter` (`ABI v32`) / PM4 / UDS (`rust/shader-lifter/`, `pm4.rs`, `subsystems.rs`, `cpp/gpu-vk/`) | Mosaico `(0,0)`, corrupcion HDR fucsia en G-Buffer/compositor 3D y 2 fallbacks de `libSceNpUniversalDataSystem::YE4dbtbz6OE` | (Fase 29) |
| [BLK-098](#blk-098) | 2026-12-29 | `shader-lifter` (`spirv_emit.rs`) / Vulkan 1.3 (`vk_swapchain.{hpp,cpp}`, `main.cpp`) | Ventana "No responde" (`max_poll_gap_ms=3.55 s`) y crecimiento continuo de `pipelines.vkcache` por emision SPIR-V no determinista (`HashMap`) y thrashing `hd_tex_cache_` | (Fase 29) |
| [BLK-099](#blk-099) | 2026-12-29 | Audio / HLE Concurrencia (`audio_out2.rs`, `ajm.rs`, `agc.rs`, `dispatcher.rs`, `ffi/lib.rs`, `wasapi_audio_out.hpp`, `guest_threads.cpp`) | `WASAPI underruns=36..49` en escena 3D caliente por contencion de `AudioOut2`/`AJM` sobre `Mutex<HleDispatcher>` (`26.98 s`), `kRebufferFrames=1024` y prioridad `NORMAL` | (Fase 29) |
| [BLK-100](#blk-100) | 2026-12-30 | PM4 / Vulkan 1.3 Multi-Indirect y LRU SSBO (`pm4.rs`, `ffi/lib.rs`, `vk_context.{hpp,cpp}`, `vk_swapchain.{hpp,cpp}`, `main.cpp`, `video_out.rs`) | `draw ind_miss=3700`, `ssbo_cache mem_ops=125575` y `undrained_drops.draw=789684` resueltos con `0x38` `vkCmdDrawIndexedIndirectCount`, LRU P2a/P2b y TTL `hd_tex_hash_cache` | `pre-v0.31` |
| [BLK-101](#blk-101) | 2026-12-30 | Vulkan 1.3 G-Buffer / Depth / Caches (`vk_swapchain.{hpp,cpp}`, `vk_lifted_pipeline.{hpp,cpp}`) | Clear destructivo `res_changed`, alias de `DepthSurface` `0x5002870000` y saturacion de caches `512` en escena 3D post-`QUALITY` | `pre-v0.31` |
| [BLK-102](#blk-102) | 2026-12-30 | FFI Shader Lifter (`rust/ffi/src/lib.rs`) | Truncamiento ISA a `16 KiB` de 7 Pixel Shaders 3D G-Buffer/PBR (`MAX_SHADER_LIFT_BYTES` `16384 -> 131072`) | `pre-v0.31` |
| [BLK-103](#blk-103) | 2026-12-30 | Texturas UI `hd_tex_cache_` y `--auto-wizard` (`cpp/main.cpp`, `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`) | Envenenamiento de `tick_tex_map` con `UPLOAD_CAP` en fuentes UI (`f=4822`) y bloqueo de `AutoWizard` por `kAutoWizardMinGfxPipes=115` | `pre-v0.31` |
| [BLK-104](#blk-104) | 2026-12-30 | `shader-lifter` (`ABI v33`) / Vulkan 1.3 (`rust/shader-lifter/`, `cpp/gpu-vk/vk_lifted_pipeline.cpp`) | Fragment SSBO deshabilitado (`binding 7`), ausencia de `NonWritable` y resolucion sub-SRT CS en `shader-lifter` | `pre-v0.32` |
| [BLK-105](#blk-105) | 2026-12-30 | PM4 3D / Vulkan 1.3 (`rust/hle/src/pm4.rs`, `rust/ffi/src/lib.rs`, `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`, `cpp/main.cpp`) | Enlace `UAV3D`/3D bloqueado en Fragment, decodificacion Thick 3D (`sw_mode=5/9/21/25`) y contaminacion de fallback 2D por `img_type=10` | `pre-v0.32` |
| [BLK-106](#blk-106) | 2026-12-30 | PM4 Indirecto / Pacing / WASAPI (`rust/hle/src/{pm4,video_out}.rs`, `rust/ffi/src/lib.rs`, `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`, `cpp/main.cpp`, `cpp/audio/wasapi_audio_out.{hpp,cpp}`) | `disp ind_miss` por hints indirectos ausentes, `IT_WRITE_DATA` sin trocear y drops de cola PM4 (`undrained_drops`) bajo carga 3D | `pre-v0.32` |
| [BLK-107](#blk-107) | 2026-12-31 | PM4 Depth / `shader-lifter` ABI v33 neutral (`pm4.rs`, `ir.rs`, `vk_lifted_pipeline.{hpp,cpp}`, `vk_swapchain.{hpp,cpp}`, `main.cpp`) | Clear por frame de `DepthSurface`/HTILE ausente y resolucion sub-SRT PBR en G-Buffer con `slot_from_vs` | `pre-v0.33` |
| [BLK-108](#blk-108) | 2026-12-31 | PM4 Indirecto / Pacing / WASAPI (`pm4.rs`, `video_out.rs`, `ffi/lib.rs`, `vk_swapchain.{hpp,cpp}`, `wasapi_audio_out.{hpp,cpp}`) | `ind_miss` sin fallback CPU->SSBO acotado, `IT_SET_BASE` corto (16 KiB) y picos de `WASAPI underruns=23` en `--auto-wizard` | `pre-v0.33` |
| [BLK-109](#blk-109) | 2026-12-31 | Vulkan 1.3 `VkSwapchain` (`cpp/gpu-vk/vk_swapchain.cpp`) | Timeout forense `5000 ms` en `wait_fence_pumped` durante picos GPU legitimos de la transicion 3D post-`CROSS #8` sin `DEVICE_LOST` | `pre-v0.33` |
| [BLK-110](#blk-110) | 2027-01-01 | `shader-lifter` (`ABI v35`) / PM4 (`ir.rs`, `rdna2_decode.rs`, `spirv_emit.rs`, `pm4.rs`, `vk_lifted_pipeline.{hpp,cpp}`, `main.cpp`) | `DepthSurface 0x5002870000` atascada en constante `1.0` y G-Buffer 3D vacio por perdida de VGPR inicial, contaminacion CFG de `SgprOriginState`, banco SSBO corto y falta de snapshots `kind:3`/`kind:4` | (Fase 33) |
| [BLK-111](#blk-111) | 2027-01-01 | PM4 Depth / Vulkan 1.3 (`pm4.rs`, `ffi/lib.rs`, `vk_swapchain.{hpp,cpp}`, `main.cpp`) | Clears PM4 de `DepthSurface` perdidos en `undrained_drops`, `DBCLR_CS` bloqueado por cola `USER_SGPR` y aliasing `UAV2D -> CB0` en `0x5063c20000` | (Fase 33) |
| [BLK-112](#blk-112) | 2027-01-01 | Vulkan 1.3 `VkSwapchain` (`cpp/gpu-vk/vk_swapchain.cpp`) | `draw ind_miss buf=5..42` en `MultiDrawIndirectCount` y `DrawIndirect` por ancla fija de pagina `4 KiB` y falta de `draw_ind_probe_zero` en `want_cnt` | (Fase 33) |

---

## Entradas

### [BLK-001] Símbolos futex `__imp_WaitOnAddress` sin resolver al enlazar `yotei_core.lib`

- ID: `BLK-001`
- Fecha: 2026-12-14
- Categoría: Build/Link (Windows SDK 10.0.26100 + Rust std)
- Commit: `2e38b15`
- Síntoma: símbolos externos sin resolver `__imp_WaitOnAddress`, `__imp_WakeByAddressSingle` y `__imp_WakeByAddressAll` al enlazar `yotei_core.lib` con MSVC.
- Causa raíz: Windows SDK 10.0.26100 no expone esos símbolos en `kernel32.lib`/`ntdll.lib` de la forma esperada por Rust std.
- Solución: agregado `cpp/futex_shim.cpp` delegando a `RtlWaitOnAddress`, `RtlWakeAddressSingle` y `RtlWakeAddressAll` de `ntdll`.
- Archivos afectados: `cpp/futex_shim.cpp`, `CMakeLists.txt` (enlace de `ntdll` al final).
- Verificación: `scripts\build.cmd --run` enlaza y el smoke test termina con `SMOKE TEST OK` y código 0.

### [BLK-002] Ruta raíz truncada al ejecutar `scripts\build.cmd --run`

- ID: `BLK-002`
- Fecha: 2026-12-14
- Categoría: Build/Script (`cmd.exe` `shift` + `%~dp0`)
- Commit: `917a705`
- Síntoma: al ejecutar `scripts\build.cmd --run`, CMake recibía la ruta fuente truncada en el primer espacio (`"C:/Desarrollo con IA"`) y fallaba con `does not appear to contain CMakeLists.txt`.
- Causa raíz: en `cmd.exe`, `shift` también desplaza `%0`; el script calculaba `ROOT` con `%~dp0` después de parsear argumentos, por lo que con `--run` `%0` ya no apuntaba al script.
- Solución: capturar `ROOT` con `%~dp0..` antes de iniciar el parseo de argumentos (y antes de cualquier `shift`); `scripts/build.cmd` se guarda con CRLF.
- Archivos afectados: `scripts/build.cmd`.
- Verificación: `scripts\build.cmd --run` con compilación limpia desde cero, 10 tests en verde, `SMOKE TEST OK`, exit code 0 y 0 warnings de validación.

### [BLK-003] SDK version leída como `0x05000000` en vez de `5` (endianness del campo)

- ID: `BLK-003`
- Fecha: 2026-12-14
- Categoría: Loader/ELF (PT_SCE_PROC_PARAM)
- Commit: (Fase 1, pendiente de commit local)
- Síntoma: el test de integración condicional esperaba `sdk_version == 0x05000000` porque la inspección Python inicial mostraba el u32 como `0x05000000` (leído en BE por error de formato), pero el parser Rust devolvía `5` y la aserción fallaba.
- Causa raíz: los bytes reales del campo son `05 00 00 00` (LE) → u32 = `5`. La lectura inicial en Python con formato incorrecto invirtió el orden.
- Solución: corregir la aserción y el test sintético a `5` (`0x00000005`), documentando que el SDK real de `eboot.bin` es 5 (en `param.json` venía 0) y el de los PRX es 3.
- Archivos afectados: `rust/loader/src/lib.rs`, `rust/loader/src/elf64.rs`.
- Verificación: `cargo test --workspace` en verde (20 tests) y smoke test con `sdk_version (PT_SCE_PROC_PARAM): 0x5`, exit 0, 0 warnings VK_LAYER.

### [BLK-004] `+0x0C` de `PT_SCE_PROC_PARAM` es `entry_count`, no `sdk_version` (SDK real en `+0x10`)

- ID: `BLK-004`
- Fecha: 2026-12-14
- Categoría: Loader/ELF (`PT_SCE_PROC_PARAM`, layout SceProcessParam)
- Commit: corte `pre-v0.02`
- Síntoma: el parser exponía `sdk_version=5` (leía el u32 de `+0x0C`), cuando ese campo es `entry_count`; el SDK real (`0x09040001`, SDK 9.04) está en `+0x10`.
- Causa raíz: lectura inicial del layout sin contrastar los bytes completos `+0x08..+0x14`: `+0x08` magic `"ORBI"`, `+0x0C` entry_count (`5` en eboot, `3` en PRX), `+0x10` sdk_version (`0x09040001` en ambos).
- Solución: `SceProcParam` expone ahora `entry_count` (`+0x0C`) y `sdk_version` (`+0x10`); `ImageSummaryFlat`/`YoteiImageSummary` añaden `proc_param_entry_count`; tests sintético e integración corregidos a `entry_count=5`, `sdk_version=0x09040001`.
- Archivos afectados: `rust/loader/src/elf64.rs`, `rust/loader/src/lib.rs`, `rust/ffi/src/lib.rs`, `cpp/main.cpp`, `docs/phase1_loader_report.md`, `ESTADO_PROYECTO.md`.
- Verificación: `cargo test --workspace` en verde (20 tests) y smoke test con `PT_SCE_PROC_PARAM: entry_count=5 sdk_version=0x9040001`, exit 0, 0 warnings VK_LAYER. Corrige y sustituye la interpretación de `[BLK-003]`.

### [BLK-005] Semáforo `render_finished` reutilizado por frame-in-flight y orden de destrucción `VkSurfaceKHR` vs `HWND`

- ID: `BLK-005`
- Fecha: 2026-12-15
- Categoría: Vulkan WSI / Swapchain (`volk` + Dynamic Rendering)
- Commit: (Fase 2)
- Síntoma: indexar `render_finished_semaphores` por `frame_in_flight` (2) con 3 imágenes en swapchain permite reutilizar un semáforo aún retenido por el motor de presentación; además, destruir `HWND` dentro de `WM_CLOSE` antes de `vkDestroySurfaceKHR` invalida la superficie antes de destruirla.
- Causa raíz: desacoplamiento entre el número de frames en vuelo (2) y el número de imágenes del swapchain (3), más destrucción inmediata de ventana en `WM_CLOSE`.
- Solución: dimensionar `render_finished_semaphores_` al número de imágenes del swapchain (indexado por `image_index`) y diferir `DestroyWindow` a `Win32Window::destroy()` tras `VkSwapchain::shutdown()`.
- Archivos afectados: `cpp/gpu-vk/vk_swapchain.hpp`, `cpp/gpu-vk/vk_swapchain.cpp`, `cpp/gpu-vk/win32_window.cpp`.
- Verificación: `scripts\build.cmd --run` presenta 3 frames con `VK_FORMAT_B8G8R8A8_SRGB` y `MAILBOX` con 0 warnings/errores de `VK_LAYER_KHRONOS_validation`, exit code 0.

### [BLK-006] Capa implícita externa `VK_LAYER_RTSS` inyecta `VK_IMAGE_USAGE_STORAGE_BIT` sobre swapchain `B8G8R8A8_SRGB`

- ID: `BLK-006`
- Fecha: 2026-12-15
- Categoría: Vulkan WSI / Capas implícitas (`VK_LAYER_RTSS`)
- Commit: (Fase 3)
- Síntoma: al ejecutar `build\yotei_vk.exe` con `VK_LAYER_KHRONOS_validation`, aparecen errores `VUID-VkSwapchainCreateInfoKHR-imageFormat-01778` y `VUID-VkImageViewCreateInfo-usage-02275` indicando que `VK_FORMAT_B8G8R8A8_SRGB` no soporta `VK_IMAGE_USAGE_STORAGE_BIT`, pese a que `VkSwapchain` solo solicita `VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT`.
- Causa raíz: la capa implícita global de RivaTuner Statistics Server (`VK_LAYER_RTSS`, `RTSSVkLayer64.dll`, registrada en `HKLM\SOFTWARE\Khronos\Vulkan\ImplicitLayers`) intercepta `vkCreateSwapchainKHR` y añade `VK_IMAGE_USAGE_STORAGE_BIT | VK_IMAGE_USAGE_TRANSFER_SRC_BIT` al `imageUsage`, combinación no soportada por `VK_FORMAT_B8G8R8A8_SRGB` en NVIDIA.
- Solución: aislado el origen mediante `VK_LOADER_DEBUG=layer` y `VK_LOADER_LAYERS_DISABLE`; se conserva `VK_FORMAT_B8G8R8A8_SRGB` limpio sin hacks ni bypass en código y se documenta el diagnóstico en `docs/phase3_shader_report.md`.
- Archivos afectados: `docs/phase3_shader_report.md` (análisis de entorno).
- Verificación: con `VK_LOADER_LAYERS_DISABLE=VK_LAYER_RTSS`, tanto `scripts\build.cmd --run` (3 frames smoke) como `yotei_vk.exe --window` (2,160 frames) pasan con exit code 0, `SMOKE TEST OK` y 0 warnings/errores de `VK_LAYER_KHRONOS_validation`.

### [BLK-007] Colisión de macro `exception_code` en Windows SDK y aislamiento de cachés en disco `H:`

- ID: `BLK-007`
- Fecha: 2026-12-15
- Categoría: ABI/VEH & Build (`<excpt.h>` macro + `CARGO_TARGET_DIR`)
- Commit: (Fase 4)
- Síntoma: al incluir `<windows.h>` en `veh_guard.cpp` y `phase4_probes.cpp`, `<excpt.h>` define `#define exception_code _exception_code`, provocando error C2039 sobre el campo `VehFaultReport::exception_code`; adicionalmente, el cambio de `CARGO_TARGET_DIR` hacia `H:\...\_yotei_vk_cache\cargo_target` requería invalidar la caché de CMake cuando cambiaba la ruta.
- Causa raíz: expansión de macro del preprocesador de Windows SDK sobre nombres de miembro en structs C++ y persistencia del directorio Cargo en `build/`.
- Solución: renombrado el campo a `VehFaultReport::fault_code` y añadido registro `build\.cargo_target_dir` en `scripts/build.cmd` más resolución `resolve_cache_dir()` (`YOTEI_CACHE_DIR` > `cache_dir` en `local_config.toml`) en `cpp/main.cpp`.
- Archivos afectados: `cpp/abi-sys/veh_guard.hpp`, `cpp/abi-sys/veh_guard.cpp`, `cpp/abi-sys/phase4_probes.cpp`, `scripts/build.cmd`, `CMakeLists.txt`, `cpp/main.cpp`.
- Verificación: `cargo test --workspace` (32 tests), `scripts\build.cmd --run` y `build\yotei_vk.exe --boot-probe` completan con exit code 0 y 0 warnings de validación.

### [BLK-008] `syscall` (`0F 05`) en Windows x64 no genera excepcion y `PT_LOAD[8]` degradaba pagina compartida de `PT_LOAD[7]`

- ID: `BLK-008`
- Fecha: 2026-12-15
- Categoria: VEH / Windows x64 + Mapeador de segmentos (`VirtualProtect`)
- Commit: (Fase 4)
- Sintoma: (a) El autotest de `syscall` (`0F 05`) fallaba porque `execute_guarded` retornaba normal (`reason=4`, `is_syscall=0`): en Windows x64 el opcode `0F 05` es valido en user-mode y no lanza `ILLEGAL_INSTRUCTION`/`PRIV_INSTRUCTION`. (b) Tras corregirlo, el salto real a `e_entry` se detenia con AV falso en `offset 0x16b0b18` (`direccion fallida 0x6fc8b00`, dentro de `PT_LOAD[7]` RW).
- Causa raiz: (a) `0F 05` ejecuta una llamada real al kernel de Windows sin excepcion. (b) `PT_LOAD[7]` (`vaddr=0x1dec000`, RW) y `PT_LOAD[8]` (`vaddr=0x6fc8d50`, flags `R0W0X0`) comparten la pagina `0x6fc8000`; el `VirtualProtect` de `PT_LOAD[8]` degradaba toda la pagina a `PAGE_READONLY` y rompia la escritura de `PT_LOAD[7]`.
- Solucion: (a) `VehGuard::arm_syscall_trap` sobreescribe el byte `0x0F` con `0xCC` (`INT3`) y el VEH clasifica `EXCEPTION_BREAKPOINT` en direccion registrada como `VehStopReason::Syscall` publicando los bytes originales `0F 05`; el autotest arma la trampa antes de `execute_guarded`. (b) `memory_map.rs` combina los flags de todos los `PT_LOAD` que comparten pagina (OR) antes de aplicar `VirtualProtect` por rangos contiguos.
- Archivos afectados: `cpp/abi-sys/veh_guard.hpp`, `cpp/abi-sys/veh_guard.cpp`, `cpp/abi-sys/phase4_probes.cpp`, `rust/loader/src/memory_map.rs`, `rust/ffi/src/lib.rs`.
- Verificacion: `scripts\build.cmd --run` (autotest `VEH: syscall 0F 05 detectado y recuperado OK`, 3 frames, 0 warnings, `SMOKE TEST OK`, exit 0) y `build\yotei_vk.exe --boot-probe` (`41` llamadas HLE, parada real en `offset 0x167348c`, `BOOT PROBE OK`, exit 0).

### [BLK-009] `{49, 0xB8}` decimal en el despachador comun SysV->Win64 corrompia el stream (`xor` en vez de `REX.WB`)

- ID: `BLK-009`
- Fecha: 2026-12-15
- Categoria: ABI Trampolines (`abi_trampoline.cpp`)
- Commit: (Fase 4)
- Sintoma: al invocar el thunk de un slot `JMPREL` se producia `EXCEPTION_ACCESS_VIOLATION` (`0xC0000005`).
- Causa raiz: el literal `{49, 0xB8}` usaba 49 decimal (`0x31`, opcode `xor`) en lugar de `0x49` (`REX.WB`), corrompiendo la emision de `mov r8, imm64` del despachador comun.
- Solucion: corregido a `{0x49, 0xB8}` en `emit_common_sysv_to_win64_dispatcher`.
- Archivos afectados: `cpp/abi-sys/abi_trampoline.cpp`.
- Verificacion: autotest `ABI: Win64<->SysV OK (sum8=36, slot_thunk=... -> 3000210, RDI/RSI/XMM6..15 preservados)` y `--boot-probe` con despacho HLE vivo por slot.

### [BLK-010] Falso positivo de detector de bucles sobre `sceLibcMspaceMemalign` y commit del mspace LLE en `0x10_0000_0000`

- ID: `BLK-010`
- Fecha: 2026-12-16
- Categoría: HLE / `GuestAllocator` + `VehGuard` (`--boot-probe` y `--lle-libc`)
- Commit: (Fase 5)
- Síntoma: (a) En `--boot-probe`, la sonda cortaba por `loop_detected` tras 64 llamadas consecutivas a `sceLibcMspaceMemalign(1, 0x10)` aunque cada llamada devolvía un puntero nuevo válido del heap. (b) En `--boot-probe --lle-libc`, `libc.prx` fallaba con AV en `0x1000000020` y luego en `0x1026bfffa8` (~620 MiB) al inicializar su `mspace` sobre la región mapeada por `sceKernelBatchMap` (`libkernel::2SKEx6bSq-4`).
- Causa raíz: (a) La firma del detector de bucles solo comparaba `(slot_index, rdi, rsi)` sin incluir `rdx` ni el valor de retorno, confundiendo asignaciones sucesivas de tablas con un bucle sin progreso. (b) `sceKernelBatchMap` estaba como stub `return 0` y, al mapear regiones >64 MiB con `MEM_RESERVE`, las páginas del pie del mspace quedaban sin `MEM_COMMIT`.
- Solución: (a) Extendida la firma del detector a `(slot_index, rdi, rsi, rdx, outcome.value)` en `rust/hle/src/dispatcher.rs`. (b) Implementado `hle_batch_map` + `GuestAllocator::map_fixed_region` (commit perezoso hasta 1 GiB) y paginado bajo demanda (`demand_commits`) en `VehGuard` para regiones `MEM_RESERVE` privadas `PAGE_READWRITE`.
- Archivos afectados: `rust/hle/src/dispatcher.rs`, `rust/hle/src/guest_heap.rs`, `rust/hle/src/kernel.rs`, `cpp/abi-sys/veh_guard.hpp`, `cpp/abi-sys/veh_guard.cpp`.
- Verificación: `--boot-probe` alcanza las 1.024 llamadas sin bucle (`offset 0x169062e`) y `--boot-probe --lle-libc` inicializa el mspace nativo de `libc.prx` en `0x10_0000_0000` sin AV.

### [BLK-011] `ScePthreadMutex*` devolvía handle entero (`0x1`) y `libc.prx` LLE desreferenciaba `[mutex + 0x20]`

- ID: `BLK-011`
- Fecha: 2026-12-16
- Categoría: HLE `libkernel` + ABI `libc.prx` LLE
- Commit: (Fase 5)
- Síntoma: en `--boot-probe --lle-libc`, tras `scePthreadMutexInit`, `libc.prx` se detenía en `offset_libc=0xc75e` ejecutando `81 48 20 00 01 00 00` (`or dword ptr [rax+0x20], 0x100`) con `RAX=0x1` (`addr=0x21`).
- Causa raíz: en el ABI FreeBSD/PS5, `ScePthreadMutex`, `ScePthreadRwlock`, `ScePthreadCond` y sus `*attr` son punteros a estructuras en memoria; los handlers HLE anteriores escribían un entero secuencial (`1, 2, ...`) en `*out`.
- Solución: añadida `hle_alloc_opaque_sync_obj` en `rust/hle/src/kernel.rs` que respalda cada objeto de sincronización y atributo con un bloque de 128 bytes alineado a 16 en `GuestAllocator`, liberándolo en los `*Destroy`.
- Archivos afectados: `rust/hle/src/kernel.rs`.
- Verificación: `--boot-probe --lle-libc` completa limpiamente 1.024 llamadas (`BOOT PROBE OK`, exit code 0) y con `--max-hle-calls 8192` converge con el modo HLE en la frontera `rip_offset=0x16cbf19`.

### [BLK-012] Traza HLE cortada en `1.024` entradas y AV convergente en `rip_offset=0x16cbf19` (`libSceAgc::2JtWUUiYBXs`)

- ID: `BLK-012`
- Fecha: 2026-12-16
- Categoría: Forense HLE + `libSceAgc`
- Commit: (Fase 6)
- Síntoma: al superar `1.024` llamadas HLE/LLE con `--max-hle-calls 8192`, ambos modos fallaban en `rip_offset=0x16cbf19` (`mov ecx, [rax+0x38]`, `RAX=0x0`, `addr=0x38`) mientras `slot_trace_detailed` dejaba de grabar tras la entrada `#1024`, ocultando qué llamada previa había retornado `NULL`.
- Causa raíz: `slot_trace_detailed` era un `Vec` lineal acotado al inicio en lugar de un búfer circular, y el NID `libSceAgc::2JtWUUiYBXs` operaba como stub `return 0` en lugar de devolver una tabla de propiedades AGC válida en memoria invitada.
- Solución: convertido `slot_trace_detailed` a `VecDeque` circular (capacidad `64`) con `call_seq`, histograma global y resumen de fallbacks/stubs + volcado `[RIP-32..RIP)` en `VehGuard`; implementado `hle_agc_get_property_table` (`2JtWUUiYBXs`) en `rust/hle/src/agc.rs` alojando la tabla de propiedades (`+0x00..+0x18` subtablas válidas, `+0x30` array, `+0x38` contador `0`) en `GuestAllocator`.
- Archivos afectados: `rust/hle/src/dispatcher.rs`, `rust/hle/src/agc.rs`, `rust/ffi/src/lib.rs`, `cpp/abi-sys/veh_guard.hpp`, `cpp/abi-sys/veh_guard.cpp`, `cpp/abi-sys/phase4_probes.cpp`.
- Verificación: `--boot-probe` y `--boot-probe --lle-libc` superan `0x16cbf19`, completan `.init_array` y entran en `main()`.

### [BLK-013] AV convergente en `rip_offset=0x16b4e19` (`libSceAgc::f3dg2CSgRKY`) y E/S inicial en `/app0/`

- ID: `BLK-013`
- Fecha: 2026-12-16
- Categoría: `libSceAgc` + VFS `/app0/` + Subsistemas `libSce*`
- Commit: (Fase 6)
- Síntoma: tras entrar a `main()` con `--max-hle-calls 16384`, ambos modos se detenían en `rip_offset=0x16b4e19` (`mov rdx, [rax+0x10]; mov ecx, [rax+0x44]` con `RAX=0x0`) durante la inicialización de shaders de `Agc::Toolkit`, además de intentar abrir `/app0/cache_ps5/playgo.pgm` e invocar `libSceCoredump`, `libSceSaveData_native`, `libSceShare`, `libSceNpTrophy2`, `libSceNpUniversalDataSystem` y `libSceNpGameIntent`.
- Causa raíz: `libSceAgc::f3dg2CSgRKY` (`sce::Agc::createShader`) no escribía el puntero `Shader*` en `*rdi`, dejando `[0x6fc8b48]=NULL`, y faltaba una capa VFS de solo lectura para `/app0/` junto con los stubs coherentes de los subsistemas `libSce*` iniciales.
- Solución: implementado `hle_agc_create_shader` en `rust/hle/src/agc.rs` (alojando `Shader` de `256 B` en `GuestAllocator` con `header` en `+0x00`, `code` en `+0x10` y tamaño `256` en `+0x44`), `sceAgcDriverRegisterOwner`, el VFS estrictamente solo lectura `rust/hle/src/vfs.rs` (conectado a `libc` y `libkernel`, rechazando escrituras con `EROFS`), `snprintf`/`sprintf`, `libSceSysmodule` con tabla real `loaded_sysmodules`, y `13` módulos en `rust/hle/src/subsystems.rs`.
- Archivos afectados: `rust/hle/src/agc.rs`, `rust/hle/src/agc_driver.rs`, `rust/hle/src/vfs.rs`, `rust/hle/src/libc.rs`, `rust/hle/src/kernel.rs`, `rust/hle/src/sysmodule.rs`, `rust/hle/src/subsystems.rs`, `rust/hle/src/lib.rs`, `rust/ffi/src/lib.rs`.
- Verificación: `cargo test --workspace` (`40/40`), `0` fallbacks genéricos en ambos modos, `577` shaders AGC creados, `5.736.808 B` leídos de `/app0/` en modo HLE (`writes_rejected=0`) y `--boot-probe --lle-libc --max-hle-calls 16384` alcanza parada limpia por bucle `sceKernelUsleep` en `offset 0x109c3ba` sin crashes (`24` `scePthreadCreate`, `209` `FS:` emulados).

### [BLK-014] Bucle sin espera en `Equeue`, auto-deadlock en `MutexKind::Adaptive` y spinlock puro bajo `--timeout-ms`

- ID: `BLK-014`
- Fecha: 2026-12-16
- Categoría: Multihilo Win32 + `SyncEngine` + `VehGuard`
- Commit: (Fase 7, en curso)
- Síntoma: al activar los 24 hilos Win32 reales en `--boot-probe --lle-libc --threads`, dos trabajadores (`tid 0x17/0x18`) consumían 11.427 despachos en `sceKernelWaitEqueue` sin bloquearse; tras respaldar `Equeue`, el hilo principal se auto-bloqueaba en un `MutexKind::Adaptive` (`0x16818d3`); y tras corregir `Adaptive`, el proceso quedaba al 100% de CPU en un bucle de `libc.prx` (`offset_libc=0x3a8d4`) sin volver a entrar a HLE ni respetar `--timeout-ms`.
- Causa raíz: (1) `sceKernelWaitEqueue` devolvía inmediatamente en vez de esperar en el SO; (2) el motor usa un contador propio de reentrada sobre `MutexKind::Adaptive` (`raw_type=4`) esperando `SCE_KERNEL_ERROR_EDEADLK` inmediato ante auto-relock del mismo hilo; (3) el `--timeout-ms` solo se evaluaba al entrar en HLE, por lo que un bucle puro en código invitado (`libc.prx+0x3a8d4`, provocado tras un fallo de stubs `sceKernelApr*`) no se interrumpía.
- Solución: implementado `GuestEqueue` bloqueante real en `rust/hle/src/sync.rs` (espera fuera de `Mutex<HleDispatcher>` con rebanadas de 5 ms), tratado `MutexKind::Adaptive` con `EDEADLK` inmediato en auto-relock del mismo hilo, y añadido un watchdog cooperativo Win32 en `VehGuard` (`try_force_cooperative_stop_thread`) que solo redirige el contexto de un hilo si su `RIP` cae dentro de rangos registrados de código invitado puro.
- Archivos afectados: `rust/hle/src/sync.rs`, `rust/hle/src/kernel.rs`, `cpp/abi-sys/veh_guard.hpp`, `cpp/abi-sys/veh_guard.cpp`, `cpp/abi-sys/guest_threads.cpp`, `cpp/abi-sys/phase4_probes.cpp`.
- Verificación: `--boot-probe --lle-libc --max-hle-calls 16384 --timeout-ms 2000` lanza los 24 hilos Win32 reales (`fallos=0`), `FaWorkerIo1` despierta y supera `sceKernelUsleep(1000)` (`0x109c3ba`) en 1 solo sleep (`5.199` despachos, 100 NIDs únicos), y el watchdog captura con precisión `libc.prx+0x3a8d4` permitiendo identificar los stubs faltantes `sceKernelApr*`.

### [BLK-015] Deadlock por AV bajo `Mutex<HleDispatcher>` en `sceKernelAprWaitCommandBuffer` y subrangos de `16 KiB` en `sceKernelBatchMap`

- ID: `BLK-015`
- Fecha: 2026-12-16
- Categoría: HLE APR / `libSceAmpr` + `GuestAllocator` + `VehGuard`
- Commit: (Fase 7)
- Síntoma: (a) Tras registrar los 14 NIDs de `sceKernelApr*`, la sonda se congelaba permanentemente en el despacho `#5164..#5165` ignorando `--timeout-ms`. (b) Tras resolver `libSceAmpr` y habilitar lecturas reales solo lectura desde `/app0/`, el motor avanzó leyendo `25,3 MB` pero volvió a congelarse entre `#8975` y `#8990` justo después de `sceKernelBatchMap` (`#8943`, 20 entradas).
- Causa raíz: (a) `hle_apr_wait_command_buffer` escribía en `args[1]` (`RSI` basura) pese a que `sceKernelAprWaitCommandBuffer(SceAprSubmitId id)` solo recibe 1 argumento; el Access Violation dentro de Rust ocurría manteniendo `Mutex<HleDispatcher>`, y `VehGuard::restore_to_host` saltaba sin ejecutar `Drop` del lock, dejando el mutex permanentemente bloqueado. (b) `GuestAllocator::map_fixed_region` intentaba `VirtualAlloc(MEM_RESERVE | MEM_COMMIT)` sobre bloques de `64 KiB` ya reservados al recibir entradas de `16 KiB` en `sceKernelBatchMap`, fallando y provocando que `apr_cmdbuf_execute` escribiera en memoria sin commitear bajo `Mutex<HleDispatcher>`.
- Solución: (a) `hle_apr_wait_command_buffer` deja de desreferenciar `args[1]`. (b) `GuestAllocator::map_fixed_region` usa `VirtualQuery` por subrango (`MEM_COMMIT` reutilizado, `MEM_RESERVE` comprometido, `MEM_FREE` reservado+comprometido) y se añade `ensure_guest_range_writable` para validar/comprometer el rango destino antes de cualquier escritura en `apr_cmdbuf_execute` y salidas `sceKernelAprSubmitCommandBuffer*`.
- Archivos afectados: `rust/hle/src/kernel.rs`, `rust/hle/src/vfs.rs`, `rust/hle/src/ampr.rs`, `rust/hle/src/guest_heap.rs`, `cpp/abi-sys/phase4_probes.cpp`.
- Verificación: `cargo test --workspace` (`43/43`, 0 warnings) y `--boot-probe --lle-libc --threads --max-hle-calls 16384 --timeout-ms 3000` completan sin bloqueos (`12.014` despachos, `33` hilos Win32 reales con `fallos=0`, `14` archivos / `26.905.706 B` leídos en modo solo lectura hasta `/app0/sounds/scream/_generated/buss_config.bus`, `1.482` shaders AGC, nueva frontera limpia `offset=0x16c2884`, `BOOT PROBE OK`).

### [BLK-016] `R9=0xffffffff` en `0x16c2884` por tabla `2JtWUUiYBXs` vacía y AVs en `0x16c9c63`/`0x16bd0a6` por `sce::Agc::Shader` incompleto

- ID: `BLK-016`
- Fecha: 2026-12-16
- Categoría: `libSceAgc` (ConfigTable + `sce::Agc::Shader`)
- Commit: (Fase 8)
- Síntoma: (a) En `offset=0x16c2884`, `StateBuffer::setState` leía `RDI+R9*4` con `R9=0xffffffff`. (b) Tras resolverlo, aparecieron AVs en `0x16c9c63` (`m_specials`/`m_stage_info` nulos) y `0x16bd0a6` (offsets `u16` en `m_specials_meta` leídos como `0` en vez de centinela ausente `0xffff`).
- Causa raíz: (a) La tabla `libSceAgc::2JtWUUiYBXs` exponía `entry_count=0`, provocando que el buscador de hashes devolviera centinelas `-1` (`0xffffffff`) como índice de registro. (b) `hle_agc_create_shader` alojaba solo 256 B sin sub-bloques válidos en `+0x08` (`m_specials`), `+0x28` (`m_stage_info`) ni `+0x180..+0x1c0` (`m_specials_meta` rellenado con `0xff`).
- Solución: poblados los 51 hashes y bloques (`8B`/`16B`/`32B`/`136B`) de `2JtWUUiYBXs` con `m_offset` en `1..=60` y `m_data=0` en `rust/hle/src/agc.rs`, y ampliado `sce::Agc::Shader` a 512 B con sub-bloques válidos y `m_specials_meta` a `0xff`.
- Archivos afectados: `rust/hle/src/agc.rs`.
- Verificación: `--boot-probe --lle-libc --threads` supera `0x16c2884`, `0x16c9c63` y `0x16bd0a6`, registrando `ports=1`, `reg_calls=4`, `buffers=8` (`3840x2160`) en `libSceVideoOut` y `1.482` shaders AGC sin fallos.

### [BLK-017] Polling infinito en `sceAudioOut2PortGetState` (`0x344bcc`) y spin-wait GPU label (`0x15ca51e`/`0x15cad12`) por paquetes PM4 omitidos

- ID: `BLK-017`
- Fecha: 2026-12-16
- Categoría: `libSceAudioOut2` + `libSceAgc`/`libSceAgcDriver` (PM4)
- Commit: (Fase 8)
- Síntoma: (a) Un hilo de audio hacía polling infinito sobre `sceAudioOut2PortGetState` en `0x344bcc`. (b) Los workers `JobWorker7`/`JobWorker8` quedaban en spin-wait `rdtsc` esperando un GPU label de 64 bits en `[r14]` (`0x15ca51e`, `0x15cad12`) mientras el motor nunca alcanzaba `SubmitDcb`/`SubmitAcb` (`submits=0`).
- Causa raíz: (a) `SceAudioOut2PortState` no rellenaba `+0x00 u16 output=1`, `+0x02 u8 channel=2`, `+0x04 i16 volume=100`, `+0x06 u16 flag=0`. (b) Los constructores PM4 de `libSceAgc` (`eZ4+17OQz4Q`, `wr23dPKyWc0`, `e1DFTg+Sd8U`, `cFazmnXpJOE`, `KT-hTp-Ch14`) eran no-op y no avanzaban `curr_ptr` (`[cmdbuf+0x10]`), por lo que el motor veía tamaño `0` y omitía `SubmitAcb`/`SubmitDcb`, dejando los GPU labels en `0`.
- Solución: implementado el layout real de `SceAudioOut2PortState` en `rust/hle/src/audio_out2.rs`, emisión real de paquetes PM4 Type-3 (`RELEASE_MEM` `0x49`, `INDIRECT_BUFFER` `0x3F`, `NOP` `0x10`) sobre `CommandBuffer` en `rust/hle/src/agc.rs`, y recorrido recursivo de `INDIRECT_BUFFER` + escritura de labels `RELEASE_MEM` en `rust/hle/src/agc_driver.rs`.
- Archivos afectados: `rust/hle/src/audio_out2.rs`, `rust/hle/src/agc.rs`, `rust/hle/src/agc_driver.rs`.
- Verificación: `ScreamWorker` sale del polling de `AudioOut2` (`contexts=1`, `ports=1`), el motor emite el primer Async Compute Buffer real (`acb_submits=1`, `cmd_bytes=136`, `pm4_pkts=16`) y desbloquea `JobWorker8`.

### [BLK-018] AVs por `m_stage` ausente (`0xa74fd4`), `sce::Agc::Register` sin inicializar, handles u64 de `AudioOut2` y pila principal en `0xb50714`

- ID: `BLK-018`
- Fecha: 2026-12-16
- Categoría: `libSceAgc` (`Shader`/`Register`) + `libSceAudioOut2` + Pila 4 MiB / `VehGuard`
- Commit: (Fase 8)
- Síntoma: (a) AV en `StateBuffer::setState` (`0x16c2884`, `R9=0x60d707a0`) por registros en pila sin inicializar. (b) AV en `caller_offset=0xa74fd4` porque todos los shaders se marcaban con `m_stage=0`. (c) Fallbacks/handles inválidos en `libSceAudioOut2`, `libSceAcm` y `libSceAjm`. (d) Desbordamiento silencioso de la pila principal (`256 KiB`) en `offset=0xb50714` (`RBP - RSP = 0x5fb20`, ~384 KiB), produciendo `0xC0000005` en `RSP-8` y excepciones anidadas si `VehGuard` decodificaba `ctx->Rip` ilegible.
- Causa raíz: (a) `libSceAgc::dbOlWdppb4o` y `D9sr1xGUriE` no inicializaban los arrays `sce::Agc::Register` (`{ u32 m_offset, u32 m_data }`). (b) `hle_agc_create_shader` no copiaba `m_stage` (`+0x5a`) ni `m_codeSize` (`+0x44`) desde la cabecera AGC real (`"1234"`). (c) En PS5 `sceAudioOut2ContextCreate` escribe un handle `u64` en `args[3]` (`RCX`), `UserCreate` en `args[1]` y `PortCreate` en `args[2]`, y `sceAudioOut2ContextGetQueueLevel` (`R7d0F1g2qsU`) requiere `*rsi=0`, `*rdx=1`. (d) `kGuestStackPages=64` (`256 KiB`) era insuficiente para marcos >384 KiB de `eboot.bin`.
- Solución: implementados constructores seguros de registros en `dbOlWdppb4o`/`D9sr1xGUriE`, copia validada de `m_stage` y `m_codeSize` con `ensure_guest_range_readable` en `hle_agc_create_shader`, firmas PS5 exactas de `libSceAudioOut2` + tablas de `libSceAcm` (5 NIDs) y `libSceAjm` (17 NIDs), blindaje `is_range_readable(ctx->Rip)` en `cpp/abi-sys/veh_guard.cpp`, y ampliación de la pila principal dedicada a `4 MiB` (`kGuestStackPages=1024`) en `cpp/abi-sys/phase4_probes.cpp`.
- Archivos afectados: `rust/hle/src/agc.rs`, `rust/hle/src/audio_out2.rs`, `rust/hle/src/subsystems.rs`, `rust/hle/src/guest_heap.rs`, `cpp/abi-sys/veh_guard.cpp`, `cpp/abi-sys/phase4_probes.cpp`.
- Verificación: `eboot.bin` supera `0xa74fd4` y `0xb50714` con `0` fallos en los 33 hilos trabajadores Win32 y alcanza el ciclo de dibujo principal (`SubmitDcb`).

### [BLK-019] Spin-wait de GPU label en `0x15cad12` y `0xd62b02` por encadenado DCB PM4 y `setFlip` sin implementar

- ID: `BLK-019`
- Fecha: 2026-12-16
- Categoría: `libSceAgc` / `libSceAgcDriver` (Encadenado DCB PM4 + Flip)
- Commit: (Fase 8)
- Síntoma: (a) Un `JobWorker` quedaba en spin-wait `rdtsc` en `0x15cad12` tras el primer `SubmitAcb` cuando `0xb32d60` reseteaba el `CommandBuffer`. (b) Tras alcanzar el primer `SubmitDcb` real (`0xd6252c`), el hilo principal quedaba esperando el GPU label final del frame en `0xd62b02` mientras el DCB solo contenía 32 bytes.
- Causa raíz: (a) Tras el reset del `CommandBuffer` en `0xb32d60`, el emisor `wr23dPKyWc0`/`eZ4+17OQz4Q` encontraba el buffer sin chunk asignado y no completaba el GPU label. (b) El motor encadena los chunks del Draw Command Buffer mediante `VEGu4dixjUg` (`getChainPacketSize = 16 B`) y `xSAR0LTcRKM` (`INDIRECT_BUFFER` `0x3F`), emite el `RELEASE_MEM` del DCB vía `i1jyy49AjXU` (`0x16c4a48`/`0x16c4ab2`) y programa el flip mediante `YUeqkyT7mEQ` (`sce::Agc::Core::setFlip`, `0xd61b59`), que estaban como `stub0`.
- Solución: añadido respaldo de escritura segura del GPU label cuando `emit_pm4_dwords` detecta `CommandBuffer` sin chunk, implementados `VEGu4dixjUg` (`16`), `xSAR0LTcRKM` (`INDIRECT_BUFFER` `0x3F`), `i1jyy49AjXU` (`RELEASE_MEM` `0x49`), `57labkp+rSQ`/`aJf+j5yntiU` (`NOP` `0x10`) y `YUeqkyT7mEQ` (acoplado a `VideoOutState::record_flip` y `EVFILT_DISPLAY`), y ampliado el recorrido anti-ciclos de `INDIRECT_BUFFER` en `rust/hle/src/agc_driver.rs` hasta profundidad `128`.
- Archivos afectados: `rust/hle/src/agc.rs`, `rust/hle/src/agc_driver.rs`.
- Verificación: `cargo test --workspace` (`47/47`) y `--boot-probe --lle-libc --threads --max-hle-calls 32768 --timeout-ms 5000` completan el primer frame GPU (`dcb_submits=1`, `acb_submits=2`, `pm4_pkts=606`), registran el primer flip real (`VideoOut: flips=1`, `3840x2160`, `8` buffers), desbloquean los `33` workers (`fallos=0`) y avanzan hasta `caller_offset=0xec76fa` con `BOOT PROBE OK` y exit code `0`.

### [BLK-020] Bloqueo tras flip #2 por colapso booleano de `EVFILT_GRAPHICS_CORE`, EOP espurios y convención `rc == 0` en `ThreadJoin`/`spawn`

- ID: `BLK-020`
- Fecha: 2026-12-17
- Categoría: `SyncEngine` (`GuestEqueue` + `ThreadJoin`) / `libSceAgcDriver`
- Commit: (Fase 9)
- Síntoma: al pedir `--target-flips 5`, el motor se quedaba detenido tras `flips=2` con el hilo `ProxySetSync` dormido indefinidamente en `sceKernelWaitEqueue(0x40000005)` y `joined_hle=0`.
- Causa raíz: (1) `GuestEqueue` modelaba los eventos pendientes como un booleano en lugar de un contador, colapsando múltiples señales `EVFILT_GRAPHICS_CORE` en una sola; (2) `SetFlip` disparaba EOP de gráficos indebidamente y `SubmitDcb`/`SubmitAcb` no contabilizaban los `RELEASE_MEM` con `int_sel != 0`; (3) `PendingBlockingOp::ThreadJoin` y `hle_pthread_create` comprobaban `rc != 0` en lugar de `rc == 0` respecto a la convención C de `GuestThreadManager`.
- Solución: se migró `GuestEqueue` a `pending_triggers: u64`, se propagó `int_sel`/`int_ctxid` en `libSceAgc::wr23dPKyWc0` para que `agc_driver.rs` dispare `EVFILT_GRAPHICS_CORE` exactamente según `Pm4SubmitSummary.eop_interrupts` (sin EOP en `SetFlip`), y se corrigió la comprobación `rc == 0` en `sync.rs` y `kernel.rs`.
- Archivos afectados: `rust/hle/src/sync.rs`, `rust/hle/src/kernel.rs`, `rust/hle/src/agc.rs`, `rust/hle/src/agc_driver.rs`, `rust/hle/src/pm4.rs`.
- Verificación: `cargo test --workspace` (`53/53`) y `--boot-probe --lle-libc --threads --target-flips 5` completan determinísticamente `flips=5` (`3.782` paquetes PM4, `joined_hle=1`, `fallos=0`) y hasta `flips=11` (`10.154` PM4) en ráfaga `--target-flips 12`.

### [BLK-021] Framebuffers `MEM_RESERVE` ilegibles en `libSceVideoOut` y truncado a 6 argumentos SysV en emisores PM4 de `libSceAgc`

- ID: `BLK-021`
- Fecha: 2026-12-17
- Categoría: `GuestAllocator` + ABI `jmprel_slot_bridge` + `libSceAgc`
- Commit: (Fase 9)
- Síntoma: los buffers registrados en `libSceVideoOut` (`0x5005160000`, `3840x2160`) fallaban la comprobación de lectura directa por estar en páginas `MEM_RESERVE` aún no tocadas por CPU; además, emisores de `libSceAgc` con >6 argumentos SysV (`wr23dPKyWc0`, `DMA_DATA`, `LOAD_*_REG_INDEX`) perdían los parámetros de pila.
- Causa raíz: `ensure_guest_range_readable` solo comprobaba páginas ya comprometidas sin realizar `VirtualAlloc(..., MEM_COMMIT, PAGE_READWRITE)` sobre reservas privadas de `GuestAllocator`, y `jmprel_slot_bridge` solo copiaba los 6 registros `rdi..r9`.
- Solución: se añadió `ensure_guest_range_readable_commit_rw` en `rust/hle/src/guest_heap.rs` (usado por `inspect_guest_framebuffer` y `copy_last_frame_to_rgba8`), se amplió `jmprel_slot_bridge` en `cpp/abi-sys/phase4_probes.cpp` a `12` argumentos (`args6` + 6 slots de pila SysV) y se implementaron los 25 emisores/parcheadores PM4 de `libSceAgc`.
- Archivos afectados: `rust/hle/src/guest_heap.rs`, `rust/hle/src/video_out.rs`, `rust/hle/src/agc.rs`, `cpp/abi-sys/phase4_probes.cpp`.
- Verificación: `VideoOut FB snapshot` reporta `readable=si` en `0x5005160000` (`3840x2160`), `0` stubs activos de `libSceAgc` y `13` opcodes PM4 decodificados en `--target-flips 5`.

### [BLK-022] Validación Vulkan 1.3 (`VUID-VkSwapchainCreateInfoKHR-imageFormat-01778` y `nonCoherentAtomSize`) al añadir `TRANSFER_DST` + staging RGBA8 en `--boot-window`

- ID: `BLK-022`
- Fecha: 2026-12-17
- Categoría: Vulkan 1.3 WSI (`VkSwapchain` + VMA + `--boot-window`)
- Commit: (Fase 9)
- Síntoma: al solicitar `VK_IMAGE_USAGE_TRANSFER_DST_BIT` en el swapchain `VK_FORMAT_B8G8R8A8_SRGB` para el puente gráfico `--boot-window`, la validación Vulkan podía disparar `VUID-VkSwapchainCreateInfoKHR-imageFormat-01778` en combinación con capas implícitas externas (`VK_LAYER_RTSS`) o formatos sin soporte blit.
- Causa raíz: faltaba comprobar explícitamente `VK_FORMAT_FEATURE_BLIT_SRC_BIT`/`SAMPLED_IMAGE_FILTER_LINEAR_BIT`/`BLIT_DST_BIT` antes de habilitar `TRANSFER_DST_BIT`, usar `VK_WHOLE_SIZE` en `vmaFlushAllocation` y acotar la solicitud de `TRANSFER_DST_BIT` al modo `--boot-window`.
- Solución: se incorporó la comprobación de propiedades de formato blit en `VkSwapchain::create_swapchain_resources`, se acotó `TRANSFER_DST_BIT` mediante `VkSwapchainConfig::enable_transfer_dst` (solo activo en `--boot-window`), y se usó `VK_WHOLE_SIZE` en `vmaFlushAllocation` para evitar warnings de alineación.
- Archivos afectados: `cpp/gpu-vk/vk_swapchain.hpp`, `cpp/gpu-vk/vk_swapchain.cpp`, `cpp/main.cpp`.
- Verificación: con `VK_LOADER_LAYERS_DISABLE=VK_LAYER_RTSS`, tanto `scripts\build.cmd --run` (`SMOKE TEST OK`) como `build\yotei_vk.exe --boot-window-smoke` (`BOOT WINDOW OK`, `838` frames Vulkan presentados) finalizan con exit code `0` y `0` warnings/errores de `VK_LAYER_KHRONOS_validation`.

### [BLK-023] Excepción `0xc0000094` (`div r15d`) en `MovieDecoder` por `maxFrameBufferSize = 0` e inversión de `3RQ5aQfnstU`

- ID: `BLK-023`
- Fecha: 2026-12-17
- Categoría: `libSceVideodec2` + `MovieDecoder` (`eboot.bin`)
- Commit: (Fase 10)
- Síntoma: al superar `flip #11`, (a) escribir `1` en `libSceSystemService::3RQ5aQfnstU` provocaba `inc esi` en `0x14757c2..0x1475884` saltándose la carga de `v_splash_america.bsf`; (b) con el vídeo activo, el hilo `MovieDecoder` sufría división por cero (`0xc0000094`, `div r15d` en `0xeb242a`) al repartir el pool de framebuffers NV12.
- Causa raíz: `3RQ5aQfnstU` devuelve `bool *out_skip_splash` (`0` para reproducir intro), y `sceVideodec2QueryDecoderMemoryInfo` (`qqMCwlULR+E`) no rellenaba `+0x38 maxFrameBufferSize` ni `+0x40 frameBufferAlignment` en `SceVideodec2DecoderMemoryInfo` (`thisSize = 0x48`).
- Solución: corregido `hle_sysservice_query_splash_status` en `rust/hle/src/subsystems.rs` para escribir `0u8`, e implementado `rust/hle/src/videodec2.rs` con los 9/9 NIDs verificados por SHA-1, cálculo alineado a 64 KiB de `maxFrameBufferSize` y ejecución de decodificación fuera de `Mutex<HleDispatcher>` mediante `PendingBlockingOp::Videodec2Decode`.
- Archivos afectados: `rust/hle/src/subsystems.rs`, `rust/hle/src/videodec2.rs`, `rust/hle/src/sync.rs`, `rust/hle/src/dispatcher.rs`.
- Verificación: `MovieDecoder` abre `/app0/movies/cutscene/v_splash_america.bsf` y ejecuta llamadas `sceVideodec2Decode` con `0` fallos en los `34` hilos Win32.

### [BLK-024] `codec=HEVC` y `frames_decoded=0` por mapeo invertido de `SCE_VIDEODEC2_TYPE_AVC = 1` y carga dinámica MFT sin `mfuuid.dll`

- ID: `BLK-024`
- Fecha: 2026-12-17
- Categoría: `libSceVideodec2` + Windows MFT (`mft_video_decoder.cpp`)
- Commit: (Fase 10)
- Síntoma: en la primera corrida con MFT activo, `MovieDecoder` envió `582` Access Units de `v_splash_america.bsf` (H.264 Annex-B High@L4.2) pero `Videodec2` reportó `codec=HEVC` y `frames_decoded=0`. Además, `mfuuid.dll` no existe como DLL en `System32` en Windows 11.
- Causa raíz: `parse_decoder_config` mapeaba `codec_raw == 1` a `VIDEODEC2_CODEC_HEVC`, cuando en el SDK PS4/PS5 `SCE_VIDEODEC2_TYPE_AVC == 1` y HEVC usa `2`/`0x100`. En el lado C++, enlazar `mfuuid` dinámicamente fallaba sin definir los GUIDs estáticamente.
- Solución: corregido `parse_decoder_config` en `rust/hle/src/videodec2.rs` (`codec_raw == 2 || 0x100` -> `HEVC`, `1` -> `AVC`), implementados GUIDs estáticos verificados contra Windows SDK `10.0.26100` con carga dinámica de `mfplat.dll`/`ole32.dll` en `cpp/media/mft_video_decoder.{hpp,cpp}`, y compactado NV12 respetando `MF_MT_MINIMUM_DISPLAY_APERTURE`.
- Archivos afectados: `rust/hle/src/videodec2.rs`, `cpp/media/mft_video_decoder.hpp`, `cpp/media/mft_video_decoder.cpp`, `CMakeLists.txt`.
- Verificación: `--boot-probe --lle-libc --threads --target-flips 20` y `--boot-window-smoke` decodifican `10` cuadros reales H.264 a `1920x1080` (`MFT=activo, codec=H.264, fnv64=0x982e13d2d03903ed`) y presentan `1.797` blits `[VIDEO]` en Vulkan 1.3 con `validation_msgs=0`.

### [BLK-025] Fallbacks `libkernel::tU5e3f9gSiU` (`sceKernelIsTrinityMode`) y `libSceAmpr::j0+3uJMxYJY` tras activar `MovieDecoder`

- ID: `BLK-025`
- Fecha: 2026-12-17
- Categoría: HLE `libkernel` / `libSceAmpr` + Capas Vulkan implícitas
- Commit: (Fase 10)
- Síntoma: al superar `flip #11` y abrir `v_splash_america.bsf` + `noloc.larc`, la auditoría de fallbacks registró `libkernel::tU5e3f9gSiU x2 [stub0]` y `libSceAmpr::j0+3uJMxYJY x64 [fallback]`.
- Causa raíz: `tU5e3f9gSiU` (resuelto por SHA-1 a `sceKernelIsTrinityMode`, invocado desde `0x8f46a7`) seguía como `stub_entry`, y `libSceAmpr::j0+3uJMxYJY` (invocado en los wrappers `0xf2940`/`0xf29e0`) no estaba registrado en `rust/hle/src/ampr.rs`.
- Solución: promovido `libkernel::tU5e3f9gSiU` a handler implementado `sceKernelIsTrinityMode` (`0` = PS5 base) en `rust/hle/src/kernel.rs` y añadido `libSceAmpr::j0+3uJMxYJY` en `rust/hle/src/ampr.rs`, cubiertos por tests unitarios en `rust/hle/src/lib.rs`.
- Archivos afectados: `rust/hle/src/kernel.rs`, `rust/hle/src/ampr.rs`, `rust/hle/src/lib.rs`.
- Verificación: `cargo test --workspace` (`55/55`), `--boot-probe --target-flips 20` y `--boot-window-smoke` finalizan con `Fallbacks/stubs no implementados invocados: 0` y exit code `0`.

### [BLK-026] Techo de 10 cuadros en `MovieDecoder` por corrupción de pila en `AudioOut2` y alineación `< 2 MiB` en `MapNamedDirectMemory`

- ID: `BLK-026`
- Fecha: 2026-12-17
- Categoría: `libSceAudioOut2` + `libkernel` (`DirectMemory`) + `MovieDecoder`
- Commit: (Fase 11)
- Síntoma: tras decodificar los 10 primeros cuadros de `/app0/movies/cutscene/v_splash_america.bsf`, `MovieDecoder` quedaba esperando indefinidamente en `scePthreadCondWait` mientras `AudioOut2` reportaba `pushes=0, advances=0` y `NCA::PumpThread` nunca arrancaba.
- Causa raíz: (1) `hle_audio2_context_query_memory` escribía 16 bytes en `args[1]` (`u64 *outSize`), sobrescribiendo `SceAudioOut2ContextParam` contiguo en la pila del llamador (`[rbp-70h]`); (2) `hle_map_direct_memory` solo alineaba a 64 KiB ignorando `maxPageSize = 2 MiB` (`0x20_0000`) pedido por el motor de audio; (3) `libSceAcm::ZIXln2K3XMk` y `8fe55ktlNVo` estaban sin implementación con estado.
- Solución: corregido `hle_audio2_context_query_memory` en `rust/hle/src/audio_out2.rs` para escribir exactamente 8 bytes (`64 * 1024`), añadida alineación de hasta 2 MiB en `hle_map_direct_memory` (`rust/hle/src/kernel.rs`) e implementados `hle_acm_context_create`/`hle_acm_submit_job` en `rust/hle/src/subsystems.rs`.
- Archivos afectados: `rust/hle/src/audio_out2.rs`, `rust/hle/src/kernel.rs`, `rust/hle/src/subsystems.rs`.
- Verificación: `NCA::PumpThread` (`entry_off=0x348380`) arranca en `--boot-probe --lle-libc --threads`, `AudioOut2` sube a `contexts=2 ports=43 pushes=201 advances=201`, `VFS` alcanza `14` archivos (`noloc.larc`) y `Videodec2` supera el techo de 10 cuadros (`frames_decoded=11`).

### [BLK-027] `DRAWS=0`/`DISPATCHES=0`, `SET_UCONFIG uniq=0` y `VS=0x6600`/`PS=0x0` por `CommandBuffer` sin expandir e intercambio de opcodes `0x63`/`0x64`/`0x9F`

- ID: `BLK-027`
- Fecha: 2026-12-18
- Categoría: `libSceAgc` + PM4 RDNA2 (`pm4.rs`, `agc.rs`, `guest_threads.cpp`)
- Commit: (Fase 11)
- Síntoma: tras `37` flips y `33.958` paquetes PM4, los command buffers reportaban `DRAWS=0` y `DISPATCHES=0`; y al activar la expansión SysV aparecían `DRAWS=457 (sh_match=0)`, `SET_UCONFIG uniq=0`, `VS=0x6600` y `PS=0x0`.
- Causa raíz: (1) los emisores de `libSceAgc` no invocaban el callback `outOfSpace` SysV de `CommandBuffer` al llenarse el chunk, descartando los paquetes `DRAW_*`/`DISPATCH_*` reales; (2) `pm4.rs` y `agc.rs` tenían intercambiados los opcodes RDNA2 `0x63` (`IT_LOAD_SH_REG_INDEX`) y `0x9F` (`IT_LOAD_CONTEXT_REG_INDEX`), y faltaban los parcheadores `6lNcCp+fxi4`/`vRoArM9zaIk` para `0x64` (`IT_LOAD_UCONFIG_REG_INDEX`).
- Solución: añadida expansión SysV fuera de `Mutex<HleDispatcher>` mediante `PendingBlockingOp::AgcExpandAndEmit` (`SyncEngine::call_sysv` -> `GuestThreadManager::ffi_call_sysv_callback`), corregidos los opcodes `0x63`/`0x64`/`0x9F` en `rust/hle/src/pm4.rs` y `rust/hle/src/agc.rs`, e implementados los parcheadores `6lNcCp+fxi4`/`vRoArM9zaIk`.
- Archivos afectados: `rust/hle/src/pm4.rs`, `rust/hle/src/agc.rs`, `rust/hle/src/dispatcher.rs`, `rust/hle/src/sync.rs`, `rust/ffi/src/lib.rs`, `cpp/abi-sys/guest_threads.{hpp,cpp}`, `cpp/abi-sys/phase4_probes.cpp`.
- Verificación: `cargo test --workspace` (`55/55`) y sonda real de 25 s (`probe_pm4fix.out`) alcanzan `DRAWS=413 (sh_match=413)`, `DISPATCHES=2114 (sh_match=2114)`, `SET_UCONFIG=429 (uniq=4)`, `VS=0x80003f9b00`, `PS=0x8000416a00` y `CS=0x2098d80ad00`.

### [BLK-028] `CB0=0x0`, deadlock en `SuspendThread`/UAF al cerrar hilos, DPB de 38 AUs en MFT y contención global en `Mutex<HleDispatcher>`

- ID: `BLK-028`
- Fecha: 2026-12-18
- Categoría: PM4 Oberon + MT Win32 (`veh_guard.cpp`, `guest_threads.cpp`) + MFT + HLE Lock-Free
- Commit: (Fase 11)
- Síntoma: (1) `CB0` aparecía en `0x0` pese a `DRAWS > 0`; (2) cierres multihilo podían bloquearse en `SuspendThread` o sufrir UAF si algún worker no completaba `WaitForSingleObject`; (3) Windows MFT retenía 38 AUs en su DPB antes de entregar el primer cuadro; (4) `Mutex<HleDispatcher>` serializaba operaciones de sincronización de alta frecuencia (`ScreamWorker1/2` y `AudioOut2`).
- Causa raíz: (1) `pm4.rs` solo mapeaba offsets GFX10.3 (`CB_COLOR0_BASE=0xA318`) y no los offsets PS5 Oberon (`0xA04B` con stride `0xF`); (2) `try_force_cooperative_stop_thread` consultaba contenedores compartidos tras `SuspendThread` y `shutdown_and_join_all` liberaba pilas/TLS de hilos no unidos; (3) faltaba `CODECAPI_AVLowLatencyMode` y mapeo de `NO_PTS` en MFT; (4) todos los despachos HLE tomaban el `Mutex<HleDispatcher>` global.
- Solución: añadidos offsets Oberon prioritarios en `rust/hle/src/pm4.rs`, copiado en pila previo a `SuspendThread` y comprobación `WAIT_OBJECT_0` en `cpp/abi-sys/veh_guard.cpp`, liberación condicional `joined[i]` en `cpp/abi-sys/guest_threads.cpp`, activado `CODECAPI_AVLowLatencyMode` + reloj sintético `NO_PTS` en `cpp/media/mft_video_decoder.cpp`, y añadido `mutexes: RwLock` + fast-path lock-free `HleDispatcher::try_fast_path_concurrent` (`sync.rs`, `dispatcher.rs`, `rust/ffi/src/lib.rs`).
- Archivos afectados: `rust/hle/src/pm4.rs`, `cpp/abi-sys/veh_guard.cpp`, `cpp/abi-sys/guest_threads.cpp`, `cpp/media/mft_video_decoder.cpp`, `rust/hle/src/sync.rs`, `rust/hle/src/dispatcher.rs`, `rust/ffi/src/lib.rs`.
- Verificación: sonda Release de 50 flips (`probe_p11_rel75.out`, `EXIT=0`, `fallbacks=0`) alcanza `flips=50`, `DRAWS=1201 (sh_match=1201)`, `DISPATCHES=5535 (sh_match=5535)`, `CB0=0x5056b90000 (3840x2160)`, MFT reduce DPB de 38 a 2 AUs, y `35` hilos cierran con `fallos=0`.

### [BLK-029] `libSceAjm` con 17 NIDs en `stub_return_zero` y `AxoDrINp4J8` devolviendo handle en `RAX` en vez de escribir `*pInstance`

- ID: `BLK-029`
- Fecha: 2026-12-18
- Categoría: HLE `libSceAjm` (`ajm.rs`, `subsystems.rs`, `dispatcher.rs`)
- Commit: (Fase 11)
- Síntoma: los 17 NIDs de `libSceAjm` importados por `eboot.bin` (instancias, parser ATRAC9, `BatchInitialize`, `BatchJobControl`, `BatchJobRunSplit`, `BatchStart`, `BatchWait`) estaban en `stub_return_zero` dentro de `subsystems.rs`; en particular `sceAjmInstanceCreate` (`AxoDrINp4J8`) devolvía el handle en `RAX` en vez de escribir `*pInstance` y retornar `0`, y `ScreamWorker2`/`ScreamWorker1` invocaban `sceAjmBatchInitialize`, `sceAjmBatchJobStatistics`, `sceAcmBatchWait` y `sceAcmSubmitJob_hle` sin obtener estado real del lado HLE.
- Causa raíz: `libSceAjm` no tenía módulo dedicado ni estado (`AjmState`/`AjmInstance`); los stubs no implementaban el parser ATRAC9 ni el drenaje PCM S16LE hacia el buffer de salida, y la firma convencional de `AxoDrINp4J8` se interpretó como retorno por valor.
- Solución: creado módulo dedicado `rust/hle/src/ajm.rs` con los 17 handlers reales (instancias, parser ATRAC9, `BatchInitialize`, `BatchJobControl`, `BatchJobRunSplit` con sideband y silencio PCM S16LE, `BatchStart`, `BatchWait`), corregido `sceAjmInstanceCreate` para escribir `*pInstance` y devolver `0`, registrado el módulo en `rust/hle/src/lib.rs` y `rust/hle/src/dispatcher.rs` y retirado de `subsystems.rs`.
- Archivos afectados: `rust/hle/src/ajm.rs`, `rust/hle/src/lib.rs`, `rust/hle/src/dispatcher.rs`, `rust/hle/src/subsystems.rs`.
- Verificación: `cargo test --workspace` (`8+23+16+8` tests) y sonda Release (`probe_ajm3.out`, `EXIT=0`) con llamadas HLE reales a `libSceAjm`/`libSceAcm` (`sceAjmBatchInitialize`, `sceAjmBatchJobStatistics`, `sceAcmBatchWait`, `sceAcmSubmitJob_hle`).

### [BLK-030] Anillo APR de SCREAM bloqueado (`vidx=-1`, `play_t=0`) por AIO en stub y falta de `sceAmprCommandBufferWriteAddress_04_00` ordenado

- ID: `BLK-030`
- Fecha: 2026-12-18
- Categoría: HLE `libkernel` AIO + `libSceAmpr` (`vfs.rs`, `ampr.rs`, `kernel.rs`, `dispatcher.rs`)
- Commit: (Fase 11)
- Síntoma: tras implementar `libSceAjm`, el reloj de SCREAM seguía congelado (`play_t=0`, `audio_t=0`, `vidx=-1`) porque el anillo de lectura asíncrona de `stream[0/1]` nunca recibía los marcadores de finalización de lectura.
- Causa raíz: (1) `libkernel` AIO (`HgX7+AORI58` `sceKernelAioSubmitReadCommands`, `2pOuoWoCxdk` `sceKernelAioPollRequest`, `5TgME6AYty4` `sceKernelAioDeleteRequest`) devolvían `0` sin leer ni completar peticiones; (2) `libSceAmpr::j0+3uJMxYJY` (`sceAmprCommandBufferWriteAddress_04_00`) no encolaba escrituras de marcadores de 64 bits en orden con las lecturas APR.
- Solución: implementados los 3 NIDs de `libkernel` AIO sobre `ReadOnlyVfs::pread` con `KernelAioState` en `dispatcher.rs`, y reemplazada la cola `reads` de `AprCommandBufferState` por `Vec<AprCmd>` (`Read` + `WriteU64`) en `rust/hle/src/vfs.rs` + `rust/hle/src/ampr.rs` para ejecutar lecturas y escrituras atómicas `Release` de 64 bits en orden estricto.
- Archivos afectados: `rust/hle/src/vfs.rs`, `rust/hle/src/ampr.rs`, `rust/hle/src/kernel.rs`, `rust/hle/src/dispatcher.rs`.
- Verificación: en `probe_ampr1.out` (`EXIT=0`), el anillo APR de SCREAM se drena completamente (`flags[c=0,d=2]`, `sslot[0..3]` con `q0=0..3` y `0x100000000..3`) y SCREAM asigna voces activas (`vidx=0`, `vidx=1`).

### [BLK-031] Falsos positivos `0F 05` corrompiendo `call 0x313550` (`#UD` en `ScreamWorker1`) y `numChannels`/alineación en `libSceAjm::RunSplit` (`AV` en `ScreamWorker2`)

- ID: `BLK-031`
- Fecha: 2026-12-18
- Categoría: Escáner `syscall` (`rust/ffi/src/lib.rs`) + `libSceAjm` (`ajm.rs`)
- Commit: (Fase 11)
- Síntoma: al activarse las voces de SCREAM, `ScreamWorker1` fallaba con `STATUS_ILLEGAL_INSTRUCTION` (`0xc000001d`) en `eboot+0xbcf250` (`caller=0x2b439d`), y al corregir ese fallo `ScreamWorker2` sufría un AV `0xc0000005` (`rsi=0`) en `eboot+0x342381` (`0x351280`).
- Causa raíz: (1) `yotei_runtime_collect_syscall_sites` escaneaba cualquier par de bytes `0F 05` en `.text` y parcheaba a `CC 90` 36 falsos positivos dentro de operandos, corrompiendo `call 0x313550` (`e8 84 0f 05 00`) en `0x2c25c7` hacia `call 0xbcf250` (mitad de una instrucción `je`); (2) `eboot+0x34fee1..0x34fefc` codifica `numChannels` en `flags & 0x7F` (`12` canales para `inst=1`, `2` para `inst=2`), pero `ajm.rs` fijaba `channels=2`, produciendo `iSizeProduced` desalineado respecto a `24 B/muestra` y fragmentando el ring buffer PCM de 64 B hasta agotar la lista libre.
- Solución: restringido `yotei_runtime_collect_syscall_sites` en `rust/ffi/src/lib.rs` al patrón canónico PS5/FreeBSD `mov r10, rcx; syscall` (`49 89 CA 0F 05` / `4C 8B D1 0F 05`), y actualizado `rust/hle/src/ajm.rs` para leer `numChannels = flags & 0x7F` y alinear `samples_out` a múltiplos de 32 muestras (garantizando `iSizeProduced` múltiplo de 64 B).
- Archivos afectados: `rust/ffi/src/lib.rs`, `rust/hle/src/ajm.rs`.
- Verificación: en `probe_ampr5.out` (`EXIT=0`, `0` fallos en `ScreamWorker1/2`), SCREAM avanza en tiempo real (`audio_t=1.91s`), `Videodec2` desbloquea la reproducción continua (`frames_decoded=20`, `cur_frame=19`, `aus=22`), `DRAWS=237 (sh_match=237)`, `DISPATCHES=1291 (sh_match=1291)` y `CB0=0x5056b90000 3840x2160`.

### [BLK-032] Overhead de `VirtualQuery` en decodificación RDNA2 (`pm4.rs`) y captura PCM vacía (`blocks=0`) en `libSceAudioOut2`

- ID: `BLK-032`
- Fecha: 2026-12-18
- Categoría: PM4 Descriptores RDNA2 (`pm4.rs`) + `libSceAudioOut2` (`audio_out2.rs`)
- Commit: (Fase 12)
- Síntoma: (1) Al activar `decode_user_data_resources` en cada `DRAW_*`/`DISPATCH_*`, la primera sonda excedió el timeout por el coste acumulado de miles de llamadas a `VirtualQuery`; (2) `AudioOut2` reportaba `pushes=281, advances=281` pero `pcm_blocks_received=0` porque SCREAM pasa `rsi=0` en `ContextPush` y entrega el puntero PCM indirecto (8 B / 16 B) a través de `sceAudioOut2PortSetAttributes` y `SceAudioOut2Data` (16 B) en `ContextAdvance`.
- Causa raíz: (1) `scan_descriptor_words` invocaba `ensure_guest_range_readable` (`VirtualQuery`) para cada candidato `T#`/`V#` dentro de cada tabla SRT; (2) `hle_audio2_port_set_attributes` exigía `val_size >= 256` directo y `hle_audio2_context_advance` asumía entradas de 24 bytes en lugar de `SceAudioOut2Data` de 16 bytes.
- Solución: (1) acotado el recorrido SRT a 2 tablas de 32 dwords con un único `VirtualQuery` por SRT y por primer `T#`/`V#` válido (usando `looks_like_guest_resource_addr` para el resto) en `rust/hle/src/pm4.rs`; (2) soporte de atributos indirectos de 8 y 16 bytes en `hle_audio2_port_set_attributes` y layout `SceAudioOut2Data` (16 B) en `hle_audio2_context_advance` dentro de `rust/hle/src/audio_out2.rs`.
- Archivos afectados: `rust/hle/src/pm4.rs`, `rust/hle/src/audio_out2.rs`.
- Verificación: corrida Release extendida (160 s) completa sin latencia anómala con `V#=32.777, T#=13.149, S#=45.286, SRTs=15.717`, `AudioOut2 blocks=32.776 (48000Hz/2ch/f32, 2048 B)`, cruce de `v_splash_america.bsf` (`frames_decoded=582`) y `60/60` tests Rust en verde.

### [BLK-033] Estática ATRAC9 (`peak=1.0`), `ChannelConfigIndex=7` OOB en `LibAtrac9`, atasco en `frame 13` y `2.192` underruns WASAPI

- ID: `BLK-033`
- Fecha: 2026-12-18
- Categoría: `libSceAjm` (`LibAtrac9`) + `WasapiAudioOut`
- Commit: (Fase 13)
- Síntoma: (1) el parser ATRAC9 aproximado generaba ruido fuerte (`peak=1.0`) y `2.192` underruns WASAPI en 45 s; (2) al conectar `LibAtrac9` (MIT), `eboot.bin` envió `configData` con `ChannelConfigIndex=7` (`fe 7e 03 f0`, fuera de las 6 entradas de `tables.c`) y buffers parciales menores a `sf_bytes` (`30 72 c0 fe`), devolviendo `(0, 0)` y frenando el reloj audiovisual de SCREAM en `frame 13`.
- Causa raíz: falta de decodificador ATRAC9 estándar con tablas Huffman reales, ausencia de validación `ch_cfg_idx < 6` previa a `InitDecoder`, retorno `(0, 0)` sin consumir superframes ante `configData` no estándar/paquetes parciales, y anillo WASAPI corto (150 ms) sin pre-buffering.
- Solución: integrado `Thealexbarney/LibAtrac9` (MIT) vía `FetchContent` (`libatrac9_static`) y wrapper thread-safe `Atrac9HostDecoderManager` con hooks FFI `YoteiAjmAt9Hooks` fuera de `Mutex<HleDispatcher>` + validación `ch_cfg_idx < 6` + avance en silencio PCM limpio ante `configData` propietario o paquetes parciales; ampliado `WasapiAudioOut` a ring de 400 ms con pre-buffering de 48 ms, re-prebuffering automático y rampa fade-in de 32 muestras, más mezcla por grano en `AudioOut2State`.
- Archivos afectados: `CMakeLists.txt`, `cpp/audio/atrac9_host_decoder.{hpp,cpp}`, `cpp/audio/wasapi_audio_out.{hpp,cpp}`, `cpp/abi-sys/phase4_probes.cpp`, `rust/hle/src/ajm.rs`, `rust/hle/src/audio_out2.rs`, `rust/ffi/src/lib.rs`.
- Verificación: corrida Release de 90 s cruza `v_splash_america.bsf` completo (`582/582` frames, `flips=381`) sin estática ni bloqueos, reduciendo underruns de `2.192` (en 45 s) a `324` (en 90 s), con `66/66` tests Rust en verde.

### [BLK-034] Último cuadro negro de `Videodec2` retenido indefinidamente tras `flush > 0`

- ID: `BLK-034`
- Fecha: 2026-12-18
- Categoría: Puente visual `--boot-window` (`cpp/main.cpp`) + `libSceVideodec2`
- Commit: (Fase 13)
- Síntoma: al finalizar `v_splash_america.bsf` (`frames_decoded=582`, `flush=3`), la ventana permanecía en negro indefinidamente aunque el juego ya había abierto `load_menu_catalog.log` y emitido `831` subidas `T#`.
- Causa raíz: `has_valid_video_rgba` nunca se limpiaba tras concluir el stream de vídeo, manteniendo el último cuadro negro de `Videodec2` por encima de `[LIVE-T#]` y `[CLEAR]`.
- Solución: añadido seguimiento temporal `last_video_frame_tick_ms` en `cpp/main.cpp`; cuando `vd2.flush_calls > 0` y transcurren `>= 1.5 s` sin nuevos cuadros, se desactiva `has_valid_video_rgba` para ceder el paso a `[LIVE-T#]`/`[CLEAR]`.
- Archivos afectados: `cpp/main.cpp`.
- Verificación: compilación Debug/Release limpia, `--boot-window-smoke` (`validation_msgs=0`) y transición verificada al finalizar el vídeo del splash en `--boot-window`.

### [BLK-035] Audio ATRAC9 silencioso o con aliasing 4x por layout PS5 `0x30` / `ch_cfg=7` y `SceAudioOut2DataFormat`

- ID: `BLK-035`
- Fecha: 2026-12-19
- Categoría: `libSceAjm` (`LibAtrac9`) + `libSceAudioOut2`
- Commit: (Fase 14)
- Síntoma: (1) `inst=1` (`30 72 c0 fe`, 12 ch) e `inst=2` (`fe 7e 03 f0`, `ch_cfg=7`) fallaban al decodificar o emitían silencio parcial cuando `RunSplit` entregaba superframes partidos o bytes de relleno `0x01`; (2) al salir audio real por `AudioOut2`, se percibía interferencia/aliasing severo (zero-stuffing 4x) al leer bloques de 8192 B (8 ch Float32) como estéreo.
- Causa raíz: (1) falta de decodificador multicanal con `Atrac9Handle` independiente por canal (`mono_handles`) para la cabecera PS5 `0x30`, corrupción de `BandParams` al pasar relleno `0x01` a `Decode` en `f > 0`, ausencia de remapeo seguro de `ch_cfg=7` a `ch_cfg=1` y falta de acumulador `pending_in` en `RunSplit`; (2) `decode_audio_out2_format` no contemplaba los formatos PS5 SDK 9.04 (`0x880`/`0x800` = 8 ch Float32, `0x100` = 1 ch Float32) y `PortSetAttributes` aceptaba punteros indirectos de 8 B fuera de `attr_id == 0`.
- Solución: añadido soporte completo `0x30` + `mono_handles` + salto de `0x01` previo a `Decode` + remapeo `ch_cfg=7 -> 1` y detector de silencio PS5 en `cpp/audio/atrac9_host_decoder.{hpp,cpp}` y `rust/hle/src/atrac9.rs`; acumulador `pending_in` (64 KiB) en `rust/hle/src/ajm.rs`; decodificación real de `SceAudioOut2DataFormat` y restricción `attr_id == 0` en `rust/hle/src/audio_out2.rs`.
- Archivos afectados: `cpp/audio/atrac9_host_decoder.{hpp,cpp}`, `rust/hle/src/atrac9.rs`, `rust/hle/src/ajm.rs`, `rust/hle/src/audio_out2.rs`.
- Verificación: `inst=1` decodifica 48/48 bloques (`pos=3072/3072`), volcado PCM limpio (`jumps@256=0`, `zero_runs=0`, `adj_corr_L=0.9904`, `adj_corr_R=0.9937`), Release 120 s con `AudioOut2 nonzero=3.067`, `peak=0.533`, `at9_sf_ok=4.333` y confirmación auditiva directa del usuario.

### [BLK-036] Micro-cortes audibles en `WasapiAudioOut` por re-prebuffering largo y pacing de granos

- ID: `BLK-036`
- Fecha: 2026-12-19
- Categoría: `WasapiAudioOut` + `libSceAudioOut2`
- Commit: (Fase 14)
- Síntoma: tras lograr audio ATRAC9 limpio, el usuario percibía micro-trabas de milésimas de segundo durante la reproducción en tiempo real.
- Causa raíz: tras cada vaciado momentáneo, `WasapiAudioOut` pausaba la salida esperando rellenar 80 ms completos (`kPrebufferFrames=3840`) y `AudioOut2Context::consumed_grains()` solo adelantaba 1 grano (5.3 ms), dejando sin colchón a `NCA::PumpThread` frente al jitter de compilación/planificación.
- Solución: separado el pre-buffering inicial (`kPrebufferFrames=3072`, 64 ms) del re-buffering corto tras vaciado (`kRebufferFrames=1024`, 21 ms) en `cpp/audio/wasapi_audio_out.{hpp,cpp}`, elevada la prioridad del hilo de reproducción a `THREAD_PRIORITY_HIGHEST`, y aplicado un colchón de 12 granos (~64 ms) en `AudioOut2Context::consumed_grains()` una vez activo (`advances > 0`) preservando `1` al crearse.
- Archivos afectados: `cpp/audio/wasapi_audio_out.{hpp,cpp}`, `rust/hle/src/audio_out2.rs`.
- Verificación: compilación Release + `cargo test --workspace` (`70/70`) y confirmación del usuario ("Chuladaaaa, audio perfecto!").

### [BLK-037] Intercambio SH `PS`/`VS` en PM4, opcodes RDNA2 reales y ejecución de pipelines invitados sobre `CB0`

- ID: `BLK-037`
- Fecha: 2026-12-19
- Categoría: PM4 RDNA2 + `shader-lifter` + Vulkan 1.3 `CB0`
- Commit: (Fase 14)
- Síntoma: `pm4.rs` intercambiaba las direcciones de shader `PS` y `VS/NGG`, los shaders reales post-splash (`0x8000416a00` VS y `0x80003f9b00` PS) contenían `MUBUF`/`MIMG`/`VINTRP`/`EXP compr` sin soporte completo en `shader-lifter`, y los draws PM4 no ejecutaban pipelines invitados sobre un render target `CB0` dedicado.
- Causa raíz: registros SH invertidos (`0x2C08` vs `0x2CC8`), falta de lowering IR/SPIR-V para muestreo/SSBO/interpolación y `Pos(0).w`, y ausencia de caché de pipelines invitados y `Cb0Surface` en `VkLiftedPipeline`/`VkSwapchain`.
- Solución: corregidos los registros SH `PS` (`0x2C08`/`0x2C0C`) y `VS/NGG` (`0x2CC8`/`0x2CCC`) más prioridad `vs_res` para `primary_vsharp` en `rust/hle/src/pm4.rs` y `rust/hle/src/agc.rs`; ampliado `rust/shader-lifter/src/{rdna2_decode,ir,spirv_emit}.rs` con validación `spirv-val.exe`; añadidos `yotei_runtime_lift_guest_shader`, `VkLiftedPipeline::get_or_compile_guest_{graphics,compute}` y `Cb0Surface` + `capture_last_cb0_to_png` en `cpp/gpu-vk/` y `cpp/main.cpp`.
- Archivos afectados: `rust/hle/src/pm4.rs`, `rust/hle/src/agc.rs`, `rust/shader-lifter/src/{rdna2_decode,ir,spirv_emit,lib}.rs`, `rust/ffi/src/lib.rs`, `cpp/gpu-vk/vk_lifted_pipeline.{hpp,cpp}`, `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`, `cpp/main.cpp`.
- Verificación: `spirv-val.exe --target-env vulkan1.3` valida `0x8000416a00` (VS) y `0x80003f9b00` (PS) en `cargo test --workspace` (`70/70`); Release 120 s ejecuta `pm4_draws_vk=533 [guest=533]`, `pm4_dispatches_vk=1.298 [guest=1.298]`, `guest_pipes=1/4`, `cb0_blits=14.109` con `validation_msgs=0`.

### [BLK-038] `117` errores de validación SPIR-V (`VUID-08743`/MRT1+), pérdida de `VertexIndex` en multi-`MUBUF` y constantes `SMEM`/SRT truncadas a 16 B

- ID: `BLK-038`
- Fecha: 2026-12-20
- Categoría: `shader-lifter` + Vulkan 1.3 (`VUID-RuntimeSpirv-OpEntryPoint-08743` / `SMEM` / `MUBUF`)
- Commit: (Fase 15)
- Síntoma: al compilar y enlazar los `22` pipelines gráficos y `95` compute post-splash, `VK_LAYER_KHRONOS_validation` reportaba `117` errores por desajuste de `Location` entre VS y PS (`VUID-RuntimeSpirv-OpEntryPoint-08743`) y salidas MRT1+ sin attachment; además `PS=0x80003f9b00` y `PS=0x80003b0a00` recibían `0.0` en `s_load_dword*` con `offset >= 16 B` y los VS multi-`MUBUF` sobreescribían `vaddr` tras el primer load.
- Causa raíz: PushConstants limitados a 16 B sin SSBO `SMEM`, falta de opcodes `MimgOp::SampleExt(33..=63)` y `SmemOp::BufferLoadDwordx2/x8/x16`, escalado destructivo de `VertexIndex` en `vaddr`, y emisión condicional de `Output Location` en VS/PS.
- Solución: añadido `Set 0` binding 2 (`SMEM`/SRT SSBO de 4 KiB, `IrOp::LoadSmemU32`), ampliado `V#` SSBO a 64 KiB, preservado `VertexIndex` sin escalar en `vaddr` multiplicando por stride `4` al indexar el SSBO, garantizada interfaz `Output Location 0..=3` en VS + single-RT `Color(0)` en PS, e incrementado `LIFTER_ABI_VERSION` a `4`.
- Archivos afectados: `rust/shader-lifter/src/{cache_key,rdna2_decode,ir,spirv_emit,lib}.rs`, `rust/hle/src/pm4.rs`, `rust/ffi/src/lib.rs`, `cpp/gpu-vk/vk_lifted_pipeline.{hpp,cpp}`.
- Verificación: `73/73` tests Rust aprobados con `spirv-val.exe --target-env vulkan1.3`, 4 puertas Debug con `validation_msgs=0` y Release 120 s con `guest_pipes=22/95`, `pm4_desc_binds=82.800` y `validation_msgs=0`.

### [BLK-039] `DEVICE_LOST` al redimensionar `Cb0Surface` en vuelo, parpadeo entre `CB0` y borrado intermedio por `LOAD_OP_CLEAR`

- ID: `BLK-039`
- Fecha: 2026-12-20
- Categoría: Vulkan 1.3 `VkSwapchain` (`Cb0Surface` + `LOAD_OP_LOAD`)
- Commit: (Fase 15)
- Síntoma: al drenar múltiples draws por frame sobre distintas superficies `CB0` (`3840x2160` y `960x540`), la destrucción inmediata de una `Cb0Surface` redimensionada disparaba `VK_ERROR_DEVICE_LOST`, la pantalla parpadeaba al alternar `last_cb0_rendered_va_` entre resoluciones y cada draw borraba el anterior con `LOAD_OP_CLEAR`.
- Causa raíz: destrucción síncrona de recursos Vulkan aún en uso por frames en vuelo, ausencia de persistencia `LOAD_OP_LOAD` en los render passes de `CB0`, y cambio de superficie principal en cada draw auxiliar.
- Solución: introducido retiro diferido (`RetiredCb0Surface`), acumulación sobre `Cb0Surface` con `VK_ATTACHMENT_LOAD_OP_LOAD`/`STORE_OP_STORE` (`LOAD_OP_CLEAR` solo si `!initialized || draw.clear_before`), fijación de `last_cb0_rendered_va_` en la superficie de máxima resolución y drenaje cronológico con `48` slots por frame (`16` dispatches + `32` draws).
- Archivos afectados: `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`, `cpp/main.cpp`, `rust/hle/src/pm4.rs`, `rust/ffi/src/lib.rs`.
- Verificación: `--boot-window-smoke` y Release 120 s completan `13.649` frames (`cb0_blits=10.642`, `pm4_draws_vk=12.364`, `pm4_dispatches_vk=70.436`) sin `DEVICE_LOST`, sin parpadeo y con `validation_msgs=0`.

### [BLK-040] Textura auxiliar `1x1` (`0x50091c0800`) tiñendo `CB0` en gris `(166,166,166)` y desbordamiento WASAPI por cacheo `MEM_COMMIT`

- ID: `BLK-040`
- Fecha: 2026-12-20
- Categoría: PM4 `T#`/SRT + `GuestRangeCache` + `WasapiAudioOut`
- Commit: (Fase 15)
- Síntoma: (1) `phase15_cb0_capture.png` mostraba un gris uniforme `(166,166,166,255)` en lugar de negro/contenido real; (2) un experimento de cacheo automático de regiones `MEM_COMMIT` privadas en `guest_heap.rs` aceleró ~4x el ritmo del juego y disparó `WASAPI drops=762.720`.
- Causa raíz: (1) la textura auxiliar `1x1` (`0x50091c0800`) ganaba la selección de `primary_tsharp` y pisaba `rdna2_tex_image_` en el respaldo global, haciendo que `PS=0x80003f9b00` aplicara su curva sRGB de `SMEM`/SRT a un único texel; (2) el cacheo `MEM_COMMIT` rompió el pacing de `AudioOut2` y saturó el ring WASAPI.
- Solución: (1) priorizadas en `pick_best_tsharp` (`rust/hle/src/pm4.rs`) las texturas 2D `>= 16x16` y filtradas en `cpp/main.cpp` todas las texturas `< 16x16` o con `!has_nonzero_pixels` (incluyendo el respaldo global), más encadenamiento GPU-to-GPU `cb0_surface_cache_ -> rdna2_tex_image_`; (2) revertido el cacheo automático `MEM_COMMIT` en `rust/hle/src/guest_heap.rs` y mantenida la lectura SRT bajo lock acotada a 32 dwords.
- Archivos afectados: `rust/hle/src/pm4.rs`, `rust/hle/src/guest_heap.rs`, `cpp/main.cpp`, `cpp/gpu-vk/vk_swapchain.cpp`.
- Verificación: en Release 120 s el audio ATRAC9 se mantiene limpio (`AudioOut2 nonzero=3.067`, `peak=0.533`, `at9_sf_ok=4.085`, `WASAPI drops=0`) y `phase15_cb0_capture.png` deja de quedar contaminada por `0x50091c0800`, aislando la causa pendiente en la escritura GPU (`storageImage` / `MimgOp::Store`) de los render targets intermedios.

### [BLK-041] Ausencia de escritura UAV (`OpImageWrite`/`StoreSsboU32`), `VCC_LO`/`VCC_HI` y mapeo VOP2 `32`/`33` en `shader-lifter`

- ID: `BLK-041`
- Fecha: 2026-12-20
- Categoría: `shader-lifter` (`ABI v5`) + RDNA2 Compute UAV
- Commit: (Fase 16)
- Síntoma: los Compute Shaders productores post-splash (`CS=0x8000399500`, `0x8000413c00`, `0x8000255d00`, `0x80003ea400`, `0x2b0c3a08200`) no escribían ningún píxel/dato en GPU; además se truncaban accesos a `s106`/`s107` (`VCC_LO`/`VCC_HI`) y los opcodes VOP2 `32`/`33` (`v_fmamk_f32`/`v_fmaak_f32`) se decodificaban con mapeo erróneo.
- Causa raíz: `shader-lifter` no emitía `OpImageWrite` ni `StoreSsboU32` para `MimgOp::Store`/`MubufOp::Store*`, el banco `sgpr` tenía solo 106 entradas y la tabla VOP2 de `rdna2_decode.rs` desalineaba los opcodes `32`/`33`.
- Solución: añadido `IrOp::StoreImage2D` (`Set 0` binding 3 `storageImage` `RGBA8` + `OpImageWrite`) e `IrOp::StoreSsboU32` (binding 0 SSBO RW) exclusivos de `ShaderStage::Compute`, ampliado `sgpr` a 108 entradas, corregido VOP2 `32 | 44 => FmamkF32` y `33 | 34 | 45 => FmaakF32`, incrementado `LIFTER_ABI_VERSION` a `5` y propagado `uses_storage_image` a `IrStats`/`YoteiLiftStats`.
- Archivos afectados: `rust/shader-lifter/src/{cache_key,rdna2_decode,ir,spirv_emit,lib}.rs`, `rust/ffi/src/lib.rs`.
- Verificación: `fase16_compute_uav_storage_image_and_rw_ssbo_validate` pasa `spirv-val.exe --target-env vulkan1.3` dentro de `cargo test --workspace` (`75/75`) y Release 120 s registra `uav_writes=12.229` con `validation_msgs=0`.

### [BLK-042] Retiro y borrado de `CB0=0x5056b90000` en pases auxiliares y sobrescritura en negro por PS sin exportación de color

- ID: `BLK-042`
- Fecha: 2026-12-20
- Categoría: Vulkan 1.3 `VkSwapchain` + `VkLiftedPipeline`
- Commit: (Fase 16)
- Síntoma: `CB0=0x5056b90000` perdía el contenido acumulado entre draws del mismo frame y quedaba sobrescrito a negro sólido `(0,0,0,255)`.
- Causa raíz: (1) `ensure_cb0_surface()` retiraba y recreaba la superficie `CB0` con `LOAD_OP_CLEAR` cada vez que un pase auxiliar tenía menor resolución (`256x256`, `960x540`); (2) los Pixel Shaders sin exportación de color (`fs_st.export_count == 0`, como `PS=0x8000413e00`) compilaban con `colorWriteMask = RGBA`, escribiendo negro `(0,0,0,1)` sobre `CB0`.
- Solución: preservada la superficie `CB0` existente en `ensure_cb0_surface()` cuando `!is_storage_uav && width >= req_w && height >= req_h` (acotando `renderArea`/`viewport`/`scissor` a `min(req, cb0)`), y configurado `colorWriteMask = 0` en `VkLiftedPipeline::get_or_compile_guest_graphics` cuando `fs_st.export_count == 0`.
- Archivos afectados: `cpp/gpu-vk/vk_swapchain.cpp`, `cpp/gpu-vk/vk_lifted_pipeline.cpp`.
- Verificación: `CB0=0x5056b90000` conserva la acumulación `LOAD_OP_LOAD` durante toda la corrida Release 120 s (`cb0_blits=14.890`, `validation_msgs=0`).

### [BLK-043] Secuestro de textura RAM poblada (`0x9000020000`) como UAV vacía por Compute Shaders sin `OpImageWrite`

- ID: `BLK-043`
- Fecha: 2026-12-20
- Categoría: PM4 `record_dispatch` + GPU Surface Cache (`cb0_surface_cache_`)
- Commit: (Fase 16)
- Síntoma: `phase16_cb0_capture.png` seguía saliendo en negro uniforme (`nz=0/2.073.600`) pese a que `uav_writes > 12.000` y `CB0` auxiliares (`0x5067be0000`, `0x506e8f0000`) tenían píxeles no nulos.
- Causa raíz: `record_dispatch` (`pm4.rs`) marcaba el `primary_tsharp` de cualquier Compute Shader en `gpu_written_surfaces` y `cpp/main.cpp` lo enlazaba como `uav_addr`; en particular, `CS=0x800040ca00` secuestraba la textura `0x9000020000` (`64x64`, poblada en RAM y muestreada por `PS=0x80003f9b00`) como superficie UAV vacía (`nz=0/4096`) en `cb0_surface_cache_`, impidiendo su carga desde RAM.
- Solución: filtrado `record_dispatch` en `rust/hle/src/pm4.rs` para excluir de `primary_tsharp`/`gpu_written_surfaces` toda textura que ya contenga datos no nulos en RAM CPU, y condicionado el enlace `uav_addr` en `cpp/main.cpp` a `cs_writes_uav == true` reportado por `VkLiftedPipeline::get_or_compile_guest_compute`.
- Archivos afectados: `rust/hle/src/pm4.rs`, `cpp/gpu-vk/vk_lifted_pipeline.{hpp,cpp}`, `cpp/main.cpp`.
- Verificación: en Release 120 s, `phase16_cb0_capture.png` captura salida no uniforme real (`nonzero_pixels=2.073.528/2.073.600`, `non_dominant=99.0516%`, `unique_rgb=295`, `bbox=[0,0..1919,1079]`) con `uav_writes=12.229`, `chain_hits=3.693`, `tsharp_uploads=2.880`, `WASAPI drops=0` y `validation_msgs=0`.

### [BLK-044] Colapso de multi-textura sobre blue-noise `0x9000020000` en `Set 0` binding 1 y `LocalSize(1,1,1)` fijo en Compute Shaders

- ID: `BLK-044`
- Fecha: 2026-12-20
- Categoría: `shader-lifter` (`ABI v6`) + PM4 SRT + Vulkan 1.3
- Commit: (Fase 17)
- Síntoma: `CB0=0x5056b90000` mostraba únicamente el patrón de blue-noise `64x64` (`0x9000020000`) repetido en toda la pantalla y los Compute Shaders productores cubrían solo un subconjunto mínimo de los UAV al ejecutarse con `LocalSize(1,1,1)`.
- Causa raíz: `ABI v5` exponía un único `sampler2D` en `Set 0` binding 1 (colapsando múltiples `T#` de `PS=0x80003f9b00` y otros PS sobre un solo slot) y no propagaba `compute_num_threads` ni `COMPUTE_PGM_RSRC2` (`0x2E13`) hacia `EXEC_MODE_LOCAL_SIZE` ni `WorkgroupId`/`LocalInvocationId`.
- Solución: migrado `rust/shader-lifter` a `LIFTER_ABI_VERSION=6` con arreglo `sampler2D[8]` en `Set 0` binding 1 indexado por origen `SMEM`/SRT de `srsrc` (`SampleTex2DComp { slot }`) y `LiftOptions` (`workgroup_size`, `compute_pgm_rsrc2`) con `LocalInvocationId`/`WorkgroupId`; ampliado escaneo SRT a `256 B` (`tsharps[8]`) en `pm4.rs`, banco `rdna2_tex_images_[8]` en `VkSwapchain` y `CsKey` en `VkLiftedPipeline`.
- Archivos afectados: `rust/shader-lifter/src/{cache_key,ir,spirv_emit,lib}.rs`, `rust/hle/src/pm4.rs`, `rust/ffi/src/lib.rs`, `cpp/gpu-vk/vk_lifted_pipeline.{hpp,cpp}`, `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`, `cpp/main.cpp`.
- Verificación: `fase17_multitex_sampler_array_and_dynamic_localsize_validate` pasa `spirv-val.exe --target-env vulkan1.3`; en Release 120 s desaparece el blue-noise repetido, `uav_writes` sube a `52.235` y `chain_hits` a `60.000` con `validation_msgs=0`.

### [BLK-045] Flashes rojo/amarillo iniciales por secuestro de `last_cb0_rendered_va_` y blits GPU-to-GPU redundantes

- ID: `BLK-045`
- Fecha: 2026-12-20
- Categoría: Vulkan 1.3 `VkSwapchain` + `VkLiftedPipeline`
- Commit: (Fase 17)
- Síntoma: al cruzar el splash aparecían flashes rojo/amarillo en la ventana y el puente de presentación acumulaba miles de copias redundantes de texturas GPU-to-GPU que ralentizaban el bucle en Debug.
- Causa raíz: (1) pases auxiliares de 1 draw/frame (como `0x5067be0000`) sobrescribían `last_cb0_rendered_va_`; (2) `bind_sampled_tex_slots` enlazaba todos los slots `T#` sin filtrar por `sampled_tex_slots` del shader y re-ejecutaba blits GPU-to-GPU aunque `Cb0Surface::write_gen` no hubiera cambiado.
- Solución: añadida propagación de `sampled_tex_slots` en `VkLiftedPipeline`, deduplicación por `write_gen` (`rdna2_tex_cached_gens_`) en `VkSwapchain::bind_sampled_tex_slots` y selección estable del `CB0` presentable por `(resolución, draw_count)`.
- Archivos afectados: `cpp/gpu-vk/vk_lifted_pipeline.{hpp,cpp}`, `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`, `cpp/main.cpp`.
- Verificación: desaparecen los flashes iniciales y Release 120 s alcanza `tsharp_cache_hits=56.420`, `17.928` frames Vulkan y `WASAPI drops=0`.

### [BLK-046] Falsos positivos `T#` y `CB0` intermedios vacíos (`0x506fca0000`, `0x506e8f0000`) por `VirtualQuery` sobre `MEM_RESERVE`

- ID: `BLK-046`
- Fecha: 2026-12-20
- Categoría: `GuestRangeCache` (`guest_heap.rs`) + PM4 SRT `256 B` (`pm4.rs`)
- Commit: (Fase 17)
- Síntoma: al ampliar el escaneo SRT a `256 B`, `GuestRangeCache` acumulaba >1.5M misses con direcciones basura (`0x5b3e87ad8200`, `0xbd64378000`) mientras los `CB0` intermedios `0x506fca0000` y `0x506e8f0000` quedaban con `slots=0/0`.
- Causa raíz: `pm4.rs` validaba punteros `T#` con `is_guest_readable_cached` / `VirtualQuery`, que rechazaba superficies GPU residentes en rangos `MEM_RESERVE` (>1 GiB DirectMemory) y fallaba al filtrar enteros no mapeados sin cachear `MEM_COMMIT` (prohibido por `BLK-040`).
- Solución: añadido índice `reserved: Vec<(u64, u64)>` separado en `GuestRangeCache` (`register_guest_reserved_range`, `is_guest_mapped_address`, `has_registered_guest_ranges`) y función `is_valid_guest_resource_addr` en `pm4.rs` con búsqueda binaria O(log N) sin `VirtualQuery` ni cacheo automático de `MEM_COMMIT`.
- Archivos afectados: `rust/hle/src/guest_heap.rs`, `rust/hle/src/pm4.rs`.
- Verificación: test `fase17_guest_range_cache_reserved_index` pasando (`78/78` total); las 57-58 superficies en `cb0_surface_cache_` pertenecen íntegramente a rangos DirectMemory `0x50xxxxxxxx` y `0x506fca0000`/`0x506e8f0000` recuperan `slots=2/3..6/6`.

### [BLK-047] `MimgOp::Load` emitido como muestreo normalizado, `0x0E` (`GetResInfo`) confundido con `Store` y `vaddr_y` NSA omitido

- ID: `BLK-047`
- Fecha: 2026-12-20
- Categoría: `shader-lifter` (`ABI v7`, `MIMG` `Load`/`GetResInfo`/NSA)
- Commit: (Fase 18)
- Síntoma: los shaders RDNA2 que leen texels por coordenadas enteras (`image_load`) o consultan dimensiones (`image_get_resinfo`, `op=0x0E`) muestreaban con coordenadas normalizadas erróneas o disparaban falsas escrituras UAV, produciendo patrones geométricos planos sobre `CB0=0x5056b90000`.
- Causa raíz: `rdna2_decode.rs` agrupaba `raw_op == 14` (`0x0E`) dentro de `MimgOp::Store` y no decodificaba `vaddr_y` cuando `nsa > 0`; `ir.rs` y `spirv_emit.rs` emitían `OpImageSampleExplicitLod` para `MimgOp::Load` y carecían de `OpImageFetch` / `OpImageQuerySizeLod`.
- Solución: separado `raw_op == 14` como `MimgOp::GetResInfo` (restringiendo `Store` a `8..=13`), decodificado `vaddr_y` NSA desde `offset+8`, añadidos `IrOp::FetchTex2DComp -> OpImageFetch` (`ivec2`, `Lod=0`) e `IrOp::QueryImageSizeComp -> OpImageQuerySizeLod` (`Capability ImageQuery`) sobre `OpImage(sampler2D[slot])`, e incrementado `LIFTER_ABI_VERSION` de `6` a `7`.
- Archivos afectados: `rust/shader-lifter/src/{cache_key,rdna2_decode,ir,spirv_emit,lib}.rs`.
- Verificación: `fase18_image_fetch_get_resinfo_nsa_and_srt_offsets_validate` pasa `spirv-val.exe --target-env vulkan1.3` dentro de `cargo test --workspace` (`80/80`) y las 4 puertas Debug terminan con `validation_msgs=0`.

### [BLK-048] Texturas `BCn`/HDR sin decodificar, swizzle `DST_SEL` ignorado y desalineación de slots SRT > 256 B

- ID: `BLK-048`
- Fecha: 2026-12-20
- Categoría: PM4 `T#` (`pm4.rs`) + FFI (`rust/ffi/src/lib.rs`) + `cpp/main.cpp`
- Commit: (Fase 18)
- Síntoma: las texturas de interfaz/post-proceso comprimidas (`BC1`/`BC3`/`BC4`/`BC5`/`BC7`), en formatos flotantes HDR (`RGBA16F`, `RG16F`, `R11G11B10F`) o con swizzle `DST_SEL` no identidad se subían corruptas o vacías; además los PS/CS con descriptores `T#` en offsets SRT `> 0x100` (`0x140`, `0x1C0`, `0x338`) quedaban desalineados respecto al escaneo secuencial de `256 B`.
- Causa raíz: `Rdna2ImageDesc::decode_to_rgba8` solo cubría formatos descomprimidos básicos sin aplicar `DST_SEL_X/Y/Z/W`, la ventana SRT estaba acotada a `256 B` y el puente C++ enlazaba `tsharps[slot_idx]` por orden de aparición en vez de por el offset `SMEM` exacto del shader.
- Solución: añadidos decodificadores `BC1`/`BC3`/`BC4`/`BC5`/`BC7`, `apply_rdna2_dst_sel` y formatos HDR GFX10.3 en `rust/hle/src/pm4.rs`; ampliada la ventana SRT a `1024 B` (256 dwords); exportado `sampled_tex_srt_dwords: [i32; 8]` en `YoteiLiftStats`/`VkLiftedPipeline` y añadido acceso directo `yotei_runtime_peek_srt_tsharp` / `yotei_runtime_copy_srt_tsharp_rgba8` con respaldo al escaneo.
- Archivos afectados: `rust/hle/src/pm4.rs`, `rust/ffi/src/lib.rs`, `cpp/gpu-vk/vk_lifted_pipeline.{hpp,cpp}`, `cpp/main.cpp`.
- Verificación: test `fase18_bcn_dst_sel_rgba16f_exact_srt_and_rectlist` pasando (`80/80`); en Release 120 s `phase18_cb0_capture.png` sube de `224` a `985` colores únicos (`+340%`) y de `10.10%` a `16.14%` píxeles no dominantes sin regresiones de audio (`WASAPI drops=0`).

### [BLK-049] Topología `DI_PT_RECTLIST` (`0x11`) dibujada como triángulo único de 3 vértices

- ID: `BLK-049`
- Fecha: 2026-12-20
- Categoría: PM4 `VGT_PRIMITIVE_TYPE` + Vulkan 1.3 (`vk_swapchain`/`vk_lifted_pipeline`)
- Commit: (Fase 18)
- Síntoma: los draws de composición UI con topología RDNA2 `DI_PT_RECTLIST` (`0x11`, 3 vértices definiendo un rectángulo alineado) dejaban medio quad sin cubrir o recortado por backface culling.
- Causa raíz: `pm4.rs` no rastreaba el registro `VGT_PRIMITIVE_TYPE` (`0xC242` / Oberon `0xC003`) y `VkSwapchain::execute_guest_draw_on_cb0` emitía directamente `vkCmdDraw` con 3 vértices sin expansión ni `VK_CULL_MODE_NONE`.
- Solución: añadido seguimiento de `VGT_PRIMITIVE_TYPE` (`0xC242` + respaldo Oberon `0xC003`) en `pm4.rs`, expansión `3 -> 6` vértices por rectángulo sobre `VK_PRIMITIVE_TOPOLOGY_TRIANGLE_LIST` en `vk_swapchain.cpp` y forzado de `VK_CULL_MODE_NONE` en `vk_lifted_pipeline.cpp` (incluyendo `#include <array>` en `vk_lifted_pipeline.hpp`).
- Archivos afectados: `rust/hle/src/pm4.rs`, `cpp/gpu-vk/vk_lifted_pipeline.{hpp,cpp}`, `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`.
- Verificación: test `fase18_bcn_dst_sel_rgba16f_exact_srt_and_rectlist` pasando (`80/80`) y corrida Release 120 s con `pm4_draws_vk=15.051 [guest=15.051]` y `validation_msgs=0`.

### [BLK-050] `MIMG 0x47` (`GATHER4_LZ`) sin soporte y `EXP compr` f16x2 leyendo F32 escalar sin `en_mask` (canal verde `G=0.00` en `CB0`)

- ID: `BLK-050`
- Fecha: 2026-12-20
- Categoría: `shader-lifter` (`ABI v8`, `MIMG 0x47` + `EXP compr` f16x2)
- Commit: (Fase 19)
- Síntoma: `phase18_cb0_capture.png` mostraba `MEAN_RGB=(16.56, 0.00, 1.01)` con el canal verde anulado (`G>0` solo `2/129600`) y la UI del menú salía sin nitidez; los PS que usaban `MIMG 0x47` (`PS=0x80003d6400`) o `EXP compr` f16x2 (`PS=0x8000418200`, `PS=0x80003f9b00`) perdían canales.
- Causa raíz: `rdna2_decode.rs` no reconocía `0x47`/`0x57` (`IMAGE_GATHER4_LZ`/`GATHER4_LZ_O`); `ir.rs`/`spirv_emit.rs` interpretaban `EXP compr` como F32 escalar por `vsrc` sin empaquetar `f16x2` ni respetar `en_mask`, de modo que `MovB32 v0, 0x3C003C00` + `Exp Mrt(0) en_mask=3 compr=true` perdía `G`/`A`.
- Solución: añadidos `MimgOp::Gather4Lz`/`Gather4LzO` (`0x47|0x57`), `IrOp::GatherTex2DComp` (`OpImageGather` sin `Lod`), `IrOp::UnpackHalf2x16` + `EXP compr` con `en_mask`/`packed_f16`, `vec2f32` perezoso, `Rdna2Asm::exp_with_compr` e incrementado `LIFTER_ABI_VERSION` de `7` a `8` (`ABI_SIGNATURE` con `gather4lz:exp-compr-f16x2`).
- Archivos afectados: `rust/shader-lifter/src/{cache_key,rdna2_decode,ir,spirv_emit,rdna2_asm,lib}.rs`.
- Verificación: test `fase19_exp_compr_f16x2_and_gather4_lz_validate` con `spirv-val.exe --target-env vulkan1.3` y `cargo test -p yotei-shader-lifter` (`14/14` OK).

### [BLK-051] Detiling PS5 GFX10 no-RB+ ausente, formatos `T#` desalineados de `kFormatLookup` y `LOAD_*_REG` (`0x5E..0x61`) ignorados en Oberon

- ID: `BLK-051`
- Fecha: 2026-12-20
- Categoría: PM4 `T#`/detiling PS5 (`pm4.rs`) + opcodes Oberon `LOAD_*_REG`
- Commit: (Fase 19)
- Síntoma: `decode_to_rgba8` usaba un Morton 8x8 y pitch fijo en vez del tiling real de PS5 (swizzle XOR 64KB/4KB y `pipeBankXor`), clasificaba mal formatos PS5 (`0x82` como BC1, `0x17` como R32F, `0x32` como R10G10B10A2, etc.) y `execute_type3` ignoraba `LOAD_UCONFIG/SH/CONFIG/CONTEXT_REG` (`0x5E..0x61`), dejando `primitive_type()` en 0 cuando el microcódigo PM4 usaba esos paquetes.
- Causa raíz: tablas de detiling PS5 no portadas; numeración de formatos heredada de GFX10.3 en vez de `kFormatLookup` PS5; `0x5E..0x61` caían en `_ => {}`.
- Solución: portado el bloque PS5 completo en `rust/hle/src/pm4.rs` (`PsDetileGeom`, `resolve_ps_tile_mode`, `PS_SWIZZLE_EQUATIONS` con 80 entradas [corrige la cifra "82" de notas previas: 16 modos × 5 elementos], `equationOffset`/`standardOffset`/`standard64Extra`, pitch lineal PS5), cableado en `decode_to_rgba8` (BCn como bloques 4x4), `BcFormat`/`bc_format()`/`bytes_per_pixel()`/flags alineados a `kFormatLookup` PS5 (BC1 `0xA9/0xAA` ... BC7 `0xB5/0xB6`, RGBA16F `0x47`, RGBA8 `0x38`, `img_type` `8..=14`), y `execute_type3` maneja `0x5E..0x61` con `Pm4QueueState::write_regs`.
- Archivos afectados: `rust/hle/src/pm4.rs`.
- Verificación: `cargo test --workspace` `84/84` (`16` en `pm4`, incl. `fase19_ps5_pipe_bank_xor_and_standard4kb_detile`, `fase19_ps5_linear_pitch_bcn_tiled_and_bijective_tables`, `fase19_load_reg_opcodes_0x5e_0x61_update_state_and_primitive`); pendiente captura/Release al cierre de Fase 19.

### [BLK-052] 7 opcodes VOP3 GFX10.3 permutados (`0x346` `v_lshl_add_u32`) causando patrón rojo diádico en Compute Shaders

- ID: `BLK-052`
- Fecha: 2026-12-21
- Categoría: `shader-lifter` (`ABI v9`, tabla VOP3 GFX10.3)
- Commit: (Fase 19)
- Síntoma: `frame_trace` aisló un patrón rojo diádico `(255,0,0,255)` en `cs_8000407f00` (`DISP #22`), `0x80003ed300`, `0x80003f5300`, `0x80003d2300` y `0x80003e3600` (`x` sólido `0..242`, paso 2 `244..484`, paso 4 `488..960`).
- Causa raíz: En `rdna2_decode.rs`, 7 opcodes VOP3 GFX10.3 diferían del ISA oficial LLVM AMDGPU (`VOP3Instructions.td`): especialmente `0x346` se emitía como `AddLshlU32` (`(wgid.x + 3) << lid.x`) en lugar de `LshlAddU32` (`(wgid.x << 3) + lid.x`).
- Solución: Corregidos los 7 opcodes VOP3 (`0x148` `BfeU32`, `0x169` `MulLoU32`, `0x345` `XadU32`, `0x346` `LshlAddU32`, `0x347` `AddLshlU32`, `0x36D` `Add3U32`, `0x36F` `LshlOrB32`), subido `LIFTER_ABI_VERSION=9`, y saneado de `rdna2_tex_images_` en `vk_swapchain.cpp` (`clear_tex_slot_if_dirty`).
- Archivos afectados: `rust/shader-lifter/src/{cache_key,rdna2_decode,ir}.rs`, `cpp/gpu-vk/vk_swapchain.cpp`.
- Verificación: `16/16` tests en `yotei-shader-lifter` con `spirv-val`, `sonda_inspect` 26/26 VS/PS `VAL=OK` (`unk=0`), Release `p19i_trace_35s.log` (`RUN_EXIT=0`, `validation_msgs=0`, patrón rojo diádico eliminado en `phase19_cb0_capture.png`).

### [BLK-053] Multi-UAV, predicación `EXEC`, cadena GPU `GDS -> DMA_DATA -> vkCmdDispatchIndirect`, `VS` `V#`/`SMEM` y estado AGC/viewport PS5 (`ABI v10..v14`)

- ID: `BLK-053`
- Fecha: 2026-12-21
- Categoría: `shader-lifter` (`ABI v10..v14`) + PM4/AGC + `VkSwapchain`
- Commit: (Fase 19, sin commitear)
- Síntoma: (1) Compute Shaders con múltiples `storageImage` pisaban un único slot `b3`; (2) escrituras `StoreImage2D`/`StoreSsboU32`/`GdsAtomicAddU32` carecían de predicación `EXEC`; (3) `DS_APPEND`/`DS_CONSUME` (`gds=1`) y `DMA_DATA`/`IT_DISPATCH_INDIRECT` no formaban cadena GPU; (4) `VS` no enlazaba sus `V#`/`SMEM` propios ni se aplicaban viewport Y-flip, winding CW/CCW ni blending real de `CB_BLEND0_CONTROL`; (5) `prim=0` persistía por `agcPublicRegDefaultsV11` y `sceAgcCreatePrimState` ausentes.
- Causa raíz: ABI de `shader-lifter` limitada a 1 UAV y sin `EXEC`/GDS/slots `VS`; `pm4.rs`/`agc.rs`/`vk_swapchain.cpp` no exponían la tabla de 137 registros AGC v11, `D9sr1xGUriE`, `rdna2_indirect_buffer_`, `vs_ud_vsharps`, ni el decodificador de estado de blending/viewport PS5.
- Solución: `ABI v10` (`OpTypeArray` fijo de 8 `OpTypeImage` en `Set 0 b3` + `uav_srt_dwords[8]` + fix crash `nvoglv64.dll` + snapshot `EXCLUDED_SELF`), `ABI v11` (predicación single-lane `EXEC` + `OpPhi`), `ABI v12`/`v13` (SSBO GDS 64 KiB en `Set 0 b4` + `rdna2_indirect_buffer_` 128×16 B + `DS_APPEND`/`DS_CONSUME` con `(M0>>16)+offset` + `SMEM` Compute `sbase==0` vía `LoadSmemU32` + `cs_pc` desde `d.user_data_head`), `ABI v14` (`vs_mubuf_srsrc`/`vs_smem_sbase`, `vs_ud_vsharps`, `SMEM` VS en dwords `512..1023`), `agcPublicRegDefaultsV11`, `REG_CB_COLOR0_ATTRIB2=0xA3B0`, `D9sr1xGUriE`, `gds_mem`/`gds_gen`/`TC_L2`, `front_face_cw` + `cull_mode=3` + `vport_y_flip`, blending real y fallback NGG/GS-merged.
- Archivos afectados: `rust/shader-lifter/src/{cache_key,rdna2_decode,ir,spirv_emit,lib}.rs`, `rust/hle/src/{pm4,agc}.rs`, `rust/ffi/src/lib.rs`, `cpp/main.cpp`, `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`.
- Verificación: `cargo test --workspace` `92/92`, `p19aa` Release 25 s (`BUILD_EXIT=0`, `RUN_EXIT=0`, `validation_msgs=0`, `frames=1749`, `flips=58`, `pm4_draws_vk=1299`, `pm4_dispatches_vk=4702 [ind_vk=744, ind_miss=184]`, `uav_writes=2843`, `chain_hits=7275`, `AudioOut2 nonzero=1618`, `peak=0.487`, `WASAPI drops=0`).

### [BLK-054] Regresión GPU en `cs_8000375600` por wraparound `LoadSmemU32`, límite CFG `16384` y `ds_read_*` LDS no nulo (`ABI v15`)

- ID: `BLK-054`
- Fecha: 2026-12-21
- Categoría: `shader-lifter` (`ABI v15`, CFG estructurado + `LoadSmemU32` + `ds_read_*` LDS)
- Commit: (Fase 19, sin commitear)
- Síntoma: al activar el CFG estructurado (`ABI v15`), `cs_8000375600` (`240x135x1`) tardaba `1926.55 ms` max en GPU (caída a `163` frames en 25 s), y tras corregir `LoadSmemU32` + `c_u32_max_steps` persistía en `110.46 ms` max.
- Causa raíz: (1) `LoadSmemU32` usaba wraparound `& 0x3FF`, haciendo que índices `1526..1569` leyeran basura de SRT hacia un bucle CFG de `c_u32_max_steps = 16384`; (2) `ds_read_*` LDS (`gds=false`) dejaba `v0 = 4*tid` sin escribir `0`, sosteniendo 7 back-edges (`0x1A88..0x2168`) y `ds_read_b96` (`0x1248`) en 255/256 hilos.
- Solución: añadido emisor lineal + state-machine CFG estructurado (`OpLoopMerge`/`OpSwitch`/`StorageClass::Function`) con `c_u32_max_steps = 1024`, bounds-check `index < 1024 ? val : 0` en `LoadSmemU32`, retorno `0` para `Smem` indirecto (`sbase != 0`) / `BufferLoad*` en Compute, `Smem.soffset` dinámico (`!= 125`), 17 opcodes GFX10.3 + SDWA, y escritura de `0` en `vdst..vdst+count` para `ds_read_*` LDS (`gds=false`).
- Archivos afectados: `rust/shader-lifter/src/{cache_key,rdna2_decode,ir,spirv_emit}.rs`, `cpp/gpu-vk/vk_swapchain.cpp`.
- Verificación: `92/92` tests Rust, `sonda_inspect` (`26` VS/PS y `59` CS con `val_fail=0`), y Release 25 s `p19aj` (`RUN_EXIT=0`, `validation_msgs=0`, `3293` frames, `flips=77`, `pm4_draws_vk=1386`, `pm4_dispatches_vk=8295 [ind_vk=1262, ind_miss=308]`, `gds_vk=(fill=320, copy=1185)`, `AudioOut2 nonzero=2631`, `peak=0.533`, `at9_sf_ok=1257`, `at9_sf_fail=667`, `WASAPI drops=0`).

### [BLK-055] Stalls multi-segundo por logging bajo `Mutex<HleDispatcher>` hacia HDD SATA `H:` y deadlock de apagado en `SyncEngine`

- ID: `BLK-055`
- Fecha: 2026-12-21
- Categoría: Concurrencia / E/S (`rust/hle/src/sync.rs` + logging de sondas hacia HDD `H:`)
- Commit: (Fase 19, sin commitear)
- Síntoma: congelamientos multi-segundo en ventana (`p19_diag15`, picos `609 ms` entre `p19_t0` y `p19_t_disp0` y bloqueos en `HLE_LOCK`) y riesgo de auto-deadlock durante el apagado cooperativo de `SyncEngine`.
- Causa raíz: (1) `println!`/`eprintln!` de sondas P19 emitidos bajo `Mutex<HleDispatcher>` redirigidos al HDD mecánico SATA `H:` generaban contención severa de E/S; (2) `SyncEngine::should_stop()` y `wake_all_waiters()` interactuaban con `GuestCond::state` bajo lock, exponiendo un auto-deadlock al vencer el deadline.
- Solución: en `rust/hle/src/sync.rs`, `SyncEngine::should_stop()` pasó a ser estrictamente lock-free (`stop_requested.store(true, Ordering::Release)` al vencer deadline) y `wake_all_waiters()` usa `GuestCond::wake_all()` sin lock; logs temporales de diagnóstico redirigidos a `C:\Users\juanl\AppData\Local\Temp\opencode\` (NVMe).
- Archivos afectados: `rust/hle/src/sync.rs`.
- Verificación: corrida Release 15 s `p19_ssd` con salida en NVMe (`HLE_LOCK` `101 ms`, `0` `STALL`s, `1516` frames ~101 FPS, `flips=41`, `guest_pipes=24/24+cs=87/87`, `uav_writes=3397`, `AudioOut2 nonzero=608`, `peak=0.326`, `WASAPI drops=0`, `BOOT WINDOW OK` en `16.2 s`).

### [BLK-056] `OpTypeVector %uint 3` duplicado en `spirv_emit.rs`, `VkQueryPool` sin destruir (`VUID-05137`) y cableado 3D `ABI v18` validado

- ID: `BLK-056`
- Fecha: 2026-12-21
- Categoría: `shader-lifter` (`ABI v18` 3D) + Vulkan 1.3 (`cpp/gpu-vk/vk_swapchain.cpp`)
- Commit: (Fase 19, sin commitear)
- Síntoma: al añadir `ABI v18` (`b5` `sampler3D[4]` / `b6` `image3D[4]` `RGBA16F`), la emisión SPIR-V generaba `OpTypeVector %uint 3` duplicado y la validación Vulkan reportaba los 4 `VkQueryPool` de `g_p19_prof` sin destruir al cerrar dispositivo (`VUID-vkDestroyDevice-device-05137`).
- Causa raíz: `spirv_emit.rs` declaraba `ty_vec3u32_id` en vez de reutilizar `e.ty_vec3u32` (`:303`); `vk_swapchain.cpp` creaba `g_p19_prof.pools[0..4]` sin destruirlos en `VkSwapchain::shutdown()` y dejaba `g_p19_prof.used[p19_fi]` desfasado.
- Solución: reutilizado `e.ty_vec3u32` en `spirv_emit.rs`, corregido `g_p19_prof.used[p19_fi]` y destruidos los 4 `VkQueryPool` en `VkSwapchain::shutdown()`; completado el cableado 3D `b5`/`b6` en Rust/FFI, `vk_lifted_pipeline.{hpp,cpp}`, `cpp/main.cpp` y `vk_swapchain.{hpp,cpp}` (`ensure_uav3d_surface`).
- Archivos afectados: `rust/shader-lifter/src/spirv_emit.rs`, `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`, `cpp/gpu-vk/vk_lifted_pipeline.{hpp,cpp}`, `cpp/main.cpp`, `rust/ffi/src/lib.rs`.
- Verificación: corrida Release 15 s `p19_3d_probe` con `VK_INSTANCE_LAYERS=VK_LAYER_KHRONOS_validation` y `VK_LOADER_LAYERS_DISABLE=~implicit~` (`BUILD_EXIT=0`, `0` errores SPIR-V/timestamp/`VUID-05137`, `UAV3D_NEW` creando `25` superficies 3D incl. `0x5062bf0000` `64x64x64` y `0x50c0400000` `64x32x64`, `ps_80003b0a00` resolviendo `t3_dw=[48,64]` hacia ambas).

### [BLK-057] 10 opcodes GFX10.3, emulación LDS `Workgroup` (16 KiB) + `s_barrier` y `neg_tex_cache` en `LiveBridgeState`

- ID: `BLK-057`
- Fecha: 2026-12-21
- Categoría: `shader-lifter` (`GFX10.3` + `LDS`/`s_barrier`) + CPU `cpp/main.cpp` (`neg_tex_cache`)
- Commit: (Fase 19, sin commitear)
- Síntoma: `cs_80003d5800` producía `R=G=0` (`(0,0,0,1)`) en `0x50c0000000`/`0x50c0810000` por lecturas LDS (`ds_read_*`) forzadas a `0`, y los 4 CS 3D aún reportaban opcodes VOP GFX10.3 sin implementar; además `resolve_tsharp_slot` repetía lookups negativos en CPU y los miembros `static constexpr` en clase local `LiveBridgeState` disparaban `C2246` en MSVC.
- Causa raíz: (1) `rdna2_decode.rs`/`ir.rs` carecían de 10 opcodes GFX10.3 (`CvtF32F16`, `MulU32U24`, `Min/Max{I,U}32`, `SubrevNcU32`, `MadU32U24`, `BfeI32`, `BfiB32`) y de `SoppOp::Barrier` (`10`); (2) `ir.rs` descartaba todas las ops LDS (`gds=false`) devolviendo `0` en `0x36`/`0x76` para los 6 opcodes de `cs_80003d5800` (`0x00`/`0x0D`/`0x36`/`0x40`/`0x4D`/`0x76`); (3) MSVC prohíbe `static` dentro de clases locales.
- Solución: añadidos los 10 opcodes GFX10.3, `SoppOp::Barrier` (`10`), `IrOp::{LdsReadU32, LdsWriteU32, LdsAtomicAddU32, WorkgroupBarrier}`, `StorageClass::Workgroup` `uint[4096]` (16 KiB) con bounds-check `& 0xFFF` y `OpControlBarrier` (emulando 64-bit en 2 dwords con carry en `DS_ADD_U64`, manteniendo zero-fill para otros `ds_read_*`); añadida caché negativa `neg_tex_cache` (256 entradas, TTL `500 ms`, `enum : std::uint32_t`) en `LiveBridgeState`.
- Archivos afectados: `rust/shader-lifter/src/{rdna2_decode,ir,spirv_emit}.rs`, `cpp/main.cpp`.
- Verificación: `cargo test -p yotei-shader-lifter` (`18/18` OK), los 104 shaders reales en `frame_trace\shaders\` con `val_fail=0`, y corrida Release 15 s `p19_lds` con `VK_LAYER_KHRONOS_validation` (`BUILD_RC=0`, `VAL_ERRORS=0`, `887` frames ~59 FPS con validación, `0x50c0810000` pasó a `(0,1,0,1)`).

### [BLK-058] Carrera TOCTOU en payloads PM4 (`smem`/`vsh`) y clear `(48,69,93,255)` en `CB_COLOR0`

- ID: `BLK-058`
- Fecha: 2026-12-21
- Categoría: PM4/FFI/`cpp` (snapshots inmutables) + `VkSwapchain` (`cb0_clear_rgba`/`preferred_cb0_va`)
- Commit: (Fase 19, sin commitear)
- Síntoma: en `p19_vo`, 16/64 draws presentaban paquetes PM4 Type-3 en `smem` y `D#36,40..44,47` mostraban pares reg/val en `vsh[0:8]` por leer memoria invitada viva después del drain/EOP; además `CB_COLOR0` mostraba fondo plano `(48,69,93,255)` por reutilizar `frame.clear_rgba` (`{0.03,0.06,0.11,1.0}`).
- Causa raíz: (1) `signal_agc_eop_events` permitía a la CPU invitada reciclar buffers SRT/`V#`/`vs_smem` antes de que `cpp/main.cpp` drenara `recent_draws`/`recent_dispatches` (doble lectura viva vía `peek_srt_tsharp*`); (2) `LOAD_OP_CLEAR` sobre `VK_FORMAT_B8G8R8A8_SRGB` usaba el default del host en vez del clear del invitado y no priorizaba `vo.buffer_addr` (`0x5005160000`/`0x5007190000`).
- Solución: añadidos pools circulares de snapshots inmutables en `rust/hle/src/pm4.rs` (`capture_draw_snapshot`, `capture_dispatch_snapshot`, `copy_draw_snapshot`, `copy_dispatch_snapshot`, `PM4_SNAPSHOT_POOL_LEN=256`, `SRT<=4096 B`, `V#<=8192 B`), APIs FFI `yotei_runtime_pm4_copy_*_snapshot` y lectura `T#`/tabla indirecta desde bytes inmutables en `rust/ffi/src/lib.rs`, migración total en `cpp/main.cpp` (0 refs a `peek_srt_tsharp|copy_srt_tsharp|fill_indirect_smem_table(`), y separación `cb0_clear_rgba` + `preferred_cb0_va` en `vk_swapchain.{hpp,cpp}` y `cpp/main.cpp`.
- Archivos afectados: `rust/hle/src/pm4.rs`, `rust/ffi/src/lib.rs`, `cpp/main.cpp`, `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`.
- Verificación: build Release `BUILD_RC=0` (41 s, `cbindgen` OK) + corrida Release 15 s `p19_snap` (`VK_LAYER_KHRONOS_validation`, `validation_msgs=0`, `688` frames, `pm4_draws_vk=724`, `pm4_dispatches_vk=2006 [ind_vk=321, ind_miss=77]`, `gds_vk=(fill=134, copy=489)`, `uav_writes=1479`, `chain_hits=3804`, `WASAPI drops=0`, `BOOT WINDOW OK`). En `frame_trace_snap\trace.jsonl` (`80` draws, `100` dispatches): `DRAWS PM4_IN_SMEM=0 PM4_IN_VSH=0`, `DISPS PM4_IN_SMEM=0`, `CB0_CAP va=0x5005160000` (`min=0, max=2, mean=0.99`, sin `(48,69,93)`).

### [BLK-059] Prólogo `cfg_mode` sin precarga `PushConstF32` en `s0..s2` (`ABI v19`)

- ID: `BLK-059`
- Fecha: 2026-12-21
- Categoría: `shader-lifter` (`ABI v19`, prólogo `cfg_mode`)
- Commit: (Fase 20, sin commitear)
- Síntoma: en shaders compute GDS compilados con flujo estructurado (`cfg_mode`), `s0..s2` arrancaban en `0` en lugar de recibir las push constants (`PushConstF32`), arriesgando offsets/máscaras inválidas en la cadena GDS.
- Causa raíz: la precarga de push constants hacia SGPRs de usuario no se ejecutaba en el prólogo del modo `cfg_mode`.
- Solución: añadida precarga `PushConstF32` en `s0..pc_limit` (sin pisar `WorkgroupId`) en `rust/shader-lifter/src/ir.rs`, bump de `LIFTER_ABI_VERSION=19` (`cfg-pc-preload`, `abi=0x5876dc229cee4fa6`) en `rust/shader-lifter/src/cache_key.rs` y test unitario `fase20_cfg_mode_gds_preloads_user_sgpr_s2_from_push_constants`.
- Archivos afectados: `rust/shader-lifter/src/{cache_key,ir,lib}.rs`.
- Verificación: `cargo test --workspace` `98/98` (validado con `spirv-val.exe --target-env vulkan1.3`), y en trazas `p20_trace5`/`p20_trace7` el buffer `rdna2_gds_buffer_` registró `total_nz_dwords=6` (`0xd18..0xd64`) con cadena `fill -> cs_80003f7b00 -> copy -> cs_8000304100`.

### [BLK-060] Contención de `Mutex<HleDispatcher>` en envíos APR (`hle_apr_submit_common`)

- ID: `BLK-060`
- Fecha: 2026-12-21
- Categoría: Concurrencia / APR (`vfs.rs`, `sync.rs`, `kernel.rs`, `ffi`)
- Commit: (Fase 20, sin commitear)
- Síntoma: `qvMUCyyaCSI` (`sceKernelAprSubmitCommandBufferAndGetId`) y `ASoW5WE-UPo` (`sceKernelAprSubmitCommandBufferAndGetResult`) retenían el lock global `Mutex<HleDispatcher>` durante E/S de lectura y marcadores APR (picos de decenas a cientos de ms).
- Causa raíz: `hle_apr_submit_common` ejecutaba `apr_cmdbuf_execute` de forma síncrona dentro del despachador bloqueado.
- Solución: aplicado split-lock mediante `PendingBlockingOp::AprExecute` y `AprExecuteJob` en `rust/hle/src/{vfs,sync,kernel}.rs` + `rust/ffi/src/lib.rs`, ejecutando las lecturas APR fuera de `Mutex<HleDispatcher>`, contabilizando bytes con `apr_bytes_read: Arc<AtomicU64>` y devolviendo `Result<usize, i32>` desde `apr_cmdbuf_execute`. Test unitario `fase20_apr_split_lock_deferred_and_bytes_read`.
- Archivos afectados: `rust/hle/src/{vfs,sync,kernel,lib}.rs`, `rust/ffi/src/lib.rs`.
- Verificación: `cargo test --workspace` `98/98`, Gate 3 (`bytes_read=54.503.714`, `writes_rejected=0`, `fallbacks=0`), Gate 4 (`validation_msgs=0`) y Release 120 s (`bytes_read=74.288.217`, `15.721` frames, `EXIT=0`).

### [BLK-061] Lock-gap en snapshots de dispatches/draws PM4 y diagnóstico de `ind_miss`/`pm4_drops`/`GDS`

- ID: `BLK-061`
- Fecha: 2026-12-21
- Categoría: PM4/FFI/`cpp` (`dispatch_snaps`/`draw_snaps` y ring buffers)
- Commit: (Fase 20, sin commitear)
- Síntoma: separar el drain de dispatches de la copia de sus snapshots introducía riesgo de lock-gap (`snap_miss`), mientras `recent_gds_ops` expulsaba entradas bajo ráfaga (`gds_ops_dropped=716` en 25 s) y no quedaba claro si `ind_miss`/`pm4_drops` provenían de snapshots perdidos o de memoria invitada.
- Causa raíz: (1) la API FFI no drenaba eventos y snapshots en la misma adquisición del lock; (2) `PM4_SNAPSHOT_POOL_LEN=256` y `MAX_GDS_OPS=512` resultaban pequeños bajo ráfaga; (3) `draws_dropped`/`dispatches_dropped` registran toda expulsión histórica del ring buffer (`total - 1024`), y `ind_miss` ocurre con `raw=(0,1,1)` (`readable=true`, sin `WRITE_DATA`/`COPY_DATA` CPU hacia esas direcciones).
- Solución: añadidas `yotei_runtime_pm4_drain_dispatches_with_snapshots` y `yotei_runtime_pm4_drop_counts` en `rust/ffi/src/lib.rs`, `draws_dropped`/`dispatches_dropped` en `rust/hle/src/pm4.rs`, ampliación a `PM4_SNAPSHOT_POOL_LEN=1024` y `MAX_GDS_OPS=2048`, y telemetría `snap_miss`/`pm4_drops` en `cpp/main.cpp`. Mantenido GPU-only GDS→mem (sin forzar `grid` ni readback CPU).
- Archivos afectados: `rust/hle/src/pm4.rs`, `rust/ffi/src/lib.rs`, `cpp/main.cpp`, `cpp/gpu-vk/vk_swapchain.cpp`.
- Verificación: Gate 4 (`snap_miss=(disp=0,draw=0)`, `pm4_drops=(draw=0,disp=1537,gds=0)`, `validation_msgs=0`) y Release 120 s (`snap_miss=(disp=0,draw=0)`, `pm4_draws_vk=11.517 [guest=11.517]`, `pm4_dispatches_vk=66.507 [guest=66.507, ind_vk=8.359, ind_miss=1.804]`, `gds_vk=(fill=2.157, copy=7.908)`).

### [BLK-062] Decisión final `LibAtrac9` `h=2` y limpieza de warnings residuales

- ID: `BLK-062`
- Fecha: 2026-12-21
- Categoría: Audio (`LibAtrac9` `h=2`) + Higiene warnings
- Commit: (Fase 20, sin commitear)
- Síntoma: ~`769` superframes residuales en `LibAtrac9` (streams estéreo secundarios con cabecera `09 xx xx xx ff fc/fd`, `ch_cfg=7 -> 1`) fallan la validación estricta de `LibAtrac9`; además persistían warnings menores de MSVC/Rust (`getenv`, variables sin usar).
- Causa raíz: streams `h=2` no compatibles con la validación estricta de `LibAtrac9` sin enmascarar errores reales, y warnings menores en `cpp/gpu-vk/vk_swapchain.cpp`, `cpp/main.cpp`, `rust/hle/src/agc.rs` y `rust/hle/src/pm4.rs`.
- Solución: formalizado en `cpp/audio/atrac9_host_decoder.cpp` emitir silencio limpio + resincronizar al siguiente superframe e incrementar de forma honesta `superframes_failed_` (sin falsear OK). Migrado `getenv` a `_dupenv_s` en `cpp/gpu-vk/vk_swapchain.cpp` y limpiados warnings en `cpp/main.cpp`, `rust/hle/src/agc.rs` y `rust/hle/src/pm4.rs`.
- Archivos afectados: `cpp/audio/atrac9_host_decoder.cpp`, `cpp/gpu-vk/vk_swapchain.cpp`, `cpp/main.cpp`, `rust/hle/src/{agc,pm4}.rs`.
- Verificación: builds Debug y Release con `0` warnings (`BUILD_DBG_EXIT=0`, `BUILD_REL_EXIT=0`), `AudioOut2 nonzero=3.090`, `peak=0.533`, `at9_sf_ok=3.989`, `at9_sf_fail=769`, `WASAPI drops=0`.

### [BLK-063] Emulación LDS de `DS_WRITE2`/`DS_READ2` (`0x0e`/`0x0f`/`0x37`/`0x38`) y `LIFTER_ABI_VERSION=20`

- ID: `BLK-063`
- Fecha: 2026-12-22
- Categoría: `shader-lifter` (`ABI v20`, LDS)
- Commit: (Fase 21, sin commitear)
- Síntoma: compute shaders reales con operaciones LDS de escritura/lectura doble (`DS_WRITE2_B32` `0x0e`, `DS_WRITE2ST64_B32` `0x0f`, `DS_READ2_B32` `0x37`, `DS_READ2ST64_B32` `0x38`) no tenían emulación LDS (caían a cero o ignoraban el segundo dato), afectando a `cs_8000399500`, `cs_8000403100` y otros.
- Causa raíz: `DecodedKind::Ds` no transportaba `data1` y la emulación LDS de `ir.rs` no cubría los opcodes dobles ni el stride `st64` (64 dwords / 256 B).
- Solución: añadido `data1: Vgpr` a `DecodedKind::Ds` en `rust/shader-lifter/src/rdna2_decode.rs`, emulación LDS en `rust/shader-lifter/src/ir.rs` para `0x0E/0x0F/0x37/0x38` (offsets `offset0`/`offset1` en dwords ×4 B), bump `LIFTER_ABI_VERSION=20` (`ds-read2-lds`, `abi=0x9bb5eb20980ef911`) en `cache_key.rs`, y test `fase21_ds_write2_read2_b32_and_st64_lift_to_valid_spirv` en `lib.rs`.
- Archivos afectados: `rust/shader-lifter/src/{rdna2_decode,ir,cache_key,lib}.rs`.
- Verificación: `cargo test --workspace` `100/100` (incluye `fase21_ds_single_offset_16bit_is_not_truncated`, validado con `spirv-val.exe --target-env vulkan1.3`) y corridas Debug/Release de Fase 21 (`EXIT=0`).

### [BLK-064] Telemetría real de drops PM4 (`undrained_*_dropped`) separada de expulsiones históricas

- ID: `BLK-064`
- Fecha: 2026-12-22
- Categoría: PM4/FFI/`cpp` (telemetría de drops y blend)
- Commit: (Fase 21, sin commitear)
- Síntoma: `pm4_drops` contaba toda expulsión histórica del ring buffer (`total - 1024`), ocultando si un evento reciente se había perdido sin drenar; además faltaba estado de blend (`REG_CB_BLEND_RED..ALPHA`) y el escaneo inline de `USER_DATA_*` podía interpretar falsos `V#` al mezclar punteros SRT con palabras contiguas.
- Causa raíz: los contadores `draws_dropped`/`dispatches_dropped`/`gds_ops_dropped` no distinguían entradas ya drenadas de las pendientes (`last_drained_*_seq`), y el escaneo de descriptores no filtraba explícitamente ese patrón SRT-vs-`V#`.
- Solución: añadidos `REG_CB_BLEND_RED..ALPHA`, `cb_blend_constants`, contadores `undrained_*_dropped` y `last_drained_*_seq` en `rust/hle/src/pm4.rs`; propagación y API `yotei_runtime_pm4_undrained_drop_counts` en `rust/ffi/src/lib.rs`; `VK_DYNAMIC_STATE_BLEND_CONSTANTS` y `vkCmdSetBlendConstants` en `cpp/gpu-vk/{vk_lifted_pipeline.cpp,vk_swapchain.{hpp,cpp}}`; log `undrained_drops` en `cpp/main.cpp`; fix SRT-vs-`V#` con `scan_descriptor_words_filtered`; gating `write_gen`/`uav3d`/`cs_to_cs` por `dispatched_any`.
- Archivos afectados: `rust/hle/src/pm4.rs`, `rust/ffi/src/lib.rs`, `cpp/gpu-vk/{vk_lifted_pipeline.cpp,vk_swapchain.hpp,vk_swapchain.cpp}`, `cpp/main.cpp`.
- Verificación: Release 25 s sin traza (`p21_notrace3_25s.log`, caché fría): `undrained_drops=(draw=0,disp=56,gds=0)` vs `pm4_drops=(draw=1233,disp=9830,gds=0)`; Release 120 s (`p21_fix_release120.log`, caché caliente): `undrained_drops=(draw=0,disp=0,gds=0)` con `snap_miss=(disp=0,draw=0)`.

### [BLK-065] Cierre Fase 21 con bloqueo documentado: cadena `CB_COLOR0` en `unique_rgb=3`

- ID: `BLK-065`
- Fecha: 2026-12-22
- Categoría: PM4/Vulkan (`CB0`/UAV/`ind_miss`)
- Commit: (Fase 21, sin commitear)
- Síntoma: tras `BLK-063` (LDS `DS_WRITE2`/`DS_READ2`) y `BLK-064` (telemetría `undrained_*_dropped`), `phase21_cb0_capture.png` permanece en `unique_rgb=3`, `dom_rgb=(1,1,1)`, `max_rgba=(2,2,2,255)`. `cs_8000399500` (`seq=23/24`, `uav=0x5062b40000`) sigue leyendo 5 slots `STALE_UNBOUND` (`0x5052bd0000`, `0x5054bb0000`, `0x5056b90000`, `0x5002870000`, `0x5004850000`).
- Causa raíz: (1) los productores tempranos de la cadena siguen en cero aun cuando existen (`0x5052bd0000` por `ps_8000417e00`); (2) rutas compute críticas llegan por `ind_miss` (`groups_x=0`) en direcciones indirectas (`0x20028ac6*`, `0x200292af*`, `0x200962af*`); (3) `0x5004850000` no presenta productor PM4 en las trazas de Fase 21; y (4) existe incompatibilidad estructural entre `ensure_cb0_surface` (retira superficies UAV al promover a RT) y `ensure_uav_surface` (devuelve `nullptr` cuando esa VA ya es CB0), por lo que un intercalado agresivo por `op_seq` en esta fase no era cambio mínimo seguro.
- Solución: cierre de Fase 21 por diagnóstico consolidado (sin aplicar intercalado `draw/dispatch` por `op_seq` en esta fase), manteniendo `BLK-063`/`BLK-064` y dejando frontera explícita para la fase siguiente: instrumentar productores de `CB_COLOR1..7`/`DB_Z`, corregir gating de traza para correlación draw+dispatch del mismo frame y rediseñar `CB0`↔UAV antes de intentar reordenamiento temporal.
- Archivos afectados: `docs/phase21_cb0_zero_chain_and_pm4_telemetry_report.md`, `BLOQUEOS_SUPERADOS.md`, `SIGUIENTE_PASO.md`, `SESION_ACTUAL.md`.
- Verificación: 4 puertas Debug reales (Puertas 1..4, secuenciales; Gate4 con `Validation: ON`, `validation_msgs=0`) y Release 120 s (`BOOT WINDOW OK`, `snap_miss=(disp=0,draw=0)`, `undrained_drops=(draw=0,disp=0,gds=0)`), con persistencia del bloqueo visual (`unique_rgb=3`), sin regresión en `fallbacks`/`writes_rejected` y alerta abierta de audio (`WASAPI drops>0`) para Fase 22.

### [BLK-066] Traza `YOTEI_TRACE_FRAME` con `undrained_drops` y ventana no comparable draw+dispatch

- ID: `BLK-066`
- Fecha: 2026-12-23
- Categoría: Traza `YOTEI_TRACE_FRAME` (`cpp/gpu-vk/vk_swapchain.cpp`) + PM4 (`rust/hle/src/pm4.rs`, `rust/ffi/src/lib.rs`)
- Commit: (Fase 22, sin commitear)
- Síntoma: con la traza encendida en modo `meta-only` (`YOTEI_TRACE_MAX_DRAWS=0`, `YOTEI_TRACE_MAX_DISPS=0`) aparecían `undrained_drops=(draw=0,disp=528,gds=0)`, es decir, dispatches reales perdidos sin drenar solo por capturar; la ventana contaba frames aunque no llevaran lote PM4 (draws y dispatches del mismo frame caían en ventanas distintas); la tabla de productores solo se poblaba dentro de la ventana; `dispatch_meta` describía UAVs ya filtrados (causas como `UAV2D_BLOCKED_CB0` inalcanzables) y `fmt` de `CB_COLORn` se leía de los 8 bits bajos de `info` (daba `8`/`40` en vez de `2`/`10`).
- Causa raíz: (1) `emit_trace_meta` abría dos `std::ofstream` por línea dentro de `render_guest_frame`, y la pausa resultante desbordaba `PM4_SNAPSHOT_POOL_LEN=1024` antes del drenaje; (2) `++trace_frames_captured_` se incrementaba antes de comprobar `has_batch_draws`/`has_batch_dispatches`; (3) el registro de productores estaba bloqueado por `!trace_meta_active_` y `dispatch_meta` iteraba la lista filtrada en vez de `d.uav_addrs`/`d.uav3d_addrs`; (4) el formato decodificado se toma de los bits `[6:2]` de `CB_COLOR_INFO`, no de los 8 bajos.
- Solución: `*_meta` bufferizados por frame en `trace_meta_jbuf`/`trace_meta_tbuf` con un único volcado por archivo y frame; latch movido detrás de `has_batch_*`; tabla `trace_va_producers_` en RAM desde el frame 1 (`trace_producers_active_`, cota `kTraceMaxProducerVas=4096`, limpieza al cerrar la ventana y en `shutdown()`); `dispatch_meta` sobre los UAVs reales con dedupe intra-evento y causas diferenciadas (`UAV2D_BLOCKED_CB0`, `UAV2D_BLOCKED_3D`, `UAV2D_NO_SURF`, `UAV3D_NO_SURF`, `UAV3D_BLOCKED_2D`, `UAV2D_IND_MISS`); `draw_meta` con `fmt=(info>>2)&0x1F`, `raw` y `zvalid=(DB_Z_INFO&0x7)!=0`; `describe_producer` con auto-exclusión (`SELF_ONLY`, sufijo `/PREV`); eliminados los campos muertos `cb_pitches`/`cb_slices`/`db_depth_size`/`db_depth_slice` de `Pm4DrawEvent`/`YoteiPm4DrawEvent` y test `fase22_clear_state_keeps_context_regs_so_db_writes_need_z_info_format`.
- Archivos afectados: `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`, `rust/hle/src/pm4.rs`, `rust/ffi/src/lib.rs`, `cpp/include/yotei_core.h` (regenerado).
- Verificación: Release `meta-only` con `--boot-window --auto-close --timeout-ms=45000`: `undrained_drops=(0,0,0)` con la traza encendida, `snap_miss=(disp=0,draw=0)`, `WASAPI drops=0`, `validation_msgs=0`, `UAV2D_BLOCKED_CB0` con `196` eventos en la ventana; `cargo test --workspace` `102/102`, Release y Debug (`scripts\build.cmd --run`, `Validation: ON`, `SMOKE TEST OK`) con `0` warnings.

### [BLK-067] Líneas `draw_meta` JSON inválido (llave sobrante y `info` en hex sin comillas)

- ID: `BLK-067`
- Fecha: 2026-12-23
- Categoría: Traza JSONL (`draw_meta` en `cpp/gpu-vk/vk_swapchain.cpp`)
- Commit: (Fase 22, sin commitear)
- Síntoma: todas las líneas `draw_meta` de `trace.jsonl` eran JSON inválido (`336/336` en la traza posterior al dictamen y `528/528` en la anterior; `json.loads` reportaba `Extra data: line 1 column 332`), de modo que el lado draws de la instrumentación no podía analizarse aunque `dispatch_meta` sí fuese válido.
- Causa raíz: `draw_meta` cerraba con `"}}"` (objeto `db` más objeto raíz) y `emit_trace_meta` añadía otra `}` al envolver la línea; además `db.info` se emitía en `std::hex` sin comillas. `ConvertFrom-Json` de PowerShell 5.1 solo informaba `Primitivo JSON no válido: .`, lo que llevó a atribuir el fallo al parser y no a la traza.
- Solución: cierre único `"}"` en `draw_meta` (la raíz la abre y cierra `emit_trace_meta`), `info` entre comillas, y validación con `json.loads` estricto (`p22_b1_fix_analyze.py` en el directorio temporal local, fuera del árbol).
- Archivos afectados: `cpp/gpu-vk/vk_swapchain.cpp`.
- Verificación: traza `frame_trace_p22_b1_fix_meta2`: `json_lines=1806`, `json_invalid=0` (`336` `draw_meta` + `1470` `dispatch_meta`).

### [BLK-068] Tabla de productores incompleta (`CB0` heredado no registrado) y columna `prev_shader` en decimal

- ID: `BLK-068`
- Fecha: 2026-12-23
- Categoría: Traza de productores (`cpp/gpu-vk/vk_swapchain.cpp`)
- Commit: (Fase 22, sin commitear)
- Síntoma: (1) La tabla `trace_va_producers_` registraba solo las VAs de `CB_COLOR0..7` crudos (`dc.cb_bases`), pero la VA que el helper renderiza de verdad (`dc.cb0_addr`) llega por herencia del último `CB_COLOR0_BASE` no nulo. Con el estado crudo a cero (`CB=[]`, `CB_TARGET_MASK=0x0`, `CB_SHADER_MASK=0x0`) el draw se ejecutaba igual sobre esa VA y la tabla no lo reflejaba: 14 de 336 `draw_meta` (1 por frame, todos sobre `0x505cb30000`) tenían `cb0` fuera de `cb[]`. (2) La columna `prev_shader` de `trace_producers.txt` salía en decimal con prefijo `0x` (p. ej. `0x549760105984` = `0x8000417e00`) en todas las filas con más de una escritura. Ninguno de los dos lo detectó el dictamen de `@arquitecto`: el primero apareció al atribuir la brecha `DRAWS` frente a `pm4_draws_vk` y el segundo al revisar el volcado propio.
- Causa raíz: (1) `main.cpp` rellena `cb0_addr` con herencia (`pm4.last_cb0_addr`) mientras `cb_bases[0]` es el valor crudo sin herencia, y el bloque de telemetría iteraba solo el segundo. (2) `dump_trace_producers` escribía `p.prev_shader_va` sin `std::hex` (las columnas `first_shader`/`last_shader` sí lo llevaban).
- Solución: (1) Dentro del bloque `trace_meta` de draws, si `dc.cb0_addr != 0` y no aparece en `CB_COLOR0..7`, se registra como `CB0_INH` (bit0 = pipeline válido, porque el estado crudo no tiene `FORMAT` ni máscaras para esa VA) y se añade como elemento `"k":"CB0_INH"` a la lista `cb` del `draw_meta`. (2) `std::hex` antes de `p.prev_shader_va`. Ambos cambios quedan dentro de rutas que solo se ejecutan con la traza encendida.
- Archivos afectados: `cpp/gpu-vk/vk_swapchain.cpp`.
- Verificación: Release `meta-only` (`frame_trace_p22_b1_fix_meta4`): `json_invalid=0` (1806 líneas), `CB0_INH` x14 sobre `0x505cb30000`, 0 draws con `cb0` fuera de `cb[]`, 0 columnas de shader con formato sospechoso; las 8 VAs `STALE_UNBOUND` sin productor (`0x5004850000`, `0x50091c0400/0800/0f00`, `0x5039a40000`, `0x50446c0000`, `0x5061360000`, `0x50633b0000`) siguen ausentes también por herencia; `undrained_drops=(0,0,0)`, `snap_miss=(0,0)`, `validation_msgs=0`, `WASAPI drops=0`; `cargo test --workspace` `102/102` y Release con `0` warnings.

### [BLK-069] Convivencia `CB0/MRT`↔UAV, materialización de `MRT1..3` y no-herencia `CB0_INH`

- ID: `BLK-069`
- Fecha: 2026-12-24
- Categoría: Vulkan 1.3 / `shader-lifter` (`ABI v21`) / PM4 (`cpp/gpu-vk/vk_context.cpp`, `vk_lifted_pipeline.{hpp,cpp}`, `vk_swapchain.{hpp,cpp}`, `cpp/main.cpp`, `rust/hle/src/pm4.rs`, `rust/ffi/src/lib.rs`, `rust/shader-lifter/src/{ir,spirv_emit,cache_key,lib}.rs`)
- Commit: (Fase 22 Bloque 2, sin commitear)
- Síntoma: (1) ~14/frame (`196` en la traza Bloque 1) eventos `UAV2D_BLOCKED_CB0` impedían coexistencia de escritura compute UAV2D sobre superficies gestionadas como `CB0/MRT`. (2) Los 5 slots `MRT1..3` con `flags=1` (`0x5061bd0000`, `0x5061f10000`, `0x5062050000`, `0x506e8f0000`, `0x5070120000`) no se materializaban. (3) Draws con `CB_TARGET_MASK=0` / `CB_DISABLE` heredaban `CB_COLOR0_BASE` (`CB0_INH` x14 en `0x505cb30000`). (4) Al emitir MRT se dispararon `VUID-VkPipelineColorBlendStateCreateInfo-pAttachments-00605` y 10 warnings por `Output variable, Location 1` cuando el shader declaraba salidas no enlazadas.
- Causa raíz: (1) Asimetría entre `ensure_cb0_surface` y la ruta UAV sin layouts/barreras dual-uso. (2) `shader-lifter` y el pipeline gráfico solo declaraban un attachment `Location 0` sin máscara de MRT activos ni `independentBlend`. (3) `pm4.rs` heredaba `cb0_addr` sin validar `CB_COLOR_CONTROL` / `CB_TARGET_MASK`.
- Solución: `LIFTER_ABI_VERSION=20→21` (`abi=0x42520ef70fb02461`), `color_export_mask` + `active_mrt_mask` (`emit_spirv_from_ir_with_mrt`, `lift_rdna2_stage_with_mrt_mask`, `yotei_runtime_lift_guest_shader_with_mrt`), `bound_mrt_mask`/`render_att_count` en `GfxKey`/`CachedGfxEntry`, `independentBlend = VK_TRUE` en `vk_context.cpp`, relleno con `VK_FORMAT_UNDEFINED`, barreras `COLOR_ATTACHMENT_OPTIMAL ↔ GENERAL` y gating `CB0_INH` por `CB_COLOR_CONTROL` y `CB_TARGET_MASK`.
- Archivos afectados: `cpp/gpu-vk/vk_context.cpp`, `vk_lifted_pipeline.{hpp,cpp}`, `vk_swapchain.{hpp,cpp}`, `cpp/main.cpp`, `rust/ffi/src/lib.rs`, `rust/hle/src/pm4.rs`, `rust/shader-lifter/src/{ir,spirv_emit,cache_key,lib}.rs`.
- Verificación: `p22_b2_meta2` (`1563` JSON, `0` inválidas): `UAV2D_BLOCKED_CB0=0`, `CB0_INH=0`, 5 `MRT1..3` con `flags=1`, `0x505c8b0000` `writes=30 flags=1`, `UAV2D` `677` líneas (`931` slots), `UAV2D_IND_MISS` `33` líneas (`143` slots), `UAV3D` `121` slots, `validation_msgs=0`. (Nota: `STALE_UNBOUND` no se emite en modo `meta-only`.)

### [BLK-070] Hallazgos de contra-auditoría Bloque 2: doble gamma sRGB→UNORM, estado post-`UAV2D`, tope `cb0_surface_cache_` y consumo de `pending_cb0_clear_addr`

- ID: `BLK-070`
- Fecha: 2026-12-24
- Categoría: Vulkan 1.3 / PM4 / `shader-lifter` (contra-auditoría `git diff` vía `@arquitecto`, `ses_d57d7c7baffeWTLavJAf96Dohz`)
- Commit: (Fase 22 Bloque 2, sin commitear)
- Síntoma: La contra-auditoría emitió `VEREDICTO: CON OBSERVACIONES` señalando 4 defectos reales + higiene menor: (1) doble codificación gamma sRGB (`(1,1,1) -> (13,13,13)` en `p22_b2_rel.log` con rampa bilineal `2..12`); (2) post-dispatch `UAV2D` no marcaba `initialized=true` ni `active_w/h`; (3) fallo de `ensure_cb0_surface` dentro del bucle MRT usaba `continue;` en lugar de `return;` y el techo `128u` en `cb0_surface_cache_` quedaba muy ajustado (`117` activas); (4) `pm4.rs` podía consumir `pending_cb0_clear_addr` cuando `cb_color_enabled` era falso o `cb0_base` no coincidía, y no usaba `cb0_base` en `gpu_written_surfaces` cuando `i == 0 && raw_va < 0x10000`.
- Causa raíz: Desajuste `SRGB`/`UNORM` en vistas dual-uso y present (Opción A), actualización incompleta de metadatos post-dispatch/post-draw, manejo parcial de error/techo de caché y consumo prematuro del clear pendiente.
- Solución: Opción A (`rt_vci.format` y `offscreen_color_format_` en `VK_FORMAT_R8G8B8A8_UNORM`, eliminando `MUTABLE_FORMAT_BIT`/`EXTENDED_USAGE_BIT`/`fmt_list`); `initialized=true` y `active_w/h` tras `UAV2D` y `draw_w/h` tras MRT; `return;` ante fallo de `ensure_cb0_surface` y techo `128u→256u` en `ensure_cb0_surface`/`ensure_uav3d_surface`; guarda exacta `cb_color_enabled && cb0_base != 0 && self.pending_cb0_clear_addr == cb0_base` y fallback `cb0_base` en `pm4.rs`; init CFG de `out_color_vars.values()` en `spirv_emit.rs`; mezcla `active_mrt_mask != 0xFF` en `hash_shader_key_with_options_and_mrt`; `draw_meta` `aw` checando `cb_color_control`; `need_clear` usando `att_need_clear[primary_idx]`.
- Archivos afectados: `cpp/gpu-vk/vk_lifted_pipeline.hpp`, `cpp/gpu-vk/vk_swapchain.cpp`, `rust/hle/src/pm4.rs`, `rust/shader-lifter/src/{spirv_emit,cache_key,lib}.rs`.
- Verificación: `cargo test --workspace` `104/104` (`8+54+16+26`), 4 puertas Debug `EXIT=0` (`validation_msgs=0`), Release 120 s sin traza (`p22_b2_rel_notrace_120.log`): `EXIT=0`, `frames=13561`, `cb0_surfaces=117/256`, `guest_pipes=26/26+cs=95/95`, `WASAPI drops=0`, `peak=0.533`, `snap_miss=(0,0)`, `undrained_drops=(0,0,0)`, `cap_drops=(0,0)`, `fallbacks=0`, `writes_rejected=0`, `validation_msgs=0`. La captura CB0 lineal resulta `(0,0,0)` porque los valores de Bloque 1 en `SRGB` estaban todos en `{0,1,2}` (`<= 0.000607` lineal `< 0.5/255` en 8-bit `UNORM`).

### [BLK-071] Defectos de auditoria en Bloque 1 (formatos HDR `FP16`/MRT, invalidacion `T#`, carry `f32_to_f16`, readback lineal y staging WC)

- ID: `BLK-071`
- Fecha: 2026-12-24
- Categoría: Vulkan 1.3 / HDR `FP16` / MRT / staging WC (`cpp/gpu-vk/vk_cb_format.hpp`, `vk_lifted_pipeline.cpp`, `vk_swapchain.{hpp,cpp}`, `cpp/main.cpp`)
- Commit: (Fase 23 Bloque 1, checkpoint local)
- Sintoma: La auditoria de `git diff` via `@arquitecto` (`ses_d566f8a1effe2tEea5q2EDTFmB`, `ask_antigravity.ps1`) detecto 5 defectos reales y 1 cuello de escritura WC: (1) fuente duplicada de formatos MRT (`batch_va_fmt` incluia draws sin shader o `dup_va`, `bound_mrt_mask` sin enmascarar en `GfxKey`, `supports_transfer_dst_` sin exigir `supports_r8g8b8a8_unorm`, fallback `single-draw` sin formato explicito); (2) `ensure_cb0_surface` ponia `rdna2_tex_cached_addrs_[t] = 0` al retirar, provocando retorno temprano en `clear_tex_slot_if_dirty`; (3) `f32_to_f16` usaba `|` en vez de `+` y perdia el carry de redondeo; (4) `trace_pending` aplicaba doble swizzle BGRA y mezclaba `already_srgb` en `min_lin`/`max_lin`; (5) `min_lin`/`max_lin` podian quedarse en `+-FLT_MAX` si no habia pixeles finitos; (6) conversion escalar `u8 -> f16` escribiendo 16 bits directo en memoria WC y flush `VK_WHOLE_SIZE` (8 MiB), reduciendo throughput y disparando `WASAPI drops=2400` en Release 45 s (`p23_b1_release_win45s.log`).
- Causa raiz: Ausencia de `cb_vk_formats` como fuente unica en `GuestDrawCmd`, uso de `0` como centinela de invalidacion `T#`, operador bitwise en redondeo FP16, rama `already_srgb` compartida en `trace_pending`, inicializacion sin flag `any_finite[3]` y escrituras de 2 bytes sobre memoria write-combined.
- Solucion: Se anadio `cb_vk_formats` a `GuestDrawCmd` (filtrando `vs_pgm == 0 || ps_pgm == 0` y `dup_va`, enmascarando `effective_bound_mrt_mask`, exigiendo `supports_r8g8b8a8_unorm` en `supports_transfer_dst_` y fijando `VK_FORMAT_R8G8B8A8_UNORM` en `single-draw`); centinela `1ULL` en `rdna2_tex_cached_addrs_[t]`; `+` con self-check `f32_to_f16(1.9999f) == 0x4000u`; rama separada sin doble swizzle en `trace_pending` y `any_finite[3]` en `trace_pending` y `capture_last_cb0_to_png`; conversion `u8 -> f16` en buffer `thread_local` cacheable + `std::memcpy` unico + `vmaFlushAllocation(..., staging_off, single_bytes)`.
- Archivos afectados: `cpp/gpu-vk/vk_cb_format.hpp`, `cpp/gpu-vk/vk_lifted_pipeline.cpp`, `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`, `cpp/main.cpp`.
- Verificacion: Debug `--run` (`p23_b1_fix_debug_run.log`): `EXIT=0`, `0` warnings, `Validation: ON`, `[SelfCheck] cb_format=OK`, `SMOKE TEST OK`; Debug `--boot-window-smoke` caliente (`p23_b1_fix_debug_win_smoke.log`): `EXIT=0`, `frames=734`, `undrained_drops=(0,0,0)`, `snap_miss=(0,0)`, `cap_drops=(0,0)`, `validation_msgs=0`; Release build (`p23_b1_fix_release_build.log`): `EXIT=0`, `0` warnings; Release 45 s (`p23_b1_fix_release_win45s.log`): `EXIT=0`, `frames=4639`, `cb0_blits=2342`, `WASAPI drops=0` (`pushed=1691648 played=1691648`), `underruns=212`, `validation_msgs=0`, `fmt=RGBA16_SFLOAT`, `nonzero_pixels=2027177/2073600`, `linear_nonzero=2073600`, `min_lin=-0.000691891`, `max_lin=0.000531197`.

### [BLK-072] `DB_Z_INFO=0x0` por escritura erronea de `0xA001..=0xA020` en `libSceAgc::dbOlWdppb4o`

- ID: `BLK-072`
- Fecha: 2026-12-24
- Categoria: `libSceAgc` (`rust/hle/src/agc.rs`)
- Commit: (Fase 23 Bloque 2, sin commitear)
- Sintoma: `DB_Z_INFO`, `DB_Z_READ_BASE`, `DB_Z_WRITE_BASE`, `DB_HTILE_DATA_BASE` y `PA_SC_SCREEN_SCISSOR_BR` llegaban en cero en los draws observados.
- Causa raiz: `hle_agc_build_cx_registers_32` (`dbOlWdppb4o`) invocaba `write_safe_agc_registers`, que escribia ceros en el rango `0x0001..=0x0020` (`0xA001..=0xA020`) en lugar de `SPI_PS_INPUT_CNTL_0..31` (`0x0191..=0x01B0`, default `0x00000000` en `AGC_V11_BANK0_REGS`).
- Solucion: `hle_agc_build_cx_registers_32` escribe ahora `0x0191..=0x01B0` con `m_data = 0`, se elimino `write_safe_agc_registers` muerta y se agrego la prueba unitaria `db_ol_wdppb4o_writes_spi_ps_input_cntl_not_db_regs`.
- Archivos afectados: `rust/hle/src/agc.rs`.
- Verificacion: `cargo test --workspace` `109/109` (`8+58+16+27`); traza `p23_b2_meta` (`trace.jsonl`): `dbOlWdppb4o=3106` sin fallos, `DB_Z_INFO` restaurado a `0xa0000183`/`0x80000183` (`zvalid=1`, `zr/zw=0x5002870000` y `0x50446c0000`, `ht=0x50050c0000`), `cb_ge_8k_count=0`; Release 120 s: `dbOlWdppb4o=12268` exacto 1:1 con `Yw0jKSqop+E=12268` y `D9sr1xGUriE=12268`. (Nota: `db_width=0`/`db_height=0` sigue pendiente porque `REG_DB_DEPTH_SIZE_XY=0xA00F` no figura en `AGC_V11_BANK0_REGS`.)

### [BLK-073] Intercalado cronologico `op_seq`, blend por MRT (`CB_BLEND0..7_CONTROL`) y hallazgos de contra-auditoria Bloque 2

- ID: `BLK-073`
- Fecha: 2026-12-24
- Categoria: PM4 / FFI / Vulkan 1.3 (`rust/hle/src/pm4.rs`, `rust/ffi/src/lib.rs`, `cpp/main.cpp`, `cpp/gpu-vk/vk_lifted_pipeline.{hpp,cpp}`, `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`)
- Commit: (Fase 23 Bloque 2, sin commitear)
- Sintoma: (1) Los lotes ejecutaban dispatches y draws sin respetar su orden real de emision PM4 (`op_seq`), rompiendo dependencias bidireccionales sobre `CB0/MRT` y `UAV2D`. (2) `MRT1..7` replicaban `CB_BLEND0_CONTROL`. (3) La contra-auditoria `git diff` via `@arquitecto` (`ses_d56232e64ffe02tabNVnkvaeD4`, `ask_antigravity.ps1`) confirmo huecos de sincronizacion (`cs_to_gfx` faltante antes de Ruta 2, `flush_gds_until(0)` en rutas legadas, `DRAW_INDIRECT_BIT`/`TRANSFER_WRITE_BIT` ausentes en `emit_gds_op` `kind == 2`), auto-pisado de `prev_*` en `trace_record_producer` cuando `DB_Z_RD`/`DB_Z_WR` comparten `op_seq` y VA, actualizacion de `last_pm4_dma_total` con buffer GDS saturado, regresion de fallback legado (`blend_enable=true, blend_control=0`), uso de `bound_mrt_mask` sin enmascarar en `render_att_count`, copia cruda sin `BLEND_BYPASS` en `cmd_item.blend_controls` y duplicacion en `cb0_blend_enabled()`.
- Causa raiz: Ausencia de `op_seq` unificado en draws y en la mezcla de ejecucion Vulkan, propagacion escalar de `CB_BLEND0_CONTROL`, omision de barrera post-bucle para Ruta 2 y falta de guardas ante eventos repetidos/legados.
- Solucion: Se propago `op_seq` y `cb_blend_controls: [u32; 8]` en `pm4.rs`, `ffi/src/lib.rs`, `main.cpp`, `vk_swapchain.{hpp,cpp}` y `vk_lifted_pipeline.{hpp,cpp}` (bucle de dos punteros sin asignaciones, `flush_gds_until`, barreras `synchronization2` perezosas, `normalize_pm4_blend_control` en `GfxKey`, `reset_custom_rdna2_slots()` antes de `collect_retired_cb0_surfaces`, `dup_va` en `uav_max_extents` y desambiguacion `op_seq` en productores); se aplicaron todos los fixes minimos de contra-auditoria: `cs_to_gfx` unificado post-bucle, `(seq == 0) ? UINT64_MAX : seq` en `flush_gds_until`, `VK_PIPELINE_STAGE_2_DRAW_INDIRECT_BIT` y `VK_ACCESS_2_TRANSFER_WRITE_BIT` en `emit_gds_op` `kind == 2`, guarda `same_event` en `trace_record_producer`, guarda `g_count < drained_gds.size()` sin clausula obsoleta en `main.cpp`, `eff_blend_controls` en `cmd_item`, fallback legado `0x65010504u` y `effective_bound_mrt_mask` en `vk_lifted_pipeline.cpp`, y delegacion `cb0_blend_enabled() -> self.cb_blend_enabled(0)`.
- Archivos afectados: `rust/hle/src/pm4.rs`, `rust/ffi/src/lib.rs`, `cpp/main.cpp`, `cpp/gpu-vk/vk_lifted_pipeline.{hpp,cpp}`, `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`.
- Verificacion: `cargo test --workspace` `109/109` (`8+58+16+27`, `0` warnings); 4 puertas Debug secuenciales con `VK_LOADER_LAYERS_DISABLE=~implicit~` (`EXIT=0`, `Validation: ON`, `[SelfCheck] cb_format=OK`, `validation_msgs=0`, `undrained_drops=(0,0,0)`, `snap_miss=(0,0)`, `cap_drops=(0,0)`, Gate 4 `frames=720`, `guest_pipes=23/23+cs=87/87`, `at9_sf_ok=246`, `at9_sf_fail=0`); Release build `EXIT=0` (`0` warnings); Release 120 s sin traza `EXIT=0` (`frames=11478`, `cb0_blits=8973`, `cb0_surfaces=117`, `guest_pipes=23/23+cs=95/95`, `WASAPI drops=0`, `peak=0.533`, `snap_miss=(0,0)`, `undrained_drops=(0,0,0)`, `cap_drops=(0,0)`, `fallbacks=0`, `writes_rejected=0`, `validation_msgs=0`). Queda para Fase 24 el drenado atomico unico en FFI (ventana teorica de torn snapshot entre los 3 locks) y la traza con readback por evento para aislar el frame final en blanco uniforme (`[0.997559..0.999023]`).

### [BLK-074] Dimensiones de depth Oberon en cero por leer `0xA00F` en lugar de `0xA007`

- ID: `BLK-074`
- Fecha: 2026-12-24
- Categoria: PM4 Oberon (`rust/hle/src/pm4.rs`)
- Commit: (Fase 24 Bloque 1, sin commitear)
- Sintoma: los eventos de draw reportaban `db_width=0` y `db_height=0` incluso con `DB_Z_INFO` restaurado (`0xa0000183`, `zvalid=1`, `zr=zw=0x5002870000`).
- Causa raiz: `db_dimensions()` solo consultaba `REG_DB_DEPTH_SIZE_XY = 0xA00F` (GFX9), ausente en `AGC_V11_BANK0_REGS`; la sonda temporal `[SONDA_DB_REGS]` (`p24_b1_sonda_run.log`) confirmo que PS5 Oberon escribe `0x086f0eff` (`3840x2160`) en `0xA007` (`0xA00D=0x08700f00`, `0xA013/0xA015=0x50048500`).
- Solucion: agregada constante `REG_DB_DEPTH_SIZE_XY_OBERON = 0xA007`; `db_dimensions()` lee `0xA007` primero (saltando valor `0`, default V11) con fallback a `0xA00F` y rango `2..=16384`; `record_draw` aplica guarda `zvalid = (db_z_info & 0x7) != 0 && (db_z_read_base != 0 || db_z_write_base != 0)`. Sonda retirada (`RESIDUAL_HITS=0`).
- Archivos afectados: `rust/hle/src/pm4.rs`.
- Verificacion: test `fase24_oberon_db_depth_size_xy_y_guarda_zvalid` en verde (extremos `2x2` y `16384x16384`, casos aislados fuera de rango, precedencia, fallback `0xA007=0` y guarda `zvalid`); traza acotada `p24_b1_dbverify\trace.jsonl`: `ZVALID_DIMS={(3840, 2160): 1}`, `ZOFF_DIMS={(0, 0): 1}`.

### [BLK-075] Drenado atomico PM4 bajo un unico lock y hallazgos de contra-auditoria FFI

- ID: `BLK-075`
- Fecha: 2026-12-24
- Categoria: FFI / PM4 (`rust/hle/src/pm4.rs`, `rust/ffi/src/lib.rs`, `cpp/main.cpp`)
- Commit: (Fase 24 Bloque 1, sin commitear)
- Sintoma: `cpp/main.cpp` drenaba `dispatches`, `gds_ops` y `draws` en 3 llamadas FFI/locks separados (ventana teorica de torn snapshot entre colas); en la contra-auditoria `@arquitecto` (`ses_d55c54fc5ffexrBDb6XwKXRzeN`) se detecto falta de chequeo de overflow / `isize::MAX` en `disp_*_stride`, `has_more` implicito via `cutoff != u64::MAX`, offsets SH GFX6/7 en los tests nuevos y sobrescritura manual de `pm4.last_drained_draw_seq = 2`.
- Causa raiz: ausencia de un punto de entrada FFI unificado con corte causal `cutoff_op_seq` bajo `dispatcher.lock()`, y ausencia de validacion `checked_mul` previa a `ptr::add` en snapshots de dispatch.
- Solucion: implementados `Pm4BatchCutoff` / `compute_drain_batch_cutoff()` (con `has_more` explicito) en `pm4.rs`, `map_pm4_gds_op` / `YoteiPm4DrainBatchBuffers` / `YoteiPm4DrainBatchResult` / `yotei_runtime_pm4_drain_batch` (con guarda `checked_mul` y techo `<= isize::MAX`) en `lib.rs` manteniendo las 4 funciones FFI heredadas, e integracion unica en `cpp/main.cpp` (`128/256/128`, `pm4_batch_has_more`, `last_pm4_dma_total` actualizado solo si `!has_more`). Tests corregidos con `REG_SPI_SHADER_PGM_LO_{VS,PS} - PM4_SH_REG_BASE` y `assert_eq!(pm4.last_drained_draw_seq, 2)`.
- Archivos afectados: `rust/hle/src/pm4.rs`, `rust/ffi/src/lib.rs`, `cpp/main.cpp`.
- Verificacion: `cargo test --workspace` `112/112` (`9+60+16+27`, `0` warnings); Debug `--run` (`Validation: ON`, `SMOKE TEST OK`, `EXIT=0`); Debug Gate 4 (`frames=703`, `undrained_drops=(0,0,0)`, `snap_miss=(0,0)`, `cap_drops=(0,0)`, `validation_msgs=0`); Release build (`0` warnings) y Release 45 s (`frames=4750`, `cb0_blits=2473`, `undrained_drops=(0,0,0)`, `snap_miss=(0,0)`, `cap_drops=(0,0)`, `validation_msgs=0`; alerta abierta `WASAPI drops=13152` a vigilar en Release 120 s).

### [BLK-076] Saturacion blanca uniforme `~0.998` en `CB0` por aliasing `T#` y clear parcial en `res_changed`

- ID: `BLK-076`
- Fecha: 2026-12-24
- Categoria: Vulkan 1.3 (`cpp/gpu-vk/vk_swapchain.{hpp,cpp}`, `cpp/main.cpp`)
- Commit: (Fase 24 Bloque 2, sin commitear)
- Sintoma: `phase21_cb0_capture.png` quedaba saturada en blanco uniforme (`unique_rgb=1`, `dom_rgb=(255,255,255)`, `min_lin=0.997559`, `max_lin=0.999023`) por filtracion de `G=65024` hacia el bloom (`DRAW#19`, `PS=0x8000415e00`).
- Causa raiz: `bind_sampled_tex_slots` ignoraba el tamaño solicitado `T#` (`960x540`) al blitear superficies `1920x1080` y omitia `(src_w, src_h)` en la llave de cache `rdna2_tex_cached_*`; post-dispatch `UAV2D` fijaba `active_w/h` al tamaño total de la superficie; y `LOAD_OP_CLEAR` solo limpiaba `renderArea` (`960x540`) al cambiar resolucion.
- Solucion: agregados `req_w`/`req_h` en `TexSlotBind` (clamped a `1920x1080` con `use_exact_srt`) y `rdna2_tex_cached_src_{w,h}_` (invalidados en reset, upload, clear y retiro); recorte de `blit_r.srcOffsets[1]` y llave de cache por `(src_w, src_h)`; acotado `uav->active_w/h` con `d.uav_widths/heights[u]`; y clear de imagen completa via `vkCmdClearColorImage` con barreras `synchronization2` y `LOAD_OP_LOAD` cuando `res_changed`.
- Archivos afectados: `cpp/gpu-vk/vk_swapchain.hpp`, `cpp/gpu-vk/vk_swapchain.cpp`, `cpp/main.cpp`.
- Verificacion: Release 120 s sin traza (`p24_b2_rel_notrace_120.log`): `EXIT=0`, `frames=11795`, `undrained_drops=(0,0,0)`, `snap_miss=(0,0)`, `cap_drops=(0,0)`, `validation_msgs=0`; `phase21_cb0_capture.png` (`sha1=5796dd10d28d` vs `67b7bf8031f7`) pasa de `unique_rgb=1` (`~0.998`) a `unique_rgb=3`, `dom_rgb=(2,2,2)`, `non_dominant=96851 [4.67067%]`, `min_lin=-0.000691891`, `max_lin=0.000531197`.

### [BLK-077] Opcodes RDNA2 reales faltantes o ignorados (`MIMG 0x37/0x4f/0x24/0x1f`, `DS 0xdf`) en `LIFTER_ABI_VERSION=23`

- ID: `BLK-077`
- Fecha: 2026-12-24
- Categoria: `shader-lifter` (`ABI v23`, `rust/shader-lifter/src/{rdna2_decode,ir,spirv_emit,cache_key,lib}.rs`)
- Commit: (Fase 24 Bloque 2, sin commitear)
- Sintoma: shaders reales de post-procesado y compute (`PS_3ea900`, `PS_3df400`, `CS_3d0000`, `CS_3f5300`, `CS_3ed300`, `CS_3edb00`) contenian opcodes `MIMG` y `DS` sin soporte exacto o ignorados en `LIFTER_ABI_VERSION=22`.
- Causa raiz: `rdna2_decode.rs` / `ir.rs` no modelaban `MIMG 0x37` (`IMAGE_SAMPLE_LZ_O`, offset `int6` en `vaddr[0]`), `0x24` (`IMAGE_SAMPLE_L`, LOD explicito), `0x4f` (`IMAGE_GATHER4_C_LZ`, `zcompare` en `vaddr[0]` y `(u, v)` en `(vaddr_y, vaddr_z)`), `0x1f` (`IMAGE_ATOMIC_FMAX`) ni `DS 0xdf` (`DS_WRITE_B128`, 4 dwords consecutivos).
- Solucion: agregados los variantes `MimgOp::{SampleL, SampleLzO, Gather4CLz, AtomicFmax}`, `IrOp::SampleTex2DLodComp` (`OpImageSampleExplicitLod`), lowering de `DS 0xdf` a 4 `LdsWriteU32`, bump `LIFTER_ABI_VERSION` `22 -> 23` (`abi=0x82a3d523e1a7acc0`) y 2 tests unitarios validados con `spirv-val.exe --target-env vulkan1.3`.
- Archivos afectados: `rust/shader-lifter/src/{rdna2_decode,ir,spirv_emit,cache_key,lib}.rs`.
- Verificacion: `cargo test --workspace` `114/114` (`9+60+16+29`, `0` warnings); Debug Gates 1..4 con `Validation: ON` y `validation_msgs=0` (Gate 4 caliente `YVKC hit: 3834312 bytes`, `frames=714`, `guest_pipes=24/24+cs=87/87`, `undrained_drops=(0,0,0)`); Release build `0` warnings y Release 120 s sin traza `EXIT=0` (`guest_pipes=24/24+cs=95/95`, `validation_msgs=0`).

### [BLK-078] Layout PS5 erroneo en `libScePad` (`ScePadData` y `ScePadControllerInformation`)

- ID: `BLK-078`
- Fecha: 2026-12-24
- Categoria: `libScePad` ABI PS5 (`rust/hle/src/subsystems.rs`)
- Commit: (Fase 25, sin commitear)
- Sintoma: `CJoy::UpdatePad` (`eboot.bin @ 0x15a40a0..0x15a4b30`) veia el DualSense siempre desconectado y no consultaba `scePadGetControllerInformation`.
- Causa raiz: `write_sce_pad_data` escribia `connected`/`timestamp`/`connectedCount` en `+0x40/+0x48/+0x50` en lugar de `+0x4C/+0x50/+0x68`, y `hle_pad_get_controller_info` usaba `u32` en `+0x04/+0x08` y `connected=1` en `+0x0C` en lugar de `u16` `resolution.{x,y}` en `+0x04/+0x06`, `deadZone{Left,Right}` en `+0x08/+0x09`, `connectionType` en `+0x0A` y `connectedCount` en `+0x0B` (sin guarda `ensure_guest_range_writable`).
- Solucion: corregidos los offsets de ambos layouts PS5 en `write_sce_pad_data` y `hle_pad_get_controller_info` (con guarda de escritura de 64 bytes), actualizado `pad_shared_state_updates_and_writes_sce_pad_data` y anadido el test `pad_controller_info_uses_ps5_layout`.
- Archivos afectados: `rust/hle/src/subsystems.rs`.
- Verificacion: `cargo test --workspace` `117/117` (`0` warnings); Release 35 s (`p25d_rel_35.log`) y Release 50 s (`p25e_rel_50.log`): `EXIT=0`, `Fallbacks=0`, NIDs unicos `260 -> 261`, `validation_msgs=0`.

### [BLK-079] Desbloqueo de `CSwReqWarp` (`TLS-GS`, fixes HLE/PM4/AudioOut2, `copy_readable_code_bytes` y guardia anti-UAF)

- ID: `BLK-079`
- Fecha: 2026-12-25
- Categoria: ABI/TLS/HLE (`cpp/abi-sys/`, `rust/hle/`)
- Commit: (Fase 25, sin commitear)
- Sintoma: el arranque quedaba frenado en `CSwReqWarp` (`pending=Some(1)`) por miles de excepciones VEH de `mov rax, fs:[0]`, bloqueos en HLE (`stat`, `SceProcParam`/`SceLibcParam`, `PlayGo`, `SaveDataDialog`, `NpUniversalDataSystem`, `AudioOut2`), lecturas en borde de pagina de instrucciones y riesgo de UAF al destruir `VehGuard`/`TlsContext` con hilos sin unir.
- Causa raiz: emulacion por excepcion de cada acceso `fs:[0]` en el camino caliente de workers, layouts/stubs PS5 incompletos en HLE, drenado/cola PM4 acotados, y destruccion de estado compartido cuando `unjoined > 0`.
- Solucion:
  - Parcheo en RAM `patch_fs_zero_loads` (`mov rax, fs:[0]` -> `gs:[TEB+TLS]`), `copy_readable_code_bytes` seguro en bordes de pagina y guardia anti-UAF al cerrar cuando `unjoined > 0`.
  - Fixes HLE de Fase 25: `write_orbis_stat`, `SceProcParam`/`SceLibcParam` + `libc.prx` `DT_INIT` + `hle_fread` EOF, `SceLibcHeapTraceInfo`, `hle_playgo_get_chunk_id`, `OQ-dzhlnM28`, `hle_batch_map` cap `65_536`, `libSceSaveDataDialog.native`, 4 stubs `libSceNpUniversalDataSystem`, `AudioOut2` FIFO pacing, `try_fast_path_agc`, `GuestRangeCache` RW y pools PM4 `VecDeque` (`4096`/`16384`).
- Archivos afectados: `cpp/abi-sys/{veh_guard,tls_context,abi_trampoline,guest_threads,phase4_probes}.{hpp,cpp}`, `rust/hle/src/{subsystems,kernel,libc,libc_internal,guest_heap,vfs,agc,agc_driver,audio_out2,pm4,dispatcher,lib}.rs`, `rust/ffi/src/lib.rs`.
- Verificacion: `p25z11_rel_120_a.log`, `p25z11_rel_120_c.log` y `p25z11_rel_120_d.log` cruzaron `pending=Some(0)` y `VFS unique=6413..6424` con `veh_fs=0`, `unjoined=0` y sonido real del menu.

### [BLK-080] Corrupcion de pila/heap `0xC0000409`/`0xC0000374` por OOB en `LibAtrac9` y punteros HLE sin validar

- ID: `BLK-080`
- Fecha: 2026-12-25
- Categoria: Audio `LibAtrac9` + HLE (`third_party/libatrac9/`, `cpp/audio/atrac9_host_decoder.{hpp,cpp}`, `rust/hle/src/{subsystems,kernel,libc}.rs`)
- Commit: (Fase 25, sin commitear)
- Sintoma: tras cruzar `CSwReqWarp` y abrir streams de audio del menu (`VFS unique >= 6349`), el proceso crasheaba intermitentemente con `0xC0000409` (`STATUS_STACK_BUFFER_OVERRUN`) o `0xC0000374` (`STATUS_HEAP_CORRUPTION` en `ntdll.dll`).
- Causa raiz: confirmado via `@arquitecto` (`ses_d52a55161ffeHA2fZAuToX0vio`) sobre `yotei_vk.exe.27256.dmp`: con superframes corruptos o `QU=12`, `BexGroupInfo[QU - 13]` leia fuera de limites y seleccionaba `BexMode=1`, escribiendo 80 bytes sobre `double scales[6]` en `ApplyBandExtensionChannel`; ademas `LibAtrac9` carecia de limites en `bit_reader`, `CreateGradient` (`Gradient[31]`), tablas Huffman y `scale_factors`, y varias funciones HLE escribian a punteros invitados sin validar rango.
- Solucion:
  - Vendored `LibAtrac9` (MIT, 28 archivos + `LICENSE`) en `third_party/libatrac9/` y sustituido `FetchContent` en `CMakeLists.txt`.
  - Endurecidos `bit_reader.{h,c}` (`InitBitReaderCxtBounded`), `decoder.{h,c}` (`DecodeBounded`), `decinit.c`, `bit_allocation.c`, `quantization.c`, `huffCodes.c`, `scale_factors.c`, `unpack.c` y `band_extension.c` (`double scales[MAX_QUANT_UNITS]`).
  - En `cpp/audio/atrac9_host_decoder.{hpp,cpp}`: `scratch_in_buf` con +16 B de padding cero, `DecodeBounded` comprobando `bytes_used <= rem`, `std::calloc`/`std::free` y `reset_at9_dynamic_state` tras `!sf_ok`.
  - Endurecidas con `ensure_guest_range_writable`/`ensure_guest_range_readable` las rutas de escritura/lectura invitadas en `subsystems.rs`, `kernel.rs` y `libc.rs`.
- Archivos afectados: `third_party/libatrac9/`, `CMakeLists.txt`, `cpp/audio/atrac9_host_decoder.{hpp,cpp}`, `rust/hle/src/{subsystems,kernel,libc}.rs`.
- Verificacion: 0 apariciones de `0xC0000409` y `0xC0000374` en 6 corridas Release consecutivas de 120 s (`p25z11_rel_120_{a,b,c,d}.log` y `p25_final_rel_120{,_b}.log`), con `at9_sf_ok` hasta `110909`, `WASAPI drops=0` y audio real del menu.

### [BLK-081] Carrera concurrente en `demand-commit` (`JobWorker9` `0xC0000005`) y `unmap_range` parcial

- ID: `BLK-081`
- Fecha: 2026-12-25
- Categoria: Memoria virtual / VEH (`cpp/abi-sys/veh_guard.{hpp,cpp}`, `cpp/abi-sys/phase4_probes.cpp`, `rust/hle/src/{guest_heap,kernel}.rs`)
- Commit: (Fase 25, sin commitear)
- Sintoma: en `p25z11_rel_120_b.log`, `JobWorker9` sufrio `FAULT(0xC0000005)` escribiendo en `0x50096c0290` (`caller=0xbde4cd`, `vmovdqa [rdi], xmm0`), dejando al hilo principal en spin-wait en `flips=470`.
- Causa raiz: diagnosticado via `@arquitecto` (`ses_d5275651cffeMJv1eN24OjXpG9`): multiples `JobWorker` compiten sobre la misma pagina en `0x50_xxxx_xxxx`, y el anillo `g_recent_demand_commits` (`kCap=32`) rechazaba paginas ya `MEM_COMMIT | PAGE_READWRITE` por desplazamiento de chunk, commits concurrentes en Rust o eviccion; en paralelo `hle_batch_map(op==1)` y `hle_munmap` ignoraban `length` llamando `free()` con `MEM_RELEASE` sobre reservas enteras.
- Solucion:
  - Eliminado `g_recent_demand_commits` en `cpp/abi-sys/veh_guard.cpp`; validacion directa de `MEM_COMMIT | MEM_PRIVATE` (sin `PAGE_GUARD` y con permisos compatibles) protegida por limite `thread_local` de 1 reintento por `(rip, fault_addr)` y mascara `& 0xFF` en `AllocationProtect`.
  - Anadida telemetria forense permanente del `MEMORY_BASIC_INFORMATION` y `GetLastError` en `VehFaultReport` y en el reporte de `phase4_probes.cpp`.
  - Implementados `unregister_guest_rw_only` y `GuestAllocator::unmap_range` en `rust/hle/src/guest_heap.rs` (usando `MEM_DECOMMIT` en desmapeos parciales y `MEM_RELEASE` solo en desmapeo completo), conectados a `hle_batch_map` y `hle_munmap` en `rust/hle/src/kernel.rs`, con test unitario `unmap_range_parcial_preserva_paginas_vecinas_y_recommit`.
- Archivos afectados: `cpp/abi-sys/veh_guard.{hpp,cpp}`, `cpp/abi-sys/phase4_probes.cpp`, `rust/hle/src/guest_heap.rs`, `rust/hle/src/kernel.rs`.
- Verificacion: `cargo test --workspace` `125/125` (`0` warnings); 0 fallos en `JobWorker1..10` en todas las corridas posteriores (`p25_gate_rel_120.log`, `p25_final_rel_120.log`, `p25_final_rel_120_b.log`).

### [BLK-082] Aborto de `ScreamWorker1` por `int 0x41` (`SCE_BREAK`) provocando cascada `int 0x42` en NCA

- ID: `BLK-082`
- Fecha: 2026-12-25
- Categoria: VEH PS5 retail (`cpp/abi-sys/veh_guard.{hpp,cpp}`, `cpp/abi-sys/phase4_probes.cpp`)
- Commit: (Fase 25, sin commitear)
- Sintoma: en `p25_gate_rel_120.log` la ejecucion corto a los 100 s con `ScreamWorker1` detenido en `0x26f799` (`cd 41`, `addr=0xffffffffffffffff`) y el hilo principal detenido en `0x33b8e2` (`b0 f6 cd 42 c3`, `RAX=0x594f5445495f47f6`).
- Causa raiz: confirmado via `@arquitecto` (`ses_d52610261ffegjDU3WIJwd0uVf`): `0x26f799` es un assert de `curve.cpp` (`int 0x41` / `__builtin_debugtrap` seguido de `jmp 0x26f713`) que en PS5 retail sin debugger continua en `RIP + 2`; al matarlo `VehGuard` en `t ≈ 72 s`, `snd_SynthTick` dejo de drenar `s_clientBatchInfo[1].batch` (`0x4432c90`) hasta provocar el overflow fatal `int 0x42` en el hilo principal 28 s despues.
- Solucion:
  - Interceptado exclusivamente `int 0x41` (`cd 41`) en `VehGuard::vectored_handler` cuando `access_type == 0`, `fault_addr == ~0ULL` y `RIP` pertenece a `guest_code_ranges_` (protegido por `std::shared_mutex`), avanzando `RIP + 2` con guardia anti-bucle por hilo y contadores `debug_traps_ignored` / `total_debug_traps_ignored_`.
  - `int 0x42` (`cd 42`) y `ud2` (`0f 0b`) se mantienen como `VehStopReason::Fault`.
  - Agregado autotest determinista `INT41/INT42` en `run_phase4_abi_self_tests()` (`phase4_probes.cpp`).
- Archivos afectados: `cpp/abi-sys/veh_guard.{hpp,cpp}`, `cpp/abi-sys/phase4_probes.cpp`.
- Verificacion: `INT41/INT42: int41_noop=OK (ret=42, traps=1) | int42_fault=OK` en Debug `--run` y Release; 2/2 corridas Release finales de 120 s (`p25_final_rel_120.log`, `p25_final_rel_120_b.log`) terminaron con `EXIT=0`, `fallos=0`, `unjoined=0`, `WASAPI drops=0` y `validation_msgs=0`.

### [BLK-083] Contencion VFS/PM4 en intro, falta de audio de menu y `snap_miss.draw` en drenado por lotes

- ID: `BLK-083`
- Fecha: 2026-12-25
- Categoria: VFS / PM4 / FFI / Cache SSD (`rust/hle/src/{vfs,sync,libc,kernel,pm4}.rs`, `rust/ffi/src/lib.rs`, `cpp/main.cpp`, `cpp/gpu-vk/{vk_context,vk_swapchain}.{hpp,cpp}`, `scripts/build.cmd`)
- Commit: (Fase 25, sin commitear)
- Sintoma:
  - La cinematica inicial H.264 presentaba tirones severos (`guest_blits=122..164` en 120 s) y saltaba a pantalla negra.
  - En las ultimas corridas pre-fix (`p25_final_rel_120{,_b}.log`) no se reproducia el audio del menu (`VFS unique=3779..4656`, `AudioOut2 nonzero=3067`, `WASAPI underruns=7..66`).
  - Tras el primer lote de fixes (`p25_fix_rel_120_b.log`) la intro recupero fluidez (`guest_blits=2907`), pero surgio una regresion `snap_miss=(disp=0,draw=221218)`.
- Causa raiz:
  - Confirmado via `@arquitecto` (`ses_d523a1948ffe72Nq1mc1UoWjmn`): `H:` es un HDD SMR 5400 RPM (`ST2000LM007-1R8174`) donde `pipelines.vkcache` competia con las lecturas del juego; la contencion global de VFS sobre `Mutex<HleDispatcher>` serializaba operaciones bloqueantes de I/O con audio/PM4; el drenado/compilacion PM4 seguia corriendo mientras `has_valid_video_rgba == true`; y la asimetria 4:1 en `compute_drain_batch_cutoff` sin frontera `min_live_op_seq` provocaba starvation.
  - Regresion intermedia `snap_miss.draw=221218`: `yotei_runtime_pm4_drain_batch` copiaba snapshots de dispatch bajo lock (`snap_miss.disp=0`), pero los draws llamaban a `yotei_runtime_pm4_copy_draw_snapshots_batch` despues de soltar el lock y compilar shaders, permitiendo que el ring de 4096 slots (`Pm4DrawSnapPool`) se sobrescribiera; ademas `drain_batch` no omitia eventos con `op_seq < min_live_op_seq`.
- Solucion:
  - Cache de runtime (`pipelines.vkcache`) migrada al SSD `G:\Ghost of Yotei` (`local_config.toml` y `scripts/build.cmd`); `vmaFlushAllocation` acotado al rango ocupado alineado a `non_coherent_atom_size_` en `cpp/gpu-vk/vk_swapchain.cpp`.
  - Refactor split-lock de VFS (`VfsShared`, `VfsPathTracker`, cache de metadatos solo lectura, `AprRegistry`, `Vfs*Job`) en `rust/hle/src/{vfs,sync,libc,kernel}.rs`, eliminando `aio_complete_read` muerto y corrigiendo `SCE_KERNEL_ERROR_ENOENT`.
  - Anadidos `min_live_op_seq` y `advance_all_drained_to_latest()` en `rust/hle/src/pm4.rs`, `yotei_runtime_pm4_advance_all_drained` en `rust/ffi/src/lib.rs`, skip de PM4 durante `has_valid_video_rgba && !has_valid_guest_rgba` y throttle `pm4_has_more_streak` en `cpp/main.cpp`.
  - Implementado `Pm4Tracker::copy_draw_snapshot_all` (`rust/hle/src/pm4.rs`), integrando la copia de `srt`, `primary_v`, `vs_v[0..4]` e `index_buf` dentro de `yotei_runtime_pm4_drain_batch` bajo el mismo `Mutex<HleDispatcher>` y filtrando `op_seq < pm4.min_live_op_seq` (eliminando `yotei_runtime_pm4_copy_draw_snapshots_batch` en `rust/ffi/src/lib.rs` y el segundo lock en `cpp/main.cpp`).
- Archivos afectados: `rust/hle/src/{vfs,sync,libc,kernel,pm4}.rs`, `rust/ffi/src/lib.rs`, `cpp/main.cpp`, `cpp/gpu-vk/vk_context.{hpp,cpp}`, `cpp/gpu-vk/vk_swapchain.cpp`, `scripts/build.cmd`.
- Verificacion:
  - `cargo test --workspace`: `126/126` (`9+71+16+30`), `0` fallos, `0` warnings.
  - Debug Gates 1..4 con `VK_LOADER_LAYERS_DISABLE=~implicit~` y `YOTEI_CACHE_DIR=G:\Ghost of Yotei`: `EXIT=0`, `Validation: ON`, `validation_msgs=0`, `snap_miss=(disp=0,draw=0)`.
  - Release 120 s (`p25_fix2_rel_120.log`, `122.8 s`, `EXIT=0`): `guest_blits=3040`, `VFS opens_ok=14913 unique=6418` (`6.41 GB`), `AudioOut2 nonzero=17361` (`at9_sf_ok=89707`, `rms=0.004`), `WASAPI drops=0 underruns=2`, `snap_miss=(disp=0,draw=0)`, `fallos=0`, `unjoined=0`, `int41_traps=0`, `validation_msgs=0`.

### [BLK-084] Saturacion `cb0_surfaces=256/256`, secuestro de `last_cb0_rendered_va_` y asimetria de captura `CB0`

- ID: `BLK-084`
- Fecha: 2026-12-25
- Categoria: Vulkan 1.3 (`cpp/gpu-vk/vk_swapchain.{hpp,cpp}`, `cpp/main.cpp`)
- Commit: (Fase 26 B1, sin commitear)
- Sintoma:
  - En el menu vivo se creaban `420` superficies unicas (`389` activas en `frame>=5100`), saturando el techo de `256` en `cb0_surface_cache_`.
  - Al alternar los buffers presentables de `libSceVideoOut` (`0x5005160000` <-> `0x5007190000`), el render target HDR intermedio `0x5000860000` (`draw_count=10471`) secuestraba `last_cb0_rendered_va_`, y `capture_last_cb0_to_png()` capturaba `0x5000860000` en vez del buffer presentado por Ruta 1B.
- Causa raiz:
  - Verificado via `@arquitecto` (`ses_d510e54f1ffeHiBCLE338HcOqB`, `ses_d50b06db8ffePCxgbon5Rj6Qsn` y `ses_d50939c4cffesfyXRXw6UqeDb6`): `cb0_surface_cache_` no tenia eviccion LRU ni holgura suficiente para >256 superficies; `cur_is_pref` solo comprobaba el `preferred_cb0_va` del frame actual; y `capture_last_cb0_to_png()` ignoraba `active_preferred_cb0_va_` y las guardas de superficie 2D valida.
- Solucion:
  - Subido `kMaxCb0Surfaces` a `512` (junto a `kMaxRdna2SlotsPerFrame=512` y `kRdna2IndirectSlots=512`) e implementado `evict_one_lru_cb0_surface()` con retiro diferido (`frame_counter_ + kMaxFramesInFlight + 1`) protegiendo `last_cb0_rendered_va_`, `active_preferred_cb0_va_`, `known_videoout_vas_[8]` y `last_used_frame >= frame_counter_`.
  - Alineadas Ruta 1B y `capture_last_cb0_to_png()` comprobando `!is_3d && (initialized || gpu_written) && current_layout != VK_IMAGE_LAYOUT_UNDEFINED`, registrando `va=0x...` en el log y limpiando el estado tambien en `ctx_ == nullptr` de `destroy_cb0_surfaces()`.
  - Optimizado `COPY_GDS_TO_MEM` multi-slot (`<= 1024 B`, `VkBufferCopy[65]`) omitiendo `vkCmdUpdateBuffer` en slots sobrescritos completos y consolidando la barrera antes de `vkCmdCopyBuffer`.
- Archivos afectados: `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`, `cpp/main.cpp`.
- Verificacion:
  - Debug `--boot-window-smoke` (`p26_final_window_smoke.log`): `Validation: ON`, `validation_msgs=0`, `EXIT=0`.
  - Release 120 s (`p26_final_rel_120s.log`) y 160 s menu vivo (`p26_final_rel_menu_160s.log`): `cb0_surfaces=489/512` y `449/512` sin saturacion, captura alineada a `va=0x5005160000` (`libSceVideoOut`), `snap_miss=(0,0)`, `cap_drops=(0,0)`, `WASAPI drops=0`.

### [BLK-085] Opcodes RDNA2 reales faltantes (`ABI v25`), perdida de acarreo byte->dword y `glc` en `MUBUF AtomicAdd`

- ID: `BLK-085`
- Fecha: 2026-12-25
- Categoria: Shader Lifter RDNA2 (`rust/shader-lifter/src/{rdna2_decode,ir,spirv_emit,cache_key,lib}.rs`)
- Commit: (Fase 26 B1, sin commitear)
- Sintoma:
  - Shaders vivos del menu (`cs_3b2200`, `cs_383f00`, `cs_1dfb00`, `cs_308900`, `cs_35c900`, `cs_36ed00`, `vs_0x8001a4ae00`) empleaban opcodes no cubiertos (`MUBUF 0..7/8..11/0x32`, `MIMG 0x22`/`0x2F`, `DS 0xB0`/`0xB1`).
  - La auditoria `@arquitecto` (`ses_d50939c4cffesfyXRXw6UqeDb6`) detecto ademas 4 bordes en el primer borrador: truncado a 1 dword de `LoadFormatXy/Xyz/Xyzw` en Vertex, perdida de acarreo byte->dword en `sub_load`/`soffset`, sobrescritura incondicional de `vdata` en `AtomicAdd` ignorando `glc`, salto de 4 dwords en `SampleD` 1D y linealizacion 2D incompleta en `DS 0xB0/0xB1` para 3D.
- Causa raiz:
  - El decodificador no exponia `glc`, `soffset`, `offen` ni `idxen` completos en `DecodedKind::Mubuf`, `resolve_compute_idx` dividia cada termino de bytes por separado antes de sumarlos, y `DS addtid` solo contemplaba `LocalInvocationId.x`.
- Solucion:
  - Subido `LIFTER_ABI_VERSION` a `25`, implementado `MUBUF` `LoadFormatX..Xyzw` (1..4 dwords en todas las etapas), `StoreFormatX..Xyzw`, `LoadUbyte`/`Sbyte`/`Ushort`/`Sshort` con suma unificada de bytes en `resolve_compute_addr`, `AtomicAdd` (`OpAtomicIAdd` en `spirv_emit.rs`) escribiendo `vdata` solo con `glc == true`, `MIMG SampleD` (`dim 0|4 -> 2`, `dim 2 -> 6`, resto `4`) y `SampleCLz`, y `DS 0xB0`/`0xB1` con linealizacion 1D/2D/3D.
- Archivos afectados: `rust/shader-lifter/src/{rdna2_decode,ir,spirv_emit,cache_key,lib}.rs`.
- Verificacion:
  - `cargo test --workspace`: `127/127` ok (`31` tests en `shader-lifter`, incluido `p26_mubuf_fmt_atomic_mimg_sd_sclz_ds_addtid_validate` validado con `spirv-val.exe --target-env vulkan1.3`), 0 warnings.

### [BLK-086] Herencia espuria de `ps_srt_ptr` en `UI_DRAW` y aislamiento del productor real de `ind_miss`

- ID: `BLK-086`
- Fecha: 2026-12-25
- Categoria: PM4 HLE / Diagnostico GPU (`rust/hle/src/pm4.rs`, `cpp/main.cpp`)
- Commit: (Fase 26 B1, sin commitear)
- Sintoma:
  - En `UI_DRAW` (`vs=0x8001a4ae00`, `ps=0x8001a4dd00`/`9a00`), `ps_ud` portaba descriptores inline (`T#`, `S#`, `V#` CBV en `ps_ud[12..15]`) sin `ps_srt_ptr`, pero `pm4.rs` heredaba `last_ps_srt_ptr` o caia a `&vs_ud` al existir `vs_srt_ptr != 0`.
  - Los compute de iluminacion/composicion (`cs_80003b2200`, `cs_800035c900`, `cs_8000321e00`) continuaban cayendo en `ind_miss` (`ind_resolved=-1`, `raw_grid=[0,0,0]`).
- Causa raiz:
  - Confirmado por traza y auditoria `@arquitecto` (`ses_d50b06db8ffePCxgbon5Rj6Qsn`, `ses_d50939c4cffesfyXRXw6UqeDb6`): en `pm4.rs:4469-4479`, `vs_srt_ptr == 0` era falso para `UI_DRAW`, impidiendo capturar `ps_ud` inline; ademas, la sonda dinamica sobre `target_page` demostro 0 hits de `DMA_DATA`/`WRITE_DATA` y hits directos de `cs_80003aa400`/`cs_80003a5600` escribiendo el rango indirecto en un `V#` SSBO (`0x200962ab60+79x48`), no por `COPY_GDS_TO_MEM`.
- Solucion:
  - Corregida la herencia de `ps_srt_ptr` (`pm4.rs:4273-4279`) y el selector `ps_has_inline_desc` en `draw_srt_ptr`/`draw_srt_ud` (`pm4.rs:4468-4484`) para preservar los descriptores inline del PS sin sobrescribirlos con `vs_srt_ptr`.
  - Anadido drenaje de cursores PM4 al finalizar video (`cpp/main.cpp`) y ampliados `gpu_written_surfaces < 1024` y `MAX_GDS_OPS = 8192`.
  - Documentada la frontera raiz para Fase 26 Bloque 2 (persistencia GPU de SSBO `V#` por VA hacia `rdna2_indirect_buffer_` y soporte multi-`V#` / fetch-table en VS).
- Archivos afectados: `rust/hle/src/pm4.rs`, `cpp/main.cpp`.
- Verificacion:
  - `cargo test --workspace`: `127/127` ok, 0 warnings; Debug Gates 1..4 `EXIT=0` con `Validation: ON` y `validation_msgs=0`; Release 160 s menu vivo (`p26_final_rel_menu_160s.log`): `EXIT=0`, `fallos=0`, `unjoined=0`, `snap_miss=(0,0)`, `WASAPI drops=0`.

### [BLK-087] Hang en arranque Release por capas Vulkan implicitas y orden de pacing en `hle_agc_set_flip`

- ID: `BLK-087`
- Fecha: 2026-12-26
- Categoria: Vulkan WSI / Pacing HLE (`rust/hle/src/agc.rs`, `cpp/main.cpp`)
- Commit: (Fase 26 B2, sin commitear)
- Sintoma:
  - Las corridas Release sin `VK_LOADER_LAYERS_DISABLE=~implicit~` quedaban colgadas en el arranque antes de presentar frames en ventana.
- Causa raiz:
  - Confirmado via `@arquitecto` (`ses_d4d91bb67ffedOBNy2N320Re8d`): el host mantiene activas las capas implicitas `VK_LAYER_RTSS` (`RTSS.exe`/`MSIAfterburner.exe`) y `VK_LAYER_OBS_HOOK` (enlazado a `BLK-006`). Adicionalmente, `maybe_schedule_vsync_pacing` se ejecutaba antes de `emit_pm4_or_expand` en `hle_agc_set_flip` sin comprobar `state.pending_blocking_op.is_none()`.
- Solucion:
  - Exigido `VK_LOADER_LAYERS_DISABLE=~implicit~` tambien en corridas Release.
  - Movido `maybe_schedule_vsync_pacing` despues de `emit_pm4_or_expand` bajo guarda `state.pending_blocking_op.is_none()` en `rust/hle/src/agc.rs`.
  - Anadido `std::cout.flush()` en hitos de arranque de `cpp/main.cpp` para trazabilidad inmediata.
- Archivos afectados: `rust/hle/src/agc.rs`, `cpp/main.cpp`.
- Verificacion:
  - Corrida Release 25 s (`p26_b2_rel_probeA_25s.log`) con `VK_LOADER_LAYERS_DISABLE=~implicit~`: `EXIT=0`, `3032` frames, `flips=466`, `WASAPI drops=0`, `ssbo_cache=(bufs=219, mem_ops=73)`.

### [BLK-088] Hang `[LIVE-CB0]` por `DISPATCH_INDIRECT` sin sanitizar, esperas `UINT64_MAX`, LRU SSBO y `AtomicInc`/`Dec` (`ABI v27`)

- ID: `BLK-088`
- Fecha: 2026-12-26
- Categoria: Vulkan 1.3 / Shader Lifter (`cpp/gpu-vk/vk_swapchain.{hpp,cpp}`, `rust/shader-lifter/src/{spirv_emit,cache_key,lib}.rs`)
- Commit: (Fase 26 B2, sin commitear)
- Sintoma:
  - Durante la corrida Release de 160 s (`PID 21124`, titulo `[LIVE-CB0] | VK: 3044`), la ventana dejaba de responder (`TID 10024` en `Wait/UserRequest` mientras 3 hilos invitados seguian en `Running`).
- Causa raiz:
  - Diagnosticado via `@arquitecto` (`ses_d4d855835ffexIcUAWMtpCHJRb`): cuatro vectores concurrentes podian provocar TDR o deadlock de presentacion:
    - `vkCmdDispatchIndirect` consumia buffers GPU sin acotar `(x, y, z)` ni producto total de workgroups, y `MEM_FILL` con valor distinto de cero podia alimentar un indirecto.
    - `vkWaitForFences` y `vkAcquireNextImageKHR` bloqueaban con `UINT64_MAX` sin bombear eventos Win32.
    - `evict_one_lru_ssbo_buffer` carecia de guarda `last_used_frame >= frame_counter_` y usaba retiro insuficiente; el techo de `ssbo_buffer_cache_` quedaba corto.
    - `SsboAtomicOp::Inc`/`Dec` en `spirv_emit.rs` usaban opcodes sin cota garantizada de reintentos.
- Solucion:
  - Implementado micro-compute sanitizador GPU `kIndirectSanitizeSpv` (`1004` palabras, `ind_san.comp`, `GLSLANG=0`, `SPIRVVAL=0`, `DIFF_COUNT=0`) que acota `(x, y, z)`, `cz <= 64` y producto total `<= 262144` en `ind_san_dst_buffer_` antes de `vkCmdDispatchIndirect`, compartiendo la lambda `barrier_2` dentro de `exec_disp`.
  - Anadido `GpuSsboBuffer::indirect_eligible`: `MEM_FILL` (`op.kind == 5u`) solo lo activa cuando `op.fill_value == 0u`; `COPY_GDS_TO_MEM`, `MEM_WRITE` (`op.kind == 6u`) y `d.ssbo_write_mask` lo activan; `exec_disp` filtra `ssbo_ind` por `indirect_eligible`.
  - Reemplazadas esperas `UINT64_MAX` por `wait_fence_pumped` y `acquire_next_image_pumped` (rodajas de `100 ms` bombeando `window.poll_events()`, timeout forense `5000 ms`, sin resetear fences ni avanzar `current_frame_`).
  - Ampliado `kMaxSsboCacheBuffers = 512`, `kMaxIndSanSetsPerFrame = 512`, guarda `last_used_frame >= frame_counter_` y retiro `frame_counter_ + kMaxFramesInFlight + 1` en `evict_one_lru_ssbo_buffer` y en el path de crecimiento.
  - Reescrito `SsboAtomicOp::Inc`/`Dec` en `rust/shader-lifter/src/spirv_emit.rs` con bucle CAS acotado a `64` iteraciones, subido `LIFTER_ABI_VERSION` a `27` (`abi=0xd4eb575148bd947d`) y eliminadas 2 constantes `OP_ATOMIC_I_INCREMENT`/`OP_ATOMIC_I_DECREMENT` sin uso.
- Archivos afectados: `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`, `rust/shader-lifter/src/{spirv_emit,cache_key,lib}.rs`.
- Verificacion:
  - `cargo test --workspace`: `129/129` ok (`9+72+16+32`, `0` warnings, `spirv-val.exe` en verde).
  - Debug Gates 1..4 con `VK_LOADER_LAYERS_DISABLE=~implicit~`: todos `EXIT=0`, `Validation: ON`, `validation_msgs=0`, `ind_ssbo=12`, `ind_miss=0`, `ssbo_cache=(bufs=31, mem_ops=3)`.
  - Release warmup 45 s (`p26_b2_rel_warm_45s.log`), Release 160 s (`p26_b2_rel_160s.log`) y Release 160 s caliente (`p26_b2_rel_warm160s_final.log`): todos `EXIT=0` por timeout cooperativo sin cuelgues en `[LIVE-CB0]`, `snap_miss=(0,0)`, `WASAPI drops=0`, `fallos=0`, `unjoined=0`.

### [BLK-089] Thrashing de `ssbo_buffer_cache_` y bugs VS A1..A5 (`ABI v29`)

- ID: `BLK-089`
- Fecha: 2026-12-26
- Categoria: Vulkan 1.3 / Shader Lifter / PM4 (`cpp/gpu-vk/vk_swapchain.{hpp,cpp}`, `rust/shader-lifter/src/{ir,cache_key}.rs`, `rust/hle/src/pm4.rs`, `rust/ffi/src/lib.rs`)
- Commit: (Fase 26 B3, sin commitear)
- Sintoma:
  - En Release 160 s caliente ABI v28 (`p26_b3_rel_warm160s_v28_run2.log`), `ssbo_buffer_cache_` saturaba `512/512` con `mem_ops=23669`, `ind_miss=5110` y `WASAPI underruns=21` (`drops=0`).
  - Vertex Shaders con `V#` indirectos (`0x24`/`0x25` y UI) tenian fallos en `vcc` (`s106`/`s107`), `s_buffer_load*` desde SRT, `vs_srt_ptr` y capacidad de `kRdna2IndexBufferBytes` (`256 KiB`).
- Causa raiz:
  - Verificado via `@arquitecto` (`ses_d4aa2e00fffeWRbixPDRTxSZNy`): `V#` read-only de VS creaban entradas en `ssbo_buffer_cache_` expulsando SSBOs indirectos de Compute, marcaban `gpu_written=true` impidiendo re-sync y rellenaban con ceros con `initialized=true` cuando `!can_stage`; ademas `MovB64`/`Sop2` trataban `s106`/`s107` como `Bool`, `Vertex` `is_buffer_load` ignoraba `sbase_tsharp_origin`, `resolve_vs_ssbo_slot` caia a `draw_srt_bytes` con `ud_sgpr==0`, `ir.rs` excluia `ud_sgpr 0..7` y `0x38` se trataba como draw directo.
- Solucion:
  - Aislados `V#` read-only de VS en staging por frame de `16 MiB` (`VK_BUFFER_USAGE_STORAGE_BUFFER_BIT`) salvo hit `gpu_written` en `find_ssbo_containing(va)`, priorizada eviccion `!gpu_written && !indirect_eligible`, guarda `from_compute` en `op.kind==5/6`, sin `initialized=true` en zero-fill con `!can_stage`, eliminada marca incondicional `rdna2_slot_has_custom_ssbo_[fi].fill(true)` y ampliado `kRdna2IndexBufferBytes` a `2 MiB`.
  - Subido `LIFTER_ABI_VERSION` a `29` (`abi=0x6358f3cb5f14f793`): `s106`/`s107` no-bool en `MovB64`/`Sop2`, `Vertex` `s_buffer_load*` indirecto via `binding 7`, `ud_sgpr 0..=36`, prioridad `vs_srt_ptr` en `yotei_runtime_resolve_vs_ssbo_slot`, fallback `sb==0` en `fill_vs_smem_regions` y correlacion `user_data_vs()` / skip `0x38` directo.
- Archivos afectados: `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`, `rust/shader-lifter/src/{ir,cache_key}.rs`, `rust/hle/src/pm4.rs`, `rust/ffi/src/lib.rs`.
- Verificacion:
  - `cargo test --workspace`: `133/133` ok (`0` warnings, `spirv-val.exe` en verde).
  - Debug Gates 1..4 `EXIT=0` (`Validation: ON`, `validation_msgs=0`) y Release build `0` warnings.
  - Release 160 s caliente ABI v29 (`p26_b3_rel_warm160s_v29_run2.log`): `WASAPI underruns=11` (`drops=0`), `ind_miss=1634` (`5110->1634`), `ind_ssbo=9656`, `mem_ops=13994`, `bufs=279/512`, `snap_miss=(0,0)`, `validation_msgs=0`.

### [BLK-090] `CB0` plano (`unique_rgb=1..3`) por `vgpr[5]`, `inline_ud` y CBVs efimeros VS/PS (`ABI v30`)

- ID: `BLK-090`
- Fecha: 2026-12-27
- Categoria: Shader Lifter ABI v30 / PM4 Snapshots (`rust/shader-lifter/src/{ir,cache_key,lib}.rs`, `rust/hle/src/pm4.rs`, `rust/ffi/src/lib.rs`, `cpp/main.cpp`)
- Commit: (Fase 26 B3, sin commitear)
- Sintoma:
  - En `phase21_cb0_capture.png`, los draws UI (`vs=0x8001a4ae00`, `ps=0x8001a4dd00`/`0x8001a49a00`) colapsaban a `unique_rgb=1..3` sin geometria visible en `CB0`.
- Causa raiz:
  - `rust/shader-lifter/src/ir.rs:717` inicializaba `vgpr[0]` y `vgpr[8]` con `VertexIndex` pero dejaba `vgpr[5]` en cero, colapsando vertices cuando `instanced == 0`; en Fragment `inline_ud` requeria `>= 2` dwords.
  - `fill_vs_smem_regions` y `fill_indirect_smem_table_from_snapshot` en `rust/hle/src/pm4.rs` leian en vivo los CBVs efimeros `0x20106cxxxx` al drenar; ademas `capture_draw_snapshot` no saltaba descriptores `T#` de 8 dwords ni priorizaba `sub_ptr` de 64 bits sobre `V#` inline.
- Solucion:
  - Subido `LIFTER_ABI_VERSION` a `30` (`abi=0xde17def6e2faa78c`): inicializado `vgpr[5] = Some(vid)` en prologo Vertex y ajustado `inline_ud >= 2` en Fragment.
  - Capturados al submit en `Pm4DrawSnapPool.extra` los CBVs efimeros de `PS_IND` y `VS_SRT` (`PM4_VS_SRT_SNAP_KEY`), conectados a `fill_vs_smem_regions` y `fill_indirect_smem_table_from_snapshot`; actualizado `capture_draw_snapshot` para saltar `T#` de 8 dwords y priorizar `sub_ptr` de 64 bits sin limpiar `ps_ud` al cambiar `ps_pgm`.
- Archivos afectados: `rust/shader-lifter/src/{ir,cache_key,lib}.rs`, `rust/hle/src/pm4.rs`, `rust/ffi/src/lib.rs`, `cpp/main.cpp`.
- Verificacion:
  - `cargo test --workspace`: `135/135` ok (`0` warnings, `spirv-val.exe` en verde).
  - Release 160 s (`p26_b3_late_frame.log`, `EXIT=0`, `validation_msgs=0`): `CB0` sube a `unique_rgb=286` (`39.5%` no dominante), `WASAPI drops=0`, `underruns=13`, `snap_miss=(0,0)`, `flips=8306`.

### [BLK-091] Texto UI invisible en `vs=0x80003f9700`/`ps=0x80003e2700` (`ABI v31` y snapshot SRT submit-time)

- ID: `BLK-091`
- Fecha: 2026-12-27
- Categoria: Shader Lifter ABI v31 / FFI Snapshot (`rust/shader-lifter/src/{rdna2_decode,ir,spirv_emit,cache_key,lib}.rs`, `rust/ffi/src/lib.rs`, `cpp/main.cpp`)
- Commit: (Fase 26 B3, sin commitear)
- Sintoma:
  - En `phase21_cb0_capture.png`, los draws activos de texto e iconos UI (`vs=0x80003f9700`, `ps=0x80003e2700`, `v=120/1230/6`) no producian quads visibles (`unique_rgb=3`) y en la primera corrida ABI v31 `slots` quedaba vacio (`slots=[]`).
- Causa raiz:
  - Cinco defectos en `rust/shader-lifter/`: opcodes `MUBUF` `0x0E`/`0x0F` y `0x1E`/`0x1F` intercambiados, ausencia de `VOP3 0x16C` (`v_mul_hi_u32`), `VOP1 0x11..0x14` (`v_cvt_f32_ubyte0..3`), `SOP1 0x1F` (`s_getpc_b64`) + `s_addc_u32` y tabla constante PC-relativa `MUBUF` (`+0x230`), `omod` SDWA, y `DPP quad_perm` (`0x00`/`0x55`) colapsando `dFdx(u,v)` a `0`.
  - En `yotei_runtime_resolve_vs_ssbo_slot` (`rust/ffi/src/lib.rs`), para `kind == 1` con `ud_sgpr != 0`, se leia directo RAM viva via `read_guest_vsharp_at` ignorando el snapshot submit-time (`PM4_VS_SRT_SNAP_KEY` / `srt_bytes`), fallando cuando el ring buffer SRT del invitado ya habia sido reciclado antes del drenaje.
- Solucion:
  - Subido `LIFTER_ABI_VERSION` a `31` corrigiendo `MUBUF 14/15/30/31` e implementando `GetpcB64`, `AddcU32`, tabla constante PC-relativa `MUBUF`, `CvtF32Ubyte0..3`, `MulHiU32`, `omod` SDWA y `DPP` hacia `OpDPdx`/`OpDPdy` con test `p26_b3_abi_v31_ui_text_mubuf_x3x4_getpc_mulhi_ubyte_omod_dpp_validate` validado con `spirv-val.exe --target-env vulkan1.3`.
  - Extendido `yotei_runtime_resolve_vs_ssbo_slot` (`rust/ffi/src/lib.rs`) y su llamada (`cpp/main.cpp`) para priorizar `PM4_VS_SRT_SNAP_KEY` (`extra_snap`) y `srt_bytes` cuando coincide el puntero base antes de caer a RAM viva, con test unitario cubriendo SRT vivo en cero.
- Archivos afectados: `rust/shader-lifter/src/{rdna2_decode,ir,spirv_emit,cache_key,lib}.rs`, `rust/ffi/src/lib.rs`, `cpp/main.cpp`.
- Verificacion:
  - `cargo test --workspace`: `136/136` ok (`0` warnings, `spirv-val.exe` en verde).
  - Release 185 s (`p26_b3_abi_v31_snapfix.log`, `EXIT=0`, `validation_msgs=0`): `slots` resueltos en todos los draws de texto (`sz=2240/22960/112, st=28`), `WASAPI drops=0`, `underruns=8`, `snap_miss=(0,0)`, y `phase21_cb0_capture.png` muestra por primera vez el layout completo de texto UI (`unique_rgb=888`, `non_dominant=7.55%`, titulo blanco y cuerpo dorado).

### [BLK-092] Doble submuestreo `256x256` en composicion `CB0` y atlas `T#` UI (muestreo nativo + cache GPU HD)

- ID: `BLK-092`
- Fecha: 2026-12-27
- Categoria: Vulkan 1.3 / PM4 / FFI (`cpp/gpu-vk/vk_swapchain.{hpp,cpp}`, `cpp/main.cpp`, `rust/hle/src/pm4.rs`, `rust/ffi/src/lib.rs`)
- Commit: (Fase 26 B3, sin commitear)
- Sintoma:
  - Tras habilitar los quads de texto e iconos UI (`BLK-091`), los glifos e iconos en `phase21_cb0_capture.png` salian fuertemente pixelados en bloques gruesos.
- Causa raiz:
  - Doble downscale a `256x256`: en GPU (`vk_swapchain.cpp`) el encadenado de `src_cb0` (`0x5000860000`, `1920x1080`) pasaba siempre por blit a `rdna2_tex_images_[t]` de `256x256`, y en CPU (`cpp/main.cpp`) los atlas `T#` de fuentes e iconos (`2048x2048` `R8` SDF y `1024x1024` `BC3`) se decodificaban siempre a `kTSharpW=256`, `kTSharpH=256`.
- Solucion:
  - Implementado muestreo nativo directo de `Cb0Surface::view` en `Set 0` `binding 1` (`VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL`) para lecturas no excluidas de extension completa, con seguimiento `rdna2_slot_has_custom_tex2d_` y transiciones `synchronization2` en todas las rutas de barrera de `Cb0Surface`.
  - Implementada cache GPU persistente `hd_tex_cache_` (`HdTexSurface` `RGBA8` hasta `2048x2048`, max `16` entradas / `128 MiB`, staging perezoso `16 MiB`/frame y retiro diferido `RetiredHdTexSurface`) con hash crudo rapido `Rdna2ImageDesc::quick_raw_hash` (`1024` muestras), FFI `yotei_runtime_hash_srt_bytes_tsharp` y fast-paths 1:1 `R8`/`BCn` en `rust/hle/src/pm4.rs`.
  - Integrado en `cpp/main.cpp` el enrutamiento HD para draws exact-SRT (`>256` y `<=2048`, max 1 decode nuevo/tick fuera de `kMaxBatchTex = 24`) con bypass de decode CPU via `has_hd_tex_surface`.
- Archivos afectados: `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`, `cpp/main.cpp`, `rust/hle/src/pm4.rs`, `rust/ffi/src/lib.rs`.
- Verificacion:
  - `cargo test --workspace`: `137/137` ok (`0` warnings).
  - Debug `--boot-window-smoke` (`p26_b3_hd_debug_smoke.log`): `Validation: ON`, `validation_msgs=0`, `chain_hits=752`.
  - Release 155 s (`p26_b3_hd_ui_155s.log`) y 220 s (`p26_b3_hd_ui_220s.log`): `validation_msgs=0`, `WASAPI drops=0`, `underruns=8`, iconos UI completamente nitidos (`unique_rgb=1366`) y texto fino confirmado en vivo; el ajuste fino de detile/UVs del atlas SDF `2048x2048` `R8` `sw_mode=5` queda para Fase 27.

### [BLK-093] Texto UI SDF desplazado/multi-glifo e icono `BC3` con recuadro blanco (`mip0_byte_offset`, `VS_SRT` `V#` y alfa `BCn`)

- ID: `BLK-093`
- Fecha: 2026-12-28
- Categoria: PM4 / FFI / Vulkan (`rust/hle/src/pm4.rs`, `rust/ffi/src/lib.rs`, `cpp/gpu-vk/vk_swapchain.cpp`, `cpp/main.cpp`)
- Commit: (Fase 27, sin commitear)
- Sintoma:
  - En los draws UI SDF (`vs=0x80003f9700`/`ps=0x80003e2700`, atlas `T#0=0x8000881000`/`0x8000dd7000` `2048x2048` `R8` `sw_mode=5` y `T#1=0x800132d000` `1024x1024` `BC3` `sw_mode=5`), los glifos salian desplazados/repetidos y el icono del boton X aparecia rodeado por un recuadro blanco solido.
- Causa raiz:
  - `rust/ffi/src/lib.rs` truncaba la ventana ISA en `catalog_size=0x22c`, cortando la tabla constante PC-relativa `[0,1,2,0,2,3]` en `+0x230..+0x248`.
  - El `V#` de vertices en `VS_SRT` (`dw_off=84`, `stride=28`, hasta 22960 B) se leia tarde desde RAM reciclada y colisionaba con la deduplicacion por VA `staged_ro_ssbo_map`.
  - `Rdna2ImageDesc::decode_to_rgba8` y `quick_raw_hash` leian desde `base_addr + 0` ignorando el prefijo `mip_tail..mip1` que PS5/GFX10 antepone a `mip 0` cuando `dw5[7:4] > 0` (`342` tiles / `0x156000` B en `T#0`, `86` tiles / `0x56000` B en `T#1`; MAE `0.26` y `0.61` frente a `>50` y `>7.5` en tiles adyacentes).
  - `decode_to_rgba8` forzaba `alpha=255` cuando `a == 0 && (r | g | b) != 0`, exponiendo el color-bleed blanco de los texeles transparentes en atlas `BC3`.
- Solucion:
  - Extendida la ventana ISA `+4096 B` tras `catalog_size` en `rust/ffi/src/lib.rs`.
  - Implementado pool compacto `PM4_VS_SRT_VB_POOL_LEN=256` (8 MiB) acotado a draws no-indexados (`count >= 6`, `vs_srt_ptr >= 0x10000`) con `copy_draw_vs_srt_vb_snapshot` y bypass de `staged_ro_ssbo_map` para `snap_bytes` en `cpp/gpu-vk/vk_swapchain.cpp`.
  - Implementado `Rdna2ImageDesc::mip0_byte_offset` para `max_mip > 0` (`dw5[7:4]`) en `decode_to_rgba8` (`BCn` y sin comprimir) y `quick_raw_hash`, y preservado el canal alfa real en `BC1`/`BC2`/`BC3`/`BC7`.
  - Cubiertos biyeccion 64x64, multi-tile 256x128, cadena `max_mip=8` y alfa 0 en `BC3` en `fase27_ps_detile_geom_standard4kb_1bpp_bijection_and_multitile`.
- Archivos afectados: `rust/hle/src/pm4.rs`, `rust/ffi/src/lib.rs`, `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`, `cpp/main.cpp`.
- Verificacion:
  - `cargo test --workspace`: 139/139 ok (0 fallos, 0 warnings); `p27_final_rel_160s_warm.log` y `G:\Ghost of Yotei\phase21_cb0_capture.png` (`3840x2160`) confirman texto `DIGITAL DELUXE BONUS` 100% legible e icono X con transparencia limpia sin recuadro blanco.

### [BLK-094] Presentacion de frames a medio hornear y regresion de `WASAPI underruns` en sincronizacion `FLIP`

- ID: `BLK-094`
- Fecha: 2026-12-28
- Categoria: AGC / PM4 / Present Sync (`rust/hle/src/agc.rs`, `rust/hle/src/pm4.rs`, `rust/ffi/src/lib.rs`, `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`, `cpp/main.cpp`)
- Commit: (Fase 27, sin commitear)
- Sintoma:
  - La ruta 1B presentaba `CB0` en cada sub-lote drenado (frames a medio componer y parpadeo), y las primeras iteraciones con `IT_NOP` de 4 dwords, pool `vs_srt_vb` de 128 MiB y `SwitchToThread()` elevaron `WASAPI underruns` hasta 57 y 201.
- Causa raiz:
  - Sin marcador `FLIP` con `flip_fb_va` en PM4 ni separacion entre submits offscreen y `present_commit`, cada lote intermedio adquiria y presentaba swapchain; ademas `SwitchToThread()` y `AgcExpandAndEmit` por `IT_NOP` de 4 dwords privaban de planificacion a los hilos de audio/invitado.
- Solucion:
  - `hle_agc_set_flip` intenta emitir `IT_NOP` `0x464C_4950` con `flip_fb_va` (lo, hi) y usa fallback compacto de 2 dwords para preservar `maybe_schedule_vsync_pacing`.
  - `compute_drain_batch_cutoff` avanza hasta el ultimo `FLIP <= cutoff` cuando hay backlog y expone `flip_reached`/`flip_fb_va`.
  - `VkSwapchain::render_guest_frame` ejecuta lotes con `!present_commit` en modo offscreen sin adquirir/presentar swapchain y alinea la presentacion y captura `CB0` a `frame.flip_fb_va`; `cpp/main.cpp` restaura `Sleep(1)` bajo `pm4_batch_has_more` con heartbeat cada 100 ms.
- Archivos afectados: `rust/hle/src/agc.rs`, `rust/hle/src/pm4.rs`, `rust/ffi/src/lib.rs`, `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`, `cpp/main.cpp`.
- Verificacion:
  - Debug Gate 4 (`p27_final_dbg_gate4.log`): `Validation: ON`, `flips=5`, `swaps=109`, `undrained_drops=(0,0,0)`, `snap_miss=(0,0)`, `validation_msgs=0`.
  - Release 160 s calentamiento (`p27_final_rel_160s_warmup.log`, `WASAPI drops=0`, `underruns=12`) y caliente (`p27_final_rel_160s_warm.log`, `WASAPI drops=0`, `underruns=9`, `flips=8267`, `frames=6423`, `swaps=6148`, `snap_miss=(0,0)`, `validation_msgs=0`).

### [BLK-095] Desalineacion de viewport/resolucion `1920x1080` vs `3840x2160` y `depth_surface_cache_` sin LRU

- ID: `BLK-095`
- Fecha: 2026-12-28
- Categoria: Vulkan 1.3 Viewport / VRAM (`cpp/gpu-vk/vk_swapchain.{hpp,cpp}`, `rust/hle/src/pm4.rs`, `rust/ffi/src/lib.rs`, `cpp/main.cpp`)
- Commit: (Fase 27, sin commitear)
- Sintoma:
  - Los clamps globales `1920x1080` encogian los targets presentables `3840x2160` y desalineaban el viewport/scissor respecto al framebuffer `VideoOut`, mientras elevar todas las superficies intermedias a 4K disparaba la presion VRAM y `depth_surface_cache_` carecia de eviccion LRU.
- Causa raiz:
  - `vk_swapchain.cpp` no diferenciaba entre superficies presentables `VideoOut`/`flip_fb_va` y targets auxiliares 3D/UAV/depth, ni escalaba `PA_CL_VPORT_*`/`PA_SC_*_SCISSOR` proporcionalmente a la resolucion materializada.
- Solucion:
  - Captura de `pa_vport0`/`pa_scissor0` (`REG_PA_SC_VPORT_SCISSOR_0_TL_OBERON`) en `pm4.rs` y paso por FFI.
  - 4K selectivo (`allow_4k_surface`) solo para superficies `VideoOut`, `active_preferred_cb0_va_` y `frame.flip_fb_va`, manteniendo intermedias/depth en `1920x1080` con escalado proporcional de viewport/scissor preservando `vport_y_flip` (`CCW` + `-H`), y eviccion LRU `evict_one_lru_depth_surface` en `ensure_depth_surface`.
- Archivos afectados: `rust/hle/src/pm4.rs`, `rust/ffi/src/lib.rs`, `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`, `cpp/main.cpp`.
- Verificacion:
  - `phase21_cb0_capture.png` (`3840x2160`, `va=0x5007190000`) muestra el cuadro UI centrado (`bright_bbox=(1369, 624, 2469, 1519)`) sin inversion vertical ni recortes, `cb0_surfaces=511`, `ds_surfaces=8` y `validation_msgs=0`.

### [BLK-096] Pipeline 3D indirecto `0x24`/`0x25`, Null-PS Z-only, `BC6H`/`BC7` nativo y corte al primer `FLIP`

- ID: `BLK-096`
- Fecha: 2026-12-28
- Categoria: PM4 / Vulkan 1.3 3D (`rust/hle/src/pm4.rs`, `rust/ffi/src/lib.rs`, `cpp/gpu-vk/vk_context.{hpp,cpp}`, `cpp/gpu-vk/vk_cb_format.hpp`, `cpp/gpu-vk/vk_lifted_pipeline.cpp`, `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`, `cpp/main.cpp`)
- Commit: (Fase 28, sin commitear)
- Sintoma:
  - En `pre-v0.28`, los draws indirectos `0x24`/`0x25` y los pases de profundidad Null-PS (`ps_pgm == 0`) no se ejecutaban en GPU (`ind_vk=0`, `z_only=0`), las texturas `BC6H`/`BC7` pasaban por decodificacion CPU costosa y el drenaje compute acumulaba `undrained_drops=1639724`.
  - Al ampliar caps de lote a `768/2048/256/4` con corte `.rfind()` de `FLIP` y `kMaxCb0Surfaces=512`, se saturaba la cache `CB0` (`512/512`), se mezclaban 2 frames invitados en un mismo submit Vulkan (agotando `kMaxTexUploadsPerFrame=24` -> frames negros `0%`) y se disparaban picos de latencia (`WASAPI underruns`).
- Causa raiz:
  - Faltaba sanitizacion GPU para argumentos de draw indirecto, enlace de `ssbo_buffer_cache_` como `VK_BUFFER_USAGE_INDEX_BUFFER_BIT`, soporte `PM4_GDS_OP_MEM_COPY = 7` (`DMA_DATA` MEM->MEM), Dynamic Rendering de 1 etapa VS sin PS y subida nativa Vulkan de bloques `BCn` (`textureCompressionBC`).
  - Confirmado via `@arquitecto` (`ses_d4131cf39ffe4N5JT017YzMalh`) y traza dirigida `p28_vport_menu`: `.rfind()` fusionaba 2 frames completos en el mismo command buffer, `kMaxBatchBcn=4` y lotes `768/256` elevaban el tiempo de frame, y `kMaxCb0Surfaces=512` quedaba corto ante las superficies G-Buffer/3D.
  - La sonda dirigida `p28_vport_menu` descarto fallo de escalado `PA_CL_VPORT`/4K sobre `VideoOut` (`0x5005160000`/`0x5007190000`, `ps=0x80003f9b00`) y aislo el mosaico en `(0,0)` en `cs=0x800036ed00` (`480x270x1` sobre `0x5000860000`) y los triangulos azul-magenta-rojo en los draws G-Buffer 3D (`CB0=0x5052bd0000`, `MRT3=0x5000860000`), acotandolos al levantamiento de shaders de Fase 29.
- Solucion:
  - Implementados `IT_DRAW_INDIRECT` (`0x24`) / `IT_DRAW_INDEX_INDIRECT` (`0x25`) con `kIndirectDrawSanitizeSpv`, `use_ssbo_index`, `PM4_GDS_OP_MEM_COPY = 7`, Compute SSBO `kind == 2`/`4`, 1024 slots/frame y clamp `vkCmdDrawIndexed` a 262144.
  - Implementado Dynamic Rendering 1-etapa Null-PS (`vs_addr >= 0x10000 && ps_addr == 0`, `has_depth_att`) y ampliadas caches de pipelines invitados a 512.
  - Implementada carga nativa Vulkan `BCn` (`BC6H`/`BC7` y hermanos) via `Rdna2ImageDesc::detile_bcn_blocks`, `yotei_runtime_copy_srt_bytes_tsharp_bcn`, `VkComponentMapping` por `dst_sel` y `hd_tex_cache_` ampliada a 64 entradas / 256 MiB con fallback CPU.
  - Cambiado `compute_drain_batch_cutoff` al primer `FLIP <= cutoff` (`.find()`), moderados los caps a `384/1024/192/1` (`kMaxBatchBcn=1`) y ampliado `kMaxCb0Surfaces` de 512 a 768.
- Archivos afectados: `rust/hle/src/pm4.rs`, `rust/ffi/src/lib.rs`, `cpp/gpu-vk/vk_context.{hpp,cpp}`, `cpp/gpu-vk/vk_cb_format.hpp`, `cpp/gpu-vk/vk_lifted_pipeline.cpp`, `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`, `cpp/main.cpp`.
- Verificacion:
  - `cargo test --workspace`: 141/141 ok (`0` fallos, `0` warnings).
  - Debug Gates 1..4 secuenciales (`VK_LOADER_LAYERS_DISABLE=~implicit~`): todos `EXIT=0`, `Validation: ON`, `validation_msgs=0`, `undrained_drops=(0,0,0)`, `snap_miss=(0,0)`.
  - Release build 0 warnings y Release 160 s (`p28_close_rel_160s_pass1.log` y `p28_close_rel_160s_pass2.log`): `EXIT=0`, `WASAPI drops=0`, `snap_miss=(0,0)`, `cap_drops=(0,0)`, `validation_msgs=0`; en pasada 2 caliente `pm4_draws_vk=243130` (`z_only=105580`, `ds_conv=34623`, `ind_vk=13170`, `ind_ssbo=11256`), `pm4_dispatches_vk=562103`, `undrained_drops` compute cae -59.2% (1639724 -> 668201) y `bcn_native=145` (429 en pasada 1).

### [BLK-097] Mosaico `(0,0)`, corrupcion HDR fucsia en G-Buffer/compositor 3D (`ABI v32`) y stubs `libSceNpUniversalDataSystem`

- ID: `BLK-097`
- Fecha: 2026-12-29
- Categoria: `shader-lifter` (`ABI v32`) / PM4 / HLE UDS (`rust/shader-lifter/src/{cache_key,rdna2_decode,ir,spirv_emit,lib}.rs`, `rust/hle/src/{pm4,subsystems}.rs`, `rust/ffi/src/lib.rs`, `cpp/gpu-vk/{vk_cb_format.hpp,vk_lifted_pipeline.{hpp,cpp},vk_swapchain.{hpp,cpp}}`, `cpp/main.cpp`)
- Commit: (Fase 29, sin commitear)
- Sintoma:
  - `cs=0x800036ed00` producia un recuadro cuadriculado en `(0,0)` sobre `0x5000860000`, los draws G-Buffer 3D dejaban saturacion fucsia/rosa HDR (`max_rgba=(255,0,107,255)`, `max_lin=(6.16406, -8.6e-5, 0.147705)`) en `CB0` y `libSceNpUniversalDataSystem::YE4dbtbz6OE` registraba 2 llamadas en `fallback`.
- Causa raiz:
  - Diseno confirmado via `@arquitecto` (`ses_d4007e8b6ffegvJe92qdvZDSTm`): faltaban `InstanceIndex`, 24 SSBOs, `SAD`/`VOP3P` y `CS` `ind_smem` en `shader-lifter`, captura de CBVs VS no alineados y filtro de hints SSBO en `pm4.rs`, y registro de NIDs extendidos de `libSceNpUniversalDataSystem`.
- Solucion:
  - Subido `LIFTER_ABI_VERSION` a `32` (`abi=0x55dcca089c7bea75`) implementando Bloques A..D con validacion `spirv-val.exe --target-env vulkan1.3`, snapshot de CBVs VS no alineados, enlace de 24 SSBOs/`CS` `ind_smem` en `vk_lifted_pipeline`/`vk_swapchain`/`main.cpp`, y stubs UDS (`YE4dbtbz6OE` y hermanos) en `subsystems.rs`.
- Archivos afectados: `rust/shader-lifter/src/{cache_key,rdna2_decode,ir,spirv_emit,lib}.rs`, `rust/hle/src/{pm4,subsystems}.rs`, `rust/ffi/src/lib.rs`, `cpp/gpu-vk/{vk_cb_format.hpp,vk_lifted_pipeline.{hpp,cpp},vk_swapchain.{hpp,cpp}}`, `cpp/main.cpp`.
- Verificacion:
  - Tests nuevos en verde (`p29_abi_v32_instance_index_24_ssbo_sad_vop3p_cs_ind_smem_validate`, `fase29_vs_cbv_unaligned_snapshot_and_ssbo_hint_filter`, `np_universal_data_system_extended_nids_registered_and_return_zero`); en Release 160 s caliente (`p29_close_rel_160s_pass2.log`) desaparece el mosaico `(0,0)` y la saturacion fucsia (`max_rgba=(255,255,255,255)`, `unique_rgb=896`), `fallbacks=0` y `validation_msgs=0`.

### [BLK-098] Bloqueo temporal "No responde" (`max_poll_gap_ms=3.55 s`) por SPIR-V no determinista (`HashMap`) y thrashing `hd_tex_cache_`

- ID: `BLK-098`
- Fecha: 2026-12-29
- Categoria: `shader-lifter` (`spirv_emit.rs`) / Vulkan 1.3 (`vk_swapchain.{hpp,cpp}`, `main.cpp`)
- Commit: (Fase 29, sin commitear)
- Sintoma:
  - Durante el arranque en escena 3D la ventana se quedaba colgada mostrando "No responde" (`compile_gfx_ms=25.89 s`, `max_poll_gap_ms=3552 ms` en `p29_rel_240s_sonda.log`) y `pipelines.vkcache` crecia en cada ejecucion (`+3.5 MB` por corrida, hasta `130.78 MiB` en `pre-v0.29`), ademas de `hd_tex` evictions (`346`) y `tsharp_uploads=64049`.
- Causa raiz:
  - Aislado mediante `[SONDA_MAIN]`/`[SONDA_VK]` y `@arquitecto` (`ses_d3f3469e6ffeDqaFEIkYG3W7YE`): `rust/shader-lifter/src/spirv_emit.rs` iteraba `out_param_vars` y `out_color_vars` sobre `HashMap` con orden aleatorio por proceso, invalidando la coincidencia de `VkPipelineCache` entre ejecuciones; en paralelo `hd_tex_cache_` (`64` entradas / `256 MiB`) y `kMaxBatchBcn=1` provocaban decodes CPU redundantes y sin bombeo Win32 dentro de bucles largos.
- Solucion:
  - Sustituidos `HashMap` de salidas en `spirv_emit.rs` por `BTreeMap` con test `p29_spirv_emission_is_bit_deterministic_with_cfg_mrt`.
  - Aplicado paquete `(3) A`: soporte nativo `BC1..BC7`, `kMaxHdTexSurfaces=512`, `kMaxHdTexCacheTotalBytes=512 MiB`, `kRdna2HdTexStagingBytes=24 MiB`, `kMaxBatchBcn=4` y bombeo `window->poll_events()` periodico dentro de los bucles de lote en `cpp/main.cpp`.
- Archivos afectados: `rust/shader-lifter/src/{spirv_emit,lib}.rs`, `cpp/gpu-vk/{vk_cb_format.hpp,vk_swapchain.{hpp,cpp}}`, `cpp/main.cpp`.
- Verificacion:
  - En `p29_rel_240s_fix_pass2.log`: `compile_gfx_ms` cae `25.89 s -> 0.48 s` (`-98.1%`), `max_poll_gap_ms` `3552 ms -> 223 ms`, `build_batch_ms` `120.56 s -> 53.66 s` y `tsharp_uploads` `64049 -> 25331`. En las pasadas limpias de cierre (`p29_close_rel_160s_pass1/2.log`), `pipelines.vkcache` permanece bit-estable en `38105258 B` y `tsharp_uploads` cae `-71.1%` vs `pre-v0.29` (`44467 -> 12839`).

### [BLK-099] `WASAPI underruns=36..49` en escena 3D caliente por contencion `AudioOut2`/`AJM` sobre `Mutex<HleDispatcher>`

- ID: `BLK-099`
- Fecha: 2026-12-29
- Categoria: Audio / Concurrencia HLE (`rust/hle/src/{audio_out2,ajm,agc,dispatcher,lib}.rs`, `rust/ffi/src/lib.rs`, `cpp/audio/wasapi_audio_out.hpp`, `cpp/abi-sys/guest_threads.cpp`)
- Commit: (Fase 29, sin commitear)
- Sintoma:
  - Pese a eliminar el cuelgue de ventana y reducir `compile_gfx_ms`, las corridas 3D calientes mantenian `WASAPI underruns=36` (160 s `pre-v0.29`) y `49` (240 s `p29_rel_240s_fix_pass2.log`, `drops=0`).
- Causa raiz:
  - Confirmado via `@arquitecto` (`ses_d3eb7cb7effe41YMHOmUQzav76`) y `[SONDA_RUST]`: los hilos de audio soportaban `26.98 s` acumulados de espera sobre `Mutex<HleDispatcher>` (`1002006` llamadas, `4269` > 1 ms, max `33.24 ms`) mas `~319k` segundos locks tras `PendingBlockingOp`; `kRebufferFrames=1024` (`21.3 ms`) colapsaba bajo picos de `33..40 ms`; y los 5 hilos invitados de audio corrian a prioridad `NORMAL`.
- Solucion:
  - Eje 1: extraidos `AudioOut2State` y `AjmState` a `Arc<Mutex<...>>` independientes con handles disjuntos (`0x4000_0001+` / `0x5000_0001+`) y fast-path concurrente `try_fast_path_audio_out2`/`try_fast_path_ajm` (ejecutando `AudioOut2PushJob` y `AjmDecodeJob` tras soltar su mutex, sin anidar con `Mutex<HleDispatcher>`).
  - Eje 2: anadidos a `try_fast_path_concurrent` `sceKernelUsleep`, `scePthreadCond*`, `sceKernel*Sema` y 19 emisores/parcheadores puros de `libSceAgc` en `try_fast_path_agc`.
  - Eje 3: subidos `kPrebufferFrames=4096` y `kRebufferFrames=3072` en `cpp/audio/wasapi_audio_out.hpp` y asignado `THREAD_PRIORITY_ABOVE_NORMAL` a `NCA::PumpThread`, `ScreamWorker1`, `ScreamWorker2`, `snd_stream_parsing_thread` y `snd_stream_reader_thread` en `cpp/abi-sys/guest_threads.cpp`.
- Archivos afectados: `rust/hle/src/{audio_out2,ajm,agc,dispatcher,lib}.rs`, `rust/ffi/src/lib.rs`, `cpp/audio/wasapi_audio_out.hpp`, `cpp/abi-sys/guest_threads.cpp`.
- Verificacion:
  - Test `fase29_audio_ajm_kernel_agc_fast_path_concurrent_handles_disjoint` en verde (`cargo test --workspace` 146/146, 0 warnings); `SONDA_AUDIO_LOCK` pasa de `1002006` llamadas (`26.98 s`) a `0`; `WASAPI underruns` cae de `49` a `4` en 240 s (`p29_rel_240s_audio3axes.log`) y de `36` a `5` en 160 s caliente limpio (`p29_close_rel_160s_pass2.log`, `1` en pasada 1), manteniendo `drops=0`, `played_frames == pushed_frames`, `snap_miss=(0,0)` y `validation_msgs=0`.

### [BLK-100] `draw ind_miss=3700`, `ssbo_cache mem_ops=125575` y `undrained_drops.draw=789684` por falta de `0x38` y thrashing SSBO/SRT

- ID: `BLK-100`
- Fecha: 2026-12-30
- Categoria: PM4 / Vulkan 1.3 Multi-Indirect y LRU SSBO (`rust/hle/src/{pm4,video_out}.rs`, `rust/ffi/src/lib.rs`, `cpp/gpu-vk/{vk_context.{hpp,cpp},vk_swapchain.{hpp,cpp}}`, `cpp/vk-cache/pipeline_cache.cpp`, `cpp/main.cpp`)
- Commit: `pre-v0.31` (Fase 30)
- Sintoma:
  - En `pre-v0.30` (160 s caliente), `draw ind_miss` llegaba a 3700, `disp ind_miss` a 3829, `ssbo_cache mem_ops` a 125575 y `undrained_drops.draw` a 789684, con caidas de fluidez durante el drenaje PM4.
- Causa raiz:
  - Confirmado via `@arquitecto` (`ses_d3b143819ffe71zBcuWoPZwnAc` y `ses_d399a3c72ffeV131pylov6vZxF`): `IT_DRAW_INDEX_INDIRECT_MULTI` (`0x38`) no estaba conectado a `vkCmdDrawIndexedIndirectCount` con sanitizacion SPIR-V; la politica LRU de `ssbo_buffer_cache_` evictaba buffers activos; `resolve_tsharp_slot` re-hasheaba texturas estaticas en cada tick y bloqueaba UAV `<16x16` (`0x50091c0400`).
- Solucion:
  - Implementado `IT_DRAW_INDEX_INDIRECT_MULTI` (`0x38`) con sanitizador SPIR-V de multi-indirect y count (`vkCmdDrawIndexedIndirectCount`), desbloqueo exact-SRT de UAV `<16x16`, invalidacion exacta de `pending_cb0_clear_addr`, LRU SSBO P2a/P2b, fast-path TTL (350 ms) para `hd_tex_hash_cache`, cache negativo persistente, pacing VSync por draws (24/36/48 ms) y `THREAD_PRIORITY_BELOW_NORMAL` en `pipeline_cache.cpp`.
- Archivos afectados: `rust/hle/src/{pm4,video_out}.rs`, `rust/ffi/src/lib.rs`, `cpp/gpu-vk/{vk_context.{hpp,cpp},vk_swapchain.{hpp,cpp}}`, `cpp/vk-cache/pipeline_cache.cpp`, `cpp/main.cpp`.
- Verificacion:
  - Nuevo test unitario en `yotei-hle` (`cargo test --workspace` 147/147, 0 warnings); en cierre Release 160 s (`p30_close_rel_160s.log`) `draw ind_miss=0`, `ssbo_cache mem_ops=6121` (-95.1%), `undrained_drops.draw=390` (-99.95%), `WASAPI drops=0 underruns=1`; en `--auto-wizard` 240 s (`p30_close_rel_autowiz_240s.log`) `ind_multi=1409`, `draw ind_miss=33` (-99.1%) y `disp ind_miss=772` (-79.8%).

### [BLK-101] Clear destructivo `res_changed`, alias de `DepthSurface` `0x5002870000` y saturacion de caches de pipelines/SSBO

- ID: `BLK-101`
- Fecha: 2026-12-30
- Categoria: Vulkan 1.3 G-Buffer / Depth / Caches (`cpp/gpu-vk/vk_swapchain.{hpp,cpp}`, `cpp/gpu-vk/vk_lifted_pipeline.{hpp,cpp}`)
- Commit: `pre-v0.31` (Fase 30)
- Sintoma:
  - Al transitar a la escena 3D post-`QUALITY`, los targets 4K/1080p sufrian borrados al cambiar de extension, `DepthSurface` `0x5002870000` quedaba expuesta a falsos alias y los limites `512` de caches de pipelines/SSBO generaban evicciones bajo carga 3D.
- Causa raiz:
  - Confirmado via `@arquitecto` (`ses_d396f2684ffe003Rftv6BQ8a8X`): `res_changed` disparaba un `LOAD_OP_CLEAR` sobre superficies reutilizadas a media resolucion, `pick_ds`/`ds_cb_aliased`/`cs_grid_4k` podian pisar `0x5002870000`, y los techos de `guest_gfx_cache_` / `guest_cs_cache_` / `kMaxSsboCacheBuffers` eran insuficientes para la escena post-wizard.
- Solucion:
  - Eliminado el clear destructivo por `res_changed`, blindada `DepthSurface` `0x5002870000` en `pick_ds`/`ds_cb_aliased`/`cs_grid_4k`, elevados los limites a `guest_gfx_cache_=2048`, `guest_cs_cache_=1024`, `kMaxSsboCacheBuffers=2048` con contadores `cap_hits`, y corregido el registro `ind_src` en `exec_disp`.
- Archivos afectados: `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`, `cpp/gpu-vk/vk_lifted_pipeline.{hpp,cpp}`.
- Verificacion:
  - Corrida Release `--auto-wizard` 240 s (`p30_close_rel_autowiz_240s.log`): `guest_pipes=293/293+cs=385/385`, `cap_hits=(0,0)`, `ssbo_cache bufs=680`, `validation_msgs=0`, `EXIT=0`.

### [BLK-102] Truncamiento ISA a `16 KiB` de 7 Pixel Shaders 3D G-Buffer/PBR en `rust/ffi/src/lib.rs`

- ID: `BLK-102`
- Fecha: 2026-12-30
- Categoria: FFI Shader Lifter (`rust/ffi/src/lib.rs`)
- Commit: `pre-v0.31` (Fase 30)
- Sintoma:
  - Todos los draws 3D del G-Buffer (`0x5052bd0000`, `MRT1..4`) salian en cero porque sus Pixel Shaders (`ps=0x8030cc3200` 18784 B, `0x8000223b00` 23552 B, `0x800025f700` 18848 B y 4 hermanos) nunca alcanzaban sus instrucciones `EXP MRT` finales.
- Causa raiz:
  - `MAX_SHADER_LIFT_BYTES` estaba fijado en `16384` B en `yotei_runtime_lift_guest_shader_with_mrt` y `yotei_runtime_lift_guest_compute_shader` (`rust/ffi/src/lib.rs:5818,5910`), cortando el flujo RDNA2 antes del bloque de exportacion sin alterar el `ABI` ni disparar error.
- Solucion:
  - Elevado `MAX_SHADER_LIFT_BYTES` de `16384` a `131072` B (`128 KiB`) en ambas funciones FFI, preservando `LIFTER_ABI_VERSION=32` y los hashes de todos los shaders `<= 12 KiB`.
- Archivos afectados: `rust/ffi/src/lib.rs`.
- Verificacion:
  - Confirmado en `p30_b4b_trace_3d`: los 7 Pixel Shaders 3D >16 KiB levantan completos con `unk=0` y `exp=0x1/0x1f/0x3f`, poblando con pixeles 3D reales `CB0=0x5052bd0000` (`max=(228,220,200)`, `lin_max=(0.777,0.714,0.580)`, `nz=15128`) y `MRT1..4`.

### [BLK-103] Envenenamiento de `tick_tex_map` con `UPLOAD_CAP` en fuentes UI y bloqueo de `--auto-wizard` en `DIGITAL DELUXE BONUS`

- ID: `BLK-103`
- Fecha: 2026-12-30
- Categoria: Texturas UI `hd_tex_cache_` y `--auto-wizard` (`cpp/main.cpp`, `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`)
- Commit: `pre-v0.31` (Fase 30)
- Sintoma:
  - En `f=4822` (`p30_b4b_trace_3d`), el texto UI desaparecia por `UPLOAD_CAP` sobre `0x8000c81000`, `0x800172d000` y `0x50091c0100`; ademas `--auto-wizard` no disparaba en `DIGITAL DELUXE BONUS` al quedar en `guest_pipes=111 < 115`.
- Causa raiz:
  - Confirmado via `@arquitecto` (`ses_d392bee92ffe9QyWw8fWsn9W0f`): en `DRAW #78` (`use_exact_srt == false`), `resolve_tsharp_slot` (`cpp/main.cpp`) caia al fallback legacy `256x256` (`VK_FORMAT_UNDEFINED`) y envenenaba `st->tick_tex_map[taddr]`, impidiendo a `DRAW #138..#140` (`use_exact_srt == true`) usar `hd_tex_cache_` y agotando `kMaxTexUploadsPerFrame=24`; igual fallo ocurria al agotar cupo HD/BCn. Por otro lado `kAutoWizardMinGfxPipes=115` superaba el conteo real (`111..112`) al estabilizarse `DIGITAL DELUXE BONUS`.
- Solucion:
  - Anadido `has_hd_tex_va` en `cpp/gpu-vk/vk_swapchain.hpp` (excluyendo `depth_surface_cache_`), cortocircuitado el fallback legacy cuando se agotan cupos HD/BCn o ya existe entrada HD en GPU, evitado servir entradas legacy a invocadores `use_exact_srt == true` en `cpp/main.cpp`, re-consultada `hd_tex_cache_` siempre que `hd_view == VK_NULL_HANDLE` en `cpp/gpu-vk/vk_swapchain.cpp`, y bajado `kAutoWizardMinGfxPipes` de `115` a `96`.
- Archivos afectados: `cpp/main.cpp`, `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`.
- Verificacion:
  - En `p30_close_rel_autowiz_240s.log`, `--auto-wizard` detecta la UI en `flip=2831` (`gfx_pipes=112`), dispara 8 pulsos `CROSS` y avanza hasta `guest_pipes=293/293+cs=385/385` con `validation_msgs=0` y `EXIT=0`; las 4 puertas Debug y Release 160 s pasan en verde.

### [BLK-104] Fragment SSBO deshabilitado en `binding 7`, `NonWritable` y sub-SRT CS (`ABI v33`)

- ID: `BLK-104`
- Fecha: 2026-12-30
- Categoria: `shader-lifter` (`ABI v33`) / Vulkan 1.3 (`rust/shader-lifter/src/{cache_key,ir,spirv_emit,lib}.rs`, `cpp/gpu-vk/vk_lifted_pipeline.cpp`)
- Commit: `pre-v0.32`
- Sintoma:
  - En `pre-v0.31`, los Pixel Shaders de iluminacion diferida (`ps=0x80316cb600`, `ps=0x8000353700`) que leian `V#` via `MUBUF` colapsaban al `binding 0` legacy de 16 KiB y devolvian ceros; ademas los CS con descriptores en sub-SRT fallaban al resolver sus slots.
- Causa raiz:
  - Confirmado via `@arquitecto` (`ses_d380338eeffeJmKNN5JzuZhNvR`): `resolve_mubuf_ssbo_slot` en `rust/shader-lifter/src/ir.rs` devolvia `None` para `ShaderStage::Fragment`, sin particion disjunta de `binding 7` entre Vertex y Fragment ni decoracion `NonWritable`.
- Solucion:
  - Subido `LIFTER_ABI_VERSION` de 32 a 33 (`abi=0xd1b943c27b0b4bb2`), habilitado `MUBUF` en Fragment sobre indices disjuntos de `binding 7` con `NonWritable`, anadida resolucion sub-SRT en Compute y sincronizado el enlace en `cpp/gpu-vk/vk_lifted_pipeline.cpp`.
- Archivos afectados: `rust/shader-lifter/src/{cache_key,ir,spirv_emit,lib}.rs`, `cpp/gpu-vk/vk_lifted_pipeline.cpp`.
- Verificacion:
  - Test `p31_abi_v33_fragment_ssbo_disjoint_nonwritable_cs_subsrt_and_determinism` validado con `spirv-val.exe --target-env vulkan1.3` (`cargo test --workspace` 149/149, 0 warnings); `G:\Ghost of Yotei\pipelines.vkcache` bit-estable en `70950661 B` entre Debug Gate 4, Release 160 s y Release `--auto-wizard` 240 s con `validation_msgs=0`.

### [BLK-105] Enlace `UAV3D`/3D bloqueado en Fragment, decodificacion Thick 3D y filtro `img_type != 10`

- ID: `BLK-105`
- Fecha: 2026-12-30
- Categoria: PM4 3D / Vulkan 1.3 (`rust/hle/src/pm4.rs`, `rust/ffi/src/lib.rs`, `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`, `cpp/main.cpp`)
- Commit: `pre-v0.32`
- Sintoma:
  - Los volumenes `UAV3D` (`0x50a67ab000`, `0x50a5eab000`) y LUTs 3D (`0x5062bf0000`, `0x5062cf0000`) caian en `STALE_UNBOUND` o contaminaban el fallback 2D al ser muestreados desde Fragment.
- Causa raiz:
  - Confirmado via `@arquitecto` (`ses_d380338eeffeJmKNN5JzuZhNvR`, `ses_d3786e17effeFOqH2xOzg8KNZN`): faltaba un decodificador Thick 3D (`sw_mode=5/9/21/25`) hacia `RGBA16F`, transicion a `GENERAL` (`ensure_img3d_general`) y exclusion `img_type != 10` en la ruta 2D.
- Solucion:
  - Implementado `decode_3d_to_rgba16f` en `rust/hle/src/pm4.rs` con exposicion FFI en `rust/ffi/src/lib.rs`, conectado `ensure_img3d_general`, enlace 3D/`UAV3D` en Fragment, filtro `img_type != 10`, merge per-slot SRT y `GPU_SSBO_TO_2D <= 4x4` en `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`, `cpp/gpu-vk/vk_lifted_pipeline.cpp` y `cpp/main.cpp`.
- Archivos afectados: `rust/hle/src/pm4.rs`, `rust/ffi/src/lib.rs`, `cpp/gpu-vk/vk_lifted_pipeline.cpp`, `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`, `cpp/main.cpp`.
- Verificacion:
  - Test `phase31_decode_3d_thick_sw4kb_identity_lut_and_indirect_hints` en verde (`cargo test --workspace` 149/149); Debug Gates 1..4 `EXIT=0` (`Validation: ON`, `validation_msgs=0`, `cap_hits=(0,0)`) y UI 4K intacta (`unique_rgb=826` en Release 160 s, `unique_rgb=1264` en pre-CROSS 240 s).

### [BLK-106] `disp ind_miss` y drops de cola PM4 (`undrained_drops`) bajo carga 3D sostenida

- ID: `BLK-106`
- Fecha: 2026-12-30
- Categoria: PM4 Indirecto / Pacing / WASAPI (`rust/hle/src/{pm4,video_out}.rs`, `rust/ffi/src/lib.rs`, `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`, `cpp/main.cpp`, `cpp/audio/wasapi_audio_out.{hpp,cpp}`)
- Commit: `pre-v0.32`
- Sintoma:
  - En `pre-v0.31`, las corridas 3D acumulaban `undrained_drops=(390, 694460, 0)` en 160 s y `(378773, 1304678, 67236)` en `--auto-wizard` 240 s con `disp ind_miss=772` y pausas de drenaje sobre el anillo WASAPI.
- Causa raiz:
  - Confirmado via `@arquitecto` (`ses_d3786e17effeFOqH2xOzg8KNZN`, `ses_d37145ef0ffeDGRUp1tj1D22M8`): los buffers indirectos escritos por CS/PM4 carecian de `indirect_page_hints`, `IT_SET_BASE` cubria rango insuficiente, `IT_WRITE_DATA` podia superar 256 B sin troceado y el pacing VSync no ponderaba `pending_disps`.
- Solucion:
  - Agregados `indirect_page_hints`, cobertura `IT_SET_BASE` de 16 KiB y troceado `IT_WRITE_DATA <= 256 B` en `rust/hle/src/pm4.rs` y `rust/ffi/src/lib.rs`, pacing cooperativo por `pending_disps` en `rust/hle/src/video_out.rs` (nuevo test `vsync_pacing_scales_cooperatively_with_pm4_backlog`), y colchon WASAPI `6144`/`4096` frames con `THREAD_PRIORITY_HIGHEST` en `cpp/audio/wasapi_audio_out.{hpp,cpp}`.
- Archivos afectados: `rust/hle/src/{pm4,video_out}.rs`, `rust/ffi/src/lib.rs`, `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`, `cpp/main.cpp`, `cpp/audio/wasapi_audio_out.{hpp,cpp}`.
- Verificacion:
  - En Release 160 s (`p31_close_rel_160s.log`): `undrained_drops` cae de `(390, 694460, 0)` a `(0, 37010, 0)` (-94.7% disp), `WASAPI drops=0 underruns=1`, `validation_msgs=0`.
  - En Release `--auto-wizard` 240 s (`p31_close_rel_autowiz_240s.log`): avanza a 10 pulsos `CROSS` (`724+408` pipelines, `1.03M` dispatches), baja `disp ind_miss` de `772` a `574` (-25.6%) y `undrained_drops` a `(166018, 285558, 0)` (-56.2% / -78.1% / -100%), con `WASAPI drops=0` (`underruns=3` en 240 s idle pre-CROSS, `23` bajo pico de 10 `CROSS`).

### [BLK-107] Clear por frame de `DepthSurface`/HTILE y resolucion sub-SRT PBR con `slot_from_vs` (ABI v33 neutral)

- ID: `BLK-107`
- Fecha: 2026-12-31
- Categoria: PM4 Depth / `shader-lifter` ABI v33 neutral (`rust/hle/src/pm4.rs`, `rust/shader-lifter/src/{ir,lib}.rs`, `rust/ffi/src/lib.rs`, `cpp/gpu-vk/vk_lifted_pipeline.{hpp,cpp}`, `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`, `cpp/main.cpp`)
- Commit: `pre-v0.33`
- Sintoma:
  - `DepthSurface` `0x5002870000` solo se limpiaba en `!initialized || ds_res_changed || ds_cb_aliased` (`ds_clr=0` por frame), y los Pixel/Vertex Shaders del G-Buffer con descriptores `T#` detras de sub-SRT o `user_data` caian en `ZERO_ADDR` o leian el snapshot equivocado cuando un slot provenia de VS.
- Causa raiz:
  - Confirmado via `@arquitecto` (`ses_d36743099ffe4NiktWzegABeei`, `ses_d3607917cffefsb65wHp2Pl9wy`): `rust/hle/src/pm4.rs` no rastreaba `DB_RENDER_CONTROL` (`0xA000`) ni clears DMA/CS sobre `HTILE -> DepthVA`; ademas `collect_sampled_tsharp_slots` no exponia metadatos paralelos `(parent_srt_dword, parent_is_ud)` ni distinguia slots originados en VS (`PM4_VS_SRT_SNAP_KEY`).
- Solucion:
  - Implementado seguimiento acotado `known_htile_to_depth` / `known_depth_vas` / `pending_db_clear_flags` y propagacion `db_clear_mask` hacia `vkCmdClearDepthStencilImage` selectivo en `cpp/gpu-vk/vk_swapchain.cpp`.
  - Anadidos `sampled_tex_parent_srt_dwords` y `sampled_tex_parent_is_ud` (con bit 7 `slot_from_vs`) preservando bit-a-bit `LIFTER_ABI_VERSION=33` (`abi=0xd1b943c27b0b4bb2`), mas lectura de `PM4_VS_SRT_SNAP_KEY` (`-100`) y fallback limpio al submit-time PM4 en `resolve_tsharp_slot` (`cpp/main.cpp`).
- Archivos afectados: `rust/hle/src/pm4.rs`, `rust/shader-lifter/src/{ir,lib}.rs`, `rust/ffi/src/lib.rs`, `cpp/gpu-vk/vk_lifted_pipeline.{hpp,cpp}`, `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`, `cpp/main.cpp`.
- Verificacion:
  - Tests `fase32_db_clear_tracking_reg_dma_cs_htile_and_indirect_64k` y `fase32_sub_srt_tsharp_metadata_is_abi_v33_neutral` en verde (`cargo test --workspace` 151/151, 0 warnings, `spirv-val` ok); clears PM4 activos (`ds_clr pm4=945..2181`, `hits=[0,0,6804..17153]`) y UI 4K intacta (`p32_close_rel160_preview.png`).

### [BLK-108] Endurecimiento indirecto Bloque C, pacing `disp_pct >= 65` y colchon WASAPI `1000 ms`

- ID: `BLK-108`
- Fecha: 2026-12-31
- Categoria: PM4 Indirecto / Pacing / WASAPI (`rust/hle/src/{pm4,video_out}.rs`, `rust/ffi/src/lib.rs`, `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`, `cpp/main.cpp`, `cpp/audio/wasapi_audio_out.{hpp,cpp}`)
- Commit: `pre-v0.33`
- Sintoma:
  - Persistencia de `disp ind_miss=3140` en 160 s, offsets indirectos > 16 KiB fuera de `indirect_page_hints`, `IT_WRITE_DATA` hasta 256 B troceado en multiples ops y `WASAPI underruns=23` en `--auto-wizard` 240 s.
- Causa raiz:
  - Confirmado via `@arquitecto` (`ses_d36743099ffe4NiktWzegABeei`, `ses_d33fee9bdffek4PqYzHkfrvjNd`): `IT_SET_BASE` cubria 16 KiB, `inline_data` estaba limitado a 64 B, faltaba fallback CPU->SSBO acotado y desglose forense `buf`/`zero`/`idx0` en `vk_swapchain.cpp`, el pacing de dispatches arrancaba en `disp_pct >= 80` y el anillo WASAPI (`600 ms`, `128/85 ms`) quedaba justo ante picos de compilacion/drenaje 3D.
- Solucion:
  - Ampliados `IT_SET_BASE` a 32 KiB, `inline_data` a 256 B con `PM4_GDS_OP_FLAG_INDIRECT_HINT` y `register_gpu_ssbo_hint_range` acotado a 256 KiB; anadido fallback CPU->SSBO acotado con clamps `std::min(idx_cnt, 262144u)` y telemetria `ind_miss(buf,zero,idx0)` en `cpp/gpu-vk/vk_swapchain.cpp`.
  - Ajustado `disp_pct >= 65` en `rust/hle/src/video_out.rs` y ampliado `WasapiAudioOut` a `48000` frames (`1000 ms`, pre-buffer `200 ms`, re-buffer `150 ms`) en `cpp/audio/wasapi_audio_out.{hpp,cpp}`.
- Archivos afectados: `rust/hle/src/{pm4,video_out}.rs`, `rust/ffi/src/lib.rs`, `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`, `cpp/main.cpp`, `cpp/audio/wasapi_audio_out.{hpp,cpp}`.
- Verificacion:
  - En Release 160 s (`p32_close_rel_160s.log`): `disp ind_miss` baja de `3140` a `1593` (-49.3%, `buf=0`), `WASAPI drops=0 underruns=1`, `validation_msgs=0`.
  - En Release `--auto-wizard` (`p32_close2_wizard_240s.log` y `p32_close2_wizard_280s.log`): `WASAPI drops=0`, `underruns=5..6` (frente a `23` en `pre-v0.32`), `draw/disp ind_miss buf=0`, `validation_msgs=0`, `EXIT=0`.

### [BLK-109] Timeout forense `5000 ms` en `wait_fence_pumped` durante transicion 3D post-`CROSS #8`

- ID: `BLK-109`
- Fecha: 2026-12-31
- Categoria: Vulkan 1.3 `VkSwapchain` (`cpp/gpu-vk/vk_swapchain.cpp`)
- Commit: `pre-v0.33`
- Sintoma:
  - Corridas Release `--auto-wizard` (`p32_r3_scene3d_320s.log`, `p32_r3_scene3d_trace.log`, `p32_close_wizard_240s.log`) abortaban con `Timeout esperando vkWaitForFences` (`elapsed_ms=5026..5029`, `frame=5989..7084`) al cruzar la transicion 3D (`guest_pipes=299..316`), sin `VK_ERROR_DEVICE_LOST` y con `capture_last_cb0_to_png` + `vkDeviceWaitIdle` completando limpiamente justo despues.
- Causa raiz:
  - Un submit pesado puntual en la transicion 3D post-`CROSS #8` superaba el techo forense fijo `kMaxWait = 5000 ms` de `wait_fence_pumped` (`cpp/gpu-vk/vk_swapchain.cpp:9364`) pese a seguir progresando sin cuelgue GPU ni TDR.
- Solucion:
  - Elevado `kMaxWait` de `5000 ms` a `15000 ms` en `VkSwapchain::wait_fence_pumped` (`cpp/gpu-vk/vk_swapchain.cpp:9364`), manteniendo el bombeo de eventos Win32 cada `100 ms` y el retorno inmediato ante `VK_ERROR_DEVICE_LOST` o cierre de ventana.
- Archivos afectados: `cpp/gpu-vk/vk_swapchain.cpp`.
- Verificacion:
  - Debug Gates 1..4 (`p32_close2_gate1..4_debug.log`, `Validation: ON`, `validation_msgs=0`), Release `--auto-wizard` 240 s (`p32_close2_wizard_240s.log`) y Release `--auto-wizard` 280 s (`p32_close2_wizard_280s.log`, `CROSS #9`, `guest_pipes=315+399`, `WASAPI drops=0`, `underruns=6`) completan con `0` timeouts y `EXIT=0`.

### [BLK-110] `DepthSurface 0x5002870000` constante en `1.0` y G-Buffer 3D vacio (ABI v35, CFG `SgprOriginState` y 32 SSBOs)

- ID: `BLK-110`
- Fecha: 2027-01-01
- Categoria: `shader-lifter` (`ABI v35`) / PM4 (`rust/shader-lifter/`, `rust/hle/src/pm4.rs`, `rust/ffi/src/lib.rs`, `cpp/gpu-vk/vk_lifted_pipeline.{hpp,cpp}`, `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`, `cpp/main.cpp`)
- Commit: pendiente (Fase 33)
- Sintoma:
  - En la escena 3D post-`CROSS #8/#9`, los VS de Z-prepass y G-Buffer dejaban `DepthSurface 0x5002870000` en constante `~1.0` y `0x5052bd0000` sin geometria 3D.
- Causa raiz:
  - Confirmado via `@arquitecto` (`ses_d31b8420effeAL4nuDDG9X3Rc9`, `ses_d30c5bb25ffe55RLww7A4bMB6N`, `ses_d30799f64ffeyn8ErQWglIQJOc`): `cfg_mode` sobreescribia VGPRs no escritos de entrada, faltaban modificadores F32 en `v_mov_b32` y opcodes NGG/VS, `SgprOriginState` no hacia snapshot/restauracion/interseccion por bloque CFG (corrompiendo `fetch-table` y sub-SRTs), el banco SSBO quedaba corto frente a shaders 3D y faltaban snapshots submit-time `kind:3`/`kind:4` en `pm4.rs`.
- Solucion:
  - Elevado `LIFTER_ABI_VERSION` a `35` (`abi=0x3144fb9f19a269b5`) con `is_vgpr_unwritten`, modificadores F32 en `v_mov_b32`, opcodes NGG/VS, `SgprOriginState` por bloque CFG, `MAX_SSBO_SLOTS = 32` (`VS 0..19` / `FS 20..31`) en toda la cadena Rust/FFI/C++ y snapshots submit-time `kind:3`/`kind:4` en `rust/hle/src/pm4.rs`.
- Archivos afectados: `rust/shader-lifter/src/{cache_key,ir,lib,rdna2_decode,spirv_emit}.rs`, `rust/hle/src/pm4.rs`, `rust/ffi/src/lib.rs`, `cpp/gpu-vk/vk_lifted_pipeline.{hpp,cpp}`, `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`, `cpp/main.cpp`.
- Verificacion:
  - Tests `fase33_v34_cfg_vgpr_preserve_mov_f32_mods_and_ngg_opcodes`, `fase33_v35_cfg_sgpr_origin_preserve_fetch_table_and_merge_block` y `fase33_vs_fetch_table_and_sub_srt_submit_time_snapshots` en verde (`cargo test --workspace` 155/155, `spirv-val.exe --target-env vulkan1.3` ok).
  - Trazas 3D (`p33_f3_trace`, `p33_f3_trace2`) confirman `DepthSurface 0x5002870000` poblado (`z_mean=0.592699..0.61515` en `f=7565` y `z_mean=0.43433` en `f=10130`, `nan_inf=0`) y G-Buffer `0x5052bd0000` con geometria 3D (`nz=5447/518400`, `max=253`).

### [BLK-111] Perdida de clears PM4 de profundidad, `DBCLR_CS` acotado por `USER_SGPR` y aliasing `UAV2D -> CB0` en `0x5063c20000`

- ID: `BLK-111`
- Fecha: 2027-01-01
- Categoria: PM4 Depth / Vulkan 1.3 (`rust/hle/src/pm4.rs`, `rust/ffi/src/lib.rs`, `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`, `cpp/main.cpp`)
- Commit: pendiente (Fase 33)
- Sintoma:
  - `pending_db_clear_flags` se perdia cuando un lote sufria `undrained_drops`, los clears `DBCLR_CS` (`cs=...8200`) sobre HTILE `0x50050c0000` fallaban en escena 3D al arrastrar registros `user_data` pegajosos y la reutilizacion `UAV2D -> CB0` sobre `0x5063c20000` dejaba lavado blanco residual.
- Causa raiz:
  - Confirmado via `@arquitecto` (`ses_d31b8420effeAL4nuDDG9X3Rc9`, `ses_d303be4b8ffeZXAVnnYso1jEJt`): los drops de cola descartaban `db_clear_mask`, `decode_user_data_resources` no acotaba la lectura al campo `USER_SGPR` de `COMPUTE_PGM_RSRC2` ni validaba el `V#` inline en `ud[0..4]` antes de los filtros multi-buffer, y faltaba `uav_alias_clear` selectivo para `UAV2D -> CB0`.
- Solucion:
  - Implementados `deferred_drain_db_clears` y `pending_vk_db_clear_` con comprobacion `vs_pgm != 0`, acotado `USER_SGPR` + comprobacion `V#` inline `DBCLR_CS`, seguimiento `PA_CL_VPORT_Z*`/`PA_CL_CLIP_CNTL`, `guest_active_w/h` en `DepthSurface` y limpieza selectiva `uav_alias_clear` en `cpp/gpu-vk/vk_swapchain.cpp`.
- Archivos afectados: `rust/hle/src/pm4.rs`, `rust/ffi/src/lib.rs`, `cpp/gpu-vk/vk_swapchain.{hpp,cpp}`, `cpp/main.cpp`.
- Verificacion:
  - Test `fase33_db_clear_cs_bufs_limit_and_undrained_preservation_and_pa_cl_z` en verde (`cargo test --workspace` 155/155).
  - `ds_clr pm4` sube de `945..2181` a `2454..6317` (`hits[2]=14582..25351`), `uav_alias=190..952` dispara en `0x5063c20000` (`f=10131 dm=113`) y `pre_dm30` limpia `0x5002870000` a `0.0` exacto.

### [BLK-112] `draw ind_miss buf` en `MultiDrawIndirectCount` y `DrawIndirect` por ancla fija de pagina y `want_cnt`

- ID: `BLK-112`
- Fecha: 2027-01-01
- Categoria: Vulkan 1.3 `VkSwapchain` (`cpp/gpu-vk/vk_swapchain.cpp`)
- Commit: pendiente (Fase 33)
- Sintoma:
  - En corridas Release `--auto-wizard` bajo ABI v35 aparecian `draw ind_miss buf=5..42` en la escena 3D post-`CROSS #9/#10`.
- Causa raiz:
  - El fallback CPU->SSBO de `want_cnt` no verificaba alineacion de 4 B, no marcaba `draw_ind_probe_zero` cuando `probe_cnt == 0` ni vinculaba directamente `created->buffer`; ademas, anclar siempre a `page_base = va & ~4095ULL` provocaba truncamiento por `gap` en `ensure_ssbo_buffer` cuando ya existia un SSBO sub-pagina en `[page_base, va]` dentro de `ssbo_buffer_cache_`.
- Solucion:
  - Corregido el fallback `want_cnt` (alineacion 4 B, enlace directo de `created->buffer`, `draw_ind_probe_zero = true` en `probe_cnt == 0` y `eff_max_draws == 0`) y anadido `pick_indirect_anchor` para anclar en `va` cuando existe una entrada previa dentro de la misma pagina de 4 KiB en `ssbo_buffer_cache_`.
- Archivos afectados: `cpp/gpu-vk/vk_swapchain.cpp`.
- Verificacion:
  - Debug Gates 1..4 `EXIT=0` (`Validation: ON`, `validation_msgs=0`), Release 160 s (`p33_final_rel_160s.log`, `draw/disp ind_miss buf=0`), Release `--auto-wizard` 240 s (`p33_close2_wizard_240s.log`, `CROSS #10`, `draw/disp ind_miss buf=0`, `pipelines.vkcache` `0 B` de deriva) y 280 s (`p33_close2_wizard_280s.log`, `701+400` pipelines, `draw ind_miss buf=4`, `disp ind_miss buf=0`).
