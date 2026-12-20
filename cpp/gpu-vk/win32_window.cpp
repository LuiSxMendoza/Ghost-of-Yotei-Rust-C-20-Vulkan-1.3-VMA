// Implementacion de la ventana Win32 nativa para yotei-vk (WSI Vulkan 1.3).

#include "gpu-vk/win32_window.hpp"

#include <string>

namespace yotei::gpu {

namespace {

constexpr wchar_t kWindowClassName[] = L"YoteiVkWindowClass";

std::wstring utf8_to_wide(const char* utf8) {
    if (utf8 == nullptr || utf8[0] == '\0') {
        return L"yotei-vk";
    }
    const int needed = MultiByteToWideChar(CP_UTF8, 0, utf8, -1, nullptr, 0);
    if (needed <= 1) {
        return L"yotei-vk";
    }
    std::wstring out(static_cast<std::size_t>(needed), L'\0');
    MultiByteToWideChar(CP_UTF8, 0, utf8, -1, out.data(), needed);
    out.pop_back(); // Quita el terminador NUL sobrante.
    return out;
}

} // namespace

Win32Window::~Win32Window() {
    destroy();
}

bool Win32Window::create(const Win32WindowConfig& config) {
    destroy();
    last_error_.clear();

    hinstance_ = GetModuleHandleW(nullptr);
    if (hinstance_ == nullptr) {
        last_error_ = "GetModuleHandleW devolvio nullptr";
        return false;
    }

    WNDCLASSEXW existing{};
    if (!GetClassInfoExW(hinstance_, kWindowClassName, &existing)) {
        WNDCLASSEXW wc{};
        wc.cbSize = sizeof(WNDCLASSEXW);
        wc.style = CS_HREDRAW | CS_VREDRAW | CS_OWNDC;
        wc.lpfnWndProc = &Win32Window::window_proc;
        wc.hInstance = hinstance_;
        wc.hCursor = LoadCursorW(nullptr, MAKEINTRESOURCEW(32512));
        wc.lpszClassName = kWindowClassName;
        if (RegisterClassExW(&wc) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS) {
            last_error_ = "RegisterClassExW fallo con codigo " + std::to_string(GetLastError());
            return false;
        }
    }

    const DWORD style = WS_OVERLAPPEDWINDOW;
    RECT rect{
        0,
        0,
        static_cast<LONG>(config.width > 0 ? config.width : 1280),
        static_cast<LONG>(config.height > 0 ? config.height : 720)
    };
    AdjustWindowRectEx(&rect, style, FALSE, 0);

    const std::wstring wide_title = utf8_to_wide(config.title);
    hwnd_ = CreateWindowExW(
        0,
        kWindowClassName,
        wide_title.c_str(),
        style,
        CW_USEDEFAULT,
        CW_USEDEFAULT,
        rect.right - rect.left,
        rect.bottom - rect.top,
        nullptr,
        nullptr,
        hinstance_,
        this);

    if (hwnd_ == nullptr) {
        last_error_ = "CreateWindowExW fallo con codigo " + std::to_string(GetLastError());
        return false;
    }

    RECT client{};
    if (GetClientRect(hwnd_, &client)) {
        width_ = static_cast<std::uint32_t>(client.right - client.left);
        height_ = static_cast<std::uint32_t>(client.bottom - client.top);
    } else {
        width_ = config.width;
        height_ = config.height;
    }
    should_close_ = false;
    resized_ = false;

    if (config.visible) {
        ShowWindow(hwnd_, SW_SHOWNORMAL);
        UpdateWindow(hwnd_);
        // Traer la ventana al frente de otras ventanas/pestanas activas sin dejarla fija en topmost.
        const HWND fg_hwnd = GetForegroundWindow();
        const DWORD cur_tid = GetCurrentThreadId();
        const DWORD fg_tid = (fg_hwnd != nullptr) ? GetWindowThreadProcessId(fg_hwnd, nullptr) : 0;
        const bool attached = (fg_tid != 0 && fg_tid != cur_tid) && (AttachThreadInput(fg_tid, cur_tid, TRUE) != 0);
        SetWindowPos(hwnd_, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW);
        SetWindowPos(hwnd_, HWND_NOTOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW);
        BringWindowToTop(hwnd_);
        SetForegroundWindow(hwnd_);
        SetActiveWindow(hwnd_);
        if (attached) {
            AttachThreadInput(fg_tid, cur_tid, FALSE);
        }
    }
    return true;
}

void Win32Window::destroy() noexcept {
    if (hwnd_ != nullptr) {
        DestroyWindow(hwnd_);
        hwnd_ = nullptr;
    }
    width_ = 0;
    height_ = 0;
    should_close_ = false;
    resized_ = false;
}

void Win32Window::poll_events() noexcept {
    MSG msg{};
    while (PeekMessageW(&msg, nullptr, 0, 0, PM_REMOVE)) {
        if (msg.message == WM_QUIT) {
            should_close_ = true;
        }
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
}

void Win32Window::set_title(const std::string& title_utf8) noexcept {
    if (hwnd_ == nullptr) {
        return;
    }
    const std::wstring wide = utf8_to_wide(title_utf8.c_str());
    SetWindowTextW(hwnd_, wide.c_str());
}

LRESULT CALLBACK Win32Window::window_proc(HWND hwnd, UINT msg, WPARAM wparam, LPARAM lparam) {
    if (msg == WM_NCCREATE) {
        auto* cs = reinterpret_cast<CREATESTRUCTW*>(lparam);
        if (cs != nullptr && cs->lpCreateParams != nullptr) {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, reinterpret_cast<LONG_PTR>(cs->lpCreateParams));
        }
    }
    auto* self = reinterpret_cast<Win32Window*>(GetWindowLongPtrW(hwnd, GWLP_USERDATA));
    if (self != nullptr) {
        return self->handle_message(hwnd, msg, wparam, lparam);
    }
    return DefWindowProcW(hwnd, msg, wparam, lparam);
}

LRESULT Win32Window::handle_message(HWND hwnd, UINT msg, WPARAM wparam, LPARAM lparam) {
    switch (msg) {
        case WM_CLOSE:
            // Diferimos DestroyWindow a destroy() para garantizar que VkSurfaceKHR se
            // destruya antes que el HWND nativo (regla estricta WSI de Vulkan).
            should_close_ = true;
            return 0;
        case WM_DESTROY:
            should_close_ = true;
            hwnd_ = nullptr;
            return 0;
        case WM_SIZE:
            width_ = static_cast<std::uint32_t>(LOWORD(lparam));
            height_ = static_cast<std::uint32_t>(HIWORD(lparam));
            resized_ = true;
            return 0;
        case WM_KEYDOWN:
            if (wparam == VK_ESCAPE) {
                should_close_ = true;
                return 0;
            }
            break;
        default:
            break;
    }
    return DefWindowProcW(hwnd, msg, wparam, lparam);
}

} // namespace yotei::gpu
