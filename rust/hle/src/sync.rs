//! Motor de sincronizacion real del SO para hilos invitados PS5 (Fase 7).
//!
//! Diseno sin deadlocks ni locks globales durante esperas bloqueantes:
//! - Cada primitiva invitada (`ScePthreadMutex`, `ScePthreadCond`, `ScePthreadRwlock`,
//!   `SceKernelEflag`, `SceKernelSema`) se indexa por su direccion/handle invitado en
//!   un mapa protegido solo el instante necesario para obtener/crear un `Arc<...>`.
//! - La espera real ocurre FUERA del lock de `HleDispatcher` y FUERA del lock del mapa,
//!   en rebanadas cortas (`5 ms`) comprobando `stop_requested` y el deadline global
//!   (`--timeout-ms`), garantizando apagado cooperativo inmediato y prevencion de
//!   bloqueos eternos al cerrar.
//! - Los mutexes soportan modos Normal, ErrorCheck y Recursivo (`scePthreadMutexattrSettype`),
//!   manteniendo el bloque opaco de 128 B en `GuestAllocator` que requiere `libc.prx` LLE.

use std::collections::BTreeMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::time::{Duration, Instant};

/// Rebanada maxima de espera cooperativa antes de reevaluar `stop_requested` / timeout.
const WAIT_SLICE: Duration = Duration::from_millis(5);

#[cfg(windows)]
mod win_hires_timer {
    use std::ffi::c_void;
    use std::time::Duration;

    const CREATE_WAITABLE_TIMER_MANUAL_RESET: u32 = 0x0000_0001;
    const CREATE_WAITABLE_TIMER_HIGH_RESOLUTION: u32 = 0x0000_0002;
    const TIMER_ALL_ACCESS: u32 = 0x001F_0003;
    const INFINITE: u32 = 0xFFFF_FFFF;

    extern "system" {
        fn CreateWaitableTimerExW(
            lp_timer_attributes: *mut c_void,
            lp_timer_name: *const u16,
            dw_flags: u32,
            dw_desired_access: u32,
        ) -> *mut c_void;
        fn SetWaitableTimer(
            h_timer: *mut c_void,
            lp_due_time: *const i64,
            l_period: i32,
            pfn_completion_routine: *mut c_void,
            lp_arg_to_completion_routine: *mut c_void,
            f_resume: i32,
        ) -> i32;
        fn WaitForSingleObject(h_handle: *mut c_void, dw_milliseconds: u32) -> u32;
        fn CloseHandle(h_object: *mut c_void) -> i32;
    }

    struct ThreadTimerHandle(*mut c_void);

    impl Drop for ThreadTimerHandle {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    CloseHandle(self.0);
                }
                self.0 = std::ptr::null_mut();
            }
        }
    }

    thread_local! {
        // Un temporizador de alta resolucion por hilo evita el redondeo de 15.625 ms de `Sleep()`
        // en Windows, permitiendo que `NCA::PumpThread` (granos de 5.33 ms) y `MovieDecoder`
        // mantengan el compas real de audio/video con PTS/DTS y flips.
        static THREAD_TIMER: ThreadTimerHandle = unsafe {
            let h = CreateWaitableTimerExW(
                std::ptr::null_mut(),
                std::ptr::null(),
                CREATE_WAITABLE_TIMER_MANUAL_RESET | CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                TIMER_ALL_ACCESS,
            );
            ThreadTimerHandle(h)
        };
    }

    /// Duerme con resolucion sub-milisegundo cuando el SO soporta timers de alta resolucion.
    pub fn sleep_precise(dur: Duration) {
        if dur.is_zero() {
            std::thread::yield_now();
            return;
        }
        let used_hires = THREAD_TIMER.with(|holder| {
            if holder.0.is_null() {
                return false;
            }
            // Tiempo relativo negativo en intervalos de 100 ns.
            let ticks_100ns = (dur.as_nanos() / 100).max(1).min(i64::MAX as u128) as i64;
            let due_time = -ticks_100ns;
            let ok = unsafe {
                SetWaitableTimer(
                    holder.0,
                    &due_time,
                    0,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    0,
                )
            };
            if ok != 0 {
                unsafe {
                    WaitForSingleObject(holder.0, INFINITE);
                }
                true
            } else {
                false
            }
        });
        if !used_hires {
            std::thread::sleep(dur);
        }
    }
}

#[cfg(not(windows))]
mod win_hires_timer {
    use std::time::Duration;
    pub fn sleep_precise(dur: Duration) {
        std::thread::sleep(dur);
    }
}

/// Codigos de error SCE/FreeBSD relevantes para primitivas de sincronizacion.
pub const SCE_OK: u64 = 0;
pub const SCE_KERNEL_ERROR_EPERM: u64 = 0x8002_0001;
pub const SCE_KERNEL_ERROR_ESRCH: u64 = 0x8002_0003;
pub const SCE_KERNEL_ERROR_EBUSY: u64 = 0x8002_0010;
pub const SCE_KERNEL_ERROR_EINVAL: u64 = 0x8002_0016;
pub const SCE_KERNEL_ERROR_EDEADLK: u64 = 0x8002_000B;
pub const SCE_KERNEL_ERROR_ETIMEDOUT: u64 = 0x8002_003C;
pub const SCE_KERNEL_ERROR_ECANCELED: u64 = 0x8002_0055;

/// Modos de espera de EventFlag en PS4/PS5 (`SceKernelEventFlag`).
pub const EVF_WAITMODE_AND: u32 = 0x01;
pub const EVF_WAITMODE_OR: u32 = 0x02;
pub const EVF_WAITMODE_CLEAR_ALL: u32 = 0x10;
pub const EVF_WAITMODE_CLEAR_PAT: u32 = 0x20;

/// Tipos de mutex FreeBSD / PS5 (`PTHREAD_MUTEX_*` / `SCE_PTHREAD_MUTEX_*`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MutexKind {
    ErrorCheck = 1,
    Recursive = 2,
    Normal = 3,
    Adaptive = 4,
}

impl MutexKind {
    pub fn from_raw(raw: u32) -> Self {
        match raw {
            1 => Self::ErrorCheck,
            2 => Self::Recursive,
            4 => Self::Adaptive,
            _ => Self::Normal,
        }
    }
}

/// Callbacks FFI proporcionados por el host C++ (`GuestThreadManager` + `VehGuard`)
/// para lanzar/esperar hilos Win32 reales y consultar el TLS/TID del hilo actual.
#[derive(Clone, Copy, Default)]
pub struct ThreadHostHooks {
    pub spawn_fn: Option<
        unsafe extern "C" fn(
            guest_tid: u64,
            entry_rip: u64,
            arg: u64,
            stack_size: u64,
            name_utf8: *const std::ffi::c_char,
            user_ctx: *mut c_void,
        ) -> i32,
    >,
    pub join_fn: Option<
        unsafe extern "C" fn(
            guest_tid: u64,
            out_retval: *mut u64,
            user_ctx: *mut c_void,
        ) -> i32,
    >,
    pub detach_fn: Option<unsafe extern "C" fn(guest_tid: u64, user_ctx: *mut c_void) -> i32>,
    pub current_tid_fn: Option<unsafe extern "C" fn(user_ctx: *mut c_void) -> u64>,
    pub current_errno_fn: Option<unsafe extern "C" fn(user_ctx: *mut c_void) -> u64>,
    pub current_dtv_fn: Option<unsafe extern "C" fn(module_id: u64, user_ctx: *mut c_void) -> u64>,
    pub exit_thread_fn: Option<unsafe extern "C" fn(retval: u64, user_ctx: *mut c_void)>,
    /// Fase 11: invoca una funcion invitada SysV AMD64 (`entry_rip(rdi, rsi, rdx, rcx)`)
    /// desde el hilo actual a traves de `AbiTrampolinePool::call_sysv`, siempre FUERA de
    /// `Mutex<HleDispatcher>` (p. ej. callbacks de expansion de `CommandBuffer` en `libSceAgc`).
    pub call_sysv_fn: Option<
        unsafe extern "C" fn(
            entry_rip: u64,
            rdi: u64,
            rsi: u64,
            rdx: u64,
            rcx: u64,
            user_ctx: *mut c_void,
        ) -> u64,
    >,
    pub user_ctx: *mut c_void,
}

