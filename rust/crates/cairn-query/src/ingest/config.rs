//! Ingest config loading and error-text helpers.

use std::path::Path;

use serde_json::Value;

use crate::textfmt::os_error_text;

/// Workspace overrides layered over the ingest built-in defaults.
#[derive(Debug, Clone, Default)]
pub struct IngestConfig {
    pub classification: Vec<(String, String)>,
    pub skip_add: Vec<String>,
    pub skip_disable: Vec<String>,
}

fn utf8_lead_len(b: u8) -> Option<usize> {
    match b {
        0x00..=0x7F => Some(1),
        0xC2..=0xDF => Some(2),
        0xE0..=0xEF => Some(3),
        0xF0..=0xF4 => Some(4),
        _ => None,
    }
}

/// UnicodeDecodeError-style message for non-UTF-8 bytes; None when valid.
pub(super) fn utf8_decode_error_text(bytes: &[u8]) -> Option<String> {
    let prefix = |start: usize, end: usize, reason: &str| -> String {
        if start == end {
            format!(
                "'utf-8' codec can't decode byte 0x{:02x} in position {start}: {reason}",
                bytes[start]
            )
        } else {
            format!("'utf-8' codec can't decode bytes in position {start}-{end}: {reason}")
        }
    };
    let mut i = 0;
    while i < bytes.len() {
        let lead = bytes[i];
        let Some(len) = utf8_lead_len(lead) else {
            return Some(prefix(i, i, "invalid start byte"));
        };
        if len == 1 {
            i += 1;
            continue;
        }
        let mut consumed_end = i;
        for k in 1..len {
            let Some(&c) = bytes.get(i + k) else {
                return Some(prefix(i, consumed_end, "unexpected end of data"));
            };
            if c & 0xC0 != 0x80 {
                return Some(prefix(i, consumed_end, "invalid continuation byte"));
            }
            consumed_end = i + k;
        }
        // Structurally complete but overlong, surrogate, or past U+10FFFF.
        let b1 = bytes[i + 1];
        if (lead == 0xE0 && b1 < 0xA0)
            || (lead == 0xED && b1 >= 0xA0)
            || (lead == 0xF0 && b1 < 0x90)
            || (lead == 0xF4 && b1 > 0x8F)
        {
            return Some(format!(
                "'utf-8' codec can't decode byte 0x{lead:02x} in position {i}: invalid continuation byte"
            ));
        }
        i += len;
    }
    None
}

/// JSONDecodeError-style text for the shapes serde reports the same
/// position on; other shapes keep serde's own wording.
pub(super) fn json_error_text(text: &str, e: &serde_json::Error) -> String {
    let raw = e.to_string();
    let head = raw.split(" at ").next().unwrap_or("").to_string();
    let mut eof_shaped = false;
    let message = match head.as_str() {
        "expected value" => Some("Expecting value"),
        "trailing characters" => Some("Extra data"),
        "key must be a string" => Some("Expecting property name enclosed in double quotes"),
        "EOF while parsing a value" | "expected ident" => {
            eof_shaped = true;
            Some("Expecting value")
        }
        "EOF while parsing an object" => {
            eof_shaped = true;
            Some("Expecting property name enclosed in double quotes")
        }
        _ => None,
    };
    let Some(message) = message else {
        return raw;
    };
    let at = |line_no: usize, byte_column: usize| -> usize {
        let mut byte = 0usize;
        for (i, line) in text.split('\n').enumerate() {
            if i + 1 == line_no {
                byte += byte_column.saturating_sub(1).min(line.len());
                break;
            }
            byte += line.len() + 1;
        }
        let mut boundary = byte.min(text.len());
        while boundary > 0 && !text.is_char_boundary(boundary) {
            boundary -= 1;
        }
        boundary
    };
    if eof_shaped {
        // EOF is always on the last line; an unfinished identifier is rejected
        // at its start, anything else stops after the last consumed character.
        let last = text.lines().next_back().unwrap_or("");
        let trimmed = last.trim_end_matches([' ', '\t', '\r']);
        let bytes = trimmed.as_bytes();
        let mut run_start = bytes.len();
        while run_start > 0
            && (bytes[run_start - 1].is_ascii_alphanumeric()
                || bytes[run_start - 1] == b'_'
                || bytes[run_start - 1] == b'-')
        {
            run_start -= 1;
        }
        let chars_before_last = text.chars().count() - last.chars().count();
        let line_no = text.lines().count().max(1);
        if run_start < bytes.len() {
            if bytes[run_start].is_ascii_digit() {
                return raw;
            }
            let in_line = trimmed[..run_start].chars().count();
            return format!(
                "{message}: line {line_no} column {} (char {})",
                in_line + 1,
                chars_before_last + in_line
            );
        }
        return format!(
            "{message}: line {line_no} column {} (char {})",
            last.chars().count() + 1,
            text.chars().count()
        );
    }
    let boundary = at(e.line(), e.column());
    let chars = text[..boundary].chars().count();
    format!(
        "{message}: line {} column {} (char {chars})",
        e.line(),
        chars + 1
    )
}

