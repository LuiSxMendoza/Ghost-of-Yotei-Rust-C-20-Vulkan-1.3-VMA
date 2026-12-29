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
use crate::guest_heap::{ensure_guest_range_readable, ensure_guest_range_writable};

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

// --- libSceSaveDataDialog.native ---
// Estados SceCommonDialogStatus: 0=NONE, 1=INITIALIZED, 2=RUNNING, 3=FINISHED.

const SCE_COMMON_DIALOG_STATUS_NONE: u32 = 0;
const SCE_COMMON_DIALOG_STATUS_INITIALIZED: u32 = 1;
const SCE_COMMON_DIALOG_STATUS_RUNNING: u32 = 2;
const SCE_COMMON_DIALOG_STATUS_FINISHED: u32 = 3;
const SCE_SAVE_DATA_DIALOG_BUTTON_ID_OK: i32 = 1;

fn hle_save_data_dialog_init(state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    state.common_dialog_initialized = true;
    state.save_data_dialog_status = SCE_COMMON_DIALOG_STATUS_INITIALIZED;
    state.save_data_dialog_mode = 0;
    0
}

fn hle_save_data_dialog_open(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let param_ptr = args.first().copied().unwrap_or(0);
    let mut mode = 0i32;
    if param_ptr != 0 && ensure_guest_range_readable(param_ptr, 0x38) {
        unsafe {
            mode = std::ptr::read_unaligned((param_ptr as usize as *const u8).add(0x34) as *const i32);
        }
    }
    state.save_data_dialog_mode = mode;
    state.save_data_dialog_status = SCE_COMMON_DIALOG_STATUS_RUNNING;
    0
}

fn hle_save_data_dialog_update_status(state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    let cur = state.save_data_dialog_status;
    if cur == SCE_COMMON_DIALOG_STATUS_RUNNING {
        state.save_data_dialog_status = SCE_COMMON_DIALOG_STATUS_FINISHED;
    }
    cur as u64
}

fn hle_save_data_dialog_get_result(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let out_ptr = args.first().copied().unwrap_or(0);
    if out_ptr != 0 {
        if ensure_guest_range_writable(out_ptr, 0x48) {
            unsafe {
                let p = out_ptr as usize as *mut u8;
                std::ptr::write_bytes(p, 0, 0x48);
                std::ptr::write_unaligned(p.add(0x00) as *mut i32, state.save_data_dialog_mode);
                std::ptr::write_unaligned(p.add(0x04) as *mut i32, 0); // SCE_OK
                std::ptr::write_unaligned(p.add(0x08) as *mut i32, SCE_SAVE_DATA_DIALOG_BUTTON_ID_OK);
            }
        } else if ensure_guest_range_writable(out_ptr, 0x10) {
            unsafe {
                let p = out_ptr as usize as *mut u8;
                std::ptr::write_bytes(p, 0, 0x10);
                std::ptr::write_unaligned(p.add(0x00) as *mut i32, state.save_data_dialog_mode);
                std::ptr::write_unaligned(p.add(0x04) as *mut i32, 0);
                std::ptr::write_unaligned(p.add(0x08) as *mut i32, SCE_SAVE_DATA_DIALOG_BUTTON_ID_OK);
            }
        }
    }
    0
}

fn hle_save_data_dialog_terminate(state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    state.save_data_dialog_status = SCE_COMMON_DIALOG_STATUS_NONE;
    state.save_data_dialog_mode = 0;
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
    if out_ptr != 0 && ensure_guest_range_writable(out_ptr, 4) {
        unsafe {
            std::ptr::write_unaligned(out_ptr as usize as *mut i32, state.initial_user_id as i32);
        }
    }
    0
}

