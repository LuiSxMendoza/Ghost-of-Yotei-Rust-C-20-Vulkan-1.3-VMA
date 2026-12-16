//! `yotei-hle`: capa base de High-Level Emulation para modulos `libSce*` de PS5.
//!
//! Fase 0: registro de modulos y despacho de stubs (`HleContext`).
//! Fase 2: despachador real por par `(modulo, nid)` (`HleDispatcher`) con
//! tablas para `libSceAgc`, `libSceAgcDriver`, `libScePsml`, `libSceVideoOut`
//! y `libkernel`.

pub mod agc;
pub mod agc_driver;
pub mod dispatcher;
pub mod guest_heap;
pub mod kernel;
pub mod libc;
pub mod libc_internal;
pub mod psml;
pub mod sysmodule;
pub mod video_out;

use std::collections::BTreeMap;

/// Metadatos de un modulo `libSce*` registrado en el HLE.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HleModule {
    /// Nombre exportado por el modulo (p. ej. `libSceAgc`).
    pub name: String,
    /// Numero de NIDs registrados.
    pub nid_count: usize,
    /// Numero de NIDs con stub activo.
    pub stub_count: usize,
}

/// Error de despacho HLE.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HleError {
    /// El modulo no esta registrado.
    UnknownModule(String),
    /// El NID no tiene implementacion registrada.
    UnimplementedNid { module: String, nid: u32 },
}

impl std::fmt::Display for HleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            HleError::UnknownModule(m) => write!(f, "modulo HLE desconocido: {m}"),
            HleError::UnimplementedNid { module, nid } => {
                write!(f, "NID no implementado en {module}: 0x{nid:08X}")
            }
        }
    }
}

impl std::error::Error for HleError {}

/// Contexto HLE base: registro de modulos `libSce*` y contadores de despacho.
#[derive(Debug, Default)]
pub struct HleContext {
    modules: BTreeMap<String, HleModule>,
    dispatch_count: u64,
}

/// Modulos `libSce*` observados en `eboot.bin` de Ghost of Yotei (Fase 0).
pub const DEFAULT_LIBCE_MODULES: &[&str] = &[
    "libSceAcm",
    "libSceAgc",
    "libSceAgcDriver",
    "libSceAjm",
    "libSceAmpr",
    "libSceAppContent",
    "libSceAudioIn",
    "libSceAudioOut",
    "libSceAudioOut2",
    "libSceCommonDialog",
    "libSceCoredump",
    "libSceCoredumpStructuredData",
    "libSceErrorDialog",
    "libSceGameLiveStreaming",
    "libSceGameUpdate",
    "libSceHmac",
    "libSceHttp",
    "libSceHttp2",
    "libSceIme",
    "libSceImeDialog",
    "libSceMouse",
    "libSceMsgDialog",
    "libSceNet",
    "libSceNetCtl",
    "libSceNpAuth",
    "libSceNpCommerce",
    "libSceNpEntitlementAccess",
    "libSceNpGameIntent",
    "libSceNpManager",
    "libSceNpSessionSignaling",
    "libSceNpTrophy2",
    "libSceNpUniversalDataSystem",
    "libSceNpWebApi2",
    "libSceOpenPsId",
    "libScePad",
    "libScePlayGo",
    "libScePlayGoDialog",
    "libScePosix",
    "libScePsml",
    "libScePsr",
    "libSceRandom",
    "libSceRazorCpu",
    "libSceRtc",
    "libSceSaveData",
    "libSceSaveDataDialog",
    "libSceSha1",
    "libSceSha256",
    "libSceShare",
    "libSceSsl",
    "libSceSysmodule",
    "libSceSystemService",
    "libSceUsbd",
    "libSceUserService",
    "libSceUserServicePlatformPrivacyWs1",
    "libSceVideoOut",
    "libSceVideoOutVrrStatus",
    "libSceVideodec2",
    "libSceVoiceQoS",
    "libSceWebBrowserDialog",
];

impl HleContext {
    /// Crea un contexto HLE vacio.
    pub fn new() -> Self {
        Self::default()
    }

    /// Registra un modulo `libSce*` (idempotente).
    pub fn register_module(&mut self, name: &str) -> &mut HleModule {
        self.modules
            .entry(name.to_owned())
            .or_insert_with(|| HleModule {
                name: name.to_owned(),
                nid_count: 0,
                stub_count: 0,
            })
    }

    /// Registra un NID con stub en un modulo (lo crea si no existe).
    pub fn register_stub(&mut self, module: &str, _nid: u32) -> &mut HleModule {
        let entry = self.register_module(module);
        entry.nid_count += 1;
        entry.stub_count += 1;
        entry
    }

    /// Precarga los modulos `libSce*` por defecto (lista de Fase 0).
    /// Devuelve el numero de modulos registrados.
    pub fn register_default_modules(&mut self) -> usize {
        for name in DEFAULT_LIBCE_MODULES {
            self.register_module(name);
        }
        DEFAULT_LIBCE_MODULES.len()
    }

