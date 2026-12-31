//! SCIP overlay: applies configured or generated indexes to a freshly built graph.

use std::path::Path;

use rusqlite::Connection;

use crate::config::load_config;
use crate::scip::importer::{import_scip_file_opts, replace_skip_row};
use crate::scip::indexers::generate_index_result;

/// Aggregated counts of the applied SCIP indexes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
pub struct ScipReport {
    pub edges: usize,
    pub disagreements: usize,
    pub upgrades: usize,
    pub join_anomalies: usize,
    pub stale_files: usize,
    pub external: usize,
}

const SCIP_SKIP_IMPORT_FAILED: &str = "scip_import_failed";
const SCIP_SKIP_INDEX_MISSING: &str = "scip_index_missing";
const SCIP_SKIP_COMMANDS_NOT_ALLOWED: &str = "scip_commands_not_allowed";
/// Defensive catch-all for generation failures the indexers classify without a reason.
const SCIP_SKIP_GEN_FAILED: &str = "scip_gen_failed";

/// Even a known indexer can run the repository's own build, so each start needs the user's opt-in.
fn indexers_allowed() -> bool {
    std::env::var("CAIRN_SCIP_COMMANDS").is_ok_and(|v| !v.is_empty())
}

fn files(count: usize) -> &'static str {
    if count == 1 { "file" } else { "files" }
}

/// Whether any indexed file's mtime is newer than the index file's (unix seconds).
fn index_is_stale(conn: &Connection, idx_path: &Path) -> bool {
    let max_mtime: Option<f64> = conn
        .query_row("SELECT MAX(mtime) FROM files", [], |r| r.get(0))
        .ok()
        .flatten();
    let index_mtime = std::fs::metadata(idx_path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs_f64());
    max_mtime.is_some_and(|t| index_mtime.is_some_and(|i| t > i))
}

