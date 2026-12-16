#pragma once

// Guardia VEH (Vectored Exception Handler) para ejecucion controlada de codigo PS5 en Windows x64.
//
// Responsabilidades:
//   1. Interceptar en el hilo protegido excepciones provocadas por instrucciones con prefijo
//      de segmento `FS:` (0x64), traducir el desplazamiento con signo respecto al `TlsContext`
//      PS5 (offsets negativos = .tdata/.tbss de Variante II; positivos = TCB), emular la
//      lectura/escritura/comparacion de forma segura y reanudar la ejecucion.
//   2. Capturar fallos no recuperables (p. ej. acceso a direccion no mapeada, instruccion ilegal
//      o division por cero) dentro de `execute_guarded(...)`, registrar evidencia forense
//      (RIP, offset respecto a guest_base, bytes de instruccion, `syscall 0F 05`, registros)
//      y redirigir el flujo al host con `RtlRestoreContext` sin tumbar el proceso.
//   3. Ignorar cualquier excepcion producida en hilos ajenos (p. ej. hilos del driver Vulkan).

#include <cstdint>
#include <string>
#include <vector>

namespace yotei::abi {

class TlsContext;

/// Motivo de detencion registrado por `VehGuard` al recuperar al host.
enum class VehStopReason : std::uint32_t {
    None = 0,
    Fault = 1,        // AV / instruccion ilegal / privilegiada / divide
    HleCallLimit = 2, // limite max_hle_calls alcanzado en el despachador HLE
    Syscall = 3,      // instruccion `syscall` (0F 05) detectada antes de ejecutarla
    NormalReturn = 4, // el codigo invitado retorno al centinela del host
};

/// Diagnostico de los eventos manejados por `VehGuard` durante una sesion o sonda.
struct VehFaultReport {
    bool fault_recovered = false;
    std::uint32_t fault_code = 0;
    std::uint64_t fault_rip = 0;
    std::uint64_t guest_base = 0;
    std::uint64_t fault_rip_offset = 0; // RIP - guest_base (solo si RIP cae en la imagen)
    std::uint64_t fault_address = 0;
    std::uint64_t access_type = 0; // 0=read, 1=write, 8=execute
    // Contexto forense alrededor de RIP (validando previamente legibilidad con VirtualQuery):
    // - `pre_rip_bytes`: hasta 32 bytes inmediatamente anteriores a RIP (`[RIP - valid .. RIP)`),
    //   utiles para ver la llamada `call [rip+...]` o calculo previo que produjo `RAX=0`.
    // - `instruction_bytes`: hasta 16 bytes a partir de RIP (`[RIP .. RIP + valid)`).
    std::uint8_t pre_rip_bytes[32] = {};
    std::uint8_t pre_rip_bytes_valid = 0;
    std::uint8_t instruction_bytes[16] = {};
    std::uint8_t instruction_bytes_valid = 0;
    bool is_syscall = false; // true si los bytes en RIP son `0F 05`
    // Registros clave del invitado en el punto de detencion.
    std::uint64_t rax = 0;
    std::uint64_t rcx = 0;
    std::uint64_t rdx = 0;
    std::uint64_t rdi = 0;
    std::uint64_t rsi = 0;
    std::uint64_t r8 = 0;
    std::uint64_t r9 = 0;
    std::uint64_t rsp = 0;
    // Estadisticas de emulacion FS: separando TCB positivo y PT_TLS negativo.
    std::uint64_t fs_emulated_count = 0;
    std::uint64_t fs_emulated_tcb_count = 0;
    std::uint64_t fs_emulated_tls_count = 0;
    std::uint64_t last_fs_offset = 0;
    std::int64_t last_fs_signed_offset = 0;
    std::uint64_t recovered_count = 0;
    // Estadisticas del despachador `sysvec` de Fase 5 (trampas `0F 05` emuladas).
    std::uint64_t syscalls_emulated = 0;
    std::uint64_t last_syscall_num = 0;
    std::uint64_t last_syscall_ret = 0;
    // Paginas comprometidas bajo demanda sobre rangos `MEM_RESERVE` (DirectMemory/BatchMap).
    std::uint64_t demand_commits = 0;
    VehStopReason stop_reason = VehStopReason::None;
};

/// Registros capturados en la frontera de una instruccion `syscall` (`0F 05`)
/// siguiendo la ABI FreeBSD/PS5 amd64 (`RAX = numero`, `RDI, RSI, RDX, R10, R8, R9`).
struct SyscallRegs {
    std::uint64_t num = 0;
    std::uint64_t args[6] = {};
    std::uint64_t rip = 0;
    std::uint64_t rsp = 0;
};

/// Callback de tabla `sysvec`: devuelve `true` si la syscall fue emulada
/// (`out_ret` se escribe en `RAX`, `out_carry_error` actualiza `CF` y `RIP` avanza +2)
/// o `false` para detener el invitado con `VehStopReason::Syscall`.
using SyscallDispatchFn = bool (*)(const SyscallRegs& regs,
                                   std::uint64_t& out_ret,
                                   bool& out_carry_error,
                                   void* user_ctx);

using GuardedCallbackFn = std::uint64_t (*)(void* user_ctx);

/// Manejador RAII de Vectored Exception Handler acotado al hilo que lo instala.
class VehGuard {
public:
    /// Codigo de excepcion propio para paradas controladas del runtime (HLE limit, etc.).
    static constexpr std::uint32_t kControlledStopCode = 0xE0000001u;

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
    /// `false` si se disparo una excepcion/parada y se recupero al host.
    bool execute_guarded(GuardedCallbackFn fn, void* user_ctx, std::uint64_t& out_result);

