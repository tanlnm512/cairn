//! Timestamp parsing and age formatting.

pub(super) fn now_epoch() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// Epoch seconds from an epoch float or ISO-8601 string; None when unparseable.
pub fn parse_ts(value: &str) -> Option<f64> {
    if let Ok(epoch) = value.parse::<f64>() {
        return Some(epoch);
    }
    parse_iso(value)
}

pub(super) fn parse_iso(value: &str) -> Option<f64> {
    let value = value.trim();
    let (date_part, rest) = value.split_once('T').or_else(|| value.split_once(' '))?;
    let mut date = date_part.split('-');
    let year: i64 = date.next()?.parse().ok()?;
    let month: u32 = date.next()?.parse().ok()?;
    let day: u32 = date.next()?.parse().ok()?;
    let (time_part, offset) = split_offset(rest);
    let mut time = time_part.split(':');
    let hour: i64 = time.next()?.parse().ok()?;
    let minute: i64 = time.next()?.parse().ok()?;
    let sec_text = time.next().unwrap_or("0");
    let (sec_text, fraction) = match sec_text.split_once('.') {
        Some((s, f)) => (s, f),
        None => (sec_text, ""),
    };
    let sec: i64 = sec_text.parse().ok()?;
    let micros: u32 = if fraction.is_empty() {
        0
    } else {
        let padded = format!("{:<06}", &fraction[..fraction.len().min(6)]);
        padded.parse().unwrap_or(0)
    };
    let days = days_from_civil(year, month, day);
    let mut epoch = days * 86400 + hour * 3600 + minute * 60 + sec;
    match offset {
        Offset::Utc => {}
        Offset::Hours(sign, hours, minutes) => {
            epoch -= sign * (hours * 3600 + minutes * 60);
        }
    }
    Some(epoch as f64 + micros as f64 / 1e6)
}

enum Offset {
    Utc,
    Hours(i64, i64, i64),
}

fn split_offset(rest: &str) -> (&str, Offset) {
    if let Some(stripped) = rest.strip_suffix('Z').or_else(|| rest.strip_suffix('z')) {
        return (stripped, Offset::Utc);
    }
    if let Some(sign_pos) = rest.rfind(['+', '-']) {
        let (time, off) = rest.split_at(sign_pos);
        let sign = if off.starts_with('-') { -1 } else { 1 };
        let digits: String = off[1..].chars().filter(|c| c.is_ascii_digit()).collect();
        if digits.len() == 4
            && let (Ok(h), Ok(m)) = (digits[..2].parse::<i64>(), digits[2..].parse::<i64>())
        {
            return (time, Offset::Hours(sign, h, m));
        }
        if digits.len() == 2
            && let Ok(h) = digits.parse::<i64>()
        {
            return (time, Offset::Hours(sign, h, 0));
        }
    }
    (rest, Offset::Utc)
}

/// Howard Hinnant's civil-to-days (inverse of the build crate's days-to-civil).
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = ((m + 9) % 12) as i64;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Human-readable age of `ts` relative to `now` ('3d old', '2h old').
pub(super) fn age_str(now: f64, ts: Option<&str>) -> String {
    let Some(ts) = ts.and_then(parse_ts) else {
        return "age unknown".to_string();
    };
    let secs = (now - ts) as i64;
    if secs < 0 {
        return "just now".to_string();
    }
    if secs >= 86_400 {
        return format!("{}d old", secs / 86_400);
    }
    if secs >= 3_600 {
        return format!("{}h old", secs / 3_600);
    }
    if secs >= 60 {
        return format!("{}m old", secs / 60);
    }
    format!("{secs}s old")
}
