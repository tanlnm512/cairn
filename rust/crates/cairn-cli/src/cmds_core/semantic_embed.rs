//! `cairn semantic` and `cairn embed`.

use super::args::{EmbedArgs, SemanticArgs};
use super::shared::{
    command_error, conn_store_workspace, fmt_int, negative_answer, number_value, read_or_exit,
    remember_error, str_of, usage_error,
};
use crate::cli_paths::db_arg;
use crate::display;
use crate::json_compat;
use crate::rail;
use cairn_query::tools_search::{self, EffectiveBackend};
use rusqlite::Connection;
use serde_json::{Map, Value};
use std::path::Path;
use std::process::ExitCode;
use std::time::Instant;

/// The `_exit_backend_unavailable` arms: server-family probes name the server;
/// local backends name the install hint.
fn exit_backend_unavailable() -> ExitCode {
    let server_family = matches!(
        tools_search::backend_name().as_str(),
        "server" | "omlx" | "ollama"
    );
    let headline = if server_family {
        "Embedding server unavailable"
    } else {
        "Semantic dependencies unavailable"
    };
    display::error(headline);
    remember_error(headline);
    if !server_family {
        display::dim(&tools_search::install_hint());
        return ExitCode::FAILURE;
    }
    match tools_search::server_base_url(&tools_search::backend_name()) {
        Ok(base) => {
            let base = base.trim_end_matches('/');
            display::dim(
                format!(
                "Availability probe failed: GET {base}/models must return 200 and list model '{}'.",
                tools_search::server_model()
            )
            .as_str(),
            );
            display::dim(
                format!(
                "Start the embedding server at {base} (verify with `curl {base}/models`), then re-run; `cairn doctor` checks probe, parity, and latency."
            )
            .as_str(),
            );
        }
        Err(message) => {
            display::dim(&message);
            display::dim("Run `cairn doctor` for embedding backend diagnostics.");
        }
    }
    ExitCode::FAILURE
}

fn embed_count(conn: &Connection, model: &str) -> i64 {
    conn.query_row(
        "SELECT COUNT(*) FROM embeddings WHERE model = ?1",
        rusqlite::params![model],
        |r| r.get(0),
    )
    .unwrap_or(0)
}

/// Pre-warm handler: download the native model and exit without embedding;
/// feature-off builds fail naming the cargo feature.
fn embed_download_model() -> ExitCode {
    match tools_search::native_warm_model() {
        Ok(()) => {
            display::info(
                "bge-m3 model weights cached; native embedding ready \
                 (CAIRN_EMBED_BACKEND=native)",
            );
            ExitCode::SUCCESS
        }
        Err(message) => {
            display::error("Model download unavailable");
            display::dim(&message);
            ExitCode::FAILURE
        }
    }
}

/// semantic handler.
pub(super) fn semantic(args: SemanticArgs) -> ExitCode {
    if args.query.trim().is_empty() {
        return usage_error("query must not be empty");
    }
    if !(0.0..=1.0).contains(&args.threshold) {
        return usage_error("--threshold must be a number between 0 and 1");
    }
    let env = tools_search::semantic_env(None);
    if env.backend == EffectiveBackend::Unavailable {
        return exit_backend_unavailable();
    }
    let db = db_arg(&args.db);
    let conn = match read_or_exit(&db) {
        Ok(conn) => conn,
        Err(code) => return code,
    };
    if embed_count(&conn, &env.model) == 0 {
        return command_error(&format!(
            "semantic index is empty under model '{}'; run `cairn embed` once to index, then retry",
            env.model
        ));
    }
    let rows = tools_search::semantic_search(&conn, &args.query, args.limit, args.threshold, &env);
    // A failed query embedding is an error, not a lexical-only answer.
    if let Some(reason) = tools_search::take_dense_error() {
        return command_error(&format!(
            "query embedding failed, vector scan skipped: {reason}"
        ));
    }
    let neighbors: Vec<(Vec<Value>, Vec<Value>)> = if args.include_callers {
        rows.iter()
            .map(|row| attach_neighbors(&conn, &row.id))
            .collect()
    } else {
        Vec::new()
    };
    let rows_json: Vec<Value> = rows
        .iter()
        .enumerate()
        .map(|(index, row)| {
            let mut map = Map::new();
            map.insert("id".into(), Value::from(row.id.clone()));
            map.insert("name".into(), Value::from(row.name.clone()));
            map.insert("kind".into(), Value::from(row.kind.clone()));
            map.insert(
                "qualified_name".into(),
                row.qualified_name
                    .clone()
                    .map(Value::from)
                    .unwrap_or(Value::Null),
            );
            map.insert("file_path".into(), Value::from(row.file_path.clone()));
            map.insert("repo".into(), Value::from(row.repo.clone()));
            map.insert("score".into(), number_value(row.score));
            map.insert("chunk".into(), Value::from(row.chunk.clone()));
            map.insert("provenance".into(), Value::from(row.provenance.clone()));
            map.insert("reranked".into(), Value::from(row.reranked));
            if row.reranked {
                map.insert("rerank_score".into(), number_value(row.score));
            }
            if let Some((callers, callees)) = neighbors.get(index) {
                map.insert("callers".into(), Value::Array(callers.clone()));
                map.insert("callees".into(), Value::Array(callees.clone()));
            }
            Value::Object(map)
        })
        .collect();
    if args.as_json {
        println!("{}", json_compat::dumps(&Value::Array(rows_json)));
        return ExitCode::SUCCESS;
    }
    if rows.is_empty() {
        display::warning(&format!(
            "No semantic matches for '{}' (threshold {})",
            args.query, args.threshold
        ));
        return negative_answer();
    }
    let mut out = vec![format!(
        "{} semantic match(es) for '{}':",
        rows.len(),
        args.query
    )];
    for (row, neighbors) in rows.iter().zip(&neighbors) {
        let score_label = if row.reranked {
            format!("rerank {:.2}", row.score)
        } else {
            format!("{:.2}", row.score)
        };
        out.push(format!(
            "  [{score_label}] {} {}  ({}/{})",
            row.kind,
            row.qualified_name.as_deref().unwrap_or(&row.name),
            row.repo,
            row.file_path
        ));
        let name = |entry: &Value| {
            format!(
                "{} {} ({})",
                str_of(entry.get("kind")),
                str_of(entry.get("name")),
                str_of(entry.get("file_path"))
            )
        };
        if !neighbors.0.is_empty() {
            out.push(format!(
                "    callers: {}",
                neighbors.0.iter().map(name).collect::<Vec<_>>().join(", ")
            ));
        }
        if !neighbors.1.is_empty() {
            out.push(format!(
                "    callees: {}",
                neighbors.1.iter().map(name).collect::<Vec<_>>().join(", ")
            ));
        }
    }
    println!("{}", out.join("\n"));
    ExitCode::SUCCESS
}