    /// Base virtual de la imagen invitada para calcular `RIP - guest_base`.
    void set_guest_base(std::uint64_t base) noexcept { guest_base_ = base; }
    /// Direccion del centinela ejecutable al que retorna `_start` (para distinguir retorno normal).
    void set_return_sentinel(std::uint64_t addr) noexcept { return_sentinel_addr_ = addr; }

    /// Guardia activa en el hilo actual (usada por el puente HLE para paradas controladas).
    static VehGuard* current() noexcept;

    /// Lanza una excepcion controlada para que el VEH recupere al host sin volver al invitado.
    /// `guest_return_addr` es la direccion de retorno del invitado en el call-site HLE.
    void request_hle_limit_stop(std::uint64_t guest_return_addr);
    /// Registra los registros SysV del invitado (RDI..R9) y su RSP en la llamada HLE
    /// que disparo la parada controlada (para el informe forense del VEH).
    void set_pending_guest_context(const std::uint64_t* args6, std::uint64_t guest_rsp) noexcept;

    /// Arma una trampa `INT3` sobre una instruccion `syscall` (`0F 05`) del invitado.
    ///
    /// En Windows x64 el opcode `0F 05` es valido en user-mode y NO genera excepcion,
    /// por lo que el invitado ejecutaria una llamada al kernel real de Windows. Para
    /// detenernos de forma determinista ANTES de esa instruccion, se sobreescribe
    /// con `0xCC` (`INT3`) y se guardan los bytes originales para el informe forense.
    /// `out_error` describe el fallo si la pagina no es legible/escribible.
    bool arm_syscall_trap(std::uint64_t addr, std::string& out_error);

    /// Numero de trampas `syscall` armadas en el invitado.
    std::size_t syscall_trap_count() const noexcept { return syscall_traps_.size(); }

    /// Configura el despachador `sysvec` de Fase 5 para emular trampas `syscall` (`0F 05`).
    /// Si `fn == nullptr`, las trampas `INT3` conservan la parada controlada `VehStopReason::Syscall`.
    void set_syscall_dispatcher(SyscallDispatchFn fn, void* user_ctx) noexcept {
        syscall_dispatcher_ = fn;
        syscall_user_ctx_ = user_ctx;
    }

    void set_tls_context(TlsContext* tls) noexcept { tls_ = tls; }
    void reset_report() noexcept;
    const VehFaultReport& report() const noexcept { return report_; }
    bool is_installed() const noexcept { return veh_handle_ != nullptr; }

    struct RecoveryState;

private:
    static long __stdcall vectored_handler(void* exception_pointers);

    void* veh_handle_ = nullptr;
    void* recovery_stub_page_ = nullptr;
    TlsContext* tls_ = nullptr;
    std::uint32_t owner_thread_id_ = 0;
    std::uint64_t guest_base_ = 0;
    std::uint64_t return_sentinel_addr_ = 0;
    std::uint64_t pending_guest_return_addr_ = 0;
    std::uint64_t pending_guest_args_[6] = {};
    bool pending_guest_args_valid_ = false;
    std::uint64_t pending_guest_rsp_ = 0;
    VehFaultReport report_{};
    RecoveryState* recovery_state_ = nullptr;
    SyscallDispatchFn syscall_dispatcher_ = nullptr;
    void* syscall_user_ctx_ = nullptr;
    /// Trampas `INT3` armadas sobre instrucciones `syscall` del invitado.
    /// Cada entrada guarda la direccion y el primer byte original (`0x0F`, seguido de `0x05`).
    std::vector<std::pair<std::uint64_t, std::uint8_t>> syscall_traps_;
};

} // namespace yotei::abi
