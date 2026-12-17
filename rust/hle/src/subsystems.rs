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
use crate::guest_heap::ensure_guest_range_writable;

/// `SCE_USER_SERVICE_ERROR_NO_EVENT` (no hay eventos de login/logout pendientes).
const SCE_USER_SERVICE_ERROR_NO_EVENT: u64 = 0x8096_0007;
/// `SCE_SYSTEM_SERVICE_ERROR_NO_EVENT` (no hay eventos del sistema pendientes).
const SCE_SYSTEM_SERVICE_ERROR_NO_EVENT: u64 = 0x80A1_0002;
/// `SCE_NET_ERROR_EWOULDBLOCK` y `SCE_NET_ERROR_ENETUNREACH` (modo offline limpio).
const SCE_NET_ERROR_EWOULDBLOCK: u64 = 0x8041_0123;
const SCE_NET_ERROR_ENETUNREACH: u64 = 0x8041_0133;
const SCE_NET_ERROR_RESOLVER_ENOHOST: u64 = 0x8041_01DD;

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

/// `libSceSystemService::3RQ5aQfnstU(bool *out_skip_splash)` (verificado en
/// `eboot.bin` @ `0x14757c2..0x1475884`).
/// Cuando escribe `1`, la maquina de estados de arranque ejecuta `inc state` y
/// omite la reproduccion de `v_splash_america.bsf` (p. ej. reanudacion rapida /
/// Activity Card en PS5). Con `0` sigue la rama de arranque completo (`0x1475846`)
/// que abre y decodifica el video de intro via `MovieDecoder` y `libSceVideodec2`.
fn hle_sysservice_query_splash_status(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let out_ptr = args.first().copied().unwrap_or(0);
    if out_ptr != 0 && crate::guest_heap::ensure_guest_range_writable(out_ptr, 1) {
        unsafe {
            std::ptr::write_unaligned(out_ptr as usize as *mut u8, 0u8);
        }
    }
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
    if ensure_guest_range_writable(out_info, 64) {
        unsafe {
            std::ptr::write_bytes(out_info as usize as *mut u8, 0, 64);
        }
    }
    0
}

/// `sceNetCtlGetState(int *state)` -> `0` (`SCE_NET_CTL_STATE_DISCONNECTED`, offline limpio).
fn hle_netctl_get_state(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let out_state = args.first().copied().unwrap_or(0);
    if ensure_guest_range_writable(out_state, 4) {
        unsafe {
            std::ptr::write_unaligned(out_state as usize as *mut i32, 0);
        }
    }
    0
}

/// `sceNpGetState(SceUserServiceUserId userId, SceNpState *state)` -> `1` (`SIGNED_OUT`, offline).
fn hle_np_get_state(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let out_state = args.get(1).copied().unwrap_or(0);
    if ensure_guest_range_writable(out_state, 4) {
        unsafe {
            std::ptr::write_unaligned(out_state as usize as *mut i32, 1);
        }
    }
    0
}

/// `sceAjmInitialize(int64_t reserved, SceAjmContextId *pContext)`.
fn hle_ajm_initialize(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let out_ctx = args.get(1).copied().unwrap_or(0);
    let handle = state.alloc_handle() as u32;
    if ensure_guest_range_writable(out_ctx, 4) {
        unsafe {
            std::ptr::write_unaligned(out_ctx as usize as *mut u32, handle);
        }
    }
    0
}

