// Placeholder documentado: HUD de telemetria (overlay) y pipeline de compilacion
// de shaders en tres etapas (ColdPrecompile / LoadingScreen / AsyncBackground).
//
// Contexto de ingenieria (fases futuras, NO implementado todavia):
//
// 1. HUD de telemetria:
//    - Overlay independiente del juego (FPS, frame time, VRAM usada/presupuesto,
//      cola de compilacion de pipelines, hits/misses de pipeline cache, contadores
//      HLE por libSce*).
//    - Render con Vulkan dynamic rendering + swapchain transparente o inyeccion
//      via ImGui/Dear ImGui sobre la capa de presentacion.
//    - Fuente y shaders compilados a SPIR-V con glslc en build-time.
//
// 2. Compilacion de shaders en tres etapas:
//    - ColdPrecompile: antes de crear la ventana, con PipelineCacheManager en
//      disco (cache/pipelines.vkcache) para minimizar hitches de arranque.
//    - LoadingScreen: compilacion en la pantalla de carga del juego usando
//      VkPipelineCompilerControlAMD / hilos de compilacion sincronizados.
//    - AsyncBackground: VK_EXT_pipeline_creation_cache_control +
//      VK_PIPELINE_COMPILE_REQUIRED_EXT para no bloquear el hilo de render;
//      los pipelines se recogen en frames posteriores.

#pragma once

#include <cstdint>

namespace yotei::overlay {

/// Opacidad por defecto del HUD de telemetria.
inline constexpr float kDefaultHudOpacity = 0.85f;

/// Stub de Fase 0: inicializacion del overlay. Devuelve false (no implementado).
inline bool initialize_overlay_stub() noexcept { return false; }

/// Stub de Fase 0: dibujado del HUD de telemetria.
inline void draw_telemetry_hud_stub() noexcept {}

} // namespace yotei::overlay
