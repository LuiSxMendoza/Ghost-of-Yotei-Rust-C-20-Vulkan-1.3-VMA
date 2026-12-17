//! Despachador HLE por par `(modulo, nid)` para modulos `libSce*`, `libkernel` y `libc` de PS5.
//!
//! En PS5 las llamadas importadas se enlazan por NID (`<11 base64>#<X>#<Y>`).
//! El despachador normaliza el hash base64 de 11 caracteres, busca el handler
//! especifico en la tabla del modulo y, si aun no existe implementacion
//! dedicada, aplica un fallback seguro que contabiliza el aviso y devuelve `0`
//! (`SCE_OK`). En Fase 5 `HleRuntimeState` integra:
//! - `GuestAllocator` (`VirtualAlloc` + RAII) para heap invitado y globals.
//! - Estado real de hilos/sincronizacion (`pthread_mutex*`, `rwlock`, `cond`,
//!   `pthread_key_*`, `atexit`/`__cxa_atexit`, `mspace` y reloj monotono).
//! - Tabla DTV por `module_id` sincronizada con `TlsContext` para `__tls_get_addr`.
//! - Detector de bucles sin progreso para sondas `--boot-probe` acotadas.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use crate::agc::AgcState;
use crate::audio_out2::AudioOut2State;
use crate::guest_heap::GuestAllocator;
use crate::sync::{PendingBlockingOp, SyncEngine};
use crate::vfs::ReadOnlyVfs;
use crate::video_out::VideoOutState;
use crate::videodec2::Videodec2State;

/// Capacidad por defecto del bufer circular de traza HLE.
///
/// Un bufer circular (ring buffer) de tamano fijo mantiene siempre la ventana
/// exacta de las ultimas N llamadas ejecutadas justo antes de una parada o fallo,
/// descartando las mas antiguas cuando se superan las 64 llamadas sin consumir
/// memoria ilimitada ni ocultar la llamada que devolvio NULL tras miles de despachos.
pub const DEFAULT_RING_TRACE_CAPACITY: usize = 64;

/// Entrada detallada de la traza HLE por slot `JMPREL`.
#[derive(Debug, Clone)]
pub struct SlotTraceEntry {
    /// Numero secuencial global (1-based) dentro de la ventana de sonda actual.
    pub call_seq: u64,
    /// Identificador `guest_tid` del hilo invitado que realizo la llamada.
    pub guest_tid: u64,
    pub slot_index: u32,
    pub module: String,
    pub nid: String,
    pub symbol_name: String,
    /// Argumentos SysV capturados (RDI, RSI, RDX, RCX, R8, R9).
    pub args6: [u64; 6],
    pub value: u64,
    pub used_fallback: bool,
    /// `true` si el NID estaba registrado con handler implementado (no stub 0 por omision).
    pub is_implemented: bool,
}

/// Resumen agregado de llamadas por `(modulo, nid)` para histograma y fallbacks/stubs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NidUsageSummary {
    pub module: String,
    pub nid: String,
    pub symbol_name: String,
    pub count: u64,
    pub known_in_table: bool,
    pub implemented: bool,
}

