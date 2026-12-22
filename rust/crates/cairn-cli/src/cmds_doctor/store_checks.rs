//! Store-backed health checks: schema, embeddings, ann, freshness, parse errors, concurrency, tools, memory.

use std::path::{Path, PathBuf};

use rusqlite::Connection;
use serde_json::Value;

use crate::store_paths;

use super::clock::{age_str, now_epoch, parse_ts};
use super::{CheckResult, FAIL, PASS, WARN, query_i64, result};

const STALE_BUILD_DAYS: i64 = 7;
const MEMORY_REF_WINDOW_DAYS: i64 = 30;
const CONTENTION_WINDOW_DAYS: i64 = 7;
const TOOL_HEALTH_WINDOW_DAYS: i64 = 7;
const TOOL_ERROR_RATE_WARN: f64 = 0.10;
const TOOL_P95_LATENCY_MS_WARN: f64 = 5000.0;

pub(super) fn check_schema(conn: &Connection) -> CheckResult {
    match conn.query_row("PRAGMA quick_check", [], |row| row.get::<_, String>(0)) {
        Ok(verdict) if verdict == "ok" => {}
        Ok(verdict) => {
            return result(
                "schema",
                FAIL,
                format!("integrity check reported: {verdict}"),
                None,
            );
        }
        Err(e) => {
            return result("schema", FAIL, format!("integrity check failed: {e}"), None);
        }
    }
    let has_table = |name: &str| {
        conn.query_row(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1",
            [name],
            |_| Ok(true),
        )
        .unwrap_or(false)
    };
    if !has_table("schema_meta") {
        return result(
            "schema",
            FAIL,
            "not a cairn store: missing schema_meta table",
            Some("pass a cairn .kg store or run `cairn build` to initialize one".to_string()),
        );
    }
    let missing: Vec<&str> = ["repos", "files", "symbols", "edges"]
        .into_iter()
        .filter(|table| !has_table(table))
        .collect();
    if !missing.is_empty() {
        return result(
            "schema",
            FAIL,
            format!(
                "incomplete cairn schema: missing table(s) {}",
                missing.join(", ")
            ),
            Some("run `cairn build` to rebuild the store".to_string()),
        );
    }
    result("schema", PASS, "integrity ok", None)
}

pub(super) fn check_embeddings(conn: &Connection) -> CheckResult {
    use cairn_query::tools_search;
    let configured = tools_search::backend_name();
    if configured == "native" {
        return check_native_embeddings(conn);
    }
    let effective_hash = !matches!(
        tools_search::resolve_backend(&configured).0,
        tools_search::EffectiveBackend::Server
    );
    if effective_hash {
        return result(
            "embeddings",
            WARN,
            "hash backend active -- token-overlap vectors, retrieval degraded",
            Some(tools_search::install_hint()),
        );
    }
    result("embeddings", PASS, format!("backend: {configured}"), None)
}

/// Native facts in any build: feature state, model-cache state, row count.
fn check_native_embeddings(conn: &Connection) -> CheckResult {
    use cairn_query::tools_search;
    let native_rows = query_i64(
        conn,
        "SELECT COUNT(*) FROM embeddings WHERE model = ?1",
        &[&tools_search::NATIVE_MODEL.to_string()],
        0,
    );
    if !tools_search::native_feature_enabled() {
        return result(
            "embeddings",
            WARN,
            format!(
                "backend: native, feature not compiled ({native_rows} native embedding(s) in store)"
            ),
            Some(tools_search::native_feature_hint()),
        );
    }
    if tools_search::native_model_cached() {
        return result(
            "embeddings",
            PASS,
            format!("backend: native, model cached, {native_rows} native embedding(s)"),
            None,
        );
    }
    result(
        "embeddings",
        WARN,
        "backend: native, model not cached -- hash fallback in use, retrieval degraded",
        Some(
            "run CAIRN_EMBED_BACKEND=native cairn embed --download-model, then re-run cairn embed"
                .to_string(),
        ),
    )
}

