//! Memory sharing across agents and overlap checks.

use rusqlite::Connection;

use super::bundle::Bundle;
use super::memory::{get_memory, in_memory_dir, rel_cid, validate_agent_id};
use super::util::{ToolError, err, format_iso_utc, iso_utc_now};

/// Validate that every symbol entry is a non-empty string.
fn validate_symbols(symbols: &[String]) -> Result<(), ToolError> {
    if symbols.iter().any(String::is_empty) {
        return err("symbols must be non-empty strings");
    }
    Ok(())
}

/// Validate a memory id for sharing: a bundle-relative `memory/…` concept id.
fn validate_memory_id(memory_id: &str) -> Result<String, ToolError> {
    let id = memory_id.trim();
    if !in_memory_dir(id) || id.ends_with('/') || id.ends_with(".md") || id.contains("..") {
        return err(format!(
            "memory id must be a bundle-relative memory/ concept id, got {memory_id:?}"
        ));
    }
    Ok(id.to_string())
}

/// Record idempotent share rows; returns the inserted count.
pub fn share_memory(
    bundle: &Bundle,
    agent_id: &str,
    symbols: &[String],
    memory_id: Option<&str>,
    conn: &Connection,
) -> Result<i64, ToolError> {
    validate_agent_id(agent_id)?;
    validate_symbols(symbols)?;
    let memory_id = match memory_id {
        Some(raw) => {
            let id = validate_memory_id(raw)?;
            let concept = get_memory(bundle, &id)?
                .ok_or_else(|| ToolError(format!("memory not found: '{raw}'")))?;
            let rel = rel_cid(bundle, &concept.concept_id);
            Some(validate_memory_id(&rel)?)
        }
        None => None,
    };
    let ts = iso_utc_now();
    let mut inserted = 0i64;
    for symbol in symbols {
        let n = conn
            .execute(
                "INSERT INTO agent_symbols (agent_id, symbol, memory_id, kind, ts) \
                 SELECT ?, ?, ?, 'share', ? \
                 WHERE NOT EXISTS (\
                 SELECT 1 FROM agent_symbols \
                 WHERE agent_id = ? AND symbol = ? AND memory_id IS ? AND kind = 'share')",
                rusqlite::params![agent_id, symbol, memory_id, ts, agent_id, symbol, memory_id],
            )
            .map_err(|e| ToolError(e.to_string()))?;
        inserted += n as i64;
    }
    Ok(inserted)
}

/// One other-agent activity row (`check_overlap` row).
pub struct OverlapRow {
    pub agent_id: String,
    pub symbol: String,
    pub kind: String,
    pub ts: String,
}

/// Other agents' recent activity on the validated symbols.
pub fn check_overlap(
    agent_id: &str,
    symbols: &[String],
    conn: &Connection,
    recency_days: i64,
) -> Result<Vec<OverlapRow>, ToolError> {
    validate_agent_id(agent_id)?;
    validate_symbols(symbols)?;
    if recency_days < 1 {
        return err("recency_days must be at least 1");
    }
    if symbols.is_empty() {
        return Ok(Vec::new());
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let cutoff = format_iso_utc(now - recency_days * 86_400);
    let placeholders = vec!["?"; symbols.len()].join(",");
    let sql = format!(
        "SELECT agent_id, symbol, kind, ts FROM agent_symbols \
         WHERE agent_id <> ? AND symbol IN ({placeholders}) AND ts >= ? \
         ORDER BY symbol, ts, agent_id"
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| ToolError(e.to_string()))?;
    let rows = stmt
        .query_map(
            rusqlite::params_from_iter(
                std::iter::once(agent_id)
                    .chain(symbols.iter().map(String::as_str))
                    .chain(std::iter::once(cutoff.as_str())),
            ),
            |r| {
                Ok(OverlapRow {
                    agent_id: r.get(0)?,
                    symbol: r.get(1)?,
                    kind: r.get(2)?,
                    ts: r.get(3)?,
                })
            },
        )
        .map_err(|e| ToolError(e.to_string()))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| ToolError(e.to_string()))?;
    Ok(rows)
}
