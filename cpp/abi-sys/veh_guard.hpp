#pragma once

// Guardia VEH (Vectored Exception Handler) multihilo para ejecucion controlada de codigo PS5 en Windows x64.
//
// Arquitectura de Fase 7 (VEH unico por proceso + estado thread_local):
//   - Se instala un UNICO `AddVectoredExceptionHandler` a nivel de proceso mientras `VehGuard`
//     esta activo; ningun hilo trabajador registra su propio VEH.
//   - Cada hilo invitado (principal o trabajador) enlaza su propio `GuestThreadVehState` en una
//     variable `thread_local`, con su `TlsContext` privado, `guest_tid`, `RecoveryState` y
//     `VehFaultReport` independiente.
//   - Los hilos ajenos (driver Vulkan, hilos del sistema) tienen `thread_local == nullptr` y el
//     manejador devuelve inmediatamente `EXCEPTION_CONTINUE_SEARCH`.
//   - La tabla de trampas `syscall` (`0F 05` -> `0xCC`) y el `demand_commit` sobre `MEM_RESERVE`
//     son thread-safe, y cualquier fallo no recuperable en un trabajador se aisla en su reporte
//     y en un vector protegido por mutex sin tumbar el proceso ni otros hilos.

#include <atomic>
#include <cstdint>
#include <mutex>
#include <shared_mutex>
#include <string>
#include <vector>

namespace yotei::abi {

class TlsContext;

/// Motivo de detencion registrado por `VehGuard` al recuperar al host.
enum class VehStopReason : std::uint32_t {
    None = 0,
    Fault = 1,          // AV / instruccion ilegal / privilegiada / divide
    HleCallLimit = 2,   // limite max_hle_calls alcanzado en el despachador HLE
    Syscall = 3,        // instruccion `syscall` (0F 05) detectada antes de ejecutarla
    NormalReturn = 4,   // el codigo invitado retorno al centinela del host
    ThreadExit = 5,     // `scePthreadExit(retval)` limpio desde un hilo invitado
    StopRequested = 6,  // apagado cooperativo (`stop_requested` / timeout)
};

/// Diagnostico de los eventos manejados por `VehGuard` durante una sesion o en un hilo invitado.
struct VehFaultReport {
    bool fault_recovered = false;
    std::uint32_t fault_code = 0;
    std::uint32_t win32_tid = 0;
    std::uint64_t guest_tid = 0;
    std::uint64_t fault_rip = 0;
    std::uint64_t guest_base = 0;
    std::uint64_t fault_rip_offset = 0; // RIP - guest_base (solo si RIP cae en la imagen)
    std::uint64_t fault_address = 0;
    std::uint64_t access_type = 0; // 0=read, 1=write, 8=execute
    // Metadatos VirtualQuery / GetLastError del fallo AV para diagnostico forense.
    std::uint32_t fault_mbi_state = 0;
    std::uint32_t fault_mbi_protect = 0;
    std::uint32_t fault_mbi_alloc_protect = 0;
    std::uint32_t fault_mbi_type = 0;
    std::uint64_t fault_mbi_region_size = 0;
    std::uint32_t fault_last_error = 0;
    std::uint32_t fault_mbi_pad = 0;
    // Contexto forense alrededor de RIP (validando previamente legibilidad con VirtualQuery):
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
    std::uint64_t rbp = 0;
    std::uint64_t rsp = 0;
    std::uint64_t caller_rip = 0;
    std::uint64_t caller_rip_offset = 0;
    // Estadisticas de emulacion FS: separando TCB positivo y PT_TLS negativo.
    std::uint64_t fs_emulated_count = 0;
    std::uint64_t fs_emulated_tcb_count = 0;
    std::uint64_t fs_emulated_tls_count = 0;
    std::uint64_t last_fs_offset = 0;
    std::int64_t last_fs_signed_offset = 0;
    std::uint64_t recovered_count = 0;
    // Estadisticas del despachador `sysvec` (trampas `0F 05` emuladas).
    std::uint64_t syscalls_emulated = 0;
    std::uint64_t last_syscall_num = 0;
    std::uint64_t last_syscall_ret = 0;
    // Paginas comprometidas bajo demanda sobre rangos `MEM_RESERVE` (DirectMemory/BatchMap).
    std::uint64_t demand_commits = 0;
    // Traps de depuracion PS5 (`int 0x41` / `SCE_BREAK`) ignorados como no-op en modo retail.
    std::uint64_t debug_traps_ignored = 0;
    std::uint64_t last_debug_trap_offset = 0;
    // Valor de retorno capturado cuando `stop_reason == ThreadExit`.
    std::uint64_t thread_exit_value = 0;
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

/// Manejador RAII de Vectored Exception Handler unico por proceso con estado `thread_local`.
class VehGuard {
public:
    /// Codigo de excepcion propio para paradas controladas del runtime (HLE limit / timeout).
    static constexpr std::uint32_t kControlledStopCode = 0xE0000001u;
    /// Codigo de excepcion propio para salida cooperativa de hilo (`scePthreadExit`).
    static constexpr std::uint32_t kThreadExitCode = 0xE0000002u;
    /// Codigo de excepcion propio para apagado cooperativo (`stop_requested`).
    static constexpr std::uint32_t kCooperativeStopCode = 0xE0000003u;

