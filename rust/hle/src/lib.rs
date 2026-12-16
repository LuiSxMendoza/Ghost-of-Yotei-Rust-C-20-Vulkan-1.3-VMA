//! `yotei-hle`: capa base de High-Level Emulation para modulos `libSce*` de PS5.
//!
//! Fase 0: registro de modulos y despacho de stubs (`HleContext`).
//! Fase 2: despachador real por par `(modulo, nid)` (`HleDispatcher`) con
//! tablas para `libSceAgc`, `libSceAgcDriver`, `libScePsml`, `libSceVideoOut`
//! y `libkernel`.

pub mod agc;
pub mod agc_driver;
pub mod ampr;
pub mod dispatcher;
pub mod guest_heap;
pub mod kernel;
pub mod libc;
pub mod libc_internal;
pub mod psml;
pub mod subsystems;
pub mod sync;
pub mod sysmodule;
pub mod vfs;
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
        assert_eq!(disp.module_count(), 26);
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
            let _ = disp.dispatch_slot(30, "libkernel", "tU5e3f9gSiU", &[i]);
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
        assert_eq!(unimpl[1].nid, "tU5e3f9gSiU");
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
            assert_eq!(std::ptr::read_unaligned(base.add(0x38) as *const u32), 0);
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
                &[fbuf.as_mut_ptr() as usize as u64, 1, payload.len() as u64, fp],
            )
            .value;
        assert_eq!(fitems as usize, payload.len());
        assert_eq!(&fbuf[..payload.len()], payload);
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
}
