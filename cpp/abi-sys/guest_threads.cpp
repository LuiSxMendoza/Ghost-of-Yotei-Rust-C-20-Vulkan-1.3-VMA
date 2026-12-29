#include "guest_threads.hpp"
#include "yotei_core.h"

#ifndef NOMINMAX
#define NOMINMAX
#endif
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <windows.h>

#include <algorithm>
#include <chrono>
#include <cstdio>
#include <cstring>

namespace yotei::abi {
namespace {

// Asigna nombre legible al hilo Win32 para diagnostico en depuradores.
void set_win32_thread_name(const std::string& name) {
    if (name.empty()) {
        return;
    }
    using SetThreadDescFn = HRESULT(WINAPI*)(HANDLE, PCWSTR);
    HMODULE k32 = GetModuleHandleW(L"kernel32.dll");
    if (k32 == nullptr) {
        return;
    }
    auto fn = reinterpret_cast<SetThreadDescFn>(GetProcAddress(k32, "SetThreadDescription"));
    if (fn == nullptr) {
        return;
    }
    std::wstring wname;
    wname.reserve(name.size());
    for (char c : name) {
        wname.push_back(static_cast<wchar_t>(static_cast<unsigned char>(c)));
    }
    fn(GetCurrentThread(), wname.c_str());
}

} // namespace

GuestThreadManager::~GuestThreadManager() {
    shutdown_and_join_all();
}

bool GuestThreadManager::initialize(const TlsContext* master_tls,
                                    VehGuard* veh_guard,
                                    AbiTrampolinePool* trampolines,
                                    std::size_t max_threads,
                                    StopNotifyFn stop_notify,
                                    StopQueryFn stop_query,
                                    void* stop_ctx) {
    shutdown_and_join_all();
    if (master_tls == nullptr || !master_tls->is_initialized() ||
        veh_guard == nullptr || !veh_guard->is_installed() ||
        trampolines == nullptr || !trampolines->is_initialized()) {
        return false;
    }
    master_tls_ = master_tls;
    veh_guard_ = veh_guard;
    trampolines_ = trampolines;
    max_threads_ = std::max<std::size_t>(1, max_threads);
    stop_notify_ = stop_notify;
    stop_query_ = stop_query;
    stop_ctx_ = stop_ctx;

    stop_requested_.store(false, std::memory_order_release);
    active_count_.store(0, std::memory_order_relaxed);
    active_peak_.store(0, std::memory_order_relaxed);
    spawned_count_.store(0, std::memory_order_relaxed);
    completed_count_.store(0, std::memory_order_relaxed);
    faulted_count_.store(0, std::memory_order_relaxed);
    stopped_count_.store(0, std::memory_order_relaxed);
    rejected_count_.store(0, std::memory_order_relaxed);
    unjoined_count_.store(0, std::memory_order_relaxed);
    initialized_.store(true, std::memory_order_release);
    return true;
}

void GuestThreadManager::request_stop() noexcept {
    const bool already = stop_requested_.exchange(true, std::memory_order_acq_rel);
    if (!already && stop_notify_ != nullptr) {
        stop_notify_(stop_ctx_);
    }
    // Despierta cualquier hilo esperando en `join_thread`.
    std::lock_guard<std::mutex> lock(threads_mutex_);
    for (const auto& entry : threads_) {
        entry->finished_cv.notify_all();
    }
}

bool GuestThreadManager::is_stop_requested() const noexcept {
    if (stop_requested_.load(std::memory_order_acquire)) {
        return true;
    }
    if (stop_query_ != nullptr && stop_query_(stop_ctx_)) {
        return true;
    }
    return false;
}

void GuestThreadManager::free_guest_stack(ThreadEntry& entry) noexcept {
    if (entry.guest_stack_raw != nullptr) {
        if (entry.guest_stack_bytes > 0) {
            const auto rw_base = reinterpret_cast<std::uint64_t>(entry.guest_stack_raw) + 4096ULL;
            yotei_guest_range_unregister(rw_base, entry.guest_stack_bytes);
        }
        VirtualFree(entry.guest_stack_raw, 0, MEM_RELEASE);
        entry.guest_stack_raw = nullptr;
        entry.guest_stack_alloc = 0;
        entry.guest_stack_bytes = 0;
        entry.guest_stack_top = 0;
    }
}

bool GuestThreadManager::spawn_thread(std::uint64_t guest_tid,
                                      std::uint64_t entry_rip,
                                      std::uint64_t arg,
                                      std::size_t requested_stack_size,
                                      const char* name,
                                      std::string& out_error) {
    if (!initialized_.load(std::memory_order_acquire)) {
        out_error = "GuestThreadManager no inicializado";
        rejected_count_.fetch_add(1, std::memory_order_relaxed);
        return false;
    }
    if (is_stop_requested()) {
        out_error = "Apagado cooperativo en curso (stop_requested)";
        rejected_count_.fetch_add(1, std::memory_order_relaxed);
        return false;
    }
    if (entry_rip == 0) {
        out_error = "entry_rip nulo en spawn_thread";
        rejected_count_.fetch_add(1, std::memory_order_relaxed);
        return false;
    }

    auto entry = std::make_shared<ThreadEntry>();
    entry->manager = this;
    entry->guest_tid = guest_tid;
    entry->entry_rip = entry_rip;
    entry->arg = arg;
    entry->name = (name != nullptr && name[0] != '\0')
                      ? std::string(name)
                      : ("guest_thr_" + std::to_string(guest_tid & 0xFFFFULL));

    // Clona `TlsContext` + DTV independiente para este hilo invitado con su
    // `guest_tid` unico en `fs:[0x10]` y copias frescas de `.tdata`/`.tbss`.
    if (!master_tls_->clone_for_thread(guest_tid, entry->tls, out_error)) {
        rejected_count_.fetch_add(1, std::memory_order_relaxed);
        return false;
    }

    // Reserva pila invitada dedicada con pagina de guarda inferior `PAGE_NOACCESS`.
    std::size_t stack_bytes = requested_stack_size > 0 ? requested_stack_size : kDefaultGuestStackBytes;
    stack_bytes = std::clamp<std::size_t>(stack_bytes, 256 * 1024, kMaxGuestStackBytes);
    stack_bytes = (stack_bytes + 0xFFFF) & ~std::size_t(0xFFFF);
    const std::size_t guard_bytes = 4096;
    const std::size_t total_alloc = stack_bytes + guard_bytes;
    void* stack_mem = VirtualAlloc(nullptr, total_alloc, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE);
    if (stack_mem == nullptr) {
        entry->tls.shutdown();
        out_error = "VirtualAlloc fallo al reservar pila invitada";
        rejected_count_.fetch_add(1, std::memory_order_relaxed);
        return false;
    }
    DWORD old_prot = 0;
    VirtualProtect(stack_mem, guard_bytes, PAGE_NOACCESS, &old_prot);
    yotei_guest_range_register_rw(
        reinterpret_cast<std::uint64_t>(stack_mem) + guard_bytes, stack_bytes);
    entry->guest_stack_raw = stack_mem;
    entry->guest_stack_alloc = total_alloc;
    entry->guest_stack_bytes = stack_bytes;
    entry->guest_stack_top =
        (reinterpret_cast<std::uint64_t>(stack_mem) + total_alloc - 64ULL) & ~0xFULL;

    {
        std::lock_guard<std::mutex> lock(threads_mutex_);
        if (threads_.size() >= max_threads_) {
            free_guest_stack(*entry);
            entry->tls.shutdown();
            out_error = "Limite max_threads alcanzado en GuestThreadManager";
            rejected_count_.fetch_add(1, std::memory_order_relaxed);
            return false;
        }
        threads_.push_back(entry);
    }

    // Incrementamos el contador de activos ANTES de lanzar el hilo Win32 para
    // evitar carreras con `shutdown_and_join_all`.
    const std::uint64_t cur_active = active_count_.fetch_add(1, std::memory_order_acq_rel) + 1;
    std::uint64_t peak = active_peak_.load(std::memory_order_relaxed);
    while (cur_active > peak &&
           !active_peak_.compare_exchange_weak(peak, cur_active, std::memory_order_relaxed)) {
    }
    spawned_count_.fetch_add(1, std::memory_order_relaxed);

    // Transferimos un shared_ptr en heap al proc Win32 para garantizar vida valida.
    auto* start_box = new std::shared_ptr<ThreadEntry>(entry);
    DWORD win32_tid = 0;
    HANDLE h = CreateThread(
        nullptr,
        kHostStackBytes,
        &GuestThreadManager::win32_thread_proc,
        start_box,
        STACK_SIZE_PARAM_IS_A_RESERVATION,
        &win32_tid);
    if (h == nullptr) {
        delete start_box;
        active_count_.fetch_sub(1, std::memory_order_acq_rel);
        rejected_count_.fetch_add(1, std::memory_order_relaxed);
        {
            std::lock_guard<std::mutex> lock(threads_mutex_);
            threads_.erase(std::remove(threads_.begin(), threads_.end(), entry), threads_.end());
        }
        free_guest_stack(*entry);
        entry->tls.shutdown();
        out_error = "CreateThread fallo al lanzar hilo invitado";
        return false;
    }
    // Fase 29: elevar prioridad Win32 unicamente en los 5 hilos invitados del pipeline
    // de audio (SCREAM/NCA) para reducir jitter y evitar underruns WASAPI bajo carga 3D.
    const bool is_audio_thread =
        entry->name == "NCA::PumpThread" ||
        entry->name == "ScreamWorker1" ||
        entry->name == "ScreamWorker2" ||
        entry->name == "snd_stream_parsing_thread" ||
        entry->name == "snd_stream_reader_thread";
    if (is_audio_thread) {
        SetThreadPriority(h, THREAD_PRIORITY_ABOVE_NORMAL);
    }
    {
        std::lock_guard<std::mutex> st(entry->state_mutex);
        entry->os_handle = h;
        entry->win32_tid = static_cast<std::uint32_t>(win32_tid);
    }
    return true;
}

unsigned long __stdcall GuestThreadManager::win32_thread_proc(void* param) {
    std::unique_ptr<std::shared_ptr<ThreadEntry>> box(
        static_cast<std::shared_ptr<ThreadEntry>*>(param));
    std::shared_ptr<ThreadEntry> entry = *box;
    box.reset();
    if (entry && entry->manager != nullptr) {
        entry->manager->run_worker(entry);
    }
    return 0;
}

std::uint64_t GuestThreadManager::guarded_guest_entry(void* user_ctx) {
    auto* entry = static_cast<ThreadEntry*>(user_ctx);
    SysvCallArgs args{};
    args.rdi = entry->arg;
    return entry->manager->trampolines_->call_sysv_on_stack(
        reinterpret_cast<const void*>(entry->entry_rip), args, entry->guest_stack_top);
}

void GuestThreadManager::run_worker(const std::shared_ptr<ThreadEntry>& entry) {
    set_win32_thread_name(entry->name);
    {
        std::lock_guard<std::mutex> st(entry->state_mutex);
        entry->win32_tid = GetCurrentThreadId();
        entry->started = true;
    }

    std::uint64_t retval = 0;
    VehFaultReport rep{};
    const bool clean = veh_guard_->execute_guarded_on_thread(
        &entry->tls,
        entry->guest_tid,
        &GuestThreadManager::guarded_guest_entry,
        entry.get(),
        retval,
        rep);

    if (clean) {
        completed_count_.fetch_add(1, std::memory_order_relaxed);
    } else if (rep.stop_reason == VehStopReason::StopRequested ||
               rep.stop_reason == VehStopReason::HleCallLimit) {
        stopped_count_.fetch_add(1, std::memory_order_relaxed);
    } else {
        faulted_count_.fetch_add(1, std::memory_order_relaxed);
    }

    {
        std::lock_guard<std::mutex> st(entry->state_mutex);
        entry->retval = retval;
        entry->veh_report = rep;
        entry->finished = true;
    }
    entry->finished_cv.notify_all();
    active_count_.fetch_sub(1, std::memory_order_acq_rel);
}

bool GuestThreadManager::join_thread(std::uint64_t guest_tid, std::uint64_t& out_retval) {
    out_retval = 0;
    std::shared_ptr<ThreadEntry> target;
    {
        std::lock_guard<std::mutex> lock(threads_mutex_);
        for (const auto& entry : threads_) {
            if (entry->guest_tid == guest_tid) {
                target = entry;
                break;
            }
        }
    }
    if (!target) {
        return false;
    }

    // Espera cooperativa en rebanadas de 5 ms sin retener ningun lock global.
    std::unique_lock<std::mutex> st(target->state_mutex);
    if (target->joined) {
        return false;
    }
    while (!target->finished && !is_stop_requested()) {
        target->finished_cv.wait_for(st, std::chrono::milliseconds(5));
    }
    if (!target->finished) {
        return false;
    }
    target->joined = true;
    out_retval = target->retval;
    return true;
}

bool GuestThreadManager::detach_thread(std::uint64_t guest_tid) {
    std::shared_ptr<ThreadEntry> target;
    {
        std::lock_guard<std::mutex> lock(threads_mutex_);
        for (const auto& entry : threads_) {
            if (entry->guest_tid == guest_tid) {
                target = entry;
                break;
            }
        }
    }
    if (!target) {
        return false;
    }
    std::lock_guard<std::mutex> st(target->state_mutex);
    target->detached = true;
    return true;
}

void GuestThreadManager::shutdown_and_join_all(std::uint32_t per_thread_timeout_ms) {
    // Apagado cooperativo anti-UAF:
    //   1. Activa `stop_requested` para despertar esperas en Rust/C++ y frenar nuevos spawns.
    //   2. Hace `WaitForSingleObject` sobre cada HANDLE Win32 para asegurar que NINGUN
    //      hilo trabajador sigue tocando memoria invitada, DTV o `VehGuard`.
    //   3. Solo tras completar todos los joins se liberan pilas invitadas y `TlsContext`.
    request_stop();

    std::vector<std::shared_ptr<ThreadEntry>> snapshot;
    {
        std::lock_guard<std::mutex> lock(threads_mutex_);
        snapshot = threads_;
    }

    const DWORD cur_tid = GetCurrentThreadId();
    std::vector<bool> joined(snapshot.size(), true);
    for (std::size_t i = 0; i < snapshot.size(); ++i) {
        const auto& entry = snapshot[i];
        HANDLE h = nullptr;
        DWORD worker_tid = 0;
        {
            std::lock_guard<std::mutex> st(entry->state_mutex);
            h = static_cast<HANDLE>(entry->os_handle);
            worker_tid = entry->win32_tid;
        }
        if (h != nullptr && worker_tid != cur_tid) {
            DWORD wait_res = WaitForSingleObject(h, per_thread_timeout_ms);
            if (wait_res == WAIT_TIMEOUT) {
                // Reintento cooperativo extra; si el trabajador quedo en un spinlock de
                // codigo invitado puro (sin llamadas HLE), VehGuard lo redirige de forma segura.
                request_stop();
                if (veh_guard_ != nullptr && worker_tid != 0) {
                    for (int attempt = 0; attempt < 20; ++attempt) {
                        if (veh_guard_->try_force_cooperative_stop_thread(h, worker_tid)) {
                            break;
                        }
                        wait_res = WaitForSingleObject(h, 25);
                        if (wait_res == WAIT_OBJECT_0) {
                            break;
                        }
                    }
                }
                if (wait_res != WAIT_OBJECT_0) {
                    wait_res = WaitForSingleObject(h, 500);
                }
            }
            joined[i] = (wait_res == WAIT_OBJECT_0);
            if (joined[i]) {
                CloseHandle(h);
            } else {
                unjoined_count_.fetch_add(1, std::memory_order_acq_rel);
                std::uint64_t gtid = 0;
                std::string tname;
                {
                    std::lock_guard<std::mutex> st(entry->state_mutex);
                    gtid = entry->guest_tid;
                    tname = entry->name;
                }
                std::fprintf(
                    stderr,
                    "[WARN] GuestThreadManager::shutdown_and_join_all: hilo sin unir guest_tid=0x%llx win32_tid=%lu name=\"%s\" wait_res=%lu\n",
                    static_cast<unsigned long long>(gtid),
                    static_cast<unsigned long>(worker_tid),
                    tname.c_str(),
                    static_cast<unsigned long>(wait_res));
                std::fflush(stderr);
            }
            std::lock_guard<std::mutex> st(entry->state_mutex);
            entry->os_handle = nullptr;
        }
    }

    // Solo liberamos pila y `TlsContext` de los hilos ya unidos para impedir cualquier UAF
    // si algun trabajador quedo retenido en una espera externa del SO al agotarse el timeout.
    for (std::size_t i = 0; i < snapshot.size(); ++i) {
        if (joined[i]) {
            free_guest_stack(*snapshot[i]);
            snapshot[i]->tls.shutdown();
        }
    }

    initialized_.store(false, std::memory_order_release);
}

std::vector<GuestThreadSnapshot> GuestThreadManager::snapshots() const {
    std::vector<std::shared_ptr<ThreadEntry>> list;
    {
        std::lock_guard<std::mutex> lock(threads_mutex_);
        list = threads_;
    }
    std::vector<GuestThreadSnapshot> out;
    out.reserve(list.size());
    for (const auto& entry : list) {
        std::lock_guard<std::mutex> st(entry->state_mutex);
        GuestThreadSnapshot s{};
        s.guest_tid = entry->guest_tid;
        s.win32_tid = entry->win32_tid;
        s.name = entry->name;
        s.entry_rip = entry->entry_rip;
        s.arg = entry->arg;
        s.retval = entry->retval;
        s.started = entry->started;
        s.finished = entry->finished;
        s.joined = entry->joined;
        s.detached = entry->detached;
        s.veh_report = entry->veh_report;
        out.push_back(std::move(s));
    }
    return out;
}

GuestThreadStats GuestThreadManager::stats() const {
    GuestThreadStats s{};
    s.spawned = spawned_count_.load(std::memory_order_relaxed);
    s.completed = completed_count_.load(std::memory_order_relaxed);
    s.faulted = faulted_count_.load(std::memory_order_relaxed);
    s.stopped_cooperatively = stopped_count_.load(std::memory_order_relaxed);
    s.spawn_rejected = rejected_count_.load(std::memory_order_relaxed);
    s.active_now = active_count_.load(std::memory_order_relaxed);
    s.active_peak = active_peak_.load(std::memory_order_relaxed);
    s.unjoined = unjoined_count_.load(std::memory_order_acquire);
    const auto list = snapshots();
    for (const auto& t : list) {
        s.total_fs_emulated += t.veh_report.fs_emulated_count;
        s.total_syscalls_emulated += t.veh_report.syscalls_emulated;
    }
    return s;
}

std::int32_t GuestThreadManager::ffi_spawn_callback(std::uint64_t guest_tid,
                                                    std::uint64_t entry_rip,
                                                    std::uint64_t arg,
                                                    std::uint64_t stack_size,
                                                    const char* name_utf8,
                                                    void* user_ctx) {
    auto* mgr = static_cast<GuestThreadManager*>(user_ctx);
    if (mgr == nullptr) {
        return -1;
    }
    std::string err;
    return mgr->spawn_thread(guest_tid,
                             entry_rip,
                             arg,
                             static_cast<std::size_t>(stack_size),
                             name_utf8,
                             err)
               ? 0
               : -1;
}

std::int32_t GuestThreadManager::ffi_join_callback(std::uint64_t guest_tid,
                                                   std::uint64_t* out_retval,
                                                   void* user_ctx) {
    auto* mgr = static_cast<GuestThreadManager*>(user_ctx);
    if (mgr == nullptr) {
        return -1;
    }
    std::uint64_t retval = 0;
    if (!mgr->join_thread(guest_tid, retval)) {
        return -1;
    }
    if (out_retval != nullptr) {
        *out_retval = retval;
    }
    return 0;
}

std::int32_t GuestThreadManager::ffi_detach_callback(std::uint64_t guest_tid,
                                                     void* user_ctx) {
    auto* mgr = static_cast<GuestThreadManager*>(user_ctx);
    if (mgr == nullptr) {
        return -1;
    }
    return mgr->detach_thread(guest_tid) ? 0 : -1;
}

std::uint64_t GuestThreadManager::ffi_call_sysv_callback(std::uint64_t entry_rip,
                                                         std::uint64_t rdi,
                                                         std::uint64_t rsi,
                                                         std::uint64_t rdx,
                                                         std::uint64_t rcx,
                                                         void* user_ctx) {
    auto* mgr = static_cast<GuestThreadManager*>(user_ctx);
    if (mgr == nullptr || mgr->trampolines_ == nullptr || !mgr->trampolines_->is_initialized() ||
        entry_rip < 0x10000 || mgr->is_stop_requested()) {
        return 0;
    }
    // Ejecuta el callback invitado SysV (p. ej. expansor de chunks `sce::Agc::CommandBuffer`
    // en `[cmdbuf + 0x20]`) en el mismo hilo con su TLS/DTV y VehGuard ya activos.
    SysvCallArgs args{};
    args.rdi = rdi;
    args.rsi = rsi;
    args.rdx = rdx;
    args.rcx = rcx;
    return mgr->trampolines_->call_sysv(reinterpret_cast<const void*>(entry_rip), args);
}

} // namespace yotei::abi
