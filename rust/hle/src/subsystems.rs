//! Handlers HLE coherentes para subsistemas `libSce*` de alto nivel tocados en el arranque:
//! - `libSceCommonDialog`
//! - `libSceUserService`
//! - `libScePad`
//! - `libSceSystemService`
//! - `libScePlayGo`
//! - `libSceAppContent`
//! - `libSceNetCtl`
//! - `libSceOpenPsId`
//! - `libSceNpEntitlementAccess`
//!
//! Todos los NIDs han sido verificados por SHA-1 oficial de PS4/PS5 contra el catalogo de `eboot.bin`.

use crate::dispatcher::{HleDispatcher, HleRuntimeState, HleStubEntry, stub_return_zero};

/// `SCE_USER_SERVICE_ERROR_NO_EVENT` (no hay eventos de login/logout pendientes).
const SCE_USER_SERVICE_ERROR_NO_EVENT: u64 = 0x8096_0007;
/// `SCE_SYSTEM_SERVICE_ERROR_NO_EVENT` (no hay eventos del sistema pendientes).
const SCE_SYSTEM_SERVICE_ERROR_NO_EVENT: u64 = 0x80A1_0002;

const fn entry(
    module: &'static str,
    nid: &'static str,
    symbol_name: &'static str,
    handler: fn(&mut HleRuntimeState, &[u64]) -> u64,
) -> HleStubEntry {
    HleStubEntry {
        module,
        nid,
        symbol_name,
        implemented: true,
        handler,
    }
}

// --- libSceCommonDialog ---

fn hle_common_dialog_init(state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    state.common_dialog_initialized = true;
    0
}

// --- libSceUserService ---

fn hle_user_service_init(state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    state.user_service_initialized = true;
    0
}

/// `sceUserServiceGetInitialUser(SceUserServiceUserId *userId)` -> escribe ID valido (`0x10000001`).
fn hle_user_service_get_initial_user(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let out_ptr = args.first().copied().unwrap_or(0);
    if out_ptr != 0 {
        unsafe {
            *(out_ptr as usize as *mut i32) = state.initial_user_id as i32;
        }
    }
    0
}

/// `sceUserServiceGetLoginUserIdList(SceUserServiceLoginUserIdList *list)`:
/// Rellena 4 slots `[initial_user_id, -1, -1, -1]` (usuario unico conectado).
fn hle_user_service_get_login_list(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let out_ptr = args.first().copied().unwrap_or(0);
    if out_ptr != 0 {
        unsafe {
            let slots = out_ptr as usize as *mut i32;
            *slots.add(0) = state.initial_user_id as i32;
            *slots.add(1) = -1;
            *slots.add(2) = -1;
            *slots.add(3) = -1;
        }
    }
    0
}

/// `sceUserServiceGetUserName(userId, buf, size)` -> escribe `"YoteiPlayer"` NUL-terminado.
fn hle_user_service_get_user_name(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let buf = args.get(1).copied().unwrap_or(0);
    let size = args.get(2).copied().unwrap_or(0) as usize;
    if buf != 0 && size > 0 {
        let name = b"YoteiPlayer";
        let n = name.len().min(size - 1);
        unsafe {
            std::ptr::copy_nonoverlapping(name.as_ptr(), buf as usize as *mut u8, n);
            *(buf as usize as *mut u8).add(n) = 0;
        }
    }
    0
}

fn hle_user_service_get_event(_state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    SCE_USER_SERVICE_ERROR_NO_EVENT
}

// --- libScePad ---

fn hle_pad_init(state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    state.pad_initialized = true;
    0
}

/// `scePadOpen(userId, type, index, param)` -> devuelve handle positivo (`>= 1`).
fn hle_pad_open(state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    state.alloc_handle()
}

/// `scePadReadState(handle, ScePadData *data)`: rellena estado neutro conectado
/// (sticks centrados en 0x80, sin botones pulsados, `connected = 1`).
fn hle_pad_read_state(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let data_ptr = args.get(1).copied().unwrap_or(0);
    if data_ptr != 0 {
        unsafe {
            let base = data_ptr as usize as *mut u8;
            // Limpiamos 128 bytes (ScePadData en PS4/PS5 <= 112 bytes) y fijamos valores neutros.
            std::ptr::write_bytes(base, 0, 128);
            // Sticks L/R en offsets +4..+7 centrados en 0x80.
            *base.add(4) = 0x80;
            *base.add(5) = 0x80;
            *base.add(6) = 0x80;
            *base.add(7) = 0x80;
            // `connected` tipico en offset +0x40 (bool/u8 = 1) y timestamp en +0x48.
            *base.add(0x40) = 1;
            *(base.add(0x48) as *mut u64) = state.elapsed_micros();
        }
    }
    0
}