// Safety: los punteros de funcion y `user_ctx` (puntero a `GuestThreadManager` / estado C++
// sincronizado) viven mas que todos los hilos trabajadores gestionados por `GuestThreadManager`.
unsafe impl Send for ThreadHostHooks {}
unsafe impl Sync for ThreadHostHooks {}

impl std::fmt::Debug for ThreadHostHooks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ThreadHostHooks")
            .field("has_spawn", &self.spawn_fn.is_some())
            .field("has_join", &self.join_fn.is_some())
            .field("has_tid", &self.current_tid_fn.is_some())
            .field("has_call_sysv", &self.call_sysv_fn.is_some())
            .finish()
    }
}

// ---------------------------------------------------------------------------
// Primitivas reales individuales (respaldadas por Mutex + Condvar del SO)
// ---------------------------------------------------------------------------

#[derive(Debug)]
struct GuestMutexInner {
    owner_tid: u64,
    recursion: u32,
    kind: MutexKind,
}

/// Mutex real del SO asociado a un objeto `ScePthreadMutex` / `pthread_mutex_t`.
#[derive(Debug)]
pub struct GuestMutex {
    state: Mutex<GuestMutexInner>,
    cv: Condvar,
}

impl GuestMutex {
    fn new(kind: MutexKind) -> Self {
        Self {
            state: Mutex::new(GuestMutexInner {
                owner_tid: 0,
                recursion: 0,
                kind,
            }),
            cv: Condvar::new(),
        }
    }

    pub fn set_kind(&self, kind: MutexKind) {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        guard.kind = kind;
    }

    pub fn try_lock(&self, tid: u64) -> u64 {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if guard.owner_tid == 0 {
            guard.owner_tid = tid;
            guard.recursion = 1;
            SCE_OK
        } else if guard.owner_tid == tid && guard.kind == MutexKind::Recursive {
            guard.recursion = guard.recursion.saturating_add(1);
            SCE_OK
        } else {
            SCE_KERNEL_ERROR_EBUSY
        }
    }

    /// Bloquea el mutex en rebanadas cooperativas comprobando `stop_requested` y `deadline`.
    pub fn lock(
        &self,
        tid: u64,
        engine: &SyncEngine,
        deadline: Option<Instant>,
    ) -> u64 {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if guard.owner_tid == 0 {
                guard.owner_tid = tid;
                guard.recursion = 1;
                return SCE_OK;
            }
            if guard.owner_tid == tid {
                match guard.kind {
                    MutexKind::Recursive => {
                        guard.recursion = guard.recursion.saturating_add(1);
                        return SCE_OK;
                    }
                    // En PS4/PS5 (`libkernel`), tanto `SCE_PTHREAD_MUTEX_ERRORCHECK` (1) como
                    // `SCE_PTHREAD_MUTEX_ADAPTIVE` (4) devuelven `EDEADLK` inmediatamente si el
                    // mismo hilo vuelve a llamar a `lock()`, sin auto-bloquearse. Motores como
                    // Ghost of Yotei dependen de esto para wrappers recursivos con contador manual.
                    MutexKind::ErrorCheck | MutexKind::Adaptive => return SCE_KERNEL_ERROR_EDEADLK,
                    MutexKind::Normal => {
                        if engine.should_stop() {
                            return SCE_KERNEL_ERROR_ECANCELED;
                        }
                    }
                }
            }
            if engine.should_stop() {
                return SCE_KERNEL_ERROR_ECANCELED;
            }
            let slice = compute_wait_slice(deadline);
            if slice.is_zero() {
                return SCE_KERNEL_ERROR_ETIMEDOUT;
            }
            let (g, _) = self
                .cv
                .wait_timeout(guard, slice)
                .unwrap_or_else(|e| e.into_inner());
            guard = g;
        }
    }

    pub fn unlock(&self, tid: u64) -> u64 {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if guard.owner_tid == 0 {
            return SCE_OK;
        }
        if guard.owner_tid != tid && guard.kind == MutexKind::ErrorCheck {
            return SCE_KERNEL_ERROR_EPERM;
        }
        if guard.recursion > 1 {
            guard.recursion -= 1;
            return SCE_OK;
        }
        guard.owner_tid = 0;
        guard.recursion = 0;
        self.cv.notify_one();
        SCE_OK
    }

    /// Suelta temporalmente el mutex durante `cond_wait`, devolviendo la profundidad
    /// previa para restaurarla exactamente al despertar.
    fn release_for_cond_wait(&self, tid: u64) -> u32 {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if guard.owner_tid == tid {
            let depth = guard.recursion.max(1);
            guard.owner_tid = 0;
            guard.recursion = 0;
            self.cv.notify_one();
            depth
        } else {
            0
        }
    }

    fn reacquire_after_cond_wait(&self, tid: u64, depth: u32, engine: &SyncEngine) {
        if depth == 0 {
            return;
        }
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        while guard.owner_tid != 0 && guard.owner_tid != tid {
            if engine.should_stop() {
                // Durante apagado cooperativo no bloqueamos eternamente.
                return;
            }
            let (g, _) = self
                .cv
                .wait_timeout(guard, WAIT_SLICE)
                .unwrap_or_else(|e| e.into_inner());
            guard = g;
        }
        guard.owner_tid = tid;
        guard.recursion = depth;
    }

    fn wake_all(&self) {
        self.cv.notify_all();
    }
}

#[derive(Debug, Default)]
struct GuestCondInner {
    broadcast_gen: u64,
    pending_signals: u64,
}

/// Variable de condicion real del SO asociada a `ScePthreadCond` / `pthread_cond_t`.
#[derive(Debug, Default)]
pub struct GuestCond {
    state: Mutex<GuestCondInner>,
    cv: Condvar,
}

impl GuestCond {
    pub fn signal(&self) {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        guard.pending_signals = guard.pending_signals.saturating_add(1);
        self.cv.notify_one();
    }

    pub fn broadcast(&self) {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        guard.broadcast_gen = guard.broadcast_gen.saturating_add(1);
        self.cv.notify_all();
    }

    /// Despierta a todos los hilos en espera sin adquirir `self.state` (seguro durante parada).
    fn wake_all(&self) {
        self.cv.notify_all();
    }