    /// Sincroniza el registro con la lista REAL de librerias importadas
    /// detectada por el loader de Fase 1 (`rust/loader`), en vez de depender
    /// solo de la lista fija de Fase 0. Registra cada libreria nueva y
    /// devuelve (nuevos_registrados, total_actual). Idempotente.
    pub fn sync_with_loader_modules(&mut self, loader_names: &[&str]) -> (usize, usize) {
        let mut added = 0usize;
        for name in loader_names {
            if !name.is_empty() && !self.modules.contains_key(*name) {
                self.register_module(name);
                added += 1;
            }
        }
        (added, self.modules.len())
    }

    /// Registra una libreria + NID concreto detectado por el loader como
    /// import real (cuenta stubs). Util para la tabla de imports de Fase 2.
    pub fn register_import(&mut self, module: &str, nid_hash: &str) {
        let entry = self.register_module(module);
        entry.nid_count += 1;
        let _ = nid_hash; // el NID textual se conserva en el reporte Fase 1
        if entry.stub_count == 0 {
            entry.stub_count = 1;
        }
    }

    /// Numero de modulos registrados.
    pub fn module_count(&self) -> usize {
        self.modules.len()
    }

    /// Nombres de modulos registrados en orden alfabetico.
    pub fn module_names(&self) -> Vec<&str> {
        self.modules.keys().map(String::as_str).collect()
    }

    /// Devuelve los metadatos de un modulo registrado.
    pub fn module(&self, name: &str) -> Option<&HleModule> {
        self.modules.get(name)
    }

    /// Numero total de despachos realizados.
    pub fn dispatch_count(&self) -> u64 {
        self.dispatch_count
    }

