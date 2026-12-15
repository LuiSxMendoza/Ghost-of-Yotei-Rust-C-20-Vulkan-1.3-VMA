//! Despachador HLE por par `(modulo, nid)` para modulos `libSce*` de PS5.
//!
//! En PS5 las llamadas importadas se enlazan por NID (`<11 base64>#<X>#<Y>`).
//! El despachador normaliza el hash base64 de 11 caracteres, busca el handler
//! especifico en la tabla del modulo y, si aun no existe implementacion
//! dedicada, aplica un fallback seguro que contabiliza el aviso y devuelve `0`
//! (`SCE_OK`) para mantener estable el arranque en Fase 2.

use std::collections::BTreeMap;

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

    /// Crea un despachador precargado con las tablas prioritarias de Fase 2.
    pub fn with_default_tables() -> Self {
        let mut d = Self::new();
        crate::agc::register(&mut d);
        crate::agc_driver::register(&mut d);
        crate::psml::register(&mut d);
        crate::video_out::register(&mut d);
        crate::kernel::register(&mut d);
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
}