    /// Espera en la condvar soltando `mutex` y readquiriendolo al despertar, con
    /// comprobacion cooperativa de `stop_requested` y `deadline` opcional.
    pub fn wait(
        &self,
        mutex: &GuestMutex,
        tid: u64,
        engine: &SyncEngine,
        deadline: Option<Instant>,
    ) -> u64 {
        // Capturamos la generacion actual antes de soltar el mutex del invitado para
        // evitar perder una senal enviada justo entre unlock y wait.
        let mut cond_guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let start_gen = cond_guard.broadcast_gen;
        let saved_depth = mutex.release_for_cond_wait(tid);

        let result = loop {
            if cond_guard.broadcast_gen != start_gen {
                break SCE_OK;
            }
            if cond_guard.pending_signals > 0 {
                cond_guard.pending_signals -= 1;
                break SCE_OK;
            }
            if engine.should_stop() {
                break SCE_KERNEL_ERROR_ECANCELED;
            }
            let slice = compute_wait_slice(deadline);
            if slice.is_zero() {
                break SCE_KERNEL_ERROR_ETIMEDOUT;
            }
            let (g, _) = self
                .cv
                .wait_timeout(cond_guard, slice)
                .unwrap_or_else(|e| e.into_inner());
            cond_guard = g;
        };

        drop(cond_guard);
        mutex.reacquire_after_cond_wait(tid, saved_depth, engine);
        result
    }
}

#[derive(Debug, Default)]
struct GuestRwLockInner {
    readers: u32,
    writer_tid: u64,
    waiting_writers: u32,
}

/// RwLock real del SO asociado a `ScePthreadRwlock` / `pthread_rwlock_t`.
#[derive(Debug, Default)]
pub struct GuestRwLock {
    state: Mutex<GuestRwLockInner>,
    cv: Condvar,
}

impl GuestRwLock {
    pub fn try_rdlock(&self, tid: u64) -> u64 {
        let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if g.writer_tid == 0 || g.writer_tid == tid {
            g.readers = g.readers.saturating_add(1);
            SCE_OK
        } else {
            SCE_KERNEL_ERROR_EBUSY
        }
    }

    pub fn rdlock(&self, tid: u64, engine: &SyncEngine, deadline: Option<Instant>) -> u64 {
        let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if g.writer_tid == 0 && g.waiting_writers == 0 {
                g.readers = g.readers.saturating_add(1);
                return SCE_OK;
            }
            if g.writer_tid == tid {
                g.readers = g.readers.saturating_add(1);
                return SCE_OK;
            }
            if engine.should_stop() {
                return SCE_KERNEL_ERROR_ECANCELED;
            }
            let slice = compute_wait_slice(deadline);
            if slice.is_zero() {
                return SCE_KERNEL_ERROR_ETIMEDOUT;
            }
            let (ng, _) = self
                .cv
                .wait_timeout(g, slice)
                .unwrap_or_else(|e| e.into_inner());
            g = ng;
        }
    }

    pub fn try_wrlock(&self, tid: u64) -> u64 {
        let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if g.writer_tid == 0 && g.readers == 0 {
            g.writer_tid = tid;
            SCE_OK
        } else {
            SCE_KERNEL_ERROR_EBUSY
        }
    }

    pub fn wrlock(&self, tid: u64, engine: &SyncEngine, deadline: Option<Instant>) -> u64 {
        let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
        g.waiting_writers = g.waiting_writers.saturating_add(1);
        let res = loop {
            if g.writer_tid == 0 && g.readers == 0 {
                g.writer_tid = tid;
                break SCE_OK;
            }
            if engine.should_stop() {
                break SCE_KERNEL_ERROR_ECANCELED;
            }
            let slice = compute_wait_slice(deadline);
            if slice.is_zero() {
                break SCE_KERNEL_ERROR_ETIMEDOUT;
            }
            let (ng, _) = self
                .cv
                .wait_timeout(g, slice)
                .unwrap_or_else(|e| e.into_inner());
            g = ng;
        };
        g.waiting_writers = g.waiting_writers.saturating_sub(1);
        if res != SCE_OK && g.waiting_writers == 0 {
            self.cv.notify_all();
        }
        res
    }

    pub fn unlock(&self, tid: u64) -> u64 {
        let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if g.writer_tid == tid {
            g.writer_tid = 0;
            self.cv.notify_all();
        } else if g.readers > 0 {
            g.readers -= 1;
            if g.readers == 0 {
                self.cv.notify_all();
            }
        }
        SCE_OK
    }

    fn wake_all(&self) {
        self.cv.notify_all();
    }
}

#[derive(Debug)]
struct GuestEventFlagInner {
    pattern: u64,
    canceled: bool,
    cancel_gen: u64,
}

/// EventFlag real del SO (`sceKernelCreateEflag` / `WaitEflag` / `SetEflag` / `ClearEflag`).
#[derive(Debug)]
pub struct GuestEventFlag {
    state: Mutex<GuestEventFlagInner>,
    cv: Condvar,
}

impl GuestEventFlag {
    fn new(init_pattern: u64) -> Self {
        Self {
            state: Mutex::new(GuestEventFlagInner {
                pattern: init_pattern,
                canceled: false,
                cancel_gen: 0,
            }),
            cv: Condvar::new(),
        }
    }

    pub fn set(&self, bits: u64) -> u64 {
        let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
        g.pattern |= bits;
        self.cv.notify_all();
        SCE_OK
    }

    pub fn clear(&self, bits: u64) -> u64 {
        let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
        // En PS4/PS5 `sceKernelClearEventFlag` realiza `pattern &= bits` (mascara de bits a conservar).
        g.pattern &= bits;
        SCE_OK
    }

    pub fn cancel(&self, set_pattern: u64) -> u64 {
        let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
        g.pattern = set_pattern;
        g.canceled = true;
        g.cancel_gen = g.cancel_gen.saturating_add(1);
        self.cv.notify_all();
        SCE_OK
    }

    fn matches(current: u64, bit_pattern: u64, mode: u32) -> bool {
        if bit_pattern == 0 {
            return true;
        }
        if (mode & EVF_WAITMODE_OR) != 0 {
            (current & bit_pattern) != 0
        } else {
            // AND por defecto (`EVF_WAITMODE_AND` o 0)
            (current & bit_pattern) == bit_pattern
        }
    }

    pub fn poll(&self, bit_pattern: u64, mode: u32) -> (u64, u64) {
        let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let matched_pat = g.pattern;
        if Self::matches(matched_pat, bit_pattern, mode) {
            if (mode & EVF_WAITMODE_CLEAR_ALL) != 0 {
                g.pattern = 0;
            } else if (mode & EVF_WAITMODE_CLEAR_PAT) != 0 {
                g.pattern &= !bit_pattern;
            }
            (SCE_OK, matched_pat)
        } else {
            (SCE_KERNEL_ERROR_EBUSY, matched_pat)
        }
    }

    pub fn wait(
        &self,
        bit_pattern: u64,
        mode: u32,
        engine: &SyncEngine,
        deadline: Option<Instant>,
    ) -> (u64, u64) {
        let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let start_cancel_gen = g.cancel_gen;
        loop {
            let matched_pat = g.pattern;
            if Self::matches(matched_pat, bit_pattern, mode) {
                if (mode & EVF_WAITMODE_CLEAR_ALL) != 0 {
                    g.pattern = 0;
                } else if (mode & EVF_WAITMODE_CLEAR_PAT) != 0 {
                    g.pattern &= !bit_pattern;
                }
                return (SCE_OK, matched_pat);
            }
            if g.cancel_gen != start_cancel_gen {
                return (SCE_KERNEL_ERROR_ECANCELED, g.pattern);
            }
            if engine.should_stop() {
                return (SCE_KERNEL_ERROR_ECANCELED, g.pattern);
            }
            let slice = compute_wait_slice(deadline);
            if slice.is_zero() {
                return (SCE_KERNEL_ERROR_ETIMEDOUT, g.pattern);
            }
            let (ng, _) = self
                .cv
                .wait_timeout(g, slice)
                .unwrap_or_else(|e| e.into_inner());
            g = ng;
        }
    }

