//! Implementacion HLE con reloj real para `libSceRtc` (8 NIDs importados en `eboot.bin`).
//!
//! En PS4/PS5 `SceRtcTick` almacena microsegundos transcurridos desde `0001-01-01 00:00:00 UTC`
//! (`UNIX_EPOCH_TICKS = 62_135_596_800_000_000` corresponde a `1970-01-01 00:00:00 UTC`).
//! Todos los punteros invitados se validan/comprometen con `ensure_guest_range_writable` antes
//! de leer o escribir para cumplir la barandilla de memoria de Fase 7/8.

use std::time::{SystemTime, UNIX_EPOCH};

use crate::dispatcher::{HleDispatcher, HleRuntimeState, HleStubEntry};
use crate::guest_heap::ensure_guest_range_writable;

const MODULE: &str = "libSceRtc";

const SCE_OK: u64 = 0;
const SCE_RTC_ERROR_INVALID_POINTER: u64 = 0x80B5_0002;
const SCE_RTC_ERROR_INVALID_VALUE: u64 = 0x80B5_0001;

/// Microsegundos entre `0001-01-01T00:00:00Z` (epoca `SceRtcTick`) y `1970-01-01T00:00:00Z`.
pub const UNIX_EPOCH_TICKS: u64 = 62_135_596_800_000_000;
/// Microsegundos en un dia completo (`86400 * 1_000_000`).
const USECS_PER_DAY: i128 = 86_400_000_000;

/// Layout binario exacto de `SceRtcDateTime` en PS4/PS5 (16 bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SceRtcDateTime {
    pub year: u16,
    pub month: u16,
    pub day: u16,
    pub hour: u16,
    pub minute: u16,
    pub second: u16,
    pub microsecond: u32,
}

/// Devuelve el tick UTC actual en formato `SceRtcTick` (microsegundos desde 0001-01-01).
pub fn current_utc_tick() -> u64 {
    let unix_us = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_micros() as u64)
        .unwrap_or(0);
    UNIX_EPOCH_TICKS.saturating_add(unix_us)
}

/// Convierte un `SceRtcTick` (microsegundos desde 0001-01-01) a `SceRtcDateTime` gregoriano.
pub fn tick_to_datetime(tick: u64) -> SceRtcDateTime {
    let total_secs = tick / 1_000_000;
    let microsecond = (tick % 1_000_000) as u32;
    let secs_in_day = total_secs % 86_400;
    let hour = (secs_in_day / 3600) as u16;
    let minute = ((secs_in_day % 3600) / 60) as u16;
    let second = (secs_in_day % 60) as u16;

    // Algoritmo de Howard Hinnant para dias desde 0001-01-01 -> (anio, mes, dia).
    // `days_since_0001 = 0` corresponde a 0001-01-01; desplazamos al origen civil 0000-03-01.
    let days_since_0001 = (total_secs / 86_400) as i64;
    let z = days_since_0001 + 306;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64; // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365; // [0, 399]
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = doy - (153 * mp + 2) / 5 + 1; // [1, 31]
    let m = if mp < 10 { mp + 3 } else { mp - 9 }; // [1, 12]
    let year = (y + if m <= 2 { 1 } else { 0 }).clamp(1, 9999) as u16;

    SceRtcDateTime {
        year,
        month: m as u16,
        day: d as u16,
        hour,
        minute,
        second,
        microsecond,
    }
}

/// Convierte un `SceRtcDateTime` gregoriano en `SceRtcTick` (microsegundos desde 0001-01-01).
pub fn datetime_to_tick(dt: &SceRtcDateTime) -> Option<u64> {
    if dt.year == 0
        || !(1..=12).contains(&dt.month)
        || !(1..=31).contains(&dt.day)
        || dt.hour >= 24
        || dt.minute >= 60
        || dt.second >= 60
        || dt.microsecond >= 1_000_000
    {
        return None;
    }
    let mut y = i64::from(dt.year);
    let m = i64::from(dt.month);
    let d = i64::from(dt.day);
    if m <= 2 {
        y -= 1;
    }
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let mp = if m > 2 { (m - 3) as u64 } else { (m + 9) as u64 };
    let doy = (153 * mp + 2) / 5 + (d as u64) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days_since_0001 = era * 146_097 + (doe as i64) - 306;
    if days_since_0001 < 0 {
        return None;
    }
    let total_secs = (days_since_0001 as u64)
        .saturating_mul(86_400)
        .saturating_add(u64::from(dt.hour) * 3600)
        .saturating_add(u64::from(dt.minute) * 60)
        .saturating_add(u64::from(dt.second));
    Some(
        total_secs
            .saturating_mul(1_000_000)
            .saturating_add(u64::from(dt.microsecond)),
    )
}

/// `sceRtcGetCurrentTick(SceRtcTick *tick)` y `sceRtcGetCurrentNetworkTick(SceRtcTick *tick)`.
fn hle_rtc_get_current_tick(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let out_tick = args.first().copied().unwrap_or(0);
    if !ensure_guest_range_writable(out_tick, 8) {
        return SCE_RTC_ERROR_INVALID_POINTER;
    }
    unsafe {
        std::ptr::write_unaligned(out_tick as usize as *mut u64, current_utc_tick());
    }
    SCE_OK
}