    struct RecoveryState;
    struct GuestThreadVehState;

    VehGuard() = default;
    ~VehGuard();

    VehGuard(const VehGuard&) = delete;
    VehGuard& operator=(const VehGuard&) = delete;

    /// Instala el VEH unico del proceso y el thunk de recuperacion en memoria ejecutable W^X,
    /// enlazando el `TlsContext` del hilo principal.
    bool install(TlsContext* tls, std::string& out_error);

    /// Desinstala el VEH y libera el thunk de recuperacion.
    /// IMPORTANTE (anti-UAF): todos los hilos trabajadores deben haberse unido (`join()`)
    /// antes de llamar a `uninstall()`.
    void uninstall();
    /// Omite `uninstall()` en el destructor cuando quedaron hilos invitados sin unir (anti-UAF).
    void set_skip_uninstall_on_destroy(bool skip) noexcept { skip_uninstall_on_destroy_ = skip; }

    /// Ejecuta `fn(user_ctx)` bajo proteccion VEH en el hilo principal propietario.
    /// Devuelve `true` si `fn` retorno normalmente (`out_result` recibe el retorno) o
    /// `false` si se disparo una excepcion/parada y se recupero al host.
    bool execute_guarded(GuardedCallbackFn fn, void* user_ctx, std::uint64_t& out_result);

    /// Ejecuta `fn(user_ctx)` bajo proteccion del MISMO VEH unico del proceso en un hilo
    /// trabajador Win32, usando su `TlsContext` y `GuestThreadVehState` privados en `thread_local`.
    /// Si el hilo falla o se detiene de forma controlada, el fallo queda aislado en `out_report`
    /// y se registra en `worker_faults_` (protegido por mutex) sin tumbar el proceso ni otros hilos.
    bool execute_guarded_on_thread(TlsContext* thread_tls,
                                   std::uint64_t guest_tid,
                                   GuardedCallbackFn fn,
                                   void* user_ctx,
                                   std::uint64_t& out_result,
                                   VehFaultReport& out_report);

    /// Base virtual de la imagen invitada para calcular `RIP - guest_base`.
    void set_guest_base(std::uint64_t base) noexcept {
        guest_base_.store(base, std::memory_order_release);
    }
    /// Direccion del centinela ejecutable al que retorna `_start` (para distinguir retorno normal).
    void set_return_sentinel(std::uint64_t addr) noexcept {
        return_sentinel_addr_.store(addr, std::memory_order_release);
    }
    /// Registra un rango virtual de codigo invitado (`eboot.bin` / `libc.prx`) para que el
    /// watchdog de `--timeout-ms` solo interrumpa hilos cuando su `RIP` este en codigo invitado puro.
    void add_guest_code_range(std::uint64_t base, std::uint64_t size);
    void clear_guest_code_ranges();

    /// Intenta redirigir de forma segura un hilo invitado atrapado en un spinlock puro
    /// hacia su punto de recuperacion host (`RecoveryState`). Solo actua si el `RIP` del hilo
    /// cae dentro de un rango de codigo invitado registrado (nunca dentro de locks del host).
    bool try_force_cooperative_stop_thread(void* os_thread_handle, std::uint32_t win32_tid);

    /// Guardia activa en el hilo actual (principal o trabajador).
    static VehGuard* current() noexcept;
    /// `TlsContext` vinculado al hilo actual en `thread_local` (`nullptr` en hilos ajenos).
    static TlsContext* current_thread_tls() noexcept;
    /// `guest_tid` del hilo invitado actual (`0` si no hay estado VEH activo en este hilo).
    static std::uint64_t current_guest_tid() noexcept;
    /// Direccion del campo `errno` privado del hilo actual (`fs:[0x30]`, `0` si no aplica).
    static std::uint64_t current_errno_address() noexcept;
    /// Entrada DTV (`dtv[module_id]`) del `TlsContext` del hilo actual (`0` si no aplica).
    static std::uint64_t current_dtv_entry(std::uint64_t module_id) noexcept;

    /// Lanza una excepcion controlada para que el VEH recupere al host sin volver al invitado.
    /// Opera sobre el `GuestThreadVehState` del hilo actual (`thread_local`).
    void request_hle_limit_stop(std::uint64_t guest_return_addr);
    /// Lanza una excepcion controlada por apagado cooperativo (`stop_requested` / timeout).
    void request_cooperative_stop(std::uint64_t guest_return_addr);
    /// Finaliza limpiamente el hilo invitado actual desde `scePthreadExit(retval)`.
    void request_thread_exit(std::uint64_t retval);

    /// Registra los registros SysV del invitado (RDI..R9) y su RSP en la llamada HLE
    /// que disparo la parada controlada en el hilo actual.
    void set_pending_guest_context(const std::uint64_t* args6, std::uint64_t guest_rsp) noexcept;