/// The hit's own 1-hop callers and callees, each capped at 5, pinned to `id`.
fn attach_neighbors(conn: &Connection, id: &str) -> (Vec<Value>, Vec<Value>) {
    let caller_rows =
        cairn_query::graph::get_callers(conn, "", false, 5, Some(id)).unwrap_or_default();
    let callee_rows =
        cairn_query::graph::get_callees(conn, "", false, 5, Some(id)).unwrap_or_default();
    let mut callers = Vec::new();
    for row in caller_rows.iter().take(5) {
        let mut map = Map::new();
        map.insert("name".into(), Value::from(row.caller_name.clone()));
        map.insert("kind".into(), Value::from(row.caller_kind.clone()));
        map.insert("file_path".into(), Value::from(row.file_path.clone()));
        callers.push(Value::Object(map));
    }
    let mut callees = Vec::new();
    for row in callee_rows.iter().take(5) {
        let Some(callee_name) = &row.callee_name else {
            continue;
        };
        let mut map = Map::new();
        map.insert("name".into(), Value::from(callee_name.clone()));
        map.insert("kind".into(), Value::from(row.callee_kind.clone()));
        map.insert("file_path".into(), Value::from(row.file_path.clone()));
        callees.push(Value::Object(map));
    }
    (callers, callees)
}