/// `sceRtcConvertUtcToLocalTime(const SceRtcTick *utc, SceRtcTick *local)` y
/// `sceRtcConvertLocalTimeToUtc(const SceRtcTick *local, SceRtcTick *utc)`.
/// Operamos en zona UTC+0 consistente con `sceSystemServiceParamGetInt(TIME_ZONE) == 0`.
fn hle_rtc_convert_tz(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let src_ptr = args.first().copied().unwrap_or(0);
    let dst_ptr = args.get(1).copied().unwrap_or(0);
    if !ensure_guest_range_writable(src_ptr, 8) || !ensure_guest_range_writable(dst_ptr, 8) {
        return SCE_RTC_ERROR_INVALID_POINTER;
    }
    unsafe {
        let tick = std::ptr::read_unaligned(src_ptr as usize as *const u64);
        std::ptr::write_unaligned(dst_ptr as usize as *mut u64, tick);
    }
    SCE_OK
}

/// `sceRtcSetTick(SceRtcDateTime *date, const SceRtcTick *tick)`.
fn hle_rtc_set_tick(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let date_ptr = args.first().copied().unwrap_or(0);
    let tick_ptr = args.get(1).copied().unwrap_or(0);
    if !ensure_guest_range_writable(date_ptr, std::mem::size_of::<SceRtcDateTime>())
        || !ensure_guest_range_writable(tick_ptr, 8)
    {
        return SCE_RTC_ERROR_INVALID_POINTER;
    }
    unsafe {
        let tick = std::ptr::read_unaligned(tick_ptr as usize as *const u64);
        let dt = tick_to_datetime(tick);
        std::ptr::write_unaligned(date_ptr as usize as *mut SceRtcDateTime, dt);
    }
    SCE_OK
}

/// `sceRtcGetTick(const SceRtcDateTime *date, SceRtcTick *tick)`.
fn hle_rtc_get_tick(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let date_ptr = args.first().copied().unwrap_or(0);
    let tick_ptr = args.get(1).copied().unwrap_or(0);
    if !ensure_guest_range_writable(date_ptr, std::mem::size_of::<SceRtcDateTime>())
        || !ensure_guest_range_writable(tick_ptr, 8)
    {
        return SCE_RTC_ERROR_INVALID_POINTER;
    }
    let dt = unsafe { std::ptr::read_unaligned(date_ptr as usize as *const SceRtcDateTime) };
    let Some(tick) = datetime_to_tick(&dt) else {
        return SCE_RTC_ERROR_INVALID_VALUE;
    };
    unsafe {
        std::ptr::write_unaligned(tick_ptr as usize as *mut u64, tick);
    }
    SCE_OK
}

/// `sceRtcSetTime_t(SceRtcDateTime *date, time_t time)`.
fn hle_rtc_set_time_t(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let date_ptr = args.first().copied().unwrap_or(0);
    let unix_secs = args.get(1).copied().unwrap_or(0) as i64;
    if !ensure_guest_range_writable(date_ptr, std::mem::size_of::<SceRtcDateTime>()) {
        return SCE_RTC_ERROR_INVALID_POINTER;
    }
    let tick = if unix_secs >= 0 {
        UNIX_EPOCH_TICKS.saturating_add((unix_secs as u64).saturating_mul(1_000_000))
    } else {
        UNIX_EPOCH_TICKS.saturating_sub(unix_secs.unsigned_abs().saturating_mul(1_000_000))
    };
    let dt = tick_to_datetime(tick);
    unsafe {
        std::ptr::write_unaligned(date_ptr as usize as *mut SceRtcDateTime, dt);
    }
    SCE_OK
}

/// `sceRtcTickAddDays(SceRtcTick *dest, const SceRtcTick *src, int days)`.
fn hle_rtc_tick_add_days(_state: &mut HleRuntimeState, args: &[u64]) -> u64 {
    let dest_ptr = args.first().copied().unwrap_or(0);
    let src_ptr = args.get(1).copied().unwrap_or(0);
    let days = args.get(2).copied().unwrap_or(0) as i32;
    if !ensure_guest_range_writable(dest_ptr, 8) || !ensure_guest_range_writable(src_ptr, 8) {
        return SCE_RTC_ERROR_INVALID_POINTER;
    }
    let src = unsafe { std::ptr::read_unaligned(src_ptr as usize as *const u64) };
    let result = (i128::from(src) + i128::from(days) * USECS_PER_DAY).clamp(0, i128::from(u64::MAX)) as u64;
    unsafe {
        std::ptr::write_unaligned(dest_ptr as usize as *mut u64, result);
    }
    SCE_OK
}

const fn entry(
    nid: &'static str,
    symbol_name: &'static str,
    handler: fn(&mut HleRuntimeState, &[u64]) -> u64,
) -> HleStubEntry {
    HleStubEntry {
        module: MODULE,
        nid,
        symbol_name,
        implemented: true,
        handler,
    }
}

/// Los 8 NIDs reales de `libSceRtc` importados por `eboot.bin`.
pub const RTC_ENTRIES: &[HleStubEntry] = &[
    entry("18B2NS1y9UU", "sceRtcGetCurrentTick", hle_rtc_get_current_tick),
    entry("zO9UL3qIINQ", "sceRtcGetCurrentNetworkTick", hle_rtc_get_current_tick),
    entry("M1TvFst-jrM", "sceRtcConvertUtcToLocalTime", hle_rtc_convert_tz),
    entry("8Yr143yEnRo", "sceRtcConvertLocalTimeToUtc", hle_rtc_convert_tz),
    entry("ueega6v3GUw", "sceRtcSetTick", hle_rtc_set_tick),
    entry("8w-H19ip48I", "sceRtcGetTick", hle_rtc_get_tick),
    entry("bDEVVP4bTjQ", "sceRtcSetTime_t", hle_rtc_set_time_t),
    entry("NR1J0N7L2xY", "sceRtcTickAddDays", hle_rtc_tick_add_days),
];

/// Registra los 8 NIDs de `libSceRtc` en el despachador HLE.
pub fn register(dispatcher: &mut HleDispatcher) {
    dispatcher.register_entries(RTC_ENTRIES);
}
