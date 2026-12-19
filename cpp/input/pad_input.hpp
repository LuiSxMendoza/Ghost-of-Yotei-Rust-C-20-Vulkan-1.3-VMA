// Puente de entrada XInput (Steam Input / Xbox) + teclado Win32 hacia libScePad (Fase 13).
//
// Diseno:
// - Carga dinamicamente `xinput1_4.dll` (con fallback a `xinput9_1_0.dll`) mediante
//   `LoadLibraryW` para no introducir dependencias de enlace duro.
// - Combina por OR logico los botones y ejes de XInput (mando 0) con el teclado Win32
//   cuando la ventana `yotei-vk` tiene el foco activo, produciendo la mascara oficial
//   `ScePadButtonDataOffset`, sticks en rango 0..255 (centro 0x80) y gatillos L2/R2.
// - En modos no interactivos (`--boot-probe`, `--boot-window-smoke`) no se sondea y
//   Rust conserva el estado neutro determinista.

#pragma once

#include <cstdint>

namespace yotei::input {

/// Estado instantaneo listo para enviarse a `yotei_runtime_set_pad_state`.
struct PadPollState {
    std::uint32_t buttons = 0;
    std::uint8_t left_x = 0x80;
    std::uint8_t left_y = 0x80;
    std::uint8_t right_x = 0x80;
    std::uint8_t right_y = 0x80;
    std::uint8_t l2_analog = 0;
    std::uint8_t r2_analog = 0;
    bool connected = true;
    bool xinput_connected = false;
};

/// Lector dinamico de XInput + teclado Win32.
class PadInputPoller {
public:
    PadInputPoller() = default;
    ~PadInputPoller();

    PadInputPoller(const PadInputPoller&) = delete;
    PadInputPoller& operator=(const PadInputPoller&) = delete;

    /// Carga dinamicamente `xinput1_4.dll` o `xinput9_1_0.dll` si esta disponible.
    void initialize();

    /// Libera la DLL de XInput cargada.
    void shutdown() noexcept;

    /// Sondea XInput (puerto 0) y teclado Win32 (solo si `window_hwnd` tiene foco)
    /// y devuelve el estado combinado por OR logico para `libScePad`.
    [[nodiscard]] PadPollState poll(void* window_hwnd) const;

    [[nodiscard]] bool xinput_available() const noexcept { return xinput_get_state_ != nullptr; }

private:
    void* xinput_dll_ = nullptr;
    void* xinput_get_state_ = nullptr;
};

} // namespace yotei::input