/// Estado runtime compartido entre todos los handlers HLE.
#[derive(Debug)]
pub struct HleRuntimeState {
    /// Tamano simulado de DirectMemory reportado por `sceKernelGetDirectMemorySize`.
    pub direct_memory_total_bytes: u64,
    /// Siguiente identificador sintetico para handles (`VideoOut`, `Sema`, `Equeue`, `Mspace`).
    next_handle: u64,
    /// Numero de flips enviados mediante `sceVideoOutSubmitFlip` o `sceAgcDriverSetFlip`.
    pub flip_count: u64,
    /// Numero de llamadas resueltas por stub generico de fallback.
    pub fallback_dispatches: u64,
    /// Ultimo `(modulo, nid)` que cayo en fallback.
    pub last_fallback: Option<(String, String)>,
    /// Limite maximo de despachos HLE permitidos durante una sonda de arranque (0 = sin limite).
    pub max_hle_calls: u64,
    /// Fase 9: numero objetivo de flips VideoOut tras el cual la sonda se detiene limpiamente (0 = sin limite).
    pub target_flips: u64,
    /// Fase 9: `true` si la sonda alcanzo `target_flips`.
    pub target_flips_reached: bool,
    /// Traza circular acotada de los ultimos despachos por slot (`(slot_index, modulo, nid, valor)`).
    pub slot_trace: VecDeque<(u32, String, String, u64)>,
    /// Bufer circular (ring buffer) con las ultimas N llamadas detalladas antes de detenerse.
    /// Al alcanzar `max_trace_entries`, `pop_front()` descarta la entrada mas antigua para
    /// garantizar visibilidad forense inmediata de la ventana previa a cualquier fallo.
    pub slot_trace_detailed: VecDeque<SlotTraceEntry>,
    /// Capacidad fija del bufer circular (`DEFAULT_RING_TRACE_CAPACITY = 64`).
    pub max_trace_entries: usize,
    /// Secuencia global de llamadas registradas en el bufer circular durante la sonda.
    pub trace_seq_counter: u64,
    /// Conteo de fallbacks desconocidos o stubs `implemented == false` invocados en la sonda.
    /// Permite detectar de inmediato cualquier funcion que este devolviendo 0 por omision.
    pub unimplemented_calls: BTreeMap<(String, String), (u64, bool, String)>,
    /// `true` si se alcanzo `max_hle_calls` o se disparo el detector de bucle sin progreso.
    pub hle_call_limit_reached: bool,
    /// `true` si la parada se debio a repeticion consecutiva sin progreso del mismo call-site.
    pub loop_detected: bool,
    /// Asignador real de memoria invitada (`VirtualAlloc` + limpieza RAII).
    pub guest_heap: GuestAllocator,
    /// Instante de creacion del runtime para reloj monotono real.
    pub start_instant: Instant,
    /// Direccion TCB / handle `pthread_self` del hilo principal invitado.
    pub main_thread_self: u64,
    /// Tabla DTV por `module_id` (`1 = eboot.bin`, `2 = libc.prx`) sincronizada con `TlsContext`.
    pub tls_module_bases: BTreeMap<u64, u64>,
    /// Siguiente clave TLS dinamica (`pthread_key_create`).
    next_pthread_key: u32,
    /// Almacen TLS por clave (`key -> value`) para `pthread_getspecific`/`setspecific`.
    pub pthread_specifics: BTreeMap<u32, u64>,
    /// Estado de locks de mutex invitados (`mutex_id -> lock_depth`).
    pub mutex_locks: BTreeMap<u64, u32>,
    /// Estado de rwlocks invitados (`rwlock_id -> >0 lectores, -1 escritor, 0 libre`).
    pub rwlock_states: BTreeMap<u64, i32>,
    /// Mspaces creados via `sceLibcMspaceCreate` (`handle -> (base, size)`).
    pub mspaces: BTreeMap<u64, (u64, usize)>,
    /// Callbacks registrados por `atexit` / `__cxa_atexit`: `(func, arg, dso_handle)`.
    pub atexit_handlers: Vec<(u64, u64, u64)>,
    /// Fase 6/8: puntero en `GuestAllocator` a la tabla de propiedades/registros AGC
    /// devuelta por `libSceAgc::2JtWUUiYBXs` (poblada con los 51 hashes en Fase 8).
    pub agc_config_table_ptr: u64,
    /// Fase 8: estado y telemetria de `libSceAgc` + `libSceAgcDriver` (submits DCB/ACB, PM4, EOP).
    pub agc: AgcState,
    /// Fase 8: estado real de puertos, buffers y flips de `libSceVideoOut`.
    pub video_out: VideoOutState,
    /// Fase 8: estado real de usuarios, contextos y puertos de `libSceAudioOut2`.
    pub audio_out2: AudioOut2State,
    /// Fase 10: estado real de `libSceVideodec2` (colas compute, decodificadores H.264/HEVC, snapshots RGBA8).
    pub videodec2: Videodec2State,
    /// Fase 6: conjunto real de IDs de modulos cargados por `libSceSysmodule`.
    pub loaded_sysmodules: BTreeSet<u32>,
    /// Fase 6: VFS estrictamente de solo lectura (`/app0/` -> `game_root_dir`).
    pub vfs: ReadOnlyVfs,
    /// Fase 6: estado de inicializacion de subsistemas `libSce*` de alto nivel.
    pub common_dialog_initialized: bool,
    pub user_service_initialized: bool,
    pub initial_user_id: u32,
    pub pad_initialized: bool,
    pub splash_screen_hidden: bool,
    /// Fase 6/7: numero de hilos secundarios solicitados via `scePthreadCreate`.
    pub spawned_thread_requests: u64,
    /// Fase 7: motor de sincronizacion real del SO (compartido sin retener el lock
    /// de `HleDispatcher` durante esperas bloqueantes).
    pub sync: Arc<SyncEngine>,
    /// Fase 7: operacion bloqueante diferida encolada por un handler HLE para
    /// ejecutarse inmediatamente DESPUES de liberar `Mutex<HleDispatcher>`.
    pub pending_blocking_op: Option<PendingBlockingOp>,
    /// Fase 7: `true` si la parada se debio al timeout cooperativo (`--timeout-ms`).
    pub timeout_reached: bool,
    /// Fase 7: numero de despachos HLE contabilizados por cada `guest_tid`.
    pub per_thread_dispatches: BTreeMap<u64, u64>,
    /// Contador interno por hilo para deteccion de bucles repetitivos sin progreso:
    /// guarda `(slot_index, rdi, rsi, rdx, ret_value)` y la racha consecutiva.
    last_call_sig_by_tid: BTreeMap<u64, ((u32, u64, u64, u64, u64), u32)>,
}