pub(super) fn check_ann(conn: &Connection) -> CheckResult {
    use cairn_query::tools_search;
    use cairn_store::vec0::{self, VecSource};
    let configured =
        tools_search::config_value("CAIRN_ANN_BACKEND").unwrap_or_else(|| "sqlite-vec".to_string());
    if configured != "sqlite-vec" {
        return result(
            "ann",
            PASS,
            format!("disabled by config (CAIRN_ANN_BACKEND={configured}); brute-force scan in use"),
            None,
        );
    }
    let model = tools_search::semantic_env(None).model;
    let emb_n = query_i64(
        conn,
        "SELECT COUNT(*) FROM embeddings WHERE model = ?1",
        &[&model],
        0,
    );
    // An update that dropped embedding rows reports the debt as an event; a
    // fully dropped index would otherwise look like "never embedded".
    let debt = cairn_build::incremental::recorded_embed_debt(conn) as i64;
    if debt > 0 {
        let missing = if emb_n > 0 {
            query_i64(
                conn,
                "SELECT COUNT(*) FROM symbols s WHERE NOT EXISTS \
                 (SELECT 1 FROM embeddings e WHERE e.symbol_id = s.id AND e.model = ?1)",
                &[&model],
                debt,
            )
        } else {
            debt
        };
        if missing > 0 {
            return result(
                "ann",
                WARN,
                format!(
                    "{missing} symbol(s) awaiting embed for model '{model}' -- \
                     dropped by an update; invisible to semantic queries"
                ),
                Some("run `cairn embed`".to_string()),
            );
        }
    }
    if emb_n <= 0 {
        let other_emb_n = query_i64(
            conn,
            "SELECT COUNT(*) FROM embeddings WHERE model != ?1",
            &[&model],
            0,
        );
        if other_emb_n > 0 {
            let stamps = other_embedding_models(conn, &model);
            return result(
                "ann",
                WARN,
                format!(
                    "no embeddings for current model '{model}', but {other_emb_n} embedding(s) \
                     exist under stale model stamp(s): {}",
                    stamps.join(", ")
                ),
                Some("run `cairn embed` to re-embed for the configured model".to_string()),
            );
        }
        return result(
            "ann",
            PASS,
            "sqlite-vec available (no embeddings to index yet)",
            None,
        );
    }
    match vec0::index_exists(conn, &model, VecSource::Embeddings) {
        Ok(false) | Err(_) => {
            return result(
                "ann",
                WARN,
                format!(
                    "no vec0 index for model '{model}' ({emb_n} embedding(s) unindexed) -- \
                     brute-force scan in use"
                ),
                Some("run `cairn embed` to build the ANN index".to_string()),
            );
        }
        Ok(true) => {}
    }
    if let Ok(Some(idx_n)) = vec0::index_row_count(conn, &model)
        && idx_n != emb_n
    {
        let detail = if idx_n < emb_n {
            format!(
                "ANN index stale: {emb_n} embedding(s) vs {idx_n} indexed ({} unindexed) -- \
                 recent symbols invisible to semantic queries",
                emb_n - idx_n
            )
        } else {
            format!(
                "ANN index stale: {idx_n} indexed vs {emb_n} embedding(s) ({} stale vector(s)) -- \
                 deleted symbols can shadow new ones via reused rowids",
                idx_n - emb_n
            )
        };
        return result(
            "ann",
            WARN,
            detail,
            Some("run `cairn embed` to rebuild the ANN index".to_string()),
        );
    }
    result(
        "ann",
        PASS,
        format!("sqlite-vec available ({emb_n} vector(s) indexed)"),
        None,
    )
}

/// Up to three distinct embedding model stamps present other than `current`.
pub(super) fn other_embedding_models(conn: &Connection, current: &str) -> Vec<String> {
    conn.prepare("SELECT DISTINCT model FROM embeddings WHERE model != ?1 ORDER BY model LIMIT 3")
        .and_then(|mut stmt| {
            let mapped = stmt.query_map([current], |row| row.get::<_, String>(0))?;
            mapped.collect::<rusqlite::Result<Vec<_>>>()
        })
        .unwrap_or_default()
}

