//! `yotei-hle`: capa base de High-Level Emulation para modulos `libSce*` de PS5.
//!
//! Fase 0: registro de modulos y despacho de stubs (`HleContext`).
//! Fase 2: despachador real por par `(modulo, nid)` (`HleDispatcher`) con
//! tablas para `libSceAgc`, `libSceAgcDriver`, `libScePsml`, `libSceVideoOut`
//! y `libkernel`.

pub mod agc;
pub mod agc_driver;
pub mod ajm;
pub mod ampr;
pub mod atrac9;
pub mod audio_out2;
pub mod dispatcher;
pub mod guest_heap;
pub mod kernel;
pub mod libc;
pub mod libc_internal;
pub mod pm4;
pub mod psml;
pub mod rtc;
pub mod subsystems;
pub mod sync;
pub mod sysmodule;
pub mod vfs;
pub mod video_out;
pub mod videodec2;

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
        assert!(disp.module_count() >= 31);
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
            disp.state.slot_trace_detailed.back().map(|e| e.slot_index),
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

    #[test]
    fn fase6_bufer_circular_histograma_y_fallbacks() {
        let mut disp = dispatcher::HleDispatcher::with_default_tables();
        disp.reset_probe_window(200);

        // Despachamos 80 llamadas (> 64) para verificar el comportamiento FIFO circular.
        for i in 0..75u64 {
            let _ = disp.dispatch_slot(10, "libkernel", "pO96TwzOm5E", &[i]);
        }
        for i in 0..3u64 {
            let _ = disp.dispatch_slot(20, "libSceDesconocido", "FakeNidFase6", &[i]);
        }
        for i in 0..2u64 {
            let _ = disp.dispatch_slot(30, "libkernel", "NH6xARDOVv8", &[i]);
        }

        assert_eq!(
            disp.state.slot_trace_detailed.len(),
            dispatcher::DEFAULT_RING_TRACE_CAPACITY
        );
        assert_eq!(
            disp.state.slot_trace.len(),
            dispatcher::DEFAULT_RING_TRACE_CAPACITY
        );
        // La primera entrada en ventana debe ser la secuencia #17 (80 - 64 + 1) y la ultima #80.
        assert_eq!(disp.state.slot_trace_detailed.front().unwrap().call_seq, 17);
        assert_eq!(disp.state.slot_trace_detailed.back().unwrap().call_seq, 80);

        // Resumen de fallbacks/stubs: ordenado descendente por conteo.
        let unimpl = disp.unimplemented_summary();
        assert_eq!(unimpl.len(), 2);
        assert_eq!(unimpl[0].module, "libSceDesconocido");
        assert_eq!(unimpl[0].nid, "FakeNidFase6");
        assert_eq!(unimpl[0].count, 3);
        assert!(!unimpl[0].known_in_table); // fallback generico
        assert!(!unimpl[0].implemented);
        assert_eq!(unimpl[1].module, "libkernel");
        assert_eq!(unimpl[1].nid, "NH6xARDOVv8");
        assert_eq!(unimpl[1].count, 2);
        assert!(unimpl[1].known_in_table); // stub0 conocido
        assert!(!unimpl[1].implemented);

        // Histograma global ordenado descendente.
        let hist = disp.nid_histogram();
        assert_eq!(hist[0].module, "libkernel");
        assert_eq!(hist[0].nid, "pO96TwzOm5E");
        assert_eq!(hist[0].count, 75);
    }

    #[test]
    fn fase6_agc_structs_sysmodule_y_subsistemas() {
        let mut disp = dispatcher::HleDispatcher::with_default_tables();

        // 1. libSceAgc::2JtWUUiYBXs devuelve tabla AGC valida (resuelve 0x16cbf19).
        let table_ptr = disp.dispatch_nid("libSceAgc", "2JtWUUiYBXs", &[0]).value;
        assert_ne!(table_ptr, 0);
        assert!(disp.state.guest_heap.contains_address(table_ptr));
        unsafe {
            let base = table_ptr as usize as *const u8;
            assert_ne!(std::ptr::read_unaligned(base.add(0x00) as *const u64), 0);
            assert_ne!(std::ptr::read_unaligned(base.add(0x30) as *const u64), 0);
            assert_eq!(
                std::ptr::read_unaligned(base.add(0x38) as *const u32),
                agc::AGC_REG_DEFAULTS_COUNT as u32
            );
        }

        // 2. libSceAgc::f3dg2CSgRKY aloja Shader con header en +0x00, code en +0x10 y size en +0x44.
        let mut out_shader: u64 = 0;
        let out_ptr = (&mut out_shader as *mut u64) as usize as u64;
        let res = disp.dispatch_nid(
            "libSceAgc",
            "f3dg2CSgRKY",
            &[out_ptr, 0x1111_2222, 0x3333_4444],
        );
        assert_eq!(res.value, 0);
        assert_ne!(out_shader, 0);
        unsafe {
            let base = out_shader as usize as *const u8;
            assert_eq!(std::ptr::read_unaligned(base.add(0x00) as *const u64), 0x1111_2222);
            assert_eq!(std::ptr::read_unaligned(base.add(0x10) as *const u64), 0x3333_4444);
            assert_eq!(std::ptr::read_unaligned(base.add(0x44) as *const u32), 256);
        }

        // 3. libSceSysmodule mantiene tabla real de modulos cargados.
        const MODULE_ID: u64 = 0x001B;
        assert_eq!(
            disp.dispatch_nid("libSceSysmodule", "fMP5NHUOaMk", &[MODULE_ID]).value,
            0x805A_1000
        );
        assert_eq!(
            disp.dispatch_nid("libSceSysmodule", "g8cM39EUZ6o", &[MODULE_ID]).value,
            0
        );
        assert_eq!(
            disp.dispatch_nid("libSceSysmodule", "fMP5NHUOaMk", &[MODULE_ID]).value,
            0
        );
        assert_eq!(
            disp.dispatch_nid("libSceSysmodule", "fMP5NHUOaMk", &[MODULE_ID + 1]).value,
            0x805A_1000
        );
        assert_eq!(
            disp.dispatch_nid("libSceSysmodule", "eR2bZFAAU0Q", &[MODULE_ID]).value,
            0
        );
        assert_eq!(
            disp.dispatch_nid("libSceSysmodule", "fMP5NHUOaMk", &[MODULE_ID]).value,
            0x805A_1000
        );

        // 4. Subsistemas libSce* y scePthreadCreate.
        let mut user_id: i32 = 0;
        let u_ptr = (&mut user_id as *mut i32) as usize as u64;
        assert_eq!(
            disp.dispatch_nid("libSceUserService", "CdWp0oHWGr0", &[u_ptr]).value,
            0
        );
        assert_ne!(user_id, 0);
        let pad_h = disp.dispatch_nid("libScePad", "xk0AcarP3V4", &[user_id as u64, 0, 0, 0]).value;
        assert!(pad_h >= 1);
        assert_eq!(
            disp.dispatch_nid("libSceCoredump", "8zLSfEfW5AU", &[0, 0]).value,
            0
        );
        assert_eq!(
            disp.dispatch_nid("libSceSaveData_native", "TywrFKCoLGY", &[0]).value,
            0
        );
        let mut tid: u64 = 0;
        let tid_ptr = (&mut tid as *mut u64) as usize as u64;
        assert_eq!(
            disp.dispatch_nid("libkernel", "6UgtwV+0zb4", &[tid_ptr, 0, 0x1000, 0, 0]).value,
            0
        );
        assert_ne!(tid, 0);
        assert_eq!(disp.state.spawned_thread_requests, 1);

        // 5. snprintf en libc HLE construye rutas reales.
        let mut buf = [0u8; 64];
        let fmt = b"/app0/%s/%s.%s\0";
        let s1 = b"cache_ps5\0";
        let s2 = b"all_shaders\0";
        let s3 = b"xpps\0";
        let n = disp.dispatch_nid(
            "libc",
            "eLdDw6l0-bU",
            &[
                buf.as_mut_ptr() as usize as u64,
                buf.len() as u64,
                fmt.as_ptr() as usize as u64,
                s1.as_ptr() as usize as u64,
                s2.as_ptr() as usize as u64,
                s3.as_ptr() as usize as u64,
            ],
        );
        let expected = b"/app0/cache_ps5/all_shaders.xpps";
        assert_eq!(n.value as usize, expected.len());
        assert_eq!(&buf[..expected.len()], expected);
    }

    #[test]
    fn fase6_vfs_solo_lectura_rechaza_escritura_y_escape() {
        let mut disp = dispatcher::HleDispatcher::with_default_tables();

        // Directorio temporal aislado fuera del juego para probar lectura real y rechazo de escritura.
        let tmp_root = std::env::temp_dir().join(format!(
            "yotei_vk_vfs_test_{}",
            std::process::id()
        ));
        let sub_dir = tmp_root.join("cache_ps5");
        std::fs::create_dir_all(&sub_dir).expect("crear dir temporal VFS");
        let sample_file = sub_dir.join("sample.bin");
        let payload = b"YOTEI_VFS_READONLY_OK_1234567890";
        std::fs::write(&sample_file, payload).expect("escribir archivo temporal de prueba");

        disp.state.set_game_root_dir(tmp_root.clone());

        // 1. Apertura solo lectura por libc::fopen + fseek/ftell/fread/fclose.
        let path_c = b"/app0/cache_ps5/sample.bin\0";
        let mode_rb = b"rb\0";
        let fp = disp
            .dispatch_nid(
                "libc",
                "xeYO4u7uyJ0",
                &[
                    path_c.as_ptr() as usize as u64,
                    mode_rb.as_ptr() as usize as u64,
                ],
            )
            .value;
        assert_ne!(fp, 0);
        // fseek(fp, 0, SEEK_END) + ftell(fp) + fseek(fp, 0, SEEK_SET) + fread + fclose.
        assert_eq!(disp.dispatch_nid("libc", "rQFVBXp-Cxg", &[fp, 0, 2]).value, 0);
        assert_eq!(
            disp.dispatch_nid("libc", "Qazy8LmXTvw", &[fp]).value,
            payload.len() as u64
        );
        assert_eq!(disp.dispatch_nid("libc", "rQFVBXp-Cxg", &[fp, 0, 0]).value, 0);
        let mut fbuf = [0u8; 64];
        let fitems = disp
            .dispatch_nid(
                "libc",
                "lbB+UlZqVG0",
                &[fbuf.as_mut_ptr() as usize as u64, 1, (payload.len() + 1) as u64, fp],
            )
            .value;
        assert_eq!(fitems as usize, payload.len());
        assert_eq!(&fbuf[..payload.len()], payload);
        assert_eq!(disp.dispatch_nid("libc", "LxcEU+ICu8U", &[fp]).value, 1);
        assert_eq!(disp.dispatch_nid("libc", "uodLYyUip20", &[fp]).value, 0);

        // API directa ReadOnlyVfs: lectura, seek, fstat, rechazo EROFS y bloqueo de escape `..`.
        let mut read_buf = [0u8; 64];
        let fd = disp
            .state
            .vfs
            .open_readonly("/app0/cache_ps5/sample.bin", 0)
            .expect("open_readonly debe abrir archivo existente");
        let nread = disp.state.vfs.read(fd, &mut read_buf).expect("read ok");
        assert_eq!(nread, payload.len());
        assert_eq!(&read_buf[..nread], payload);
        assert_eq!(disp.state.vfs.seek(fd, 0, vfs::SEEK_END).unwrap(), payload.len() as u64);
        assert_eq!(disp.state.vfs.fstat_fd(fd).unwrap(), (payload.len() as u64, false));
        assert!(disp.state.vfs.close(fd).is_ok());

        // 2. Cualquier flag o modo de escritura debe rechazarse con EROFS.
        assert_eq!(
            disp.state.vfs.open_readonly("/app0/cache_ps5/sample.bin", 0x0001),
            Err(vfs::ERRNO_EROFS)
        );
        assert_eq!(
            disp.state.vfs.open_readonly("/app0/cache_ps5/nuevo.bin", 0x0202),
            Err(vfs::ERRNO_EROFS)
        );
        assert_eq!(
            disp.state.vfs.fopen_readonly("/app0/cache_ps5/sample.bin", "wb"),
            Err(vfs::ERRNO_EROFS)
        );
        assert_eq!(
            disp.state.vfs.fopen_readonly("/app0/cache_ps5/sample.bin", "rb+"),
            Err(vfs::ERRNO_EROFS)
        );
        assert!(disp.state.vfs.stats.writes_rejected >= 4);

        // 3. Path traversal (`..`) y rutas fuera de `/app0/` deben bloquearse con ENOENT.
        assert_eq!(
            disp.state.vfs.open_readonly("/app0/../escape.txt", 0),
            Err(vfs::ERRNO_ENOENT)
        );
        assert_eq!(
            disp.state.vfs.open_readonly("/etc/passwd", 0),
            Err(vfs::ERRNO_ENOENT)
        );

        // 4. sceKernelOpen / sceKernelRead / sceKernelWrite / sceKernelClose via dispatcher.
        let kfd = disp
            .dispatch_nid(
                "libkernel",
                "1G3lF1Gg1k8",
                &[path_c.as_ptr() as usize as u64, 0, 0],
            )
            .value as i64;
        assert!(kfd >= 100);
        let mut kbuf = [0u8; 32];
        let kn = disp
            .dispatch_nid(
                "libkernel",
                "Cg4srZ6TKbU",
                &[kfd as u64, kbuf.as_mut_ptr() as usize as u64, kbuf.len() as u64],
            )
            .value as usize;
        assert_eq!(kn, 32);
        assert_eq!(&kbuf, &payload[..32]);
        // sceKernelWrite sobre fd del VFS debe devolver SCE_KERNEL_ERROR_EROFS.
        assert_eq!(
            disp.dispatch_nid(
                "libkernel",
                "4wSze92BhLI",
                &[kfd as u64, kbuf.as_ptr() as usize as u64, 4],
            )
            .value,
            vfs::SCE_KERNEL_ERROR_EROFS
        );
        assert_eq!(
            disp.dispatch_nid("libkernel", "UK2Tl2DWUns", &[kfd as u64]).value,
            0
        );

        // 5. st_mtim no nulo (+0x28/+0x30) en sceKernelStat, sceKernelFstat y sceKernelAprGetFileStat.
        let assert_nonzero_stat = |sb: &[u8; 120], expected_size: i64| {
            let st_size = i64::from_le_bytes(sb[0x48..0x50].try_into().unwrap());
            let mt_sec = i64::from_le_bytes(sb[0x28..0x30].try_into().unwrap());
            let mt_nsec = i64::from_le_bytes(sb[0x30..0x38].try_into().unwrap());
            let bt_sec = i64::from_le_bytes(sb[0x68..0x70].try_into().unwrap());
            assert_eq!(st_size, expected_size);
            assert!(mt_sec != 0 || mt_nsec != 0, "st_mtim no debe ser 0");
            assert_eq!(bt_sec, mt_sec);
        };
        let mut sb_stat = [0u8; 120];
        assert_eq!(
            disp.dispatch_nid(
                "libkernel",
                "eV9wAD2riIA",
                &[
                    path_c.as_ptr() as usize as u64,
                    sb_stat.as_mut_ptr() as usize as u64,
                ],
            )
            .value,
            0
        );
        assert_nonzero_stat(&sb_stat, payload.len() as i64);

        let kfd2 = disp
            .dispatch_nid(
                "libkernel",
                "1G3lF1Gg1k8",
                &[path_c.as_ptr() as usize as u64, 0, 0],
            )
            .value;
        let mut sb_fstat = [0u8; 120];
        assert_eq!(
            disp.dispatch_nid(
                "libkernel",
                "kBwCPsYX-m4",
                &[kfd2, sb_fstat.as_mut_ptr() as usize as u64],
            )
            .value,
            0
        );
        assert_nonzero_stat(&sb_fstat, payload.len() as i64);
        assert_eq!(
            disp.dispatch_nid("libkernel", "UK2Tl2DWUns", &[kfd2]).value,
            0
        );

        let (apr_id, apr_sz) = disp
            .state
            .vfs
            .apr_resolve_path("/app0/cache_ps5/sample.bin")
            .expect("apr_resolve_path ok");
        assert_eq!(apr_sz, payload.len() as u64);
        let mut sb_apr = [0u8; 120];
        assert_eq!(
            disp.dispatch_nid(
                "libkernel",
                "ApkYaHb8Sek",
                &[u64::from(apr_id), sb_apr.as_mut_ptr() as usize as u64],
            )
            .value,
            0
        );
        assert_nonzero_stat(&sb_apr, payload.len() as i64);

        let _ = std::fs::remove_dir_all(&tmp_root);
    }

    #[test]
    fn fase7_sync_real_mutex_cond_rwlock_eflag_sema_equeue_y_sleep() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;
        use std::thread;
        use std::time::{Duration, Instant};

        let engine = Arc::new(sync::SyncEngine::new());

        // 1. Mutex Normal contendido entre 4 hilos reales.
        let mtx_normal = engine.create_mutex(0x1000, sync::MutexKind::Normal);
        let shared_counter = Arc::new(AtomicUsize::new(0));
        let mut handles = Vec::new();
        for idx in 0..4u64 {
            let eng = Arc::clone(&engine);
            let m = Arc::clone(&mtx_normal);
            let ctr = Arc::clone(&shared_counter);
            let tid = 100 + idx;
            handles.push(thread::spawn(move || {
                for _ in 0..100 {
                    assert_eq!(m.lock(tid, &eng, None), sync::SCE_OK);
                    let cur = ctr.load(Ordering::Relaxed);
                    ctr.store(cur + 1, Ordering::Relaxed);
                    assert_eq!(m.unlock(tid), sync::SCE_OK);
                }
            }));
        }
        for h in handles {
            h.join().expect("hilo mutex debe terminar");
        }
        assert_eq!(shared_counter.load(Ordering::SeqCst), 400);

        // 2. Mutex Recursive, ErrorCheck y Adaptive (EDEADLK en auto-relock).
        let mtx_rec = engine.create_mutex(0x1010, sync::MutexKind::Recursive);
        assert_eq!(mtx_rec.lock(10, &engine, None), sync::SCE_OK);
        assert_eq!(mtx_rec.lock(10, &engine, None), sync::SCE_OK);
        assert_eq!(mtx_rec.try_lock(20), sync::SCE_KERNEL_ERROR_EBUSY);
        assert_eq!(mtx_rec.unlock(10), sync::SCE_OK);
        assert_eq!(mtx_rec.try_lock(20), sync::SCE_KERNEL_ERROR_EBUSY);
        assert_eq!(mtx_rec.unlock(10), sync::SCE_OK);
        assert_eq!(mtx_rec.try_lock(20), sync::SCE_OK);
        assert_eq!(mtx_rec.unlock(20), sync::SCE_OK);

        let mtx_adapt = engine.create_mutex(0x1020, sync::MutexKind::Adaptive);
        assert_eq!(mtx_adapt.lock(11, &engine, None), sync::SCE_OK);
        assert_eq!(
            mtx_adapt.lock(11, &engine, None),
            sync::SCE_KERNEL_ERROR_EDEADLK
        );
        assert_eq!(mtx_adapt.unlock(11), sync::SCE_OK);

        let mtx_ec = engine.create_mutex(0x1030, sync::MutexKind::ErrorCheck);
        assert_eq!(mtx_ec.lock(12, &engine, None), sync::SCE_OK);
        assert_eq!(
            mtx_ec.lock(12, &engine, None),
            sync::SCE_KERNEL_ERROR_EDEADLK
        );
        assert_eq!(mtx_ec.unlock(99), sync::SCE_KERNEL_ERROR_EPERM);
        assert_eq!(mtx_ec.unlock(12), sync::SCE_OK);

        // 3. Condvar productor-consumidor entre hilos reales.
        let cv_mtx = engine.create_mutex(0x2000, sync::MutexKind::Normal);
        let cv = engine.create_cond(0x2010);
        let ready = Arc::new(AtomicUsize::new(0));
        let waiter = {
            let eng = Arc::clone(&engine);
            let m = Arc::clone(&cv_mtx);
            let c = Arc::clone(&cv);
            let r = Arc::clone(&ready);
            thread::spawn(move || {
                assert_eq!(m.lock(21, &eng, None), sync::SCE_OK);
                while r.load(Ordering::Acquire) == 0 {
                    assert_eq!(c.wait(&m, 21, &eng, None), sync::SCE_OK);
                }
                assert_eq!(m.unlock(21), sync::SCE_OK);
            })
        };
        thread::sleep(Duration::from_millis(10));
        assert_eq!(cv_mtx.lock(22, &engine, None), sync::SCE_OK);
        ready.store(1, Ordering::Release);
        cv.signal();
        assert_eq!(cv_mtx.unlock(22), sync::SCE_OK);
        waiter.join().expect("hilo condvar debe despertar");

        // 4. RwLock: multiples lectores concurrentes y escritor exclusivo.
        let rw = engine.create_rwlock(0x3000);
        assert_eq!(rw.rdlock(31, &engine, None), sync::SCE_OK);
        assert_eq!(rw.rdlock(32, &engine, None), sync::SCE_OK);
        assert_eq!(rw.try_wrlock(33), sync::SCE_KERNEL_ERROR_EBUSY);
        assert_eq!(rw.unlock(31), sync::SCE_OK);
        assert_eq!(rw.unlock(32), sync::SCE_OK);
        assert_eq!(rw.wrlock(33, &engine, None), sync::SCE_OK);
        assert_eq!(rw.unlock(33), sync::SCE_OK);

        // 5. EventFlag: espera AND con CLEAR_PAT entre hilos reales.
        let ef_handle = engine.create_eflag(0);
        let ef = engine.get_eflag(ef_handle).expect("eflag creado");
        let ef_waiter = {
            let eng = Arc::clone(&engine);
            let ef_c = Arc::clone(&ef);
            thread::spawn(move || {
                let (rc, pat) = ef_c.wait(
                    0x3,
                    sync::EVF_WAITMODE_AND | sync::EVF_WAITMODE_CLEAR_PAT,
                    &eng,
                    Some(Instant::now() + Duration::from_secs(2)),
                );
                assert_eq!(rc, sync::SCE_OK);
                assert_eq!(pat & 0x3, 0x3);
            })
        };
        thread::sleep(Duration::from_millis(10));
        assert_eq!(ef.set(0x1), sync::SCE_OK);
        assert_eq!(ef.set(0x2), sync::SCE_OK);
        ef_waiter.join().expect("eflag waiter debe completar");
        assert_eq!(ef.poll(0x3, sync::EVF_WAITMODE_AND).0, sync::SCE_KERNEL_ERROR_EBUSY);

        // 6. Semaforo: productor-consumidor.
        let sem_handle = engine.create_sema(0, 4);
        let sem = engine.get_sema(sem_handle).expect("sema creado");
        let sem_waiter = {
            let eng = Arc::clone(&engine);
            let s = Arc::clone(&sem);
            thread::spawn(move || {
                assert_eq!(
                    s.wait(2, &eng, Some(Instant::now() + Duration::from_secs(2))),
                    sync::SCE_OK
                );
            })
        };
        thread::sleep(Duration::from_millis(10));
        assert_eq!(sem.signal(2), sync::SCE_OK);
        sem_waiter.join().expect("sema waiter debe completar");

        // 7. Equeue + UserEvent: disparo y consumo de evento.
        let eq_handle = engine.create_equeue();
        let eq = engine.get_equeue(eq_handle).expect("equeue creado");
        assert_eq!(eq.add_user_event(7), sync::SCE_OK);
        let eq_waiter = {
            let eng = Arc::clone(&engine);
            let eq_c = Arc::clone(&eq);
            thread::spawn(move || {
                let (rc, evs) = eq_c.wait(4, &eng, Some(Instant::now() + Duration::from_secs(2)));
                assert_eq!(rc, sync::SCE_OK);
                assert_eq!(evs.len(), 1);
                assert_eq!(evs[0].ident, 7);
                assert_eq!(evs[0].udata, 0xDEAD_BEEF);
            })
        };
        thread::sleep(Duration::from_millis(10));
        assert_eq!(eq.trigger_user_event(7, 0xDEAD_BEEF), sync::SCE_OK);
        eq_waiter.join().expect("equeue waiter debe recibir evento");

        // 8. sleep_cooperative debe abortar rapido al activar `stop_requested`.
        let t0 = Instant::now();
        let sleeper = {
            let eng = Arc::clone(&engine);
            thread::spawn(move || eng.sleep_cooperative(Duration::from_secs(5)))
        };
        thread::sleep(Duration::from_millis(15));
        engine.request_stop();
        assert_eq!(sleeper.join().expect("sleeper debe terminar"), sync::SCE_OK);
        assert!(t0.elapsed() < Duration::from_millis(500));
    }

    #[test]
    fn fase7_apr_y_ampr_lectura_solo_lectura() {
        let mut disp = dispatcher::HleDispatcher::with_default_tables();

        let tmp_root = std::env::temp_dir().join(format!(
            "yotei_vk_apr_test_{}",
            std::process::id()
        ));
        let sub_dir = tmp_root.join("cache_ps5");
        std::fs::create_dir_all(&sub_dir).expect("crear dir temporal APR");
        let sample_file = sub_dir.join("apr_sample.bin");
        let payload = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ_APR_AMPR_OK";
        std::fs::write(&sample_file, payload).expect("escribir archivo temporal APR");

        disp.state.set_game_root_dir(tmp_root.clone());

        // 1. sceKernelAprResolveFilepathsToIds con ruta relativa y prefijo `/app0/`.
        let p1 = b"/app0/cache_ps5/apr_sample.bin\0";
        let p2 = b"/app0/../escape.bin\0";
        let path_ptrs: [u64; 2] = [p1.as_ptr() as usize as u64, p2.as_ptr() as usize as u64];
        let mut ids: [u32; 2] = [0; 2];
        let mut err_idx: u32 = 99;
        let rc = disp.dispatch_nid(
            "libkernel",
            "WT-5NKy42fw",
            &[
                path_ptrs.as_ptr() as usize as u64,
                1,
                ids.as_mut_ptr() as usize as u64,
                (&mut err_idx as *mut u32) as usize as u64,
            ],
        );
        assert_eq!(rc.value, 0);
        assert_ne!(ids[0], 0);
        assert_eq!(err_idx, 0);

        // Path traversal debe fallar con ENOENT.
        let rc_esc = disp.dispatch_nid(
            "libkernel",
            "WT-5NKy42fw",
            &[
                unsafe { path_ptrs.as_ptr().add(1) } as usize as u64,
                1,
                unsafe { ids.as_mut_ptr().add(1) } as usize as u64,
                (&mut err_idx as *mut u32) as usize as u64,
            ],
        );
        assert_eq!(rc_esc.value, vfs::SCE_KERNEL_ERROR_ENOENT);

        // 2. sceKernelAprGetFileStat devuelve tamano exacto del archivo.
        let mut stat_buf = [0u8; 128];
        let st_rc = disp.dispatch_nid(
            "libkernel",
            "ApkYaHb8Sek",
            &[ids[0] as u64, stat_buf.as_mut_ptr() as usize as u64],
        );
        assert_eq!(st_rc.value, 0);
        let st_size = u64::from_le_bytes(stat_buf[0x48..0x50].try_into().unwrap());
        assert_eq!(st_size, payload.len() as u64);

        // 3. Flujo libSceAmpr + sceKernelAprSubmitCommandBufferAndGetResult leyendo desde offset 10.
        let cmd_buf_obj: u64 = 0x0000_5555_0000_1000;
        let backing_buf: [u8; 256] = [0u8; 256];
        let mut dst_buf = [0u8; 26];
        let mut res_buf = [0xFFu32; 4];
        let mut submit_id: u32 = 0;

        assert_eq!(disp.dispatch_nid("libSceAmpr", "8aI7R7WaOlc", &[cmd_buf_obj]).value, 0);
        assert_eq!(disp.dispatch_nid("libSceAmpr", "a8uLzYY--tM", &[cmd_buf_obj]).value, 0);
        assert_eq!(
            disp.dispatch_nid(
                "libSceAmpr",
                "N-FSPA4S3nI",
                &[cmd_buf_obj, backing_buf.as_ptr() as usize as u64, backing_buf.len() as u64],
            )
            .value,
            0
        );
        assert_eq!(
            disp.dispatch_nid(
                "libSceAmpr",
                "mQ16-QdKv7k",
                &[
                    cmd_buf_obj,
                    0,
                    0,
                    ids[0] as u64,
                    dst_buf.as_mut_ptr() as usize as u64,
                    dst_buf.len() as u64,
                    10,
                ],
            )
            .value,
            0
        );
        assert_eq!(
            disp.dispatch_nid("libSceAmpr", "gzndltBEzWc", &[cmd_buf_obj]).value,
            1
        );
        assert_eq!(
            disp.dispatch_nid(
                "libkernel",
                "ASoW5WE-UPo",
                &[
                    cmd_buf_obj,
                    0,
                    res_buf.as_mut_ptr() as usize as u64,
                    (&mut submit_id as *mut u32) as usize as u64,
                ],
            )
            .value,
            0
        );
        assert_eq!(res_buf[0], 0);
        assert_ne!(submit_id, 0);
        assert_eq!(&dst_buf, &payload[10..36]);
        assert_eq!(disp.dispatch_nid("libkernel", "26Y4A1h4q4g", &[submit_id as u64]).value, 0);
        assert_eq!(disp.dispatch_nid("libSceAmpr", "Qs1xtplKo0U", &[cmd_buf_obj]).value, 0);
        assert_eq!(disp.dispatch_nid("libSceAmpr", "GuchCTefuZw", &[cmd_buf_obj]).value, 0);

        let _ = std::fs::remove_dir_all(&tmp_root);
    }

    #[test]
    fn fase20_apr_split_lock_deferred_and_bytes_read() {
        let tmp_root = std::env::temp_dir().join(format!(
            "yotei_vk_apr_split_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp_root);
        std::fs::create_dir_all(&tmp_root).expect("crear temp root");
        let payload = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
        std::fs::write(tmp_root.join("stream.bin"), payload).expect("escribir stream.bin");

        let mut disp = dispatcher::HleDispatcher::with_default_tables();
        disp.state.vfs.set_root_dir(tmp_root.clone());

        let path_cstr = b"/app0/stream.bin\0";
        let path_ptrs = [path_cstr.as_ptr() as usize as u64];
        let mut ids = [0u32; 1];
        let mut err_idx = 99u32;
        assert_eq!(
            disp.dispatch_nid(
                "libkernel",
                "WT-5NKy42fw",
                &[
                    path_ptrs.as_ptr() as usize as u64,
                    1,
                    ids.as_mut_ptr() as usize as u64,
                    (&mut err_idx as *mut u32) as usize as u64,
                ],
            )
            .value,
            0
        );

        let cmd_buf_obj: u64 = 0x0000_5555_0000_2000;
        let mut dst_a = [0u8; 10];
        let mut dst_b = [0u8; 16];
        let marker = std::sync::atomic::AtomicU64::new(0);
        let mut res_buf = [0xFFu32; 3];
        let mut submit_id: u32 = 0;

        // Dos lecturas consecutivas del mismo archivo + marcador de finalizacion en orden.
        assert_eq!(disp.dispatch_nid("libSceAmpr", "8aI7R7WaOlc", &[cmd_buf_obj]).value, 0);
        assert_eq!(
            disp.dispatch_nid(
                "libSceAmpr",
                "mQ16-QdKv7k",
                &[cmd_buf_obj, 0, 0, ids[0] as u64, dst_a.as_mut_ptr() as usize as u64, dst_a.len() as u64, 0],
            )
            .value,
            0
        );
        assert_eq!(
            disp.dispatch_nid(
                "libSceAmpr",
                "mQ16-QdKv7k",
                &[cmd_buf_obj, 0, 0, ids[0] as u64, dst_b.as_mut_ptr() as usize as u64, dst_b.len() as u64, 10],
            )
            .value,
            0
        );
        assert_eq!(
            disp.dispatch_nid(
                "libSceAmpr",
                "j0+3uJMxYJY",
                &[cmd_buf_obj, (&marker as *const std::sync::atomic::AtomicU64) as usize as u64, 0xCAFE_BABE_1234_5678, 0],
            )
            .value,
            0
        );

        // `dispatch_nid_deferred` debe devolver `PendingBlockingOp::AprExecute` sin haber leido aun.
        let (out, pending) = disp.dispatch_nid_deferred(
            "libkernel",
            "ASoW5WE-UPo",
            &[
                cmd_buf_obj,
                0,
                res_buf.as_mut_ptr() as usize as u64,
                (&mut submit_id as *mut u32) as usize as u64,
            ],
        );
        assert_eq!(out.value, 0);
        assert_eq!(marker.load(std::sync::atomic::Ordering::Acquire), 0);
        assert_eq!(submit_id, 0);
        let op = pending.expect("se esperaba PendingBlockingOp::AprExecute");
        assert!(matches!(op, sync::PendingBlockingOp::AprExecute(_)));

        // Al ejecutar fuera de lock se leen ambos rangos, se escribe el marcador, out_res y out_id.
        assert_eq!(op.execute(), 0);
        assert_eq!(&dst_a, &payload[0..10]);
        assert_eq!(&dst_b, &payload[10..26]);
        assert_eq!(
            marker.load(std::sync::atomic::Ordering::Acquire),
            0xCAFE_BABE_1234_5678
        );
        assert_eq!(res_buf[0], 0);
        assert_ne!(submit_id, 0);
        assert_eq!(disp.state.vfs.total_bytes_read(), 26);

        // Camino rapido: command buffer vacio no encola PendingBlockingOp.
        let mut empty_id: u32 = 0;
        let (out_empty, pending_empty) = disp.dispatch_nid_deferred(
            "libkernel",
            "qvMUCyyaCSI",
            &[cmd_buf_obj, 0, (&mut empty_id as *mut u32) as usize as u64],
        );
        assert_eq!(out_empty.value, 0);
        assert!(pending_empty.is_none());
        assert_ne!(empty_id, 0);

        let _ = std::fs::remove_dir_all(&tmp_root);
    }

    #[test]
    fn fase7_map_fixed_region_subrangos_16kib_y_range_writable() {
        let mut heap = guest_heap::GuestAllocator::new();

        // Reservamos un bloque de 256 KiB alineado a 64 KiB y mapeamos subrangos de 16 KiB encima.
        let base = heap.map_region(256 * 1024, 0x1_0000);
        assert_ne!(base, 0);
        assert_eq!(base % 0x1_0000, 0);

        for i in 0..8u64 {
            let sub = base + i * 0x4000;
            let mapped = heap.map_fixed_region(sub, 0x4000);
            assert_eq!(mapped, sub);
            assert!(guest_heap::ensure_guest_range_writable(sub, 0x4000));
            unsafe {
                std::ptr::write_volatile(sub as usize as *mut u64, 0xA500_0000 + i);
                assert_eq!(
                    std::ptr::read_volatile(sub as usize as *const u64),
                    0xA500_0000 + i
                );
            }
        }

        // Direccion nula o no mapeada debe ser rechazada por ensure_guest_range_writable.
        assert!(!guest_heap::ensure_guest_range_writable(0, 64));
        assert!(!guest_heap::ensure_guest_range_writable(0x1000, 64));
    }

    #[test]
    fn fase25_batch_map_supports_over_64_entries() {
        let mut disp = dispatcher::HleDispatcher::with_default_tables();
        const N: usize = 80;
        const CHUNK: u64 = 0x1_0000;
        let base: u64 = 0x0000_00A0_0000_0000;

        let mut entries = vec![0u8; N * 32];
        for i in 0..N {
            let e = &mut entries[i * 32..(i + 1) * 32];
            e[0x00..0x08].copy_from_slice(&(base + (i as u64) * CHUNK).to_le_bytes());
            e[0x10..0x18].copy_from_slice(&CHUNK.to_le_bytes());
            e[0x1C..0x20].copy_from_slice(&0u32.to_le_bytes()); // MAP_DIRECT
        }
        let mut processed: i32 = -1;
        let rc = disp
            .dispatch_nid(
                "libkernel",
                "2SKEx6bSq-4",
                &[
                    entries.as_ptr() as usize as u64,
                    N as u64,
                    &mut processed as *mut i32 as usize as u64,
                ],
            )
            .value;
        assert_eq!(rc, 0);
        assert_eq!(processed, N as i32);
        // Entradas mas alla del antiguo tope de 64 deben estar mapeadas y escribibles.
        assert!(guest_heap::ensure_guest_range_writable(base + 64 * CHUNK, CHUNK as usize));
        assert!(guest_heap::ensure_guest_range_writable(base + 79 * CHUNK, CHUNK as usize));

        for i in 0..N {
            let e = &mut entries[i * 32..(i + 1) * 32];
            e[0x1C..0x20].copy_from_slice(&1u32.to_le_bytes()); // UNMAP
        }
        let mut unmapped: i32 = -1;
        let rc_unmap = disp
            .dispatch_nid(
                "libkernel",
                "2SKEx6bSq-4",
                &[
                    entries.as_ptr() as usize as u64,
                    N as u64,
                    &mut unmapped as *mut i32 as usize as u64,
                ],
            )
            .value;
        assert_eq!(rc_unmap, 0);
        assert_eq!(unmapped, N as i32);
    }

    #[test]
    fn fase8_video_out_ciclo_completo_y_equeue_display() {
        use std::time::{Duration, Instant};

        let mut disp = dispatcher::HleDispatcher::with_default_tables();

        // 1. Abrir puerto de salida principal.
        let handle = disp.dispatch_nid("libSceVideoOut", "Up36PTk687E", &[0xFF, 0, 0, 0]).value as i32;
        assert!(handle > 0);
        assert_eq!(disp.state.video_out.ports_opened_total, 1);

        // 2. Configurar atributos de framebuffer 4K (3840x2160) y registrar 2 buffers.
        let mut attr_buf = [0u8; 48];
        assert_eq!(
            disp.dispatch_nid(
                "libSceVideoOut",
                "PjS5uASwcV8",
                &[attr_buf.as_mut_ptr() as usize as u64, 0x8000_0000, 1, 3840, 2160, 0],
            )
            .value,
            0
        );
        let mut buffers_raw = [0u64; 8]; // 2 entradas SceVideoOutBuffers (32 B c/u)
        buffers_raw[0] = 0x0000_4000_0000;
        buffers_raw[4] = 0x0000_4200_0000;
        assert_eq!(
            disp.dispatch_nid(
                "libSceVideoOut",
                "rKBUtgRrtbk",
                &[
                    handle as u64,
                    0,
                    0,
                    buffers_raw.as_ptr() as usize as u64,
                    2,
                    attr_buf.as_ptr() as usize as u64,
                ],
            )
            .value,
            0
        );
        assert_eq!(disp.state.video_out.register_buffers_calls, 1);
        assert_eq!(disp.state.video_out.registered_buffers_total, 2);
        assert_eq!(disp.state.video_out.last_registered_width, 3840);
        assert_eq!(disp.state.video_out.last_registered_height, 2160);

        // 3. Vincular una GuestEqueue al puerto para validar el evento EVFILT_DISPLAY al hacer flip.
        let eq_handle = disp.state.sync.create_equeue();
        let eq = disp.state.sync.get_equeue(eq_handle).expect("equeue creada");
        assert_eq!(
            disp.state
                .video_out
                .add_flip_event(handle, eq_handle, 0xCAFE_1234, &disp.state.sync),
            0
        );

        // 4. Enviar flip y comprobar GetFlipStatus, IsFlipPending == 0 y entrega en GuestEqueue.
        assert_eq!(disp.dispatch_nid("libSceVideoOut", "CBiu4mCE1DA", &[handle as u64, 0]).value, 0);
        assert_eq!(
            disp.dispatch_nid("libSceVideoOut", "U46NwOiJpys", &[handle as u64, 1, 1, 42]).value,
            0
        );
        assert_eq!(disp.dispatch_nid("libSceVideoOut", "zgXifHT9ErY", &[handle as u64]).value, 0);
        assert_eq!(disp.state.video_out.submits_flip_total, 1);
        assert_eq!(disp.state.video_out.last_flip_buffer_index, 1);
        assert_eq!(disp.state.video_out.last_flip_arg, 42);

        let mut flip_status = [0u8; 64];
        assert_eq!(
            disp.dispatch_nid(
                "libSceVideoOut",
                "SbU3dwp80lQ",
                &[handle as u64, flip_status.as_mut_ptr() as usize as u64],
            )
            .value,
            0
        );
        let count = u64::from_le_bytes(flip_status[0..8].try_into().unwrap());
        let flip_arg = i64::from_le_bytes(flip_status[24..32].try_into().unwrap());
        let flip_pending = i32::from_le_bytes(flip_status[52..56].try_into().unwrap());
        let current_buf = i32::from_le_bytes(flip_status[56..60].try_into().unwrap());
        assert_eq!(count, 1);
        assert_eq!(flip_arg, 42);
        assert_eq!(flip_pending, 0);
        assert_eq!(current_buf, 1);

        let (rc, evs) = eq.wait(4, &disp.state.sync, Some(Instant::now() + Duration::from_secs(1)));
        assert_eq!(rc, sync::SCE_OK);
        assert_eq!(evs.len(), 1);
        assert_eq!(evs[0].filter, sync::GuestEqueue::EVFILT_DISPLAY);
        assert_eq!(evs[0].udata, 0xCAFE_1234);

        // 5. Desregistrar buffers limpia el set del puerto.
        assert_eq!(disp.dispatch_nid("libSceVideoOut", "N5KDtkIjjJ4", &[handle as u64, 0]).value, 0);
        assert!(disp.state.video_out.ports.get(&handle).unwrap().buffer_sets.is_empty());
    }

    #[test]
    fn fase8_rtc_ticks_y_conversiones_utc() {
        let mut disp = dispatcher::HleDispatcher::with_default_tables();

        // 1. Reloj UTC actual debe superar UNIX_EPOCH_TICKS.
        let mut tick_now: u64 = 0;
        let mut tick_net: u64 = 0;
        assert_eq!(
            disp.dispatch_nid("libSceRtc", "18B2NS1y9UU", &[(&mut tick_now as *mut u64) as usize as u64])
                .value,
            0
        );
        assert_eq!(
            disp.dispatch_nid("libSceRtc", "zO9UL3qIINQ", &[(&mut tick_net as *mut u64) as usize as u64])
                .value,
            0
        );
        assert!(tick_now > rtc::UNIX_EPOCH_TICKS);
        assert!(tick_net >= tick_now);

        // 2. Roundtrip exacto con timestamp Unix conocido: 1700000000 = 2023-11-14 22:13:20 UTC.
        let mut dt = rtc::SceRtcDateTime::default();
        assert_eq!(
            disp.dispatch_nid(
                "libSceRtc",
                "bDEVVP4bTjQ",
                &[(&mut dt as *mut rtc::SceRtcDateTime) as usize as u64, 1_700_000_000],
            )
            .value,
            0
        );
        assert_eq!((dt.year, dt.month, dt.day, dt.hour, dt.minute, dt.second), (2023, 11, 14, 22, 13, 20));

        let mut tick_roundtrip: u64 = 0;
        assert_eq!(
            disp.dispatch_nid(
                "libSceRtc",
                "8w-H19ip48I",
                &[
                    (&dt as *const rtc::SceRtcDateTime) as usize as u64,
                    (&mut tick_roundtrip as *mut u64) as usize as u64,
                ],
            )
            .value,
            0
        );
        assert_eq!(tick_roundtrip, rtc::UNIX_EPOCH_TICKS + 1_700_000_000u64 * 1_000_000);

        // 3. sceRtcTickAddDays (+10 dias) y sceRtcSetTick.
        let mut tick_plus10: u64 = 0;
        assert_eq!(
            disp.dispatch_nid(
                "libSceRtc",
                "NR1J0N7L2xY",
                &[
                    (&mut tick_plus10 as *mut u64) as usize as u64,
                    (&tick_roundtrip as *const u64) as usize as u64,
                    10,
                ],
            )
            .value,
            0
        );
        let mut dt_plus10 = rtc::SceRtcDateTime::default();
        assert_eq!(
            disp.dispatch_nid(
                "libSceRtc",
                "ueega6v3GUw",
                &[
                    (&mut dt_plus10 as *mut rtc::SceRtcDateTime) as usize as u64,
                    (&tick_plus10 as *const u64) as usize as u64,
                ],
            )
            .value,
            0
        );
        assert_eq!((dt_plus10.year, dt_plus10.month, dt_plus10.day), (2023, 11, 24));

        // 4. Conversion UTC <-> local consistente.
        let mut tick_local: u64 = 0;
        assert_eq!(
            disp.dispatch_nid(
                "libSceRtc",
                "M1TvFst-jrM",
                &[
                    (&tick_plus10 as *const u64) as usize as u64,
                    (&mut tick_local as *mut u64) as usize as u64,
                ],
            )
            .value,
            0
        );
        assert_eq!(tick_local, tick_plus10);
    }

    #[test]
    fn fase8_audio_out2_ciclo_handles_u64_y_estado() {
        let mut disp = dispatcher::HleDispatcher::with_default_tables();

        assert_eq!(disp.dispatch_nid("libSceAudioOut2", "g2tViFIohHE", &[]).value, 0);

        // QueryMemory informa requisitos no nulos.
        let mut mem_info = [0u64; 4];
        assert_eq!(
            disp.dispatch_nid(
                "libSceAudioOut2",
                "pDmme7Bgm6E",
                &[0, mem_info.as_mut_ptr() as usize as u64],
            )
            .value,
            0
        );
        assert!(mem_info[0] >= 64 * 1024);

        // ContextCreate escribe handle u64 en args[3], UserCreate en args[1], PortCreate en args[2].
        let mut ctx_h: u64 = 0;
        let mut user_h: u64 = 0;
        let mut port_h: u64 = 0;
        assert_eq!(
            disp.dispatch_nid(
                "libSceAudioOut2",
                "0x6o1VVAYSY",
                &[0, 0, 0, (&mut ctx_h as *mut u64) as usize as u64],
            )
            .value,
            0
        );
        assert_ne!(ctx_h, 0);
        assert_eq!(
            disp.dispatch_nid(
                "libSceAudioOut2",
                "xywYcRB7nbQ",
                &[0, (&mut user_h as *mut u64) as usize as u64],
            )
            .value,
            0
        );
        assert_ne!(user_h, 0);
        assert_eq!(
            disp.dispatch_nid(
                "libSceAudioOut2",
                "JK2wamZPzwM",
                &[user_h, 0, (&mut port_h as *mut u64) as usize as u64],
            )
            .value,
            0
        );
        assert_ne!(port_h, 0);

        // sceAudioOut2PortGetState devuelve layout verificado en eboot+0x344bcc.
        let mut port_state = [0u8; 24];
        assert_eq!(
            disp.dispatch_nid(
                "libSceAudioOut2",
                "gatEUKG+Ea4",
                &[port_h, port_state.as_mut_ptr() as usize as u64],
            )
            .value,
            0
        );
        assert_eq!(u16::from_le_bytes(port_state[0..2].try_into().unwrap()), 1); // output conectado
        assert_eq!(port_state[2], 2); // stereo 2ch
        assert_eq!(i16::from_le_bytes(port_state[4..6].try_into().unwrap()), 100);

        // sceAudioOut2ContextGetQueueLevel (R7d0F1g2qsU) escribe *rsi=0 y *rdx=1.
        let mut q_cur: u32 = 99;
        let mut q_avail: u32 = 0;
        assert_eq!(
            disp.dispatch_nid(
                "libSceAudioOut2",
                "R7d0F1g2qsU",
                &[
                    ctx_h,
                    (&mut q_cur as *mut u32) as usize as u64,
                    (&mut q_avail as *mut u32) as usize as u64,
                ],
            )
            .value,
            0
        );
        assert_eq!(q_cur, 0);
        assert_eq!(q_avail, 1);

        // Push y Advance contabilizan actividad y Destroy limpia recursos.
        assert_eq!(disp.dispatch_nid("libSceAudioOut2", "aII9h5nli9U", &[ctx_h, 0, 1]).value, 0);
        assert_eq!(disp.dispatch_nid("libSceAudioOut2", "PE2zHMqLSHs", &[ctx_h]).value, 0);
        {
            let audio = disp.state.audio_out2.lock().unwrap_or_else(|e| e.into_inner());
            assert_eq!(audio.pushes_total, 1);
            assert_eq!(audio.advances_total, 1);
        }
        assert_eq!(disp.dispatch_nid("libSceAudioOut2", "cd+Rtw+D1x8", &[port_h]).value, 0);
        assert_eq!(disp.dispatch_nid("libSceAudioOut2", "IaZXJ9M79uo", &[user_h]).value, 0);
        assert_eq!(disp.dispatch_nid("libSceAudioOut2", "on6ZH7Abo10", &[ctx_h]).value, 0);
    }

    #[test]
    fn fase8_regresion_0x16c2884_agc_tabla_shader_y_pm4() {
        use std::time::{Duration, Instant};

        let mut disp = dispatcher::HleDispatcher::with_default_tables();

        // 1. Regresion 0x16c2884 + Fase 19: todos los 51 hashes usados por eboot.bin deben
        //    existir en la tabla real V11 (137 entradas) con offsets GFX10.3/Oberon validos.
        let table_ptr = disp.dispatch_nid("libSceAgc", "2JtWUUiYBXs", &[0]).value;
        assert_ne!(table_ptr, 0);
        unsafe {
            let tbl = table_ptr as usize as *const u8;
            let entries_ptr = std::ptr::read_unaligned(tbl.add(0x30) as *const u64) as usize as *const u32;
            let count = std::ptr::read_unaligned(tbl.add(0x38) as *const u32) as usize;
            assert_eq!(count, agc::AGC_REG_DEFAULTS_COUNT);
            assert_eq!(count, 137);
            let mut by_hash = std::collections::HashMap::new();
            for i in 0..count {
                let hash = std::ptr::read_unaligned(entries_ptr.add(i * 3));
                let slot_ref = std::ptr::read_unaligned(entries_ptr.add(i * 3 + 1));
                by_hash.insert(hash, slot_ref);
            }
            for &(expected_hash, _size) in agc::AGC_CONFIG_HASHES.iter() {
                let slot_ref = *by_hash
                    .get(&expected_hash)
                    .expect("hash esperado de AGC debe existir en tabla V11");
                let sub_idx = (slot_ref & 3) as usize;
                let entry_idx = ((slot_ref & 0x3fc) >> 2) as usize;
                let sub_ptr = std::ptr::read_unaligned(tbl.add(sub_idx * 8) as *const u64) as usize as *const u64;
                let block_ptr = std::ptr::read_unaligned(sub_ptr.add(entry_idx)) as usize as *const u32;
                let reg_offset = std::ptr::read_unaligned(block_ptr);
                assert_ne!(reg_offset, u32::MAX, "offset no puede ser centinela -1 (0xffffffff)");
                assert!(reg_offset <= 0x04ff, "offset fuera de rango GFX10.3: 0x{reg_offset:x}");
            }
        }

        // 2. sce::Agc::Shader con cabecera "1234" real propaga m_stage (+0x5a) y m_codeSize (+0x44).
        let mut shader_hdr = [0u8; 0x80];
        shader_hdr[0..4].copy_from_slice(b"1234");
        shader_hdr[0x44..0x48].copy_from_slice(&512u32.to_le_bytes());
        shader_hdr[0x5a] = 2; // Pixel Shader
        let mut out_shader: u64 = 0;
        assert_eq!(
            disp.dispatch_nid(
                "libSceAgc",
                "f3dg2CSgRKY",
                &[
                    (&mut out_shader as *mut u64) as usize as u64,
                    shader_hdr.as_ptr() as usize as u64,
                    0x7777_8888,
                ],
            )
            .value,
            0
        );
        unsafe {
            let sh = out_shader as usize as *const u8;
            assert_eq!(std::ptr::read_unaligned(sh.add(0x44) as *const u32), 512);
            assert_eq!(*sh.add(0x5a), 2);
            assert_ne!(std::ptr::read_unaligned(sh.add(0x08) as *const u64), 0);
            assert_ne!(std::ptr::read_unaligned(sh.add(0x28) as *const u64), 0);
        }

        // 3. Emision PM4 encadenada (VEGu4dixjUg + xSAR0LTcRKM + i1jyy49AjXU) + SubmitDcb
        //    debe seguir INDIRECT_BUFFER, escribir el GPU label y disparar EVFILT_GRAPHICS_CORE.
        assert_eq!(disp.dispatch_nid("libSceAgc", "VEGu4dixjUg", &[]).value, 16);
        let mut chunk0 = [0u32; 32];
        let mut chunk1 = [0u32; 32];
        let mut cb0: [u64; 7] = [
            chunk0.as_mut_ptr() as usize as u64,
            unsafe { chunk0.as_mut_ptr().add(chunk0.len()) } as usize as u64,
            chunk0.as_mut_ptr() as usize as u64,
            unsafe { chunk0.as_mut_ptr().add(chunk0.len()) } as usize as u64,
            0,
            0,
            0,
        ];
        let mut cb1: [u64; 7] = [
            chunk1.as_mut_ptr() as usize as u64,
            unsafe { chunk1.as_mut_ptr().add(chunk1.len()) } as usize as u64,
            chunk1.as_mut_ptr() as usize as u64,
            unsafe { chunk1.as_mut_ptr().add(chunk1.len()) } as usize as u64,
            0,
            0,
            0,
        ];

        let mut gpu_label: u64 = 0;
        let expected_val: u64 = 0x1234_5678_9ABC_DEF0;
        let mut eop_label: u64 = 0;
        let expected_eop: u64 = 0xCAFE_BABE_0000_0001;
        // Emitimos WRITE_DATA + RELEASE_MEM (con int_sel=2) en chunk1 y encadenamos chunk0 -> chunk1 con INDIRECT_BUFFER.
        assert_ne!(
            disp.dispatch_nid(
                "libSceAgc",
                "i1jyy49AjXU",
                &[
                    cb1.as_mut_ptr() as usize as u64,
                    4,
                    0,
                    (&mut gpu_label as *mut u64) as usize as u64,
                    (&expected_val as *const u64) as usize as u64,
                    2,
                ],
            )
            .value,
            0
        );
        assert_ne!(
            disp.dispatch_nid(
                "libSceAgc",
                "wr23dPKyWc0",
                &[
                    cb1.as_mut_ptr() as usize as u64,
                    0x28,
                    0x200,
                    1,
                    0,
                    (&mut eop_label as *mut u64) as usize as u64,
                    2,
                    expected_eop,
                    0,
                    1,
                    2,
                    0x42,
                ],
            )
            .value,
            0
        );
        let chunk1_dwords = ((cb1[2] - cb1[0]) / 4) as u64;
        assert_ne!(
            disp.dispatch_nid(
                "libSceAgc",
                "xSAR0LTcRKM",
                &[
                    cb0.as_mut_ptr() as usize as u64,
                    1,
                    0,
                    chunk1.as_ptr() as usize as u64,
                    chunk1_dwords,
                ],
            )
            .value,
            0
        );

        // Suscribir GuestEqueue a EVFILT_GRAPHICS_CORE y enviar DCB.
        let eq_h = disp.state.sync.create_equeue();
        let eq = disp.state.sync.get_equeue(eq_h).expect("equeue creada");
        assert_eq!(
            disp.dispatch_nid("libSceAgcDriver", "w2rJhmD+dsE", &[eq_h, 0x10, 0xBEEF]).value,
            0
        );
        #[repr(C)]
        struct SubmitDesc {
            cmd_ptr: u64,
            size_dwords: u32,
            flag: u32,
        }
        let desc = SubmitDesc {
            cmd_ptr: chunk0.as_ptr() as usize as u64,
            size_dwords: ((cb0[2] - cb0[0]) / 4) as u32,
            flag: 0,
        };
        assert_eq!(
            disp.dispatch_nid(
                "libSceAgcDriver",
                "UglJIZjGssM",
                &[(&desc as *const SubmitDesc) as usize as u64],
            )
            .value,
            0
        );
        assert_eq!(gpu_label, expected_val);
        assert_eq!(eop_label, expected_eop);
        assert_eq!(disp.state.agc.dcb_submits, 1);
        assert!(disp.state.agc.pm4_packets_parsed >= 3);

        let (rc, evs) = eq.wait(4, &disp.state.sync, Some(Instant::now() + Duration::from_secs(1)));
        assert_eq!(rc, sync::SCE_OK);
        assert_eq!(evs.len(), 1);
        assert_eq!(evs[0].filter, sync::GuestEqueue::EVFILT_GRAPHICS_CORE);
        assert_eq!(evs[0].udata, 0xBEEF);

        // 4. YUeqkyT7mEQ (sce::Agc::Core::setFlip) registra flip en VideoOutState.
        let v_handle = disp.dispatch_nid("libSceVideoOut", "Up36PTk687E", &[0xFF, 0, 0, 0]).value;
        assert_eq!(
            disp.dispatch_nid("libSceAgc", "YUeqkyT7mEQ", &[cb0.as_mut_ptr() as usize as u64, v_handle, 0, 1, 7])
                .value,
            0
        );
        assert_eq!(disp.state.video_out.submits_flip_total, 1);
        assert_eq!(disp.state.video_out.last_flip_arg, 7);
    }

    #[test]
    fn fase10_sysservice_3rq5aqfnstu_trinity_y_ampr_aux() {
        let mut disp = dispatcher::HleDispatcher::with_default_tables();

        // 1. libSceSystemService::3RQ5aQfnstU(bool *out_skip_splash) escribe 0u8 para habilitar intro/splash.
        let mut flag: u8 = 0xFF;
        assert_eq!(
            disp.dispatch_nid(
                "libSceSystemService",
                "3RQ5aQfnstU",
                &[(&mut flag as *mut u8) as usize as u64],
            )
            .value,
            0
        );
        assert_eq!(flag, 0);

        // 2. libkernel::tU5e3f9gSiU (sceKernelIsTrinityMode) devuelve 0 (PS5 base) sin contar fallback.
        assert_eq!(disp.dispatch_nid("libkernel", "tU5e3f9gSiU", &[]).value, 0);
        // 3. libSceAmpr::j0+3uJMxYJY (auxiliar command buffer) devuelve 0 sin fallback.
        assert_eq!(disp.dispatch_nid("libSceAmpr", "j0+3uJMxYJY", &[0, 0, 0, 1]).value, 0);
        assert!(disp.unimplemented_summary().is_empty());
    }

    #[test]
    fn fase10_videodec2_ciclo_completo_y_nv12_bt709() {
        use std::ffi::c_void;

        unsafe extern "C" fn mock_create(
            _codec: u32,
            _w: u32,
            _h: u32,
            _ctx: *mut c_void,
        ) -> *mut c_void {
            0x1234usize as *mut c_void
        }
        unsafe extern "C" fn mock_destroy(_inst: *mut c_void, _ctx: *mut c_void) {}
        unsafe extern "C" fn mock_reset(_inst: *mut c_void, _ctx: *mut c_void) {}
        unsafe extern "C" fn mock_decode(
            _inst: *mut c_void,
            au_ptr: *const u8,
            au_size: usize,
            _pts: u64,
            nv12_out: *mut u8,
            nv12_cap: usize,
            out_w: *mut u32,
            out_h: *mut u32,
            out_stride: *mut u32,
            out_written: *mut usize,
            _ctx: *mut c_void,
        ) -> i32 {
            if au_ptr.is_null() || au_size == 0 {
                return 0;
            }
            let w = 16usize;
            let h = 16usize;
            let need = w * h * 3 / 2;
            if nv12_cap < need {
                return -1;
            }
            unsafe {
                // Plano Y = 235 (blanco BT.709), plano UV = 128 (acromatico).
                std::ptr::write_bytes(nv12_out, 235, w * h);
                std::ptr::write_bytes(nv12_out.add(w * h), 128, w * h / 2);
                *out_w = w as u32;
                *out_h = h as u32;
                *out_stride = w as u32;
                *out_written = need;
            }
            1
        }

        let mut disp = dispatcher::HleDispatcher::with_default_tables();
        disp.state.videodec2.shared.set_host_hooks(videodec2::Videodec2HostHooks {
            create_fn: Some(mock_create),
            destroy_fn: Some(mock_destroy),
            reset_fn: Some(mock_reset),
            decode_fn: Some(mock_decode),
            user_ctx: std::ptr::null_mut(),
        });

        // 1. QueryComputeMemoryInfo + AllocateComputeQueue.
        let mut comp_mem = [0u64; 3];
        comp_mem[0] = 0x18;
        assert_eq!(
            disp.dispatch_nid(
                "libSceVideodec2",
                "RnDibcGCPKw",
                &[0, comp_mem.as_mut_ptr() as usize as u64],
            )
            .value,
            0
        );
        assert!(comp_mem[1] >= 64 * 1024);

        let mut queue_h: u64 = 0;
        assert_eq!(
            disp.dispatch_nid(
                "libSceVideodec2",
                "eD+X2SmxUt4",
                &[
                    0,
                    comp_mem.as_ptr() as usize as u64,
                    (&mut queue_h as *mut u64) as usize as u64,
                ],
            )
            .value,
            0
        );
        assert_ne!(queue_h, 0);

        // 2. QueryDecoderMemoryInfo (SCE_VIDEODEC2_TYPE_AVC = 1, 1920x1080) -> maxFrameBufferSize > 0.
        let mut cfg = [0u8; 0x30];
        cfg[0x00..0x08].copy_from_slice(&0x30u64.to_le_bytes());
        cfg[0x0C..0x10].copy_from_slice(&1u32.to_le_bytes()); // AVC
        cfg[0x10..0x14].copy_from_slice(&1920u32.to_le_bytes());
        cfg[0x14..0x18].copy_from_slice(&1080u32.to_le_bytes());
        let mut dec_mem = [0u8; 0x48];
        dec_mem[0x00..0x08].copy_from_slice(&0x48u64.to_le_bytes());
        assert_eq!(
            disp.dispatch_nid(
                "libSceVideodec2",
                "qqMCwlULR+E",
                &[cfg.as_ptr() as usize as u64, dec_mem.as_mut_ptr() as usize as u64],
            )
            .value,
            0
        );
        let max_fb = u64::from_le_bytes(dec_mem[0x38..0x40].try_into().unwrap());
        let fb_align = u64::from_le_bytes(dec_mem[0x40..0x48].try_into().unwrap());
        assert!(max_fb >= 1920 * 1080 * 3 / 2);
        assert!(fb_align.is_power_of_two() && fb_align >= 256);

        // 3. CreateDecoder + Reset.
        let mut dec_h: u64 = 0;
        assert_eq!(
            disp.dispatch_nid(
                "libSceVideodec2",
                "CNNRoRYd8XI",
                &[
                    cfg.as_ptr() as usize as u64,
                    dec_mem.as_ptr() as usize as u64,
                    (&mut dec_h as *mut u64) as usize as u64,
                ],
            )
            .value,
            0
        );
        assert_ne!(dec_h, 0);
        assert_eq!(disp.state.videodec2.shared.telemetry().last_codec_type, videodec2::VIDEODEC2_CODEC_AVC);
        assert_eq!(disp.dispatch_nid("libSceVideodec2", "wJXikG6QFN8", &[dec_h]).value, 0);

        // 4. Decode: prepara PendingBlockingOp fuera del lock y escribe NV12 + OutputInfo + RGBA8.
        let au = [0x00u8, 0x00, 0x00, 0x01, 0x65, 0x88, 0x84, 0x21];
        let mut input_data = [0u64; 6];
        input_data[0] = 0x30;
        input_data[1] = au.as_ptr() as usize as u64;
        input_data[2] = au.len() as u64;
        input_data[3] = 1000; // pts
        input_data[4] = 900;  // dts
        input_data[5] = 0x55AA;

        let mut guest_nv12 = vec![0u8; 4096];
        let mut fb_desc = [0u64; 4];
        fb_desc[0] = 0x20;
        fb_desc[1] = guest_nv12.as_mut_ptr() as usize as u64;
        fb_desc[2] = guest_nv12.len() as u64;

        let mut out_info = [0u8; 0x50];
        out_info[0x00..0x08].copy_from_slice(&0x50u64.to_le_bytes());

        let (decode_outcome, pending) = disp.dispatch_nid_deferred(
            "libSceVideodec2",
            "852F5+q6+iM",
            &[
                dec_h,
                input_data.as_ptr() as usize as u64,
                fb_desc.as_ptr() as usize as u64,
                out_info.as_mut_ptr() as usize as u64,
            ],
        );
        assert_eq!(decode_outcome.value, 0);
        match pending.expect("PendingBlockingOp::Videodec2Decode") {
            sync::PendingBlockingOp::Videodec2Decode(job) => assert_eq!(job.execute(), 0),
            _ => panic!("Se esperaba PendingBlockingOp::Videodec2Decode"),
        }
        assert_eq!(out_info[0x08], 1); // isValid == 1
        assert_eq!(guest_nv12[0], 235); // plano Y escrito en memoria invitada
        let tel = disp.state.videodec2.shared.telemetry();
        assert_eq!(tel.frames_decoded, 1);
        assert_eq!((tel.last_width, tel.last_height), (16, 16));
        assert!(tel.host_mft_active);
        let mut snap_rgba = vec![0u8; 16 * 16 * 4];
        let (seq, sw, sh) = disp
            .state
            .videodec2
            .shared
            .copy_last_frame_rgba8(&mut snap_rgba, 16, 16)
            .expect("snapshot RGBA8");
        assert_eq!((seq, sw, sh), (1, 16, 16));
        assert_eq!(&snap_rgba[0..4], &[255, 255, 255, 255]);

        // 5. Flush + DeleteDecoder + ReleaseComputeQueue.
        assert_eq!(
            disp.dispatch_nid(
                "libSceVideodec2",
                "l1hXwscLuCY",
                &[dec_h, fb_desc.as_ptr() as usize as u64, out_info.as_mut_ptr() as usize as u64],
            )
            .value,
            0
        );
        if let Some(sync::PendingBlockingOp::Videodec2Decode(job)) = disp.state.pending_blocking_op.take() {
            assert_eq!(job.execute(), 0);
        }
        assert_eq!(disp.dispatch_nid("libSceVideodec2", "jwImxXRGSKA", &[dec_h]).value, 0);
        assert_eq!(disp.dispatch_nid("libSceVideodec2", "UvtA3FAiF4Y", &[queue_h]).value, 0);
        assert_eq!(disp.state.videodec2.shared.telemetry().decoders_active, 0);

        // 6. Verificacion directa de matriz BT.709 NV12 -> RGBA8 (negro, blanco y croma).
        let mut nv12_black = vec![16u8; 4 * 4];
        nv12_black.extend_from_slice(&[128u8; 4 * 2]);
        let mut rgba = vec![0u8; 4 * 4 * 4];
        videodec2::nv12_bt709_to_rgba8(&nv12_black, 4, 4, 4, &mut rgba);
        assert_eq!(&rgba[0..4], &[0, 0, 0, 255]);

        // Rojo aproximado en BT.709 (Y=63, U=102, V=240 -> R alto, G/B bajos).
        let mut nv12_red = vec![63u8; 4 * 4];
        for _ in 0..(4 * 2 / 2) {
            nv12_red.push(102);
            nv12_red.push(240);
        }
        videodec2::nv12_bt709_to_rgba8(&nv12_red, 4, 4, 4, &mut rgba);
        assert!(rgba[0] > 220 && rgba[1] < 30 && rgba[2] < 30 && rgba[3] == 255);
    }

    #[test]
    fn fase11_aio_y_ampr_write_address_ordenado() {
        let tmp_root = std::env::temp_dir().join(format!(
            "yotei_vk_fase11_aio_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp_root);
        std::fs::create_dir_all(&tmp_root).expect("crear tmp_root");
        let payload = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
        std::fs::write(tmp_root.join("stream.bin"), payload).expect("escribir stream.bin");

        let mut disp = dispatcher::HleDispatcher::with_default_tables();
        disp.state.set_game_root_dir(tmp_root.clone());

        // 1. Abrir /app0/stream.bin y validar libkernel AIO (SubmitReadCommands -> Poll -> Delete).
        let path_c = std::ffi::CString::new("/app0/stream.bin").unwrap();
        let fd = disp
            .dispatch_nid("libkernel", "1G3lF1Gg1k8", &[path_c.as_ptr() as usize as u64, 0, 0])
            .value as i32;
        assert!(fd >= 3);

        let mut aio_buf = [0u8; 16];
        #[repr(C)]
        struct AioResult {
            ret_val: i64,
            state: u32,
            _pad: u32,
        }
        #[repr(C)]
        struct AioReq {
            offset: i64,
            nbyte: u64,
            buf: u64,
            result: u64,
            fd: i32,
            _pad: i32,
        }
        let mut aio_res = AioResult { ret_val: -1, state: 0, _pad: 0 };
        let aio_req = AioReq {
            offset: 10,
            nbyte: 16,
            buf: aio_buf.as_mut_ptr() as usize as u64,
            result: (&mut aio_res as *mut AioResult) as usize as u64,
            fd,
            _pad: 0,
        };
        let mut aio_id: i32 = 0;
        assert_eq!(
            disp.dispatch_nid(
                "libkernel",
                "HgX7+AORI58",
                &[
                    (&aio_req as *const AioReq) as usize as u64,
                    1,
                    2,
                    (&mut aio_id as *mut i32) as usize as u64,
                ],
            )
            .value,
            0
        );
        assert!(aio_id > 0);
        assert_eq!(aio_res.ret_val, 16);
        assert_eq!(aio_res.state, 3);
        assert_eq!(&aio_buf, &payload[10..26]);

        let mut polled_state: i32 = 0;
        assert_eq!(
            disp.dispatch_nid(
                "libkernel",
                "2pOuoWoCxdk",
                &[aio_id as u64, (&mut polled_state as *mut i32) as usize as u64],
            )
            .value,
            0
        );
        assert_eq!(polled_state, 3);

        let mut del_ret: i32 = -1;
        assert_eq!(
            disp.dispatch_nid(
                "libkernel",
                "5TgME6AYty4",
                &[aio_id as u64, (&mut del_ret as *mut i32) as usize as u64],
            )
            .value,
            0
        );
        assert_eq!(del_ret, 0);

        // 2. Validar APR + sceAmprCommandBufferWriteAddress_04_00 (j0+3uJMxYJY) en orden.
        let path_ptrs: [u64; 1] = [path_c.as_ptr() as usize as u64];
        let mut ids = [0u32; 1];
        let mut err_idx: u32 = 99;
        assert_eq!(
            disp.dispatch_nid(
                "libkernel",
                "WT-5NKy42fw",
                &[
                    path_ptrs.as_ptr() as usize as u64,
                    1,
                    ids.as_mut_ptr() as usize as u64,
                    (&mut err_idx as *mut u32) as usize as u64,
                ],
            )
            .value,
            0
        );
        let apr_id = ids[0];
        assert_ne!(apr_id, 0);
        let cmd_buf_obj: u64 = 0x0000_5555_0000_2000;
        let backing_buf = [0u8; 256];
        let mut dst_buf = [0u8; 12];
        let mut marker: u64 = 0;
        let mut res_buf = [0xFFu32; 2];
        let mut submit_id: u32 = 0;
        assert_eq!(disp.dispatch_nid("libSceAmpr", "8aI7R7WaOlc", &[cmd_buf_obj]).value, 0);
        assert_eq!(disp.dispatch_nid("libSceAmpr", "a8uLzYY--tM", &[cmd_buf_obj]).value, 0);
        assert_eq!(
            disp.dispatch_nid(
                "libSceAmpr",
                "N-FSPA4S3nI",
                &[cmd_buf_obj, backing_buf.as_ptr() as usize as u64, backing_buf.len() as u64],
            )
            .value,
            0
        );
        assert_eq!(
            disp.dispatch_nid(
                "libSceAmpr",
                "mQ16-QdKv7k",
                &[
                    cmd_buf_obj,
                    0,
                    0,
                    apr_id as u64,
                    dst_buf.as_mut_ptr() as usize as u64,
                    dst_buf.len() as u64,
                    4,
                ],
            )
            .value,
            0
        );
        assert_eq!(
            disp.dispatch_nid(
                "libSceAmpr",
                "j0+3uJMxYJY",
                &[cmd_buf_obj, (&mut marker as *mut u64) as usize as u64, 0x0001_0000_0003, 0],
            )
            .value,
            0
        );
        assert_eq!(
            disp.dispatch_nid(
                "libkernel",
                "ASoW5WE-UPo",
                &[
                    cmd_buf_obj,
                    0,
                    res_buf.as_mut_ptr() as usize as u64,
                    (&mut submit_id as *mut u32) as usize as u64,
                ],
            )
            .value,
            0
        );
        assert_eq!(&dst_buf, &payload[4..16]);
        assert_eq!(marker, 0x0001_0000_0003);

        let _ = std::fs::remove_dir_all(&tmp_root);
    }

    #[test]
    fn fase11_ajm_num_channels_y_alineacion_64b() {
        let mut disp = dispatcher::HleDispatcher::with_default_tables();
        let mut ctx_id: u32 = 0;
        assert_eq!(
            disp.dispatch_nid(
                "libSceAjm",
                "dl+4eHSzUu4",
                &[0, (&mut ctx_id as *mut u32) as usize as u64],
            )
            .value,
            0
        );
        assert_ne!(ctx_id, 0);

        // SCREAM codifica numChannels=12 en flags & 0x7F (0x0C) y recibe el handle en *pInstance.
        let mut inst_id: u32 = 0;
        assert_eq!(
            disp.dispatch_nid(
                "libSceAjm",
                "AxoDrINp4J8",
                &[
                    ctx_id as u64,
                    ajm::SCE_AJM_CODEC_AT9_DEC as u64,
                    0x0C,
                    (&mut inst_id as *mut u32) as usize as u64,
                ],
            )
            .value,
            0
        );
        assert_ne!(inst_id, 0);

        let in_data = [0x5Au8; 2048];
        let mut out_pcm = vec![0xFFu8; 96 * 1024];
        #[repr(C)]
        struct AjmBuf {
            ptr: u64,
            len: u64,
        }
        let in_desc = AjmBuf {
            ptr: in_data.as_ptr() as usize as u64,
            len: in_data.len() as u64,
        };
        let out_desc = AjmBuf {
            ptr: out_pcm.as_mut_ptr() as usize as u64,
            len: out_pcm.len() as u64,
        };
        let mut sideband = [0u32; 8];
        let mut batch_info = [0u64; 4];
        assert_eq!(
            disp.dispatch_nid(
                "libSceAjm",
                "Z9NVCesiP0Q",
                &[
                    batch_info.as_mut_ptr() as usize as u64,
                    inst_id as u64,
                    0,
                    (&in_desc as *const AjmBuf) as usize as u64,
                    1,
                    (&out_desc as *const AjmBuf) as usize as u64,
                    1,
                    sideband.as_mut_ptr() as usize as u64,
                    32,
                ],
            )
            .value,
            0
        );
        let consumed = sideband[2];
        let produced = sideband[3];
        let total_samples = sideband[4];
        assert_eq!(consumed, 2048);
        assert!(produced > 0);
        // 12 canales * 2 bytes = 24 bytes/muestra y multiplo exacto de 64 bytes.
        assert_eq!(produced % 24, 0);
        assert_eq!(produced % 64, 0);
        assert_eq!(produced, total_samples * 24);
        assert_eq!(out_pcm[0], 0);
    }

    #[test]
    fn fase11_pm4_oberon_opcodes_y_draws_dispatches() {
        let mut tracker = pm4::Pm4Tracker::default();
        // Pares `sce::Agc::Register { offset, data }` en memoria invitada para LOAD_CONTEXT_REG_INDEX (0x9F)
        // usando offsets Oberon CB_COLOR0_BASE = 0xA04B (0x5056_b900 << 8) y SCISSOR_BR = 0xA02F (3840x2160).
        let cx_pairs: [u32; 4] = [
            0x004B, 0x5056_B900,
            0x002F, 0x0870_0F00,
        ];
        let cx_addr = cx_pairs.as_ptr() as usize as u64;
        let sh_pairs: [u32; 2] = [0x0008, 0x0010_0000]; // SPI_SHADER_PGM_LO_PS
        let sh_addr = sh_pairs.as_ptr() as usize as u64;
        let ucfg_pairs: [u32; 2] = [0x0010, 0x1234_5678];
        let ucfg_addr = ucfg_pairs.as_ptr() as usize as u64;

        let pkt3 = |op: u8, payload_dwords: usize| -> u32 {
            (3u32 << 30) | (((payload_dwords - 1) as u32) << 16) | ((op as u32) << 8)
        };
        let mut cmd: Vec<u32> = Vec::new();
        // LOAD_CONTEXT_REG_INDEX (0x9F) con modo pares directos (bit 31 de p2).
        cmd.push(pkt3(pm4::IT_LOAD_CONTEXT_REG_INDEX, 4));
        cmd.push((cx_addr & 0xFFFF_FFFC) as u32);
        cmd.push((cx_addr >> 32) as u32);
        cmd.push(0x8000_0000);
        cmd.push(2);
        // LOAD_SH_REG_INDEX (0x63).
        cmd.push(pkt3(pm4::IT_LOAD_SH_REG_INDEX, 4));
        cmd.push((sh_addr & 0xFFFF_FFFC) as u32);
        cmd.push((sh_addr >> 32) as u32);
        cmd.push(0x8000_0000);
        cmd.push(1);
        // LOAD_UCONFIG_REG_INDEX (0x64).
        cmd.push(pkt3(pm4::IT_LOAD_UCONFIG_REG_INDEX, 4));
        cmd.push((ucfg_addr & 0xFFFF_FFFC) as u32);
        cmd.push((ucfg_addr >> 32) as u32);
        cmd.push(0x8000_0000);
        cmd.push(1);
        // DRAW_INDEX_AUTO (0x2D) de 3 vertices.
        cmd.push(pkt3(pm4::IT_DRAW_INDEX_AUTO, 2));
        cmd.push(3);
        cmd.push(0);
        // DISPATCH_DIRECT (0x15) de 8x4x1 grupos.
        cmd.push(pkt3(pm4::IT_DISPATCH_DIRECT, 4));
        cmd.push(8);
        cmd.push(4);
        cmd.push(1);
        cmd.push(1);

        let summary = tracker.process_guest_command_buffer(
            cmd.as_ptr() as usize as u64,
            (cmd.len() * 4) as u32,
            false,
            0,
            &|_| true,
        );
        assert_eq!(summary.draws_in_submit, 1);
        assert_eq!(summary.dispatches_in_submit, 1);
        assert_eq!(tracker.draw_count, 1);
        assert_eq!(tracker.dispatch_count, 1);
        assert_eq!(tracker.last_cb0_base, 0x0050_56B9_0000);
        assert_eq!((tracker.last_cb0_width, tracker.last_cb0_height), (3840, 2160));
        assert!(tracker.dcb_state.uconfig_regs.contains_key(&(pm4::PM4_UCONFIG_REG_BASE + 0x10)));
        let last_d = tracker.recent_draws.back().expect("draw registrado");
        assert_eq!(last_d.count, 3);
        let last_c = tracker.recent_dispatches.back().expect("dispatch registrado");
        assert_eq!((last_c.groups_x, last_c.groups_y, last_c.groups_z), (8, 4, 1));
    }

    #[test]
    fn fase29_audio_ajm_kernel_agc_fast_path_concurrent_handles_disjoint() {
        use std::sync::{Arc, Mutex};

        let sync = Arc::new(sync::SyncEngine::new());
        let audio_out2 = Arc::new(Mutex::new(audio_out2::AudioOut2State::default()));
        let ajm = Arc::new(Mutex::new(ajm::AjmState::default()));

        // Sin fast-path habilitado debe devolver None.
        assert_eq!(
            dispatcher::HleDispatcher::try_fast_path_concurrent(
                &sync,
                &audio_out2,
                &ajm,
                "libSceAudioOut2",
                "g2tViFIohHE",
                &[],
            ),
            None
        );
        unsafe extern "C" fn dummy_spawn(
            _guest_tid: u64,
            _entry_rip: u64,
            _arg: u64,
            _stack_size: u64,
            _name_utf8: *const std::ffi::c_char,
            _user_ctx: *mut std::ffi::c_void,
        ) -> i32 {
            0
        }
        let mut hooks = sync::ThreadHostHooks::default();
        hooks.spawn_fn = Some(dummy_spawn);
        sync.set_host_hooks(hooks, true);
        sync.set_fast_path_allowed(true);

        // 1. AudioOut2 y AJM deben despachar via fast-path con handles disjuntos.
        let mut audio_ctx: u64 = 0;
        let mut audio_port: u64 = 0;
        let mut ajm_ctx: u32 = 0;
        assert_eq!(
            dispatcher::HleDispatcher::try_fast_path_concurrent(
                &sync,
                &audio_out2,
                &ajm,
                "libSceAudioOut2",
                "0x6o1VVAYSY",
                &[0, 0, 0, (&mut audio_ctx as *mut u64) as usize as u64],
            ),
            Some(0)
        );
        assert_eq!(
            dispatcher::HleDispatcher::try_fast_path_concurrent(
                &sync,
                &audio_out2,
                &ajm,
                "libSceAudioOut2",
                "JK2wamZPzwM",
                &[audio_ctx, 0, (&mut audio_port as *mut u64) as usize as u64],
            ),
            Some(0)
        );
        assert_eq!(
            dispatcher::HleDispatcher::try_fast_path_concurrent(
                &sync,
                &audio_out2,
                &ajm,
                "libSceAjm",
                "dl+4eHSzUu4",
                &[0, (&mut ajm_ctx as *mut u32) as usize as u64],
            ),
            Some(0)
        );
        assert!((0x4000_0001..=0x4FFF_FFFF).contains(&(audio_ctx as u32)));
        assert!((0x4000_0001..=0x4FFF_FFFF).contains(&(audio_port as u32)));
        assert!((0x5000_0001..=0x5FFF_FFFF).contains(&ajm_ctx));
        assert_ne!(audio_ctx as u32, ajm_ctx);

        // 2. Primitivas libkernel (usleep, sema signal/poll/wait, cond signal).
        let sema_h = sync.create_sema(0, 4);
        assert_eq!(
            dispatcher::HleDispatcher::try_fast_path_concurrent(
                &sync,
                &audio_out2,
                &ajm,
                "libkernel",
                "1jfXLRVzisc",
                &[0],
            ),
            Some(0)
        );
        assert_eq!(
            dispatcher::HleDispatcher::try_fast_path_concurrent(
                &sync,
                &audio_out2,
                &ajm,
                "libkernel",
                "4czppHBiriw",
                &[sema_h, 1],
            ),
            Some(0)
        );
        assert_eq!(
            dispatcher::HleDispatcher::try_fast_path_concurrent(
                &sync,
                &audio_out2,
                &ajm,
                "libkernel",
                "12wOHk8ywb0",
                &[sema_h, 1],
            ),
            Some(0)
        );

        // 3. Nuevos emisores puros libSceAgc en fast-path.
        let mut buf = [0u32; 64];
        let begin = buf.as_mut_ptr() as usize as u64;
        let end = begin + (buf.len() * 4) as u64;
        let mut cmdbuf: [u64; 7] = [begin, end, begin, end, 0, 0, 0];
        let cb_ptr = cmdbuf.as_mut_ptr() as usize as u64;
        assert_eq!(
            dispatcher::HleDispatcher::try_fast_path_concurrent(
                &sync,
                &audio_out2,
                &ajm,
                "libSceAgc",
                "tSBxhAPyytQ",
                &[cb_ptr, 4],
            ),
            Some(begin)
        );
        assert_eq!(buf[0], 0xC000_2F00);
        assert_eq!(buf[1], 4);

        // 4. Guarda de stop_requested bloquea el fast-path.
        sync.request_stop();
        assert_eq!(
            dispatcher::HleDispatcher::try_fast_path_concurrent(
                &sync,
                &audio_out2,
                &ajm,
                "libSceAudioOut2",
                "g2tViFIohHE",
                &[],
            ),
            None
        );
    }
}
