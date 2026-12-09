//! Memory scoring signals and the weighted tier score.

use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::Connection;
use yaml_rust2::Yaml;
use yaml_rust2::yaml::Hash;

use super::concept::Concept;
use super::memory::{
    fmt_score, memory_refs_match, parse_memory_timestamp, round3, set_ext, sql_values,
};
use super::refs::{extract_file_refs, extract_symbol_refs, file_exists, symbol_exists};
use super::util::{ToolError, parse_iso_ts, ys};

/// Fraction of backtick-quoted file/symbol refs that exist in the graph.
pub fn graph_verification(concept: &Concept, conn: &Connection) -> Result<f64, rusqlite::Error> {
    let body = &concept.body;
    let file_refs = extract_file_refs(body);
    let symbol_refs = extract_symbol_refs(body);
    let total = file_refs.len() + symbol_refs.len();
    if total == 0 {
        // An unverifiable body is mid-trust, not fully verified.
        return Ok(0.5);
    }
    let mut verified = 0;
    for r in &file_refs {
        if file_exists(conn, r)? {
            verified += 1;
        }
    }
    for r in &symbol_refs {
        if symbol_exists(conn, r)? {
            verified += 1;
        }
    }
    Ok(verified as f64 / total as f64)
}

fn cross_session_refs(concept: &Concept, conn: &Connection) -> Result<i64, rusqlite::Error> {
    let Some((predicate, params)) = memory_refs_match(&concept.concept_id) else {
        return Ok(0);
    };
    let params = sql_values(&params);
    conn.query_row(
        &format!("SELECT COUNT(DISTINCT session_id) FROM memory_refs WHERE {predicate}"),
        params.as_slice(),
        |r| r.get(0),
    )
}

fn freshness(concept: &Concept) -> f64 {
    let Some(ts) = concept.timestamp.as_deref().or_else(|| {
        concept.ext("timestamp").and_then(|v| match v {
            Yaml::String(s) => Some(s.as_str()),
            _ => None,
        })
    }) else {
        return 0.5;
    };
    if concept.ext_str("doc_source") == Some("manual") {
        return 1.0;
    }
    let Some(secs) = parse_memory_timestamp(ts) else {
        return 0.5;
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let days = (now - secs) as f64 / 86_400.0;
    let mtype = concept.ext_str("memory_type").unwrap_or("decision");
    let half_life: f64 = match mtype {
        "pattern" | "mistake" | "workaround" => 270.0,
        _ => 90.0,
    };
    let lam = std::f64::consts::LN_2 / half_life;
    (-lam * days).exp()
}

fn reinforcement(concept: &Concept, conn: &Connection) -> Result<f64, rusqlite::Error> {
    let Some((predicate, params)) = memory_refs_match(&concept.concept_id) else {
        return Ok(0.0);
    };
    let params = sql_values(&params);
    let rows: Vec<String> = {
        let mut stmt = conn.prepare(&format!(
            "SELECT referenced_at FROM memory_refs WHERE {predicate}"
        ))?;
        let mapped = stmt.query_map(params.as_slice(), |r| r.get::<_, String>(0))?;
        mapped.collect::<Result<Vec<_>, _>>()?
    };
    if rows.is_empty() {
        return Ok(0.0);
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let sigma = 0.3;
    let mut boost = 0.0;
    for ts in rows {
        if let Some(secs) = parse_iso_ts(&ts, true) {
            let days_since = (now - secs) as f64 / 86_400.0;
            if days_since > 0.0 {
                boost += 1.0 / days_since;
            }
        }
    }
    Ok((boost * sigma).min(1.0))
}

fn authority(concept: &Concept) -> f64 {
    if concept.ext_str("doc_source") == Some("manual") {
        1.0
    } else {
        0.5
    }
}

/// One `memory_signals` value as a finite float.
pub(super) fn signal_of(concept: &Concept, key: &str) -> Option<f64> {
    match concept.ext("memory_signals") {
        Some(Yaml::Hash(h)) => h.get(&ys(key)).and_then(|x| match x {
            Yaml::Real(s) => s.parse().ok(),
            Yaml::Integer(i) => Some(*i as f64),
            _ => None,
        }),
        _ => None,
    }
    .filter(|v| v.is_finite())
}

/// Scoring signals + weighted score (`score_memory`).
pub fn score_memory(
    concept: &Concept,
    conn: &Connection,
) -> Result<HashMap<String, f64>, ToolError> {
    let agent_confidence = signal_of(concept, "agent_confidence")
        .unwrap_or_else(|| concept.ext_f64("memory_score").unwrap_or(0.5));
    let graph_v = graph_verification(concept, conn).map_err(|e| ToolError(e.to_string()))?;
    let refs = cross_session_refs(concept, conn).map_err(|e| ToolError(e.to_string()))?;
    let refs_signal = (refs as f64 / 5.0).min(1.0);
    let critic = signal_of(concept, "critic_score").unwrap_or(0.5);
    let fresh = freshness(concept);
    let reinforce = reinforcement(concept, conn).map_err(|e| ToolError(e.to_string()))?;
    let mut signals = HashMap::new();
    signals.insert("graph_verification".to_string(), round3(graph_v));
    signals.insert("cross_session_refs".to_string(), refs as f64);
    signals.insert("cross_session_refs_signal".to_string(), round3(refs_signal));
    signals.insert("agent_confidence".to_string(), round3(agent_confidence));
    signals.insert("critic_score".to_string(), round3(critic));
    signals.insert("freshness".to_string(), round3(fresh));
    signals.insert("reinforcement".to_string(), round3(reinforce));
    signals.insert("authority".to_string(), round3(authority(concept)));
    signals.insert("score".to_string(), round3(compute_score(&signals)));
    Ok(signals)
}

/// Apply the weighted formula to an already-computed signals dict.
/// Weights sum to 1.0: a ref-less memory at default confidence and critic
/// score lands in drafts (< 0.5), not tribal.
pub fn compute_score(signals: &HashMap<String, f64>) -> f64 {
    0.30 * signals["graph_verification"]
        + 0.25 * signals["cross_session_refs_signal"]
        + 0.20 * signals["agent_confidence"]
        + 0.15 * signals.get("critic_score").copied().unwrap_or(0.5)
        + 0.05 * signals["freshness"]
        + 0.05 * signals.get("reinforcement").copied().unwrap_or(0.0)
}

pub(super) fn apply_score(concept: &mut Concept, signals: &HashMap<String, f64>) {
    let mut sig = Hash::new();
    for key in [
        "graph_verification",
        "cross_session_refs",
        "agent_confidence",
        "critic_score",
        "freshness",
        "reinforcement",
        "authority",
    ] {
        sig.insert(ys(key), Yaml::Real(fmt_score(signals[key])));
    }
    set_ext(&mut concept.extensions, "memory_signals", Yaml::Hash(sig));
    // The raw signals["score"] (score_memory rounds, batch_critic's rescore does not).
    let score_text = format!("{}", signals["score"]);
    let score_text = if score_text.contains('.') {
        score_text
    } else {
        format!("{score_text}.0")
    };
    set_ext(
        &mut concept.extensions,
        "memory_score",
        Yaml::Real(score_text),
    );
}

pub(super) fn seed_refs_baseline(concept: &mut Concept, signals: &HashMap<String, f64>) {
    let body_refs =
        extract_file_refs(&concept.body).len() + extract_symbol_refs(&concept.body).len();
    if body_refs > 0 {
        set_ext(
            &mut concept.extensions,
            "memory_refs_baseline",
            Yaml::Real(fmt_score(signals["graph_verification"])),
        );
    }
}
