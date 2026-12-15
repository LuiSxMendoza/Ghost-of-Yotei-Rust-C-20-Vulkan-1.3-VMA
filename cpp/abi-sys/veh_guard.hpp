#pragma once

// Guardia VEH (Vectored Exception Handler) para ejecucion controlada de codigo PS5 en Windows x64.
//
// Responsabilidades:
//   1. Interceptar en el hilo protegido excepciones provocadas por instrucciones con prefijo
//      de segmento `FS:` (0x64), traducir el desplazamiento respecto al `TlsContext` PS5,
//      emular la lectura/escritura/comparacion de forma segura y reanudar la ejecucion.
//   2. Capturar fallos no recuperables (p. ej. acceso a direccion no mapeada, instruccion ilegal
//      o division por cero) dentro de `execute_guarded(...)` y redirigir el flujo a un punto
//      de recuperacion determinista sin tumbar el proceso anfitrion.
//   3. Ignorar cualquier excepcion producida en hilos ajenos (p. ej. hilos del driver Vulkan).

#include <cstdint>
#include <string>

namespace yotei::abi {

class TlsContext;

/// Diagnostico de los eventos manejados por `VehGuard` durante una sesion o sonda.
struct VehFaultReport {
    bool fault_recovered = false;
    std::uint32_t fault_code = 0;
    std::uint64_t fault_rip = 0;
    std::uint64_t fault_address = 0;
    std::uint64_t access_type = 0; // 0=read, 1=write, 8=execute
    std::uint64_t fs_emulated_count = 0;
    std::uint64_t last_fs_offset = 0;
    std::uint64_t recovered_count = 0;
};

using GuardedCallbackFn = std::uint64_t (*)(void* user_ctx);

/// Manejador RAII de Vectored Exception Handler acotado al hilo que lo instala.
class VehGuard {
public:
    VehGuard() = default;
    ~VehGuard();

    VehGuard(const VehGuard&) = delete;
    VehGuard& operator=(const VehGuard&) = delete;

    /// Instala el VEH y el thunk de recuperacion en memoria ejecutable W^X,
    /// enlazando opcionalmente un `TlsContext` para traducir accesos `fs:[...]`.
    bool install(TlsContext* tls, std::string& out_error);

    /// Desinstala el VEH y libera el thunk de recuperacion.
    void uninstall();

    /// Ejecuta `fn(user_ctx)` bajo proteccion VEH con punto de recuperacion determinista.
    /// Devuelve `true` si `fn` retorno normalmente (`out_result` recibe el retorno) o
    /// `false` si se disparo una excepcion irrecuperable y se recupero de forma segura.
    bool execute_guarded(GuardedCallbackFn fn, void* user_ctx, std::uint64_t& out_result);

    void set_tls_context(TlsContext* tls) noexcept { tls_ = tls; }
    void reset_report() noexcept { report_ = VehFaultReport{}; }
    const VehFaultReport& report() const noexcept { return report_; }
    bool is_installed() const noexcept { return veh_handle_ != nullptr; }

    struct RecoveryState;

private:
    static long __stdcall vectored_handler(void* exception_pointers);

    void* veh_handle_ = nullptr;
    void* recovery_stub_page_ = nullptr;
    TlsContext* tls_ = nullptr;
    std::uint32_t owner_thread_id_ = 0;
    VehFaultReport report_{};
    RecoveryState* recovery_state_ = nullptr;
};

} // namespace yotei::abi