/// Apply the configured SCIP indexes as an edges-only overlay; None when none
/// is configured. Every failure degrades to tree-sitter edges with a skip row.
pub fn apply_scip_overlay(
    conn: &Connection,
    workspace: &str,
    repo_ids: &[String],
    generate_missing: bool,
    log: &mut dyn FnMut(&str),
) -> Option<ScipReport> {
    let (indexes, generated, commands) = match load_config(Path::new(workspace)) {
        Ok(cfg) => (cfg.scip_indexes, cfg.scip_generated, cfg.scip_commands),
        Err(e) => {
            log(&format!("warning: scip config failed ({e}); skipped"));
            return None;
        }
    };
    for (lang, _) in &commands {
        if !indexes.iter().any(|(l, _)| l == lang) && !generated.iter().any(|l| l == lang) {
            log(&format!(
                "warning: scip.commands.{lang} ignored: no scip.indexes or \
                 scip.generated entry"
            ));
        }
    }
    if indexes.is_empty() && generated.is_empty() {
        return None;
    }

    // Skip attribution is workspace-scoped, not per-document, so a repo id is
    // only safe to guess in a single-repo workspace.
    let repo_id = match repo_ids {
        [only] => only.as_str(),
        _ => "",
    };
    let mut report = ScipReport::default();
    let ws_root = match std::fs::canonicalize(workspace) {
        Ok(root) => root,
        Err(e) => {
            log(&format!("warning: scip skipped: {e}"));
            return Some(report);
        }
    };
    // Committed indexes resolve against the workspace root; `scip.generated`
    // languages resolve into the cairn store. The stale guard covers store
    // entries only: committed mtimes reflect checkout, not generation.
    let mut entries: Vec<(String, std::path::PathBuf, String, bool)> = indexes
        .iter()
        .map(|(lang, rel)| (lang.clone(), ws_root.join(rel), rel.clone(), false))
        .collect();
    let store_dir = (!generated.is_empty())
        .then(|| crate::scip::store_scip_dir(workspace))
        .flatten();
    for lang in &generated {
        match &store_dir {
            Some(dir) => {
                let path = dir.join(format!("{lang}.scip"));
                entries.push((
                    lang.clone(),
                    path.clone(),
                    path.to_string_lossy().into_owned(),
                    true,
                ));
            }
            None => {
                log(&format!(
                    "warning: scip {lang}: no store (run `cairn init`); generated index \
                     unavailable"
                ));
                record_scip_skip(
                    conn,
                    repo_id,
                    &format!("scip/generated/{lang}.scip"),
                    SCIP_SKIP_INDEX_MISSING,
                );
            }
        }
    }
    entries.sort();
    let indexers_allowed = indexers_allowed();
    for (lang, idx_path, display_path, stale_guard) in &entries {
        // cairn owns store indexes: a stale one is rebuilt by the generation
        // path below rather than nagged about forever.
        if *stale_guard && generate_missing && idx_path.exists() && index_is_stale(conn, idx_path) {
            if !indexers_allowed {
                log(&format!(
                    "warning: scip {lang}: index {display_path} is older than the code, used \
                     as is -- set CAIRN_SCIP_COMMANDS=1 to let cairn rerun the indexer"
                ));
            } else if let Err(e) = std::fs::remove_file(idx_path) {
                log(&format!(
                    "warning: scip {lang}: cannot remove stale index ({e}); \
                     keeping tree-sitter edges"
                ));
            }
        }
        if !idx_path.exists() {
            if !generate_missing {
                log(&format!(
                    "warning: scip {lang}: {display_path} missing; keeping tree-sitter edges"
                ));
                record_scip_skip(conn, repo_id, display_path, SCIP_SKIP_INDEX_MISSING);
                continue;
            }
            if !indexers_allowed {
                log(&format!(
                    "warning: scip {lang}: index {display_path} missing, no indexer started; \
                     one that cairn.json asks for can run repository code -- set \
                     CAIRN_SCIP_COMMANDS=1 to allow it; keeping tree-sitter edges"
                ));
                record_scip_skip(conn, repo_id, display_path, SCIP_SKIP_COMMANDS_NOT_ALLOWED);
                continue;
            }
            let configured = commands.iter().find(|(cmd_lang, _)| cmd_lang == lang);
            let result = match configured {
                Some((_, argv)) => crate::scip::indexers::run_configured_command(
                    lang,
                    argv,
                    idx_path,
                    &ws_root.to_string_lossy(),
                    log,
                ),
                None => generate_index_result(lang, idx_path, &ws_root.to_string_lossy(), log),
            };
            if !result.ok {
                let reason = result.reason.unwrap_or(SCIP_SKIP_GEN_FAILED);
                record_scip_skip(conn, repo_id, display_path, reason);
                log(&format!(
                    "warning: scip {lang}: indexer failed ({reason}); using tree-sitter. {}",
                    result.detail
                ));
                continue;
            }
        }
        if !std::fs::metadata(idx_path).is_ok_and(|meta| meta.len() > 0) {
            log(&format!(
                "warning: scip {lang}: {display_path} is empty; keeping tree-sitter edges"
            ));
            record_scip_skip(conn, repo_id, display_path, SCIP_SKIP_IMPORT_FAILED);
            continue;
        }
        match import_scip_file_opts(conn, &idx_path.to_string_lossy(), workspace, *stale_guard) {
            Ok(record) => {
                report.edges += record.edges;
                report.disagreements += record.disagreements;
                report.upgrades += record.upgrades;
                if record.join_anomalies > 0 {
                    report.join_anomalies += record.join_anomalies;
                    log(&format!(
                        "warning: scip {lang}: join anomaly in {} {}; using tree-sitter",
                        record.join_anomalies,
                        files(record.join_anomalies)
                    ));
                }
                if record.stale_documents > 0 {
                    report.stale_files += record.stale_documents;
                    log(&format!(
                        "warning: scip {lang}: {} {} kept tree-sitter edges (newer than the \
                         index; regenerate it)",
                        record.stale_documents,
                        files(record.stale_documents)
                    ));
                }
                report.external += record.external;
            }
            Err(e) => {
                log(&format!(
                    "warning: scip import failed ({display_path}): {e}; \
                     keeping tree-sitter edges"
                ));
                record_scip_skip(conn, repo_id, display_path, SCIP_SKIP_IMPORT_FAILED);
            }
        }
    }
    Some(report)
}

/// Best-effort skip row: a lost row never fails the overlay.
fn record_scip_skip(conn: &Connection, repo_id: &str, path: &str, reason: &str) {
    let _ = replace_skip_row(conn, repo_id, path, reason);
}