impl Default for HleRuntimeState {
    fn default() -> Self {
        Self {
            // 12 GiB de DirectMemory tipica disponible para juego en PS5.
            direct_memory_total_bytes: 12 * 1024 * 1024 * 1024,
            next_handle: 1,
            flip_count: 0,
            fallback_dispatches: 0,
            last_fallback: None,
            max_hle_calls: 0,
            target_flips: 0,
            target_flips_reached: false,
            slot_trace: VecDeque::with_capacity(DEFAULT_RING_TRACE_CAPACITY),
            slot_trace_detailed: VecDeque::with_capacity(DEFAULT_RING_TRACE_CAPACITY),
            max_trace_entries: DEFAULT_RING_TRACE_CAPACITY,
            trace_seq_counter: 0,
            unimplemented_calls: BTreeMap::new(),
            hle_call_limit_reached: false,
            loop_detected: false,
            guest_heap: GuestAllocator::new(),
            start_instant: Instant::now(),
            main_thread_self: 0x5053_3500_0000_0001,
            tls_module_bases: BTreeMap::new(),
            next_pthread_key: 1,
            pthread_specifics: BTreeMap::new(),
            mutex_locks: BTreeMap::new(),
            rwlock_states: BTreeMap::new(),
            mspaces: BTreeMap::new(),
            atexit_handlers: Vec::new(),
            agc_config_table_ptr: 0,
            agc: AgcState::default(),
            video_out: VideoOutState::default(),
            audio_out2: AudioOut2State::default(),
            videodec2: Videodec2State::default(),
            loaded_sysmodules: BTreeSet::new(),
            vfs: ReadOnlyVfs::default(),
            common_dialog_initialized: false,
            user_service_initialized: false,
            initial_user_id: 0x1000_0001,
            pad_initialized: false,
            splash_screen_hidden: false,
            spawned_thread_requests: 0,
            sync: Arc::new(SyncEngine::new()),
            pending_blocking_op: None,
            timeout_reached: false,
            per_thread_dispatches: BTreeMap::new(),
            last_call_sig_by_tid: BTreeMap::new(),
        }
    }
}

impl HleRuntimeState {
    /// Asigna un handle sintetico monotono (`>= 1`).
    pub fn alloc_handle(&mut self) -> u64 {
        let h = self.next_handle;
        self.next_handle = self.next_handle.saturating_add(1);
        h
    }

    /// Microsegundos transcurridos desde la creacion del runtime (reloj monotono).
    pub fn elapsed_micros(&self) -> u64 {
        self.start_instant.elapsed().as_micros() as u64
    }

    /// Nanosegundos transcurridos desde la creacion del runtime.
    pub fn elapsed_nanos(&self) -> u64 {
        self.start_instant.elapsed().as_nanos() as u64
    }

    /// Registra la direccion base del bloque TLS de un modulo en la DTV HLE
    /// (`module_id = 1` para `eboot.bin`, `2` para `libc.prx`, etc.).
    pub fn register_tls_module_base(&mut self, module_id: u64, tls_base: u64) {
        if module_id > 0 && tls_base != 0 {
            self.tls_module_bases.insert(module_id, tls_base);
        }
    }

    /// Identificador `guest_tid` del hilo actual (consulta el `thread_local` de
    /// `VehGuard` si el host C++ registro hooks; si no, usa `main_thread_self`).
    pub fn current_guest_tid(&self) -> u64 {
        self.sync.current_guest_tid(self.main_thread_self)
    }

