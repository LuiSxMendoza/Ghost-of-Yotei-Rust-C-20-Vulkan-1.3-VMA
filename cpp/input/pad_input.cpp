// Implementacion del sondeo XInput (Steam Input) + teclado Win32 -> ScePadData.

#include "input/pad_input.hpp"

#include <windows.h>

#include <algorithm>
#include <cmath>
#include <cstring>

namespace yotei::input {

namespace {

// Bits oficiales ScePadButtonDataOffset (PS4/PS5 DualSense).
constexpr std::uint32_t kScePadL3 = 0x00000002u;
constexpr std::uint32_t kScePadR3 = 0x00000004u;
constexpr std::uint32_t kScePadOptions = 0x00000008u;
constexpr std::uint32_t kScePadUp = 0x00000010u;
constexpr std::uint32_t kScePadRight = 0x00000020u;
constexpr std::uint32_t kScePadDown = 0x00000040u;
constexpr std::uint32_t kScePadLeft = 0x00000080u;
constexpr std::uint32_t kScePadL2 = 0x00000100u;
constexpr std::uint32_t kScePadR2 = 0x00000200u;
constexpr std::uint32_t kScePadL1 = 0x00000400u;
constexpr std::uint32_t kScePadR1 = 0x00000800u;
constexpr std::uint32_t kScePadTriangle = 0x00001000u;
constexpr std::uint32_t kScePadCircle = 0x00002000u;
constexpr std::uint32_t kScePadCross = 0x00004000u;
constexpr std::uint32_t kScePadSquare = 0x00008000u;
constexpr std::uint32_t kScePadTouchPad = 0x00100000u;

// Layout binario estable de XINPUT_GAMEPAD / XINPUT_STATE para carga dinamica sin xinput.lib.
struct RawXInputGamepad {
    std::uint16_t wButtons;
    std::uint8_t bLeftTrigger;
    std::uint8_t bRightTrigger;
    std::int16_t sThumbLX;
    std::int16_t sThumbLY;
    std::int16_t sThumbRX;
    std::int16_t sThumbRY;
};

struct RawXInputState {
    std::uint32_t dwPacketNumber;
    RawXInputGamepad Gamepad;
};

using XInputGetStateFn = DWORD(WINAPI*)(DWORD dwUserIndex, RawXInputState* pState);

// Convierte un eje XInput firmado (-32768..32767) con zona muerta a rango PS5 (0..255, centro 0x80).
// En PS5 el eje Y de los sticks apunta hacia abajo (`0x00` = arriba, `0xFF` = abajo),
// mientras que en XInput positivo es arriba (`invert_y = true`).
std::uint8_t map_stick_axis(std::int16_t raw, bool invert_y) noexcept {
    constexpr int kDeadzone = 4500;
    int v = static_cast<int>(raw);
    if (v > -kDeadzone && v < kDeadzone) {
        return 0x80u;
    }
    if (invert_y) {
        v = -v;
    }
    const int scaled = ((v + 32768) * 255) / 65535;
    return static_cast<std::uint8_t>(std::clamp(scaled, 0, 255));
}

inline bool key_down(int vk) noexcept {
    return (GetAsyncKeyState(vk) & 0x8000) != 0;
}

} // namespace

PadInputPoller::~PadInputPoller() {
    shutdown();
}

void PadInputPoller::initialize() {
    shutdown();
    // Intentar primero xinput1_4.dll (Windows 10/11 + Steam Input), con fallback a xinput9_1_0.dll.
    HMODULE mod = LoadLibraryW(L"xinput1_4.dll");
    if (mod == nullptr) {
        mod = LoadLibraryW(L"xinput9_1_0.dll");
    }
    if (mod != nullptr) {
        auto fn = reinterpret_cast<void*>(GetProcAddress(mod, "XInputGetState"));
        if (fn != nullptr) {
            xinput_dll_ = mod;
            xinput_get_state_ = fn;
        } else {
            FreeLibrary(mod);
        }
    }
}

void PadInputPoller::shutdown() noexcept {
    xinput_get_state_ = nullptr;
    if (xinput_dll_ != nullptr) {
        FreeLibrary(static_cast<HMODULE>(xinput_dll_));
        xinput_dll_ = nullptr;
    }
}

PadPollState PadInputPoller::poll(void* window_hwnd) const {
    PadPollState out{};
    out.connected = true;

    // 1) Sondear XInput (mando 0; compatible con mandos Xbox y DualSense via Steam Input).
    if (xinput_get_state_ != nullptr) {
        auto fn = reinterpret_cast<XInputGetStateFn>(xinput_get_state_);
        RawXInputState xs{};
        if (fn(0u, &xs) == ERROR_SUCCESS) {
            out.xinput_connected = true;
            const std::uint16_t b = xs.Gamepad.wButtons;
            if (b & 0x0001u) out.buttons |= kScePadUp;
            if (b & 0x0002u) out.buttons |= kScePadDown;
            if (b & 0x0004u) out.buttons |= kScePadLeft;
            if (b & 0x0008u) out.buttons |= kScePadRight;
            if (b & 0x0010u) out.buttons |= kScePadOptions;  // Start -> Options
            if (b & 0x0020u) out.buttons |= kScePadTouchPad; // Back/View -> TouchPad
            if (b & 0x0040u) out.buttons |= kScePadL3;
            if (b & 0x0080u) out.buttons |= kScePadR3;
            if (b & 0x0100u) out.buttons |= kScePadL1;
            if (b & 0x0200u) out.buttons |= kScePadR1;
            if (b & 0x1000u) out.buttons |= kScePadCross;    // A -> Cross
            if (b & 0x2000u) out.buttons |= kScePadCircle;   // B -> Circle
            if (b & 0x4000u) out.buttons |= kScePadSquare;   // X -> Square
            if (b & 0x8000u) out.buttons |= kScePadTriangle; // Y -> Triangle

            out.left_x = map_stick_axis(xs.Gamepad.sThumbLX, false);
            out.left_y = map_stick_axis(xs.Gamepad.sThumbLY, true);
            out.right_x = map_stick_axis(xs.Gamepad.sThumbRX, false);
            out.right_y = map_stick_axis(xs.Gamepad.sThumbRY, true);
            out.l2_analog = xs.Gamepad.bLeftTrigger;
            out.r2_analog = xs.Gamepad.bRightTrigger;
            if (out.l2_analog > 30u) out.buttons |= kScePadL2;
            if (out.r2_analog > 30u) out.buttons |= kScePadR2;
        }
    }

    // 2) Combinar por OR logico el teclado Win32 cuando la ventana activa es la nuestra.
    const HWND target_hwnd = static_cast<HWND>(window_hwnd);
    const bool has_focus = (target_hwnd != nullptr && GetForegroundWindow() == target_hwnd);
    if (has_focus) {
        // Navegacion D-Pad (flechas)
        if (key_down(VK_UP)) out.buttons |= kScePadUp;
        if (key_down(VK_DOWN)) out.buttons |= kScePadDown;
        if (key_down(VK_LEFT)) out.buttons |= kScePadLeft;
        if (key_down(VK_RIGHT)) out.buttons |= kScePadRight;

        // Botones frontales y menu: Enter/Space -> Cross, Backspace -> Circle,
        // E/Z -> Square, R/F -> Triangle, Tab/M -> Options, P/T -> TouchPad.
        if (key_down(VK_RETURN) || key_down(VK_SPACE)) out.buttons |= kScePadCross;
        if (key_down(VK_BACK) || key_down('C')) out.buttons |= kScePadCircle;
        if (key_down('E') || key_down('Z')) out.buttons |= kScePadSquare;
        if (key_down('R') || key_down('F')) out.buttons |= kScePadTriangle;
        if (key_down(VK_TAB) || key_down('M')) out.buttons |= kScePadOptions;
        if (key_down('T')) out.buttons |= kScePadTouchPad;
        if (key_down('Q')) out.buttons |= kScePadL1;
        if (key_down('X')) out.buttons |= kScePadR1;
        if (key_down(VK_SHIFT)) {
            out.buttons |= kScePadL2;
            out.l2_analog = 255u;
        }
        if (key_down(VK_CONTROL)) {
            out.buttons |= kScePadR2;
            out.r2_analog = 255u;
        }

        // Stick izquierdo por WASD si el stick XInput esta en zona neutra.
        if (out.left_x == 0x80u) {
            const bool a = key_down('A');
            const bool d = key_down('D');
            if (a && !d) out.left_x = 0x00u;
            else if (d && !a) out.left_x = 0xFFu;
        }
        if (out.left_y == 0x80u) {
            const bool w = key_down('W');
            const bool s = key_down('S');
            if (w && !s) out.left_y = 0x00u;
            else if (s && !w) out.left_y = 0xFFu;
        }
    }

    return out;
}

} // namespace yotei::input