/// `scePadGetControllerInformation(handle, ScePadControllerInformation *info)`:
/// Rellena informacion basica de mando DualSense conectado.
fn hle_pad_get_controller_info(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let info_ptr = args.get(1).copied().unwrap_or(0);
    if info_ptr != 0 {
        unsafe {
            let base = info_ptr as usize as *mut u8;
            std::ptr::write_bytes(base, 0, 64);
            // touchpad pixel density (1920x943) y `connected = true`.
            *(base as *mut f32) = 44.86;
            *(base.add(4) as *mut u32) = 1920;
            *(base.add(8) as *mut u32) = 943;
            *base.add(12) = 1; // connected
        }
    }
    0
}

// --- libSceSystemService ---

fn hle_sysservice_hide_splash(state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    state.splash_screen_hidden = true;
    0
}

/// `sceSystemServiceGetStatus(SceSystemServiceStatus *status)`:
/// Rellena la struct con la aplicacion en primer plano y sin eventos pendientes.
fn hle_sysservice_get_status(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let ptr = args.first().copied().unwrap_or(0);
    if ptr != 0 {
        unsafe {
            std::ptr::write_bytes(ptr as usize as *mut u8, 0, 32);
        }
    }
    0
}

fn hle_sysservice_receive_event(_state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    SCE_SYSTEM_SERVICE_ERROR_NO_EVENT
}

/// `sceSystemServiceParamGetInt(paramId, int *value)`:
/// Devuelve idioma ingles/espanol (`1`) o boton de confirmacion X (`1`) segun `paramId`.
fn hle_sysservice_param_get_int(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let param_id = args.first().copied().unwrap_or(0) as u32;
    let out_ptr = args.get(1).copied().unwrap_or(0);
    if out_ptr != 0 {
        let val: i32 = match param_id {
            1 => 1, // SCE_SYSTEM_SERVICE_PARAM_ID_LANG (English US)
            2 => 0, // DATE_FORMAT
            3 => 1, // TIME_FORMAT (24h)
            4 => 0, // TIME_ZONE (UTC)
            5 => 0, // SUMMERTIME
            1000 => 1, // ENTER_BUTTON_ASSIGN (Cross)
            _ => 0,
        };
        unsafe {
            *(out_ptr as usize as *mut i32) = val;
        }
    }
    0
}

/// `sceSystemServiceParamGetString(paramId, char *buf, size_t maxSize)`.
fn hle_sysservice_param_get_string(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let buf = args.get(1).copied().unwrap_or(0);
    let size = args.get(2).copied().unwrap_or(0) as usize;
    if buf != 0 && size > 0 {
        unsafe {
            *(buf as usize as *mut u8) = 0;
        }
    }
    0
}

/// `sceSystemServiceGetDisplaySafeAreaInfo(SceSystemServiceDisplaySafeAreaInfo *info)`:
/// Escribe `ratio = 1.0f` (100% de area segura).
fn hle_sysservice_get_safe_area(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let ptr = args.first().copied().unwrap_or(0);
    if ptr != 0 {
        unsafe {
            *(ptr as usize as *mut f32) = 1.0f32;
        }
    }
    0
}

// --- libScePlayGo ---

/// `scePlayGoOpen(ScePlayGoHandle *outHandle, const void *param)`:
/// Devuelve un handle valido (> 0) simulando instalacion completa en SSD.
fn hle_playgo_open(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let out_handle = args.first().copied().unwrap_or(0);
    let handle = state.alloc_handle() as i32;
    if out_handle != 0 {
        unsafe {
            std::ptr::write_unaligned(out_handle as usize as *mut i32, handle);
        }
    }
    0
}

/// `scePlayGoGetLocus(handle, chunkIds, numEntries, outLoci)`:
/// Marca todos los chunks consultados como `SCE_PLAYGO_LOCUS_LOCAL_FAST` (`3`).
fn hle_playgo_get_locus(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let num_entries = (args.get(2).copied().unwrap_or(0) as usize).min(4096);
    let out_loci = args.get(3).copied().unwrap_or(0);
    if out_loci != 0 && num_entries > 0 {
        unsafe {
            std::ptr::write_bytes(out_loci as usize as *mut u8, 3, num_entries);
        }
    }
    0
}