    /// Direccion de `errno` privada del hilo actual (`fs:[0x30]` en `TlsContext`
    /// si el host C++ registro hooks; respaldo en `GuestAllocator` en modo test).
    pub fn current_errno_addr(&mut self) -> u64 {
        let fallback = self.guest_heap.errno_addr();
        self.sync.current_errno_addr(fallback)
    }

    /// Resuelve `__tls_get_addr({module_id, offset})` -> `dtv[module_id] + offset`.
    /// En multihilo (Fase 7) consulta primero la DTV privada del `TlsContext` del
    /// hilo actual via hook de `VehGuard` para garantizar aislamiento real por hilo.
    pub fn resolve_tls_addr(&mut self, module_id: u64, offset: u64) -> u64 {
        let effective_mod = if module_id == 0 { 1 } else { module_id };
        if let Some(per_thread_base) = self.sync.current_dtv_entry(effective_mod) {
            return per_thread_base.wrapping_add(offset);
        }
        let base = if let Some(&existing) = self.tls_module_bases.get(&effective_mod) {
            existing
        } else {
            let fallback = self.guest_heap.alloc(4096, 64);
            if fallback != 0 {
                self.tls_module_bases.insert(effective_mod, fallback);
            }
            fallback
        };
        if base == 0 {
            0
        } else {
            base.wrapping_add(offset)
        }
    }

    /// Configura la ruta raiz solo lectura del juego para el VFS `/app0/`.
    pub fn set_game_root_dir(&mut self, root: PathBuf) {
        self.vfs.set_root_dir(root);
    }

    /// Escribe un codigo `errno` en la variable `errno` privada del hilo actual.
    pub fn set_errno(&mut self, errno: i32) {
        let ptr = self.current_errno_addr();
        if ptr != 0 {
            unsafe {
                std::ptr::write_unaligned(ptr as usize as *mut i32, errno);
            }
        }
    }

    /// Crea una clave TLS dinamica (`pthread_key_create` / `scePthreadKeyCreate`).
    pub fn create_pthread_key(&mut self) -> u32 {
        let k = self.next_pthread_key;
        self.next_pthread_key = self.next_pthread_key.saturating_add(1);
        self.pthread_specifics.insert(k, 0);
        k
    }

    /// Reinicia contadores de sonda y traza sin destruir el heap ni la DTV.
    pub fn reset_probe_counters(&mut self) {
        self.hle_call_limit_reached = false;
        self.loop_detected = false;
        self.timeout_reached = false;
        self.target_flips_reached = false;
        self.slot_trace.clear();
        self.slot_trace_detailed.clear();
        self.trace_seq_counter = 0;
        self.unimplemented_calls.clear();
        self.per_thread_dispatches.clear();
        self.last_call_sig_by_tid.clear();
        self.pending_blocking_op = None;
    }

    /// Inserta una entrada en el bufer circular respetando `max_trace_entries`.
    /// Si la cola ya esta llena, expulsa el elemento mas antiguo (`pop_front`)
    /// para conservar exactamente la ventana de las ultimas N llamadas.
    pub fn push_trace_entry(&mut self, mut entry: SlotTraceEntry) {
        self.trace_seq_counter = self.trace_seq_counter.saturating_add(1);
        entry.call_seq = self.trace_seq_counter;
        let cap = self.max_trace_entries.max(1);
        while self.slot_trace.len() >= cap {
            self.slot_trace.pop_front();
        }
        while self.slot_trace_detailed.len() >= cap {
            self.slot_trace_detailed.pop_front();
        }
        self.slot_trace.push_back((
            entry.slot_index,
            entry.module.clone(),
            entry.nid.clone(),
            entry.value,
        ));
        self.slot_trace_detailed.push_back(entry);
    }
}

/// Firma uniforme de los handlers HLE (`args` sigue el orden SysV x64: rdi, rsi, rdx, rcx, r8, r9).
pub type HleStubFn = fn(&mut HleRuntimeState, &[u64]) -> u64;

/// Entrada de tabla HLE para un NID concreto de un modulo `libSce*`, `libkernel` o `libc`.
#[derive(Clone, Copy)]
pub struct HleStubEntry {
    pub module: &'static str,
    pub nid: &'static str,
    pub symbol_name: &'static str,
    pub implemented: bool,
    pub handler: HleStubFn,
}

impl std::fmt::Debug for HleStubEntry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HleStubEntry")
            .field("module", &self.module)
            .field("nid", &self.nid)
            .field("symbol_name", &self.symbol_name)
            .field("implemented", &self.implemented)
            .finish()
    }
}

