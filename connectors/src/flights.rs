use crate::{
    axiom_record_err, extract_assoc_entries, item_as_str, item_as_usize, key_item_from_str,
    make_bounded_handoff,
};
use chrono::{DateTime, NaiveDate, NaiveDateTime, Utc};
use kcats::axiom::{self, Builtin};
use kcats::derivation::*;
use kcats::fit;
use kcats::types::container::associative as assoc;
use kcats::types::container::environment::Environment;
use kcats::types::container::pipe::channel::Handoff;
use kcats::types::container::List;
use kcats::types::{Item, StepResult};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const DEFAULT_AIRLABS_MONTHLY_CAP: u32 = 900;
pub const DEFAULT_ADSB_POLL_SECS: u64 = 30;
const DEFAULT_LANDED_GRACE_SECS: i64 = 30 * 60;
const DEFAULT_MAX_WATCH_TTL_SECS: i64 = 36 * 3600;
const ETA_SHIFT_THRESHOLD_MINS: i64 = 10;
const DELAY_ALERT_THRESHOLD_MINS: i64 = 10;
const STALE_RADAR_SECS: i64 = 8 * 60;
const OCEANIC_ESTIMATE_REFRESH_SECS: i64 = 180;
const MAX_ADSB_OBSERVATION_AGE_SECS: i64 = 300;

/// Built-in IATA <-> ICAO carrier code pairs so user inputs like `UA123` or `UAL123`
/// work seamlessly with both AirLabs (IATA) and free `adsb.lol` / OpenSky (ICAO callsign).
const AIRLINE_CODES: &[(&str, &str, &str)] = &[
    ("UA", "UAL", "United Airlines"),
    ("DL", "DAL", "Delta Air Lines"),
    ("AA", "AAL", "American Airlines"),
    ("WN", "SWA", "Southwest Airlines"),
    ("B6", "JBU", "JetBlue"),
    ("AS", "ASA", "Alaska Airlines"),
    ("NK", "NKS", "Spirit Airlines"),
    ("F9", "FFT", "Frontier Airlines"),
    ("HA", "HAL", "Hawaiian Airlines"),
    ("G4", "AAY", "Allegiant Air"),
    ("SY", "SCX", "Sun Country"),
    ("AC", "ACA", "Air Canada"),
    ("WS", "WJA", "WestJet"),
    ("PD", "POE", "Porter Airlines"),
    ("BA", "BAW", "British Airways"),
    ("VS", "VIR", "Virgin Atlantic"),
    ("LH", "DLH", "Lufthansa"),
    ("LX", "SWR", "SWISS"),
    ("OS", "AUA", "Austrian Airlines"),
    ("AF", "AFR", "Air France"),
    ("KL", "KLM", "KLM"),
    ("IB", "IBE", "Iberia"),
    ("AZ", "ITY", "ITA Airways"),
    ("SK", "SAS", "SAS"),
    ("AY", "FIN", "Finnair"),
    ("EI", "EIN", "Aer Lingus"),
    ("TP", "TAP", "TAP Air Portugal"),
    ("TK", "THY", "Turkish Airlines"),
    ("EK", "UAE", "Emirates"),
    ("QR", "QTR", "Qatar Airways"),
    ("EY", "ETD", "Etihad Airways"),
    ("SQ", "SIA", "Singapore Airlines"),
    ("CX", "CPA", "Cathay Pacific"),
    ("JL", "JAL", "Japan Airlines"),
    ("NH", "ANA", "ANA"),
    ("KE", "KAL", "Korean Air"),
    ("OZ", "AAR", "Asiana Airlines"),
    ("QF", "QFA", "Qantas"),
    ("VA", "VOZ", "Virgin Australia"),
    ("NZ", "ANZ", "Air New Zealand"),
    ("AM", "AMX", "Aeromexico"),
    ("CM", "CMP", "Copa Airlines"),
    ("LA", "LAN", "LATAM"),
    ("AV", "AVA", "Avianca"),
    ("AI", "AIC", "Air India"),
    ("6E", "IGO", "IndiGo"),
    ("FR", "RYR", "Ryanair"),
    ("U2", "EZY", "easyJet"),
    ("W6", "WZZ", "Wizz Air"),
    ("VY", "VLG", "Vueling"),
    ("DY", "NOZ", "Norwegian"),
    ("LO", "LOT", "LOT Polish Airlines"),
    ("CA", "CCA", "Air China"),
    ("MU", "CES", "China Eastern"),
    ("CZ", "CSN", "China Southern"),
    ("BR", "EVA", "EVA Air"),
    ("CI", "CAL", "China Airlines"),
    ("PR", "PAL", "Philippine Airlines"),
    ("TG", "THA", "Thai Airways"),
    ("VN", "HVN", "Vietnam Airlines"),
    ("MH", "MAS", "Malaysia Airlines"),
    ("GA", "GIA", "Garuda Indonesia"),
    ("ET", "ETH", "Ethiopian Airlines"),
    ("MS", "MSR", "EgyptAir"),
    ("SV", "SVA", "Saudia"),
    ("LY", "ELY", "El Al"),
    ("FI", "ICE", "Icelandair"),
    ("MX", "MXY", "Breeze Airways"),
    ("XP", "VXP", "Avelo Airlines"),
];

pub fn iata_to_icao(iata: &str) -> Option<&'static str> {
    let up = iata.to_ascii_uppercase();
    AIRLINE_CODES
        .iter()
        .find(|(ia, _, _)| *ia == up)
        .map(|(_, ic, _)| *ic)
}

pub fn icao_to_iata(icao: &str) -> Option<&'static str> {
    let up = icao.to_ascii_uppercase();
    AIRLINE_CODES
        .iter()
        .find(|(_, ic, _)| *ic == up)
        .map(|(ia, _, _)| *ia)
}

pub fn airline_name_for_code(code: &str) -> Option<&'static str> {
    let up = code.to_ascii_uppercase();
    AIRLINE_CODES
        .iter()
        .find(|(ia, ic, _)| *ia == up || *ic == up)
        .map(|(_, _, name)| *name)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NormalizedFlight {
    /// Display/canonical flight code (prefers IATA like `UA123`, or ICAO like `XYZ123` if unknown).
    pub flight_iata: String,
    /// ICAO callsign when known (e.g. `UAL123`), used for free `adsb.lol` lookups.
    pub flight_icao: Option<String>,
    /// Flight date `YYYY-MM-DD` (UTC).
    pub flight_date: String,
}

impl NormalizedFlight {
    pub fn key(&self) -> String {
        format!("{}:{}", self.flight_iata, self.flight_date)
    }

    pub fn flight_id(&self) -> String {
        format!("flight:{}:{}", self.flight_iata, self.flight_date)
    }

    pub fn status_stream_key(&self) -> String {
        format!("flight:{}:{}", self.flight_iata, self.flight_date)
    }

    pub fn track_stream_key(&self) -> String {
        format!("flight:{}:{}:track", self.flight_iata, self.flight_date)
    }
}

pub fn today_utc_date() -> String {
    Utc::now().format("%Y-%m-%d").to_string()
}

pub fn current_utc_month() -> String {
    Utc::now().format("%Y-%m").to_string()
}

