#pragma once

// Gestor de hilos invitados Win32 reales (Fase 7) para `scePthreadCreate` / `scePthreadJoin`.
//
// Diseno de seguridad y ciclo de vida (anti-UAF):
//   - Cada hilo invitado corre en un hilo Win32 real con pila de host >= 2 MiB,
//     su propia instancia clonada de `TlsContext` + DTV multimodulo, su propia
//     pila invitada SysV (con pagina de guarda) y su propio `GuestThreadVehState`
//     en `thread_local` compartiendo el UNICO `VehGuard` del proceso.
//   - El valor de retorno del hilo (retorno normal o `scePthreadExit`) se guarda
//     para que `join_thread` / `scePthreadJoin` lo recupere de forma segura.
//   - Durante el apagado (`shutdown_and_join_all`), se activa `stop_requested` y
//     se hace `join()` de TODOS los hilos Win32 ANTES de liberar pilas, TLS,
//     `VehGuard`, `MappedImage` o `GuestAllocator` (prevencion estricta de UAF).

#include <atomic>
#include <condition_variable>
#include <cstddef>
#include <cstdint>
#include <memory>
#include <mutex>
#include <string>
#include <vector>

#include "abi_trampoline.hpp"
#include "tls_context.hpp"
#include "veh_guard.hpp"

namespace yotei::abi {

/// Callback opcional para propagar `stop_requested` hacia el runtime Rust.
using StopNotifyFn = void (*)(void* ctx);
/// Callback opcional para consultar si el runtime Rust solicito apagado cooperativo.
using StopQueryFn = bool (*)(void* ctx);

/// Instantanea inmutable del estado y telemetria de un hilo invitado.
struct GuestThreadSnapshot {
    std::uint64_t guest_tid = 0;
    std::uint32_t win32_tid = 0;
    std::string name;
    std::uint64_t entry_rip = 0;
    std::uint64_t arg = 0;
    std::uint64_t retval = 0;
    bool started = false;
    bool finished = false;
    bool joined = false;
    bool detached = false;
    VehFaultReport veh_report{};
};

/// Estadisticas agregadas del gestor multihilo invitado.
struct GuestThreadStats {
    std::uint64_t spawned = 0;
    std::uint64_t completed = 0;
    std::uint64_t faulted = 0;
    std::uint64_t stopped_cooperatively = 0;
    std::uint64_t spawn_rejected = 0;
    std::uint64_t active_now = 0;
    std::uint64_t active_peak = 0;
    std::uint64_t unjoined = 0;
    std::uint64_t total_fs_emulated = 0;
    std::uint64_t total_syscalls_emulated = 0;
};

/// Gestor de hilos invitados Win32 reales con clonacion TLS/DTV y apagado cooperativo.
class GuestThreadManager {
public:
    static constexpr std::size_t kHostStackBytes = 2 * 1024 * 1024;       // 2 MiB pila Win32
    static constexpr std::size_t kDefaultGuestStackBytes = 1024 * 1024;   // 1 MiB pila invitada
    static constexpr std::size_t kMaxGuestStackBytes = 4 * 1024 * 1024;   // 4 MiB tope por hilo
    static constexpr std::size_t kDefaultMaxThreads = 64;

    GuestThreadManager() = default;
    ~GuestThreadManager();

    GuestThreadManager(const GuestThreadManager&) = delete;
    GuestThreadManager& operator=(const GuestThreadManager&) = delete;

    /// Configura las dependencias de ejecucion (todas deben sobrevivir hasta
    /// despues de `shutdown_and_join_all()`).
    bool initialize(const TlsContext* master_tls,
                    VehGuard* veh_guard,
                    AbiTrampolinePool* trampolines,
                    std::size_t max_threads = kDefaultMaxThreads,
                    StopNotifyFn stop_notify = nullptr,
                    StopQueryFn stop_query = nullptr,
                    void* stop_ctx = nullptr);

    /// Crea y arranca un hilo Win32 real para ejecutar `entry_rip(arg)` en ABI SysV.
    bool spawn_thread(std::uint64_t guest_tid,
                      std::uint64_t entry_rip,
                      std::uint64_t arg,
                      std::size_t requested_stack_size,
                      const char* name,
                      std::string& out_error);

    /// Espera cooperativamente (rebanadas de 5 ms revisando `stop_requested`) a que
    /// termine `guest_tid` y devuelve su valor de retorno en `out_retval`.
    /// Retorna `true` si el hilo termino; `false` si no existe, ya fue joined o se
    /// interrumpio por `stop_requested`.
    bool join_thread(std::uint64_t guest_tid, std::uint64_t& out_retval);