/// Stub seguro por defecto: devuelve `0` (`SCE_OK`) sin tocar memoria externa.
pub fn stub_return_zero(_state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    0
}

/// Normaliza un NID eliminando el sufijo `#<X>#<Y>` si esta presente.
pub fn normalize_nid(nid_or_full: &str) -> &str {
    nid_or_full.split('#').next().unwrap_or(nid_or_full)
}

/// Resultado de un despacho por `(modulo, nid)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DispatchOutcome {
    pub value: u64,
    pub used_fallback: bool,
    pub is_implemented: bool,
    pub symbol_name: &'static str,
}

/// Registro central y despachador HLE por `(modulo, nid)`.
#[derive(Debug, Default)]
pub struct HleDispatcher {
    /// Mapa `modulo -> (nid_11_chars -> HleStubEntry)`.
    tables: BTreeMap<String, BTreeMap<String, HleStubEntry>>,
    /// Conteo acumulado global de llamadas por `(modulo, nid)` (nunca se pierde al rotar el ring buffer).
    call_counts: BTreeMap<(String, String), u64>,
    /// Conteo de llamadas de la ventana de sonda actual para histograma especifico del arranque.
    probe_call_counts: BTreeMap<(String, String), u64>,
    /// Total de despachos realizados por `dispatch_nid`.
    total_dispatches: u64,
    /// Despachos realizados en la sonda actual (reiniciable con `reset_probe_window`).
    probe_dispatches: u64,
    /// Estado runtime compartido por los stubs.
    pub state: HleRuntimeState,
}

impl HleDispatcher {
    /// Crea un despachador vacio.
    pub fn new() -> Self {
        Self::default()
    }

    /// Crea un despachador precargado con las tablas HLE de Fase 2, 4 y 5.
    pub fn with_default_tables() -> Self {
        let mut d = Self::new();
        crate::agc::register(&mut d);
        crate::agc_driver::register(&mut d);
        crate::ampr::register(&mut d);
        crate::psml::register(&mut d);
        crate::video_out::register(&mut d);
        crate::audio_out2::register(&mut d);
        crate::videodec2::register(&mut d);
        crate::rtc::register(&mut d);
        crate::kernel::register(&mut d);
        crate::sysmodule::register(&mut d);
        crate::libc::register(&mut d);
        crate::libc_internal::register(&mut d);
        crate::subsystems::register(&mut d);
        d
    }

    /// Registra una entrada `HleStubEntry` (si se repite `(modulo, nid)`, la mas reciente prevalece).
    pub fn register_entry(&mut self, entry: HleStubEntry) {
        let nid = normalize_nid(entry.nid).to_owned();
        self.tables
            .entry(entry.module.to_owned())
            .or_default()
            .insert(nid, entry);
    }

    /// Registra un bloque completo de entradas.
    pub fn register_entries(&mut self, entries: &[HleStubEntry]) {
        for &e in entries {
            self.register_entry(e);
        }
    }

    /// Busca una entrada por `(modulo, nid)` (acepta NID con o sin sufijo `#X#Y`).
    pub fn lookup(&self, module: &str, nid_or_full: &str) -> Option<&HleStubEntry> {
        let nid = normalize_nid(nid_or_full);
        self.tables.get(module)?.get(nid)
    }

    /// `true` si `(modulo, nid)` existe en la tabla HLE.
    pub fn is_known_nid(&self, module: &str, nid_or_full: &str) -> bool {
        self.lookup(module, nid_or_full).is_some()
    }

    /// `true` si `(modulo, nid)` existe y tiene handler HLE especifico (`implemented`).
    pub fn is_implemented_nid(&self, module: &str, nid_or_full: &str) -> bool {
        self.lookup(module, nid_or_full)
            .map(|e| e.implemented)
            .unwrap_or(false)
    }

    /// Numero total de `(modulo, nid)` registrados en las tablas HLE.
    pub fn registered_nid_count(&self) -> usize {
        self.tables.values().map(BTreeMap::len).sum()
    }

    /// Numero de entradas con handler especifico (`implemented == true`).
    pub fn implemented_nid_count(&self) -> usize {
        self.tables
            .values()
            .flat_map(|m| m.values())
            .filter(|e| e.implemented)
            .count()
    }

    /// Numero de modulos con al menos una entrada en la tabla.
    pub fn module_count(&self) -> usize {
        self.tables.len()
    }

    /// Numero de NIDs registrados para un modulo concreto.
    pub fn module_nid_count(&self, module: &str) -> usize {
        self.tables.get(module).map(BTreeMap::len).unwrap_or(0)
    }