/// Read the ingest section of the workspace's cairn.json; malformed content
/// yields warning lines.
pub fn load_ingest_config(workspace_root: &Path) -> IngestConfig {
    let (config, warnings) = ingest_config_with_warnings(workspace_root);
    for warning in &warnings {
        eprintln!("{warning}");
    }
    config
}

/// The pure loader behind `load_ingest_config` (warnings returned, not printed).
pub fn ingest_config_with_warnings(workspace_root: &Path) -> (IngestConfig, Vec<String>) {
    let mut warnings = Vec::new();
    let mut config = IngestConfig::default();
    let path = workspace_root.join("cairn.json");
    let shown = path.display().to_string();
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (config, warnings),
        Err(e) => {
            warnings.push(format!(
                "warning: {shown}: could not read ({}); ignoring config",
                os_error_text(&e, &shown)
            ));
            return (config, warnings);
        }
    };
    let text = match utf8_decode_error_text(&bytes) {
        Some(err) => {
            warnings.push(format!(
                "warning: {shown}: not valid UTF-8 ({err}); ignoring config"
            ));
            return (config, warnings);
        }
        None => String::from_utf8(bytes).unwrap_or_default(),
    };
    let raw = match serde_json::from_str::<Value>(&text) {
        Ok(raw) => raw,
        Err(e) => {
            warnings.push(format!(
                "warning: {shown}: invalid JSON ({}); ignoring config",
                json_error_text(&text, &e)
            ));
            return (config, warnings);
        }
    };
    let Some(obj) = raw.as_object() else {
        warnings.push(format!(
            "warning: {shown}: top-level JSON must be an object; ignoring config"
        ));
        return (config, warnings);
    };
    let Some(ingest) = obj.get("ingest").filter(|v| !v.is_null()) else {
        return (config, warnings);
    };
    let Some(ingest) = ingest.as_object() else {
        warnings.push(format!(
            "warning: {shown}: 'ingest' must be a JSON object; ignoring"
        ));
        return (config, warnings);
    };
    if let Some(rules) = ingest.get("classification").and_then(Value::as_object) {
        for (keyword, doc_type) in rules {
            let (keyword, doc_type) = (keyword.as_str(), doc_type.as_str());
            if let Some(doc_type) = doc_type {
                let (keyword, doc_type) = (keyword.trim(), doc_type.trim());
                if !keyword.is_empty() && !doc_type.is_empty() {
                    config
                        .classification
                        .push((keyword.to_lowercase(), doc_type.to_string()));
                }
            }
        }
    }
    if let Some(skip) = ingest.get("skip") {
        let strings = |v: Option<&Value>| -> Vec<String> {
            v.and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .filter(|s| !s.trim().is_empty())
                        .collect()
                })
                .unwrap_or_default()
        };
        config.skip_add = strings(skip.get("add"));
        config.skip_disable = strings(skip.get("disable"))
            .into_iter()
            .map(|c| c.to_lowercase())
            .collect();
    }
    (config, warnings)
}