    fn wake_all(&self) {
        self.cv.notify_all();
    }
}

#[derive(Debug)]
struct GuestSemaInner {
    count: i32,
    max_count: i32,
    cancel_gen: u64,
}

/// Semaforo real del SO (`sceKernelCreateSema` / `WaitSema` / `SignalSema`).
#[derive(Debug)]
pub struct GuestSema {
    state: Mutex<GuestSemaInner>,
    cv: Condvar,
}

impl GuestSema {
    fn new(init_count: i32, max_count: i32) -> Self {
        Self {
            state: Mutex::new(GuestSemaInner {
                count: init_count.max(0),
                max_count: max_count.max(1),
                cancel_gen: 0,
            }),
            cv: Condvar::new(),
        }
    }

    pub fn signal(&self, count: i32) -> u64 {
        let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let add = count.max(1);
        g.count = g.count.saturating_add(add).min(g.max_count);
        self.cv.notify_all();
        SCE_OK
    }

    pub fn cancel(&self, set_count: i32) -> u64 {
        let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
        g.count = set_count.max(0);
        g.cancel_gen = g.cancel_gen.saturating_add(1);
        self.cv.notify_all();
        SCE_OK
    }

    pub fn poll(&self, need: i32) -> u64 {
        let req = need.max(1);
        let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if g.count >= req {
            g.count -= req;
            SCE_OK
        } else {
            SCE_KERNEL_ERROR_EBUSY
        }
    }

    pub fn wait(&self, need: i32, engine: &SyncEngine, deadline: Option<Instant>) -> u64 {
        let req = need.max(1);
        let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let start_cancel_gen = g.cancel_gen;
        loop {
            if g.count >= req {
                g.count -= req;
                return SCE_OK;
            }
            if g.cancel_gen != start_cancel_gen {
                return SCE_KERNEL_ERROR_ECANCELED;
            }
            if engine.should_stop() {
                return SCE_KERNEL_ERROR_ECANCELED;
            }
            let slice = compute_wait_slice(deadline);
            if slice.is_zero() {
                return SCE_KERNEL_ERROR_ETIMEDOUT;
            }
            let (ng, _) = self
                .cv
                .wait_timeout(g, slice)
                .unwrap_or_else(|e| e.into_inner());
            g = ng;
        }
    }

    fn wake_all(&self) {
        self.cv.notify_all();
    }
}

/// Evento compatible con `SceKernelEvent` / FreeBSD `struct kevent` (32 bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct SceKernelEventRaw {
    pub ident: u64,
    pub filter: i16,
    pub flags: u16,
    pub fflags: u32,
    pub data: i64,
    pub udata: u64,
}

#[derive(Debug, Clone)]
struct EqueueRegisteredEvent {
    ident: u64,
    filter: i16,
    udata: u64,
    /// Contador de disparos pendientes: evita perder eventos GPU/Display cuando varios
    /// `SubmitDcb`/`SubmitAcb`/`SetFlip` ocurren antes del siguiente `sceKernelWaitEqueue`.
    pending_triggers: u64,
}

#[derive(Debug, Default)]
struct GuestEqueueInner {
    events: BTreeMap<(i16, u64), EqueueRegisteredEvent>,
    deleted: bool,
}

/// Cola de eventos real del SO (`sceKernelCreateEqueue` / `WaitEqueue` / `UserEvent`).
/// Permite que los hilos trabajadores bloqueen realmente en el SO esperando eventos
/// disparados (`sceKernelTriggerUserEvent`) en lugar de girar consumiendo presupuesto HLE.
#[derive(Debug)]
pub struct GuestEqueue {
    state: Mutex<GuestEqueueInner>,
    cv: Condvar,
}

impl GuestEqueue {
    pub const EVFILT_USER: i16 = -11;
    /// Filtro de eventos de finalizacion de comandos GPU / EOP (`sceAgcDriverAddEqEvent`).
    pub const EVFILT_GRAPHICS_CORE: i16 = -14;
    /// Filtro de eventos de presentacion/flip y vblank (`libSceVideoOut`).
    pub const EVFILT_DISPLAY: i16 = -15;

    pub fn new() -> Self {
        Self {
            state: Mutex::new(GuestEqueueInner::default()),
            cv: Condvar::new(),
        }
    }

    /// Registra un evento generico (user, GPU EOP o flip/vblank de VideoOut) en la cola.
    /// Permite despertar hilos bloqueados en `sceKernelWaitEqueue` sin sostener el lock del dispatcher.
    pub fn add_event(&self, filter: i16, ident: u64, udata: u64) -> u64 {
        let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
        g.events.insert(
            (filter, ident),
            EqueueRegisteredEvent {
                ident,
                filter,
                udata,
                pending_triggers: 0,
            },
        );
        SCE_OK
    }

    /// Elimina un evento registrado por `(filter, ident)`.
    pub fn delete_event(&self, filter: i16, ident: u64) -> u64 {
        let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
        g.events.remove(&(filter, ident));
        SCE_OK
    }

    /// Dispara un evento `(filter, ident)` y despierta a todos los hilos esperando en esta `GuestEqueue`.
    pub fn trigger_event(&self, filter: i16, ident: u64, udata: u64) -> u64 {
        let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let entry = g
            .events
            .entry((filter, ident))
            .or_insert(EqueueRegisteredEvent {
                ident,
                filter,
                udata,
                pending_triggers: 0,
            });
        if udata != 0 {
            entry.udata = udata;
        }
        entry.pending_triggers = entry.pending_triggers.saturating_add(1);
        self.cv.notify_all();
        SCE_OK
    }

    pub fn add_user_event(&self, id: i32) -> u64 {
        self.add_event(Self::EVFILT_USER, id as i64 as u64, 0)
    }

    pub fn delete_user_event(&self, id: i32) -> u64 {
        self.delete_event(Self::EVFILT_USER, id as i64 as u64)
    }

    pub fn trigger_user_event(&self, id: i32, udata: u64) -> u64 {
        self.trigger_event(Self::EVFILT_USER, id as i64 as u64, udata)
    }

    pub fn mark_deleted(&self) {
        let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
        g.deleted = true;
        self.cv.notify_all();
    }

    pub fn wait(
        &self,
        max_events: usize,
        engine: &SyncEngine,
        deadline: Option<Instant>,
    ) -> (u64, Vec<SceKernelEventRaw>) {
        let cap = max_events.max(1);
        let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            let mut ready = Vec::new();
            for ev in g.events.values_mut() {
                if ev.pending_triggers > 0 && ready.len() < cap {
                    ready.push(SceKernelEventRaw {
                        ident: ev.ident,
                        filter: ev.filter,
                        flags: 0,
                        fflags: 0,
                        data: ev.pending_triggers as i64,
                        udata: ev.udata,
                    });
                    // Consumimos un disparo pendiente sin perder notificaciones acumuladas.
                    ev.pending_triggers -= 1;
                }
            }
            if !ready.is_empty() {
                return (SCE_OK, ready);
            }
            if g.deleted || engine.should_stop() {
                return (SCE_KERNEL_ERROR_ECANCELED, Vec::new());
            }
            let slice = compute_wait_slice(deadline);
            if slice.is_zero() {
                return (SCE_KERNEL_ERROR_ETIMEDOUT, Vec::new());
            }
            let (ng, _) = self
                .cv
                .wait_timeout(g, slice)
                .unwrap_or_else(|e| e.into_inner());
            g = ng;
        }
    }

    fn wake_all(&self) {
        self.cv.notify_all();
    }
}