pub fn now_epoch_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Parses a flight designator like `"UA123"`, `"UA 0123"`, `"UAL123"`, `"6E 412"`, `"B6-204"`.
pub fn parse_flight_code(raw: &str, date_opt: Option<&str>) -> Option<NormalizedFlight> {
    let cleaned: String = raw
        .trim()
        .to_ascii_uppercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect();
    if cleaned.len() < 3 || cleaned.len() > 8 {
        return None;
    }

    let flight_date = match date_opt.map(str::trim).filter(|s| !s.is_empty()) {
        Some(d) => {
            NaiveDate::parse_from_str(d, "%Y-%m-%d").ok()?;
            d.to_string()
        }
        None => today_utc_date(),
    };

    // Split carrier prefix (2 or 3 chars) from numeric suffix (1..=4 digits, optional 1 letter suffix).
    // Prefer 3-letter pure-alpha ICAO prefix when the remainder is all digits and 3 letters match a
    // known ICAO code or length > 2 digits starts at index 3.
    let bytes = cleaned.as_bytes();
    let split_3 = cleaned.len() >= 4
        && bytes[0].is_ascii_alphabetic()
        && bytes[1].is_ascii_alphabetic()
        && bytes[2].is_ascii_alphabetic()
        && bytes[3].is_ascii_digit();

    let (carrier, num_str) = if split_3 {
        (&cleaned[..3], &cleaned[3..])
    } else if cleaned.len() >= 3
        && (bytes[0].is_ascii_alphabetic() || bytes[1].is_ascii_alphabetic())
        && bytes[2].is_ascii_digit()
    {
        (&cleaned[..2], &cleaned[2..])
    } else {
        return None;
    };

    if num_str.is_empty() || num_str.len() > 5 || !num_str.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let num: u32 = num_str.parse().ok()?;
    if num == 0 {
        return None;
    }
    let norm_num = num.to_string();

    if carrier.len() == 3 {
        let icao_callsign = format!("{carrier}{norm_num}");
        if let Some(ia) = icao_to_iata(carrier) {
            Some(NormalizedFlight {
                flight_iata: format!("{ia}{norm_num}"),
                flight_icao: Some(icao_callsign),
                flight_date,
            })
        } else {
            Some(NormalizedFlight {
                flight_iata: icao_callsign.clone(),
                flight_icao: Some(icao_callsign),
                flight_date,
            })
        }
    } else {
        let iata_code = format!("{carrier}{norm_num}");
        let icao_callsign = iata_to_icao(carrier).map(|ic| format!("{ic}{norm_num}"));
        Some(NormalizedFlight {
            flight_iata: iata_code,
            flight_icao: icao_callsign,
            flight_date,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UserFlightCommand {
    Track(NormalizedFlight),
    Untrack { flight_code: String, date: Option<String> },
    List,
    Refresh { flight_code: Option<String> },
    Quota,
    Help,
}

fn looks_like_iso_date(tok: &str) -> bool {
    tok.len() == 10 && NaiveDate::parse_from_str(tok, "%Y-%m-%d").is_ok()
}

/// Parses plain-text DM input like `"UA123"`, `"track UA 123 2026-12-31"`, `"untrack UA123"`,
/// `"list"`, `"refresh"`, `"quota"`, `"help"`.
pub fn parse_user_text_command(raw: &str) -> Option<UserFlightCommand> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let tokens: Vec<&str> = trimmed.split_whitespace().collect();
    let first = tokens[0].to_ascii_lowercase();
    let cmd = first.trim_start_matches('/');

    match cmd {
        "help" | "?" | "commands" => return Some(UserFlightCommand::Help),
        "list" | "flights" | "my-flights" | "watching" | "status" if tokens.len() == 1 => {
            return Some(UserFlightCommand::List);
        }
        "quota" | "budget" | "usage" => return Some(UserFlightCommand::Quota),
        "refresh" | "poll" | "update" => {
            let flight_code = if tokens.len() >= 2 {
                let rest = tokens[1..].join("");
                parse_flight_code(&rest, None).map(|f| f.flight_iata)
            } else {
                None
            };
            return Some(UserFlightCommand::Refresh { flight_code });
        }
        "untrack" | "unfollow" | "stop" | "remove" | "rm" | "drop" => {
            let rest = &tokens[1..];
            if rest.is_empty() {
                return Some(UserFlightCommand::Help);
            }
            let (code_parts, date_opt) = if rest.len() >= 2 && looks_like_iso_date(rest[rest.len() - 1]) {
                (&rest[..rest.len() - 1], Some(rest[rest.len() - 1].to_string()))
            } else {
                (rest, None)
            };
            let joined = code_parts.join("");
            if let Some(nf) = parse_flight_code(&joined, date_opt.as_deref()) {
                return Some(UserFlightCommand::Untrack {
                    flight_code: nf.flight_iata,
                    date: date_opt,
                });
            }
            return Some(UserFlightCommand::Untrack {
                flight_code: joined.to_ascii_uppercase(),
                date: date_opt,
            });
        }
        "track" | "follow" | "watch" | "add" | "flight" => {
            let rest = &tokens[1..];
            if rest.is_empty() {
                return Some(UserFlightCommand::Help);
            }
            let (code_parts, date_opt) = if rest.len() >= 2 && looks_like_iso_date(rest[rest.len() - 1]) {
                (&rest[..rest.len() - 1], Some(rest[rest.len() - 1]))
            } else {
                (rest, None)
            };
            let joined = code_parts.join("");
            if let Some(nf) = parse_flight_code(&joined, date_opt) {
                return Some(UserFlightCommand::Track(nf));
            }
            return None;
        }
        _ => {}
    }

    // Bare flight input: `"UA123"`, `"UA 123"`, `"UA123 2026-12-31"`, `"UA 123 2026-12-31"`
    let (code_parts, date_opt) = if tokens.len() >= 2 && looks_like_iso_date(tokens[tokens.len() - 1]) {
        (&tokens[..tokens.len() - 1], Some(tokens[tokens.len() - 1]))
    } else {
        (tokens.as_slice(), None)
    };
    if code_parts.len() <= 2 {
        let joined = code_parts.join("");
        if let Some(nf) = parse_flight_code(&joined, date_opt) {
            return Some(UserFlightCommand::Track(nf));
        }
    }
    None
}

/// Parses a structured `[type FlightCommand]` association emitted by `module_flight_status_v1`.
pub fn parse_structured_command(item: &Item) -> Option<UserFlightCommand> {
    let entries = extract_assoc_entries(item)?;
    let ty = entries.get("type").and_then(item_as_str).unwrap_or_default();
    if !ty.eq_ignore_ascii_case("FlightCommand") {
        return None;
    }
    let action = entries
        .get("action")
        .and_then(item_as_str)
        .unwrap_or_default()
        .to_ascii_lowercase();
    let raw_flight = entries
        .get("flight")
        .or_else(|| entries.get("value"))
        .and_then(item_as_str)
        .unwrap_or_default();
    let raw_date = entries.get("date").and_then(item_as_str);

    match action.as_str() {
        "list" | "flights" => Some(UserFlightCommand::List),
        "quota" => Some(UserFlightCommand::Quota),
        "help" => Some(UserFlightCommand::Help),
        "refresh" => {
            let flight_code = if raw_flight.trim().is_empty() {
                None
            } else {
                parse_flight_code(&raw_flight, raw_date.as_deref()).map(|f| f.flight_iata)
            };
            Some(UserFlightCommand::Refresh { flight_code })
        }
        "untrack" | "unfollow" | "stop" => {
            let trimmed = raw_flight.trim();
            if trimmed.is_empty() {
                return Some(UserFlightCommand::Help);
            }
            let parts: Vec<&str> = trimmed.split_whitespace().collect();
            let (code_s, d_opt) = if raw_date.is_none()
                && parts.len() >= 2
                && looks_like_iso_date(parts[parts.len() - 1])
            {
                (
                    parts[..parts.len() - 1].join(""),
                    Some(parts[parts.len() - 1].to_string()),
                )
            } else {
                (trimmed.to_string(), raw_date)
            };
            let code = parse_flight_code(&code_s, d_opt.as_deref())
                .map(|f| f.flight_iata)
                .unwrap_or_else(|| code_s.to_ascii_uppercase());
            Some(UserFlightCommand::Untrack {
                flight_code: code,
                date: d_opt,
            })
        }
        "track" | "follow" => {
            let trimmed = raw_flight.trim();
            if trimmed.is_empty() {
                return Some(UserFlightCommand::Help);
            }
            let parts: Vec<&str> = trimmed.split_whitespace().collect();
            let (code_s, d_opt) = if raw_date.is_none()
                && parts.len() >= 2
                && looks_like_iso_date(parts[parts.len() - 1])
            {
                (
                    parts[..parts.len() - 1].join(""),
                    Some(parts[parts.len() - 1].to_string()),
                )
            } else {
                (trimmed.to_string(), raw_date)
            };
            parse_flight_code(&code_s, d_opt.as_deref()).map(UserFlightCommand::Track)
        }
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrackPoint {
    pub lat: f64,
    pub lon: f64,
    pub altitude_ft: Option<i64>,
    pub ground_speed_kt: Option<i64>,
    pub heading_deg: Option<f64>,
    pub vertical_rate_fpm: Option<i64>,
    pub on_ground: Option<bool>,
    pub hex: Option<String>,
    pub timestamp_ms: i64,
    pub source: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FlightSnapshot {
    pub flight_iata: String,
    pub flight_icao: Option<String>,
    pub flight_date: String,
    pub airline_name: Option<String>,
    pub aircraft_icao: Option<String>,
    pub reg_number: Option<String>,
    pub hex: Option<String>,
    pub status: String,
    pub dep_iata: Option<String>,
    pub dep_terminal: Option<String>,
    pub dep_gate: Option<String>,
    pub dep_scheduled: Option<String>,
    pub dep_estimated: Option<String>,
    pub dep_actual: Option<String>,
    pub dep_delayed_mins: Option<i64>,
    pub dep_scheduled_ts: Option<i64>,
    pub dep_estimated_ts: Option<i64>,
    #[serde(default)]
    pub dep_actual_ts: Option<i64>,
    pub arr_iata: Option<String>,
    pub arr_terminal: Option<String>,
    pub arr_gate: Option<String>,
    pub arr_baggage: Option<String>,
    pub arr_scheduled: Option<String>,
    pub arr_estimated: Option<String>,
    pub arr_actual: Option<String>,
    pub arr_delayed_mins: Option<i64>,
    pub arr_scheduled_ts: Option<i64>,
    pub arr_estimated_ts: Option<i64>,
    pub progress_pct: Option<i64>,
    pub remaining_nm: Option<i64>,
    pub eta_remaining_mins: Option<i64>,
    pub dep_lat: Option<f64>,
    pub dep_lon: Option<f64>,
    pub arr_lat: Option<f64>,
    pub arr_lon: Option<f64>,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    pub altitude_ft: Option<i64>,
    pub ground_speed_kt: Option<i64>,
    pub heading_deg: Option<f64>,
    pub vertical_rate_fpm: Option<i64>,
    pub on_ground: Option<bool>,
    #[serde(default)]
    pub position_updated_ms: Option<i64>,
    pub source: String,
    pub fetched_at_ms: i64,
}

impl FlightSnapshot {
    pub fn route_display(&self) -> String {
        match (self.dep_iata.as_deref(), self.arr_iata.as_deref()) {
            (Some(d), Some(a)) if !d.is_empty() && !a.is_empty() => format!("{d} → {a}"),
            (Some(d), _) if !d.is_empty() => format!("{d} → ?"),
            (_, Some(a)) if !a.is_empty() => format!("? → {a}"),
            _ => self.flight_date.clone(),
        }
    }

    pub fn effective_delay_mins(&self) -> Option<i64> {
        match (self.dep_delayed_mins, self.arr_delayed_mins) {
            (Some(d), Some(a)) => Some(d.max(a)),
            (Some(d), None) => Some(d),
            (None, Some(a)) => Some(a),
            (None, None) => None,
        }
    }

    pub fn to_track_point(&self) -> Option<TrackPoint> {
        let (lat, lon) = (self.lat?, self.lon?);
        if !lat.is_finite() || !lon.is_finite() || (lat.abs() < 1e-6 && lon.abs() < 1e-6) {
            return None;
        }
        Some(TrackPoint {
            lat,
            lon,
            altitude_ft: self.altitude_ft,
            ground_speed_kt: self.ground_speed_kt,
            heading_deg: self.heading_deg,
            vertical_rate_fpm: self.vertical_rate_fpm,
            on_ground: self.on_ground,
            hex: self.hex.clone(),
            timestamp_ms: self.position_updated_ms.unwrap_or(self.fetched_at_ms),
            source: self.source.clone(),
        })
    }

    pub fn status_badge(&self) -> String {
        let delay = self.effective_delay_mins().unwrap_or(0);
        match self.status.to_ascii_lowercase().as_str() {
            "cancelled" | "canceled" => "🔴 Cancelled".to_string(),
            "diverted" => "🟠 Diverted".to_string(),
            "landed" | "arrived" => "✅ Landed".to_string(),
            "en-route" | "active" | "airborne" => {
                if delay >= DELAY_ALERT_THRESHOLD_MINS {
                    format!("🔵 En Route (Delayed +{delay}m)")
                } else {
                    "🔵 En Route".to_string()
                }
            }
            "boarding" => {
                if delay >= DELAY_ALERT_THRESHOLD_MINS {
                    format!("🟡 Boarding (Delayed +{delay}m)")
                } else {
                    "🟢 Boarding".to_string()
                }
            }
            "waiting" => "⏳ Waiting for takeoff (ADS-B)".to_string(),
            "scheduled" => {
                if delay >= DELAY_ALERT_THRESHOLD_MINS {
                    format!("🟡 Delayed +{delay}m")
                } else {
                    "🟢 On Time".to_string()
                }
            }
            other if !other.is_empty() => {
                if delay >= DELAY_ALERT_THRESHOLD_MINS {
                    format!("🟡 {other} (+{delay}m)")
                } else {
                    other.to_string()
                }
            }
            _ => "⏳ Tracking".to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlightChange {
    pub kind: String,
    pub summary: String,
    pub prev_val: Option<String>,
    pub next_val: Option<String>,
    pub timestamp_ms: i64,
}

fn clean_opt(s: Option<&str>) -> Option<String> {
    s.map(str::trim)
        .filter(|v| !v.is_empty())
        .map(ToString::to_string)
}

fn parse_time_mins_diff(a: Option<&str>, b: Option<&str>, a_ts: Option<i64>, b_ts: Option<i64>) -> Option<i64> {
    if let (Some(ta), Some(tb)) = (a_ts, b_ts) {
        return Some((tb - ta) / 60);
    }
    let parse_str = |s: &str| -> Option<i64> {
        if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
            return Some(dt.timestamp());
        }
        for fmt in ["%Y-%m-%d %H:%M", "%Y-%m-%d %H:%M:%S", "%Y-%m-%dT%H:%M", "%Y-%m-%dT%H:%M:%S"] {
            if let Ok(ndt) = NaiveDateTime::parse_from_str(s.trim(), fmt) {
                return Some(ndt.and_utc().timestamp());
            }
        }
        None
    };
    let ta = parse_str(a?)?;
    let tb = parse_str(b?)?;
    Some((tb - ta) / 60)
}

fn format_terminal_short(raw: &str) -> String {
    let t = raw.trim();
    let low = t.to_ascii_lowercase();
    if let Some(rest) = low.strip_prefix("terminal") {
        let r = t[t.len() - rest.len()..].trim();
        return if r.is_empty() {
            "Term".to_string()
        } else if r.as_bytes()[0].is_ascii_digit() {
            format!("T{r}")
        } else {
            format!("Term {r}")
        };
    }
    if let Some(rest) = low.strip_prefix("term") {
        let r = t[t.len() - rest.len()..].trim();
        return if r.is_empty() {
            "Term".to_string()
        } else if r.as_bytes()[0].is_ascii_digit() {
            format!("T{r}")
        } else {
            format!("Term {r}")
        };
    }
    if t.len() >= 2
        && (t.starts_with('T') || t.starts_with('t'))
        && t.as_bytes()[1].is_ascii_digit()
    {
        return format!("T{}", &t[1..]);
    }
    if t.as_bytes().first().is_some_and(u8::is_ascii_digit) {
        format!("T{t}")
    } else {
        format!("Term {t}")
    }
}

fn format_terminal_long(raw: &str) -> String {
    let t = raw.trim();
    let low = t.to_ascii_lowercase();
    if low.starts_with("terminal") {
        t.to_string()
    } else if let Some(rest) = low.strip_prefix("term") {
        let r = t[t.len() - rest.len()..].trim();
        if r.is_empty() {
            "Terminal".to_string()
        } else {
            format!("Terminal {r}")
        }
    } else {
        format!("Terminal {t}")
    }
}

fn normalize_gate_label(raw: &str) -> String {
    let g = raw.trim();
    let low = g.to_ascii_lowercase();
    if let Some(rest) = low.strip_prefix("gate") {
        let r = g[g.len() - rest.len()..].trim();
        if !r.is_empty() {
            return r.to_string();
        }
    }
    g.to_string()
}

pub fn format_gate_term(term: Option<&str>, gate: Option<&str>) -> Option<String> {
    match (clean_opt(term), clean_opt(gate)) {
        (Some(t), Some(g)) => Some(format!(
            "{}, Gate {}",
            format_terminal_short(&t),
            normalize_gate_label(&g)
        )),
        (None, Some(g)) => Some(format!("Gate {}", normalize_gate_label(&g))),
        (Some(t), None) => Some(format_terminal_long(&t)),
        (None, None) => None,
    }
}

/// Strips redundant `YYYY-MM-DD ` date prefixes when matching `flight_date`,
/// and shortens cross-midnight `YYYY-MM-DD HH:MM` timestamps to `Jan 2 07:26`.
pub fn compact_flight_time(raw: &str, flight_date: &str) -> String {
    let s = raw.trim();
    if s.len() >= 16 {
        let bytes = s.as_bytes();
        let has_iso_prefix = bytes[4] == b'-'
            && bytes[7] == b'-'
            && (bytes[10] == b' ' || bytes[10] == b'T')
            && bytes[..4].iter().all(u8::is_ascii_digit)
            && bytes[5..7].iter().all(u8::is_ascii_digit)
            && bytes[8..10].iter().all(u8::is_ascii_digit);
        if has_iso_prefix {
            let date_part = &s[..10];
            let mut time_part = s[11..].trim();
            // Trim trailing `:SS` when formatted as `HH:MM:SS`
            if time_part.len() == 8
                && time_part.as_bytes()[2] == b':'
                && time_part.as_bytes()[5] == b':'
                && time_part.as_bytes()[6..8].iter().all(u8::is_ascii_digit)
            {
                time_part = &time_part[..5];
            }
            if date_part == flight_date {
                return time_part.to_string();
            }
            if let Ok(nd) = NaiveDate::parse_from_str(date_part, "%Y-%m-%d") {
                return format!("{} {time_part}", nd.format("%b %-d"));
            }
        }
    }
    s.to_string()
}

/// Computes meaningful human-relevant timeline changes between consecutive snapshots.
pub fn diff_snapshots(prev_opt: Option<&FlightSnapshot>, next: &FlightSnapshot) -> Vec<FlightChange> {
    let Some(prev) = prev_opt else {
        return Vec::new();
    };
    let ts = next.fetched_at_ms;
    let code = &next.flight_iata;
    let mut changes = Vec::new();

    // 1. Operational status transition (skip internal waiting -> scheduled bootstrap transition)
    let p_status = prev.status.to_ascii_lowercase();
    let n_status = next.status.to_ascii_lowercase();
    if !n_status.is_empty()
        && n_status != "unknown"
        && p_status != n_status
        && !(p_status == "waiting" && n_status == "scheduled")
    {
        let summary = match n_status.as_str() {
            "boarding" => {
                let g = format_gate_term(next.dep_terminal.as_deref(), next.dep_gate.as_deref())
                    .map(|g| format!(" at {g}"))
                    .unwrap_or_default();
                format!("✈️ {code} · 🟢 Now boarding{g}")
            }
            "en-route" | "active" | "airborne" => {
                let eta = clean_opt(next.arr_estimated.as_deref())
                    .or_else(|| clean_opt(next.arr_scheduled.as_deref()))
                    .map(|e| format!(" · ETA {}", compact_flight_time(&e, &next.flight_date)))
                    .unwrap_or_default();
                format!("✈️ {code} · 🛫 Departed ({}){eta}", next.route_display())
            }
            "landed" | "arrived" => {
                let g = format_gate_term(next.arr_terminal.as_deref(), next.arr_gate.as_deref())
                    .map(|g| format!(" · Arrival {g}"))
                    .unwrap_or_default();
                let bag = clean_opt(next.arr_baggage.as_deref())
                    .map(|b| format!(" · Baggage {b}"))
                    .unwrap_or_default();
                format!("✈️ {code} · 🛬 Landed ({}){g}{bag}", next.route_display())
            }
            "cancelled" | "canceled" => format!("✈️ {code} · 🔴 Flight CANCELLED ({})", next.route_display()),
            "diverted" => format!("✈️ {code} · 🟠 Flight DIVERTED ({})", next.route_display()),
            _ => format!("✈️ {code} · Status changed: {} → {}", prev.status, next.status),
        };
        changes.push(FlightChange {
            kind: "status_change".to_string(),
            summary,
            prev_val: Some(prev.status.clone()),
            next_val: Some(next.status.clone()),
            timestamp_ms: ts,
        });
    }

    // 2. Departure gate / terminal change
    let p_dep_gt = format_gate_term(prev.dep_terminal.as_deref(), prev.dep_gate.as_deref());
    let n_dep_gt = format_gate_term(next.dep_terminal.as_deref(), next.dep_gate.as_deref());
    if n_dep_gt.is_some() && p_dep_gt != n_dep_gt {
        let summary = match (&p_dep_gt, &n_dep_gt) {
            (Some(old), Some(new)) => format!("✈️ {code} · 🚪 Departure gate changed: {old} → {new}"),
            (None, Some(new)) => format!("✈️ {code} · 🚪 Departure gate assigned: {new}"),
            _ => unreachable!(),
        };
        changes.push(FlightChange {
            kind: "dep_gate_change".to_string(),
            summary,
            prev_val: p_dep_gt,
            next_val: n_dep_gt,
            timestamp_ms: ts,
        });
    }

    // 3. Arrival gate / terminal change
    let p_arr_gt = format_gate_term(prev.arr_terminal.as_deref(), prev.arr_gate.as_deref());
    let n_arr_gt = format_gate_term(next.arr_terminal.as_deref(), next.arr_gate.as_deref());
    if n_arr_gt.is_some() && p_arr_gt != n_arr_gt {
        let summary = match (&p_arr_gt, &n_arr_gt) {
            (Some(old), Some(new)) => format!("✈️ {code} · 🚪 Arrival gate changed: {old} → {new}"),
            (None, Some(new)) => format!("✈️ {code} · 🚪 Arrival gate assigned: {new}"),
            _ => unreachable!(),
        };
        changes.push(FlightChange {
            kind: "arr_gate_change".to_string(),
            summary,
            prev_val: p_arr_gt,
            next_val: n_arr_gt,
            timestamp_ms: ts,
        });
    }

    // 4. Baggage claim assigned / changed
    let p_bag = clean_opt(prev.arr_baggage.as_deref());
    let n_bag = clean_opt(next.arr_baggage.as_deref());
    if n_bag.is_some() && p_bag != n_bag {
        let summary = match (&p_bag, &n_bag) {
            (Some(old), Some(new)) => format!("✈️ {code} · 🧳 Baggage claim changed: {old} → {new}"),
            (None, Some(new)) => format!("✈️ {code} · 🧳 Baggage claim: {new}"),
            _ => unreachable!(),
        };
        changes.push(FlightChange {
            kind: "baggage_change".to_string(),
            summary,
            prev_val: p_bag,
            next_val: n_bag,
            timestamp_ms: ts,
        });
    }

    // 5. Delay threshold change (>= 10 min)
    let p_delay = prev.effective_delay_mins().unwrap_or(0);
    let n_delay = next.effective_delay_mins().unwrap_or(0);
    let mut emitted_delay = false;
    if (n_delay >= DELAY_ALERT_THRESHOLD_MINS && (n_delay - p_delay).abs() >= DELAY_ALERT_THRESHOLD_MINS)
        || (p_delay >= DELAY_ALERT_THRESHOLD_MINS && n_delay < DELAY_ALERT_THRESHOLD_MINS)
    {
        emitted_delay = true;
        let eta_note = clean_opt(next.arr_estimated.as_deref())
            .map(|e| format!(" · ETA {}", compact_flight_time(&e, &next.flight_date)))
            .unwrap_or_default();
        let summary = if n_delay >= DELAY_ALERT_THRESHOLD_MINS {
            format!("✈️ {code} · ⏱️ Delayed +{n_delay}m{eta_note}")
        } else {
            format!("✈️ {code} · 🟢 Back on time{eta_note}")
        };
        changes.push(FlightChange {
            kind: "delay_change".to_string(),
            summary,
            prev_val: Some(format!("{p_delay}m")),
            next_val: Some(format!("{n_delay}m")),
            timestamp_ms: ts,
        });
    }

    // 6. Arrival ETA shift (>= 10 min) if not already alerted via delay
    if !emitted_delay {
        if let Some(shift_mins) = parse_time_mins_diff(
            prev.arr_estimated.as_deref(),
            next.arr_estimated.as_deref(),
            prev.arr_estimated_ts,
            next.arr_estimated_ts,
        ) {
            if shift_mins.abs() >= ETA_SHIFT_THRESHOLD_MINS {
                let dir = if shift_mins > 0 {
                    format!("+{shift_mins}m later")
                } else {
                    format!("{}m earlier", -shift_mins)
                };
                let new_eta = next
                    .arr_estimated
                    .as_deref()
                    .map(|e| compact_flight_time(e, &next.flight_date))
                    .unwrap_or_else(|| "?".to_string());
                changes.push(FlightChange {
                    kind: "arr_eta_shift".to_string(),
                    summary: format!("✈️ {code} · 🕒 ETA updated: {new_eta} ({dir})"),
                    prev_val: prev.arr_estimated.clone(),
                    next_val: next.arr_estimated.clone(),
                    timestamp_ms: ts,
                });
            }
        }
    }

    changes
}

pub fn should_emit_track_point(prev_opt: Option<&TrackPoint>, next: &TrackPoint) -> bool {
    let Some(prev) = prev_opt else {
        return true;
    };
    let dlat = (next.lat - prev.lat).abs();
    let dlon = (next.lon - prev.lon).abs();
    // Never emit duplicate stationary coordinates (e.g. cached coastal ADS-B fix repeated
    // across AirLabs polls while the aircraft is over an oceanic radar gap).
    if dlat < 1e-5 && dlon < 1e-5 && prev.on_ground == next.on_ground {
        return false;
    }
    if dlat >= 0.005 || dlon >= 0.005 {
        return true;
    }
    if prev.on_ground != next.on_ground {
        return true;
    }
    if let (Some(pa), Some(na)) = (prev.altitude_ft, next.altitude_ft) {
        if (na - pa).abs() >= 500 {
            return true;
        }
    }
    if next.timestamp_ms.saturating_sub(prev.timestamp_ms) >= 60_000
        && next.ground_speed_kt.unwrap_or(0) > 10
    {
        return true;
    }
    false
}

/// Computes adaptive AirLabs poll interval (in seconds) to stay well within the free monthly tier.
pub fn compute_airlabs_poll_secs(
    snap: Option<&FlightSnapshot>,
    now_secs: i64,
    has_live_adsb: bool,
    quota_ratio: f64,
) -> u64 {
    let base: u64 = match snap {
        None => 300,
        Some(s) => match s.status.to_ascii_lowercase().as_str() {
            "landed" | "arrived" | "cancelled" | "canceled" => 900,
            "en-route" | "active" | "airborne" => {
                let near_arrival = s
                    .arr_estimated_ts
                    .or(s.arr_scheduled_ts)
                    .is_some_and(|arr_ts| arr_ts - now_secs <= 30 * 60);
                if near_arrival {
                    300
                } else if has_live_adsb {
                    // Cruise handoff: free ADS-B tracks position every 30s; AirLabs only checks every 30m!
                    1800
                } else {
                    900
                }
            }
            "boarding" => 180,
            _ => {
                let dep_ts = s.dep_estimated_ts.or(s.dep_scheduled_ts);
                match dep_ts {
                    Some(ts) if ts - now_secs > 24 * 3600 => 7200,
                    Some(ts) if ts - now_secs > 3 * 3600 => 1800,
                    _ => 300,
                }
            }
        },
    };
    if quota_ratio >= 0.80 {
        base.saturating_mul(2)
    } else {
        base
    }
}

// ---------------------------------------------------------------------------
// Upstream Providers (AirLabs free tier + Free ADS-B adsb.lol / OpenSky + Mock)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct AdsbObservation {
    pub hex: Option<String>,
    pub flight_icao: Option<String>,
    pub reg_number: Option<String>,
    pub aircraft_icao: Option<String>,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    pub altitude_ft: Option<i64>,
    pub ground_speed_kt: Option<i64>,
    pub heading_deg: Option<f64>,
    pub vertical_rate_fpm: Option<i64>,
    pub on_ground: Option<bool>,
    pub position_updated_ms: Option<i64>,
    pub source: String,
    pub fetched_at_ms: i64,
}

fn json_str(v: &serde_json::Value, key: &str) -> Option<String> {
    v.get(key)
        .and_then(|x| x.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
}

fn json_i64(v: &serde_json::Value, key: &str) -> Option<i64> {
    v.get(key).and_then(|x| {
        x.as_i64()
            .or_else(|| x.as_f64().map(|f| f.round() as i64))
            .or_else(|| x.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
    })
}

fn json_f64(v: &serde_json::Value, key: &str) -> Option<f64> {
    v.get(key).and_then(|x| {
        x.as_f64()
            .or_else(|| x.as_i64().map(|i| i as f64))
            .or_else(|| x.as_str().and_then(|s| s.trim().parse::<f64>().ok()))
    })
}

fn parse_airlabs_response(flight: &NormalizedFlight, body: &serde_json::Value) -> Option<FlightSnapshot> {
    let resp = body.get("response")?;
    if resp.is_null() {
        return None;
    }
    let flight_iata = json_str(resp, "flight_iata").unwrap_or_else(|| flight.flight_iata.clone());
    let flight_icao = json_str(resp, "flight_icao").or_else(|| flight.flight_icao.clone());
    let airline_name = json_str(resp, "airline_name")
        .or_else(|| json_str(resp, "airline_iata").and_then(|c| airline_name_for_code(&c).map(ToString::to_string)))
        .or_else(|| {
            let prefix = &flight_iata[..2.min(flight_iata.len())];
            airline_name_for_code(prefix).map(ToString::to_string)
        });

    let alt_m = json_f64(resp, "alt");
    let altitude_ft = alt_m.map(|m| (m * 3.28084).round() as i64);
    let speed_kmh = json_f64(resp, "speed");
    let ground_speed_kt = speed_kmh.map(|k| (k * 0.539957).round() as i64);
    let v_speed_ms = json_f64(resp, "v_speed");
    let vertical_rate_fpm = v_speed_ms.map(|ms| (ms * 196.85).round() as i64);

    let status = json_str(resp, "status")
        .unwrap_or_else(|| "scheduled".to_string())
        .to_ascii_lowercase();

    let dep_delayed = json_i64(resp, "dep_delayed").or_else(|| json_i64(resp, "delayed"));
    let arr_delayed = json_i64(resp, "arr_delayed").or_else(|| json_i64(resp, "delayed"));

    let fetched_at_ms = now_epoch_ms();
    let lat = json_f64(resp, "lat");
    let lon = json_f64(resp, "lng").or_else(|| json_f64(resp, "lon"));
    let position_updated_ms = if valid_flight_coord(lat, lon).is_some() {
        json_i64(resp, "updated")
            .filter(|&ts| ts > 1_000_000_000)
            .map(|ts| ts * 1000)
            .or(Some(fetched_at_ms))
    } else {
        None
    };

    Some(FlightSnapshot {
        flight_iata,
        flight_icao,
        flight_date: flight.flight_date.clone(),
        airline_name,
        aircraft_icao: json_str(resp, "aircraft_icao"),
        reg_number: json_str(resp, "reg_number"),
        hex: json_str(resp, "hex").map(|h| h.to_ascii_lowercase()),
        status,
        dep_iata: json_str(resp, "dep_iata"),
        dep_terminal: json_str(resp, "dep_terminal"),
        dep_gate: json_str(resp, "dep_gate"),
        dep_scheduled: json_str(resp, "dep_time").or_else(|| json_str(resp, "dep_time_utc")),
        dep_estimated: json_str(resp, "dep_estimated").or_else(|| json_str(resp, "dep_estimated_utc")),
        dep_actual: json_str(resp, "dep_actual").or_else(|| json_str(resp, "dep_actual_utc")),
        dep_delayed_mins: dep_delayed,
        dep_scheduled_ts: json_i64(resp, "dep_time_ts"),
        dep_estimated_ts: json_i64(resp, "dep_estimated_ts"),
        dep_actual_ts: json_i64(resp, "dep_actual_ts"),
        arr_iata: json_str(resp, "arr_iata"),
        arr_terminal: json_str(resp, "arr_terminal"),
        arr_gate: json_str(resp, "arr_gate"),
        arr_baggage: json_str(resp, "arr_baggage"),
        arr_scheduled: json_str(resp, "arr_time").or_else(|| json_str(resp, "arr_time_utc")),
        arr_estimated: json_str(resp, "arr_estimated").or_else(|| json_str(resp, "arr_estimated_utc")),
        arr_actual: json_str(resp, "arr_actual").or_else(|| json_str(resp, "arr_actual_utc")),
        arr_delayed_mins: arr_delayed,
        arr_scheduled_ts: json_i64(resp, "arr_time_ts"),
        arr_estimated_ts: json_i64(resp, "arr_estimated_ts"),
        progress_pct: json_i64(resp, "percent"),
        lat,
        lon,
        altitude_ft,
        ground_speed_kt,
        heading_deg: json_f64(resp, "dir"),
        vertical_rate_fpm,
        on_ground: None,
        position_updated_ms,
        source: "airlabs".to_string(),
        fetched_at_ms,
        ..Default::default()
    })
}

async fn fetch_airlabs_flight(
    client: &reqwest::Client,
    api_key: &str,
    flight: &NormalizedFlight,
) -> Result<Option<FlightSnapshot>, String> {
    let url = if flight.flight_iata.len() >= 3
        && flight.flight_iata.as_bytes()[2].is_ascii_digit()
    {
        format!(
            "https://airlabs.co/api/v9/flight?flight_iata={}&api_key={}",
            flight.flight_iata, api_key
        )
    } else {
        format!(
            "https://airlabs.co/api/v9/flight?flight_icao={}&api_key={}",
            flight.flight_icao.as_deref().unwrap_or(&flight.flight_iata),
            api_key
        )
    };
    let resp = client
        .get(&url)
        .send()
        .await
        .map_err(|e| format!("AirLabs request failed: {e}"))?;
    let status = resp.status();
    let body: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| format!("AirLabs JSON decode failed: {e}"))?;
    if !status.is_success() {
        let err_msg = body
            .get("error")
            .and_then(|e| e.get("message"))
            .and_then(|m| m.as_str())
            .unwrap_or("unknown error");
        return Err(format!("AirLabs HTTP {status}: {err_msg}"));
    }
    if let Some(err) = body.get("error") {
        let code = err.get("code").and_then(|c| c.as_str()).unwrap_or("");
        if code == "not_found" {
            return Ok(None);
        }
        let msg = err.get("message").and_then(|m| m.as_str()).unwrap_or("API error");
        return Err(format!("AirLabs error ({code}): {msg}"));
    }
    Ok(parse_airlabs_response(flight, &body))
}

fn parse_adsblol_ac(ac: &serde_json::Value) -> Option<AdsbObservation> {
    let lat = json_f64(ac, "lat");
    let lon = json_f64(ac, "lon");
    valid_flight_coord(lat, lon)?;
    let seen_pos = json_f64(ac, "seen_pos").or_else(|| json_f64(ac, "seen"));
    if seen_pos.is_some_and(|s| s > MAX_ADSB_OBSERVATION_AGE_SECS as f64) {
        return None;
    }
    let now_ms = now_epoch_ms();
    let position_updated_ms = Some(
        now_ms.saturating_sub((seen_pos.unwrap_or(0.0).max(0.0) * 1000.0).round() as i64),
    );
    let (altitude_ft, on_ground) = match ac.get("alt_baro") {
        Some(serde_json::Value::String(s)) if s.eq_ignore_ascii_case("ground") => {
            (Some(0), Some(true))
        }
        Some(v) => (
            v.as_i64().or_else(|| v.as_f64().map(|f| f.round() as i64)),
            Some(false),
        ),
        None => (json_i64(ac, "alt_geom"), None),
    };
    Some(AdsbObservation {
        hex: json_str(ac, "hex").map(|h| h.to_ascii_lowercase()),
        flight_icao: json_str(ac, "flight"),
        reg_number: json_str(ac, "r"),
        aircraft_icao: json_str(ac, "t"),
        lat,
        lon,
        altitude_ft,
        ground_speed_kt: json_i64(ac, "gs"),
        heading_deg: json_f64(ac, "track"),
        vertical_rate_fpm: json_i64(ac, "baro_rate").or_else(|| json_i64(ac, "geom_rate")),
        on_ground,
        position_updated_ms,
        source: "adsb.lol".to_string(),
        fetched_at_ms: now_ms,
    })
}

async fn fetch_adsblol_url(client: &reqwest::Client, url: &str) -> Option<AdsbObservation> {
    let resp = client.get(url).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let body: serde_json::Value = resp.json().await.ok()?;
    let ac = body.get("ac")?.as_array()?.first()?;
    parse_adsblol_ac(ac)
}

async fn fetch_adsblol(
    client: &reqwest::Client,
    hex_opt: Option<&str>,
    icao_callsign_opt: Option<&str>,
) -> Option<AdsbObservation> {
    if let Some(hex) = hex_opt.map(str::trim).filter(|s| !s.is_empty()) {
        let url = format!("https://api.adsb.lol/v2/hex/{}", hex.to_ascii_lowercase());
        if let Some(obs) = fetch_adsblol_url(client, &url).await {
            return Some(obs);
        }
    }
    if let Some(cs) = icao_callsign_opt.map(str::trim).filter(|s| !s.is_empty()) {
        let url = format!(
            "https://api.adsb.lol/v2/callsign/{}",
            cs.to_ascii_uppercase()
        );
        if let Some(obs) = fetch_adsblol_url(client, &url).await {
            return Some(obs);
        }
    }
    None
}

async fn fetch_opensky_by_hex(client: &reqwest::Client, hex: &str) -> Option<AdsbObservation> {
    let url = format!(
        "https://opensky-network.org/api/states/all?icao24={}",
        hex.trim().to_ascii_lowercase()
    );
    let resp = client.get(&url).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let body: serde_json::Value = resp.json().await.ok()?;
    let state = body.get("states")?.as_array()?.first()?.as_array()?;
    let time_pos_secs = state.get(3).and_then(|v| v.as_i64());
    let lon = state.get(5).and_then(|v| v.as_f64());
    let lat = state.get(6).and_then(|v| v.as_f64());
    valid_flight_coord(lat, lon)?;
    let now_ms = now_epoch_ms();
    let pos_ms = time_pos_secs
        .filter(|&s| s > 1_000_000_000)
        .map(|s| s * 1000)
        .unwrap_or(now_ms);
    if now_ms.saturating_sub(pos_ms) > MAX_ADSB_OBSERVATION_AGE_SECS * 1000 {
        return None;
    }
    let alt_m = state.get(7).and_then(|v| v.as_f64());
    let on_ground = state.get(8).and_then(|v| v.as_bool());
    let vel_ms = state.get(9).and_then(|v| v.as_f64());
    let heading_deg = state.get(10).and_then(|v| v.as_f64());
    let vrate_ms = state.get(11).and_then(|v| v.as_f64());
    Some(AdsbObservation {
        hex: Some(hex.trim().to_ascii_lowercase()),
        flight_icao: state
            .get(1)
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string),
        reg_number: None,
        aircraft_icao: None,
        lat,
        lon,
        altitude_ft: alt_m.map(|m| (m * 3.28084).round() as i64),
        ground_speed_kt: vel_ms.map(|v| (v * 1.94384).round() as i64),
        heading_deg,
        vertical_rate_fpm: vrate_ms.map(|v| (v * 196.85).round() as i64),
        on_ground,
        position_updated_ms: Some(pos_ms),
        source: "opensky".to_string(),
        fetched_at_ms: now_ms,
    })
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AdsbDbRoute {
    pub airline_name: Option<String>,
    pub dep_iata: Option<String>,
    pub dep_name: Option<String>,
    pub dep_city: Option<String>,
    pub dep_lat: Option<f64>,
    pub dep_lon: Option<f64>,
    pub arr_iata: Option<String>,
    pub arr_name: Option<String>,
    pub arr_city: Option<String>,
    pub arr_lat: Option<f64>,
    pub arr_lon: Option<f64>,
}

pub fn parse_adsbdb_route(body: &serde_json::Value) -> Option<AdsbDbRoute> {
    let fr = body.get("response")?.get("flightroute")?;
    if fr.is_null() {
        return None;
    }
    let airline_name = fr.get("airline").and_then(|a| json_str(a, "name"));
    let orig = fr.get("origin");
    let dest = fr.get("destination");
    let dep_iata = orig.and_then(|o| json_str(o, "iata_code").or_else(|| json_str(o, "icao_code")));
    let arr_iata = dest.and_then(|d| json_str(d, "iata_code").or_else(|| json_str(d, "icao_code")));
    if dep_iata.is_none() && arr_iata.is_none() && airline_name.is_none() {
        return None;
    }
    Some(AdsbDbRoute {
        airline_name,
        dep_iata,
        dep_name: orig.and_then(|o| json_str(o, "name")),
        dep_city: orig.and_then(|o| json_str(o, "municipality")),
        dep_lat: orig.and_then(|o| json_f64(o, "latitude")),
        dep_lon: orig.and_then(|o| json_f64(o, "longitude")),
        arr_iata,
        arr_name: dest.and_then(|d| json_str(d, "name")),
        arr_city: dest.and_then(|d| json_str(d, "municipality")),
        arr_lat: dest.and_then(|d| json_f64(d, "latitude")),
        arr_lon: dest.and_then(|d| json_f64(d, "longitude")),
    })
}

async fn fetch_adsbdb_route(
    client: &reqwest::Client,
    callsign_opt: Option<&str>,
) -> Option<AdsbDbRoute> {
    let cs = callsign_opt.map(str::trim).filter(|s| !s.is_empty())?;
    let url = format!(
        "https://api.adsbdb.com/v0/callsign/{}",
        cs.to_ascii_uppercase()
    );
    let resp = client.get(&url).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let body: serde_json::Value = resp.json().await.ok()?;
    parse_adsbdb_route(&body)
}

/// Great-circle distance in nautical miles.
pub fn haversine_nm(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    const EARTH_RADIUS_NM: f64 = 3440.065;
    let dlat = (lat2 - lat1).to_radians();
    let dlon = (lon2 - lon1).to_radians();
    let a = (dlat / 2.0).sin().powi(2)
        + lat1.to_radians().cos() * lat2.to_radians().cos() * (dlon / 2.0).sin().powi(2);
    let c = 2.0 * a.clamp(0.0, 1.0).sqrt().asin();
    EARTH_RADIUS_NM * c
}

/// Built-in coordinates for major airports so Haversine distance/progress works immediately
/// even when static `adsbdb.com` callsign history disagrees with today's flight schedule.
pub fn airport_coords(iata: &str) -> Option<(f64, f64)> {
    match iata.trim().to_ascii_uppercase().as_str() {
        "ATL" => Some((33.6367, -84.4281)),
        "RDU" => Some((35.8776, -78.7875)),
        "GRU" => Some((-23.4319, -46.4678)),
        "GIG" => Some((-22.8099, -43.2506)),
        "JFK" => Some((40.6413, -73.7781)),
        "LGA" => Some((40.7769, -73.8740)),
        "EWR" => Some((40.6895, -74.1745)),
        "BOS" => Some((42.3656, -71.0096)),
        "PHL" => Some((39.8744, -75.2424)),
        "IAD" => Some((38.9531, -77.4565)),
        "DCA" => Some((38.8512, -77.0402)),
        "BWI" => Some((39.1754, -76.6684)),
        "CLT" => Some((35.2140, -80.9431)),
        "MIA" => Some((25.7959, -80.2870)),
        "FLL" => Some((26.0726, -80.1527)),
        "MCO" => Some((28.4312, -81.3081)),
        "TPA" => Some((27.9755, -82.5332)),
        "DTW" => Some((42.2162, -83.3554)),
        "MSP" => Some((44.8848, -93.2223)),
        "ORD" => Some((41.9742, -87.9073)),
        "MDW" => Some((41.7868, -87.7522)),
        "STL" => Some((38.7487, -90.3700)),
        "BNA" => Some((36.1263, -86.6774)),
        "DFW" => Some((32.8998, -97.0403)),
        "DAL" => Some((32.8471, -96.8518)),
        "IAH" => Some((29.9902, -95.3368)),
        "HOU" => Some((29.6454, -95.2789)),
        "AUS" => Some((30.1975, -97.6664)),
        "DEN" => Some((39.8561, -104.6737)),
        "SLC" => Some((40.7884, -111.9778)),
        "PHX" => Some((33.4373, -112.0078)),
        "LAS" => Some((36.0840, -115.1537)),
        "LAX" => Some((33.9416, -118.4085)),
        "SAN" => Some((32.7338, -117.1933)),
        "SFO" => Some((37.6213, -122.3790)),
        "SJC" => Some((37.3639, -121.9289)),
        "OAK" => Some((37.7126, -122.2197)),
        "PDX" => Some((45.5898, -122.5951)),
        "SEA" => Some((47.4502, -122.3088)),
        "ANC" => Some((61.1743, -149.9962)),
        "HNL" => Some((21.3187, -157.9225)),
        "YYZ" => Some((43.6777, -79.6248)),
        "YVR" => Some((49.1967, -123.1815)),
        "YUL" => Some((45.4706, -73.7408)),
        "MEX" => Some((19.4361, -99.0719)),
        "CUN" => Some((21.0365, -86.8771)),
        "PTY" => Some((9.0714, -79.3835)),
        "BOG" => Some((4.7016, -74.1469)),
        "LIM" => Some((-12.0219, -77.1143)),
        "SCL" => Some((-33.3930, -70.7858)),
        "EZE" => Some((-34.8222, -58.5358)),
        "LHR" => Some((51.4700, -0.4543)),
        "LGW" => Some((51.1537, -0.1821)),
        "CDG" => Some((49.0097, 2.5479)),
        "AMS" => Some((52.3105, 4.7683)),
        "FRA" => Some((50.0379, 8.5622)),
        "MUC" => Some((48.3537, 11.7750)),
        "ZRH" => Some((47.4582, 8.5555)),
        "MAD" => Some((40.4983, -3.5676)),
        "BCN" => Some((41.2974, 2.0833)),
        "FCO" => Some((41.8003, 12.2389)),
        "DUB" => Some((53.4264, -6.2499)),
        "IST" => Some((41.2753, 28.7519)),
        "DXB" => Some((25.2532, 55.3657)),
        "DOH" => Some((25.2731, 51.6081)),
        "SIN" => Some((1.3644, 103.9915)),
        "HKG" => Some((22.3080, 113.9185)),
        "ICN" => Some((37.4602, 126.4407)),
        "HND" => Some((35.5494, 139.7798)),
        "NRT" => Some((35.7720, 140.3929)),
        "SYD" => Some((-33.9399, 151.1753)),
        _ => None,
    }
}

/// Applies cached `adsbdb.com` route metadata (origin/destination airports + coords) and computes
/// live Haversine remaining distance, flight progress %, and calculated ETA when airborne.
pub fn enrich_snapshot_with_route_and_eta(snap: &mut FlightSnapshot, route_opt: Option<&AdsbDbRoute>) {
    if let Some(r) = route_opt {
        if snap.airline_name.is_none() {
            snap.airline_name = r.airline_name.clone();
        }
        if snap.dep_iata.is_none() {
            snap.dep_iata = r.dep_iata.clone();
        }
        if snap.arr_iata.is_none() {
            snap.arr_iata = r.arr_iata.clone();
        }
        let dep_matches = match (snap.dep_iata.as_deref(), r.dep_iata.as_deref()) {
            (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
            (None, _) => true,
            _ => false,
        };
        if dep_matches {
            if snap.dep_lat.is_none() {
                snap.dep_lat = r.dep_lat;
                snap.dep_lon = r.dep_lon;
            }
        } else if snap.dep_lat == r.dep_lat && snap.dep_lon == r.dep_lon {
            // Clear stale coordinates copied from a mismatched historical callsign route
            snap.dep_lat = None;
            snap.dep_lon = None;
        }

        let arr_matches = match (snap.arr_iata.as_deref(), r.arr_iata.as_deref()) {
            (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
            (None, _) => true,
            _ => false,
        };
        if arr_matches {
            if snap.arr_lat.is_none() {
                snap.arr_lat = r.arr_lat;
                snap.arr_lon = r.arr_lon;
            }
        } else if snap.arr_lat == r.arr_lat && snap.arr_lon == r.arr_lon {
            snap.arr_lat = None;
            snap.arr_lon = None;
        }
    }

    if snap.dep_lat.is_none() {
        if let Some((lat, lon)) = snap.dep_iata.as_deref().and_then(airport_coords) {
            snap.dep_lat = Some(lat);
            snap.dep_lon = Some(lon);
        }
    }
    if snap.arr_lat.is_none() {
        if let Some((lat, lon)) = snap.arr_iata.as_deref().and_then(airport_coords) {
            snap.arr_lat = Some(lat);
            snap.arr_lon = Some(lon);
        }
    }

    let is_airborne = matches!(
        snap.status.to_ascii_lowercase().as_str(),
        "en-route" | "active" | "airborne"
    );
    let is_direct_adsb =
        snap.source.contains("adsb") || snap.source.contains("opensky");

    if let Some(resolved) = resolve_flight_position(snap, &[], snap.fetched_at_ms) {
        if let Some(rem_nm) = resolved.remaining_nm {
            snap.remaining_nm = Some(rem_nm);
            // Compute live ETA from ground speed when airborne and no API ETA is present
            let gs = snap.ground_speed_kt.unwrap_or(0);
            if gs >= 80 && is_airborne {
                let rem_mins = ((rem_nm as f64 / (gs as f64)) * 60.0).round().max(1.0) as i64;
                snap.eta_remaining_mins = Some(rem_mins);
                if !snap.source.starts_with("airlabs") {
                    let eta_ts = (snap.fetched_at_ms / 1000) + rem_mins * 60;
                    snap.arr_estimated_ts = Some(eta_ts);
                    let hhmm = DateTime::<Utc>::from_timestamp(eta_ts, 0)
                        .map(|dt| dt.format("%H:%M UTC").to_string())
                        .unwrap_or_default();
                    let dur = if rem_mins >= 60 {
                        format!("~{}h {:02}m", rem_mins / 60, rem_mins % 60)
                    } else {
                        format!("~{rem_mins}m")
                    };
                    if !hhmm.is_empty() {
                        snap.arr_estimated = Some(format!("{hhmm} ({dur})"));
                    }
                }
            }
        }
        if let Some(pct) = resolved.progress_pct {
            if resolved.is_estimated || snap.progress_pct.is_none() || is_direct_adsb {
                snap.progress_pct = Some(pct);
            }
        }
    }

    // Prefer scheduled/estimated arrival timestamp countdown when airborne (accounts for descent & approach)
    if is_airborne && snap.fetched_at_ms > 0 {
        let ref_secs = snap.fetched_at_ms / 1000;
        if let Some(arr_ts) = snap.arr_estimated_ts.or(snap.arr_scheduled_ts) {
            let diff_secs = arr_ts - ref_secs;
            if diff_secs > 30 && diff_secs <= 24 * 3600 {
                snap.eta_remaining_mins = Some(((diff_secs + 30) / 60).max(1));
            }
        }
    }
}

async fn fetch_free_adsb(
    client: &reqwest::Client,
    hex_opt: Option<&str>,
    icao_callsign_opt: Option<&str>,
) -> Option<AdsbObservation> {
    if let Some(obs) = fetch_adsblol(client, hex_opt, icao_callsign_opt).await {
        return Some(obs);
    }
    if let Some(hex) = hex_opt.map(str::trim).filter(|s| !s.is_empty()) {
        return fetch_opensky_by_hex(client, hex).await;
    }
    None
}

fn coords_moved(prev: Option<(f64, f64)>, next: (f64, f64), min_deg: f64) -> bool {
    match prev {
        Some((plat, plon)) => (next.0 - plat).abs() >= min_deg || (next.1 - plon).abs() >= min_deg,
        None => true,
    }
}

fn merge_adsb_into_snapshot(
    base_opt: Option<&FlightSnapshot>,
    flight: &NormalizedFlight,
    obs: &AdsbObservation,
) -> FlightSnapshot {
    let mut snap = base_opt.cloned().unwrap_or_else(|| FlightSnapshot {
        flight_iata: flight.flight_iata.clone(),
        flight_icao: flight.flight_icao.clone(),
        flight_date: flight.flight_date.clone(),
        airline_name: airline_name_for_code(&flight.flight_iata[..2.min(flight.flight_iata.len())])
            .map(ToString::to_string),
        status: "en-route".to_string(),
        ..Default::default()
    });
    if obs.hex.is_some() {
        snap.hex = obs.hex.clone();
    }
    if snap.flight_icao.is_none() && obs.flight_icao.is_some() {
        snap.flight_icao = obs.flight_icao.clone();
    }
    if snap.reg_number.is_none() && obs.reg_number.is_some() {
        snap.reg_number = obs.reg_number.clone();
    }
    // Live ADS-B transponder airframe type (e.g. B789) is more reliable than static schedule equipment
    if obs.aircraft_icao.is_some() {
        snap.aircraft_icao = obs.aircraft_icao.clone();
    }
    if let Some((nlat, nlon)) = valid_flight_coord(obs.lat, obs.lon) {
        let prev_coords = valid_flight_coord(snap.lat, snap.lon);
        let moved = coords_moved(prev_coords, (nlat, nlon), 0.001);
        snap.lat = Some(nlat);
        snap.lon = Some(nlon);
        if moved || obs.on_ground == Some(true) {
            snap.position_updated_ms = obs.position_updated_ms.or(Some(obs.fetched_at_ms));
        } else if snap.position_updated_ms.is_none() {
            snap.position_updated_ms = obs.position_updated_ms.or(Some(obs.fetched_at_ms));
        }
    }
    if obs.altitude_ft.is_some() {
        snap.altitude_ft = obs.altitude_ft;
    }
    if obs.ground_speed_kt.is_some() {
        snap.ground_speed_kt = obs.ground_speed_kt;
    }
    if obs.heading_deg.is_some() {
        snap.heading_deg = obs.heading_deg;
    }
    if obs.vertical_rate_fpm.is_some() {
        snap.vertical_rate_fpm = obs.vertical_rate_fpm;
    }
    if obs.on_ground.is_some() {
        snap.on_ground = obs.on_ground;
    }
    // Upgrade status to en-route if ADS-B proves aircraft is airborne
    if obs.on_ground == Some(false)
        && obs.altitude_ft.unwrap_or(0) > 400
        && !matches!(snap.status.as_str(), "landed" | "cancelled" | "diverted")
    {
        snap.status = "en-route".to_string();
    }
    snap.source = if snap.source.starts_with("airlabs") {
        format!("airlabs+{}", obs.source)
    } else if snap.source.is_empty() {
        obs.source.clone()
    } else {
        obs.source.clone()
    };
    snap.fetched_at_ms = obs.fetched_at_ms;
    snap
}

pub fn merge_airlabs_with_previous(
    prev: &FlightSnapshot,
    mut al_snap: FlightSnapshot,
    got_live_adsb: bool,
) -> FlightSnapshot {
    // Preserve known aircraft identity & gate assignments if omitted on an intermediate poll
    al_snap.hex = al_snap.hex.or_else(|| prev.hex.clone());
    // Prefer live ADS-B airframe type if previous snapshot had live ADS-B identity
    if (got_live_adsb || prev.source.contains("adsb")) && prev.aircraft_icao.is_some() {
        al_snap.aircraft_icao = prev.aircraft_icao.clone();
    } else {
        al_snap.aircraft_icao = al_snap.aircraft_icao.or_else(|| prev.aircraft_icao.clone());
    }
    al_snap.reg_number = al_snap.reg_number.or_else(|| prev.reg_number.clone());
    al_snap.flight_icao = al_snap.flight_icao.or_else(|| prev.flight_icao.clone());
    al_snap.dep_terminal = al_snap.dep_terminal.or_else(|| prev.dep_terminal.clone());
    al_snap.dep_gate = al_snap.dep_gate.or_else(|| prev.dep_gate.clone());
    al_snap.dep_actual_ts = al_snap.dep_actual_ts.or(prev.dep_actual_ts);
    al_snap.arr_terminal = al_snap.arr_terminal.or_else(|| prev.arr_terminal.clone());
    al_snap.arr_gate = al_snap.arr_gate.or_else(|| prev.arr_gate.clone());
    al_snap.arr_baggage = al_snap.arr_baggage.or_else(|| prev.arr_baggage.clone());
    // Do not downgrade live ADS-B airborne status back to scheduled
    if prev.status.eq_ignore_ascii_case("en-route")
        && prev.altitude_ft.unwrap_or(0) > 400
        && al_snap.status.eq_ignore_ascii_case("scheduled")
    {
        al_snap.status = "en-route".to_string();
    }

    let prev_coords = valid_flight_coord(prev.lat, prev.lon);
    let al_coords = valid_flight_coord(al_snap.lat, al_snap.lon);
    let prev_pos_ts = prev.position_updated_ms;
    let al_pos_ts = al_snap.position_updated_ms;

    let keep_prev_pos = if let Some((plat, plon)) = prev_coords {
        if got_live_adsb {
            true
        } else {
            match al_coords {
                None => true,
                Some((alat, alon)) => {
                    let al_same_as_prev = !coords_moved(Some((plat, plon)), (alat, alon), 0.005);
                    let prev_is_newer = match (prev_pos_ts, al_pos_ts) {
                        (Some(pt), Some(at)) => pt >= at,
                        _ => false,
                    };
                    al_same_as_prev || prev_is_newer
                }
            }
        }
    } else {
        false
    };

    if keep_prev_pos {
        al_snap.lat = prev.lat;
        al_snap.lon = prev.lon;
        al_snap.altitude_ft = prev.altitude_ft.or(al_snap.altitude_ft);
        al_snap.ground_speed_kt = prev.ground_speed_kt.or(al_snap.ground_speed_kt);
        al_snap.heading_deg = prev.heading_deg.or(al_snap.heading_deg);
        al_snap.vertical_rate_fpm = prev.vertical_rate_fpm.or(al_snap.vertical_rate_fpm);
        al_snap.on_ground = prev.on_ground.or(al_snap.on_ground);
        // Never bump position_updated_ms to now when reusing an unmoved/previous position!
        al_snap.position_updated_ms = match (prev_pos_ts, al_pos_ts) {
            (Some(pt), Some(at)) if !got_live_adsb => Some(pt.min(at)),
            (Some(pt), _) => Some(pt),
            (None, Some(at)) if al_coords.is_some() => Some(at),
            _ => None,
        };
        if got_live_adsb && prev.source.contains("adsb") {
            al_snap.source = prev.source.clone();
        }
    }
    al_snap
}

// ---------------------------------------------------------------------------
// Persisted Watchlist & Hard Monthly Quota State
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WatchEntry {
    pub flight: NormalizedFlight,
    pub followers: BTreeSet<String>,
    pub created_at_ms: i64,
    pub last_snapshot: Option<FlightSnapshot>,
    pub last_track_point: Option<TrackPoint>,
    #[serde(default)]
    pub track_history: Vec<TrackPoint>,
    pub track_count: u64,
    pub last_airlabs_poll_ms: i64,
    pub last_adsb_poll_ms: i64,
    pub landed_at_ms: Option<i64>,
    pub card_emitted_to: BTreeSet<String>,
    #[serde(default)]
    pub route_info: Option<AdsbDbRoute>,
    #[serde(default)]
    pub route_looked_up: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PersistedFlightsState {
    pub quota_month: String,
    pub airlabs_calls: u32,
    pub airlabs_monthly_cap: u32,
    pub watches: BTreeMap<String, WatchEntry>,
}

impl PersistedFlightsState {
    pub fn new(monthly_cap: u32) -> Self {
        Self {
            quota_month: current_utc_month(),
            airlabs_calls: 0,
            airlabs_monthly_cap: monthly_cap,
            watches: BTreeMap::new(),
        }
    }

    pub fn load_or_new(path: Option<&Path>, monthly_cap: u32) -> Self {
        let mut st = path
            .and_then(|p| fs::read_to_string(p).ok())
            .and_then(|raw| serde_json::from_str::<Self>(&raw).ok())
            .unwrap_or_else(|| Self::new(monthly_cap));
        st.airlabs_monthly_cap = monthly_cap;
        st.rollover_month_if_needed();
        for w in st.watches.values_mut() {
            if w.track_history.is_empty() {
                if let Some(ref pt) = w.last_track_point {
                    w.track_history.push(pt.clone());
                }
            }
            if let Some(ref mut snap) = w.last_snapshot {
                if snap.position_updated_ms.is_none() {
                    if let Some(rc) = valid_flight_coord(snap.lat, snap.lon) {
                        snap.position_updated_ms =
                            infer_radar_timestamp_ms(snap, &w.track_history, rc);
                    }
                }
            }
        }
        st
    }

    pub fn save(&self, path: Option<&Path>) {
        let Some(p) = path else {
            return;
        };
        if let Some(parent) = p.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let tmp = p.with_extension("json.tmp");
        if let Ok(raw) = serde_json::to_string_pretty(self) {
            if fs::write(&tmp, raw).is_ok() {
                let _ = fs::rename(&tmp, p);
            }
        }
    }

    pub fn rollover_month_if_needed(&mut self) {
        let cur = current_utc_month();
        if self.quota_month != cur {
            self.quota_month = cur;
            self.airlabs_calls = 0;
        }
    }

    pub fn can_spend_airlabs(&mut self) -> bool {
        self.rollover_month_if_needed();
        self.airlabs_calls < self.airlabs_monthly_cap
    }

    pub fn record_airlabs_call(&mut self) {
        self.rollover_month_if_needed();
        self.airlabs_calls = self.airlabs_calls.saturating_add(1);
    }

    pub fn quota_ratio(&mut self) -> f64 {
        self.rollover_month_if_needed();
        if self.airlabs_monthly_cap == 0 {
            1.0
        } else {
            (self.airlabs_calls as f64) / (self.airlabs_monthly_cap as f64)
        }
    }
}

// ---------------------------------------------------------------------------
// Item Builders (FlightState, FlightEvent, Location TrackPoint, FlightStatus Card)
// ---------------------------------------------------------------------------

fn assoc_pairs(pairs: Vec<(&str, Item)>) -> Item {
    assoc::Association::derive_iter(
        pairs
            .into_iter()
            .map(|(k, v)| (key_item_from_str(k), v)),
    )
    .fit()
}

fn format_utc_hhmm(ms: i64) -> String {
    DateTime::<Utc>::from_timestamp_millis(ms)
        .map(|dt| dt.format("%H:%M UTC").to_string())
        .unwrap_or_else(|| "now".to_string())
}

fn format_leg_line(
    flight_date: &str,
    iata: Option<&str>,
    term: Option<&str>,
    gate: Option<&str>,
    bag: Option<&str>,
    sched: Option<&str>,
    est: Option<&str>,
    actual: Option<&str>,
) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(code) = clean_opt(iata) {
        parts.push(code);
    }
    if let Some(gt) = format_gate_term(term, gate) {
        parts.push(gt);
    }
    if let Some(b) = clean_opt(bag) {
        parts.push(format!("Bag {b}"));
    }
    let sc_opt = clean_opt(sched).map(|s| compact_flight_time(&s, flight_date));
    let est_opt = clean_opt(est).map(|e| compact_flight_time(&e, flight_date));
    let act_opt = clean_opt(actual).map(|a| compact_flight_time(&a, flight_date));

    if let Some(act) = act_opt {
        parts.push(format!("Actual {act}"));
    } else if let Some(e) = est_opt {
        if sc_opt.as_deref() != Some(e.as_str()) {
            if let Some(sc) = sc_opt {
                let full_est = format!("Est {e} (Sched {sc})");
                let mut candidate = parts.clone();
                candidate.push(full_est.clone());
                if candidate.join(" · ").chars().count() <= 48 {
                    parts.push(full_est);
                } else {
                    parts.push(format!("Est {e} ({sc})"));
                }
            } else {
                parts.push(format!("Est {e}"));
            }
        } else {
            parts.push(e);
        }
    } else if let Some(sc) = sc_opt {
        parts.push(format!("Sched {sc}"));
    }
    if parts.is_empty() {
        "—".to_string()
    } else {
        parts.join(" · ")
    }
}

pub fn build_track_location_item(flight: &NormalizedFlight, pt: &TrackPoint) -> Item {
    let alt_str = pt
        .altitude_ft
        .map(|a| {
            if a >= 18_000 {
                format!("FL{:03}", a / 100)
            } else {
                format!("{a} ft")
            }
        })
        .unwrap_or_else(|| "—".to_string());
    let gs_str = pt
        .ground_speed_kt
        .map(|g| format!("{g} kt"))
        .unwrap_or_else(|| "—".to_string());
    let hdg_str = pt
        .heading_deg
        .map(|h| format!("HDG {:03.0}°", h))
        .unwrap_or_default();
    let label = if hdg_str.is_empty() {
        format!("{} · {alt_str} · {gs_str}", flight.flight_iata)
    } else {
        format!("{} · {alt_str} · {gs_str} · {hdg_str}", flight.flight_iata)
    };
    let id = format!(
        "track:{}:{}:{}",
        flight.flight_iata, flight.flight_date, pt.timestamp_ms
    );
    let mut pairs = vec![
        ("type", fit!("Location")),
        ("id", id.fit()),
        ("flight_iata", flight.flight_iata.clone().fit()),
        ("flight_date", flight.flight_date.clone().fit()),
        ("lat", Item::Float(pt.lat)),
        ("lon", Item::Float(pt.lon)),
        ("timestamp_ms", Item::Int(pt.timestamp_ms)),
        ("source", pt.source.clone().fit()),
        ("label", label.fit()),
        ("part_of", flight.flight_id().fit()),
    ];
    if let Some(ref h) = pt.hex {
        pairs.push(("hex", h.clone().fit()));
    }
    if let Some(a) = pt.altitude_ft {
        pairs.push(("altitude_ft", Item::Int(a)));
    }
    if let Some(g) = pt.ground_speed_kt {
        pairs.push(("ground_speed_kt", Item::Int(g)));
    }
    if let Some(h) = pt.heading_deg {
        pairs.push(("heading_deg", Item::Float(h)));
    }
    if let Some(vr) = pt.vertical_rate_fpm {
        pairs.push(("vertical_rate_fpm", Item::Int(vr)));
    }
    if let Some(og) = pt.on_ground {
        pairs.push(("on_ground?", og.fit()));
    }
    assoc_pairs(pairs)
}

pub fn build_flight_state_item(flight: &NormalizedFlight, snap: &FlightSnapshot, track_count: u64) -> Item {
    let mut pairs = vec![
        ("type", fit!("FlightState")),
        ("id", flight.flight_id().fit()),
        ("flight_iata", snap.flight_iata.clone().fit()),
        ("flight_date", snap.flight_date.clone().fit()),
        ("status", snap.status.clone().fit()),
        ("route", snap.route_display().fit()),
        ("track_points", Item::Int(track_count as i64)),
        ("source", snap.source.clone().fit()),
        ("updated_at_ms", Item::Int(snap.fetched_at_ms)),
    ];
    if let Some(ref v) = snap.flight_icao {
        pairs.push(("flight_icao", v.clone().fit()));
    }
    if let Some(ref v) = snap.airline_name {
        pairs.push(("airline", v.clone().fit()));
    }
    if let Some(ref v) = snap.aircraft_icao {
        pairs.push(("aircraft", v.clone().fit()));
    }
    if let Some(ref v) = snap.reg_number {
        pairs.push(("registration", v.clone().fit()));
    }
    if let Some(ref v) = snap.hex {
        pairs.push(("hex", v.clone().fit()));
    }
    if let Some(ref v) = snap.dep_iata {
        pairs.push(("dep_iata", v.clone().fit()));
    }
    if let Some(ref v) = snap.dep_terminal {
        pairs.push(("dep_terminal", v.clone().fit()));
    }
    if let Some(ref v) = snap.dep_gate {
        pairs.push(("dep_gate", v.clone().fit()));
    }
    if let Some(ref v) = snap.dep_scheduled {
        pairs.push(("dep_scheduled", v.clone().fit()));
    }
    if let Some(ref v) = snap.dep_estimated {
        pairs.push(("dep_estimated", v.clone().fit()));
    }
    if let Some(ref v) = snap.dep_actual {
        pairs.push(("dep_actual", v.clone().fit()));
    }
    if let Some(v) = snap.dep_delayed_mins {
        pairs.push(("dep_delayed_mins", Item::Int(v)));
    }
    if let Some(ref v) = snap.arr_iata {
        pairs.push(("arr_iata", v.clone().fit()));
    }
    if let Some(ref v) = snap.arr_terminal {
        pairs.push(("arr_terminal", v.clone().fit()));
    }
    if let Some(ref v) = snap.arr_gate {
        pairs.push(("arr_gate", v.clone().fit()));
    }
    if let Some(ref v) = snap.arr_baggage {
        pairs.push(("arr_baggage", v.clone().fit()));
    }
    if let Some(ref v) = snap.arr_scheduled {
        pairs.push(("arr_scheduled", v.clone().fit()));
    }
    if let Some(ref v) = snap.arr_estimated {
        pairs.push(("arr_estimated", v.clone().fit()));
    }
    if let Some(ref v) = snap.arr_actual {
        pairs.push(("arr_actual", v.clone().fit()));
    }
    if let Some(v) = snap.arr_delayed_mins {
        pairs.push(("arr_delayed_mins", Item::Int(v)));
    }
    let resolved = resolve_flight_position(snap, &[], snap.fetched_at_ms);
    if let Some(v) = resolved
        .as_ref()
        .and_then(|r| if r.is_estimated { r.progress_pct } else { snap.progress_pct.or(r.progress_pct) })
        .or(snap.progress_pct)
    {
        pairs.push(("progress_pct", Item::Int(v)));
    }
    let dep_c = valid_flight_coord(snap.dep_lat, snap.dep_lon)
        .or_else(|| snap.dep_iata.as_deref().and_then(airport_coords));
    if let Some((dlat, dlon)) = dep_c {
        pairs.push(("dep_lat", Item::Float(dlat)));
        pairs.push(("dep_lon", Item::Float(dlon)));
    }
    let arr_c = valid_flight_coord(snap.arr_lat, snap.arr_lon)
        .or_else(|| snap.arr_iata.as_deref().and_then(airport_coords));
    if let Some((alat, alon)) = arr_c {
        pairs.push(("arr_lat", Item::Float(alat)));
        pairs.push(("arr_lon", Item::Float(alon)));
    }
    if let Some(ref r) = resolved {
        pairs.push(("lat", Item::Float(r.lat)));
        pairs.push(("lon", Item::Float(r.lon)));
        if r.is_estimated {
            pairs.push(("position_estimated?", true.fit()));
        }
        if let Some(h) = r.heading_deg {
            pairs.push(("heading_deg", Item::Float(h)));
        }
    } else if let Some((lat, lon)) = valid_flight_coord(snap.lat, snap.lon) {
        pairs.push(("lat", Item::Float(lat)));
        pairs.push(("lon", Item::Float(lon)));
        if let Some(v) = snap.heading_deg {
            pairs.push(("heading_deg", Item::Float(v)));
        }
    }
    if let Some(v) = snap.altitude_ft {
        pairs.push(("altitude_ft", Item::Int(v)));
    }
    if let Some(v) = snap.ground_speed_kt {
        pairs.push(("ground_speed_kt", Item::Int(v)));
    }
    assoc_pairs(pairs)
}

pub fn build_flight_event_item(flight: &NormalizedFlight, ch: &FlightChange, idx: usize) -> Item {
    let eid = format!(
        "fevt:{}:{}:{}:{idx}",
        flight.flight_iata, flight.flight_date, ch.timestamp_ms
    );
    let mut pairs = vec![
        ("type", fit!("FlightEvent")),
        ("id", eid.fit()),
        ("flight_iata", flight.flight_iata.clone().fit()),
        ("flight_date", flight.flight_date.clone().fit()),
        ("kind", ch.kind.clone().fit()),
        ("summary", ch.summary.clone().fit()),
        ("timestamp_ms", Item::Int(ch.timestamp_ms)),
        ("part_of", flight.flight_id().fit()),
    ];
    if let Some(ref p) = ch.prev_val {
        pairs.push(("prev", p.clone().fit()));
    }
    if let Some(ref n) = ch.next_val {
        pairs.push(("next", n.clone().fit()));
    }
    assoc_pairs(pairs)
}

pub fn format_duration_hm(mins: i64) -> String {
    let m_tot = mins.max(1);
    if m_tot >= 60 {
        let h = m_tot / 60;
        let m = m_tot % 60;
        if m == 0 {
            format!("{h}h")
        } else {
            format!("{h}h {m}m")
        }
    } else {
        format!("{m_tot}m")
    }
}

pub fn nm_to_miles(nm: i64) -> i64 {
    ((nm as f64) * 1.15077945).round() as i64
}

pub fn remaining_flight_mins_at(snap: &FlightSnapshot, ref_ms: i64) -> Option<i64> {
    let status_low = snap.status.to_ascii_lowercase();
    if !matches!(status_low.as_str(), "en-route" | "active" | "airborne") {
        return None;
    }
    if ref_ms > 0 {
        let ref_secs = ref_ms / 1000;
        if let Some(arr_ts) = snap.arr_estimated_ts.or(snap.arr_scheduled_ts) {
            let diff_secs = arr_ts - ref_secs;
            if diff_secs > 30 && diff_secs <= 24 * 3600 {
                return Some(((diff_secs + 30) / 60).max(1));
            }
        }
    }
    snap.eta_remaining_mins.filter(|&m| m > 0 && m <= 24 * 60)
}

fn format_remaining_time_and_miles(
    rem_mins: Option<i64>,
    rem_nm: Option<i64>,
    approx_miles: bool,
) -> Option<String> {
    let t_opt = rem_mins.filter(|&m| m > 0).map(format_duration_hm);
    let mi_opt = rem_nm.filter(|&nm| nm > 0).map(|nm| {
        let mi = nm_to_miles(nm);
        if approx_miles {
            format!("~{mi} mi left")
        } else {
            format!("{mi} mi left")
        }
    });
    match (t_opt, mi_opt) {
        (Some(t), Some(mi)) => Some(format!("{t} · {mi}")),
        (Some(t), None) => Some(format!("{t} left")),
        (None, Some(mi)) => Some(mi),
        (None, None) => None,
    }
}

fn format_airborne_telemetry(snap: &FlightSnapshot) -> Option<String> {
    let mut parts = Vec::new();
    if let Some(alt) = snap.altitude_ft {
        if alt >= 18_000 {
            parts.push(format!("FL{:03}", alt / 100));
        } else if alt > 0 {
            parts.push(format!("{alt} ft"));
        }
    }
    if let Some(gs) = snap.ground_speed_kt {
        if gs > 0 {
            parts.push(format!("{gs} kt"));
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(" · "))
    }
}

fn valid_flight_coord(lat_opt: Option<f64>, lon_opt: Option<f64>) -> Option<(f64, f64)> {
    let (lat, lon) = (lat_opt?, lon_opt?);
    if !lat.is_finite()
        || !lon.is_finite()
        || !(-90.0..=90.0).contains(&lat)
        || !(-180.0..=180.0).contains(&lon)
        || (lat.abs() < 1e-6 && lon.abs() < 1e-6)
    {
        return None;
    }
    Some((lat.clamp(-85.05112878, 85.05112878), lon))
}

fn initial_bearing_deg(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> Option<f64> {
    if haversine_nm(lat1, lon1, lat2, lon2) < 0.5 {
        return None;
    }
    let phi1 = lat1.to_radians();
    let phi2 = lat2.to_radians();
    let dlam = (lon2 - lon1).to_radians();
    let y = dlam.sin() * phi2.cos();
    let x = phi1.cos() * phi2.sin() - phi1.sin() * phi2.cos() * dlam.cos();
    Some((y.atan2(x).to_degrees() + 360.0) % 360.0)
}

fn great_circle_interpolate(lat1: f64, lon1: f64, lat2: f64, lon2: f64, t: f64) -> (f64, f64) {
    let t = t.clamp(0.0, 1.0);
    if t <= 0.0 {
        return (lat1.clamp(-85.05112878, 85.05112878), lon1);
    }
    if t >= 1.0 {
        return (lat2.clamp(-85.05112878, 85.05112878), lon2);
    }
    let to_xyz = |la: f64, lo: f64| -> (f64, f64, f64) {
        let lar = la.to_radians();
        let lor = lo.to_radians();
        (lar.cos() * lor.cos(), lar.cos() * lor.sin(), lar.sin())
    };
    let (x1, y1, z1) = to_xyz(lat1, lon1);
    let (x2, y2, z2) = to_xyz(lat2, lon2);
    let dot = (x1 * x2 + y1 * y2 + z1 * z2).clamp(-1.0, 1.0);
    let omega = dot.acos();
    if omega < 1e-5 {
        return (
            (lat1 + t * (lat2 - lat1)).clamp(-85.05112878, 85.05112878),
            lon1 + t * (lon2 - lon1),
        );
    }
    let sin_omega = omega.sin();
    let a = ((1.0 - t) * omega).sin() / sin_omega;
    let b = (t * omega).sin() / sin_omega;
    let x = a * x1 + b * x2;
    let y = a * y1 + b * y2;
    let z = a * z1 + b * z2;
    let lat = z.atan2((x * x + y * y).sqrt()).to_degrees();
    let lon = y.atan2(x).to_degrees();
    (lat.clamp(-85.05112878, 85.05112878), lon)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ResolvedFlightPosition {
    pub lat: f64,
    pub lon: f64,
    pub heading_deg: Option<f64>,
    pub remaining_nm: Option<i64>,
    pub progress_pct: Option<i64>,
    pub is_estimated: bool,
    pub radar_ts_ms: Option<i64>,
}

fn infer_radar_timestamp_ms(
    snap: &FlightSnapshot,
    track_history: &[TrackPoint],
    radar_coords: (f64, f64),
) -> Option<i64> {
    if let Some(ts) = snap.position_updated_ms.filter(|&t| t > 0) {
        return Some(ts);
    }
    // Walk backwards through any trailing duplicate/stationary points at radar_coords
    // so legacy persisted snapshots recover the true time of the last actual movement.
    let mut cluster_start: Option<i64> = None;
    for pt in track_history.iter().rev() {
        if (pt.lat - radar_coords.0).abs() < 0.005 && (pt.lon - radar_coords.1).abs() < 0.005 {
            if pt.timestamp_ms > 0 {
                cluster_start = Some(pt.timestamp_ms);
            }
        } else {
            break;
        }
    }
    cluster_start
}

/// Resolves the best display position for a flight at `ref_ms`.
///
/// When live terrestrial ADS-B is fresh, returns the actual observed radar position.
/// When an airborne flight enters an oceanic or terrestrial radar gap (stale or missing
/// radar fix while flight progress continues advancing), projects an estimated position
/// along the great-circle route from the last real radar fix (or origin) to the destination
/// so the map, remaining miles, and progress bar stay consistent without polluting the
/// recorded ADS-B track history.
pub fn resolve_flight_position(
    snap: &FlightSnapshot,
    track_history: &[TrackPoint],
    ref_ms: i64,
) -> Option<ResolvedFlightPosition> {
    let dep_coords = valid_flight_coord(snap.dep_lat, snap.dep_lon)
        .or_else(|| snap.dep_iata.as_deref().and_then(airport_coords));
    let arr_coords = valid_flight_coord(snap.arr_lat, snap.arr_lon)
        .or_else(|| snap.arr_iata.as_deref().and_then(airport_coords));
    let radar_coords = valid_flight_coord(snap.lat, snap.lon).or_else(|| {
        track_history
            .last()
            .and_then(|p| valid_flight_coord(Some(p.lat), Some(p.lon)))
    });
    let radar_ts_ms = radar_coords.and_then(|rc| infer_radar_timestamp_ms(snap, track_history, rc));
    let radar_age_secs = match (ref_ms > 0, radar_ts_ms) {
        (true, Some(rts)) => Some(((ref_ms - rts) / 1000).max(0)),
        _ => None,
    };

    let status_low = snap.status.to_ascii_lowercase();
    let is_airborne = matches!(status_low.as_str(), "en-route" | "active" | "airborne");
    let total_nm = match (dep_coords, arr_coords) {
        (Some((dlat, dlon)), Some((alat, alon))) => {
            let d = haversine_nm(dlat, dlon, alat, alon);
            (d > 10.0).then_some(d)
        }
        _ => None,
    };
    let radar_rem_nm = match (radar_coords, arr_coords) {
        (Some((rlat, rlon)), Some((alat, alon))) => Some(haversine_nm(rlat, rlon, alat, alon)),
        _ => None,
    };
    let radar_frac = match (radar_rem_nm, total_nm) {
        (Some(rem), Some(tot)) => Some((1.0 - rem / tot).clamp(0.0, 0.99)),
        _ => None,
    };

    if !is_airborne {
        let (rlat, rlon) = radar_coords?;
        let hdg = snap
            .heading_deg
            .filter(|h| h.is_finite())
            .or_else(|| {
                track_history
                    .last()
                    .and_then(|p| p.heading_deg)
                    .filter(|h| h.is_finite())
            });
        return Some(ResolvedFlightPosition {
            lat: rlat,
            lon: rlon,
            heading_deg: hdg,
            remaining_nm: radar_rem_nm.map(|nm| nm.round() as i64),
            progress_pct: snap.progress_pct,
            is_estimated: false,
            radar_ts_ms,
        });
    }

    let is_direct_adsb = snap.source.contains("adsb") || snap.source.contains("opensky");
    let is_direct_fresh_adsb =
        is_direct_adsb && radar_coords.is_some() && radar_age_secs.is_some_and(|a| a < STALE_RADAR_SECS);
    let radar_is_time_stale =
        radar_coords.is_some() && radar_age_secs.is_some_and(|a| a >= STALE_RADAR_SECS);

    let ref_secs = ref_ms / 1000;
    let dep_ts = snap
        .dep_actual_ts
        .or(snap.dep_estimated_ts)
        .or(snap.dep_scheduled_ts);
    let arr_ts = snap.arr_estimated_ts.or(snap.arr_scheduled_ts);

    let time_frac = match (ref_ms > 0, dep_ts, arr_ts) {
        (true, Some(dts), Some(ats)) if ats > dts + 600 && ref_secs > dts => {
            Some(((ref_secs - dts) as f64 / (ats - dts) as f64).clamp(0.01, 0.98))
        }
        _ => None,
    };

    // Smoothly advance an AirLabs/schedule progress_pct when ref_ms > snap.fetched_at_ms
    // using the ratio of remaining time to arrival so delays never distort progress.
    let pct_frac = snap
        .progress_pct
        .filter(|&p| p > 0 && p < 100)
        .map(|p| {
            let base = (p as f64 / 100.0).clamp(0.01, 0.98);
            if ref_ms > snap.fetched_at_ms && snap.fetched_at_ms > 0 {
                if let Some(ats) = arr_ts {
                    let fetched_secs = snap.fetched_at_ms / 1000;
                    let rem0 = ats - fetched_secs;
                    let rem_now = ats - ref_secs;
                    if rem0 > 120 && rem_now >= 0 && rem_now < rem0 {
                        let advanced = 1.0 - (1.0 - base) * (rem_now as f64 / rem0 as f64);
                        return advanced.clamp(base, 0.98);
                    }
                }
            }
            base
        });

    let dr_frac = match (radar_is_time_stale, radar_age_secs, radar_rem_nm, total_nm) {
        (true, Some(age), Some(rrem), Some(tot)) => {
            let gs = snap.ground_speed_kt.unwrap_or(0);
            if gs >= 80 && age > 0 {
                let dr_nm = (gs as f64) * (age as f64 / 3600.0);
                let est_rem = (rrem - dr_nm).max(tot * 0.02);
                Some((1.0 - est_rem / tot).clamp(0.01, 0.98))
            } else {
                None
            }
        }
        _ => None,
    };

    let best_sched_frac = pct_frac.or(time_frac);

    // Case 1: Airborne with no radar coordinates yet -> project along dep -> arr
    if radar_coords.is_none() {
        if let (Some((dlat, dlon)), Some((alat, alon)), Some(ef)) =
            (dep_coords, arr_coords, best_sched_frac)
        {
            let (elat, elon) = great_circle_interpolate(dlat, dlon, alat, alon, ef);
            let rem_nm = haversine_nm(elat, elon, alat, alon).round() as i64;
            let hdg = initial_bearing_deg(elat, elon, alat, alon);
            return Some(ResolvedFlightPosition {
                lat: elat,
                lon: elon,
                heading_deg: hdg,
                remaining_nm: Some(rem_nm),
                progress_pct: Some((ef * 100.0).round().clamp(1.0, 98.0) as i64),
                is_estimated: true,
                radar_ts_ms: None,
            });
        }
        return None;
    }

    let (rlat, rlon) = radar_coords.unwrap();

    // Case 2 & 3: Have last radar fix, check whether it is stale or severely behind progress
    if !is_direct_fresh_adsb {
        if let (Some((alat, alon)), Some(rrem), Some(rfrac)) = (arr_coords, radar_rem_nm, radar_frac)
        {
            let est_frac_opt = if radar_is_time_stale {
                let target = best_sched_frac.or(dr_frac);
                match target {
                    Some(tf) if tf > rfrac + 0.01 => Some(tf),
                    _ => dr_frac.filter(|&df| df > rfrac + 0.01),
                }
            } else if let Some(tf) = best_sched_frac {
                let delta = tf - rfrac;
                let u = (delta / (1.0 - rfrac).max(0.05)).clamp(0.0, 0.98);
                let gap_nm = rrem * u;
                // Catch stale AirLabs/persisted coastal coordinates lagging far behind flight progress
                if delta >= 0.15 && gap_nm >= 100.0 {
                    Some(tf)
                } else {
                    None
                }
            } else {
                None
            };

            if let Some(ef) = est_frac_opt {
                let u = ((ef - rfrac) / (1.0 - rfrac).max(0.02)).clamp(0.0, 0.98);
                let (elat, elon) = great_circle_interpolate(rlat, rlon, alat, alon, u);
                let rem_nm = haversine_nm(elat, elon, alat, alon).round() as i64;
                let hdg = initial_bearing_deg(elat, elon, alat, alon);
                return Some(ResolvedFlightPosition {
                    lat: elat,
                    lon: elon,
                    heading_deg: hdg,
                    remaining_nm: Some(rem_nm),
                    progress_pct: Some((ef * 100.0).round().clamp(1.0, 98.0) as i64),
                    is_estimated: true,
                    radar_ts_ms,
                });
            }
        }
    }

    // Fresh live radar fix (or insufficient route metadata to project)
    let live_pct = radar_frac
        .map(|rf| (rf * 100.0).clamp(0.0, 100.0).round() as i64)
        .filter(|_| is_direct_adsb || snap.progress_pct.is_none())
        .or(snap.progress_pct);
    let hdg = snap
        .heading_deg
        .filter(|h| h.is_finite())
        .or_else(|| {
            track_history
                .last()
                .and_then(|p| p.heading_deg)
                .filter(|h| h.is_finite())
        })
        .or_else(|| arr_coords.and_then(|(alat, alon)| initial_bearing_deg(rlat, rlon, alat, alon)));
    Some(ResolvedFlightPosition {
        lat: rlat,
        lon: rlon,
        heading_deg: hdg,
        remaining_nm: radar_rem_nm.map(|nm| nm.round() as i64),
        progress_pct: live_pct,
        is_estimated: false,
        radar_ts_ms,
    })
}

fn great_circle_arc_points(
    lat1: f64,
    lon1: f64,
    lat2: f64,
    lon2: f64,
    steps: usize,
) -> Vec<(f64, f64)> {
    let n = steps.max(1);
    let to_xyz = |la: f64, lo: f64| -> (f64, f64, f64) {
        let lar = la.to_radians();
        let lor = lo.to_radians();
        (lar.cos() * lor.cos(), lar.cos() * lor.sin(), lar.sin())
    };
    let (x1, y1, z1) = to_xyz(lat1, lon1);
    let (x2, y2, z2) = to_xyz(lat2, lon2);
    let dot = (x1 * x2 + y1 * y2 + z1 * z2).clamp(-1.0, 1.0);
    let omega = dot.acos();
    if omega < 1e-4 {
        return vec![(lat1, lon1), (lat2, lon2)];
    }
    let sin_omega = omega.sin();
    let mut out = Vec::with_capacity(n + 1);
    for i in 0..=n {
        let t = (i as f64) / (n as f64);
        let a = ((1.0 - t) * omega).sin() / sin_omega;
        let b = (t * omega).sin() / sin_omega;
        let x = a * x1 + b * x2;
        let y = a * y1 + b * y2;
        let z = a * z1 + b * z2;
        let lat = z.atan2((x * x + y * y).sqrt()).to_degrees();
        let lon = y.atan2(x).to_degrees();
        out.push((lat.clamp(-85.05112878, 85.05112878), lon));
    }
    out
}

fn split_antimeridian_segments(points: &[(f64, f64)]) -> Vec<Vec<(f64, f64)>> {
    let mut segments: Vec<Vec<(f64, f64)>> = Vec::new();
    let mut cur: Vec<(f64, f64)> = Vec::new();
    for &(lat, lon) in points {
        if let Some(&(plat, plon)) = cur.last() {
            let dlon = lon - plon;
            if dlon.abs() > 180.0 {
                let ( unwrapped_next, border_exit, border_enter ) = if dlon > 180.0 {
                    (lon - 360.0, -180.0, 180.0)
                } else {
                    (lon + 360.0, 180.0, -180.0)
                };
                let denom = unwrapped_next - plon;
                let frac = if denom.abs() > 1e-9 {
                    ((border_exit - plon) / denom).clamp(0.0, 1.0)
                } else {
                    0.5
                };
                let cross_lat = plat + frac * (lat - plat);
                cur.push((cross_lat, border_exit));
                if cur.len() >= 2 {
                    segments.push(cur);
                }
                cur = vec![(cross_lat, border_enter), (lat, lon)];
                continue;
            }
        }
        cur.push((lat, lon));
    }
    if cur.len() >= 2 {
        segments.push(cur);
    }
    segments
}

fn push_dedup_waypoint(pts: &mut Vec<(f64, f64)>, next: (f64, f64), interpolate_long_gap: bool) {
    if let Some(&prev) = pts.last() {
        let dist = haversine_nm(prev.0, prev.1, next.0, next.1);
        if dist < 0.5 {
            return;
        }
        if interpolate_long_gap && dist > 120.0 {
            let steps = ((dist / 120.0).ceil() as usize).clamp(4, 16);
            let arc = great_circle_arc_points(prev.0, prev.1, next.0, next.1, steps);
            for pt in arc.into_iter().skip(1) {
                pts.push(pt);
            }
            return;
        }
    }
    pts.push(next);
}

fn push_track_history_bounded(history: &mut Vec<TrackPoint>, pt: TrackPoint) {
    const MAX_CARD_TRACK_POINTS: usize = 128;
    history.push(pt);
    if history.len() > MAX_CARD_TRACK_POINTS {
        // Compact earlier half by keeping every 2nd sample while preserving origin and recent tail
        let mut compacted = Vec::with_capacity(MAX_CARD_TRACK_POINTS);
        let split = history.len() / 2;
        for (idx, p) in history.iter().enumerate() {
            if idx == 0 || idx >= split || idx % 2 == 0 {
                compacted.push(p.clone());
            }
        }
        *history = compacted;
    }
}

#[allow(clippy::too_many_arguments)]
fn build_flight_map_item(
    flight: &NormalizedFlight,
    snap: &FlightSnapshot,
    track_history: &[TrackPoint],
    resolved: Option<&ResolvedFlightPosition>,
    from_line: &str,
    to_line: &str,
    description: &str,
    telemetry_opt: Option<&str>,
    rem_summary_opt: Option<&str>,
    is_landed: bool,
    is_cancelled: bool,
    is_airborne: bool,
    tile_publisher: Option<&str>,
) -> Option<Item> {
    let dep_coords = valid_flight_coord(snap.dep_lat, snap.dep_lon)
        .or_else(|| snap.dep_iata.as_deref().and_then(airport_coords));
    let arr_coords = valid_flight_coord(snap.arr_lat, snap.arr_lon)
        .or_else(|| snap.arr_iata.as_deref().and_then(airport_coords));
    let radar_coords = valid_flight_coord(snap.lat, snap.lon).or_else(|| {
        track_history
            .last()
            .and_then(|p| valid_flight_coord(Some(p.lat), Some(p.lon)))
    });
    let display_coords = resolved.map(|r| (r.lat, r.lon)).or(radar_coords);
    let is_estimated = resolved.is_some_and(|r| r.is_estimated);

    if dep_coords.is_none()
        && arr_coords.is_none()
        && display_coords.is_none()
        && track_history.is_empty()
    {
        return None;
    }

    let mut markers: Vec<Item> = Vec::new();
    let fid = flight.flight_id();

    if let Some((dlat, dlon)) = dep_coords {
        let dep_code = clean_opt(snap.dep_iata.as_deref()).unwrap_or_else(|| "DEP".to_string());
        let dep_sub = format!("Departure · {from_line}");
        let dep_md = format!(
            "# 🛫 {dep_code} · Departure\n\n\
             **Flight:** `{}` ({})\n\n\
             **Departure:** {}\n\n\
             **Coordinates:** `{dlat:.4}, {dlon:.4}`",
            snap.flight_iata, description, from_line
        );
        markers.push(assoc_pairs(vec![
            ("type", fit!("Location")),
            ("id", format!("dep:{fid}").fit()),
            ("lat", Item::Float(dlat)),
            ("lon", Item::Float(dlon)),
            ("icon", "🛫".to_string().fit()),
            ("color", "#6366F1".to_string().fit()),
            ("title", dep_code.fit()),
            ("subtitle", dep_sub.fit()),
            ("summary", dep_md.fit()),
        ]));
    }

    if let Some((alat, alon)) = arr_coords {
        let arr_code = clean_opt(snap.arr_iata.as_deref()).unwrap_or_else(|| "ARR".to_string());
        let arr_color = if is_landed { "#22C55E" } else { "#F59E0B" };
        let arr_sub = format!("Arrival · {to_line}");
        let arr_md = format!(
            "# 🛬 {arr_code} · Arrival\n\n\
             **Flight:** `{}` ({})\n\n\
             **Arrival:** {}\n\n\
             **Coordinates:** `{alat:.4}, {alon:.4}`",
            snap.flight_iata, description, to_line
        );
        markers.push(assoc_pairs(vec![
            ("type", fit!("Location")),
            ("id", format!("arr:{fid}").fit()),
            ("lat", Item::Float(alat)),
            ("lon", Item::Float(alon)),
            ("icon", "🛬".to_string().fit()),
            ("color", arr_color.to_string().fit()),
            ("title", arr_code.fit()),
            ("subtitle", arr_sub.fit()),
            ("summary", arr_md.fit()),
        ]));
    }

    if let Some((ac_lat, ac_lon)) = display_coords {
        let skip_overlap_landed = is_landed
            && arr_coords.is_some_and(|(alat, alon)| haversine_nm(ac_lat, ac_lon, alat, alon) < 5.0);
        if !skip_overlap_landed {
            let hdg = resolved
                .and_then(|r| r.heading_deg)
                .filter(|h| h.is_finite())
                .or_else(|| snap.heading_deg.filter(|h| h.is_finite()))
                .or_else(|| {
                    track_history
                        .last()
                        .and_then(|p| p.heading_deg)
                        .filter(|h| h.is_finite())
                })
                .or_else(|| {
                    arr_coords.and_then(|(alat, alon)| {
                        initial_bearing_deg(ac_lat, ac_lon, alat, alon)
                    })
                });
            let ac_sub = if is_estimated {
                match rem_summary_opt {
                    Some(r) => format!("Est. position · {r}"),
                    None => "Est. position (out of radar coverage)".to_string(),
                }
            } else {
                match (telemetry_opt, rem_summary_opt) {
                    (Some(t), Some(r)) => format!("{t} · {r}"),
                    (Some(t), None) => t.to_string(),
                    (None, Some(r)) => format!("{} · {r}", snap.status_badge()),
                    (None, None) => snap.status_badge(),
                }
            };
            let mut md_lines = vec![
                format!("# ✈️ {} · {}", snap.flight_iata, snap.route_display()),
                format!("**Status:** {}", description),
            ];
            if is_estimated {
                let radar_note = resolved
                    .and_then(|r| r.radar_ts_ms)
                    .map(|ts| format!(" (last radar fix at {})", format_utc_hhmm(ts)))
                    .unwrap_or_default();
                md_lines.push(format!(
                    "**Position:** Estimated along great-circle route — out of terrestrial ADS-B coverage{radar_note}"
                ));
            }
            if let Some(t) = telemetry_opt {
                if is_estimated {
                    md_lines.push(format!("**Last Radar Telemetry:** `{t}`"));
                } else {
                    md_lines.push(format!("**Telemetry:** `{t}`"));
                }
            }
            if let Some(r) = rem_summary_opt {
                md_lines.push(format!("**Remaining:** {r}"));
            }
            md_lines.push(format!("**From:** {from_line}"));
            md_lines.push(format!("**To:** {to_line}"));
            md_lines.push(format!("**Coordinates:** `{ac_lat:.4}, {ac_lon:.4}`"));
            let ac_color = if is_landed {
                "#22C55E"
            } else if is_estimated {
                "#38BDF8"
            } else {
                "#0EA5E9"
            };
            let mut ac_pairs = vec![
                ("type", fit!("Location")),
                ("id", format!("ac:{fid}").fit()),
                ("lat", Item::Float(ac_lat)),
                ("lon", Item::Float(ac_lon)),
                ("icon", "✈️".to_string().fit()),
                ("color", ac_color.to_string().fit()),
                ("title", snap.flight_iata.clone().fit()),
                ("subtitle", ac_sub.fit()),
                ("summary", md_lines.join("\n\n").fit()),
            ];
            if let Some(h) = hdg {
                ac_pairs.push(("heading_deg", Item::Float(h)));
            }
            markers.push(assoc_pairs(ac_pairs));
        }
    }

    let mut tracks_items: Vec<Item> = Vec::new();
    let has_departed = is_airborne
        || is_landed
        || snap.dep_actual.is_some()
        || !track_history.is_empty()
        || display_coords.is_some();

    if has_departed {
        // 1. Confirmed flown ADS-B track (strictly real radar observations)
        let mut flown_pts: Vec<(f64, f64)> = Vec::new();
        if let Some(dc) = dep_coords {
            flown_pts.push(dc);
        }
        for (idx, pt) in track_history.iter().enumerate() {
            if let Some(c) = valid_flight_coord(Some(pt.lat), Some(pt.lon)) {
                push_dedup_waypoint(&mut flown_pts, c, idx == 0);
            }
        }
        if let Some(rc) = radar_coords {
            push_dedup_waypoint(&mut flown_pts, rc, track_history.is_empty());
        }
        if is_landed {
            if let Some(ac) = arr_coords {
                push_dedup_waypoint(&mut flown_pts, ac, true);
            }
        }
        let flown_color = if is_landed { "#22C55E" } else { "#0EA5E9" };
        for (seg_idx, seg) in split_antimeridian_segments(&flown_pts).into_iter().enumerate() {
            let pt_items: Vec<Item> = seg
                .into_iter()
                .map(|(la, lo)| List::derive_iter(vec![Item::Float(la), Item::Float(lo)]).fit())
                .collect();
            tracks_items.push(assoc_pairs(vec![
                ("id", format!("flown:{fid}:{seg_idx}").fit()),
                ("color", flown_color.to_string().fit()),
                ("points", List::derive_iter(pt_items).fit()),
            ]));
        }

        // 2. Estimated oceanic / radar-gap great-circle segment from last radar fix (or origin) to estimated position
        if is_estimated {
            let est_start = radar_coords.or(dep_coords);
            if let (Some((slat, slon)), Some((elat, elon))) = (est_start, display_coords) {
                let dist = haversine_nm(slat, slon, elat, elon);
                if dist > 5.0 {
                    let steps = ((dist / 120.0).ceil() as usize).clamp(4, 16);
                    let arc = great_circle_arc_points(slat, slon, elat, elon, steps);
                    for (seg_idx, seg) in split_antimeridian_segments(&arc).into_iter().enumerate()
                    {
                        let pt_items: Vec<Item> = seg
                            .into_iter()
                            .map(|(la, lo)| {
                                List::derive_iter(vec![Item::Float(la), Item::Float(lo)]).fit()
                            })
                            .collect();
                        tracks_items.push(assoc_pairs(vec![
                            ("id", format!("est:{fid}:{seg_idx}").fit()),
                            ("color", "#60A5FA".to_string().fit()),
                            ("points", List::derive_iter(pt_items).fit()),
                        ]));
                    }
                }
            }
        }
    }

    if !is_landed && !is_cancelled {
        let plan_start = display_coords.or(dep_coords);
        if let (Some((slat, slon)), Some((alat, alon))) = (plan_start, arr_coords) {
            let dist = haversine_nm(slat, slon, alat, alon);
            if dist > 5.0 {
                let steps = ((dist / 120.0).ceil() as usize).clamp(6, 20);
                let arc = great_circle_arc_points(slat, slon, alat, alon, steps);
                for (seg_idx, seg) in split_antimeridian_segments(&arc).into_iter().enumerate() {
                    let pt_items: Vec<Item> = seg
                        .into_iter()
                        .map(|(la, lo)| {
                            List::derive_iter(vec![Item::Float(la), Item::Float(lo)]).fit()
                        })
                        .collect();
                    tracks_items.push(assoc_pairs(vec![
                        ("id", format!("route:{fid}:{seg_idx}").fit()),
                        ("color", "#94A3B8".to_string().fit()),
                        ("points", List::derive_iter(pt_items).fit()),
                    ]));
                }
            }
        }
    }

    if markers.is_empty() && tracks_items.is_empty() {
        return None;
    }

    let mut map_pairs = vec![
        ("type", fit!("Map")),
        ("id", format!("map:{fid}").fit()),
        (
            "title",
            format!("{} · {}", snap.flight_iata, snap.route_display()).fit(),
        ),
        ("items", List::derive_iter(markers).fit()),
    ];
    if !tracks_items.is_empty() {
        map_pairs.push(("tracks", List::derive_iter(tracks_items).fit()));
    }
    if let Some(tp) = tile_publisher.map(str::trim).filter(|s| !s.is_empty()) {
        map_pairs.push(("tile_publisher", tp.to_string().fit()));
    }
    Some(assoc_pairs(map_pairs))
}

pub fn build_flight_card_item(
    flight: &NormalizedFlight,
    snap: &FlightSnapshot,
    track_count: u64,
    notify: bool,
) -> Item {
    build_flight_card_item_with_track(flight, snap, &[], track_count, notify, None)
}

pub fn build_flight_card_item_with_track(
    flight: &NormalizedFlight,
    snap: &FlightSnapshot,
    track_history: &[TrackPoint],
    track_count: u64,
    notify: bool,
    tile_publisher: Option<&str>,
) -> Item {
    let title = format!("✈️ {} · {}", snap.flight_iata, snap.route_display());
    let badge = snap.status_badge();
    let status_low = snap.status.to_ascii_lowercase();
    let is_landed = matches!(status_low.as_str(), "landed" | "arrived");
    let is_cancelled = matches!(status_low.as_str(), "cancelled" | "canceled");
    let is_airborne = matches!(status_low.as_str(), "en-route" | "active" | "airborne");
    let resolved = resolve_flight_position(snap, track_history, snap.fetched_at_ms);
    let is_estimated = resolved.as_ref().is_some_and(|r| r.is_estimated);

    let mut subtitle_parts = vec![badge];
    if let Some(airline) = clean_opt(snap.airline_name.as_deref()) {
        subtitle_parts.push(airline);
    }
    if let Some(ac) = clean_opt(snap.aircraft_icao.as_deref()) {
        let ac_str = match clean_opt(snap.reg_number.as_deref()) {
            Some(r) => format!("{ac} ({r})"),
            None => ac,
        };
        subtitle_parts.push(ac_str);
    } else if snap.flight_date != today_utc_date() {
        subtitle_parts.push(snap.flight_date.clone());
    }
    let description = subtitle_parts.join(" · ");

    let from_line = format_leg_line(
        &snap.flight_date,
        snap.dep_iata.as_deref(),
        snap.dep_terminal.as_deref(),
        snap.dep_gate.as_deref(),
        None,
        snap.dep_scheduled.as_deref(),
        snap.dep_estimated.as_deref(),
        snap.dep_actual.as_deref(),
    );
    let to_line = format_leg_line(
        &snap.flight_date,
        snap.arr_iata.as_deref(),
        snap.arr_terminal.as_deref(),
        snap.arr_gate.as_deref(),
        snap.arr_baggage.as_deref(),
        snap.arr_scheduled.as_deref(),
        snap.arr_estimated.as_deref(),
        snap.arr_actual.as_deref(),
    );
    let updated = match (track_count > 0, is_estimated) {
        (true, true) => format!(
            "{} · {track_count} pts · est. pos",
            format_utc_hhmm(snap.fetched_at_ms)
        ),
        (true, false) => format!("{} · {track_count} pts", format_utc_hhmm(snap.fetched_at_ms)),
        (false, true) => format!("{} · est. pos", format_utc_hhmm(snap.fetched_at_ms)),
        (false, false) => format_utc_hhmm(snap.fetched_at_ms),
    };

    // Note: Scalar keys are intentionally chosen (`from` -> `live` -> `to` -> `updated`) so
    // alphabetical BTreeMap ordering renders legs in chronological departure -> arrival order.
    let mut pairs = vec![
        ("type", fit!("FlightStatus")),
        ("id", flight.flight_id().fit()),
        ("replace", true.fit()),
        ("replace_key", flight.flight_id().fit()),
        ("notify", notify.fit()),
        ("no_branch?", true.fit()),
        ("title", title.fit()),
        ("description", description.clone().fit()),
        ("from", from_line.clone().fit()),
        ("to", to_line.clone().fit()),
        ("updated", updated.fit()),
    ];

    let telemetry = if is_airborne {
        format_airborne_telemetry(snap)
    } else {
        None
    };
    let effective_rem_nm = if is_estimated {
        resolved.as_ref().and_then(|r| r.remaining_nm)
    } else {
        snap.remaining_nm
            .or_else(|| resolved.as_ref().and_then(|r| r.remaining_nm))
    };
    let rem_summary = if !is_landed && !is_cancelled {
        format_remaining_time_and_miles(
            remaining_flight_mins_at(snap, snap.fetched_at_ms),
            effective_rem_nm,
            is_estimated,
        )
    } else {
        None
    };
    let effective_pct = if is_estimated {
        resolved
            .as_ref()
            .and_then(|r| r.progress_pct)
            .or(snap.progress_pct)
    } else {
        snap.progress_pct
            .or_else(|| resolved.as_ref().and_then(|r| r.progress_pct))
    };
    let active_pct = effective_pct.filter(|&p| p > 0 && !is_landed && !is_cancelled);
    if let Some(map_item) = build_flight_map_item(
        flight,
        snap,
        track_history,
        resolved.as_ref(),
        &from_line,
        &to_line,
        &description,
        telemetry.as_deref(),
        rem_summary.as_deref(),
        is_landed,
        is_cancelled,
        is_airborne,
        tile_publisher,
    ) {
        pairs.push(("flight_map", map_item));
    }
    if let Some(pct) = active_pct {
        let label = if is_estimated {
            "Est. position".to_string()
        } else {
            telemetry.unwrap_or_else(|| "In Flight".to_string())
        };
        let detail = match rem_summary {
            Some(ref rem) => format!("{pct}% · {rem}"),
            None => format!("{pct}%"),
        };
        let tone = if snap.effective_delay_mins().unwrap_or(0) >= DELAY_ALERT_THRESHOLD_MINS {
            "warn"
        } else {
            "ok"
        };
        let bar = assoc_pairs(vec![
            ("type", fit!("ProgressBar")),
            ("label", label.fit()),
            ("detail", detail.fit()),
            ("value", Item::Float((pct as f64 / 100.0).clamp(0.02, 1.0))),
            ("tone", tone.to_string().fit()),
        ]);
        pairs.push(("progress", bar));
    } else if let Some(live) = telemetry {
        let live_val = match rem_summary {
            Some(ref rem) => format!("{live} · {rem}"),
            None => live,
        };
        pairs.push(("live", live_val.fit()));
    }

    assoc_pairs(pairs)
}

// ---------------------------------------------------------------------------
// Mock Script Parsing & Tracker Engine
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct FlightTrackerConfig {
    pub airlabs_api_key: Option<String>,
    pub monthly_cap: u32,
    pub state_path: Option<PathBuf>,
    pub adsb_poll_secs: u64,
    pub poll_tick_ms: u64,
    pub mock_snapshots: HashMap<String, VecDeque<FlightSnapshot>>,
    pub disable_network: bool,
    pub tile_publisher: Option<String>,
}

fn parse_mock_snapshot(flight_code: &str, item: &Item) -> Option<FlightSnapshot> {
    let e = extract_assoc_entries(item)?;
    let get_s = |k: &str| e.get(k).and_then(item_as_str);
    let get_i = |k: &str| match e.get(k) {
        Some(Item::Int(i)) => Some(*i),
        Some(Item::Float(f)) => Some(f.round() as i64),
        _ => None,
    };
    let get_f = |k: &str| match e.get(k) {
        Some(Item::Float(f)) => Some(*f),
        Some(Item::Int(i)) => Some(*i as f64),
        _ => None,
    };
    let get_b = |k: &str| e.get(k).map(axiom::is_truthy);
    let nf = parse_flight_code(
        get_s("flight_iata").as_deref().unwrap_or(flight_code),
        get_s("flight_date").as_deref(),
    )?;
    Some(FlightSnapshot {
        flight_iata: nf.flight_iata,
        flight_icao: get_s("flight_icao").or(nf.flight_icao),
        flight_date: nf.flight_date,
        airline_name: get_s("airline").or_else(|| get_s("airline_name")),
        aircraft_icao: get_s("aircraft").or_else(|| get_s("aircraft_icao")),
        reg_number: get_s("registration").or_else(|| get_s("reg_number")),
        hex: get_s("hex"),
        status: get_s("status").unwrap_or_else(|| "scheduled".to_string()),
        dep_iata: get_s("dep_iata"),
        dep_terminal: get_s("dep_terminal"),
        dep_gate: get_s("dep_gate"),
        dep_scheduled: get_s("dep_scheduled"),
        dep_estimated: get_s("dep_estimated"),
        dep_actual: get_s("dep_actual"),
        dep_delayed_mins: get_i("dep_delayed_mins"),
        dep_scheduled_ts: get_i("dep_scheduled_ts"),
        dep_estimated_ts: get_i("dep_estimated_ts"),
        arr_iata: get_s("arr_iata"),
        arr_terminal: get_s("arr_terminal"),
        arr_gate: get_s("arr_gate"),
        arr_baggage: get_s("arr_baggage"),
        arr_scheduled: get_s("arr_scheduled"),
        arr_estimated: get_s("arr_estimated"),
        arr_actual: get_s("arr_actual"),
        arr_delayed_mins: get_i("arr_delayed_mins"),
        arr_scheduled_ts: get_i("arr_scheduled_ts"),
        arr_estimated_ts: get_i("arr_estimated_ts"),
        progress_pct: get_i("progress_pct"),
        lat: get_f("lat"),
        lon: get_f("lon"),
        altitude_ft: get_i("altitude_ft"),
        ground_speed_kt: get_i("ground_speed_kt"),
        heading_deg: get_f("heading_deg"),
        vertical_rate_fpm: get_i("vertical_rate_fpm"),
        on_ground: get_b("on_ground?"),
        source: get_s("source").unwrap_or_else(|| "mock".to_string()),
        fetched_at_ms: get_i("fetched_at_ms").unwrap_or_else(now_epoch_ms),
        ..Default::default()
    })
}

pub fn parse_tracker_config(item: &Item) -> FlightTrackerConfig {
    let entries = extract_assoc_entries(item).unwrap_or_default();
    let api_key = entries
        .get("airlabs-api-key")
        .or_else(|| entries.get("airlabs_api_key"))
        .or_else(|| entries.get("api-key"))
        .and_then(item_as_str)
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            std::env::var("AIRLABS_API_KEY")
                .ok()
                .filter(|s| !s.trim().is_empty())
        });
    let monthly_cap = entries
        .get("monthly-cap")
        .or_else(|| entries.get("monthly_cap"))
        .and_then(item_as_usize)
        .map(|n| n as u32)
        .or_else(|| {
            std::env::var("FLIGHT_AIRLABS_MONTHLY_CAP")
                .ok()
                .and_then(|s| s.trim().parse::<u32>().ok())
        })
        .unwrap_or(DEFAULT_AIRLABS_MONTHLY_CAP);
    let state_path = entries
        .get("state-path")
        .or_else(|| entries.get("state_path"))
        .and_then(item_as_str)
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var("FLIGHT_STATE_PATH")
                .ok()
                .filter(|s| !s.trim().is_empty())
                .map(PathBuf::from)
        });
    let adsb_poll_secs = entries
        .get("adsb-poll-secs")
        .or_else(|| entries.get("adsb_poll_secs"))
        .and_then(item_as_usize)
        .map(|n| (n as u64).max(5))
        .unwrap_or(DEFAULT_ADSB_POLL_SECS);
    let poll_tick_ms = entries
        .get("poll-tick-ms")
        .or_else(|| entries.get("poll_tick_ms"))
        .and_then(item_as_usize)
        .map(|n| (n as u64).max(50))
        .unwrap_or(5_000);

    let mut mock_snapshots: HashMap<String, VecDeque<FlightSnapshot>> = HashMap::new();
    if let Some(mock_item) = entries
        .get("mock-script")
        .or_else(|| entries.get("mock_script"))
    {
        if let Some(mock_map) = extract_assoc_entries(mock_item) {
            for (k, v) in mock_map {
                let code = k.trim().to_ascii_uppercase();
                let mut q = VecDeque::new();
                let snap_list_opt: Option<List> = match &v {
                    Item::List(items) => Some((**items).clone()),
                    Item::Program(p) => Some(List::derive((**p).clone())),
                    _ => None,
                };
                if let Some(items) = snap_list_opt {
                    for snap_item in items.iter() {
                        if let Some(snap) = parse_mock_snapshot(&code, snap_item) {
                            q.push_back(snap);
                        }
                    }
                }
                if q.is_empty() {
                    if let Some(snap) = parse_mock_snapshot(&code, &v) {
                        q.push_back(snap);
                    }
                }
                if !q.is_empty() {
                    mock_snapshots.insert(code, q);
                }
            }
        }
    }
    let disable_network = !mock_snapshots.is_empty()
        || entries.get("offline?").is_some_and(axiom::is_truthy);
    let tile_publisher = entries
        .get("tile-publisher")
        .or_else(|| entries.get("tile_publisher"))
        .or_else(|| entries.get("map-publisher"))
        .or_else(|| entries.get("map_publisher"))
        .and_then(item_as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            std::env::var("SUBVERSE_MAP_PUBLISHER")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        });

    FlightTrackerConfig {
        airlabs_api_key: api_key,
        monthly_cap,
        state_path,
        adsb_poll_secs,
        poll_tick_ms,
        mock_snapshots,
        disable_network,
        tile_publisher,
    }
}

fn emit_reply(tx: &flume::Sender<Item>, weave_id: &str, text: String, notify: bool) {
    let ev = assoc_pairs(vec![
        ("kind", "reply".to_string().fit()),
        ("weave_id", weave_id.to_string().fit()),
        ("text", text.fit()),
        ("notify?", notify.fit()),
    ]);
    let _ = tx.send(ev);
}

fn format_help_text(has_airlabs: bool) -> String {
    let mode = if has_airlabs {
        "AirLabs (gates/ETAs/delays) + free ADS-B (live cruise track)"
    } else {
        "Free ADS-B live airborne tracking (set AIRLABS_API_KEY on server for gates & schedules)"
    };
    format!(
        "✈️ Flight Status Commands\n\
         • UA123 (or UA123 2026-12-31) — follow a flight\n\
         • untrack UA123 — stop following a flight\n\
         • list — show tracked flights & quota\n\
         • refresh [UA123] — poll immediately\n\
         • quota — check monthly free API usage\n\
         Active source: {mode}"
    )
}

fn format_list_text(st: &mut PersistedFlightsState, weave_id: &str, has_airlabs: bool) -> String {
    st.rollover_month_if_needed();
    let mine: Vec<&WatchEntry> = st
        .watches
        .values()
        .filter(|w| w.followers.contains(weave_id))
        .collect();
    let quota_line = if has_airlabs {
        format!(
            "Free AirLabs quota ({}): {}/{} calls used",
            st.quota_month, st.airlabs_calls, st.airlabs_monthly_cap
        )
    } else {
        "Source: Free ADS-B (adsb.lol / OpenSky, unlimited)".to_string()
    };
    if mine.is_empty() {
        return format!("✈️ You aren't following any flights yet. Send a flight code like UA123 to start.\n{quota_line}");
    }
    let mut lines = vec![format!("✈️ Tracking {} flight(s):", mine.len())];
    for w in mine {
        let detail = match &w.last_snapshot {
            Some(s) => {
                let ref_ms = now_epoch_ms().max(s.fetched_at_ms);
                let resolved = resolve_flight_position(s, &w.track_history, ref_ms);
                let is_est = resolved.as_ref().is_some_and(|r| r.is_estimated);
                let rem_nm = if is_est {
                    resolved.as_ref().and_then(|r| r.remaining_nm)
                } else {
                    s.remaining_nm
                        .or_else(|| resolved.as_ref().and_then(|r| r.remaining_nm))
                };
                let rem_part = format_remaining_time_and_miles(
                    remaining_flight_mins_at(s, ref_ms),
                    rem_nm,
                    is_est,
                )
                .map(|r| format!(" · {r}"))
                .unwrap_or_default();
                format!(
                    "{} ({}) — {}{rem_part} · {} track pts",
                    s.flight_iata,
                    s.route_display(),
                    s.status_badge(),
                    w.track_count
                )
            }
            None => format!("{} ({}) — waiting for data", w.flight.flight_iata, w.flight.flight_date),
        };
        lines.push(format!("• {detail}"));
    }
    lines.push(quota_line);
    lines.join("\n")
}

fn format_quota_text(st: &mut PersistedFlightsState, has_airlabs: bool) -> String {
    st.rollover_month_if_needed();
    let active_total = st.watches.len();
    if !has_airlabs {
        return format!(
            "✈️ Quota: Using free ADS-B only (adsb.lol / OpenSky, no API key configured). Active flights on server: {active_total}."
        );
    }
    let rem = st.airlabs_monthly_cap.saturating_sub(st.airlabs_calls);
    format!(
        "✈️ Free AirLabs Quota ({}): {}/{} used ({rem} remaining, hard-capped). Active flights on server: {active_total}.",
        st.quota_month, st.airlabs_calls, st.airlabs_monthly_cap
    )
}

async fn poll_watch_entry(
    client: &reqwest::Client,
    cfg: &FlightTrackerConfig,
    mock_map: &Mutex<HashMap<String, VecDeque<FlightSnapshot>>>,
    state_lock: &Mutex<PersistedFlightsState>,
    key: &str,
    force_airlabs: bool,
    event_tx: &flume::Sender<Item>,
) {
    let (watch_snap, can_airlabs, quota_ratio) = {
        let mut st = state_lock.lock().unwrap();
        let Some(w) = st.watches.get(key).cloned() else {
            return;
        };
        let can_al = cfg.airlabs_api_key.is_some() && st.can_spend_airlabs();
        let qr = st.quota_ratio();
        (w, can_al, qr)
    };

    let now_ms = now_epoch_ms();
    let now_secs = now_ms / 1000;

    // 1. Mock mode (deterministic tests)
    let next_snap_opt: Option<FlightSnapshot> = if !cfg.mock_snapshots.is_empty() {
        let mut mm = mock_map.lock().unwrap();
        let lookup_key = if mm.contains_key(&watch_snap.flight.flight_iata) {
            watch_snap.flight.flight_iata.clone()
        } else {
            watch_snap.flight.key()
        };
        mm.get_mut(&lookup_key).and_then(|q| {
            let mut s = q.pop_front()?;
            s.fetched_at_ms = now_ms;
            enrich_snapshot_with_route_and_eta(&mut s, None);
            Some(s)
        })
    } else if cfg.disable_network {
        None
    } else {
        let mut current = watch_snap.last_snapshot.clone();
        let mut updated = false;

        // 1b. Look up route metadata once via free keyless adsbdb.com (origin/destination + coords)
        let mut route_info = watch_snap.route_info.clone();
        if !watch_snap.route_looked_up {
            let cs = watch_snap
                .flight
                .flight_icao
                .as_deref()
                .unwrap_or(&watch_snap.flight.flight_iata);
            route_info = fetch_adsbdb_route(client, Some(cs)).await;
            if let Ok(mut st) = state_lock.lock() {
                if let Some(w) = st.watches.get_mut(key) {
                    w.route_info = route_info.clone();
                    w.route_looked_up = true;
                    st.save(cfg.state_path.as_deref());
                }
            }
        }

        // 2. Try free ADS-B first if airborne, near departure, hex is known, or keyless
        let adsb_due = force_airlabs
            || now_ms.saturating_sub(watch_snap.last_adsb_poll_ms)
                >= (cfg.adsb_poll_secs as i64) * 1000;
        let near_dep_or_has_hex = current.as_ref().is_some_and(|s| {
            s.hex.is_some()
                || matches!(s.status.as_str(), "en-route" | "active" | "airborne" | "boarding")
                || s.dep_estimated_ts
                    .or(s.dep_scheduled_ts)
                    .is_some_and(|dep_ts| dep_ts - now_secs <= 45 * 60)
        });
        let is_airborne_or_keyless = cfg.airlabs_api_key.is_none() || near_dep_or_has_hex;
        let mut got_live_adsb = false;
        if adsb_due && is_airborne_or_keyless {
            let hex_ref = current.as_ref().and_then(|s| s.hex.as_deref());
            let icao_ref = current
                .as_ref()
                .and_then(|s| s.flight_icao.as_deref())
                .or(watch_snap.flight.flight_icao.as_deref());
            if let Some(obs) = fetch_free_adsb(client, hex_ref, icao_ref).await {
                got_live_adsb = true;
                let was_airborne = current
                    .as_ref()
                    .is_some_and(|s| s.status.eq_ignore_ascii_case("en-route") && s.altitude_ft.unwrap_or(0) > 1500);
                let mut merged = merge_adsb_into_snapshot(
                    current.as_ref(),
                    &watch_snap.flight,
                    &obs,
                );
                enrich_snapshot_with_route_and_eta(&mut merged, route_info.as_ref());
                if was_airborne
                    && obs.on_ground == Some(true)
                    && merged.remaining_nm.is_some_and(|nm| nm < 25)
                {
                    merged.status = "landed".to_string();
                    merged.arr_actual = Some(format_utc_hhmm(now_ms));
                }
                current = Some(merged);
                updated = true;
                if let Ok(mut st) = state_lock.lock() {
                    if let Some(w) = st.watches.get_mut(key) {
                        w.last_adsb_poll_ms = now_ms;
                    }
                }
            } else if let Some(ref prev) = current {
                // Keyless landing heuristic: dropped off ADS-B for >= 10m after descending near destination
                if cfg.airlabs_api_key.is_none()
                    && prev.status.eq_ignore_ascii_case("en-route")
                    && prev.altitude_ft.unwrap_or(99_999) < 4000
                    && prev.remaining_nm.is_some_and(|nm| nm < 25)
                    && now_ms.saturating_sub(prev.position_updated_ms.unwrap_or(prev.fetched_at_ms))
                        >= 10 * 60 * 1000
                {
                    let mut landed = prev.clone();
                    landed.status = "landed".to_string();
                    landed.on_ground = Some(true);
                    landed.arr_actual = Some(format_utc_hhmm(now_ms));
                    landed.fetched_at_ms = now_ms;
                    current = Some(landed);
                    updated = true;
                }
            }
        }

        // 3. Poll AirLabs if API key configured, under hard monthly cap, and adaptive timer is due
        let airlabs_interval_ms = (compute_airlabs_poll_secs(
            current.as_ref(),
            now_secs,
            got_live_adsb,
            quota_ratio,
        ) as i64)
            * 1000;
        let airlabs_due = force_airlabs
            || watch_snap.last_airlabs_poll_ms == 0
            || now_ms.saturating_sub(watch_snap.last_airlabs_poll_ms) >= airlabs_interval_ms;

        if airlabs_due && can_airlabs {
            if let Some(ref api_key) = cfg.airlabs_api_key {
                {
                    let mut st = state_lock.lock().unwrap();
                    st.record_airlabs_call();
                    if let Some(w) = st.watches.get_mut(key) {
                        w.last_airlabs_poll_ms = now_ms;
                    }
                    st.save(cfg.state_path.as_deref());
                }
                match fetch_airlabs_flight(client, api_key, &watch_snap.flight).await {
                    Ok(Some(mut al_snap)) => {
                        if let Some(ref prev) = current {
                            al_snap = merge_airlabs_with_previous(prev, al_snap, got_live_adsb);
                        }
                        enrich_snapshot_with_route_and_eta(&mut al_snap, route_info.as_ref());
                        current = Some(al_snap);
                        updated = true;
                    }
                    Ok(None) => {}
                    Err(err) => {
                        eprintln!("[flights] AirLabs poll error for {key}: {err}");
                    }
                }
            }
        }

        // 3b. Silent oceanic / radar-gap refresh (0 API calls, 0 fake track points):
        // When airborne without live ADS-B for >= 8 min, advance the estimated map position,
        // progress bar, and countdown smoothly every 3 minutes between AirLabs polls.
        if !updated && !got_live_adsb {
            if let Some(ref prev) = current {
                let is_airborne = matches!(
                    prev.status.to_ascii_lowercase().as_str(),
                    "en-route" | "active" | "airborne"
                );
                let due_est_refresh = now_ms.saturating_sub(prev.fetched_at_ms)
                    >= OCEANIC_ESTIMATE_REFRESH_SECS * 1000;
                let within_eta_window = prev
                    .arr_estimated_ts
                    .or(prev.arr_scheduled_ts)
                    .is_none_or(|ats| now_secs <= ats + 45 * 60);
                if is_airborne && due_est_refresh && within_eta_window {
                    if let Some(res) =
                        resolve_flight_position(prev, &watch_snap.track_history, now_ms)
                    {
                        if res.is_estimated {
                            let mut refreshed = prev.clone();
                            refreshed.fetched_at_ms = now_ms;
                            if let Some(pct) = res.progress_pct {
                                refreshed.progress_pct = Some(pct);
                            }
                            if let Some(rem_nm) = res.remaining_nm {
                                refreshed.remaining_nm = Some(rem_nm);
                            }
                            if let Some(rem_m) = remaining_flight_mins_at(&refreshed, now_ms) {
                                refreshed.eta_remaining_mins = Some(rem_m);
                            }
                            current = Some(refreshed);
                            updated = true;
                        }
                    }
                }
            }
        }

        // 4. First-time keyless card: emit an immediate waiting card with adsbdb.com route info
        // so the user sees the route and track stream right away instead of silence before takeoff.
        if !updated && current.is_none() && watch_snap.last_snapshot.is_none() {
            let mut waiting = FlightSnapshot {
                flight_iata: watch_snap.flight.flight_iata.clone(),
                flight_icao: watch_snap.flight.flight_icao.clone(),
                flight_date: watch_snap.flight.flight_date.clone(),
                airline_name: airline_name_for_code(
                    &watch_snap.flight.flight_iata[..2.min(watch_snap.flight.flight_iata.len())],
                )
                .map(ToString::to_string),
                status: "waiting".to_string(),
                source: if route_info.is_some() {
                    "adsbdb+adsb.lol".to_string()
                } else {
                    "adsb.lol".to_string()
                },
                fetched_at_ms: now_ms,
                ..Default::default()
            };
            enrich_snapshot_with_route_and_eta(&mut waiting, route_info.as_ref());
            current = Some(waiting);
            updated = true;
        } else if !updated
            && force_airlabs
            && current.is_some()
            && watch_snap
                .followers
                .iter()
                .any(|f| !watch_snap.card_emitted_to.contains(f))
        {
            updated = true;
        }

        if updated {
            current
        } else {
            None
        }
    };

    let Some(next_snap) = next_snap_opt else {
        return;
    };

    // Diff, update persisted state, and emit a single clean flight_update event for kcats
    let event_item = {
        let mut st = state_lock.lock().unwrap();
        let Some(w) = st.watches.get_mut(key) else {
            return;
        };
        let changes = diff_snapshots(w.last_snapshot.as_ref(), &next_snap);
        let new_track_pt = next_snap
            .to_track_point()
            .filter(|pt| should_emit_track_point(w.last_track_point.as_ref(), pt));
        if let Some(ref pt) = new_track_pt {
            w.last_track_point = Some(pt.clone());
            push_track_history_bounded(&mut w.track_history, pt.clone());
            w.track_count = w.track_count.saturating_add(1);
        }
        if matches!(
            next_snap.status.to_ascii_lowercase().as_str(),
            "landed" | "arrived" | "cancelled" | "canceled"
        ) && w.landed_at_ms.is_none()
        {
            w.landed_at_ms = Some(now_ms);
        }
        let is_first_card = w.last_snapshot.is_none()
            || w.followers.iter().any(|f| !w.card_emitted_to.contains(f));
        for f in &w.followers {
            w.card_emitted_to.insert(f.clone());
        }
        w.last_snapshot = Some(next_snap.clone());

        let track_count = w.track_count;
        let track_hist = w.track_history.clone();
        let flight = w.flight.clone();
        let followers: Vec<Item> = w.followers.iter().map(|s| s.clone().fit()).collect();
        let active_flag = w.landed_at_ms.is_none();
        st.save(cfg.state_path.as_deref());

        let state_record = build_flight_state_item(&flight, &next_snap, track_count);
        let event_items: Vec<Item> = changes
            .iter()
            .enumerate()
            .map(|(i, c)| build_flight_event_item(&flight, c, i))
            .collect();
        let alert_texts: Vec<Item> = changes.iter().map(|c| c.summary.clone().fit()).collect();
        let track_item = new_track_pt
            .as_ref()
            .map(|pt| build_track_location_item(&flight, pt))
            .unwrap_or(Item::Nothing);
        let card_record = build_flight_card_item_with_track(
            &flight,
            &next_snap,
            &track_hist,
            track_count,
            is_first_card,
            cfg.tile_publisher.as_deref(),
        );

        assoc_pairs(vec![
            ("kind", "flight_update".to_string().fit()),
            ("flight_key", flight.key().fit()),
            ("flight_id", flight.flight_id().fit()),
            ("status_stream_key", flight.status_stream_key().fit()),
            ("track_stream_key", flight.track_stream_key().fit()),
            ("flight_iata", next_snap.flight_iata.clone().fit()),
            ("flight_date", next_snap.flight_date.clone().fit()),
            ("route", next_snap.route_display().fit()),
            (
                "airline",
                next_snap.airline_name.clone().unwrap_or_default().fit(),
            ),
            ("status", next_snap.status.clone().fit()),
            ("active?", active_flag.fit()),
            ("state_record", state_record),
            ("events", List::derive_iter(event_items).fit()),
            ("track_point", track_item),
            ("track_count", Item::Int(track_count as i64)),
            ("card_record", card_record),
            ("card_notify?", is_first_card.fit()),
            ("alert_texts", List::derive_iter(alert_texts).fit()),
            ("followers", List::derive_iter(followers).fit()),
        ])
    };

    let _ = event_tx.send(event_item);
}

fn expire_stale_watches(
    cfg: &FlightTrackerConfig,
    state_lock: &Mutex<PersistedFlightsState>,
) {
    let now_ms = now_epoch_ms();
    let mut st = state_lock.lock().unwrap();
    let before = st.watches.len();
    st.watches.retain(|_, w| {
        if w.followers.is_empty() {
            return false;
        }
        if let Some(landed_ms) = w.landed_at_ms {
            if now_ms.saturating_sub(landed_ms) > DEFAULT_LANDED_GRACE_SECS * 1000 {
                return false;
            }
        }
        if now_ms.saturating_sub(w.created_at_ms) > DEFAULT_MAX_WATCH_TTL_SECS * 1000 {
            return false;
        }
        true
    });
    if st.watches.len() != before {
        st.save(cfg.state_path.as_deref());
    }
}

fn spawn_flight_tracker_worker(cfg: FlightTrackerConfig) -> (Handoff<Item>, Handoff<Item>) {
    let (cmd_sink, cmd_rx) = Handoff::<Item>::unbounded_sink();
    let (event_tx, event_rx_pipe) = make_bounded_handoff(256);

    std::thread::Builder::new()
        .name("subverse-flight-tracker".to_string())
        .spawn(move || {
            let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            else {
                return;
            };
            rt.block_on(async move {
                let client = reqwest::Client::builder()
                    .timeout(Duration::from_secs(12))
                    .user_agent("SubverseFlightTracker/0.1")
                    .build()
                    .unwrap_or_else(|_| reqwest::Client::new());

                let state = Arc::new(Mutex::new(PersistedFlightsState::load_or_new(
                    cfg.state_path.as_deref(),
                    cfg.monthly_cap,
                )));
                // Immediately re-emit silent in-place cards from persisted snapshots on startup
                // (spending zero API quota) so existing followers get refreshed card layouts right away.
                {
                    let mut st = state.lock().unwrap();
                    let mut dirty = false;
                    let mut boot_events: Vec<Item> = Vec::new();
                    for w in st.watches.values_mut() {
                        if w.followers.is_empty() {
                            continue;
                        }
                        let route_copy = w.route_info.clone();
                        let Some(ref mut snap) = w.last_snapshot else {
                            continue;
                        };
                        let before = snap.clone();
                        enrich_snapshot_with_route_and_eta(snap, route_copy.as_ref());
                        if let Some(live_rem) =
                            remaining_flight_mins_at(snap, now_epoch_ms().max(snap.fetched_at_ms))
                        {
                            snap.eta_remaining_mins = Some(live_rem);
                        }
                        if *snap != before {
                            dirty = true;
                        }
                        let mut card_snap = snap.clone();
                        card_snap.fetched_at_ms = now_epoch_ms().max(snap.fetched_at_ms);
                        let flight = w.flight.clone();
                        let track_count = w.track_count;
                        let track_hist = w.track_history.clone();
                        let active_flag = w.landed_at_ms.is_none();
                        let followers: Vec<Item> =
                            w.followers.iter().map(|s| s.clone().fit()).collect();
                        let state_record = build_flight_state_item(&flight, snap, track_count);
                        let card_record = build_flight_card_item_with_track(
                            &flight,
                            &card_snap,
                            &track_hist,
                            track_count,
                            false,
                            cfg.tile_publisher.as_deref(),
                        );
                        boot_events.push(assoc_pairs(vec![
                            ("kind", "flight_update".to_string().fit()),
                            ("flight_key", flight.key().fit()),
                            ("flight_id", flight.flight_id().fit()),
                            ("status_stream_key", flight.status_stream_key().fit()),
                            ("track_stream_key", flight.track_stream_key().fit()),
                            ("flight_iata", snap.flight_iata.clone().fit()),
                            ("flight_date", snap.flight_date.clone().fit()),
                            ("route", snap.route_display().fit()),
                            (
                                "airline",
                                snap.airline_name.clone().unwrap_or_default().fit(),
                            ),
                            ("status", snap.status.clone().fit()),
                            ("active?", active_flag.fit()),
                            ("state_record", state_record),
                            ("events", List::derive_iter(Vec::<Item>::new()).fit()),
                            ("track_point", Item::Nothing),
                            ("track_count", Item::Int(track_count as i64)),
                            ("card_record", card_record),
                            ("card_notify?", false.fit()),
                            ("alert_texts", List::derive_iter(Vec::<Item>::new()).fit()),
                            ("followers", List::derive_iter(followers).fit()),
                        ]));
                    }
                    if dirty {
                        st.save(cfg.state_path.as_deref());
                    }
                    for ev in boot_events {
                        let _ = event_tx.send(ev);
                    }
                }
                let mock_map = Arc::new(Mutex::new(cfg.mock_snapshots.clone()));
                let mut tick = tokio::time::interval(Duration::from_millis(cfg.poll_tick_ms));
                tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

                loop {
                    tokio::select! {
                        recv_res = cmd_rx.recv_async() => {
                            let Ok(cmd_item) = recv_res else {
                                break;
                            };
                            let Some(entries) = extract_assoc_entries(&cmd_item) else {
                                continue;
                            };
                            let kind = entries.get("kind").and_then(item_as_str).unwrap_or_default();
                            if kind == "shutdown" {
                                break;
                            }
                            let weave_id = entries
                                .get("weave_id")
                                .and_then(item_as_str)
                                .unwrap_or_default();
                            if weave_id.is_empty() {
                                continue;
                            }

                            let parsed_cmd = entries
                                .get("content")
                                .and_then(parse_structured_command)
                                .or_else(|| {
                                    entries
                                        .get("text")
                                        .and_then(item_as_str)
                                        .and_then(|t| parse_user_text_command(&t))
                                });

                            let Some(user_cmd) = parsed_cmd else {
                                // Only send help if they sent text that looked like a command/question
                                if let Some(txt) = entries.get("text").and_then(item_as_str) {
                                    let t = txt.trim();
                                    if !t.is_empty() && t.len() <= 80 {
                                        emit_reply(
                                            &event_tx,
                                            &weave_id,
                                            format!(
                                                "Didn't recognize flight \"{t}\". Send a flight code like UA123 (or `help`)."
                                            ),
                                            true,
                                        );
                                    }
                                }
                                continue;
                            };

                            match user_cmd {
                                UserFlightCommand::Help => {
                                    emit_reply(
                                        &event_tx,
                                        &weave_id,
                                        format_help_text(cfg.airlabs_api_key.is_some()),
                                        true,
                                    );
                                }
                                UserFlightCommand::List => {
                                    let msg = {
                                        let mut st = state.lock().unwrap();
                                        format_list_text(&mut st, &weave_id, cfg.airlabs_api_key.is_some())
                                    };
                                    emit_reply(&event_tx, &weave_id, msg, true);
                                }
                                UserFlightCommand::Quota => {
                                    let msg = {
                                        let mut st = state.lock().unwrap();
                                        format_quota_text(&mut st, cfg.airlabs_api_key.is_some())
                                    };
                                    emit_reply(&event_tx, &weave_id, msg, true);
                                }
                                UserFlightCommand::Untrack { flight_code, date } => {
                                    let removed = {
                                        let mut st = state.lock().unwrap();
                                        let mut count = 0usize;
                                        let keys_to_check: Vec<String> = st.watches.keys().cloned().collect();
                                        for k in keys_to_check {
                                            let matches = st.watches.get(&k).is_some_and(|w| {
                                                w.flight.flight_iata.eq_ignore_ascii_case(&flight_code)
                                                    && date
                                                        .as_deref()
                                                        .is_none_or(|d| w.flight.flight_date == d)
                                            });
                                            if matches {
                                                if let Some(w) = st.watches.get_mut(&k) {
                                                    if w.followers.remove(&weave_id) {
                                                        w.card_emitted_to.remove(&weave_id);
                                                        count += 1;
                                                    }
                                                }
                                                if st.watches.get(&k).is_some_and(|w| w.followers.is_empty()) {
                                                    st.watches.remove(&k);
                                                }
                                            }
                                        }
                                        if count > 0 {
                                            st.save(cfg.state_path.as_deref());
                                        }
                                        count
                                    };
                                    let msg = if removed > 0 {
                                        format!("✈️ Stopped following {flight_code}.")
                                    } else {
                                        format!("✈️ You weren't following {flight_code}.")
                                    };
                                    emit_reply(&event_tx, &weave_id, msg, true);
                                }
                                UserFlightCommand::Refresh { flight_code } => {
                                    let keys: Vec<String> = {
                                        let st = state.lock().unwrap();
                                        st.watches
                                            .iter()
                                            .filter(|(_, w)| {
                                                w.followers.contains(&weave_id)
                                                    && flight_code.as_deref().is_none_or(|fc| {
                                                        w.flight.flight_iata.eq_ignore_ascii_case(fc)
                                                    })
                                            })
                                            .map(|(k, _)| k.clone())
                                            .collect()
                                    };
                                    if keys.is_empty() {
                                        emit_reply(
                                            &event_tx,
                                            &weave_id,
                                            "✈️ No matching tracked flights to refresh.".to_string(),
                                            true,
                                        );
                                    } else {
                                        for k in keys {
                                            poll_watch_entry(
                                                &client,
                                                &cfg,
                                                &mock_map,
                                                &state,
                                                &k,
                                                true,
                                                &event_tx,
                                            )
                                            .await;
                                        }
                                    }
                                }
                                UserFlightCommand::Track(nf) => {
                                    let key = nf.key();
                                    let already_had_snap = {
                                        let mut st = state.lock().unwrap();
                                        let entry = st.watches.entry(key.clone()).or_insert_with(|| WatchEntry {
                                            flight: nf.clone(),
                                            followers: BTreeSet::new(),
                                            created_at_ms: now_epoch_ms(),
                                            last_snapshot: None,
                                            last_track_point: None,
                                            track_history: Vec::new(),
                                            track_count: 0,
                                            last_airlabs_poll_ms: 0,
                                            last_adsb_poll_ms: 0,
                                            landed_at_ms: None,
                                            card_emitted_to: BTreeSet::new(),
                                            route_info: None,
                                            route_looked_up: false,
                                        });
                                        entry.followers.insert(weave_id.clone());
                                        let had = entry.last_snapshot.is_some();
                                        st.save(cfg.state_path.as_deref());
                                        had
                                    };
                                    if !already_had_snap {
                                        emit_reply(
                                            &event_tx,
                                            &weave_id,
                                            format!(
                                                "✈️ Following {} ({}). Fetching live status & initializing map track stream…",
                                                nf.flight_iata, nf.flight_date
                                            ),
                                            false,
                                        );
                                    }
                                    poll_watch_entry(
                                        &client,
                                        &cfg,
                                        &mock_map,
                                        &state,
                                        &key,
                                        true,
                                        &event_tx,
                                    )
                                    .await;
                                }
                            }
                        }
                        _ = tick.tick() => {
                            expire_stale_watches(&cfg, &state);
                            let keys: Vec<String> = {
                                let st = state.lock().unwrap();
                                st.watches.keys().cloned().collect()
                            };
                            for k in keys {
                                poll_watch_entry(
                                    &client,
                                    &cfg,
                                    &mock_map,
                                    &state,
                                    &k,
                                    false,
                                    &event_tx,
                                )
                                .await;
                            }
                        }
                    }
                }
            });
        })
        .ok();

    (cmd_sink, event_rx_pipe)
}

pub static AXIOM_FLIGHT_TRACKER_START: Builtin = Builtin {
    f: &axiom_flight_tracker_start,
    name: "flight-tracker-start",
};

fn axiom_flight_tracker_start(env: &mut Environment) -> StepResult {
    let Some(opts_item) = env.stack.pop_front() else {
        axiom_record_err(
            env,
            "flight-tracker-start",
            Vec::new(),
            "flight-tracker-start expects an options association (or 🔳) on ToS.",
        );
        return StepResult::Done;
    };
    let cfg = parse_tracker_config(&opts_item);
    let (cmd_sink, event_rx) = spawn_flight_tracker_worker(cfg);
    let handle = assoc_pairs(vec![
        ("cmd", Item::Handoff(Box::new(cmd_sink))),
        ("events", Item::Handoff(Box::new(event_rx))),
    ]);
    env.stack.push_front(handle);
    StepResult::Done
}

pub static AXIOM_FLIGHT_POLL_ONCE: Builtin = Builtin {
    f: &axiom_flight_poll_once,
    name: "flight-poll-once",
};

fn axiom_flight_poll_once(env: &mut Environment) -> StepResult {
    let Some(arg) = env.stack.pop_front() else {
        axiom_record_err(
            env,
            "flight-poll-once",
            Vec::new(),
            "flight-poll-once expects a flight code string (e.g. \"UA123\") or options association on ToS.",
        );
        return StepResult::Done;
    };
    let (raw_code, date_opt, api_key) = if let Some(s) = item_as_str(&arg) {
        let parts: Vec<&str> = s.split_whitespace().collect();
        let (code, date) = if parts.len() >= 2 && looks_like_iso_date(parts[parts.len() - 1]) {
            (
                parts[..parts.len() - 1].join(""),
                Some(parts[parts.len() - 1].to_string()),
            )
        } else {
            (s, None)
        };
        (
            code,
            date,
            std::env::var("AIRLABS_API_KEY")
                .ok()
                .filter(|v| !v.trim().is_empty()),
        )
    } else if let Some(e) = extract_assoc_entries(&arg) {
        let code = e
            .get("flight")
            .or_else(|| e.get("code"))
            .and_then(item_as_str)
            .unwrap_or_default();
        let date = e.get("date").and_then(item_as_str);
        let key = e
            .get("airlabs-api-key")
            .or_else(|| e.get("api-key"))
            .and_then(item_as_str)
            .or_else(|| {
                std::env::var("AIRLABS_API_KEY")
                    .ok()
                    .filter(|v| !v.trim().is_empty())
            });
        (code, date, key)
    } else {
        axiom_record_err(
            env,
            "flight-poll-once",
            vec![arg],
            "flight-poll-once expects a flight code string or association.",
        );
        return StepResult::Done;
    };

    let Some(nf) = parse_flight_code(&raw_code, date_opt.as_deref()) else {
        axiom_record_err(
            env,
            "flight-poll-once",
            vec![arg],
            &format!("Invalid flight code: '{raw_code}'"),
        );
        return StepResult::Done;
    };

    let result = std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| format!("tokio runtime error: {e}"))?;
        rt.block_on(async move {
            let client = reqwest::Client::builder()
                .timeout(Duration::from_secs(12))
                .user_agent("SubverseFlightTracker/0.1")
                .build()
                .map_err(|e| format!("http client error: {e}"))?;
            let mut snap: Option<FlightSnapshot> = None;
            let route_info = fetch_adsbdb_route(
                &client,
                Some(nf.flight_icao.as_deref().unwrap_or(&nf.flight_iata)),
            )
            .await;
            if let Some(ref key) = api_key {
                if let Ok(Some(s)) = fetch_airlabs_flight(&client, key, &nf).await {
                    snap = Some(s);
                }
            }
            let hex_ref = snap.as_ref().and_then(|s| s.hex.as_deref());
            let icao_ref = snap
                .as_ref()
                .and_then(|s| s.flight_icao.as_deref())
                .or(nf.flight_icao.as_deref());
            if let Some(obs) = fetch_free_adsb(&client, hex_ref, icao_ref).await {
                snap = Some(merge_adsb_into_snapshot(snap.as_ref(), &nf, &obs));
            }
            if snap.is_none() && route_info.is_some() {
                snap = Some(FlightSnapshot {
                    flight_iata: nf.flight_iata.clone(),
                    flight_icao: nf.flight_icao.clone(),
                    flight_date: nf.flight_date.clone(),
                    status: "waiting".to_string(),
                    source: "adsbdb+adsb.lol".to_string(),
                    fetched_at_ms: now_epoch_ms(),
                    ..Default::default()
                });
            }
            if let Some(ref mut s) = snap {
                enrich_snapshot_with_route_and_eta(s, route_info.as_ref());
            }
            Ok::<Option<(NormalizedFlight, FlightSnapshot)>, String>(snap.map(|s| (nf, s)))
        })
    })
    .join()
    .map_err(|_| "flight-poll-once thread panicked".to_string())
    .and_then(|r| r);

    match result {
        Ok(Some((nf, snap))) => {
            env.stack.push_front(build_flight_state_item(&nf, &snap, 0));
        }
        Ok(None) => {
            env.stack.push_front(Item::Nothing);
        }
        Err(msg) => {
            axiom_record_err(env, "flight-poll-once", vec![arg], &msg);
        }
    }
    StepResult::Done
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_flight_codes_and_airline_aliases() {
        let f1 = parse_flight_code("ua 0123", Some("2026-12-31")).unwrap();
        assert_eq!(f1.flight_iata, "UA123");
        assert_eq!(f1.flight_icao.as_deref(), Some("UAL123"));
        assert_eq!(f1.flight_date, "2026-12-31");
        assert_eq!(f1.status_stream_key(), "flight:UA123:2026-12-31");
        assert_eq!(f1.track_stream_key(), "flight:UA123:2026-12-31:track");

        let f2 = parse_flight_code("DAL405", Some("2026-12-31")).unwrap();
        assert_eq!(f2.flight_iata, "DL405");
        assert_eq!(f2.flight_icao.as_deref(), Some("DAL405"));

        let f3 = parse_flight_code("6E-412", Some("2026-12-31")).unwrap();
        assert_eq!(f3.flight_iata, "6E412");
        assert_eq!(f3.flight_icao.as_deref(), Some("IGO412"));

        assert!(parse_flight_code("hello world", None).is_none());
    }

    #[test]
    fn parses_plain_text_user_commands() {
        assert!(matches!(
            parse_user_text_command("UA123"),
            Some(UserFlightCommand::Track(ref f)) if f.flight_iata == "UA123"
        ));
        assert!(matches!(
            parse_user_text_command("track DL 405 2026-12-31"),
            Some(UserFlightCommand::Track(ref f)) if f.flight_iata == "DL405" && f.flight_date == "2026-12-31"
        ));
        assert!(matches!(
            parse_user_text_command("untrack UA123"),
            Some(UserFlightCommand::Untrack { ref flight_code, date: None }) if flight_code == "UA123"
        ));
        assert_eq!(parse_user_text_command("list"), Some(UserFlightCommand::List));
        assert_eq!(parse_user_text_command("quota"), Some(UserFlightCommand::Quota));
        assert_eq!(parse_user_text_command("help"), Some(UserFlightCommand::Help));
        assert_eq!(
            parse_user_text_command("refresh"),
            Some(UserFlightCommand::Refresh { flight_code: None })
        );
    }

    #[test]
    fn diffs_only_meaningful_changes_and_filters_noise() {
        let base = FlightSnapshot {
            flight_iata: "UA123".to_string(),
            flight_date: "2026-12-31".to_string(),
            status: "scheduled".to_string(),
            dep_iata: Some("SFO".to_string()),
            arr_iata: Some("JFK".to_string()),
            dep_terminal: Some("3".to_string()),
            dep_gate: Some("A12".to_string()),
            arr_estimated: Some("2026-12-31 22:10".to_string()),
            dep_delayed_mins: Some(0),
            fetched_at_ms: 1000,
            ..Default::default()
        };

        // 2-minute ETA jitter should produce ZERO timeline alerts
        let mut jitter = base.clone();
        jitter.arr_estimated = Some("2026-12-31 22:12".to_string());
        jitter.dep_delayed_mins = Some(2);
        jitter.fetched_at_ms = 2000;
        assert!(diff_snapshots(Some(&base), &jitter).is_empty());

        // Gate change + 25m delay should emit two crisp alerts
        let mut delayed = base.clone();
        delayed.dep_gate = Some("B14".to_string());
        delayed.dep_delayed_mins = Some(25);
        delayed.arr_estimated = Some("2026-12-31 22:35".to_string());
        delayed.fetched_at_ms = 3000;
        let changes = diff_snapshots(Some(&base), &delayed);
        assert_eq!(changes.len(), 2);
        assert_eq!(changes[0].kind, "dep_gate_change");
        assert!(changes[0].summary.contains("A12") && changes[0].summary.contains("B14"));
        assert_eq!(changes[1].kind, "delay_change");
        assert!(changes[1].summary.contains("+25m"));

        // Takeoff + landing transitions
        let mut airborne = delayed.clone();
        airborne.status = "en-route".to_string();
        airborne.fetched_at_ms = 4000;
        let c_dep = diff_snapshots(Some(&delayed), &airborne);
        assert_eq!(c_dep.len(), 1);
        assert_eq!(c_dep[0].kind, "status_change");
        assert!(c_dep[0].summary.contains("Departed"));

        let mut landed = airborne.clone();
        landed.status = "landed".to_string();
        landed.arr_gate = Some("A7".to_string());
        landed.arr_baggage = Some("4".to_string());
        landed.fetched_at_ms = 5000;
        let c_land = diff_snapshots(Some(&airborne), &landed);
        assert!(c_land.iter().any(|c| c.kind == "status_change" && c.summary.contains("Landed")));
        assert!(c_land.iter().any(|c| c.kind == "arr_gate_change"));
        assert!(c_land.iter().any(|c| c.kind == "baggage_change"));
    }

    #[test]
    fn track_point_deduplication_and_quota_guard() {
        let p1 = TrackPoint {
            lat: 37.6188,
            lon: -122.3754,
            altitude_ft: Some(12000),
            ground_speed_kt: Some(320),
            heading_deg: Some(85.0),
            vertical_rate_fpm: Some(1800),
            on_ground: Some(false),
            hex: Some("a1b2c3".to_string()),
            timestamp_ms: 10_000,
            source: "adsb.lol".to_string(),
        };
        assert!(should_emit_track_point(None, &p1));

        // Tiny move 5 seconds later -> skip
        let mut p_tiny = p1.clone();
        p_tiny.lat += 0.0005;
        p_tiny.timestamp_ms += 5_000;
        assert!(!should_emit_track_point(Some(&p1), &p_tiny));

        // Real move -> emit
        let mut p_moved = p1.clone();
        p_moved.lon += 0.05;
        p_moved.altitude_ft = Some(35000);
        p_moved.timestamp_ms += 30_000;
        assert!(should_emit_track_point(Some(&p1), &p_moved));

        // Quota guard persists and enforces hard cap
        let mut st = PersistedFlightsState::new(2);
        assert!(st.can_spend_airlabs());
        st.record_airlabs_call();
        assert!(st.can_spend_airlabs());
        st.record_airlabs_call();
        assert!(!st.can_spend_airlabs());
        assert_eq!(st.airlabs_calls, 2);
    }

    #[test]
    fn adaptive_polling_stretches_quota_during_adsb_cruise() {
        let now = 1_800_000_000i64;
        let en_route = FlightSnapshot {
            status: "en-route".to_string(),
            arr_estimated_ts: Some(now + 3 * 3600),
            ..Default::default()
        };
        // With live free ADS-B, AirLabs cruise interval is 30m (1800s); at >=80% quota, 60m (3600s)
        assert_eq!(compute_airlabs_poll_secs(Some(&en_route), now, true, 0.2), 1800);
        assert_eq!(compute_airlabs_poll_secs(Some(&en_route), now, true, 0.85), 3600);
        // Near landing (<30m to ETA), tightens to 5m (300s) to catch arrival gate & landing
        let near_arr = FlightSnapshot {
            status: "en-route".to_string(),
            arr_estimated_ts: Some(now + 15 * 60),
            ..Default::default()
        };
        assert_eq!(compute_airlabs_poll_secs(Some(&near_arr), now, true, 0.2), 300);
    }

    #[test]
    fn adsbdb_route_parsing_and_haversine_live_eta() {
        let sample: serde_json::Value = serde_json::json!({
            "response": {
                "flightroute": {
                    "callsign": "DAL104",
                    "callsign_iata": "DL104",
                    "airline": { "name": "Delta Air Lines", "iata": "DL", "icao": "DAL" },
                    "origin": { "iata_code": "GRU", "municipality": "São Paulo", "latitude": -23.43194, "longitude": -46.46778 },
                    "destination": { "iata_code": "ATL", "municipality": "Atlanta", "latitude": 33.6367, "longitude": -84.4281 }
                }
            }
        });
        let route = parse_adsbdb_route(&sample).expect("parse adsbdb route");
        assert_eq!(route.airline_name.as_deref(), Some("Delta Air Lines"));
        assert_eq!(route.dep_iata.as_deref(), Some("GRU"));
        assert_eq!(route.arr_iata.as_deref(), Some("ATL"));

        // Mid-flight near Bogota (~halfway GRU -> ATL) at 460 kt
        let mut snap = FlightSnapshot {
            flight_iata: "DL104".to_string(),
            flight_icao: Some("DAL104".to_string()),
            flight_date: "2026-12-31".to_string(),
            status: "en-route".to_string(),
            lat: Some(5.0),
            lon: Some(-66.0),
            altitude_ft: Some(36000),
            ground_speed_kt: Some(460),
            source: "adsb.lol".to_string(),
            fetched_at_ms: 1_800_000_000_000,
            ..Default::default()
        };
        enrich_snapshot_with_route_and_eta(&mut snap, Some(&route));
        assert_eq!(snap.route_display(), "GRU → ATL");
        let rem = snap.remaining_nm.expect("remaining_nm");
        assert!((1800..=2200).contains(&rem), "unexpected remaining_nm: {rem}");
        let pct = snap.progress_pct.expect("progress_pct");
        assert!((40..=60).contains(&pct), "unexpected progress_pct: {pct}");
        let eta = snap.arr_estimated.as_deref().unwrap_or("");
        assert!(eta.contains("UTC") && eta.contains("~4h"), "unexpected calculated ETA: {eta}");
    }

    #[test]
    fn clean_flight_card_formatting_and_mismatched_route_guard() {
        assert_eq!(
            format_gate_term(Some("S"), Some("B9")).as_deref(),
            Some("Term S, Gate B9")
        );
        assert_eq!(
            format_gate_term(Some("2"), Some("C1")).as_deref(),
            Some("T2, Gate C1")
        );
        assert_eq!(
            format_gate_term(Some("I"), Some("F6")).as_deref(),
            Some("Term I, Gate F6")
        );
        assert_eq!(
            compact_flight_time("2027-01-01 11:52", "2027-01-01"),
            "11:52"
        );
        assert_eq!(
            compact_flight_time("2027-01-01 07:26", "2026-12-31"),
            "Jan 1 07:26"
        );

        // Pre-departure DL2052 card: no 0% progress clutter, concise from/to <= 48 chars,
        // and mismatched SLC->STL adsbdb route coordinates replaced with ATL->RDU.
        let nf = parse_flight_code("DL2052", Some("2027-01-01")).unwrap();
        let stale_route = AdsbDbRoute {
            airline_name: Some("Delta Air Lines".to_string()),
            dep_iata: Some("SLC".to_string()),
            dep_name: None,
            dep_city: None,
            dep_lat: Some(40.78575),
            dep_lon: Some(-111.97975),
            arr_iata: Some("STL".to_string()),
            arr_name: None,
            arr_city: None,
            arr_lat: Some(38.7487),
            arr_lon: Some(-90.37),
        };
        let mut pre_dep = FlightSnapshot {
            flight_iata: "DL2052".to_string(),
            flight_icao: Some("DAL2052".to_string()),
            flight_date: "2027-01-01".to_string(),
            airline_name: Some("Delta Air Lines".to_string()),
            status: "scheduled".to_string(),
            dep_iata: Some("ATL".to_string()),
            dep_terminal: Some("S".to_string()),
            dep_gate: Some("B9".to_string()),
            dep_scheduled: Some("2027-01-01 10:28".to_string()),
            arr_iata: Some("RDU".to_string()),
            arr_terminal: Some("2".to_string()),
            arr_gate: Some("C1".to_string()),
            arr_scheduled: Some("2027-01-01 11:59".to_string()),
            arr_estimated: Some("2027-01-01 11:52".to_string()),
            progress_pct: Some(0),
            dep_lat: Some(40.78575),
            dep_lon: Some(-111.97975),
            arr_lat: Some(38.7487),
            arr_lon: Some(-90.37),
            source: "airlabs".to_string(),
            fetched_at_ms: 1798800988689,
            ..Default::default()
        };
        enrich_snapshot_with_route_and_eta(&mut pre_dep, Some(&stale_route));
        assert_eq!(pre_dep.dep_lat, airport_coords("ATL").map(|c| c.0));
        assert_eq!(pre_dep.arr_lat, airport_coords("RDU").map(|c| c.0));

        let card = build_flight_card_item(&nf, &pre_dep, 0, true);
        let entries = extract_assoc_entries(&card).expect("card assoc");
        assert!(!entries.contains_key("progress"), "0% progress should be omitted pre-departure");
        assert!(!entries.contains_key("flight"), "redundant flight chip should be omitted");
        assert!(!entries.contains_key("date"), "redundant date chip should be omitted");
        assert!(!entries.contains_key("status"), "redundant status chip should be omitted");
        let from_s = item_as_str(entries.get("from").unwrap()).unwrap();
        let to_s = item_as_str(entries.get("to").unwrap()).unwrap();
        assert_eq!(from_s, "ATL · Term S, Gate B9 · Sched 10:28");
        assert_eq!(to_s, "RDU · T2, Gate C1 · Est 11:52 (Sched 11:59)");
        assert!(from_s.chars().count() <= 48 && to_s.chars().count() <= 48);
        let pre_map = extract_assoc_entries(entries.get("flight_map").expect("embedded map on pre-dep card"))
            .expect("Map assoc");
        assert_eq!(item_as_str(pre_map.get("type").unwrap()).as_deref(), Some("Map"));
        assert!(matches!(pre_map.get("items"), Some(Item::List(l)) if l.len() == 2));
        assert!(matches!(pre_map.get("tracks"), Some(Item::List(l)) if !l.is_empty()));

        // Airborne card should include native ProgressBar widget + live aircraft Map marker & track
        let mut airborne = pre_dep.clone();
        airborne.status = "en-route".to_string();
        airborne.lat = Some(34.75);
        airborne.lon = Some(-81.60);
        airborne.heading_deg = Some(62.0);
        airborne.progress_pct = Some(62);
        airborne.remaining_nm = Some(130);
        airborne.eta_remaining_mins = Some(28);
        airborne.arr_estimated_ts = None;
        airborne.arr_scheduled_ts = None;
        airborne.altitude_ft = Some(33000);
        airborne.ground_speed_kt = Some(450);
        let air_card = build_flight_card_item(&nf, &airborne, 12, false);
        let air_entries = extract_assoc_entries(&air_card).expect("airborne card assoc");
        let air_map = extract_assoc_entries(air_entries.get("flight_map").expect("embedded map on airborne card"))
            .expect("airborne Map assoc");
        assert!(matches!(air_map.get("items"), Some(Item::List(l)) if l.len() == 3));
        assert!(matches!(air_map.get("tracks"), Some(Item::List(l)) if l.len() >= 2));
        let bar_entries = extract_assoc_entries(air_entries.get("progress").unwrap()).expect("ProgressBar assoc");
        assert_eq!(item_as_str(bar_entries.get("type").unwrap()).as_deref(), Some("ProgressBar"));
        assert_eq!(item_as_str(bar_entries.get("label").unwrap()).as_deref(), Some("FL330 · 450 kt"));
        assert_eq!(item_as_str(bar_entries.get("detail").unwrap()).as_deref(), Some("62% · 28m · 150 mi left"));

        // When arr_estimated_ts is available, remaining flight time counts down to arrival timestamp
        airborne.fetched_at_ms = 1_800_000_000_000;
        airborne.arr_estimated_ts = Some(1_800_000_000 + 75 * 60);
        let air_card2 = build_flight_card_item(&nf, &airborne, 12, false);
        let air_entries2 = extract_assoc_entries(&air_card2).expect("airborne card2 assoc");
        let bar_entries2 = extract_assoc_entries(air_entries2.get("progress").unwrap()).expect("ProgressBar assoc2");
        assert_eq!(item_as_str(bar_entries2.get("detail").unwrap()).as_deref(), Some("62% · 1h 15m · 150 mi left"));
    }

    #[test]
    fn oceanic_radar_gap_projects_estimated_position_matching_progress_bar() {
        let nf = parse_flight_code("UA123", Some("2027-01-02")).unwrap();
        let dep_ts = 1_798_876_980i64; // 08:03 UTC
        let last_radar_ms = (dep_ts + 75 * 60) * 1000; // 09:18 UTC off west coast of Ireland
        let now_ms = (dep_ts + 248 * 60) * 1000; // 12:11 UTC (4h 08m elapsed)
        let arr_ts = dep_ts + 469 * 60; // 15:52 UTC (3h 41m left)

        let last_pt = TrackPoint {
            lat: 54.5,
            lon: -11.0,
            altitude_ft: Some(36000),
            ground_speed_kt: Some(438),
            heading_deg: Some(295.0),
            vertical_rate_fpm: Some(0),
            on_ground: Some(false),
            hex: Some("a27b89".to_string()),
            timestamp_ms: last_radar_ms,
            source: "adsb.lol".to_string(),
        };
        // Duplicate stationary coordinate repeated 15m later must NOT be emitted as a new track point
        let mut dup_pt = last_pt.clone();
        dup_pt.timestamp_ms = now_ms;
        assert!(
            !should_emit_track_point(Some(&last_pt), &dup_pt),
            "identical stale coordinate should never emit a duplicate track point"
        );

        let mut snap = FlightSnapshot {
            flight_iata: "UA123".to_string(),
            flight_icao: Some("UAL123".to_string()),
            flight_date: "2027-01-02".to_string(),
            airline_name: Some("United Airlines".to_string()),
            aircraft_icao: Some("B789".to_string()),
            reg_number: Some("N25982".to_string()),
            status: "en-route".to_string(),
            dep_iata: Some("LHR".to_string()),
            arr_iata: Some("EWR".to_string()),
            dep_actual: Some("2027-01-02 08:03".to_string()),
            dep_actual_ts: Some(dep_ts),
            arr_estimated: Some("2027-01-02 10:52".to_string()),
            arr_estimated_ts: Some(arr_ts),
            progress_pct: Some(54),
            lat: Some(54.5),
            lon: Some(-11.0),
            altitude_ft: Some(36000),
            ground_speed_kt: Some(438),
            heading_deg: Some(295.0),
            position_updated_ms: Some(last_radar_ms),
            source: "airlabs".to_string(),
            fetched_at_ms: now_ms,
            ..Default::default()
        };
        enrich_snapshot_with_route_and_eta(&mut snap, None);

        // Estimated remaining distance should match ~54% across LHR->EWR (~1380 nm / ~1590 mi),
        // NOT the stale 2471 nm / 2844 mi from Ireland!
        let rem_nm = snap.remaining_nm.expect("estimated remaining_nm");
        assert!(
            (1300..=1500).contains(&rem_nm),
            "expected mid-Atlantic remaining_nm (~1380 nm), got {rem_nm}"
        );
        assert_eq!(snap.progress_pct, Some(54));

        // Build card and inspect embedded map marker, tracks, progress bar, and updated footer
        let card = build_flight_card_item_with_track(&nf, &snap, &[last_pt.clone()], 116, false, None);
        let entries = extract_assoc_entries(&card).expect("card assoc");
        let bar = extract_assoc_entries(entries.get("progress").unwrap()).expect("ProgressBar");
        assert_eq!(
            item_as_str(bar.get("label").unwrap()).as_deref(),
            Some("Est. position")
        );
        let detail = item_as_str(bar.get("detail").unwrap()).unwrap();
        assert!(
            detail.starts_with("54% · 3h 41m · ~") && detail.ends_with(" mi left"),
            "unexpected oceanic progress detail: {detail}"
        );
        assert!(
            !detail.contains("2844"),
            "stale Ireland miles should not appear: {detail}"
        );
        let updated = item_as_str(entries.get("updated").unwrap()).unwrap();
        assert!(
            updated.contains("116 pts · est. pos"),
            "expected est. pos indicator in updated line, got: {updated}"
        );

        let map = extract_assoc_entries(entries.get("flight_map").unwrap()).expect("Map");
        let Item::List(items) = map.get("items").unwrap() else {
            panic!("expected items list");
        };
        let ac_marker = items
            .iter()
            .filter_map(extract_assoc_entries)
            .find(|m| item_as_str(m.get("title").unwrap()).as_deref() == Some("UA123"))
            .expect("UA123 aircraft marker");
        let ac_lon = match ac_marker.get("lon").unwrap() {
            Item::Float(f) => *f,
            other => panic!("expected float lon, got {other:?}"),
        };
        assert!(
            (-52.0..=-32.0).contains(&ac_lon),
            "expected UA123 pin projected to mid-Atlantic (~-42°W), got {ac_lon}"
        );

        let Item::List(tracks) = map.get("tracks").unwrap() else {
            panic!("expected tracks list");
        };
        let track_ids: Vec<String> = tracks
            .iter()
            .filter_map(extract_assoc_entries)
            .filter_map(|t| t.get("id").and_then(item_as_str))
            .collect();
        assert!(track_ids.iter().any(|id| id.starts_with("flown:")));
        assert!(
            track_ids.iter().any(|id| id.starts_with("est:")),
            "expected estimated oceanic segment track, got: {track_ids:?}"
        );
        assert!(track_ids.iter().any(|id| id.starts_with("route:")));

        // Legacy snapshot without position_updated_ms (e.g. AirLabs stale coords with fresh `updated`)
        // should ALSO detect the huge oceanic divergence and project to mid-Atlantic.
        let mut legacy_snap = snap.clone();
        legacy_snap.position_updated_ms = None;
        let legacy_res =
            resolve_flight_position(&legacy_snap, &[last_pt, dup_pt], now_ms).expect("legacy resolve");
        assert!(legacy_res.is_estimated);
        assert!(
            (-52.0..=-32.0).contains(&legacy_res.lon),
            "expected legacy oceanic recovery to project mid-Atlantic, got {}",
            legacy_res.lon
        );

        // AirLabs merge must NOT overwrite fresher live ADS-B coords or reset staleness clock on repeated coords
        let mut al_stale = snap.clone();
        al_stale.fetched_at_ms = now_ms + 15 * 60 * 1000;
        al_stale.position_updated_ms = Some(now_ms + 15 * 60 * 1000);
        al_stale.aircraft_icao = Some("A319".to_string());
        let merged_stale = merge_airlabs_with_previous(&snap, al_stale, false);
        assert_eq!(
            merged_stale.position_updated_ms,
            Some(last_radar_ms),
            "repeated unmoved AirLabs coordinates must preserve original radar timestamp"
        );

        // When live ADS-B returns near Newfoundland/Canada, position snaps back to live radar!
        let live_reentry = AdsbObservation {
            hex: Some("a27b89".to_string()),
            flight_icao: Some("UAL123".to_string()),
            reg_number: Some("N25982".to_string()),
            aircraft_icao: Some("B789".to_string()),
            lat: Some(46.5),
            lon: Some(-61.0),
            altitude_ft: Some(38000),
            ground_speed_kt: Some(452),
            heading_deg: Some(242.0),
            vertical_rate_fpm: Some(0),
            on_ground: Some(false),
            position_updated_ms: Some(now_ms + 90 * 60 * 1000),
            source: "adsb.lol".to_string(),
            fetched_at_ms: now_ms + 90 * 60 * 1000,
        };
        let mut reentered = merge_adsb_into_snapshot(Some(&snap), &nf, &live_reentry);
        enrich_snapshot_with_route_and_eta(&mut reentered, None);
        let res_live = resolve_flight_position(&reentered, &[], reentered.fetched_at_ms)
            .expect("live re-entry");
        assert!(!res_live.is_estimated, "fresh ADS-B must immediately resume live tracking");
        assert!((res_live.lat - 46.5).abs() < 1e-4 && (res_live.lon - (-61.0)).abs() < 1e-4);
    }
}
