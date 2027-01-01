//! Cross-platform system local time zone detection and local timestamp formatting.
//!
//! - Uses `chrono::Local` (Linux `/etc/localtime` & `TZ`, Android `persist.sys.timezone` + `tzdata`,
//!   macOS/iOS CoreFoundation + `zoneinfo`, Windows dynamic TZ rules), with an Android Bionic
//!   `localtime_r` fallback if `chrono` ever falls back to UTC while `localtime_r` reports a
//!   non-zero offset.
//! - Exposes system time zone metadata (`SystemTimezoneInfo`) for `node [os timezone]`.

use chrono::{DateTime, FixedOffset, Local, Utc};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemTimezoneInfo {
    /// IANA time zone name (e.g. `"America/New_York"`, `"Europe/Berlin"`, `"UTC"`),
    /// or an ISO offset fallback (`"+05:30"`) if the OS zone name cannot be resolved.
    pub name: String,
    /// Signed offset east of UTC in seconds (e.g. `-18000` for `UTC-05:00`).
    pub offset_seconds: i64,
    /// Signed offset east of UTC in minutes (e.g. `-300` for `UTC-05:00`).
    pub offset_minutes: i64,
    /// Formatted ISO-8601 UTC offset (e.g. `"-05:00"`, `"+00:00"`, `"+05:30"`).
    pub offset: String,
    /// Local RFC 3339 / ISO-8601 datetime string at the queried instant.
    pub local_iso: String,
    /// Compact local display string (`"HH:MM"` if today in local time, else `"YYYY-MM-DD HH:MM"`).
    pub display: String,
    /// Epoch milliseconds that the offset/local strings were evaluated at.
    pub epoch_ms: i64,
}

#[cfg(target_os = "android")]
fn android_localtime_offset_secs(epoch_secs: i64) -> Option<i32> {
    let t = epoch_secs as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let res = unsafe { libc::localtime_r(&t, &mut tm) };
    if res.is_null() {
        return None;
    }
    i32::try_from(tm.tm_gmtoff).ok()
}

/// Converts a UTC `epoch_ms` instant into the system's local `DateTime<FixedOffset>`.
pub fn local_datetime_for_epoch_ms(ms: i64) -> Option<DateTime<FixedOffset>> {
    let utc = DateTime::<Utc>::from_timestamp_millis(ms)?;
    let local = utc.with_timezone(&Local);
    #[allow(unused_mut)]
    let mut offset = *local.offset();
    #[cfg(target_os = "android")]
    {
        if offset.local_minus_utc() == 0 {
            if let Some(bionic_off) = android_localtime_offset_secs(utc.timestamp()) {
                if bionic_off != 0 {
                    if let Some(fixed) = FixedOffset::east_opt(bionic_off) {
                        offset = fixed;
                    }
                }
            }
        }
    }
    Some(utc.with_timezone(&offset))
}

/// Returns the current local `DateTime<FixedOffset>`.
pub fn local_now() -> DateTime<FixedOffset> {
    let now_ms = Utc::now().timestamp_millis();
    local_datetime_for_epoch_ms(now_ms).unwrap_or_else(|| Local::now().fixed_offset())
}

/// Formats a signed UTC offset in seconds as ISO-8601 `±HH:MM` (e.g. `"-05:00"`, `"+05:30"`).
pub fn format_utc_offset(offset_secs: i32) -> String {
    let sign = if offset_secs < 0 { '-' } else { '+' };
    let abs = offset_secs.unsigned_abs();
    let hours = abs / 3600;
    let mins = (abs % 3600) / 60;
    format!("{sign}{hours:02}:{mins:02}")
}

/// Detects the current system IANA time zone name (honoring `TZ` first if set).
pub fn system_timezone_name() -> Option<String> {
    if let Ok(tz_env) = std::env::var("TZ") {
        let trimmed = tz_env.trim().trim_start_matches(':').trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    iana_time_zone::get_timezone()
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Formats a `DateTime<FixedOffset>` relative to `now_local`:
/// `"HH:MM"` when on the same local calendar date as `now_local`, or `"YYYY-MM-DD HH:MM"` otherwise.
pub fn format_local_dt(dt: DateTime<FixedOffset>, now_local: DateTime<FixedOffset>) -> String {
    if dt.date_naive() == now_local.date_naive() {
        dt.format("%H:%M").to_string()
    } else {
        dt.format("%Y-%m-%d %H:%M").to_string()
    }
}

/// Formats a UTC `epoch_ms` timestamp in the system's local time zone as `"HH:MM"` when on
/// today's local date, or `"YYYY-MM-DD HH:MM"` otherwise.
pub fn format_epoch_ms(ms: i64) -> String {
    if ms <= 0 {
        return String::new();
    }
    let Some(dt) = local_datetime_for_epoch_ms(ms) else {
        return String::new();
    };
    format_local_dt(dt, local_now())
}

/// Formats a UTC `epoch_ms` timestamp in the system's local time zone as `"YYYY-MM-DD HH:MM"`.
pub fn format_epoch_ms_full(ms: i64) -> String {
    if ms <= 0 {
        return String::new();
    }
    let Some(dt) = local_datetime_for_epoch_ms(ms) else {
        return String::new();
    };
    dt.format("%Y-%m-%d %H:%M").to_string()
}

/// Inspects the system's local time zone at `at_epoch_ms` (or the current instant when `None`).
pub fn system_timezone_info(at_epoch_ms: Option<i64>) -> SystemTimezoneInfo {
    let now = local_now();
    let (epoch_ms, dt) = match at_epoch_ms {
        Some(ms) => match local_datetime_for_epoch_ms(ms) {
            Some(dt) => (ms, dt),
            None => (now.timestamp_millis(), now),
        },
        None => (now.timestamp_millis(), now),
    };
    let offset_secs = dt.offset().local_minus_utc();
    let offset = format_utc_offset(offset_secs);
    let name = system_timezone_name().unwrap_or_else(|| {
        if offset_secs == 0 {
            "UTC".to_string()
        } else {
            format!("UTC{offset}")
        }
    });
    let local_iso = dt.format("%Y-%m-%dT%H:%M:%S%:z").to_string();
    let display = format_local_dt(dt, now);
    SystemTimezoneInfo {
        name,
        offset_seconds: i64::from(offset_secs),
        offset_minutes: i64::from(offset_secs / 60),
        offset,
        local_iso,
        display,
        epoch_ms,
    }
}