/// embed handler.
pub(super) fn embed(args: EmbedArgs) -> ExitCode {
    if args.download_model {
        return embed_download_model();
    }
    let env = tools_search::semantic_env(None);
    if env.backend == EffectiveBackend::Unavailable {
        return exit_backend_unavailable();
    }
    if env.native_cold {
        display::warning(
            "Using the hash embedder: the native model is not cached, so retrieval is degraded.",
        );
        display::dim(
            "For real vectors run: CAIRN_EMBED_BACKEND=native cairn embed --download-model, \
             then re-run cairn embed",
        );
    } else if env.hash_fallback {
        display::warning(
            "Using the hash embedder (dep-free): token-overlap vectors only, so retrieval is \
             degraded.",
        );
        display::dim(
            "For real vectors point CAIRN_EMBED_BACKEND at a local OpenAI-compatible embeddings \
             server:",
        );
        display::dim(
            "  CAIRN_EMBED_BACKEND=omlx | ollama | server (server needs CAIRN_EMBED_BASE_URL), \
             then re-run: cairn embed",
        );
        display::dim("Or set CAIRN_EMBED_BACKEND=hash explicitly to silence this warning.");
    }
    let db = db_arg(&args.db);
    let workspace = conn_store_workspace(&db);
    let (conn, pin) = match cairn_store::swap::StorePin::open(Path::new(&db)) {
        Ok(opened) => opened,
        Err(e) => return command_error(&e),
    };
    let sym_count: i64 = conn
        .query_row("SELECT COUNT(*) FROM symbols", [], |r| r.get(0))
        .unwrap_or(0);
    display::info(&format!(
        "Embedding {} symbols with {}",
        fmt_int(sym_count),
        env.model
    ));
    let before = embed_count(&conn, &env.model);
    let multivector = !args.no_multivector;

    let build_ann = args.build_index || tools_search::ann_backend_enabled();
    let timer = Instant::now();
    crate::cmds_lifecycle::plain_progress_draw("Embedding", 0, 0, 0.0, "symbols");
    let embedded = cairn_build::embeddings::embed_all(
        &conn,
        &workspace,
        args.batch_size,
        args.limit,
        !args.no_reap,
        multivector,
        &pin,
    );
    let ann = if build_ann {
        // The bar force-draws the description change, then stop() draws
        // again after the rebuild: two indeterminate `ANN index` segments.
        crate::cmds_lifecycle::plain_progress_draw(
            "ANN index",
            0,
            0,
            timer.elapsed().as_secs_f64(),
            "symbols",
        );
        // A failed run rebuilds too: its committed batches already changed the base rows.
        let rebuilt = rebuild_ann_indexes(&conn, &pin, &env.model, multivector);
        crate::cmds_lifecycle::plain_progress_draw(
            "ANN index",
            0,
            0,
            timer.elapsed().as_secs_f64(),
            "symbols",
        );
        println!();
        Some(rebuilt)
    } else {
        None
    };
    let summary = match (embedded, &ann) {
        (Ok(summary), _) => summary,
        (Err(message), Some(Err(ann))) => {
            return command_error(&format!("{message}; {ann}"));
        }
        (Err(message), _) => return command_error(&message),
    };
    let ann_outcome = match ann {
        Some(Err(message)) => return command_error(&message),
        Some(Ok((base, mv))) => Some((Some(base), mv)),
        None => {
            crate::cmds_lifecycle::plain_progress_draw(
                "Embedding",
                summary.embedded,
                summary.attempted,
                timer.elapsed().as_secs_f64(),
                "symbols",
            );
            println!();
            None
        }
    };
    let elapsed = timer.elapsed().as_secs_f64();
    let after = embed_count(&conn, &env.model);

    let mut kv_pairs: Vec<(&str, String)> = vec![
        ("embedded", fmt_int(summary.embedded as i64)),
        ("skipped", fmt_int(summary.skipped as i64)),
        ("cut by --limit", fmt_int(summary.limit_cut as i64)),
        ("reaped", fmt_int(summary.reaped as i64)),
        ("failed batches", fmt_int(summary.failed_batches as i64)),
        ("model", summary.model.clone()),
        (
            "vectors",
            format!("{} -> {}", fmt_int(before), fmt_int(after)),
        ),
    ];
    if multivector {
        kv_pairs.push((
            "mv vectors",
            fmt_int(summary.mv_embedded.unwrap_or(0) as i64),
        ));
    }
    if summary.failed_signature_reads > 0 {
        kv_pairs.push((
            "unreadable sources",
            fmt_int(summary.failed_signature_reads as i64),
        ));
    }
    rail::summary_panel(
        &format!(
            "Embedded {} symbols in {elapsed:.1}s",
            fmt_int(summary.embedded as i64)
        ),
        &kv_pairs,
        None,
    );

    if let Some((base, mv)) = ann_outcome {
        for (label, outcome) in [("ANN index", base), ("MV ANN index", mv)] {
            match outcome {
                Some(cairn_store::vec0::RebuildOutcome::Built {
                    indexed,
                    dim,
                    model,
                    ..
                }) => {
                    display::success(&format!(
                        "{label} rebuilt: {} vectors, dim={dim}, model='{model}'",
                        fmt_int(indexed)
                    ));
                }
                Some(cairn_store::vec0::RebuildOutcome::Skipped { reason, .. }) => {
                    display::warning(&format!("{label} not built: {reason}"));
                }
                None => {}
            }
        }
    }

    if !cairn_query::tools_search::telemetry_off() {
        let started = std::time::SystemTime::now() - timer.elapsed();
        crate::cmds_lifecycle::record_build_run(
            &db,
            "embed",
            started,
            elapsed,
            crate::cmds_lifecycle::BuildRun {
                symbols: Some(summary.embedded as i64),
                skipped: summary.skipped,
                ..Default::default()
            },
        );
    }
    ExitCode::SUCCESS
}

/// Rebuild the base and the multivector ANN indexes under the store's write lock.
fn rebuild_ann_indexes(
    conn: &Connection,
    pin: &cairn_store::swap::StorePin,
    model: &str,
    multivector: bool,
) -> Result<
    (
        cairn_store::vec0::RebuildOutcome,
        Option<cairn_store::vec0::RebuildOutcome>,
    ),
    String,
> {
    let _guard = pin.write_lock()?;
    let base =
        cairn_store::vec0::rebuild_index(conn, model, cairn_store::vec0::VecSource::Embeddings)
            .map_err(|e| format!("ANN index rebuild failed: {e}"))?;
    let mv = if multivector {
        Some(
            cairn_store::vec0::rebuild_index(
                conn,
                model,
                cairn_store::vec0::VecSource::EmbeddingsMv,
            )
            .map_err(|e| format!("MV ANN index rebuild failed: {e}"))?,
        )
    } else {
        None
    };
    Ok((base, mv))
}