/// `sceUserServiceGetLoginUserIdList(SceUserServiceLoginUserIdList *list)`:
/// Rellena 4 slots `[initial_user_id, -1, -1, -1]` (usuario unico conectado).
fn hle_user_service_get_login_list(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let out_ptr = args.first().copied().unwrap_or(0);
    if out_ptr != 0 && ensure_guest_range_writable(out_ptr, 16) {
        unsafe {
            let slots = out_ptr as usize as *mut i32;
            std::ptr::write_unaligned(slots.add(0), state.initial_user_id as i32);
            std::ptr::write_unaligned(slots.add(1), -1);
            std::ptr::write_unaligned(slots.add(2), -1);
            std::ptr::write_unaligned(slots.add(3), -1);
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
        if ensure_guest_range_writable(buf, n + 1) {
            unsafe {
                std::ptr::copy_nonoverlapping(name.as_ptr(), buf as usize as *mut u8, n);
                *(buf as usize as *mut u8).add(n) = 0;
            }
        }
    }
    0
}

fn hle_user_service_get_event(_state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    SCE_USER_SERVICE_ERROR_NO_EVENT
}

// --- libScePad (Fase 13: estado atomico lock-free XInput/Steam Input + teclado Win32) ---

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering};

/// Bits de botones `ScePadButtonDataOffset` (SDK PS4/PS5 DualSense).
pub mod sce_pad_buttons {
    pub const L3: u32 = 0x0000_0002;
    pub const R3: u32 = 0x0000_0004;
    pub const OPTIONS: u32 = 0x0000_0008;
    pub const UP: u32 = 0x0000_0010;
    pub const RIGHT: u32 = 0x0000_0020;
    pub const DOWN: u32 = 0x0000_0040;
    pub const LEFT: u32 = 0x0000_0080;
    pub const L2: u32 = 0x0000_0100;
    pub const R2: u32 = 0x0000_0200;
    pub const L1: u32 = 0x0000_0400;
    pub const R1: u32 = 0x0000_0800;
    pub const TRIANGLE: u32 = 0x0000_1000;
    pub const CIRCLE: u32 = 0x0000_2000;
    pub const CROSS: u32 = 0x0000_4000;
    pub const SQUARE: u32 = 0x0000_8000;
    pub const TOUCH_PAD: u32 = 0x0010_0000;
}

/// Instantanea inmutable del estado del mando DualSense emulado.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PadInputSnapshot {
    pub buttons: u32,
    pub left_x: u8,
    pub left_y: u8,
    pub right_x: u8,
    pub right_y: u8,
    pub l2_analog: u8,
    pub r2_analog: u8,
    pub connected: bool,
    pub xinput_connected: bool,
    pub read_count: u64,
}

impl Default for PadInputSnapshot {
    fn default() -> Self {
        Self {
            buttons: 0,
            left_x: 0x80,
            left_y: 0x80,
            right_x: 0x80,
            right_y: 0x80,
            l2_analog: 0,
            r2_analog: 0,
            connected: true,
            xinput_connected: false,
            read_count: 0,
        }
    }
}

/// Estado atomico lock-free de entrada `libScePad` compartido entre el hilo de ventana
/// Win32 (`--boot-window`, que actualiza XInput + teclado en cada frame) y los hilos
/// invitados PS5 que invocan `scePadReadState` / `scePadRead`.
#[derive(Debug)]
pub struct PadSharedState {
    buttons: AtomicU32,
    left_x: AtomicU8,
    left_y: AtomicU8,
    right_x: AtomicU8,
    right_y: AtomicU8,
    l2_analog: AtomicU8,
    r2_analog: AtomicU8,
    connected: AtomicBool,
    xinput_connected: AtomicBool,
    read_count: AtomicU64,
}

impl Default for PadSharedState {
    fn default() -> Self {
        Self {
            buttons: AtomicU32::new(0),
            left_x: AtomicU8::new(0x80),
            left_y: AtomicU8::new(0x80),
            right_x: AtomicU8::new(0x80),
            right_y: AtomicU8::new(0x80),
            l2_analog: AtomicU8::new(0),
            r2_analog: AtomicU8::new(0),
            connected: AtomicBool::new(true),
            xinput_connected: AtomicBool::new(false),
            read_count: AtomicU64::new(0),
        }
    }
}