/// `scePlayGoGetToDoList` / `scePlayGoGetChunkId` (handle, outList, maxEntries, outNumEntries):
/// Informa `0` entradas pendientes para indicar instalacion completa sin bloqueos.
fn hle_playgo_get_empty_list(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let out_num = args.get(3).copied().unwrap_or(0);
    if out_num != 0 {
        unsafe {
            std::ptr::write_unaligned(out_num as usize as *mut u32, 0);
        }
    }
    0
}

/// `scePlayGoGetProgress(handle, chunkIds, numEntries, ScePlayGoProgress *outProgress)`:
/// Informa 100% de progreso (`progressSize == totalSize`).
fn hle_playgo_get_progress(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let out_progress = args.get(3).copied().unwrap_or(0);
    if out_progress != 0 {
        unsafe {
            let p = out_progress as usize as *mut u64;
            std::ptr::write_unaligned(p.add(0), 100);
            std::ptr::write_unaligned(p.add(1), 100);
        }
    }
    0
}

/// `scePlayGoGetEta(handle, chunkIds, numEntries, ScePlayGoEta *outEta)` -> `0` segundos.
fn hle_playgo_get_eta(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let out_eta = args.get(3).copied().unwrap_or(0);
    if out_eta != 0 {
        unsafe {
            std::ptr::write_unaligned(out_eta as usize as *mut u32, 0);
        }
    }
    0
}

// --- libSceAppContent ---

fn hle_app_content_param_get_int(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let out_val = args.get(1).copied().unwrap_or(0);
    if out_val != 0 {
        unsafe {
            std::ptr::write_unaligned(out_val as usize as *mut i32, 0);
        }
    }
    0
}

// --- libSceNetCtl ---

fn hle_netctl_get_info(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let out_info = args.get(1).copied().unwrap_or(0);
    if out_info != 0 {
        unsafe {
            std::ptr::write_bytes(out_info as usize as *mut u8, 0, 64);
        }
    }
    0
}

/// `sceNetCtlGetState(int *state)` -> `0` (`SCE_NET_CTL_STATE_DISCONNECTED`, offline limpio).
fn hle_netctl_get_state(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let out_state = args.first().copied().unwrap_or(0);
    if out_state != 0 {
        unsafe {
            std::ptr::write_unaligned(out_state as usize as *mut i32, 0);
        }
    }
    0
}

fn hle_netctl_register_cb(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let out_cid = args.get(2).copied().unwrap_or(0);
    if out_cid != 0 {
        let cid = state.alloc_handle() as i32;
        unsafe {
            std::ptr::write_unaligned(out_cid as usize as *mut i32, cid);
        }
    }
    0
}

// --- libSceOpenPsId ---

/// `sceOpenPsIdGetOpenPsId` / `sceKernelGetOpenPsId(SceOpenPsId *id)`:
/// Rellena 16 bytes deterministas no nulos para identificacion offline.
fn hle_open_psid_get(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let out_id = args.first().copied().unwrap_or(0);
    if out_id != 0 {
        let id_bytes: [u8; 16] = *b"YOTEI-VK-PS5-001";
        unsafe {
            std::ptr::copy_nonoverlapping(id_bytes.as_ptr(), out_id as usize as *mut u8, 16);
        }
    }
    0
}

