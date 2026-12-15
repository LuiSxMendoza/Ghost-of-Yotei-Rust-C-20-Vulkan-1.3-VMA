//! Despachador HLE por par `(modulo, nid)` para modulos `libSce*` de PS5.
//!
//! En PS5 las llamadas importadas se enlazan por NID (`<11 base64>#<X>#<Y>`).
//! El despachador normaliza el hash base64 de 11 caracteres, busca el handler
//! especifico en la tabla del modulo y, si aun no existe implementacion
//! dedicada, aplica un fallback seguro que contabiliza el aviso y devuelve `0`
//! (`SCE_OK`) para mantener estable el arranque en Fase 2.

use std::collections::BTreeMap;

/// Entrada detallada de la traza HLE por slot `JMPREL`.
#[derive(Debug, Clone)]
pub struct SlotTraceEntry {
    pub slot_index: u32,
    pub module: String,
    pub nid: String,
    pub symbol_name: String,
    /// Argumentos SysV capturados (RDI, RSI, RDX, RCX, R8, R9).
    pub args6: [u64; 6],
    pub value: u64,
    pub used_fallback: bool,
}

/// Estado ligero compartido entre los handlers HLE en Fase 2.
#[derive(Debug, Clone)]
pub struct HleRuntimeState {
    /// Tamano simulado de DirectMemory reportado por `sceKernelGetDirectMemorySize`.
    pub direct_memory_total_bytes: u64,
    /// Siguiente identificador sintetico para handles (`VideoOut`, `Sema`, `Equeue`).
    next_handle: u64,
    /// Numero de flips enviados mediante `sceVideoOutSubmitFlip` o `sceAgcDriverSetFlip`.
    pub flip_count: u64,
    /// Numero de llamadas resueltas por stub generico de fallback.
    pub fallback_dispatches: u64,
    /// Ultimo `(modulo, nid)` que cayo en fallback.
    pub last_fallback: Option<(String, String)>,
    /// Limite maximo de despachos HLE permitidos durante una sonda de arranque
    /// (0 = sin limite, comportamiento Fase 2/3). Se aplica en `dispatch_slot`.
    pub max_hle_calls: u64,
    /// Traza acotada de los ultimos despachos por slot (`(slot_index, modulo, nid, valor)`).
    pub slot_trace: Vec<(u32, String, String, u64)>,
    /// Traza detallada en orden de llamada (nombre, argumentos RDI..R9, valor, fallback).
    pub slot_trace_detailed: Vec<SlotTraceEntry>,
    /// Maximo de entradas retenidas en `slot_trace` (evita crecer sin limite).
    pub max_trace_entries: usize,
    /// `true` si se alcanzo `max_hle_calls` y se bloqueo un despacho adicional.
    pub hle_call_limit_reached: bool,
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
            slot_trace: Vec::new(),
            slot_trace_detailed: Vec::new(),
            max_trace_entries: 64,
            hle_call_limit_reached: false,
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
}

/// Firma uniforme de los handlers HLE (`args` sigue el orden SysV x64: rdi, rsi, rdx, rcx, r8, r9).
pub type HleStubFn = fn(&mut HleRuntimeState, &[u64]) -> u64;

/// Entrada de tabla HLE para un NID concreto de un modulo `libSce*`.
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
    pub symbol_name: &'static str,
}

/// Registro central y despachador HLE por `(modulo, nid)`.
#[derive(Debug, Default)]
pub struct HleDispatcher {
    /// Mapa `modulo -> (nid_11_chars -> HleStubEntry)`.
    tables: BTreeMap<String, BTreeMap<String, HleStubEntry>>,
    /// Conteo de llamadas por `(modulo, nid)`.
    call_counts: BTreeMap<(String, String), u64>,
    /// Total de despachos realizados por `dispatch_nid`.
    total_dispatches: u64,
    /// Estado runtime compartido por los stubs.
    pub state: HleRuntimeState,
}

impl HleDispatcher {
    /// Crea un despachador vacio.
    pub fn new() -> Self {
        Self::default()
    }

