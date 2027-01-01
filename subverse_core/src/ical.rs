//! RFC 5545 iCalendar (`.ics`) parser, exporter, and native `graph_node` ontology converter.
//!
//! Mirrors `graph_node/import_vcal.py` and `schemas/calendar.json`: decomposes calendars and events
//! into `Calendar`, `CalendarEvent`, `RecurrenceRule`, `WeekdayRecurrence`, `DayOfWeek`,
//! `TimeInterval`, `TimeUnit`, `EventReminder`, `Place`, `Person`, `EmailAddress`, and `DomainName`
//! nodes plus `part_of`, `repeats_with`, `every`, `has_unit`, `has_reminder`, `located_at`,
//! `organized_by`, `has_attendee`, and `reachable_by` edges.

use crate::mapper::{extract_assoc_entries, item_as_bool, item_as_i64, item_as_str};
use crate::ui_model::{NativeAttendeeField, NativeCalendarEventRecord, NativeCalendarRecord};
use crate::vcard::{make_ref_item, slugify};
use kcats::derivation::*;
use kcats::fit;
use kcats::types::container::associative as assoc;
use kcats::types::container::pipe::db as kcats_db;
use kcats::types::container::List;
use kcats::types::Item;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

#[derive(Debug, Clone)]
pub struct ParsedCalendarGraph {
    /// Primary `CalendarEvent` node associations (one per parsed event), pushed onto the stack.
    pub primary_events: Vec<Item>,
    /// Complete ordered list of `Node` and `Edge` `kcats` associations conforming to
    /// `schemas/calendar.json`, `schemas/contacts_and_address.json`, and `schemas/email.json`.
    pub all_graph_events: Vec<Item>,
}

fn make_assoc<I>(pairs: I) -> Item
where
    I: IntoIterator<Item = (&'static str, Item)>,
{
    let items: Vec<(assoc::KeyItem, Item)> = pairs
        .into_iter()
        .filter_map(|(k, v)| assoc::KeyItem::try_derive(k).ok().map(|ki| (ki, v)))
        .collect();
    assoc::Association::derive_iter(items).fit()
}

fn make_edge(source_id: &str, relation: &str, target_id: &str) -> Item {
    make_assoc([
        ("source_id", source_id.to_string().fit()),
        ("relation", relation.to_string().fit()),
        ("target_id", target_id.to_string().fit()),
    ])
}

fn sha256_hex_12(input: &str) -> String {
    let digest = Sha256::digest(input.as_bytes());
    let mut out = String::with_capacity(12);
    for b in &digest[..6] {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

fn day_code_info(code: &str) -> Option<(&'static str, &'static str, i64)> {
    match code {
        "MO" => Some(("Monday", "day_monday", 1)),
        "TU" => Some(("Tuesday", "day_tuesday", 2)),
        "WE" => Some(("Wednesday", "day_wednesday", 3)),
        "TH" => Some(("Thursday", "day_thursday", 4)),
        "FR" => Some(("Friday", "day_friday", 5)),
        "SA" => Some(("Saturday", "day_saturday", 6)),
        "SU" => Some(("Sunday", "day_sunday", 7)),
        _ => None,
    }
}

fn freq_unit_info(freq: &str) -> (&'static str, &'static str) {
    match freq {
        "DAILY" => ("day", "unit_day"),
        "WEEKLY" => ("week", "unit_week"),
        "MONTHLY" => ("month", "unit_month"),
        "YEARLY" => ("year", "unit_year"),
        "HOURLY" => ("hour", "unit_hour"),
        _ => ("day", "unit_day"),
    }
}

// ---------------------------------------------------------------------------
// Civil date <-> UTC epoch ms (Howard Hinnant's algorithm, zero dependencies)
// ---------------------------------------------------------------------------

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + if m <= 2 { 1 } else { 0 };
    (year, m as u32, d as u32)
}

fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = y - i64::from(m <= 2);
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let m_adj = if m > 2 { m - 3 } else { m + 9 } as u64;
    let doy = (153 * m_adj + 2) / 5 + (d as u64) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + (doe as i64) - 719_468
}

pub fn epoch_ms_to_iso_utc(epoch_ms: i64, is_all_day: bool) -> String {
    let secs = epoch_ms.div_euclid(1000);
    let days = secs.div_euclid(86_400);
    let day_secs = secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    if is_all_day {
        format!("{y:04}-{m:02}-{d:02}T00:00:00")
    } else {
        let hour = day_secs / 3600;
        let min = (day_secs % 3600) / 60;
        let sec = day_secs % 60;
        format!("{y:04}-{m:02}-{d:02}T{hour:02}:{min:02}:{sec:02}Z")
    }
}

fn epoch_ms_to_ics_utc(epoch_ms: i64, is_all_day: bool) -> String {
    let secs = epoch_ms.div_euclid(1000);
    let days = secs.div_euclid(86_400);
    let day_secs = secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    if is_all_day {
        format!("{y:04}{m:02}{d:02}")
    } else {
        let hour = day_secs / 3600;
        let min = (day_secs % 3600) / 60;
        let sec = day_secs % 60;
        format!("{y:04}{m:02}{d:02}T{hour:02}{min:02}{sec:02}Z")
    }
}

/// Parses RFC 5545 (`20261226`, `20261226T143000Z`, `20261226T143000`) or ISO-8601 datetime strings.
pub fn parse_datetime_to_epoch_ms(raw: &str) -> Option<(i64, bool)> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    // Check basic RFC 5545 forms: YYYYMMDD or YYYYMMDDTHHMMSS[Z]
    let compact: String = s.chars().filter(|c| !matches!(c, '-' | ':')).collect();
    let is_compact_date = compact.len() == 8 && compact.chars().all(|c| c.is_ascii_digit());
    if is_compact_date {
        let y: i64 = compact[0..4].parse().ok()?;
        let m: u32 = compact[4..6].parse().ok()?;
        let d: u32 = compact[6..8].parse().ok()?;
        if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
            return None;
        }
        let days = days_from_civil(y, m, d);
        return Some((days * 86_400_000, true));
    }

    // ISO-8601 date-only: YYYY-MM-DD
    if s.len() == 10 && s.as_bytes()[4] == b'-' && s.as_bytes()[7] == b'-' {
        let y: i64 = s[0..4].parse().ok()?;
        let m: u32 = s[5..7].parse().ok()?;
        let d: u32 = s[8..10].parse().ok()?;
        let days = days_from_civil(y, m, d);
        return Some((days * 86_400_000, true));
    }

    // Date + time separated by 'T' or ' '
    let (date_part, rest_part) = s.split_once('T').or_else(|| s.split_once(' '))?;
    let date_digits: String = date_part.chars().filter(|c| c.is_ascii_digit()).collect();
    if date_digits.len() != 8 {
        return None;
    }
    let y: i64 = date_digits[0..4].parse().ok()?;
    let m: u32 = date_digits[4..6].parse().ok()?;
    let d: u32 = date_digits[6..8].parse().ok()?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }

    // Separate optional timezone offset (`Z`, `+HH:MM`, `-HH:MM`)
    let mut tz_offset_secs: i64 = 0;
    let time_str = if let Some(stripped) = rest_part.strip_suffix('Z').or_else(|| rest_part.strip_suffix('z')) {
        stripped
    } else if let Some(pos) = rest_part.rfind('+').or_else(|| {
        let p = rest_part.rfind('-')?;
        (p > 0).then_some(p)
    }) {
        let sign = if &rest_part[pos..=pos] == "+" { 1i64 } else { -1i64 };
        let off_digits: String = rest_part[pos + 1..].chars().filter(|c| c.is_ascii_digit()).collect();
        if off_digits.len() >= 2 {
            let oh: i64 = off_digits[0..2].parse().unwrap_or(0);
            let om: i64 = if off_digits.len() >= 4 {
                off_digits[2..4].parse().unwrap_or(0)
            } else {
                0
            };
            tz_offset_secs = sign * (oh * 3600 + om * 60);
        }
        &rest_part[..pos]
    } else {
        rest_part
    };

    let time_core = time_str.split('.').next().unwrap_or(time_str);
    let time_digits: String = time_core.chars().filter(|c| c.is_ascii_digit()).collect();
    if time_digits.len() < 4 {
        return None;
    }
    let hour: i64 = time_digits[0..2].parse().ok()?;
    let min: i64 = time_digits[2..4].parse().ok()?;
    let sec: i64 = if time_digits.len() >= 6 {
        time_digits[4..6].parse().ok()?
    } else {
        0
    };
    let days = days_from_civil(y, m, d);
    let total_secs = days * 86_400 + hour * 3600 + min * 60 + sec - tz_offset_secs;
    Some((total_secs * 1000, false))
}