    /// Total de llamadas despachadas por `dispatch_nid`.
    pub fn total_dispatches(&self) -> u64 {
        self.total_dispatches
    }

    /// Numero de llamadas unicas `(modulo, nid)` invocadas hasta ahora.
    pub fn unique_called_count(&self) -> usize {
        self.call_counts.len()
    }

    /// Despachos realizados en la sonda actual.
    pub fn probe_dispatches(&self) -> u64 {
        self.probe_dispatches
    }

    /// Reinicia el contador de la sonda actual y la traza (usado antes de saltar a `e_entry`).
    /// Mantiene intactos `total_dispatches` y `call_counts` globales.
    pub fn reset_probe_window(&mut self, max_calls: u64) {
        self.probe_dispatches = 0;
        self.probe_call_counts.clear();
        self.state.max_hle_calls = max_calls;
        self.state.reset_probe_counters();
    }

    /// Devuelve el resumen de todos los fallbacks desconocidos y stubs no implementados
    /// (`implemented == false`) invocados en la sonda actual, ordenados por frecuencia descendente.
    pub fn unimplemented_summary(&self) -> Vec<NidUsageSummary> {
        let mut items: Vec<NidUsageSummary> = self
            .state
            .unimplemented_calls
            .iter()
            .map(|((module, nid), (count, known, sym))| NidUsageSummary {
                module: module.clone(),
                nid: nid.clone(),
                symbol_name: sym.clone(),
                count: *count,
                known_in_table: *known,
                implemented: false,
            })
            .collect();
        items.sort_by(|a, b| {
            b.count
                .cmp(&a.count)
                .then_with(|| a.module.cmp(&b.module))
                .then_with(|| a.nid.cmp(&b.nid))
        });
        items
    }

    /// Devuelve el histograma de NIDs mas invocados en la sonda actual (o globales si la sonda
    /// no ha despachado aun), ordenado por numero de invocaciones descendente.
    pub fn nid_histogram(&self) -> Vec<NidUsageSummary> {
        let source = if self.probe_call_counts.is_empty() {
            &self.call_counts
        } else {
            &self.probe_call_counts
        };
        let mut items: Vec<NidUsageSummary> = source
            .iter()
            .map(|((module, nid), &count)| {
                if let Some(entry) = self.lookup(module, nid) {
                    NidUsageSummary {
                        module: module.clone(),
                        nid: nid.clone(),
                        symbol_name: entry.symbol_name.to_owned(),
                        count,
                        known_in_table: true,
                        implemented: entry.implemented,
                    }
                } else {
                    NidUsageSummary {
                        module: module.clone(),
                        nid: nid.clone(),
                        symbol_name: String::new(),
                        count,
                        known_in_table: false,
                        implemented: false,
                    }
                }
            })
            .collect();
        items.sort_by(|a, b| {
            b.count
                .cmp(&a.count)
                .then_with(|| a.module.cmp(&b.module))
                .then_with(|| a.nid.cmp(&b.nid))
        });
        items
    }

    /// Llamadas recibidas por un `(modulo, nid)` concreto.
    pub fn call_count(&self, module: &str, nid_or_full: &str) -> u64 {
        let nid = normalize_nid(nid_or_full);
        self.call_counts
            .get(&(module.to_owned(), nid.to_owned()))
            .copied()
            .unwrap_or(0)
    }