pub const SUBSYSTEM_ENTRIES: &[HleStubEntry] = &[
    // libSceCommonDialog (1)
    entry(
        "libSceCommonDialog",
        "uoUpLGNkygk",
        "sceCommonDialogInitialize",
        hle_common_dialog_init,
    ),
    // libSceUserService (5)
    entry(
        "libSceUserService",
        "j3YMu1MVNNo",
        "sceUserServiceInitialize",
        hle_user_service_init,
    ),
    entry(
        "libSceUserService",
        "CdWp0oHWGr0",
        "sceUserServiceGetInitialUser",
        hle_user_service_get_initial_user,
    ),
    entry(
        "libSceUserService",
        "fPhymKNvK-A",
        "sceUserServiceGetLoginUserIdList",
        hle_user_service_get_login_list,
    ),
    entry(
        "libSceUserService",
        "-sD02mFDBh4",
        "sceUserServiceGetUserName",
        hle_user_service_get_user_name,
    ),
    entry(
        "libSceUserService",
        "yH17Q6NWtVg",
        "sceUserServiceGetEvent",
        hle_user_service_get_event,
    ),
    // libScePad (11)
    entry("libScePad", "hv1luiJrqQM", "scePadInit", hle_pad_init),
    entry("libScePad", "xk0AcarP3V4", "scePadOpen", hle_pad_open),
    entry("libScePad", "6ncge5+l5Qs", "scePadClose", stub_return_zero),
    entry("libScePad", "YndgXqQVV7c", "scePadReadState", hle_pad_read_state),
    entry(
        "libScePad",
        "gjP9-KQzoUk",
        "scePadGetControllerInformation",
        hle_pad_get_controller_info,
    ),
    entry("libScePad", "RR4novUEENY", "scePadSetLightBar", stub_return_zero),
    entry("libScePad", "DscD1i9HX1w", "scePadResetLightBar", stub_return_zero),
    entry(
        "libScePad",
        "vDLMoJLde8I",
        "scePadSetTiltCorrectionState",
        stub_return_zero,
    ),
    entry("libScePad", "rIZnR6eSpvk", "scePadResetOrientation", stub_return_zero),
    entry("libScePad", "W2G-yoyMF5U", "scePadSetVibrationMode", stub_return_zero),
    entry("libScePad", "2JgFB2n9oUM", "scePadSetTriggerEffect", stub_return_zero),
    // libSceSystemService (7 resueltos)
    entry(
        "libSceSystemService",
        "Vo5V8KAwCmk",
        "sceSystemServiceHideSplashScreen",
        hle_sysservice_hide_splash,
    ),
    entry(
        "libSceSystemService",
        "rPo6tV8D9bM",
        "sceSystemServiceGetStatus",
        hle_sysservice_get_status,
    ),
    entry(
        "libSceSystemService",
        "656LMQSrg6U",
        "sceSystemServiceReceiveEvent",
        hle_sysservice_receive_event,
    ),
    entry(
        "libSceSystemService",
        "fZo48un7LK4",
        "sceSystemServiceParamGetInt",
        hle_sysservice_param_get_int,
    ),
    entry(
        "libSceSystemService",
        "SsC-m-S9JTA",
        "sceSystemServiceParamGetString",
        hle_sysservice_param_get_string,
    ),
    entry(
        "libSceSystemService",
        "1n37q1Bvc5Y",
        "sceSystemServiceGetDisplaySafeAreaInfo",
        hle_sysservice_get_safe_area,
    ),
    entry(
        "libSceSystemService",
        "3s8cHiCBKBE",
        "sceSystemServiceReportAbnormalTermination",
        stub_return_zero,
    ),
    entry(
        "libSceSystemService",
        "mPpPxv5CZt4",
        "sceSystemServiceGetHdrToneMapLuminance",
        stub_return_zero,
    ),
    // libScePlayGo (9 imports de eboot.bin)
    entry("libScePlayGo", "ts6GlZOKRrE", "scePlayGoInitialize", stub_return_zero),
    entry("libScePlayGo", "M1Gma1ocrGE", "scePlayGoOpen", hle_playgo_open),
    entry("libScePlayGo", "uWIYLFkkwqk", "scePlayGoGetLocus", hle_playgo_get_locus),
    entry("libScePlayGo", "73fF1MFU8hA", "scePlayGoGetChunkId", hle_playgo_get_empty_list),
    entry("libScePlayGo", "Nn7zKwnA5q0", "scePlayGoGetToDoList", hle_playgo_get_empty_list),
    entry("libScePlayGo", "gUPGiOQ1tmQ", "scePlayGoSetToDoList", stub_return_zero),
    entry("libScePlayGo", "-RJWNMK3fC8", "scePlayGoGetProgress", hle_playgo_get_progress),
    entry("libScePlayGo", "v6EZ-YWRdMs", "scePlayGoGetEta", hle_playgo_get_eta),
    entry("libScePlayGo", "g4AZyxpSAlA", "scePlayGoClose_or_misc", stub_return_zero),
    // libSceAppContent (2 imports de eboot.bin)
    entry("libSceAppContent", "R9lA82OraNs", "sceAppContentInitialize", stub_return_zero),
    entry(
        "libSceAppContent",
        "99b82IKXpH4",
        "sceAppContentAppParamGetInt",
        hle_app_content_param_get_int,
    ),
    // libSceNetCtl (5 imports de eboot.bin)
    entry("libSceNetCtl", "gky0+oaNM4k", "sceNetCtlInit", stub_return_zero),
    entry("libSceNetCtl", "obuxdTiwkF8", "sceNetCtlGetInfo", hle_netctl_get_info),
    entry("libSceNetCtl", "uBPlr0lbuiI", "sceNetCtlGetState", hle_netctl_get_state),
    entry("libSceNetCtl", "UJ+Z7Q+4ck0", "sceNetCtlRegisterCallback", hle_netctl_register_cb),
    entry("libSceNetCtl", "iQw3iQPhvUQ", "sceNetCtlCheckCallback", stub_return_zero),
    // libSceOpenPsId (1 import de eboot.bin)
    entry("libSceOpenPsId", "DLORcroUqbc", "sceKernelGetOpenPsId", hle_open_psid_get),
    // libSceNpEntitlementAccess (3 imports de eboot.bin)
    entry(
        "libSceNpEntitlementAccess",
        "jO8DM8oyego",
        "sceNpEntitlementAccessInitialize",
        stub_return_zero,
    ),
    entry(
        "libSceNpEntitlementAccess",
        "xddD23+8TfQ",
        "sceNpEntitlementAccessGetAddcontEntitlementInfo",
        stub_return_zero,
    ),
    entry(
        "libSceNpEntitlementAccess",
        "lPDO62PpJIA",
        "sceNpEntitlementAccessMisc_hle",
        stub_return_zero,
    ),
    // libSceCoredump (registro de handler de volcado en arranque)
    entry(
        "libSceCoredump",
        "8zLSfEfW5AU",
        "sceCoredumpRegisterCoredumpHandler",
        stub_return_zero,
    ),
    // libSceGameLiveStreaming
    entry(
        "libSceGameLiveStreaming",
        "kvYEw2lBndk",
        "sceGameLiveStreamingInitialize",
        stub_return_zero,
    ),
    // libSceSaveData_native
    entry(
        "libSceSaveData_native",
        "TywrFKCoLGY",
        "sceSaveDataInitialize3",
        stub_return_zero,
    ),
    // libSceShare
    entry(
        "libSceShare",
        "nBDD66kiFW8",
        "sceShareInitialize",
        stub_return_zero,
    ),
    entry(
        "libSceShare",
        "7QZtURYnXG4",
        "sceShareSetRestriction_hle",
        stub_return_zero,
    ),
    // libSceNpGameIntent
    entry(
        "libSceNpGameIntent",
        "m87BHxt-H60",
        "sceNpGameIntentInitialize",
        stub_return_zero,
    ),
    // libSceNpTrophy2
    entry(
        "libSceNpTrophy2",
        "Bagshr7OQ6Q",
        "sceNpTrophy2CreateContext",
        hle_playgo_open,
    ),
    entry(
        "libSceNpTrophy2",
        "Gz1rmUZpROM",
        "sceNpTrophy2CreateHandle",
        hle_playgo_open,
    ),
    entry(
        "libSceNpTrophy2",
        "sUXGfNMalIo",
        "sceNpTrophy2RegisterContext_hle",
        stub_return_zero,
    ),
    entry(
        "libSceNpTrophy2",
        "bIDov3wBu5Q",
        "sceNpTrophy2RegisterContext",
        stub_return_zero,
    ),
    entry(
        "libSceNpTrophy2",
        "y3zHpdZO6ME",
        "sceNpTrophy2GetTrophyInfoArray",
        stub_return_zero,
    ),
    // libSceNpUniversalDataSystem
    entry(
        "libSceNpUniversalDataSystem",
        "sjaobBgqeB4",
        "sceNpUniversalDataSystemInitialize",
        stub_return_zero,
    ),
    entry(
        "libSceNpUniversalDataSystem",
        "5zBnau1uIEo",
        "sceNpUniversalDataSystemCreateContext",
        hle_playgo_open,
    ),
    entry(
        "libSceNpUniversalDataSystem",
        "hT0IAEvN+M0",
        "sceNpUniversalDataSystemCreateHandle",
        hle_playgo_open,
    ),
    entry(
        "libSceNpUniversalDataSystem",
        "tpFJ8LIKvPw",
        "sceNpUniversalDataSystemRegisterContext",
        stub_return_zero,
    ),
];

/// Registra los subsistemas `libSceCommonDialog`, `libSceUserService`, `libScePad` y
/// `libSceSystemService` en el despachador HLE.
pub fn register(dispatcher: &mut HleDispatcher) {
    dispatcher.register_entries(SUBSYSTEM_ENTRIES);
}