fn compute_wait_slice(deadline: Option<Instant>) -> Duration {
    match deadline {
        None => WAIT_SLICE,
        Some(dl) => {
            let now = Instant::now();
            if now >= dl {
                Duration::ZERO
            } else {
                (dl - now).min(WAIT_SLICE)
            }
        }
    }
}

// ---------------------------------------------------------------------------
// SyncEngine: registro concurrente central sin locks retenidos durante esperas
// ---------------------------------------------------------------------------

/// Registro thread-safe de todas las primitivas de sincronizacion y control cooperativo.
#[derive(Debug)]
pub struct SyncEngine {
    /// Bandera atomica de apagado cooperativo (`--timeout-ms`, limite HLE o cierre del host).
    pub stop_requested: AtomicBool,
    /// Fase 11: bandera atomica lock-free para consultar `hle_call_limit_reached` desde
    /// `yotei_runtime_hle_limit_reached` sin readquirir `Mutex<HleDispatcher>` en el camino caliente.
    pub hle_limit_reached: AtomicBool,
    /// Timeout maximo en milisegundos para la sonda actual (`0` = sin timeout).
    timeout_ms: AtomicU64,
    /// Epoca monotona inmutable para calcular expiracion de `--timeout-ms` sin mutex.
    epoch: Instant,
    /// Deadline de la sonda en nanosegundos desde `epoch` (`0` = sin timeout).
    probe_deadline_ns: AtomicU64,
    /// `true` cuando el host habilito hilos Win32 reales (`--threads`).
    threads_enabled: AtomicBool,
    /// `true` cuando `max_hle_calls == 0` y se permite despachar NIDs calientes sin `Mutex<HleDispatcher>`.
    fast_path_allowed: AtomicBool,
    /// Siguiente `guest_tid` unico para hilos secundarios (`0x5053_3500_0000_0002`, ...).
    next_guest_tid: AtomicU64,
    /// Siguiente handle sintetico para Eflag/Sema (`0x4000_0001`, ...).
    next_sync_handle: AtomicU64,
    /// Hooks FFI del host C++ para lanzar/unir hilos y consultar TLS/TID por hilo.
    host_hooks: Mutex<ThreadHostHooks>,
    /// Copias atomicas lock-free de `current_tid_fn` y `user_ctx` para el camino caliente HLE.
    fast_current_tid_fn: AtomicUsize,
    fast_user_ctx: AtomicUsize,
    /// Mapas de primitivas reales por direccion/handle invitado (`RwLock` en mutexes para lecturas paralelas).
    mutexes: RwLock<BTreeMap<u64, Arc<GuestMutex>>>,
    mutex_attr_types: Mutex<BTreeMap<u64, MutexKind>>,
    conds: Mutex<BTreeMap<u64, Arc<GuestCond>>>,
    rwlocks: Mutex<BTreeMap<u64, Arc<GuestRwLock>>>,
    eflags: Mutex<BTreeMap<u64, Arc<GuestEventFlag>>>,
    semas: Mutex<BTreeMap<u64, Arc<GuestSema>>>,
    equeues: Mutex<BTreeMap<u64, Arc<GuestEqueue>>>,
    /// Metadatos por hilo: nombres, pilas de atributos y claves `pthread_key_*` privadas por TID.
    thread_names: Mutex<BTreeMap<u64, String>>,
    thread_attr_stacks: Mutex<BTreeMap<u64, usize>>,
    pthread_specifics: Mutex<BTreeMap<(u64, u32), u64>>,
    /// Estadisticas de sincronizacion para telemetria forense.
    pub real_threads_spawned: AtomicU64,
    pub real_threads_joined: AtomicU64,
    pub mutex_locks_total: AtomicU64,
    pub cond_waits_total: AtomicU64,
    pub eflag_waits_total: AtomicU64,
    pub sema_waits_total: AtomicU64,
    pub sleeps_total: AtomicU64,
    pub fast_dispatches_total: AtomicU64,
}

impl Default for SyncEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl SyncEngine {
    pub fn new() -> Self {
        let mut names = BTreeMap::new();
        names.insert(0x5053_3500_0000_0001, "yotei_main".to_owned());
        Self {
            stop_requested: AtomicBool::new(false),
            hle_limit_reached: AtomicBool::new(false),
            timeout_ms: AtomicU64::new(0),
            epoch: Instant::now(),
            probe_deadline_ns: AtomicU64::new(0),
            threads_enabled: AtomicBool::new(false),
            fast_path_allowed: AtomicBool::new(false),
            next_guest_tid: AtomicU64::new(0x5053_3500_0000_0002),
            next_sync_handle: AtomicU64::new(0x4000_0001),
            host_hooks: Mutex::new(ThreadHostHooks::default()),
            fast_current_tid_fn: AtomicUsize::new(0),
            fast_user_ctx: AtomicUsize::new(0),
            mutexes: RwLock::new(BTreeMap::new()),
            mutex_attr_types: Mutex::new(BTreeMap::new()),
            conds: Mutex::new(BTreeMap::new()),
            rwlocks: Mutex::new(BTreeMap::new()),
            eflags: Mutex::new(BTreeMap::new()),
            semas: Mutex::new(BTreeMap::new()),
            equeues: Mutex::new(BTreeMap::new()),
            thread_names: Mutex::new(names),
            thread_attr_stacks: Mutex::new(BTreeMap::new()),
            pthread_specifics: Mutex::new(BTreeMap::new()),
            real_threads_spawned: AtomicU64::new(0),
            real_threads_joined: AtomicU64::new(0),
            mutex_locks_total: AtomicU64::new(0),
            cond_waits_total: AtomicU64::new(0),
            eflag_waits_total: AtomicU64::new(0),
            sema_waits_total: AtomicU64::new(0),
            sleeps_total: AtomicU64::new(0),
            fast_dispatches_total: AtomicU64::new(0),
        }
    }

    pub fn set_host_hooks(&self, hooks: ThreadHostHooks, enable_threads: bool) {
        let mut g = self.host_hooks.lock().unwrap_or_else(|e| e.into_inner());
        *g = hooks;
        let tid_fn_addr = hooks.current_tid_fn.map(|f| f as usize).unwrap_or(0);
        self.fast_user_ctx
            .store(hooks.user_ctx as usize, Ordering::Release);
        self.fast_current_tid_fn
            .store(tid_fn_addr, Ordering::Release);
        self.threads_enabled
            .store(enable_threads && hooks.spawn_fn.is_some(), Ordering::Release);
    }