fn parse_ics_duration_secs(raw: &str) -> Option<i64> {
    let s = raw.trim().to_ascii_uppercase();
    let neg = s.starts_with('-');
    let body = s.trim_start_matches(['-', '+']);
    let body = body.strip_prefix('P')?;
    let mut total: i64 = 0;
    let mut num_buf = String::new();
    let mut in_time = false;
    for ch in body.chars() {
        if ch == 'T' {
            in_time = true;
            continue;
        }
        if ch.is_ascii_digit() {
            num_buf.push(ch);
            continue;
        }
        let n: i64 = num_buf.parse().unwrap_or(0);
        num_buf.clear();
        match (in_time, ch) {
            (_, 'W') => total += n * 7 * 86_400,
            (false, 'D') => total += n * 86_400,
            (true, 'H') => total += n * 3600,
            (true, 'M') => total += n * 60,
            (true, 'S') => total += n,
            _ => {}
        }
    }
    Some(if neg { -total } else { total })
}

// ---------------------------------------------------------------------------
// RFC 5545 parsing & escaping helpers
// ---------------------------------------------------------------------------

fn unfold_ical(raw: &str) -> String {
    let normalized = raw.replace("\r\r\n", "\n").replace("\r\n", "\n").replace('\r', "\n");
    let mut out = String::with_capacity(normalized.len());
    for line in normalized.split('\n') {
        if let Some(rest) = line.strip_prefix(' ').or_else(|| line.strip_prefix('\t')) {
            if out.ends_with('\n') {
                out.pop();
            }
            out.push_str(rest);
            out.push('\n');
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

fn unescape_ical_value(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') | Some('N') => out.push('\n'),
                Some(',') => out.push(','),
                Some(';') => out.push(';'),
                Some('\\') => out.push('\\'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn escape_ical_value(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace(';', "\\;")
        .replace(',', "\\,")
        .replace("\r\n", "\\n")
        .replace('\n', "\\n")
        .replace('\r', "\\n")
}

fn extract_param(header: &str, name: &str) -> Option<String> {
    let target = name.to_ascii_uppercase();
    for seg in header.split(';').skip(1) {
        if let Some((k, v)) = seg.split_once('=') {
            if k.trim().eq_ignore_ascii_case(&target) {
                return Some(v.trim().trim_matches('"').to_string());
            }
        }
    }
    None
}

fn extract_mailto_email(raw: &str) -> String {
    let trimmed = raw.trim();
    let stripped = trimmed
        .strip_prefix("mailto:")
        .or_else(|| trimmed.strip_prefix("MAILTO:"))
        .unwrap_or(trimmed)
        .trim();
    if stripped.contains('@') {
        stripped.to_lowercase()
    } else {
        String::new()
    }
}

struct ParsedRrule {
    freq: String,
    interval: i64,
    count: Option<i64>,
    until: Option<String>,
    by_day: Vec<String>,
}

fn parse_rrule(raw: &str) -> Option<ParsedRrule> {
    let clean = raw.trim().strip_prefix("RRULE:").unwrap_or(raw.trim());
    if clean.is_empty() {
        return None;
    }
    let mut freq = "WEEKLY".to_string();
    let mut interval = 1i64;
    let mut count = None;
    let mut until = None;
    let mut by_day = Vec::new();
    let mut saw_any = false;
    for part in clean.split(';') {
        let Some((k, v)) = part.split_once('=') else {
            continue;
        };
        let vu = v.trim();
        match k.trim().to_ascii_uppercase().as_str() {
            "FREQ" => {
                freq = vu.to_ascii_uppercase();
                saw_any = true;
            }
            "INTERVAL" => {
                if let Ok(n) = vu.parse::<i64>() {
                    interval = n.max(1);
                }
            }
            "COUNT" => {
                count = vu.parse::<i64>().ok();
            }
            "UNTIL" => {
                if let Some((ms, all_day)) = parse_datetime_to_epoch_ms(vu) {
                    until = Some(epoch_ms_to_iso_utc(ms, all_day));
                } else if !vu.is_empty() {
                    until = Some(vu.to_string());
                }
            }
            "BYDAY" => {
                for code in vu.split(',') {
                    let c = code.trim().to_ascii_uppercase();
                    // Strip ordinal prefixes like "2MO" -> "MO" if matching weekday code
                    let suffix = c.trim_start_matches(|ch: char| ch.is_ascii_digit() || ch == '-' || ch == '+');
                    if day_code_info(suffix).is_some() && !by_day.iter().any(|d| d == suffix) {
                        by_day.push(suffix.to_string());
                    }
                }
            }
            _ => {}
        }
    }
    saw_any.then_some(ParsedRrule {
        freq,
        interval,
        count,
        until,
        by_day,
    })
}

fn rrule_display_and_cadence(uid_hash: &str, raw_rrule: &str) -> Option<(String, Item, String)> {
    let rr = parse_rrule(raw_rrule)?;
    let rrule_id = format!("rrule_{uid_hash}");
    let mut rrule_pairs: Vec<(&'static str, Item)> = vec![
        ("type", fit!("RecurrenceRule")),
        ("id", rrule_id.clone().fit()),
    ];
    if let Some(c) = rr.count {
        rrule_pairs.push(("count", Item::Int(c)));
    }
    if let Some(ref u) = rr.until {
        rrule_pairs.push(("until", u.clone().fit()));
    }

    let (cadence_node, cadence_desc) = if !rr.by_day.is_empty() {
        let mut codes = rr.by_day;
        codes.sort_by_key(|c| day_code_info(c).map(|x| x.2).unwrap_or(99));
        let day_names: Vec<&str> = codes
            .iter()
            .filter_map(|c| day_code_info(c).map(|x| x.0))
            .collect();
        let slug_days = codes
            .iter()
            .map(|c| c.to_ascii_lowercase())
            .collect::<Vec<_>>()
            .join("_");
        let pattern_id = format!("weekday_recurrence_{slug_days}");
        let pattern_name = day_names.join(", ");
        let node = make_assoc([
            ("type", fit!("WeekdayRecurrence")),
            ("id", pattern_id.fit()),
            ("name", pattern_name.clone().fit()),
        ]);
        (node, pattern_name)
    } else {
        let (unit_name, unit_id) = freq_unit_info(&rr.freq);
        let int_id = if rr.interval == 1 {
            format!("interval_1_{unit_name}")
        } else {
            format!("interval_{}_{}s", rr.interval, unit_name)
        };
        let int_name = if rr.interval == 1 {
            format!("1 {unit_name}")
        } else {
            format!("{} {}s", rr.interval, unit_name)
        };
        let unit_node = make_assoc([
            ("type", fit!("TimeUnit")),
            ("id", unit_id.to_string().fit()),
            ("name", unit_name.to_string().fit()),
        ]);
        let node = make_assoc([
            ("type", fit!("TimeInterval")),
            ("id", int_id.fit()),
            ("name", int_name.clone().fit()),
            ("amount", Item::Int(rr.interval)),
            ("unit", unit_name.to_string().fit()),
            ("has_unit", unit_node),
        ]);
        (node, int_name)
    };

    let suffix = if let Some(c) = rr.count {
        format!(" (x{c})")
    } else if let Some(ref u) = rr.until {
        let date_part: String = u.chars().take(10).collect();
        format!(" (until {date_part})")
    } else {
        String::new()
    };
    let rrule_name = format!("Repeats every {cadence_desc}{suffix}");
    rrule_pairs.push(("name", rrule_name.fit()));
    rrule_pairs.push(("every", cadence_node));
    Some((rrule_id, make_assoc(rrule_pairs), raw_rrule.trim().to_string()))
}

// ---------------------------------------------------------------------------
// Public RFC 5545 parsers & exporters
// ---------------------------------------------------------------------------

pub fn parse_ical_to_native(raw_ics: &str) -> (Vec<NativeCalendarRecord>, Vec<NativeCalendarEventRecord>) {
    let unfolded = unfold_ical(raw_ics);
    let mut cal_name = "Primary Calendar".to_string();
    let mut cal_desc = String::new();
    let mut in_event = false;
    let mut in_alarm = false;
    let mut current: Option<NativeCalendarEventRecord> = None;
    let mut events = Vec::new();
    let mut auto_idx = 0usize;

    for raw_line in unfolded.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if line.eq_ignore_ascii_case("BEGIN:VEVENT") {
            in_event = true;
            in_alarm = false;
            auto_idx += 1;
            current = Some(NativeCalendarEventRecord {
                source_id: format!("ics_event_{auto_idx}"),
                calendar_source_id: String::new(),
                calendar_name: String::new(),
                title: "Untitled Event".to_string(),
                description: String::new(),
                location: String::new(),
                url: String::new(),
                status: "CONFIRMED".to_string(),
                is_all_day: false,
                start_epoch_ms: 0,
                end_epoch_ms: None,
                rrule: None,
                reminder_minutes: Vec::new(),
                organizer: None,
                attendees: Vec::new(),
            });
            continue;
        }
        if line.eq_ignore_ascii_case("END:VEVENT") {
            in_event = false;
            in_alarm = false;
            if let Some(mut ev) = current.take() {
                if ev.calendar_name.is_empty() {
                    ev.calendar_name = cal_name.clone();
                }
                if ev.calendar_source_id.is_empty() {
                    ev.calendar_source_id = format!("calendar_{}", slugify(&ev.calendar_name));
                }
                events.push(ev);
            }
            continue;
        }
        if in_event && line.eq_ignore_ascii_case("BEGIN:VALARM") {
            in_alarm = true;
            continue;
        }
        if in_event && line.eq_ignore_ascii_case("END:VALARM") {
            in_alarm = false;
            continue;
        }

        let Some((header, val_raw)) = line.split_once(':') else {
            continue;
        };
        let prop_name = header.split(';').next().unwrap_or("").trim().to_ascii_uppercase();
        let val = val_raw.trim();

        if !in_event {
            match prop_name.as_str() {
                "X-WR-CALNAME" => {
                    let n = unescape_ical_value(val).trim().to_string();
                    if !n.is_empty() {
                        cal_name = n;
                    }
                }
                "X-WR-CALDESC" => {
                    cal_desc = unescape_ical_value(val).trim().to_string();
                }
                _ => {}
            }
            continue;
        }

        let Some(ref mut ev) = current else {
            continue;
        };

        if in_alarm {
            if prop_name == "TRIGGER" {
                if let Some(secs) = parse_ics_duration_secs(val) {
                    let mins = (secs.abs() / 60) as u32;
                    if !ev.reminder_minutes.contains(&mins) {
                        ev.reminder_minutes.push(mins);
                    }
                }
            }
            continue;
        }

        match prop_name.as_str() {
            "UID" => {
                let uid = unescape_ical_value(val).trim().to_string();
                if !uid.is_empty() {
                    ev.source_id = uid;
                }
            }
            "SUMMARY" => {
                let t = unescape_ical_value(val).trim().to_string();
                if !t.is_empty() {
                    ev.title = t;
                }
            }
            "DESCRIPTION" => {
                ev.description = unescape_ical_value(val).trim().to_string();
            }
            "LOCATION" => {
                ev.location = unescape_ical_value(val).trim().to_string();
            }
            "URL" => {
                ev.url = unescape_ical_value(val).trim().to_string();
            }
            "STATUS" => {
                let st = unescape_ical_value(val).trim().to_ascii_uppercase();
                if !st.is_empty() {
                    ev.status = st;
                }
            }
            "DTSTART" => {
                let val_type = extract_param(header, "VALUE").unwrap_or_default();
                if let Some((ms, inferred_all_day)) = parse_datetime_to_epoch_ms(val) {
                    ev.start_epoch_ms = ms;
                    ev.is_all_day = inferred_all_day || val_type.eq_ignore_ascii_case("DATE");
                }
            }
            "DTEND" => {
                if let Some((ms, _)) = parse_datetime_to_epoch_ms(val) {
                    ev.end_epoch_ms = Some(ms);
                }
            }
            "DURATION" => {
                if ev.end_epoch_ms.is_none() && ev.start_epoch_ms != 0 {
                    if let Some(secs) = parse_ics_duration_secs(val) {
                        ev.end_epoch_ms = Some(ev.start_epoch_ms + secs * 1000);
                    }
                }
            }
            "RRULE" => {
                let r = val.trim().to_string();
                if !r.is_empty() {
                    ev.rrule = Some(r);
                }
            }
            "ORGANIZER" => {
                let cn = extract_param(header, "CN").unwrap_or_default();
                let email = extract_mailto_email(val);
                if !cn.is_empty() || !email.is_empty() {
                    ev.organizer = Some(NativeAttendeeField {
                        name: unescape_ical_value(&cn),
                        email,
                        status: "ACCEPTED".to_string(),
                        is_organizer: true,
                    });
                }
            }
            "ATTENDEE" => {
                let cn = extract_param(header, "CN").unwrap_or_default();
                let status = extract_param(header, "PARTSTAT").unwrap_or_else(|| "NEEDS-ACTION".to_string());
                let email = extract_mailto_email(val);
                if !cn.is_empty() || !email.is_empty() {
                    ev.attendees.push(NativeAttendeeField {
                        name: unescape_ical_value(&cn),
                        email,
                        status: status.to_ascii_uppercase(),
                        is_organizer: false,
                    });
                }
            }
            _ => {}
        }
    }

    let cal_id = format!("calendar_{}", slugify(&cal_name));
    let calendars = if events.is_empty() {
        Vec::new()
    } else {
        vec![NativeCalendarRecord {
            source_id: cal_id,
            name: cal_name,
            color: None,
            is_primary: true,
            description: cal_desc,
        }]
    };
    (calendars, events)
}

pub fn native_event_to_ics(event: &NativeCalendarEventRecord) -> String {
    let uid = if !event.source_id.trim().is_empty() {
        event.source_id.trim().to_string()
    } else {
        format!("cal_event_{}", sha256_hex_12(&event.title))
    };
    let mut lines = vec![
        "BEGIN:VCALENDAR".to_string(),
        "VERSION:2.0".to_string(),
        "PRODID:-//Subverse//Calendar//EN".to_string(),
        "CALSCALE:GREGORIAN".to_string(),
    ];
    if !event.calendar_name.trim().is_empty() {
        lines.push(format!("X-WR-CALNAME:{}", escape_ical_value(event.calendar_name.trim())));
    }
    lines.push("BEGIN:VEVENT".to_string());
    lines.push(format!("UID:{uid}"));
    if event.start_epoch_ms != 0 {
        let dt = epoch_ms_to_ics_utc(event.start_epoch_ms, event.is_all_day);
        if event.is_all_day {
            lines.push(format!("DTSTART;VALUE=DATE:{dt}"));
        } else {
            lines.push(format!("DTSTART:{dt}"));
        }
    }
    if let Some(end_ms) = event.end_epoch_ms {
        let dt = epoch_ms_to_ics_utc(end_ms, event.is_all_day);
        if event.is_all_day {
            lines.push(format!("DTEND;VALUE=DATE:{dt}"));
        } else {
            lines.push(format!("DTEND:{dt}"));
        }
    }
    lines.push(format!(
        "SUMMARY:{}",
        escape_ical_value(if event.title.trim().is_empty() {
            "Untitled Event"
        } else {
            event.title.trim()
        })
    ));
    if !event.description.trim().is_empty() {
        lines.push(format!("DESCRIPTION:{}", escape_ical_value(event.description.trim())));
    }
    if !event.location.trim().is_empty() {
        lines.push(format!("LOCATION:{}", escape_ical_value(event.location.trim())));
    }
    if !event.url.trim().is_empty() {
        lines.push(format!("URL:{}", event.url.trim()));
    }
    if !event.status.trim().is_empty() {
        lines.push(format!("STATUS:{}", event.status.trim().to_ascii_uppercase()));
    }
    if let Some(ref rrule) = event.rrule {
        let clean = rrule.trim().strip_prefix("RRULE:").unwrap_or(rrule.trim());
        if !clean.is_empty() {
            lines.push(format!("RRULE:{clean}"));
        }
    }
    if let Some(ref org) = event.organizer {
        if !org.email.trim().is_empty() {
            if !org.name.trim().is_empty() {
                lines.push(format!(
                    "ORGANIZER;CN={}:mailto:{}",
                    escape_ical_value(org.name.trim()),
                    org.email.trim()
                ));
            } else {
                lines.push(format!("ORGANIZER:mailto:{}", org.email.trim()));
            }
        }
    }
    for att in &event.attendees {
        if att.email.trim().is_empty() {
            continue;
        }
        let mut params = Vec::new();
        if !att.name.trim().is_empty() {
            params.push(format!("CN={}", escape_ical_value(att.name.trim())));
        }
        if !att.status.trim().is_empty() {
            params.push(format!("PARTSTAT={}", att.status.trim().to_ascii_uppercase()));
        }
        if params.is_empty() {
            lines.push(format!("ATTENDEE:mailto:{}", att.email.trim()));
        } else {
            lines.push(format!("ATTENDEE;{}:mailto:{}", params.join(";"), att.email.trim()));
        }
    }
    for mins in &event.reminder_minutes {
        lines.push("BEGIN:VALARM".to_string());
        lines.push("ACTION:DISPLAY".to_string());
        lines.push("DESCRIPTION:Reminder".to_string());
        lines.push(format!("TRIGGER:-PT{mins}M"));
        lines.push("END:VALARM".to_string());
    }
    lines.push("END:VEVENT".to_string());
    lines.push("END:VCALENDAR".to_string());
    lines.join("\r\n") + "\r\n"
}

fn event_id_for_record(ev: &NativeCalendarEventRecord, idx: usize) -> String {
    let raw_key = if !ev.source_id.trim().is_empty() {
        ev.source_id.trim().to_string()
    } else {
        format!("{}:{}:{idx}", ev.title.trim(), ev.start_epoch_ms)
    };
    format!("cal_event_{}", sha256_hex_12(&raw_key))
}

fn build_participant_refs(
    participant: &NativeAttendeeField,
    shared_emails: &mut BTreeMap<String, Item>,
    shared_persons: &mut BTreeMap<String, Item>,
) -> Vec<Item> {
    let mut refs = Vec::new();
    let email_clean = participant.email.trim().to_lowercase();
    let name_clean = participant.name.trim();
    let email_id_opt = if let Some((local_part, domain_part)) = email_clean.split_once('@') {
        let email_id = format!("email_{}", slugify(&email_clean));
        let domain_id = format!("domain_{}", slugify(domain_part));
        let domain_node = make_assoc([
            ("type", fit!("DomainName")),
            ("id", domain_id.fit()),
            ("name", domain_part.to_string().fit()),
            ("is_subdomain", (domain_part.matches('.').count() > 1).fit()),
        ]);
        let display_name = if !name_clean.is_empty() {
            name_clean.to_string()
        } else {
            local_part.to_string()
        };
        shared_emails.entry(email_id.clone()).or_insert_with(|| {
            make_assoc([
                ("type", fit!("EmailAddress")),
                ("id", email_id.clone().fit()),
                ("name", email_clean.clone().fit()),
                ("address", email_clean.clone().fit()),
                ("local_part", local_part.to_string().fit()),
                ("display_name", display_name.fit()),
                ("part_of", domain_node),
            ])
        });
        refs.push(make_ref_item(&email_id));
        Some(email_id)
    } else {
        None
    };

    if !name_clean.is_empty() {
        let person_id = format!("person_{}", slugify(name_clean));
        shared_persons.entry(person_id.clone()).or_insert_with(|| {
            let mut parts = name_clean.splitn(2, char::is_whitespace);
            let first = parts.next().unwrap_or(name_clean).to_string();
            let last = parts.next().unwrap_or("").trim().to_string();
            let mut pairs = vec![
                ("type", fit!("Person")),
                ("id", person_id.clone().fit()),
                ("name", name_clean.to_string().fit()),
                ("first_name", first.fit()),
            ];
            if !last.is_empty() {
                pairs.push(("last_name", last.fit()));
            }
            if let Some(ref eid) = email_id_opt {
                pairs.push(("email", email_clean.clone().fit()));
                pairs.push(("reachable_by", make_ref_item(eid)));
            }
            make_assoc(pairs)
        });
        refs.push(make_ref_item(&person_id));
    }
    refs
}

/// Converts native OS calendars & events into a typed-entity snapshot association
/// mapping `entity_id -> typed_tree` ready for `diff-assoc` and `apply_view_entity_diff`.
pub fn native_calendar_to_snapshot_assoc(
    calendars: &[NativeCalendarRecord],
    events: &[NativeCalendarEventRecord],
) -> Item {
    let mut entries: BTreeMap<String, Item> = BTreeMap::new();
    let mut cal_id_by_source: HashMap<String, String> = HashMap::new();
    let mut shared_emails: BTreeMap<String, Item> = BTreeMap::new();
    let mut shared_persons: BTreeMap<String, Item> = BTreeMap::new();
    let mut shared_reminders: BTreeMap<String, Item> = BTreeMap::new();

    for cal in calendars {
        let cal_name = if cal.name.trim().is_empty() {
            "Calendar"
        } else {
            cal.name.trim()
        };
        let cal_id = format!("calendar_{}", slugify(cal_name));
        if !cal.source_id.trim().is_empty() {
            cal_id_by_source.insert(cal.source_id.trim().to_string(), cal_id.clone());
        }
        let mut pairs = vec![
            ("type", fit!("Calendar")),
            ("id", cal_id.clone().fit()),
            ("name", cal_name.to_string().fit()),
            ("is_primary", cal.is_primary.fit()),
        ];
        if let Some(ref c) = cal.color {
            if !c.trim().is_empty() {
                pairs.push(("color", c.trim().to_string().fit()));
            }
        }
        if !cal.description.trim().is_empty() {
            pairs.push(("description", cal.description.trim().to_string().fit()));
        }
        if !cal.source_id.trim().is_empty() {
            pairs.push(("source_id", cal.source_id.trim().to_string().fit()));
        }
        entries.insert(cal_id, make_assoc(pairs));
    }

    for (idx, ev) in events.iter().enumerate() {
        let cal_id = cal_id_by_source
            .get(ev.calendar_source_id.trim())
            .cloned()
            .unwrap_or_else(|| {
                let name = if ev.calendar_name.trim().is_empty() {
                    "Primary Calendar"
                } else {
                    ev.calendar_name.trim()
                };
                let cid = format!("calendar_{}", slugify(name));
                entries.entry(cid.clone()).or_insert_with(|| {
                    make_assoc([
                        ("type", fit!("Calendar")),
                        ("id", cid.clone().fit()),
                        ("name", name.to_string().fit()),
                        ("is_primary", (name == "Primary Calendar").fit()),
                    ])
                });
                cid
            });

        let ev_id = event_id_for_record(ev, idx);
        let uid_hash = ev_id.strip_prefix("cal_event_").unwrap_or(&ev_id);
        let title = if ev.title.trim().is_empty() {
            "Untitled Event"
        } else {
            ev.title.trim()
        };
        let status = if ev.status.trim().is_empty() {
            "CONFIRMED"
        } else {
            ev.status.trim()
        };

        let mut pairs: Vec<(&'static str, Item)> = vec![
            ("type", fit!("CalendarEvent")),
            ("id", ev_id.clone().fit()),
            ("name", title.to_string().fit()),
            ("title", title.to_string().fit()),
            ("status", status.to_ascii_uppercase().fit()),
            ("is_all_day", ev.is_all_day.fit()),
            ("part_of", make_ref_item(&cal_id)),
        ];
        if !ev.source_id.trim().is_empty() {
            pairs.push(("source_id", ev.source_id.trim().to_string().fit()));
        }
        if !ev.description.trim().is_empty() {
            pairs.push(("description", ev.description.trim().to_string().fit()));
        }
        if !ev.location.trim().is_empty() {
            pairs.push(("location", ev.location.trim().to_string().fit()));
            let place_node = make_assoc([
                ("type", fit!("Place")),
                ("id", format!("place_{uid_hash}").fit()),
                ("name", ev.location.trim().to_string().fit()),
            ]);
            pairs.push(("located_at", place_node));
        }
        if !ev.url.trim().is_empty() {
            pairs.push(("url", ev.url.trim().to_string().fit()));
        }
        if ev.start_epoch_ms != 0 {
            let start_iso = epoch_ms_to_iso_utc(ev.start_epoch_ms, ev.is_all_day);
            pairs.push(("start_epoch_ms", Item::Int(ev.start_epoch_ms)));
            pairs.push(("start_time", start_iso.clone().fit()));
            let end_iso = if let Some(end_ms) = ev.end_epoch_ms {
                let ei = epoch_ms_to_iso_utc(end_ms, ev.is_all_day);
                pairs.push(("end_epoch_ms", Item::Int(end_ms)));
                pairs.push(("end_time", ei.clone().fit()));
                if end_ms >= ev.start_epoch_ms {
                    pairs.push(("duration_seconds", Item::Int((end_ms - ev.start_epoch_ms) / 1000)));
                }
                ei
            } else {
                start_iso.clone()
            };
            pairs.push((
                "time_range",
                make_assoc([("start", start_iso.fit()), ("end", end_iso.fit())]),
            ));
        }

        if let Some(ref raw_rr) = ev.rrule {
            if !raw_rr.trim().is_empty() {
                if let Some((_rid, rrule_node, clean_raw)) =
                    rrule_display_and_cadence(uid_hash, raw_rr)
                {
                    pairs.push(("rrule_raw", clean_raw.fit()));
                    pairs.push(("repeats_with", rrule_node));
                }
            }
        }

        if !ev.reminder_minutes.is_empty() {
            let mut rem_refs = Vec::new();
            for mins in &ev.reminder_minutes {
                let rem_id = format!("reminder_{mins}m");
                shared_reminders.entry(rem_id.clone()).or_insert_with(|| {
                    make_assoc([
                        ("type", fit!("EventReminder")),
                        ("id", rem_id.clone().fit()),
                        ("name", format!("{mins} minutes before").fit()),
                        ("minutes_before", Item::Int(*mins as i64)),
                        ("method", "display".to_string().fit()),
                    ])
                });
                rem_refs.push(make_ref_item(&rem_id));
            }
            if !rem_refs.is_empty() {
                pairs.push(("has_reminder", List::derive_iter(rem_refs).fit()));
            }
        }

        if let Some(ref org) = ev.organizer {
            let refs = build_participant_refs(org, &mut shared_emails, &mut shared_persons);
            if !refs.is_empty() {
                pairs.push(("organized_by", List::derive_iter(refs).fit()));
            }
        }

        if !ev.attendees.is_empty() {
            let mut att_refs = Vec::new();
            for att in &ev.attendees {
                att_refs.extend(build_participant_refs(
                    att,
                    &mut shared_emails,
                    &mut shared_persons,
                ));
            }
            if !att_refs.is_empty() {
                pairs.push(("has_attendee", List::derive_iter(att_refs).fit()));
            }
        }

        entries.insert(ev_id, make_assoc(pairs));
    }

    for (k, v) in shared_reminders {
        entries.entry(k).or_insert(v);
    }
    for (k, v) in shared_emails {
        entries.entry(k).or_insert(v);
    }
    for (k, v) in shared_persons {
        entries.entry(k).or_insert(v);
    }

    assoc::Association::derive_iter(
        entries
            .into_iter()
            .filter_map(|(k, v)| assoc::KeyItem::try_derive(k.as_str()).ok().map(|ki| (ki, v))),
    )
    .fit()
}

pub fn native_calendar_to_graph(
    calendars: &[NativeCalendarRecord],
    events: &[NativeCalendarEventRecord],
) -> ParsedCalendarGraph {
    let mut primary_events = Vec::new();
    let mut all_events = Vec::new();
    let mut seen_nodes: HashSet<String> = HashSet::new();
    let mut seen_edges: HashSet<(String, String, String)> = HashSet::new();
    let mut cal_id_by_source: HashMap<String, String> = HashMap::new();

    for cal in calendars {
        let cal_name = if cal.name.trim().is_empty() {
            "Calendar"
        } else {
            cal.name.trim()
        };
        let cal_id = format!("calendar_{}", slugify(cal_name));
        if !cal.source_id.trim().is_empty() {
            cal_id_by_source.insert(cal.source_id.trim().to_string(), cal_id.clone());
        }
        if seen_nodes.insert(cal_id.clone()) {
            let mut pairs = vec![
                ("type", fit!("Calendar")),
                ("id", cal_id.fit()),
                ("name", cal_name.to_string().fit()),
                ("is_primary", cal.is_primary.fit()),
            ];
            if let Some(ref c) = cal.color {
                if !c.trim().is_empty() {
                    pairs.push(("color", c.trim().to_string().fit()));
                }
            }
            if !cal.description.trim().is_empty() {
                pairs.push(("description", cal.description.trim().to_string().fit()));
            }
            all_events.push(make_assoc(pairs));
        }
    }

    for (idx, ev) in events.iter().enumerate() {
        let cal_name = if ev.calendar_name.trim().is_empty() {
            "Primary Calendar"
        } else {
            ev.calendar_name.trim()
        };
        let cal_id = cal_id_by_source
            .get(ev.calendar_source_id.trim())
            .cloned()
            .unwrap_or_else(|| format!("calendar_{}", slugify(cal_name)));
        if seen_nodes.insert(cal_id.clone()) {
            all_events.push(make_assoc([
                ("type", fit!("Calendar")),
                ("id", cal_id.clone().fit()),
                ("name", cal_name.to_string().fit()),
                ("is_primary", (cal_name == "Primary Calendar").fit()),
            ]));
        }

        let ev_id = event_id_for_record(ev, idx);
        let uid_hash = ev_id.strip_prefix("cal_event_").unwrap_or(&ev_id);
        let title = if ev.title.trim().is_empty() {
            "Untitled Event"
        } else {
            ev.title.trim()
        };
        let status = if ev.status.trim().is_empty() {
            "CONFIRMED"
        } else {
            ev.status.trim()
        };

        let mut ev_pairs = vec![
            ("type", fit!("CalendarEvent")),
            ("id", ev_id.clone().fit()),
            ("name", title.to_string().fit()),
            ("title", title.to_string().fit()),
            ("status", status.to_ascii_uppercase().fit()),
            ("is_all_day", ev.is_all_day.fit()),
        ];
        if !ev.description.trim().is_empty() {
            ev_pairs.push(("description", ev.description.trim().to_string().fit()));
        }
        if !ev.location.trim().is_empty() {
            ev_pairs.push(("location", ev.location.trim().to_string().fit()));
        }
        if !ev.url.trim().is_empty() {
            ev_pairs.push(("url", ev.url.trim().to_string().fit()));
        }
        if ev.start_epoch_ms != 0 {
            let start_iso = epoch_ms_to_iso_utc(ev.start_epoch_ms, ev.is_all_day);
            ev_pairs.push(("start_epoch_ms", Item::Int(ev.start_epoch_ms)));
            ev_pairs.push(("start_time", start_iso.clone().fit()));
            let end_iso = if let Some(end_ms) = ev.end_epoch_ms {
                let ei = epoch_ms_to_iso_utc(end_ms, ev.is_all_day);
                ev_pairs.push(("end_epoch_ms", Item::Int(end_ms)));
                ev_pairs.push(("end_time", ei.clone().fit()));
                if end_ms >= ev.start_epoch_ms {
                    ev_pairs.push(("duration_seconds", Item::Int((end_ms - ev.start_epoch_ms) / 1000)));
                }
                ei
            } else {
                start_iso.clone()
            };
            ev_pairs.push((
                "time_range",
                make_assoc([("start", start_iso.fit()), ("end", end_iso.fit())]),
            ));
        }
        if let Some(ref rr) = ev.rrule {
            if !rr.trim().is_empty() {
                ev_pairs.push(("rrule_raw", rr.trim().to_string().fit()));
            }
        }
        let ics = native_event_to_ics(ev);
        let mut primary_pairs = ev_pairs.clone();
        primary_pairs.push(("ics", ics.fit()));
        primary_events.push(make_assoc(primary_pairs));

        if seen_nodes.insert(ev_id.clone()) {
            all_events.push(make_assoc(ev_pairs));
        }
        if seen_edges.insert((ev_id.clone(), "part_of".to_string(), cal_id.clone())) {
            all_events.push(make_edge(&ev_id, "part_of", &cal_id));
        }

        if let Some(ref raw_rr) = ev.rrule {
            if let Some(rr) = parse_rrule(raw_rr) {
                let rrule_id = format!("rrule_{uid_hash}");
                let mut r_pairs = vec![("type", fit!("RecurrenceRule")), ("id", rrule_id.clone().fit())];
                if let Some(c) = rr.count {
                    r_pairs.push(("count", Item::Int(c)));
                }
                if let Some(ref u) = rr.until {
                    r_pairs.push(("until", u.clone().fit()));
                }
                let (cadence_id, cadence_desc) = if !rr.by_day.is_empty() {
                    let mut codes = rr.by_day;
                    codes.sort_by_key(|c| day_code_info(c).map(|x| x.2).unwrap_or(99));
                    let day_names: Vec<&str> =
                        codes.iter().filter_map(|c| day_code_info(c).map(|x| x.0)).collect();
                    let slug_days = codes
                        .iter()
                        .map(|c| c.to_ascii_lowercase())
                        .collect::<Vec<_>>()
                        .join("_");
                    let pattern_id = format!("weekday_recurrence_{slug_days}");
                    let pattern_name = day_names.join(", ");
                    if seen_nodes.insert(pattern_id.clone()) {
                        all_events.push(make_assoc([
                            ("type", fit!("WeekdayRecurrence")),
                            ("id", pattern_id.clone().fit()),
                            ("name", pattern_name.clone().fit()),
                        ]));
                    }
                    for code in &codes {
                        if let Some((d_name, d_id, d_num)) = day_code_info(code) {
                            if seen_nodes.insert(d_id.to_string()) {
                                all_events.push(make_assoc([
                                    ("type", fit!("DayOfWeek")),
                                    ("id", d_id.to_string().fit()),
                                    ("name", d_name.to_string().fit()),
                                    ("iso_code", code.clone().fit()),
                                    ("day_number", Item::Int(d_num)),
                                ]));
                            }
                            if seen_edges.insert((
                                d_id.to_string(),
                                "part_of".to_string(),
                                pattern_id.clone(),
                            )) {
                                all_events.push(make_edge(d_id, "part_of", &pattern_id));
                            }
                        }
                    }
                    (pattern_id, pattern_name)
                } else {
                    let (unit_name, unit_id) = freq_unit_info(&rr.freq);
                    if seen_nodes.insert(unit_id.to_string()) {
                        all_events.push(make_assoc([
                            ("type", fit!("TimeUnit")),
                            ("id", unit_id.to_string().fit()),
                            ("name", unit_name.to_string().fit()),
                        ]));
                    }
                    let int_id = if rr.interval == 1 {
                        format!("interval_1_{unit_name}")
                    } else {
                        format!("interval_{}_{}s", rr.interval, unit_name)
                    };
                    let int_name = if rr.interval == 1 {
                        format!("1 {unit_name}")
                    } else {
                        format!("{} {}s", rr.interval, unit_name)
                    };
                    if seen_nodes.insert(int_id.clone()) {
                        all_events.push(make_assoc([
                            ("type", fit!("TimeInterval")),
                            ("id", int_id.clone().fit()),
                            ("name", int_name.clone().fit()),
                            ("amount", Item::Int(rr.interval)),
                            ("unit", unit_name.to_string().fit()),
                        ]));
                    }
                    if seen_edges.insert((int_id.clone(), "has_unit".to_string(), unit_id.to_string())) {
                        all_events.push(make_edge(&int_id, "has_unit", unit_id));
                    }
                    (int_id, int_name)
                };
                let suffix = if let Some(c) = rr.count {
                    format!(" (x{c})")
                } else if let Some(ref u) = rr.until {
                    let date_part: String = u.chars().take(10).collect();
                    format!(" (until {date_part})")
                } else {
                    String::new()
                };
                r_pairs.push(("name", format!("Repeats every {cadence_desc}{suffix}").fit()));
                if seen_nodes.insert(rrule_id.clone()) {
                    all_events.push(make_assoc(r_pairs));
                }
                if seen_edges.insert((ev_id.clone(), "repeats_with".to_string(), rrule_id.clone())) {
                    all_events.push(make_edge(&ev_id, "repeats_with", &rrule_id));
                }
                if seen_edges.insert((rrule_id.clone(), "every".to_string(), cadence_id.clone())) {
                    all_events.push(make_edge(&rrule_id, "every", &cadence_id));
                }
            }
        }

        for mins in &ev.reminder_minutes {
            let rem_id = format!("reminder_{mins}m");
            if seen_nodes.insert(rem_id.clone()) {
                all_events.push(make_assoc([
                    ("type", fit!("EventReminder")),
                    ("id", rem_id.clone().fit()),
                    ("name", format!("{mins} minutes before").fit()),
                    ("minutes_before", Item::Int(*mins as i64)),
                    ("method", "display".to_string().fit()),
                ]));
            }
            if seen_edges.insert((ev_id.clone(), "has_reminder".to_string(), rem_id.clone())) {
                all_events.push(make_edge(&ev_id, "has_reminder", &rem_id));
            }
        }

        if !ev.location.trim().is_empty() {
            let place_id = format!("place_{uid_hash}");
            if seen_nodes.insert(place_id.clone()) {
                all_events.push(make_assoc([
                    ("type", fit!("Place")),
                    ("id", place_id.clone().fit()),
                    ("name", ev.location.trim().to_string().fit()),
                ]));
            }
            if seen_edges.insert((ev_id.clone(), "located_at".to_string(), place_id.clone())) {
                all_events.push(make_edge(&ev_id, "located_at", &place_id));
            }
        }

        let mut emit_participant = |p: &NativeAttendeeField, rel: &str| {
            let email_clean = p.email.trim().to_lowercase();
            let name_clean = p.name.trim();
            let person_id = if !name_clean.is_empty() {
                let pid = format!("person_{}", slugify(name_clean));
                if seen_nodes.insert(pid.clone()) {
                    let mut parts = name_clean.splitn(2, char::is_whitespace);
                    let first = parts.next().unwrap_or(name_clean).to_string();
                    let last = parts.next().unwrap_or("").trim().to_string();
                    let mut pairs = vec![
                        ("type", fit!("Person")),
                        ("id", pid.clone().fit()),
                        ("name", name_clean.to_string().fit()),
                        ("first_name", first.fit()),
                    ];
                    if !last.is_empty() {
                        pairs.push(("last_name", last.fit()));
                    }
                    all_events.push(make_assoc(pairs));
                }
                if seen_edges.insert((ev_id.clone(), rel.to_string(), pid.clone())) {
                    all_events.push(make_edge(&ev_id, rel, &pid));
                }
                Some(pid)
            } else {
                None
            };
            if let Some((local_part, domain_part)) = email_clean.split_once('@') {
                let email_id = format!("email_{}", slugify(&email_clean));
                let domain_id = format!("domain_{}", slugify(domain_part));
                if seen_nodes.insert(email_id.clone()) {
                    all_events.push(make_assoc([
                        ("type", fit!("EmailAddress")),
                        ("id", email_id.clone().fit()),
                        ("name", email_clean.clone().fit()),
                        ("address", email_clean.clone().fit()),
                        ("local_part", local_part.to_string().fit()),
                        (
                            "display_name",
                            if !name_clean.is_empty() {
                                name_clean.to_string()
                            } else {
                                local_part.to_string()
                            }
                            .fit(),
                        ),
                    ]));
                }
                if seen_edges.insert((ev_id.clone(), rel.to_string(), email_id.clone())) {
                    all_events.push(make_edge(&ev_id, rel, &email_id));
                }
                if seen_nodes.insert(domain_id.clone()) {
                    all_events.push(make_assoc([
                        ("type", fit!("DomainName")),
                        ("id", domain_id.clone().fit()),
                        ("name", domain_part.to_string().fit()),
                        ("is_subdomain", (domain_part.matches('.').count() > 1).fit()),
                    ]));
                }
                if seen_edges.insert((email_id.clone(), "part_of".to_string(), domain_id.clone())) {
                    all_events.push(make_edge(&email_id, "part_of", &domain_id));
                }
                if let Some(ref pid) = person_id {
                    if seen_edges.insert((pid.clone(), "reachable_by".to_string(), email_id.clone())) {
                        all_events.push(make_edge(pid, "reachable_by", &email_id));
                    }
                }
            }
        };

        if let Some(ref org) = ev.organizer {
            emit_participant(org, "organized_by");
        }
        for att in &ev.attendees {
            emit_participant(att, "has_attendee");
        }
    }

    ParsedCalendarGraph {
        primary_events,
        all_graph_events: all_events,
    }
}

pub fn parse_ical_to_graph(raw_ics: &str) -> ParsedCalendarGraph {
    let (calendars, events) = parse_ical_to_native(raw_ics);
    native_calendar_to_graph(&calendars, &events)
}

/// Reconstructs a full `NativeCalendarEventRecord` and decomposed graph events from an
/// inline `CalendarEvent` item, an attached `ics` string, its `calendar_stream_id` substream,
/// or 1-hop `current_nodes`/`current_edges` rows in `subverse.db` (persona-scoped).
pub fn resolve_native_calendar_event_from_item_and_db(
    db_path: &Path,
    persona_root: Option<&str>,
    item: &Item,
) -> Option<(NativeCalendarEventRecord, Vec<Item>)> {
    let outer = extract_assoc_entries(item)?;
    let entries = if outer
        .get("type")
        .and_then(item_as_str)
        .is_some_and(|t| t.eq_ignore_ascii_case("message"))
    {
        outer.get("content").and_then(extract_assoc_entries)?
    } else {
        outer
    };
    let ty = entries.get("type").and_then(item_as_str)?;
    if !ty.eq_ignore_ascii_case("CalendarEvent") {
        return None;
    }

    let mut ev = if let Some(ics_raw) = entries.get("ics").and_then(item_as_str) {
        let (_, mut parsed) = parse_ical_to_native(&ics_raw);
        parsed.pop()
    } else {
        None
    }
    .unwrap_or(NativeCalendarEventRecord {
        source_id: String::new(),
        calendar_source_id: String::new(),
        calendar_name: String::new(),
        title: String::new(),
        description: String::new(),
        location: String::new(),
        url: String::new(),
        status: "CONFIRMED".to_string(),
        is_all_day: false,
        start_epoch_ms: 0,
        end_epoch_ms: None,
        rrule: None,
        reminder_minutes: Vec::new(),
        organizer: None,
        attendees: Vec::new(),
    });

    if let Some(id) = entries.get("source_id").or_else(|| entries.get("id")).and_then(item_as_str) {
        if ev.source_id.is_empty() && !id.trim().is_empty() {
            ev.source_id = id.trim().to_string();
        }
    }
    if let Some(title) = entries.get("title").or_else(|| entries.get("name")).and_then(item_as_str) {
        if ev.title.is_empty() && !title.trim().is_empty() {
            ev.title = title.trim().to_string();
        }
    }
    if ev.description.is_empty() {
        if let Some(d) = entries.get("description").and_then(item_as_str) {
            ev.description = d;
        }
    }
    if ev.location.is_empty() {
        if let Some(l) = entries.get("location").and_then(item_as_str) {
            ev.location = l;
        }
    }
    if ev.url.is_empty() {
        if let Some(u) = entries.get("url").and_then(item_as_str) {
            ev.url = u;
        }
    }
    if let Some(st) = entries.get("status").and_then(item_as_str) {
        if !st.trim().is_empty() {
            ev.status = st.trim().to_ascii_uppercase();
        }
    }
    if let Some(ad) = entries.get("is_all_day") {
        ev.is_all_day = item_as_bool(ad);
    }
    if ev.start_epoch_ms == 0 {
        if let Some(ms) = entries.get("start_epoch_ms").and_then(item_as_i64) {
            ev.start_epoch_ms = ms;
        } else if let Some(s) = entries.get("start_time").and_then(item_as_str) {
            if let Some((ms, inferred_ad)) = parse_datetime_to_epoch_ms(&s) {
                ev.start_epoch_ms = ms;
                if inferred_ad {
                    ev.is_all_day = true;
                }
            }
        }
    }
    if ev.end_epoch_ms.is_none() {
        if let Some(ms) = entries.get("end_epoch_ms").and_then(item_as_i64) {
            ev.end_epoch_ms = Some(ms);
        } else if let Some(s) = entries.get("end_time").and_then(item_as_str) {
            if let Some((ms, _)) = parse_datetime_to_epoch_ms(&s) {
                ev.end_epoch_ms = Some(ms);
            }
        }
    }
    if ev.rrule.is_none() {
        if let Some(rr) = entries.get("rrule_raw").or_else(|| entries.get("rrule")).and_then(item_as_str) {
            if !rr.trim().is_empty() {
                ev.rrule = Some(rr.trim().to_string());
            }
        }
    }

    let event_node_id = entries.get("id").and_then(item_as_str).unwrap_or_default();
    let cal_stream_id = entries.get("calendar_stream_id").and_then(item_as_str);

    if let Ok(shared) = kcats_db::open_shared_store(db_path) {
        {
        let store = kcats_db::lock_shared_store(&shared);
            let conn = store.connection();
            let stream_allowed = |sid: &str| -> bool {
                match persona_root.map(str::trim).filter(|s| !s.is_empty()) {
                    None => true,
                    Some(p) => store.persona_has_stream(p, sid).unwrap_or(false),
                }
            };

            let mut target_id = event_node_id.clone();
            if let Some(ref csid) = cal_stream_id {
                if stream_allowed(csid) {
                    if let Ok(mut stmt) = conn.prepare(
                        "SELECT id, name, properties FROM current_nodes WHERE _stream_id = ?1 AND type = 'CalendarEvent' LIMIT 1",
                    ) {
                        if let Ok(Some((id, name, props_raw))) = stmt
                            .query_row([csid], |r| {
                                Ok((
                                    r.get::<_, String>(0)?,
                                    r.get::<_, String>(1)?,
                                    r.get::<_, String>(2)?,
                                ))
                            })
                            .map(Some)
                        {
                            target_id = id;
                            if ev.title.is_empty() {
                                ev.title = name;
                            }
                            if let Ok(props) = serde_json::from_str::<serde_json::Value>(&props_raw) {
                                fill_event_from_json_props(&mut ev, &props);
                            }
                        }
                    }
                }
            }

            if !target_id.is_empty() {
                let mut edge_rows: Vec<(String, String, String, String, String)> = Vec::new();
                if let Some(ref csid) = cal_stream_id {
                    if stream_allowed(csid) {
                        if let Ok(mut stmt) = conn.prepare(
                            "SELECT e.relation, n.id, n.type, n.name, n.properties
                             FROM current_edges e
                             JOIN current_nodes n ON n.id = e.target_id AND n._stream_id = e._stream_id
                             WHERE e._stream_id = ?1 AND e.source_id = ?2",
                        ) {
                            if let Ok(rows) = stmt.query_map([csid.as_str(), target_id.as_str()], |r| {
                                Ok((
                                    r.get::<_, String>(0)?,
                                    r.get::<_, String>(1)?,
                                    r.get::<_, String>(2)?,
                                    r.get::<_, String>(3)?,
                                    r.get::<_, String>(4)?,
                                ))
                            }) {
                                edge_rows.extend(rows.flatten());
                            }
                        }
                    }
                }
                if edge_rows.is_empty() {
                    if let Ok(mut stmt) = conn.prepare(
                        "SELECT e.relation, n.id, n.type, n.name, n.properties, e._stream_id
                         FROM current_edges e
                         JOIN current_nodes n ON n.id = e.target_id
                         WHERE e.source_id = ?1",
                    ) {
                        if let Ok(rows) = stmt.query_map([target_id.as_str()], |r| {
                            Ok((
                                r.get::<_, String>(0)?,
                                r.get::<_, String>(1)?,
                                r.get::<_, String>(2)?,
                                r.get::<_, String>(3)?,
                                r.get::<_, String>(4)?,
                                r.get::<_, String>(5)?,
                            ))
                        }) {
                            for (rel, nid, nty, nname, nprops, sid) in rows.flatten() {
                                if stream_allowed(&sid) {
                                    edge_rows.push((rel, nid, nty, nname, nprops));
                                }
                            }
                        }
                    }
                }

                let mut seen_att_email: HashSet<String> = ev
                    .attendees
                    .iter()
                    .map(|a| a.email.to_lowercase())
                    .filter(|s| !s.is_empty())
                    .collect();
                for (rel, _nid, nty, nname, nprops_raw) in edge_rows {
                    let props: serde_json::Value =
                        serde_json::from_str(&nprops_raw).unwrap_or(serde_json::Value::Null);
                    match rel.as_str() {
                        "part_of" if nty == "Calendar" && ev.calendar_name.is_empty() => {
                            ev.calendar_name = nname;
                        }
                        "located_at" if nty == "Place" && ev.location.is_empty() => {
                            ev.location = nname;
                        }
                        "has_reminder" if nty == "EventReminder" => {
                            if let Some(m) = props.get("minutes_before").and_then(|v| v.as_i64()) {
                                let mu = m.max(0) as u32;
                                if !ev.reminder_minutes.contains(&mu) {
                                    ev.reminder_minutes.push(mu);
                                }
                            }
                        }
                        "organized_by" => {
                            if ev.organizer.is_none() {
                                if nty == "EmailAddress" {
                                    let em = props
                                        .get("address")
                                        .and_then(|v| v.as_str())
                                        .unwrap_or(&nname)
                                        .to_string();
                                    let dn = props
                                        .get("display_name")
                                        .and_then(|v| v.as_str())
                                        .unwrap_or("")
                                        .to_string();
                                    ev.organizer = Some(NativeAttendeeField {
                                        name: dn,
                                        email: em,
                                        status: "ACCEPTED".to_string(),
                                        is_organizer: true,
                                    });
                                } else if nty == "Person" {
                                    let em = props
                                        .get("email")
                                        .and_then(|v| v.as_str())
                                        .unwrap_or("")
                                        .to_string();
                                    ev.organizer = Some(NativeAttendeeField {
                                        name: nname,
                                        email: em,
                                        status: "ACCEPTED".to_string(),
                                        is_organizer: true,
                                    });
                                }
                            }
                        }
                        "has_attendee" => {
                            if nty == "EmailAddress" {
                                let em = props
                                    .get("address")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or(&nname)
                                    .to_lowercase();
                                if !em.is_empty() && seen_att_email.insert(em.clone()) {
                                    let dn = props
                                        .get("display_name")
                                        .and_then(|v| v.as_str())
                                        .unwrap_or("")
                                        .to_string();
                                    ev.attendees.push(NativeAttendeeField {
                                        name: dn,
                                        email: em,
                                        status: "NEEDS-ACTION".to_string(),
                                        is_organizer: false,
                                    });
                                }
                            } else if nty == "Person" {
                                let em = props
                                    .get("email")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("")
                                    .to_lowercase();
                                let already = (!em.is_empty() && seen_att_email.contains(&em))
                                    || ev.attendees.iter().any(|a| a.name.eq_ignore_ascii_case(&nname));
                                if !already {
                                    if !em.is_empty() {
                                        seen_att_email.insert(em.clone());
                                    }
                                    ev.attendees.push(NativeAttendeeField {
                                        name: nname,
                                        email: em,
                                        status: "NEEDS-ACTION".to_string(),
                                        is_organizer: false,
                                    });
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    if ev.title.trim().is_empty() {
        ev.title = "Untitled Event".to_string();
    }
    if ev.calendar_name.trim().is_empty() {
        ev.calendar_name = "Primary Calendar".to_string();
    }
    let cal_list = vec![NativeCalendarRecord {
        source_id: format!("calendar_{}", slugify(&ev.calendar_name)),
        name: ev.calendar_name.clone(),
        color: None,
        is_primary: true,
        description: String::new(),
    }];
    let graph = native_calendar_to_graph(&cal_list, std::slice::from_ref(&ev));
    Some((ev, graph.all_graph_events))
}

fn fill_event_from_json_props(ev: &mut NativeCalendarEventRecord, props: &serde_json::Value) {
    if ev.description.is_empty() {
        if let Some(s) = props.get("description").and_then(|v| v.as_str()) {
            ev.description = s.to_string();
        }
    }
    if ev.location.is_empty() {
        if let Some(s) = props.get("location").and_then(|v| v.as_str()) {
            ev.location = s.to_string();
        }
    }
    if ev.url.is_empty() {
        if let Some(s) = props.get("url").and_then(|v| v.as_str()) {
            ev.url = s.to_string();
        }
    }
    if let Some(s) = props.get("status").and_then(|v| v.as_str()) {
        if !s.is_empty() {
            ev.status = s.to_ascii_uppercase();
        }
    }
    if let Some(b) = props.get("is_all_day").and_then(|v| v.as_bool()) {
        ev.is_all_day = b;
    }
    if ev.start_epoch_ms == 0 {
        if let Some(ms) = props.get("start_epoch_ms").and_then(|v| v.as_i64()) {
            ev.start_epoch_ms = ms;
        } else if let Some(s) = props.get("start_time").and_then(|v| v.as_str()) {
            if let Some((ms, _)) = parse_datetime_to_epoch_ms(s) {
                ev.start_epoch_ms = ms;
            }
        }
    }
    if ev.end_epoch_ms.is_none() {
        if let Some(ms) = props.get("end_epoch_ms").and_then(|v| v.as_i64()) {
            ev.end_epoch_ms = Some(ms);
        } else if let Some(s) = props.get("end_time").and_then(|v| v.as_str()) {
            if let Some((ms, _)) = parse_datetime_to_epoch_ms(s) {
                ev.end_epoch_ms = Some(ms);
            }
        }
    }
    if ev.rrule.is_none() {
        if let Some(s) = props.get("rrule_raw").and_then(|v| v.as_str()) {
            if !s.is_empty() {
                ev.rrule = Some(s.to_string());
            }
        }
    }
}