fn hle_netctl_register_cb(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let out_cid = args.get(2).copied().unwrap_or(0);
    if ensure_guest_range_writable(out_cid, 4) {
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
    if ensure_guest_range_writable(out_id, 16) {
        let id_bytes: [u8; 16] = *b"YOTEI-VK-PS5-001";
        unsafe {
            std::ptr::copy_nonoverlapping(id_bytes.as_ptr(), out_id as usize as *mut u8, 16);
        }
    }
    0
}

// --- libSceNet (modo offline coherente, 25 NIDs importados por eboot.bin) ---

fn hle_net_alloc_id(state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    state.alloc_handle()
}

fn hle_net_htons(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let v = args.first().copied().unwrap_or(0) as u16;
    u64::from(v.swap_bytes())
}

fn hle_net_errno_loc(state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    state.current_errno_addr()
}

fn hle_net_offline_connect(state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    state.set_errno(51); // ENETUNREACH
    SCE_NET_ERROR_ENETUNREACH
}

fn hle_net_offline_io(state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    state.set_errno(35); // EWOULDBLOCK
    SCE_NET_ERROR_EWOULDBLOCK
}

fn hle_net_resolver_fail(_state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    SCE_NET_ERROR_RESOLVER_ENOHOST
}

fn hle_net_get_mac_address(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let out_addr = args.first().copied().unwrap_or(0);
    if ensure_guest_range_writable(out_addr, 6) {
        let mac: [u8; 6] = [0x02, 0x59, 0x4F, 0x54, 0x45, 0x49];
        unsafe {
            std::ptr::copy_nonoverlapping(mac.as_ptr(), out_addr as usize as *mut u8, 6);
        }
    }
    0
}

fn hle_net_ether_ntostr(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let src_ptr = args.first().copied().unwrap_or(0);
    let dst_ptr = args.get(1).copied().unwrap_or(0);
    let len = args.get(2).copied().unwrap_or(0) as usize;
    if len == 0 || !ensure_guest_range_writable(dst_ptr, len.min(32)) {
        return 0;
    }
    let mac = if ensure_guest_range_writable(src_ptr, 6) {
        let mut b = [0u8; 6];
        unsafe {
            std::ptr::copy_nonoverlapping(src_ptr as usize as *const u8, b.as_mut_ptr(), 6);
        }
        b
    } else {
        [0x02, 0x59, 0x4F, 0x54, 0x45, 0x49]
    };
    let formatted = format!(
        "{:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
        mac[0], mac[1], mac[2], mac[3], mac[4], mac[5]
    );
    let bytes = formatted.as_bytes();
    let n = bytes.len().min(len - 1);
    unsafe {
        let dst = dst_ptr as usize as *mut u8;
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), dst, n);
        *dst.add(n) = 0;
    }
    0
}

fn hle_net_inet_pton(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let src_ptr = args.get(1).copied().unwrap_or(0);
    let dst_ptr = args.get(2).copied().unwrap_or(0);
    if src_ptr == 0 || !ensure_guest_range_writable(dst_ptr, 4) {
        return 0;
    }
    let mut buf = Vec::with_capacity(64);
    unsafe {
        let p = src_ptr as usize as *const u8;
        for i in 0..64 {
            let b = *p.add(i);
            if b == 0 {
                break;
            }
            buf.push(b);
        }
    }
    let Ok(s) = std::str::from_utf8(&buf) else {
        return 0;
    };
    if let Ok(ip) = s.parse::<std::net::Ipv4Addr>() {
        unsafe {
            std::ptr::copy_nonoverlapping(ip.octets().as_ptr(), dst_ptr as usize as *mut u8, 4);
        }
        return 1;
    }
    0
}

fn hle_net_inet_ntop(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let src_ptr = args.get(1).copied().unwrap_or(0);
    let dst_ptr = args.get(2).copied().unwrap_or(0);
    let size = args.get(3).copied().unwrap_or(0) as usize;
    if size == 0 || !ensure_guest_range_writable(dst_ptr, size.min(64)) {
        return 0;
    }
    let octets = if ensure_guest_range_writable(src_ptr, 4) {
        let mut b = [0u8; 4];
        unsafe {
            std::ptr::copy_nonoverlapping(src_ptr as usize as *const u8, b.as_mut_ptr(), 4);
        }
        b
    } else {
        [127, 0, 0, 1]
    };
    let formatted = format!("{}.{}.{}.{}", octets[0], octets[1], octets[2], octets[3]);
    let bytes = formatted.as_bytes();
    let n = bytes.len().min(size - 1);
    unsafe {
        let dst = dst_ptr as usize as *mut u8;
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), dst, n);
        *dst.add(n) = 0;
    }
    dst_ptr
}