pub(super) fn check_freshness(conn: &Connection, telemetry_off: bool) -> CheckResult {
    let now = now_epoch();
    let mut parts: Vec<String> = Vec::new();
    let mut status = PASS;
    let mut hint: Option<String> = None;

    let interrupted: Vec<String> = conn
        .prepare(
            "SELECT repo_id FROM repo_build_state WHERE state = 'building' ORDER BY started_at",
        )
        .and_then(|mut stmt| {
            let mapped = stmt.query_map([], |row| row.get::<_, String>(0))?;
            mapped.collect::<rusqlite::Result<Vec<_>>>()
        })
        .unwrap_or_default();
    if !interrupted.is_empty() {
        status = WARN;
        parts.push(format!(
            "interrupted rebuild of {} (marker from a crashed `cairn build --repo`)",
            interrupted.join(", ")
        ));
        hint = Some(format!(
            "re-run `cairn build --repo {}` to rebuild the partial repo",
            interrupted[0]
        ));
    }

    let last_build: Option<String> = conn
        .query_row(
            "SELECT started_at FROM build_runs ORDER BY started_at DESC LIMIT 1",
            [],
            |row| row.get::<_, String>(0),
        )
        .ok();
    let sym_n = query_i64(conn, "SELECT COUNT(*) FROM symbols", &[], 0);
    if telemetry_off && (last_build.is_some() || sym_n > 0) {
        // The switch writes no build runs, so a row can only predate it.
        parts.push("last build unknown (CAIRN_TELEMETRY=off records no build runs)".to_string());
    } else {
        match last_build {
            Some(last_build) => {
                let last_epoch = parse_ts(&last_build);
                let stale =
                    last_epoch.is_some_and(|ts| now - ts > (STALE_BUILD_DAYS * 86400) as f64);
                let tag = if stale {
                    format!(" (>{STALE_BUILD_DAYS}d)")
                } else {
                    String::new()
                };
                parts.push(format!(
                    "last build {}{tag}",
                    age_str(now, Some(&last_build))
                ));
                if stale {
                    status = WARN;
                }
            }
            None if sym_n > 0 => {
                status = WARN;
                parts.push(format!(
                    "no build_runs recorded (but {sym_n} symbols indexed)"
                ));
            }
            None => parts.push("no builds yet (fresh install)".to_string()),
        }
    }

    result(
        "freshness",
        status,
        if parts.is_empty() {
            "up to date".to_string()
        } else {
            parts.join("; ")
        },
        hint,
    )
}

pub(super) fn check_parse_errors(conn: &Connection) -> CheckResult {
    let total = query_i64(conn, "SELECT COUNT(*) FROM parse_errors", &[], -1);
    if total < 0 {
        return result("parse_errors", WARN, "parse_errors table unavailable", None);
    }
    if total == 0 {
        return result("parse_errors", PASS, "0 parse errors", None);
    }
    let samples: Vec<String> = conn
        .prepare(
            "SELECT file_path, error_message FROM parse_errors ORDER BY timestamp DESC LIMIT 5",
        )
        .and_then(|mut stmt| {
            let mapped = stmt.query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
            })?;
            mapped.collect::<rusqlite::Result<Vec<_>>>()
        })
        .unwrap_or_default()
        .into_iter()
        .map(|(path, message)| {
            let message = message.unwrap_or_default();
            let message: String = message.chars().take(80).collect();
            if message.is_empty() {
                path
            } else {
                format!("{path}: {message}")
            }
        })
        .collect();
    let mut detail = format!("{total} parse error(s)");
    if !samples.is_empty() {
        detail.push_str("; newest: ");
        detail.push_str(&samples.join(" | "));
    }
    result(
        "parse_errors",
        WARN,
        detail,
        Some(
            "query `SELECT file_path, error_message FROM parse_errors` on the store for the full list"
                .to_string(),
        ),
    )
}

const EDGE_SIGNAL_COLUMNS: [&str; 3] = ["ref_name", "receiver_type", "call_arity"];
const EDGE_SIGNALS_HINT: &str =
    "run `cairn build` to rebuild the store and populate the edge signals";