    pub fn host_hooks(&self) -> ThreadHostHooks {
        *self.host_hooks.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn threads_enabled(&self) -> bool {
        self.threads_enabled.load(Ordering::Acquire)
    }

    /// Habilita el fast-path lock-free para NIDs calientes cuando `max_hle_calls == 0` y `--threads`.
    pub fn set_fast_path_allowed(&self, allowed: bool) {
        self.fast_path_allowed.store(allowed, Ordering::Release);
    }

    pub fn fast_path_allowed(&self) -> bool {
        self.fast_path_allowed.load(Ordering::Acquire) && self.threads_enabled()
    }

    /// Microsegundos monotonos desde el arranque del `SyncEngine` (100% lock-free).
    pub fn elapsed_micros(&self) -> u64 {
        self.epoch.elapsed().as_micros().min(u64::MAX as u128) as u64
    }

    pub fn reset_probe_timing(&self, timeout_ms: u64) {
        self.stop_requested.store(false, Ordering::Release);
        self.hle_limit_reached.store(false, Ordering::Release);
        self.timeout_ms.store(timeout_ms, Ordering::Release);
        let deadline_ns = if timeout_ms > 0 {
            let now_ns = self.epoch.elapsed().as_nanos().min(u64::MAX as u128) as u64;
            now_ns.saturating_add(timeout_ms.saturating_mul(1_000_000))
        } else {
            0
        };
        self.probe_deadline_ns.store(deadline_ns, Ordering::Release);
    }

    pub fn set_timeout_ms(&self, timeout_ms: u64) {
        self.timeout_ms.store(timeout_ms, Ordering::Release);
        let deadline_ns = if timeout_ms > 0 {
            let now_ns = self.epoch.elapsed().as_nanos().min(u64::MAX as u128) as u64;
            now_ns.saturating_add(timeout_ms.saturating_mul(1_000_000))
        } else {
            0
        };
        self.probe_deadline_ns.store(deadline_ns, Ordering::Release);
    }

    /// Activa `stop_requested` y despierta inmediatamente todas las primitivas en espera.
    pub fn request_stop(&self) {
        self.stop_requested.store(true, Ordering::Release);
        self.wake_all_waiters();
    }

    /// Comprueba si se solicito apagado cooperativo o si expiro `--timeout-ms` (100% lock-free).
    pub fn should_stop(&self) -> bool {
        if self.stop_requested.load(Ordering::Acquire) {
            return true;
        }
        let deadline_ns = self.probe_deadline_ns.load(Ordering::Acquire);
        if deadline_ns > 0 {
            let now_ns = self.epoch.elapsed().as_nanos().min(u64::MAX as u128) as u64;
            if now_ns >= deadline_ns {
                // Solo marcamos `stop_requested` sin adquirir locks (evita auto-deadlock si
                // el invocador ya sostiene `GuestCond::state` u otro mutex de primitiva).
                self.stop_requested.store(true, Ordering::Release);
                return true;
            }
        }
        false
    }

    /// Despierta a todos los hilos dormidos en mutexes, condvars, rwlocks, eflags o semaforos.
    pub fn wake_all_waiters(&self) {
        for m in self
            .mutexes
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .values()
        {
            m.wake_all();
        }
        for c in self
            .conds
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
        {
            c.wake_all();
        }
        for rw in self
            .rwlocks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
        {
            rw.wake_all();
        }
        for ef in self
            .eflags
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
        {
            ef.wake_all();
        }
        for s in self
            .semas
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
        {
            s.wake_all();
        }
        for eq in self
            .equeues
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
        {
            eq.wake_all();
        }
    }

    /// Consulta el `guest_tid` del hilo actual mediante el hook de `VehGuard` (100% lock-free).
    pub fn current_guest_tid(&self, fallback: u64) -> u64 {
        let fn_addr = self.fast_current_tid_fn.load(Ordering::Acquire);
        if fn_addr != 0 {
            let f: unsafe extern "C" fn(*mut c_void) -> u64 = unsafe { std::mem::transmute(fn_addr) };
            let user_ctx = self.fast_user_ctx.load(Ordering::Acquire) as *mut c_void;
            let tid = unsafe { f(user_ctx) };
            if tid != 0 {
                return tid;
            }
        }
        fallback
    }

    /// Indica si el host registro un hook `call_sysv_fn` capaz de expandir chunks AGC.
    #[inline]
    pub fn has_call_sysv(&self) -> bool {
        self.host_hooks().call_sysv_fn.is_some()
    }

    /// Invoca una funcion invitada SysV AMD64 (`entry_rip(rdi, rsi, rdx, rcx)`) usando el
    /// hook `call_sysv_fn` del host. Debe llamarse SIEMPRE fuera de `Mutex<HleDispatcher>`.
    pub fn call_sysv(
        &self,
        entry_rip: u64,
        rdi: u64,
        rsi: u64,
        rdx: u64,
        rcx: u64,
    ) -> Option<u64> {
        let hooks = self.host_hooks();
        let f = hooks.call_sysv_fn?;
        if entry_rip < 0x10000 {
            return None;
        }
        Some(unsafe { f(entry_rip, rdi, rsi, rdx, rcx, hooks.user_ctx) })
    }

    /// Consulta la direccion de `errno` privado (`fs:[0x30]`) del hilo actual.
    pub fn current_errno_addr(&self, fallback: u64) -> u64 {
        let hooks = self.host_hooks();
        if let Some(f) = hooks.current_errno_fn {
            let addr = unsafe { f(hooks.user_ctx) };
            if addr != 0 {
                return addr;
            }
        }
        fallback
    }

    /// Consulta `dtv[module_id]` del `TlsContext` privado del hilo actual.
    pub fn current_dtv_entry(&self, module_id: u64) -> Option<u64> {
        let hooks = self.host_hooks();
        if let Some(f) = hooks.current_dtv_fn {
            let base = unsafe { f(module_id, hooks.user_ctx) };
            if base != 0 {
                return Some(base);
            }
        }
        None
    }

    pub fn alloc_guest_tid(&self) -> u64 {
        self.next_guest_tid.fetch_add(1, Ordering::Relaxed)
    }

    pub fn alloc_sync_handle(&self) -> u64 {
        self.next_sync_handle.fetch_add(1, Ordering::Relaxed)
    }

    pub fn register_thread_name(&self, tid: u64, name: String) {
        self.thread_names
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(tid, name);
    }

    pub fn get_thread_name(&self, tid: u64) -> String {
        self.thread_names
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&tid)
            .cloned()
            .unwrap_or_else(|| "yotei_worker".to_owned())
    }

    pub fn set_attr_stack_size(&self, attr_key: u64, size: usize) {
        if attr_key != 0 {
            self.thread_attr_stacks
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(attr_key, size);
        }
    }

