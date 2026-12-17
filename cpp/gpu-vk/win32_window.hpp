// Ventana Win32 nativa para el frontend yotei-vk (WSI Vulkan 1.3).
//
// Gestiona el ciclo de vida de HWND, el despacho de mensajes Win32
// (WM_CLOSE, WM_DESTROY, WM_SIZE) y la bandera de redimensionamiento
// consumida por VkSwapchain para recrear el swapchain sin polling bloqueante.

#pragma once

#ifndef NOMINMAX
#define NOMINMAX
#endif
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <windows.h>

#include <cstdint>
#include <string>

namespace yotei::gpu {

struct Win32WindowConfig {
    std::uint32_t width = 1280;
    std::uint32_t height = 720;
    const char* title = "yotei-vk | Ghost of Yotei (PPSA26344)";
    bool visible = true;
};

class Win32Window {
public:
    Win32Window() = default;
    ~Win32Window();

    Win32Window(const Win32Window&) = delete;
    Win32Window& operator=(const Win32Window&) = delete;
    Win32Window(Win32Window&&) = delete;
    Win32Window& operator=(Win32Window&&) = delete;

    /// Crea la ventana Win32 con las dimensiones de area cliente indicadas.
    bool create(const Win32WindowConfig& config);

    /// Destruye la ventana y limpia los recursos Win32 asociados.
    void destroy() noexcept;

    /// Despacha todos los mensajes pendientes sin bloquear.
    void poll_events() noexcept;

    /// Actualiza dinamicamente el titulo de la ventana Win32 (UTF-8 -> UTF-16).
    void set_title(const std::string& title_utf8) noexcept;

    [[nodiscard]] bool is_valid() const noexcept { return hwnd_ != nullptr; }
    [[nodiscard]] bool should_close() const noexcept { return should_close_; }
    [[nodiscard]] bool was_resized() const noexcept { return resized_; }
    void clear_resized_flag() noexcept { resized_ = false; }

    [[nodiscard]] std::uint32_t width() const noexcept { return width_; }
    [[nodiscard]] std::uint32_t height() const noexcept { return height_; }
    [[nodiscard]] HWND hwnd() const noexcept { return hwnd_; }
    [[nodiscard]] HINSTANCE hinstance() const noexcept { return hinstance_; }
    [[nodiscard]] const std::string& last_error() const noexcept { return last_error_; }

private:
    static LRESULT CALLBACK window_proc(HWND hwnd, UINT msg, WPARAM wparam, LPARAM lparam);
    LRESULT handle_message(HWND hwnd, UINT msg, WPARAM wparam, LPARAM lparam);

    HINSTANCE hinstance_ = nullptr;
    HWND hwnd_ = nullptr;
    std::uint32_t width_ = 0;
    std::uint32_t height_ = 0;
    bool should_close_ = false;
    bool resized_ = false;
    std::string last_error_;
};

} // namespace yotei::gpu