// contains/imports edges are structural (never resolved); scip-authored rows
// and language-server-upgraded exact edges legitimately carry no ref_name.
pub(super) fn check_edge_signals(conn: &Connection) -> CheckResult {
    let cols: Vec<String> = conn
        .prepare("SELECT name FROM pragma_table_info('edges')")
        .and_then(|mut stmt| {
            let mapped = stmt.query_map([], |row| row.get::<_, String>(0))?;
            mapped.collect::<rusqlite::Result<Vec<_>>>()
        })
        .unwrap_or_default();
    if cols.is_empty() {
        return result(
            "edge_signals",
            WARN,
            "edges table unavailable (see schema)",
            None,
        );
    }
    if !EDGE_SIGNAL_COLUMNS
        .iter()
        .all(|c| cols.iter().any(|col| col == c))
    {
        return result(
            "edge_signals",
            WARN,
            "edges signal columns missing (store predates \
             ref_name/receiver_type/call_arity) -- repair runs name-only until \
             the store is rebuilt",
            Some(EDGE_SIGNALS_HINT.to_string()),
        );
    }
    match conn.query_row(
        "SELECT COUNT(*) FROM edges
          WHERE ref_name IS NULL
            AND resolution IN ('ambiguous', 'unresolved')
            AND kind NOT IN ('contains', 'imports')
            AND COALESCE(source, 'tree_sitter') != 'scip'",
        [],
        |row| row.get::<_, i64>(0),
    ) {
        Ok(0) => result(
            "edge_signals",
            PASS,
            "reference edges carry resolver signals",
            None,
        ),
        Ok(n) => result(
            "edge_signals",
            WARN,
            format!(
                "{n} reference edge(s) without resolver signals -- incremental \
                 repair runs name-only for them until the store is rebuilt"
            ),
            Some(EDGE_SIGNALS_HINT.to_string()),
        ),
        Err(e) => result(
            "edge_signals",
            WARN,
            format!("cannot read edge signals: {e}"),
            None,
        ),
    }
}

pub(super) fn check_concurrency(conn: &Connection) -> CheckResult {
    let cutoff = now_epoch() - (CONTENTION_WINDOW_DAYS * 86400) as f64;
    let contention = query_i64(
        conn,
        "SELECT COUNT(*) FROM events WHERE name = ?1 AND ts >= ?2",
        &[&"lock_contention", &cutoff],
        0,
    );
    let mut stray_total = 0i64;
    if let Ok(mut stmt) = conn.prepare("SELECT attrs FROM events WHERE name = ?1 AND ts >= ?2")
        && let Ok(rows) = stmt.query_map(rusqlite::params!["stray_swept", cutoff], |row| {
            row.get::<_, Option<String>>(0)
        })
    {
        for row in rows.filter_map(|r| r.ok().flatten()) {
            if let Ok(attrs) = serde_json::from_str::<Value>(&row)
                && let Some(count) = attrs.get("count").and_then(Value::as_i64)
            {
                stray_total += count;
            }
        }
    }
    let mut parts = vec![format!(
        "{contention} lock-contention event(s) in {CONTENTION_WINDOW_DAYS}d"
    )];
    if stray_total > 0 {
        parts.push(format!("{stray_total} stray process(es) swept"));
    }
    let status = if contention > 0 { WARN } else { PASS };
    result("concurrency", status, parts.join("; "), None)
}

pub(super) fn percentile(values: &mut [f64], pct: f64) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    values.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let k = (values.len() - 1) as f64 * (pct / 100.0);
    let lo = k.floor() as usize;
    let hi = (lo + 1).min(values.len() - 1);
    Some(values[lo] + (values[hi] - values[lo]) * (k - lo as f64))
}