    /// Crea un despachador precargado con las tablas prioritarias de Fase 2 y 4.
    pub fn with_default_tables() -> Self {
        let mut d = Self::new();
        crate::agc::register(&mut d);
        crate::agc_driver::register(&mut d);
        crate::psml::register(&mut d);
        crate::video_out::register(&mut d);
        crate::kernel::register(&mut d);
        crate::sysmodule::register(&mut d);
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

    /// Llamadas recibidas por un `(modulo, nid)` concreto.
    pub fn call_count(&self, module: &str, nid_or_full: &str) -> u64 {
        let nid = normalize_nid(nid_or_full);
        self.call_counts
            .get(&(module.to_owned(), nid.to_owned()))
            .copied()
            .unwrap_or(0)
    }

    /// Despacha una llamada HLE por `(modulo, nid)`.
    /// Si el NID no esta en tabla, ejecuta el fallback seguro (`Ok(0)` + registro de aviso).
    pub fn dispatch_nid(
        &mut self,
        module: &str,
        nid_or_full: &str,
        args: &[u64],
    ) -> DispatchOutcome {
        let nid = normalize_nid(nid_or_full).to_owned();
        self.total_dispatches = self.total_dispatches.saturating_add(1);
        *self
            .call_counts
            .entry((module.to_owned(), nid.clone()))
            .or_insert(0) += 1;

        if let Some(entry) = self.tables.get(module).and_then(|m| m.get(&nid)).copied() {
            let value = (entry.handler)(&mut self.state, args);
            DispatchOutcome {
                value,
                used_fallback: false,
                symbol_name: entry.symbol_name,
            }
        } else {
            self.state.fallback_dispatches = self.state.fallback_dispatches.saturating_add(1);
            self.state.last_fallback = Some((module.to_owned(), nid));
            DispatchOutcome {
                value: 0,
                used_fallback: true,
                symbol_name: "",
            }
        }
    }

    /// Despacha una llamada HLE identificada por indice de slot `JMPREL`.
    ///
    /// Aplica el limite `state.max_hle_calls` (0 = sin limite): si se alcanzo,
    /// bloquea el despacho y devuelve `0` con `hle_call_limit_reached = true`.
    /// Registra una entrada en la traza acotada `state.slot_trace`.
    pub fn dispatch_slot(
        &mut self,
        slot_index: u32,
        module: &str,
        nid_or_full: &str,
        args: &[u64],
    ) -> DispatchOutcome {
        if self.state.max_hle_calls > 0 && self.total_dispatches >= self.state.max_hle_calls {
            self.state.hle_call_limit_reached = true;
            // Registra tambien la llamada bloqueada para conservar la traza forense
            // completa hasta el punto exacto de parada (sin ejecutar el handler).
            if self.state.slot_trace.len() < self.state.max_trace_entries {
                let nid = normalize_nid(nid_or_full).to_owned();
                self.state
                    .slot_trace
                    .push((slot_index, module.to_owned(), nid.clone(), 0));
                let mut args6 = [0u64; 6];
                for (i, slot) in args6.iter_mut().enumerate() {
                    *slot = args.get(i).copied().unwrap_or(0);
                }
                self.state.slot_trace_detailed.push(SlotTraceEntry {
                    slot_index,
                    module: module.to_owned(),
                    nid,
                    symbol_name: String::new(),
                    args6,
                    value: 0,
                    used_fallback: true,
                });
            }
            return DispatchOutcome {
                value: 0,
                used_fallback: true,
                symbol_name: "",
            };
        }
        let outcome = self.dispatch_nid(module, nid_or_full, args);
        if self.state.slot_trace.len() < self.state.max_trace_entries {
            let nid = normalize_nid(nid_or_full).to_owned();
            self.state
                .slot_trace
                .push((slot_index, module.to_owned(), nid.clone(), outcome.value));
            let mut args6 = [0u64; 6];
            for (i, slot) in args6.iter_mut().enumerate() {
                *slot = args.get(i).copied().unwrap_or(0);
            }
            self.state.slot_trace_detailed.push(SlotTraceEntry {
                slot_index,
                module: module.to_owned(),
                nid,
                symbol_name: outcome.symbol_name.to_owned(),
                args6,
                value: outcome.value,
                used_fallback: outcome.used_fallback,
            });
        }
        outcome
    }
}