    /// Arma una trampa `INT3` sobre una instruccion `syscall` (`0F 05`) del invitado.
    /// Thread-safe mediante `traps_mutex_`.
    bool arm_syscall_trap(std::uint64_t addr, std::string& out_error);

    /// Numero de trampas `syscall` armadas en el invitado.
    std::size_t syscall_trap_count() const noexcept;

    /// Fase 25: reescribe en RAM (sin tocar disco) la secuencia LLVM/PS5 TLS de 12 bytes
    /// `66 66 66 64 48 8b 04 25 00 00 00 00` (`mov rax, fs:[0]`) a una lectura directa del slot
    /// TLS nativo Win64 (`gs:[0x1480 + idx * 8]`), eliminando excepciones VEH en rutas calientes.
    /// Solo actua tras superar el self-check en runtime de `TlsAlloc() < 64`.
    std::size_t patch_fs_zero_loads(std::uint64_t code_base, std::size_t code_size);
    std::size_t fs_zero_patch_count() const noexcept;

    /// Configura el despachador `sysvec` para emular trampas `syscall` (`0F 05`).
    void set_syscall_dispatcher(SyscallDispatchFn fn, void* user_ctx) noexcept {
        std::unique_lock<std::shared_mutex> lock(traps_mutex_);
        syscall_dispatcher_ = fn;
        syscall_user_ctx_ = user_ctx;
    }

    void set_tls_context(TlsContext* tls) noexcept;
    void reset_report() noexcept;
    const VehFaultReport& report() const noexcept;
    bool is_installed() const noexcept { return veh_handle_ != nullptr; }

    /// Copia protegida por mutex de los reportes de fallos/paradas ocurridos en hilos trabajadores.
    std::vector<VehFaultReport> worker_fault_reports() const;
    void clear_worker_fault_reports();

    /// Contadores atomicos globales sumados entre hilo principal y todos los trabajadores.
    std::uint64_t total_fs_emulated_all_threads() const noexcept {
        return total_fs_emulated_.load(std::memory_order_relaxed);
    }
    std::uint64_t total_fs_tcb_all_threads() const noexcept {
        return total_fs_tcb_.load(std::memory_order_relaxed);
    }
    std::uint64_t total_fs_tls_all_threads() const noexcept {
        return total_fs_tls_.load(std::memory_order_relaxed);
    }
    std::uint64_t total_syscalls_emulated_all_threads() const noexcept {
        return total_syscalls_emulated_.load(std::memory_order_relaxed);
    }
    std::uint64_t total_demand_commits_all_threads() const noexcept {
        return total_demand_commits_.load(std::memory_order_relaxed);
    }
    std::uint64_t total_debug_traps_ignored_all_threads() const noexcept {
        return total_debug_traps_ignored_.load(std::memory_order_relaxed);
    }

private:
    static long __stdcall vectored_handler(void* exception_pointers);
    bool is_syscall_trap_locked(std::uint64_t addr) const noexcept;
    void record_worker_fault(const VehFaultReport& rep);
    void register_active_thread(std::uint32_t win32_tid, GuestThreadVehState* state);
    void unregister_active_thread(std::uint32_t win32_tid);
    bool is_in_guest_code_range_locked(std::uint64_t rip) const noexcept;
    bool is_in_guest_code_range(std::uint64_t rip) const noexcept;

    void* veh_handle_ = nullptr;
    void* recovery_stub_page_ = nullptr;
    GuestThreadVehState* main_thread_state_ = nullptr;
    std::atomic<std::uint64_t> guest_base_{0};
    std::atomic<std::uint64_t> return_sentinel_addr_{0};

    // Contadores agregados entre todos los hilos invitados (principal + trabajadores).
    std::atomic<std::uint64_t> total_fs_emulated_{0};
    std::atomic<std::uint64_t> total_fs_tcb_{0};
    std::atomic<std::uint64_t> total_fs_tls_{0};
    std::atomic<std::uint64_t> total_syscalls_emulated_{0};
    std::atomic<std::uint64_t> total_demand_commits_{0};
    std::atomic<std::uint64_t> total_debug_traps_ignored_{0};

    // Acceso concurrente seguro a trampas `syscall`, despachador `sysvec`, `demand_commit`
    // y vector de fallos aislados de hilos trabajadores.
    mutable std::shared_mutex traps_mutex_;
    SyscallDispatchFn syscall_dispatcher_ = nullptr;
    void* syscall_user_ctx_ = nullptr;
    std::vector<std::pair<std::uint64_t, std::uint8_t>> syscall_traps_;
    std::vector<std::uint64_t> fs_zero_patches_;

    std::mutex demand_commit_mutex_;
    mutable std::mutex worker_faults_mutex_;
    std::vector<VehFaultReport> worker_faults_;
    mutable std::mutex active_threads_mutex_;
    std::vector<std::pair<std::uint32_t, GuestThreadVehState*>> active_threads_;
    mutable std::shared_mutex guest_code_ranges_mutex_;
    std::vector<std::pair<std::uint64_t, std::uint64_t>> guest_code_ranges_;
    bool skip_uninstall_on_destroy_ = false;
};

} // namespace yotei::abi