impl PadSharedState {
    /// Actualiza el estado del mando de forma lock-free (llamado desde el host C++).
    #[allow(clippy::too_many_arguments)]
    pub fn update(
        &self,
        buttons: u32,
        left_x: u8,
        left_y: u8,
        right_x: u8,
        right_y: u8,
        l2_analog: u8,
        r2_analog: u8,
        connected: bool,
        xinput_connected: bool,
    ) {
        self.buttons.store(buttons, Ordering::Relaxed);
        self.left_x.store(left_x, Ordering::Relaxed);
        self.left_y.store(left_y, Ordering::Relaxed);
        self.right_x.store(right_x, Ordering::Relaxed);
        self.right_y.store(right_y, Ordering::Relaxed);
        self.l2_analog.store(l2_analog, Ordering::Relaxed);
        self.r2_analog.store(r2_analog, Ordering::Relaxed);
        self.xinput_connected.store(xinput_connected, Ordering::Relaxed);
        self.connected.store(connected, Ordering::Release);
    }

    /// Restablece el estado neutro determinista (usado en `--boot-probe` y smoke).
    pub fn reset_neutral(&self) {
        self.update(0, 0x80, 0x80, 0x80, 0x80, 0, 0, true, false);
    }

    /// Lee la instantanea actual del mando de forma lock-free.
    pub fn snapshot(&self) -> PadInputSnapshot {
        let connected = self.connected.load(Ordering::Acquire);
        PadInputSnapshot {
            buttons: self.buttons.load(Ordering::Relaxed),
            left_x: self.left_x.load(Ordering::Relaxed),
            left_y: self.left_y.load(Ordering::Relaxed),
            right_x: self.right_x.load(Ordering::Relaxed),
            right_y: self.right_y.load(Ordering::Relaxed),
            l2_analog: self.l2_analog.load(Ordering::Relaxed),
            r2_analog: self.r2_analog.load(Ordering::Relaxed),
            connected,
            xinput_connected: self.xinput_connected.load(Ordering::Relaxed),
            read_count: self.read_count.load(Ordering::Relaxed),
        }
    }

    /// Escribe la estructura `ScePadData` en memoria invitada validada.
    fn write_sce_pad_data(&self, data_ptr: u64, timestamp_us: u64) {
        if data_ptr == 0 || !crate::guest_heap::ensure_guest_range_writable(data_ptr, 128) {
            return;
        }
        let snap = self.snapshot();
        self.read_count.fetch_add(1, Ordering::Relaxed);
        unsafe {
            let base = data_ptr as usize as *mut u8;
            // Limpiar 128 bytes (ScePadData en PS4/PS5 <= 112 bytes).
            std::ptr::write_bytes(base, 0, 128);
            // +0x00: buttons (u32, mascara ScePadButtonDataOffset)
            std::ptr::write_unaligned(base as *mut u32, snap.buttons);
            // +0x04..+0x07: leftStick (x, y) y rightStick (x, y) en 0..255 (centro 0x80)
            *base.add(4) = snap.left_x;
            *base.add(5) = snap.left_y;
            *base.add(6) = snap.right_x;
            *base.add(7) = snap.right_y;
            // +0x08..+0x09: analogButtons (l2, r2) en 0..255
            *base.add(8) = snap.l2_analog;
            *base.add(9) = snap.r2_analog;
            // +0x0C..+0x1B: orientation quaternion identidad (0, 0, 0, 1.0)
            std::ptr::write_unaligned(base.add(0x18) as *mut f32, 1.0f32);
            // +0x4C: connected (bool/u8), +0x50: timestamp (u64 us)
            *base.add(0x4C) = u8::from(snap.connected);
            std::ptr::write_unaligned(base.add(0x50) as *mut u64, timestamp_us);
            // +0x68: connectedCount (u8 = 1)
            *base.add(0x68) = u8::from(snap.connected);
        }
    }
}