    /// Despacha una llamada HLE por `(modulo, nid)` sin ejecutar aun una posible
    /// operacion bloqueante diferida (devuelta como segundo elemento para correrla
    /// fuera de cualquier `Mutex<HleDispatcher>`).
    pub fn dispatch_nid_deferred(
        &mut self,
        module: &str,
        nid_or_full: &str,
        args: &[u64],
    ) -> (DispatchOutcome, Option<PendingBlockingOp>) {
        let nid = normalize_nid(nid_or_full).to_owned();
        let tid = self.state.current_guest_tid();
        self.total_dispatches = self.total_dispatches.saturating_add(1);
        self.probe_dispatches = self.probe_dispatches.saturating_add(1);
        *self.state.per_thread_dispatches.entry(tid).or_insert(0) += 1;
        *self
            .call_counts
            .entry((module.to_owned(), nid.clone()))
            .or_insert(0) += 1;
        *self
            .probe_call_counts
            .entry((module.to_owned(), nid.clone()))
            .or_insert(0) += 1;

        self.state.pending_blocking_op = None;

        if let Some(entry) = self.tables.get(module).and_then(|m| m.get(&nid)).copied() {
            if !entry.implemented {
                let rec = self
                    .state
                    .unimplemented_calls
                    .entry((module.to_owned(), nid.clone()))
                    .or_insert_with(|| (0, true, entry.symbol_name.to_owned()));
                rec.0 = rec.0.saturating_add(1);
            }
            let value = (entry.handler)(&mut self.state, args);
            let pending = self.state.pending_blocking_op.take();
            (
                DispatchOutcome {
                    value,
                    used_fallback: false,
                    is_implemented: entry.implemented,
                    symbol_name: entry.symbol_name,
                },
                pending,
            )
        } else {
            self.state.fallback_dispatches = self.state.fallback_dispatches.saturating_add(1);
            let rec = self
                .state
                .unimplemented_calls
                .entry((module.to_owned(), nid.clone()))
                .or_insert_with(|| (0, false, String::new()));
            rec.0 = rec.0.saturating_add(1);
            self.state.last_fallback = Some((module.to_owned(), nid));
            (
                DispatchOutcome {
                    value: 0,
                    used_fallback: true,
                    is_implemented: false,
                    symbol_name: "",
                },
                None,
            )
        }
    }

    /// Despacha una llamada HLE por `(modulo, nid)` (modo directo/single-thread).
    /// Si el handler encolo una operacion bloqueante, la ejecuta de inmediato.
    pub fn dispatch_nid(
        &mut self,
        module: &str,
        nid_or_full: &str,
        args: &[u64],
    ) -> DispatchOutcome {
        let (mut outcome, pending) = self.dispatch_nid_deferred(module, nid_or_full, args);
        if let Some(op) = pending {
            outcome.value = op.execute();
        }
        outcome
    }

    fn record_slot_completion(
        &mut self,
        guest_tid: u64,
        slot_index: u32,
        module: &str,
        nid_or_full: &str,
        args: &[u64],
        outcome: &DispatchOutcome,
        was_blocking_op: bool,
    ) {
        // Con hilos reales activos (`threads_enabled`), las llamadas de espera legitimas
        // (`usleep`, `cond_wait`, `mutex_lock`, `eflag_wait`, etc.) ceden CPU a otros hilos
        // y estan gobernadas por `--timeout-ms` + `max_hle_calls`, no por el detector
        // de bucle mono-hilo de 64 repeticiones.
        let check_loop = self.state.max_hle_calls > 0
            && !(was_blocking_op && self.state.sync.threads_enabled());
        if check_loop {
            let sig = (
                slot_index,
                args.first().copied().unwrap_or(0),
                args.get(1).copied().unwrap_or(0),
                args.get(2).copied().unwrap_or(0),
                outcome.value,
            );
            let entry = self
                .state
                .last_call_sig_by_tid
                .entry(guest_tid)
                .or_insert((sig, 0));
            if entry.0 == sig {
                entry.1 = entry.1.saturating_add(1);
            } else {
                entry.0 = sig;
                entry.1 = 1;
            }
            if entry.1 >= 64 {
                self.state.hle_call_limit_reached = true;
                self.state.loop_detected = true;
                self.state.sync.request_stop();
            }
        } else if was_blocking_op {
            // Limpia racha de repeticion en este hilo tras una espera real del SO.
            self.state.last_call_sig_by_tid.remove(&guest_tid);
        }
        if self.state.target_flips > 0
            && self.state.video_out.submits_flip_total >= self.state.target_flips
        {
            self.state.target_flips_reached = true;
            self.state.hle_call_limit_reached = true;
            self.state.sync.request_stop();
        }
        let nid = normalize_nid(nid_or_full).to_owned();
        let mut args6 = [0u64; 6];
        for (i, slot) in args6.iter_mut().enumerate() {
            *slot = args.get(i).copied().unwrap_or(0);
        }
        self.state.push_trace_entry(SlotTraceEntry {
            call_seq: 0,
            guest_tid,
            slot_index,
            module: module.to_owned(),
            nid,
            symbol_name: outcome.symbol_name.to_owned(),
            args6,
            value: outcome.value,
            used_fallback: outcome.used_fallback,
            is_implemented: outcome.is_implemented,
        });
    }