pub(super) fn check_tool_health(conn: &Connection) -> CheckResult {
    let cutoff = now_epoch() - (TOOL_HEALTH_WINDOW_DAYS * 86400) as f64;
    let tools: Vec<String> = conn
        .prepare("SELECT DISTINCT tool_name FROM tool_metrics WHERE invoked_at >= ?1")
        .and_then(|mut stmt| {
            let mapped = stmt.query_map([&cutoff], |row| row.get::<_, String>(0))?;
            mapped.collect::<rusqlite::Result<Vec<_>>>()
        })
        .unwrap_or_default();
    if tools.is_empty() {
        return result("tool_health", PASS, "no tool metrics recorded yet", None);
    }

    let mut offenders: Vec<String> = Vec::new();
    let mut healthy = 0usize;
    for tool in &tools {
        let (calls, errs) = conn
            .query_row(
                "SELECT COUNT(*), SUM(CASE WHEN status='error' THEN 1 ELSE 0 END) \
                 FROM tool_metrics WHERE tool_name = ?1 AND invoked_at >= ?2",
                rusqlite::params![tool, cutoff],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, Option<i64>>(1)?.unwrap_or(0),
                    ))
                },
            )
            .unwrap_or((0, 0));
        if calls == 0 {
            continue;
        }
        let err_rate = errs as f64 / calls as f64;
        let mut durations: Vec<f64> = conn
            .prepare(
                "SELECT duration_ms FROM tool_metrics WHERE tool_name = ?1 \
                 AND invoked_at >= ?2 AND duration_ms IS NOT NULL",
            )
            .and_then(|mut stmt| {
                let mapped = stmt.query_map(rusqlite::params![tool, cutoff], |row| {
                    row.get::<_, Option<f64>>(0)
                })?;
                Ok(mapped
                    .filter_map(Result::ok)
                    .flatten()
                    .collect::<Vec<f64>>())
            })
            .unwrap_or_default();
        let p95 = percentile(&mut durations, 95.0);
        let bad_rate = err_rate > TOOL_ERROR_RATE_WARN;
        let bad_lat = p95.is_some_and(|p| p > TOOL_P95_LATENCY_MS_WARN);
        if bad_rate || bad_lat {
            let lat = p95.map(|p| format!(", p95 {p:.0}ms")).unwrap_or_default();
            offenders.push(format!("{}: {:.0}% err{lat}", tool, err_rate * 100.0));
        } else {
            healthy += 1;
        }
    }
    if !offenders.is_empty() {
        return result(
            "tool_health",
            WARN,
            format!(
                "{} tool(s) over threshold; {}",
                offenders.len(),
                offenders.join("; ")
            ),
            None,
        );
    }
    result(
        "tool_health",
        PASS,
        format!("{healthy} tool(s) within thresholds"),
        None,
    )
}

/// Resolve the tribal-memory directory, honoring `CAIRN_KNOWLEDGE` over the db sibling.
fn resolve_tribal_dir(db: &str) -> PathBuf {
    if let Some(knowledge) = std::env::var("CAIRN_KNOWLEDGE")
        .ok()
        .filter(|v| !v.is_empty())
    {
        return PathBuf::from(knowledge).join("memory").join("tribal");
    }
    Path::new(db)
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(|p| p.join(".knowledge").join("memory").join("tribal"))
        .unwrap_or_else(|| {
            store_paths::resolve_store(None)
                .knowledge
                .join("memory")
                .join("tribal")
        })
}

pub(super) fn check_memory_staleness(conn: &Connection, db: &str) -> CheckResult {
    let tribal_dir = resolve_tribal_dir(db);
    let cutoff = now_epoch() - (MEMORY_REF_WINDOW_DAYS * 86400) as f64;
    let mut tribal: Vec<PathBuf> = std::fs::read_dir(&tribal_dir)
        .map(|entries| {
            entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|e| e == "md"))
                .collect()
        })
        .unwrap_or_default();
    tribal.sort();
    let old_count = tribal
        .iter()
        .filter(|p| {
            p.metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .is_some_and(|age| (age.as_secs_f64()) < cutoff)
        })
        .count();
    let refs = query_i64(
        conn,
        "SELECT COUNT(*) FROM memory_refs WHERE referenced_at >= ?1",
        &[&iso_cutoff(MEMORY_REF_WINDOW_DAYS)],
        0,
    );
    if old_count == 0 {
        return result(
            "memory_staleness",
            PASS,
            format!(
                "no tribal memories older than {MEMORY_REF_WINDOW_DAYS}d \
                 ({} total, {refs} reference(s) in that window)",
                tribal.len()
            ),
            None,
        );
    }
    if refs == 0 {
        return result(
            "memory_staleness",
            WARN,
            format!(
                "{old_count} tribal memories older than {MEMORY_REF_WINDOW_DAYS}d, \
                 0 references recorded in that window — memory is write-only"
            ),
            Some(
                "read memories through MCP explore / search (scope memory) so lookups record \
                 memory_refs; check wiring with the environment check"
                    .to_string(),
            ),
        );
    }
    result(
        "memory_staleness",
        PASS,
        format!(
            "{old_count} tribal memories older than {MEMORY_REF_WINDOW_DAYS}d, \
             {refs} reference(s) recorded in that window"
        ),
        None,
    )
}

fn iso_cutoff(days: i64) -> String {
    let secs = now_epoch() as i64 - days * 86400;
    cairn_build::timefmt::iso_from_epoch(secs, 0)
}