    /// Despacha una llamada a `module::nid`. En Fase 0 devuelve `Ok(0)` para
    /// modulos registrados sin NID (stub de retorno) y error si el NID no esta.
    pub fn dispatch(&mut self, module: &str, nid: u32, _args: &[u64]) -> Result<u64, HleError> {
        let Some(entry) = self.modules.get(module) else {
            return Err(HleError::UnknownModule(module.to_owned()));
        };
        if entry.nid_count == 0 {
            self.dispatch_count += 1;
            return Ok(0);
        }
        if entry.stub_count == 0 {
            return Err(HleError::UnimplementedNid {
                module: module.to_owned(),
                nid,
            });
        }
        self.dispatch_count += 1;
        Ok(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registra_modulos_por_defecto() {
        let mut ctx = HleContext::new();
        let n = ctx.register_default_modules();
        assert_eq!(n, DEFAULT_LIBCE_MODULES.len());
        assert_eq!(ctx.module_count(), n);
        assert!(ctx.module("libSceAgc").is_some());
        assert!(ctx.module("libSceVideoOut").is_some());
    }

    #[test]
    fn despacho_de_modulo_desconocido_falla() {
        let mut ctx = HleContext::new();
        let err = ctx.dispatch("libSceNoExiste", 0x1234, &[]).unwrap_err();
        assert_eq!(err, HleError::UnknownModule("libSceNoExiste".to_owned()));
    }

    #[test]
    fn registro_de_stub_y_despacho() {
        let mut ctx = HleContext::new();
        ctx.register_stub("libScePad", 0xDEAD_BEEF);
        assert_eq!(ctx.dispatch("libScePad", 0xDEAD_BEEF, &[1, 2]).unwrap(), 0);
        assert_eq!(ctx.dispatch_count(), 1);
    }

    #[test]
    fn dispatcher_fase2_carga_tablas_y_despacha_nids_reales() {
        let mut disp = dispatcher::HleDispatcher::with_default_tables();
        assert_eq!(disp.module_count(), 9);
        assert_eq!(disp.module_nid_count("libSceAgc"), 71);
        assert_eq!(disp.module_nid_count("libSceAgcDriver"), 36);
        assert_eq!(disp.module_nid_count("libScePsml"), 13);
        assert_eq!(disp.module_nid_count("libSceVideoOut"), 15);
        assert!(disp.module_nid_count("libkernel") >= 172);
        assert!(disp.module_nid_count("libSceSysmodule") >= 4);
        assert!(disp.module_nid_count("libc") >= 138);
        assert!(disp.module_nid_count("libSceLibcInternal") >= 138);
        assert_eq!(disp.module_nid_count("libSceLibcInternalExt"), 6);
        assert!(disp.registered_nid_count() >= 590);

        let dm = disp.dispatch_nid("libkernel", "pO96TwzOm5E#1#J", &[]);
        assert!(!dm.used_fallback);
        assert_eq!(dm.symbol_name, "sceKernelGetDirectMemorySize");
        assert_eq!(dm.value, 12 * 1024 * 1024 * 1024);

        let vo = disp.dispatch_nid("libSceVideoOut", "Up36PTk687E", &[]);
        assert!(!vo.used_fallback);
        assert!(vo.value >= 1);

        let flip1 = disp.dispatch_nid("libSceVideoOut", "U46NwOiJpys#A#B", &[]);
        assert_eq!(flip1.value, 0);
        let flip2 = disp.dispatch_nid("libSceAgcDriver", "cwbxjPSJ7WQ", &[]);
        assert_eq!(flip2.value, 0);
        assert_eq!(disp.state.flip_count, 2);

        let eq_true = disp.dispatch_nid("libkernel", "3PtV6p3QNX4", &[42, 42]);
        assert_eq!(eq_true.value, 1);

        let fb = disp.dispatch_nid("libScePad", "NoExisteNID", &[]);
        assert!(fb.used_fallback);
        assert_eq!(fb.value, 0);
        assert_eq!(disp.state.fallback_dispatches, 1);
        assert_eq!(disp.total_dispatches(), 6);

        // Fase 4: libSceSysmodule registrado + despacho por slot con limite.
        assert!(disp.is_known_nid("libSceSysmodule", "g8cM39EUZ6o#q#o"));
        assert!(disp.is_implemented_nid("libSceSysmodule", "eR2bZFAAU0Q"));
        let load = disp.dispatch_slot(0, "libSceSysmodule", "g8cM39EUZ6o#q#o", &[1]);
        assert!(!load.used_fallback);
        assert_eq!(load.symbol_name, "sceSysmoduleLoadModule");
        assert_eq!(load.value, 0);
        assert_eq!(disp.state.slot_trace.len(), 1);
        assert_eq!(disp.state.slot_trace[0].0, 0);
        assert_eq!(disp.state.slot_trace[0].2, "g8cM39EUZ6o");
        assert_eq!(disp.state.slot_trace_detailed.len(), 1);
        assert_eq!(disp.state.slot_trace_detailed[0].symbol_name, "sceSysmoduleLoadModule");
        assert_eq!(disp.state.slot_trace_detailed[0].args6[0], 1);

        // Limite de despachos HLE: al alcanzar max_hle_calls se bloquea el siguiente.
        disp.reset_probe_window(1);
        let _ = disp.dispatch_slot(1, "libkernel", "pO96TwzOm5E", &[]);
        assert!(!disp.state.hle_call_limit_reached);
        let blocked = disp.dispatch_slot(2, "libkernel", "pO96TwzOm5E", &[]);
        assert!(disp.state.hle_call_limit_reached);
        assert!(blocked.used_fallback);
        assert_eq!(blocked.value, 0);
        // La llamada bloqueada queda registrada como ultima entrada de la traza.
        assert_eq!(
            disp.state.slot_trace_detailed.last().map(|e| e.slot_index),
            Some(2)
        );
    }

    #[test]
    fn fase5_hle_heap_guard_tls_y_sync() {
        let mut disp = dispatcher::HleDispatcher::with_default_tables();

        // 1. __cxa_guard_acquire devuelve 1 la primera vez y 0 tras release.
        let mut guard_var: u64 = 0;
        let g_ptr = (&mut guard_var as *mut u64) as usize as u64;
        assert_eq!(disp.dispatch_nid("libc", "3GPpjQdAMTw", &[g_ptr]).value, 1);
        assert_eq!(disp.dispatch_nid("libc", "9rAeANT2tyE", &[g_ptr]).value, 0);
        assert_eq!(disp.dispatch_nid("libc", "3GPpjQdAMTw", &[g_ptr]).value, 0);

        // 2. sceLibcMspaceMemalign devuelve memoria real alineada y escribible.
        let mspace_ptr = disp.dispatch_nid("libc", "iF1iQHzxBJU", &[1, 64, 128]).value;
        assert_ne!(mspace_ptr, 0);
        assert_eq!(mspace_ptr % 64, 0);
        assert!(disp.state.guest_heap.contains_address(mspace_ptr));
        let _ = disp.dispatch_nid("libc", "Vla-Z+eXlxo", &[1, mspace_ptr]);
        assert_eq!(disp.state.guest_heap.stats.active_allocs, 0);

        // 3. __tls_get_addr resuelve DTV[module_id] + offset.
        disp.state.register_tls_module_base(2, 0x0000_7000_1000);
        let tls_index: [u64; 2] = [2, 0x48];
        let ti_ptr = tls_index.as_ptr() as usize as u64;
        let tls_res = disp.dispatch_nid("libkernel", "vNe1w4diLCs", &[ti_ptr]);
        assert!(!tls_res.used_fallback);
        assert_eq!(tls_res.value, 0x0000_7000_1048);

        // 4. pthread_key_create / setspecific / getspecific.
        let mut key: u32 = 0;
        let k_ptr = (&mut key as *mut u32) as usize as u64;
        assert_eq!(disp.dispatch_nid("libkernel", "geDaqgH9lTg", &[k_ptr, 0]).value, 0);
        assert_ne!(key, 0);
        assert_eq!(disp.dispatch_nid("libkernel", "+BzXYkqYeLE", &[key as u64, 0xCAFE_BABE]).value, 0);
        assert_eq!(disp.dispatch_nid("libkernel", "eoht7mQOCmo", &[key as u64]).value, 0xCAFE_BABE);

        // 5. sceKernelGetProcParam y __error devuelven punteros validos.
        assert_ne!(disp.dispatch_nid("libkernel", "959qrazPIrg", &[]).value, 0);
        assert_ne!(disp.dispatch_nid("libkernel", "9BcDykPmo1I", &[]).value, 0);
    }
}