    /// Marca un hilo como detached (su `HANDLE` sigue gestionado hasta `shutdown_and_join_all`).
    bool detach_thread(std::uint64_t guest_tid);

    /// Activa el apagado cooperativo (`stop_requested = true`) y notifica a Rust.
    void request_stop() noexcept;
    bool is_stop_requested() const noexcept;

    /// Activa `stop_requested` y hace `join()` de TODOS los hilos Win32 activos
    /// antes de liberar pilas invitadas y bloques `TlsContext` clonados.
    /// Debe ejecutarse siempre antes de destruir `VehGuard`, `MappedImage` o `GuestAllocator`.
    void shutdown_and_join_all(std::uint32_t per_thread_timeout_ms = 5000);

    /// Instantanea de todos los hilos creados y sus reportes VEH individuales.
    std::vector<GuestThreadSnapshot> snapshots() const;
    GuestThreadStats stats() const;

    /// Callbacks estaticos compatibles con la interfaz FFI C de `yotei_core`.
    static std::int32_t ffi_spawn_callback(std::uint64_t guest_tid,
                                           std::uint64_t entry_rip,
                                           std::uint64_t arg,
                                           std::uint64_t stack_size,
                                           const char* name_utf8,
                                           void* user_ctx);
    static std::int32_t ffi_join_callback(std::uint64_t guest_tid,
                                          std::uint64_t* out_retval,
                                          void* user_ctx);
    static std::int32_t ffi_detach_callback(std::uint64_t guest_tid,
                                            void* user_ctx);
    /// Fase 11: invoca una funcion invitada SysV AMD64 (`entry_rip(rdi, rsi, rdx, rcx)`)
    /// desde el hilo actual mediante `AbiTrampolinePool::call_sysv` (siempre fuera de locks Rust).
    static std::uint64_t ffi_call_sysv_callback(std::uint64_t entry_rip,
                                                std::uint64_t rdi,
                                                std::uint64_t rsi,
                                                std::uint64_t rdx,
                                                std::uint64_t rcx,
                                                void* user_ctx);

private:
    struct ThreadEntry {
        GuestThreadManager* manager = nullptr;
        std::uint64_t guest_tid = 0;
        std::uint32_t win32_tid = 0;
        std::string name;
        std::uint64_t entry_rip = 0;
        std::uint64_t arg = 0;
        std::size_t guest_stack_bytes = kDefaultGuestStackBytes;
        void* os_handle = nullptr; // HANDLE Win32
        void* guest_stack_raw = nullptr;
        std::size_t guest_stack_alloc = 0;
        std::uint64_t guest_stack_top = 0;
        TlsContext tls;
        std::uint64_t retval = 0;
        VehFaultReport veh_report{};
        bool started = false;
        bool finished = false;
        bool joined = false;
        bool detached = false;
        std::mutex state_mutex;
        std::condition_variable finished_cv;
    };

    static unsigned long __stdcall win32_thread_proc(void* param);
    static std::uint64_t guarded_guest_entry(void* user_ctx);
    void run_worker(const std::shared_ptr<ThreadEntry>& entry);
    static void free_guest_stack(ThreadEntry& entry) noexcept;

    const TlsContext* master_tls_ = nullptr;
    VehGuard* veh_guard_ = nullptr;
    AbiTrampolinePool* trampolines_ = nullptr;
    std::size_t max_threads_ = kDefaultMaxThreads;
    StopNotifyFn stop_notify_ = nullptr;
    StopQueryFn stop_query_ = nullptr;
    void* stop_ctx_ = nullptr;

    std::atomic<bool> initialized_{false};
    std::atomic<bool> stop_requested_{false};
    std::atomic<std::uint64_t> active_count_{0};
    std::atomic<std::uint64_t> active_peak_{0};
    std::atomic<std::uint64_t> spawned_count_{0};
    std::atomic<std::uint64_t> completed_count_{0};
    std::atomic<std::uint64_t> faulted_count_{0};
    std::atomic<std::uint64_t> stopped_count_{0};
    std::atomic<std::uint64_t> rejected_count_{0};
    std::atomic<std::uint64_t> unjoined_count_{0};

    mutable std::mutex threads_mutex_;
    std::vector<std::shared_ptr<ThreadEntry>> threads_;
};

} // namespace yotei::abi