    pub fn get_attr_stack_size(&self, attr_key: u64) -> usize {
        if attr_key == 0 {
            return 0;
        }
        self.thread_attr_stacks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&attr_key)
            .copied()
            .unwrap_or(0)
    }

    pub fn remove_attr_stack_size(&self, attr_key: u64) {
        if attr_key != 0 {
            self.thread_attr_stacks
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&attr_key);
        }
    }

    pub fn set_pthread_specific(&self, tid: u64, key: u32, val: u64) {
        self.pthread_specifics
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert((tid, key), val);
    }

    pub fn get_pthread_specific(&self, tid: u64, key: u32) -> u64 {
        self.pthread_specifics
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&(tid, key))
            .copied()
            .unwrap_or(0)
    }

    pub fn delete_pthread_key(&self, key: u32) {
        let mut map = self
            .pthread_specifics
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        map.retain(|&(_, k), _| k != key);
    }

    // --- Atributos y objetos Mutex ---

    pub fn set_mutex_attr_type(&self, attr_key: u64, kind: MutexKind) {
        if attr_key != 0 {
            self.mutex_attr_types
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(attr_key, kind);
        }
    }

    pub fn get_mutex_attr_type(&self, attr_key: u64) -> MutexKind {
        if attr_key == 0 {
            return MutexKind::Normal;
        }
        self.mutex_attr_types
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&attr_key)
            .copied()
            .unwrap_or(MutexKind::Normal)
    }

    pub fn remove_mutex_attr(&self, attr_key: u64) {
        if attr_key != 0 {
            self.mutex_attr_types
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&attr_key);
        }
    }

    pub fn create_mutex(&self, key: u64, kind: MutexKind) -> Arc<GuestMutex> {
        let m = Arc::new(GuestMutex::new(kind));
        self.mutexes
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key, Arc::clone(&m));
        m
    }

    pub fn get_mutex(&self, key: u64) -> Option<Arc<GuestMutex>> {
        self.mutexes
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(&key)
            .cloned()
    }

    pub fn get_or_create_mutex(&self, key: u64) -> Arc<GuestMutex> {
        // Camino rapido de solo lectura: evita bloqueo exclusivo entre los 36 hilos invitados.
        if let Some(existing) = self.get_mutex(key) {
            return existing;
        }
        let mut map = self.mutexes.write().unwrap_or_else(|e| e.into_inner());
        Arc::clone(
            map.entry(key)
                .or_insert_with(|| Arc::new(GuestMutex::new(MutexKind::Normal))),
        )
    }

    pub fn destroy_mutex(&self, key: u64) {
        if let Some(m) = self
            .mutexes
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&key)
        {
            m.wake_all();
        }
    }

    // --- Condvar ---

    pub fn create_cond(&self, key: u64) -> Arc<GuestCond> {
        let c = Arc::new(GuestCond::default());
        self.conds
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key, Arc::clone(&c));
        c
    }

    pub fn get_or_create_cond(&self, key: u64) -> Arc<GuestCond> {
        let mut map = self.conds.lock().unwrap_or_else(|e| e.into_inner());
        Arc::clone(map.entry(key).or_insert_with(|| Arc::new(GuestCond::default())))
    }

    pub fn destroy_cond(&self, key: u64) {
        if let Some(c) = self
            .conds
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&key)
        {
            c.broadcast();
        }
    }

    // --- RwLock ---

    pub fn create_rwlock(&self, key: u64) -> Arc<GuestRwLock> {
        let rw = Arc::new(GuestRwLock::default());
        self.rwlocks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key, Arc::clone(&rw));
        rw
    }

    pub fn get_or_create_rwlock(&self, key: u64) -> Arc<GuestRwLock> {
        let mut map = self.rwlocks.lock().unwrap_or_else(|e| e.into_inner());
        Arc::clone(
            map.entry(key)
                .or_insert_with(|| Arc::new(GuestRwLock::default())),
        )
    }

    pub fn destroy_rwlock(&self, key: u64) {
        if let Some(rw) = self
            .rwlocks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&key)
        {
            rw.wake_all();
        }
    }

    // --- EventFlag ---

    pub fn create_eflag(&self, init_pattern: u64) -> u64 {
        let handle = self.alloc_sync_handle();
        let ef = Arc::new(GuestEventFlag::new(init_pattern));
        self.eflags
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(handle, ef);
        handle
    }

    pub fn get_eflag(&self, handle: u64) -> Option<Arc<GuestEventFlag>> {
        self.eflags
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&handle)
            .cloned()
    }

    pub fn destroy_eflag(&self, handle: u64) {
        if let Some(ef) = self
            .eflags
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&handle)
        {
            ef.cancel(0);
        }
    }

    // --- Semaforo ---

    pub fn create_sema(&self, init_count: i32, max_count: i32) -> u64 {
        let handle = self.alloc_sync_handle();
        let s = Arc::new(GuestSema::new(init_count, max_count));
        self.semas
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(handle, s);
        handle
    }

    pub fn get_sema(&self, handle: u64) -> Option<Arc<GuestSema>> {
        self.semas
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&handle)
            .cloned()
    }

    pub fn destroy_sema(&self, handle: u64) {
        if let Some(s) = self
            .semas
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&handle)
        {
            s.cancel(0);
        }
    }

    // --- EventQueue (`sceKernel*Equeue` / `UserEvent`) ---

    pub fn create_equeue(&self) -> u64 {
        let handle = self.alloc_sync_handle();
        let eq = Arc::new(GuestEqueue::new());
        self.equeues
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(handle, eq);
        handle
    }

    pub fn get_equeue(&self, handle: u64) -> Option<Arc<GuestEqueue>> {
        self.equeues
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&handle)
            .cloned()
    }

    pub fn destroy_equeue(&self, handle: u64) {
        if let Some(eq) = self
            .equeues
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&handle)
        {
            eq.mark_deleted();
        }
    }

    /// Espera cooperativa en rebanadas de 5 ms comprobando `stop_requested`.
    /// Si el invitado pide dormir (p. ej. `sceKernelUsleep(1000)` = 1 ms), cede CPU
    /// realmente al SO para que otros hilos trabajadores avancen.
    pub fn sleep_cooperative(&self, duration: Duration) -> u64 {
        self.sleeps_total.fetch_add(1, Ordering::Relaxed);
        if duration.is_zero() {
            std::thread::yield_now();
            return SCE_OK;
        }
        let deadline = Instant::now() + duration;
        loop {
            if self.should_stop() {
                return SCE_OK;
            }
            let now = Instant::now();
            if now >= deadline {
                return SCE_OK;
            }
            let rem = deadline - now;
            let step = rem.min(WAIT_SLICE);
            win_hires_timer::sleep_precise(step);
        }
    }
}

/// Resuelve la clave estable de un objeto `ScePthreadMutex`/`Cond`/`Rwlock`/`*Attr`:
/// si `*ptr_addr > 0x10000` (puntero al bloque de 128 B de `GuestAllocator`), usa ese
/// valor para que copias del handle apunten a la misma primitiva real; en caso contrario
/// (inicializadores estaticos en 0) usa `ptr_addr`.
pub fn resolve_sync_object_key(ptr_addr: u64) -> u64 {
    if ptr_addr == 0 {
        return 0;
    }
    let deref = unsafe { std::ptr::read_unaligned(ptr_addr as usize as *const u64) };
    if deref > 0x10000 {
        deref
    } else {
        ptr_addr
    }
}