fn hle_pad_init(state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    state.pad_initialized = true;
    0
}

/// `scePadOpen(userId, type, index, param)` -> devuelve handle positivo (`>= 1`).
fn hle_pad_open(state: &mut HleRuntimeState, _args: &[u64]) -> u64 {
    state.alloc_handle()
}

/// `scePadReadState(handle, ScePadData *data)`: lee el estado atomico lock-free del mando
/// (XInput/Steam Input + teclado Win32 en `--boot-window`, o neutro en probes/smoke).
fn hle_pad_read_state(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let data_ptr = args.get(1).copied().unwrap_or(0);
    state.pad_shared.write_sce_pad_data(data_ptr, state.elapsed_micros());
    0
}

/// `scePadRead(handle, ScePadData *pData, int32_t num)`: rellena 1 muestra del estado
/// atomico del mando y devuelve `1` (numero de muestras escritas).
fn hle_pad_read(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let data_ptr = args.get(1).copied().unwrap_or(0);
    let num = args.get(2).copied().unwrap_or(1) as i32;
    if data_ptr != 0 && num > 0 {
        state.pad_shared.write_sce_pad_data(data_ptr, state.elapsed_micros());
        return 1;
    }
    0
}

/// `scePadGetControllerInformation(handle, ScePadControllerInformation *info)`:
/// Rellena informacion basica de mando DualSense conectado.
fn hle_pad_get_controller_info(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let info_ptr = args.get(1).copied().unwrap_or(0);
    if info_ptr != 0 && crate::guest_heap::ensure_guest_range_writable(info_ptr, 64) {
        unsafe {
            let base = info_ptr as usize as *mut u8;
            std::ptr::write_bytes(base, 0, 64);
            // Layout PS5 verificado en eboot.bin @ 0x15a4362..0x15a44b0:
            // +0x00: touchPadInfo.pixelDensity (f32 = 44.86)
            // +0x04/+0x06: touchPadInfo.resolution.{x,y} (u16 = 1920, 943)
            // +0x08/+0x09: stickInfo.deadZone{Left,Right} (u8 = 13, 13)
            // +0x0A: connectionType (u8 = 0 LOCAL), +0x0B: connectedCount (u8 = 1)
            std::ptr::write_unaligned(base as *mut f32, 44.86f32);
            std::ptr::write_unaligned(base.add(0x04) as *mut u16, 1920);
            std::ptr::write_unaligned(base.add(0x06) as *mut u16, 943);
            *base.add(0x08) = 13;
            *base.add(0x09) = 13;
            *base.add(0x0A) = 0;
            *base.add(0x0B) = 1;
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
    if ptr != 0 && ensure_guest_range_writable(ptr, 32) {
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
    if out_ptr != 0 && ensure_guest_range_writable(out_ptr, 4) {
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
            std::ptr::write_unaligned(out_ptr as usize as *mut i32, val);
        }
    }
    0
}

/// `sceSystemServiceParamGetString(paramId, char *buf, size_t maxSize)`.
fn hle_sysservice_param_get_string(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let buf = args.get(1).copied().unwrap_or(0);
    let size = args.get(2).copied().unwrap_or(0) as usize;
    if buf != 0 && size > 0 && ensure_guest_range_writable(buf, 1) {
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
    if ptr != 0 && ensure_guest_range_writable(ptr, 4) {
        unsafe {
            std::ptr::write_unaligned(ptr as usize as *mut f32, 1.0f32);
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
    if out_handle != 0 && ensure_guest_range_writable(out_handle, 4) {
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
    if out_loci != 0 && num_entries > 0 && ensure_guest_range_writable(out_loci, num_entries) {
        unsafe {
            std::ptr::write_bytes(out_loci as usize as *mut u8, 3, num_entries);
        }
    }
    0
}

/// `scePlayGoGetToDoList` (handle, outList, maxEntries, outNumEntries):
/// Informa `0` entradas pendientes para indicar instalacion completa sin bloqueos.
fn hle_playgo_get_empty_list(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let out_num = args.get(3).copied().unwrap_or(0);
    if out_num != 0 && ensure_guest_range_writable(out_num, 4) {
        unsafe {
            std::ptr::write_unaligned(out_num as usize as *mut u32, 0);
        }
    }
    0
}

/// Lee el numero total de chunks desde `sce_sys/playgo-chunk.dat` (cabecera `plgx`, u16 en +0x0A).
fn playgo_total_chunks(state: &HleRuntimeState) -> usize {
    const DEFAULT_CHUNKS: usize = 100;
    let Some(root) = state.vfs.root_dir() else {
        return DEFAULT_CHUNKS;
    };
    let path = root.join("sce_sys").join("playgo-chunk.dat");
    let Ok(mut file) = std::fs::File::open(path) else {
        return DEFAULT_CHUNKS;
    };
    let mut hdr = [0u8; 12];
    if std::io::Read::read_exact(&mut file, &mut hdr).is_err() || &hdr[0..4] != b"plgx" {
        return DEFAULT_CHUNKS;
    }
    let count = u16::from_le_bytes([hdr[0x0A], hdr[0x0B]]) as usize;
    if count == 0 {
        DEFAULT_CHUNKS
    } else {
        count.clamp(1, 1000)
    }
}

/// `scePlayGoGetChunkId(handle, outChunkIdList: *mut u16, maxEntries: u32, outNumEntries: *mut u32)`:
/// Enumera los IDs `0..total_chunks` para que `CPlayGo::UpdateChunkLoci` marque todos los chunks
/// como disponibles (`LOCAL_FAST` via `scePlayGoGetLocus`).
fn hle_playgo_get_chunk_id(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let out_list = args.get(1).copied().unwrap_or(0);
    let max_entries = args.get(2).copied().unwrap_or(0) as usize;
    let out_num = args.get(3).copied().unwrap_or(0);
    let total_chunks = playgo_total_chunks(state);

    let written = if out_list == 0 || max_entries == 0 {
        total_chunks
    } else {
        let count = total_chunks.min(max_entries).min(4096);
        let byte_len = count * 2;
        if crate::guest_heap::ensure_guest_range_writable(out_list, byte_len) {
            let dst = out_list as usize as *mut u8;
            for i in 0..count {
                let id_bytes = (i as u16).to_le_bytes();
                unsafe {
                    std::ptr::write_unaligned(dst.add(i * 2), id_bytes[0]);
                    std::ptr::write_unaligned(dst.add(i * 2 + 1), id_bytes[1]);
                }
            }
            count
        } else {
            0
        }
    };

    if out_num != 0 && crate::guest_heap::ensure_guest_range_writable(out_num, 4) {
        unsafe {
            std::ptr::write_unaligned(out_num as usize as *mut u32, written as u32);
        }
    }
    0
}

/// `scePlayGoGetProgress(handle, chunkIds, numEntries, ScePlayGoProgress *outProgress)`:
/// Informa 100% de progreso (`progressSize == totalSize`).
fn hle_playgo_get_progress(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let out_progress = args.get(3).copied().unwrap_or(0);
    if out_progress != 0 && ensure_guest_range_writable(out_progress, 16) {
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
    if out_eta != 0 && ensure_guest_range_writable(out_eta, 4) {
        unsafe {
            std::ptr::write_unaligned(out_eta as usize as *mut u32, 0);
        }
    }
    0
}

// --- libSceAppContent ---

fn hle_app_content_param_get_int(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let out_val = args.get(1).copied().unwrap_or(0);
    if out_val != 0 && ensure_guest_range_writable(out_val, 4) {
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

// --- libSceAcm (Audio Codec Manager PS5 — 5 NIDs importados por eboot.bin) ---

/// `sceAcmContextCreate(uint32_t *outHandle)` (`ZIXln2K3XMk`, `eboot+0x341608`).
/// Asigna un handle no nulo (`!= 0xffffffff`) en `*rdi` para desbloquear `NCA::System::Initialize`.
fn hle_acm_context_create(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let out_ptr = args.first().copied().unwrap_or(0);
    if ensure_guest_range_writable(out_ptr, 4) {
        let handle = state.alloc_handle() as u32;
        unsafe {
            std::ptr::write_unaligned(out_ptr as usize as *mut u32, handle);
        }
    }
    0
}

/// `sceAcmSubmitJob(ctx, ..., uint32_t *outJobId)` (`8fe55ktlNVo`, `eboot+0x341955`).
/// Emite un identificador de trabajo valido en `args[4]` (`r8`) para que `RLN3gRlXJLE` complete.
fn hle_acm_submit_job(state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let out_job_ptr = args.get(4).copied().unwrap_or(0);
    if ensure_guest_range_writable(out_job_ptr, 4) {
        let job_id = state.alloc_handle() as u32;
        unsafe {
            std::ptr::write_unaligned(out_job_ptr as usize as *mut u32, job_id);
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
    entry("libScePad", "ABgVea0R+Dw", "scePadRead", hle_pad_read),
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
    entry("libScePlayGo", "73fF1MFU8hA", "scePlayGoGetChunkId", hle_playgo_get_chunk_id),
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
    // libSceSaveDataDialog.native (5 imports de eboot.bin; resuelve avisos/dialogos de guardado con OK)
    entry("libSceSaveDataDialog.native", "s9e3+YpRnzw", "sceSaveDataDialogInitialize", hle_save_data_dialog_init),
    entry("libSceSaveDataDialog.native", "4tPhsP6FpDI", "sceSaveDataDialogOpen", hle_save_data_dialog_open),
    entry("libSceSaveDataDialog.native", "KK3Bdg1RWK0", "sceSaveDataDialogUpdateStatus", hle_save_data_dialog_update_status),
    entry("libSceSaveDataDialog.native", "yEiJ-qqr6Cg", "sceSaveDataDialogGetResult", hle_save_data_dialog_get_result),
    entry("libSceSaveDataDialog.native", "YuH2FA7azqQ", "sceSaveDataDialogTerminate", hle_save_data_dialog_terminate),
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
    entry(
        "libSceNpUniversalDataSystem",
        "p+GcLqwpL9M",
        "sceNpUniversalDataSystemCreateEvent",
        stub_return_zero,
    ),
    entry(
        "libSceNpUniversalDataSystem",
        "MfDb+4Nln64",
        "sceNpUniversalDataSystemEventPropertyObjectSetString",
        stub_return_zero,
    ),
    entry(
        "libSceNpUniversalDataSystem",
        "CzkKf7ahIyU",
        "sceNpUniversalDataSystemPostEvent",
        stub_return_zero,
    ),
    entry(
        "libSceNpUniversalDataSystem",
        "wG+84pnNIuo",
        "sceNpUniversalDataSystemDestroyEvent",
        stub_return_zero,
    ),
    entry(
        "libSceNpUniversalDataSystem",
        "YE4dbtbz6OE",
        "sceNpUniversalDataSystemEventPropertyObjectSetInt32",
        stub_return_zero,
    ),
    entry(
        "libSceNpUniversalDataSystem",
        "AUIHb7jUX3I",
        "sceNpUniversalDataSystemDestroyHandle",
        stub_return_zero,
    ),
    entry(
        "libSceNpUniversalDataSystem",
        "47UAEuQl+iI",
        "sceNpUniversalDataSystemTerminate",
        stub_return_zero,
    ),
    entry(
        "libSceNpUniversalDataSystem",
        "wB7IWzGp2v0",
        "sceNpUniversalDataSystemDestroyContext",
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
    entry("libSceAcm", "ZIXln2K3XMk", "sceAcmContextCreate", hle_acm_context_create),
    entry("libSceAcm", "jBgBjAj02R8", "sceAcmContextDestroy", stub_return_zero),
    entry("libSceAcm", "8fe55ktlNVo", "sceAcmSubmitJob_hle", hle_acm_submit_job),
    entry("libSceAcm", "RLN3gRlXJLE", "sceAcmBatchWait", stub_return_zero),
    entry("libSceAcm", "u70oWo92SYQ", "sceAcmContextAux3_hle", stub_return_zero),
    // libSceAjm (17 NIDs) vive ahora en `rust/hle/src/ajm.rs`.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pad_shared_state_updates_and_writes_sce_pad_data() {
        let pad = PadSharedState::default();
        let snap0 = pad.snapshot();
        assert_eq!(snap0.buttons, 0);
        assert_eq!(snap0.left_x, 0x80);
        assert!(snap0.connected);

        let mask = sce_pad_buttons::CROSS | sce_pad_buttons::OPTIONS | sce_pad_buttons::R2;
        pad.update(mask, 0x10, 0xF0, 0x90, 0x70, 0x20, 0xFF, true, true);
        let mut buf = [0u8; 128];
        pad.write_sce_pad_data(buf.as_mut_ptr() as usize as u64, 123_456);
        let written_buttons = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]);
        assert_eq!(written_buttons, mask);
        assert_eq!(buf[4], 0x10);
        assert_eq!(buf[5], 0xF0);
        assert_eq!(buf[6], 0x90);
        assert_eq!(buf[7], 0x70);
        assert_eq!(buf[8], 0x20);
        assert_eq!(buf[9], 0xFF);
        assert_eq!(buf[0x4C], 1);
        let ts = u64::from_le_bytes(buf[0x50..0x58].try_into().unwrap());
        assert_eq!(ts, 123_456);
        assert_eq!(buf[0x68], 1);
        assert_eq!(pad.snapshot().read_count, 1);
    }

    #[test]
    fn pad_controller_info_uses_ps5_layout() {
        let mut state = HleRuntimeState::default();
        let mut info = [0xAAu8; 64];
        let rc = hle_pad_get_controller_info(&mut state, &[1, info.as_mut_ptr() as usize as u64]);
        assert_eq!(rc, 0);
        let density = f32::from_le_bytes(info[0x00..0x04].try_into().unwrap());
        assert!((density - 44.86).abs() < 1e-4);
        assert_eq!(u16::from_le_bytes(info[0x04..0x06].try_into().unwrap()), 1920);
        assert_eq!(u16::from_le_bytes(info[0x06..0x08].try_into().unwrap()), 943);
        assert_eq!(info[0x08], 13);
        assert_eq!(info[0x09], 13);
        assert_eq!(info[0x0A], 0);
        assert_eq!(info[0x0B], 1);
    }

    #[test]
    fn playgo_get_chunk_id_reports_count_and_fills_u16_list() {
        let mut state = HleRuntimeState::default();
        let mut out_num: u32 = 0xFFFF_FFFF;

        // Consulta de tamano sin buffer -> fallback 100.
        let rc0 = hle_playgo_get_chunk_id(&mut state, &[1, 0, 0, &mut out_num as *mut u32 as u64]);
        assert_eq!(rc0, 0);
        assert_eq!(out_num, 100);

        // Respeta maxEntries cuando es menor que total_chunks.
        let mut small = [0xAA55u16; 8];
        let rc1 = hle_playgo_get_chunk_id(
            &mut state,
            &[1, small.as_mut_ptr() as u64, 4, &mut out_num as *mut u32 as u64],
        );
        assert_eq!(rc1, 0);
        assert_eq!(out_num, 4);
        assert_eq!(&small[..4], &[0, 1, 2, 3]);
        assert_eq!(small[4], 0xAA55);

        // Llena usando sce_sys/playgo-chunk.dat (magic "plgx", u16 en +0x0A).
        let temp_root = std::env::temp_dir().join(format!("yotei_playgo_test_{}", std::process::id()));
        let sce_sys = temp_root.join("sce_sys");
        let _ = std::fs::create_dir_all(&sce_sys);
        let mut dat = [0u8; 16];
        dat[0..4].copy_from_slice(b"plgx");
        dat[0x0A..0x0C].copy_from_slice(&35u16.to_le_bytes());
        std::fs::write(sce_sys.join("playgo-chunk.dat"), dat).unwrap();
        state.vfs.set_root_dir(temp_root.clone());

        let mut list = [0u16; 64];
        let rc2 = hle_playgo_get_chunk_id(
            &mut state,
            &[1, list.as_mut_ptr() as u64, list.len() as u64, &mut out_num as *mut u32 as u64],
        );
        let _ = std::fs::remove_dir_all(&temp_root);
        assert_eq!(rc2, 0);
        assert_eq!(out_num, 35);
        for i in 0..35usize {
            assert_eq!(list[i], i as u16);
        }
    }

    #[test]
    fn save_data_dialog_completes_lifecycle_with_ok_result() {
        let mut state = HleRuntimeState::default();
        assert_eq!(hle_save_data_dialog_update_status(&mut state, &[]), 0);
        assert_eq!(hle_save_data_dialog_init(&mut state, &[]), 0);
        assert_eq!(hle_save_data_dialog_update_status(&mut state, &[]), 1);

        let mut param = [0u8; 0x40];
        param[0x34..0x38].copy_from_slice(&3i32.to_le_bytes()); // SYSTEM_MSG
        assert_eq!(hle_save_data_dialog_open(&mut state, &[param.as_ptr() as u64]), 0);
        assert_eq!(hle_save_data_dialog_update_status(&mut state, &[]), 2);
        assert_eq!(hle_save_data_dialog_update_status(&mut state, &[]), 3);

        let mut res = [0xAAu8; 0x48];
        assert_eq!(hle_save_data_dialog_get_result(&mut state, &[res.as_mut_ptr() as u64]), 0);
        assert_eq!(i32::from_le_bytes(res[0x00..0x04].try_into().unwrap()), 3);
        assert_eq!(i32::from_le_bytes(res[0x04..0x08].try_into().unwrap()), 0);
        assert_eq!(i32::from_le_bytes(res[0x08..0x0C].try_into().unwrap()), 1);
        assert_eq!(res[0x47], 0);

        assert_eq!(hle_save_data_dialog_terminate(&mut state, &[]), 0);
        assert_eq!(hle_save_data_dialog_update_status(&mut state, &[]), 0);
    }

    #[test]
    fn np_universal_data_system_extended_nids_registered_and_return_zero() {
        let mut state = HleRuntimeState::default();
        for (nid, expected_name) in [
            ("YE4dbtbz6OE", "sceNpUniversalDataSystemEventPropertyObjectSetInt32"),
            ("AUIHb7jUX3I", "sceNpUniversalDataSystemDestroyHandle"),
            ("47UAEuQl+iI", "sceNpUniversalDataSystemTerminate"),
            ("wB7IWzGp2v0", "sceNpUniversalDataSystemDestroyContext"),
        ] {
            let entry = SUBSYSTEM_ENTRIES
                .iter()
                .find(|e| e.module == "libSceNpUniversalDataSystem" && e.nid == nid)
                .unwrap_or_else(|| panic!("falta NID {nid}"));
            assert_eq!(entry.symbol_name, expected_name);
            assert_eq!((entry.handler)(&mut state, &[1, 2, 3]), 0);
        }
    }
}