    fn check_limit_or_stop(
        &mut self,
        guest_tid: u64,
        slot_index: u32,
        module: &str,
        nid_or_full: &str,
        args: &[u64],
    ) -> Option<DispatchOutcome> {
        let flips_hit = self.state.target_flips > 0
            && self.state.video_out.submits_flip_total >= self.state.target_flips;
        let stop_hit = self.state.sync.should_stop();
        let limit_hit =
            self.state.max_hle_calls > 0 && self.probe_dispatches >= self.state.max_hle_calls;
        let loop_hit = self.state.max_hle_calls > 0
            && self
                .state
                .last_call_sig_by_tid
                .get(&guest_tid)
                .map(|&(_, streak)| streak >= 64)
                .unwrap_or(false);
        if stop_hit || limit_hit || loop_hit || flips_hit {
            self.state.hle_call_limit_reached = true;
            if flips_hit {
                self.state.target_flips_reached = true;
            }
            if loop_hit {
                self.state.loop_detected = true;
            }
            if stop_hit && !limit_hit && !loop_hit && !flips_hit && !self.state.target_flips_reached {
                self.state.timeout_reached = true;
            }
            self.state.sync.request_stop();
            let nid = normalize_nid(nid_or_full).to_owned();
            let sym_name = self
                .lookup(module, &nid)
                .map(|e| e.symbol_name.to_owned())
                .unwrap_or_default();
            let mut args6 = [0u64; 6];
            for (i, slot) in args6.iter_mut().enumerate() {
                *slot = args.get(i).copied().unwrap_or(0);
            }
            self.state.push_trace_entry(SlotTraceEntry {
                call_seq: 0,
                guest_tid,
                slot_index,
                module: module.to_owned(),
                nid,
                symbol_name: sym_name,
                args6,
                value: 0,
                used_fallback: true,
                is_implemented: false,
            });
            return Some(DispatchOutcome {
                value: 0,
                used_fallback: true,
                is_implemented: false,
                symbol_name: "",
            });
        }
        None
    }

    /// Despacha una llamada HLE identificada por indice de slot `JMPREL` en modo directo.
    pub fn dispatch_slot(
        &mut self,
        slot_index: u32,
        module: &str,
        nid_or_full: &str,
        args: &[u64],
    ) -> DispatchOutcome {
        let guest_tid = self.state.current_guest_tid();
        if let Some(blocked) = self.check_limit_or_stop(guest_tid, slot_index, module, nid_or_full, args) {
            return blocked;
        }
        let (mut outcome, pending) = self.dispatch_nid_deferred(module, nid_or_full, args);
        let was_blocking = pending.is_some();
        if let Some(op) = pending {
            outcome.value = op.execute();
        }
        self.record_slot_completion(
            guest_tid,
            slot_index,
            module,
            nid_or_full,
            args,
            &outcome,
            was_blocking,
        );
        outcome
    }

    /// Despacha una llamada HLE de forma 100% segura para multiples hilos invitados.
    ///
    /// Regla clave anti-deadlock (Fase 7):
    /// - Toma `Mutex<HleDispatcher>` solo durante la resolucion del handler y el
    ///   acceso a metadatos/heap/VFS.
    /// - Si el handler requiere esperar en el SO (`mutex_lock`, `cond_wait`, `rwlock`,
    ///   `eflag_wait`, `sema_wait`, `usleep`, `nanosleep`, `pthread_join`, `pthread_exit`),
    ///   SUELTA el `Mutex<HleDispatcher>` ANTES de ejecutar `op.execute()`.
    pub fn dispatch_slot_concurrent(
        dispatcher_mutex: &Mutex<HleDispatcher>,
        slot_index: u32,
        module: &str,
        nid_or_full: &str,
        args: &[u64],
    ) -> DispatchOutcome {
        let (guest_tid, mut outcome, pending) = {
            let mut disp = dispatcher_mutex.lock().unwrap_or_else(|e| e.into_inner());
            let guest_tid = disp.state.current_guest_tid();
            if let Some(blocked) =
                disp.check_limit_or_stop(guest_tid, slot_index, module, nid_or_full, args)
            {
                return blocked;
            }
            let (outcome, pending) = disp.dispatch_nid_deferred(module, nid_or_full, args);
            (guest_tid, outcome, pending)
        }; // <-- Lock de HleDispatcher liberado aqui antes de cualquier espera bloqueante.

        let was_blocking = pending.is_some();
        if let Some(op) = pending {
            outcome.value = op.execute();
        }

        let mut disp = dispatcher_mutex.lock().unwrap_or_else(|e| e.into_inner());
        disp.record_slot_completion(
            guest_tid,
            slot_index,
            module,
            nid_or_full,
            args,
            &outcome,
            was_blocking,
        );
        outcome
    }
}