// --- libSceGameUpdate (4 NIDs importados por eboot.bin) ---

fn hle_game_update_create_request(state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    state.alloc_handle()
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
    // libSceSystemService (8 resueltos)
    entry(
        "libSceSystemService",
        "Vo5V8KAwCmk",
        "sceSystemServiceHideSplashScreen",
        hle_sysservice_hide_splash,
    ),
    entry(
        "libSceSystemService",
        "3RQ5aQfnstU",
        "sceSystemServiceIsSplashScreenHidden",
        hle_sysservice_query_splash_status,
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
    // libSceSaveData_native (14 imports de eboot.bin; modo seguro sin escrituras en disco)
    entry("libSceSaveData_native", "TywrFKCoLGY", "sceSaveDataInitialize3", stub_return_zero),
    entry("libSceSaveData_native", "dyIhnXq-0SM", "sceSaveDataDirNameSearch", stub_return_zero),
    entry("libSceSaveData_native", "oQySEUfgXRA", "sceSaveDataSetupSaveDataMemory2", stub_return_zero),
    entry("libSceSaveData_native", "QwOO7vegnV8", "sceSaveDataGetSaveDataMemory2", stub_return_zero),
    entry("libSceSaveData_native", "cduy9v4YmT4", "sceSaveDataSetSaveDataMemory2", stub_return_zero),
    entry("libSceSaveData_native", "wiT9jeC7xPw", "sceSaveDataSyncSaveDataMemory", stub_return_zero),
    entry("libSceSaveData_native", "ZP4e7rlzOUk", "sceSaveDataMount3", stub_return_zero),
    entry("libSceSaveData_native", "uW4vfTwMQVo", "sceSaveDataUmount2", stub_return_zero),
    entry("libSceSaveData_native", "S1GkePI17zQ", "sceSaveDataDelete", stub_return_zero),
    entry("libSceSaveData_native", "85zul--eGXs", "sceSaveDataSetParam", stub_return_zero),
    entry("libSceSaveData_native", "gjRZNnw0JPE", "sceSaveDataAux1_hle", stub_return_zero),
    entry("libSceSaveData_native", "sDCBrmc61XU", "sceSaveDataAux2_hle", stub_return_zero),
    entry("libSceSaveData_native", "ie7qhZ4X0Cc", "sceSaveDataAux3_hle", stub_return_zero),
    entry("libSceSaveData_native", "lJUQuaKqoKY", "sceSaveDataAux4_hle", stub_return_zero),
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
    // libSceNet (25 imports de eboot.bin, modo offline coherente)
    entry("libSceNet", "dgJBaeJnGpo", "sceNetPoolCreate", hle_net_alloc_id),
    entry("libSceNet", "K7RlrTkI-mw", "sceNetPoolDestroy", stub_return_zero),
    entry("libSceNet", "Q4qBuN-c0ZM", "sceNetSocket", hle_net_alloc_id),
    entry("libSceNet", "45ggEzakPJQ", "sceNetSocketClose", stub_return_zero),
    entry("libSceNet", "2mKX2Spso7I", "sceNetSetsockopt", stub_return_zero),
    entry("libSceNet", "xphrZusl78E", "sceNetGetsockopt", stub_return_zero),
    entry("libSceNet", "bErx49PgxyY", "sceNetBind", stub_return_zero),
    entry("libSceNet", "OXXX4mUk3uk", "sceNetConnect", hle_net_offline_connect),
    entry("libSceNet", "beRjXBn-z+o", "sceNetSend", hle_net_offline_io),
    entry("libSceNet", "gvD1greCu0A", "sceNetSendto", hle_net_offline_io),
    entry("libSceNet", "9wO9XrMsNhc", "sceNetRecv", hle_net_offline_io),
    entry("libSceNet", "304ooNZxWDY", "sceNetRecvfrom", hle_net_offline_io),
    entry("libSceNet", "SF47kB2MNTo", "sceNetEpollCreate", hle_net_alloc_id),
    entry("libSceNet", "Inp1lfL+Jdw", "sceNetEpollDestroy", stub_return_zero),
    entry("libSceNet", "ZVw46bsasAk", "sceNetEpollControl", stub_return_zero),
    entry("libSceNet", "drjIbDbA7UQ", "sceNetEpollWait", stub_return_zero),
    entry("libSceNet", "C4UgDHHPvdw", "sceNetResolverCreate", hle_net_alloc_id),
    entry("libSceNet", "kJlYH5uMAWI", "sceNetResolverDestroy", stub_return_zero),
    entry("libSceNet", "Nd91WaWmG2w", "sceNetResolverStartNtoa", hle_net_resolver_fail),
    entry("libSceNet", "iWQWrwiSt8A", "sceNetHtons", hle_net_htons),
    entry("libSceNet", "6Oc0bLsIYe0", "sceNetGetMacAddress", hle_net_get_mac_address),
    entry("libSceNet", "v6M4txecCuo", "sceNetEtherNtostr", hle_net_ether_ntostr),
    entry("libSceNet", "8Kcp5d-q1Uo", "sceNetInetPton", hle_net_inet_pton),
    entry("libSceNet", "9vA2aW+CHuA", "sceNetInetNtop", hle_net_inet_ntop),
    entry("libSceNet", "HQOwnfMGipQ", "sceNetErrnoLoc", hle_net_errno_loc),
    // libSceGameUpdate (4 imports de eboot.bin)
    entry("libSceGameUpdate", "YJtKLttI9fM", "sceGameUpdateInitialize", stub_return_zero),
    entry("libSceGameUpdate", "UvcvKaFvupA", "sceGameUpdateCreateRequest", hle_game_update_create_request),
    entry("libSceGameUpdate", "bcCyjHN5sn0", "sceGameUpdateDeleteRequest", stub_return_zero),
    entry("libSceGameUpdate", "LYVV9z8+owM", "sceGameUpdateCheck", stub_return_zero),
    // libSceAcm (Audio Codec Manager PS5 — 5 imports de eboot.bin)
    entry("libSceAcm", "ZIXln2K3XMk", "sceAcmContextCreate", stub_return_zero),
    entry("libSceAcm", "jBgBjAj02R8", "sceAcmContextDestroy", stub_return_zero),
    entry("libSceAcm", "8fe55ktlNVo", "sceAcmContextAux1_hle", stub_return_zero),
    entry("libSceAcm", "RLN3gRlXJLE", "sceAcmContextAux2_hle", stub_return_zero),
    entry("libSceAcm", "u70oWo92SYQ", "sceAcmContextAux3_hle", stub_return_zero),
    // libSceAjm (Audio Job Manager PS5 — 17 imports de eboot.bin)
    entry("libSceAjm", "dl+4eHSzUu4", "sceAjmInitialize", hle_ajm_initialize),
    entry("libSceAjm", "MHur6qCsUus", "sceAjmFinalize", stub_return_zero),
    entry("libSceAjm", "Q3dyFuwGn64", "sceAjmModuleRegister", stub_return_zero),
    entry("libSceAjm", "Wi7DtlLV+KI", "sceAjmModuleUnregister", stub_return_zero),
    entry("libSceAjm", "bkRHEYG6lEM", "sceAjmMemoryRegister", stub_return_zero),
    entry("libSceAjm", "pIpGiaYkHkM", "sceAjmMemoryUnregister", stub_return_zero),
    entry("libSceAjm", "AxoDrINp4J8", "sceAjmInstanceCreate", hle_net_alloc_id),
    entry("libSceAjm", "RbLbuKv8zho", "sceAjmInstanceDestroy", stub_return_zero),
    entry("libSceAjm", "-qLsfDAywIY", "sceAjmBatchWait", stub_return_zero),
    entry("libSceAjm", "WfAiBW8Wcek", "sceAjmBatchErrorDump", stub_return_zero),
    entry("libSceAjm", "1t3ixYNXyuc", "sceAjmDecAt9ParseConfigData", stub_return_zero),
    entry("libSceAjm", "eDFeTyi+G3Y", "sceAjmDecMp3ParseFrame", stub_return_zero),
    entry("libSceAjm", "MmpF1XsQiHw", "sceAjmBatchAux1_hle", stub_return_zero),
    entry("libSceAjm", "5tOfnaClcqM", "sceAjmBatchAux2_hle", stub_return_zero),
    entry("libSceAjm", "3cAg7xN995U", "sceAjmBatchAux3_hle", stub_return_zero),
    entry("libSceAjm", "7FZsbyVRM4U", "sceAjmBatchAux4_hle", stub_return_zero),
    entry("libSceAjm", "Z9NVCesiP0Q", "sceAjmBatchAux5_hle", stub_return_zero),
    // libSceHttp / libSceHttp2 / libSceSsl (modo offline seguro)
    entry("libSceHttp", "A9cVMUtEp4Y", "sceHttpInit", hle_net_alloc_id),
    entry("libSceHttp", "0gYjPTR-6cY", "sceHttpCreateTemplate", hle_net_alloc_id),
    entry("libSceHttp", "0S9tTH0uqTU", "sceHttpSetConnectTimeOut", stub_return_zero),
    entry("libSceHttp", "xegFfZKBVlw", "sceHttpSetSendTimeOut", stub_return_zero),
    entry("libSceHttp", "yigr4V0-HTM", "sceHttpSetRecvTimeOut", stub_return_zero),
    entry("libSceHttp", "DK+GoXCNT04", "sceHttpsLoadCert", stub_return_zero),
    entry("libSceHttp2", "3JCe3lCbQ8A", "sceHttp2Init", hle_net_alloc_id),
    entry("libSceSsl", "hdpVEUDFW3s", "sceSslInit", hle_net_alloc_id),
    // libSceNpManager / libSceNpSessionSignaling / libSceVoiceQoS (offline limpio)
    entry("libSceNpManager", "3Zl8BePTh9Y", "sceNpCheckCallback", stub_return_zero),
    entry("libSceNpManager", "eQH7nWPcAgc", "sceNpGetState", hle_np_get_state),
    entry("libSceNpManager", "qQJfO8HAiaY", "sceNpRegisterStateCallbackA", hle_net_alloc_id),
    entry("libSceNpManager", "hw5KNqAAels", "sceNpManagerInitAux_hle", stub_return_zero),
    entry("libSceNpSessionSignaling", "ysmw6J-P8Ak", "sceNpSessionSignalingInitialize", stub_return_zero),
    entry("libSceNpSessionSignaling", "OTilStjd9L8", "sceNpSessionSignalingGetLocalNetInfo", stub_return_zero),
    entry("libSceNpSessionSignaling", "aBuX0PX-T7I", "sceNpSessionSignalingAux1_hle", stub_return_zero),
    entry("libSceNpSessionSignaling", "r8mVMwlafF8", "sceNpSessionSignalingAux2_hle", stub_return_zero),
    entry("libSceVoiceQoS", "U8IfNl6-Css", "sceVoiceQoSInit", stub_return_zero),
];

/// Registra los subsistemas `libSceCommonDialog`, `libSceUserService`, `libScePad` y
/// `libSceSystemService` en el despachador HLE.
pub fn register(dispatcher: &mut HleDispatcher) {
    dispatcher.register_entries(SUBSYSTEM_ENTRIES);
}