/// Operacion bloqueante diferida para ejecutarse FUERA del `Mutex<HleDispatcher>`.
///
/// Esto garantiza que ningun hilo que espera en un mutex, condvar, rwlock, event flag,
/// semaforo, `usleep`/`nanosleep`, `scePthreadJoin` o `scePthreadExit` retenga nunca
/// el lock global del despachador, evitando deadlocks entre hilos invitados.
#[derive(Debug)]
pub enum PendingBlockingOp {
    MutexLock {
        engine: Arc<SyncEngine>,
        mutex: Arc<GuestMutex>,
        tid: u64,
        deadline: Option<Instant>,
    },
    CondWait {
        engine: Arc<SyncEngine>,
        cond: Arc<GuestCond>,
        mutex: Arc<GuestMutex>,
        tid: u64,
        deadline: Option<Instant>,
    },
    RwLockRdlock {
        engine: Arc<SyncEngine>,
        rwlock: Arc<GuestRwLock>,
        tid: u64,
        deadline: Option<Instant>,
    },
    RwLockWrlock {
        engine: Arc<SyncEngine>,
        rwlock: Arc<GuestRwLock>,
        tid: u64,
        deadline: Option<Instant>,
    },
    EflagWait {
        engine: Arc<SyncEngine>,
        eflag: Arc<GuestEventFlag>,
        bit_pattern: u64,
        mode: u32,
        result_pat_ptr: u64,
        deadline: Option<Instant>,
    },
    SemaWait {
        engine: Arc<SyncEngine>,
        sema: Arc<GuestSema>,
        need: i32,
        deadline: Option<Instant>,
    },
    EqueueWait {
        engine: Arc<SyncEngine>,
        equeue: Arc<GuestEqueue>,
        events_ptr: u64,
        max_events: usize,
        out_count_ptr: u64,
        deadline: Option<Instant>,
    },
    Sleep {
        engine: Arc<SyncEngine>,
        duration: Duration,
    },
    Yield,
    ThreadJoin {
        engine: Arc<SyncEngine>,
        target_tid: u64,
        out_retval_ptr: u64,
    },
    ThreadExit {
        engine: Arc<SyncEngine>,
        retval: u64,
    },
    /// Fase 10: decodificacion H.264/HEVC (`libSceVideodec2`) fuera de `Mutex<HleDispatcher>`.
    Videodec2Decode(crate::videodec2::Videodec2DecodeJob),
    /// Fase 11: expansion de chunk de `sce::Agc::CommandBuffer` via callback SysV `[cmdbuf+0x20]`
    /// y escritura diferida del paquete PM4, siempre FUERA de `Mutex<HleDispatcher>` (BLK-015).
    AgcExpandAndEmit(crate::agc::AgcExpandJob),
    /// Fase 12: envio no bloqueante de bloques PCM de `libSceAudioOut2` hacia WASAPI fuera de lock.
    AudioOut2Push(crate::audio_out2::AudioOut2PushJob),
    /// Fase 13: decodificacion ATRAC9 de `libSceAjm` fuera de `Mutex<HleDispatcher>` (BLK-015).
    AjmDecode(crate::ajm::AjmDecodeJob),
    /// Fase 20: ejecucion de lecturas y marcadores APR fuera de `Mutex<HleDispatcher>`.
    AprExecute(crate::vfs::AprExecuteJob),
    /// Fase 25: operaciones de E/S y metadatos VFS fuera de `Mutex<HleDispatcher>`.
    VfsOpen(crate::vfs::VfsOpenJob),
    VfsRead(crate::vfs::VfsReadJob),
    VfsStat(crate::vfs::VfsStatJob),
    AprResolve(crate::vfs::AprResolveJob),
    VfsAioRead(crate::vfs::VfsAioReadJob),
}

impl PendingBlockingOp {
    /// Ejecuta la operacion bloqueante real en el SO sin retener locks del despachador.
    pub fn execute(self) -> u64 {
        match self {
            Self::MutexLock {
                engine,
                mutex,
                tid,
                deadline,
            } => {
                engine.mutex_locks_total.fetch_add(1, Ordering::Relaxed);
                mutex.lock(tid, &engine, deadline)
            }
            Self::CondWait {
                engine,
                cond,
                mutex,
                tid,
                deadline,
            } => {
                engine.cond_waits_total.fetch_add(1, Ordering::Relaxed);
                cond.wait(&mutex, tid, &engine, deadline)
            }
            Self::RwLockRdlock {
                engine,
                rwlock,
                tid,
                deadline,
            } => rwlock.rdlock(tid, &engine, deadline),
            Self::RwLockWrlock {
                engine,
                rwlock,
                tid,
                deadline,
            } => rwlock.wrlock(tid, &engine, deadline),
            Self::EflagWait {
                engine,
                eflag,
                bit_pattern,
                mode,
                result_pat_ptr,
                deadline,
            } => {
                engine.eflag_waits_total.fetch_add(1, Ordering::Relaxed);
                let (rc, pat) = eflag.wait(bit_pattern, mode, &engine, deadline);
                if result_pat_ptr != 0 {
                    unsafe {
                        std::ptr::write_unaligned(result_pat_ptr as usize as *mut u64, pat);
                    }
                }
                rc
            }
            Self::SemaWait {
                engine,
                sema,
                need,
                deadline,
            } => {
                engine.sema_waits_total.fetch_add(1, Ordering::Relaxed);
                sema.wait(need, &engine, deadline)
            }
            Self::EqueueWait {
                engine,
                equeue,
                events_ptr,
                max_events,
                out_count_ptr,
                deadline,
            } => {
                let (rc, ready) = equeue.wait(max_events, &engine, deadline);
                if rc == SCE_OK {
                    if events_ptr != 0 {
                        let dst = events_ptr as usize as *mut SceKernelEventRaw;
                        for (i, ev) in ready.iter().enumerate() {
                            unsafe {
                                std::ptr::write_unaligned(dst.add(i), *ev);
                            }
                        }
                    }
                    if out_count_ptr != 0 {
                        unsafe {
                            std::ptr::write_unaligned(
                                out_count_ptr as usize as *mut i32,
                                ready.len() as i32,
                            );
                        }
                    }
                } else if out_count_ptr != 0 {
                    unsafe {
                        std::ptr::write_unaligned(out_count_ptr as usize as *mut i32, 0);
                    }
                }
                rc
            }
            Self::Sleep { engine, duration } => engine.sleep_cooperative(duration),
            Self::Yield => {
                std::thread::yield_now();
                SCE_OK
            }
            Self::ThreadJoin {
                engine,
                target_tid,
                out_retval_ptr,
            } => {
                let hooks = engine.host_hooks();
                if let Some(join_fn) = hooks.join_fn {
                    let mut retval: u64 = 0;
                    // Convencion C de `GuestThreadManager::ffi_join_callback`: `0` = exito, `< 0` = error.
                    let rc = unsafe { join_fn(target_tid, &mut retval as *mut u64, hooks.user_ctx) };
                    if rc == 0 {
                        engine.real_threads_joined.fetch_add(1, Ordering::Relaxed);
                        if out_retval_ptr != 0 {
                            unsafe {
                                std::ptr::write_unaligned(
                                    out_retval_ptr as usize as *mut u64,
                                    retval,
                                );
                            }
                        }
                        SCE_OK
                    } else if engine.should_stop() {
                        SCE_KERNEL_ERROR_ECANCELED
                    } else {
                        SCE_KERNEL_ERROR_ESRCH
                    }
                } else {
                    if out_retval_ptr != 0 {
                        unsafe {
                            std::ptr::write_unaligned(out_retval_ptr as usize as *mut u64, 0);
                        }
                    }
                    SCE_OK
                }
            }
            Self::ThreadExit { engine, retval } => {
                // Soltamos cualquier lock antes de pedir salida limpia via VEH del hilo actual.
                let hooks = engine.host_hooks();
                if let Some(exit_fn) = hooks.exit_thread_fn {
                    unsafe {
                        exit_fn(retval, hooks.user_ctx);
                    }
                }
                retval
            }
            Self::Videodec2Decode(job) => job.execute(),
            Self::AgcExpandAndEmit(job) => job.execute(),
            Self::AudioOut2Push(job) => job.execute(),
            Self::AjmDecode(job) => job.execute(),
            Self::AprExecute(job) => job.execute(),
            Self::VfsOpen(job) => job.execute(),
            Self::VfsRead(job) => job.execute(),
            Self::VfsStat(job) => job.execute(),
            Self::AprResolve(job) => job.execute(),
            Self::VfsAioRead(job) => job.execute(),
        }
    }
}

