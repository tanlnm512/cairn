//! `cairn embed`.

use super::args::EmbedArgs;
use super::shared::{command_error, fmt_int, remember_error};
use crate::cli_paths::db_arg;
use crate::cmds_knowledge::knowledge_default_for;
use crate::concept_source::BundleConcepts;
use crate::display;
use crate::ui::{self, Mark};
use cairn_build::embed_pass::{self, Embedded, Embedder, PassCounts, Unit};
use cairn_query::tools_documents::import;
use cairn_query::tools_km::Bundle;
use cairn_query::tools_search::{self, EffectiveBackend, SemanticEnv};
use cairn_store::swap::StorePin;
use rusqlite::Connection;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Instant, SystemTime};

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
        "No semantic backend"
    };
    ui::error(headline);
    remember_error(headline);
    if !server_family {
        ui::hint(&tools_search::install_hint());
        return ExitCode::FAILURE;
    }
    match tools_search::server_base_url(&tools_search::backend_name()) {
        Ok(base) => {
            let base = base.trim_end_matches('/');
            ui::hint(&format!(
                "GET {base}/models must return 200 and list model '{}'.",
                tools_search::server_model()
            ));
            ui::hint(&format!(
                "start the embedding server at {base} (verify with `curl {base}/models`), then re-run; `cairn doctor` checks probe, parity, and latency."
            ));
        }
        Err(message) => {
            ui::hint(&message);
            ui::hint("see `cairn doctor`.");
        }
    }
    ExitCode::FAILURE
}

/// Pre-warm handler: download the native model and exit without embedding;
/// feature-off builds fail naming the cargo feature.
fn embed_download_model() -> ExitCode {
    match tools_search::native_warm_model() {
        Ok(()) => {
            report(
                Mark::Ok,
                "bge-m3 model weights cached; native embedding ready \
                 (CAIRN_EMBED_BACKEND=native)",
            );
            ExitCode::SUCCESS
        }
        Err(message) => {
            ui::error(&format!("no model download: {message}"));
            ExitCode::FAILURE
        }
    }
}

/// embed handler.
pub(super) fn embed(args: EmbedArgs) -> ExitCode {
    if args.download_model {
        return embed_download_model();
    }
    if args.batch_size == 0 {
        return command_error("batch_size must be >= 1");
    }
    let db = db_arg(&args.db);
    let (conn, pin) = match StorePin::open(Path::new(&db)) {
        Ok(opened) => opened,
        Err(e) => return command_error(&e),
    };
    let folder = args
        .knowledge
        .as_deref()
        .map_or_else(|| knowledge_default_for(args.db.as_deref()), PathBuf::from);
    let bundle = Bundle::new(&folder);

    let started = SystemTime::now();
    let timer = Instant::now();
    let listed = AREAS.map(|area| !bundle.list_concepts(Some(area)).is_empty());
    // Without `--knowledge` the folder beside `--db` can be another one than imports wrote to.
    let guessed = args.knowledge.is_none() && folder != knowledge_default_for(None);
    let reaped = match (args.no_reap || !folder.is_dir(), guessed) {
        (true, _) => [false; 3],
        (false, true) => listed,
        (false, false) => [true; 3],
    };
    let removed = match reap(&conn, &pin, &bundle, reaped) {
        Ok(removed) => removed,
        Err(e) => return command_error(&e),
    };
    if !args.no_reap {
        report_kept(&conn, &db, &folder, reaped);
    }
    let record = |skipped| {
        if !tools_search::telemetry_off() {
            crate::cmds_lifecycle::record_build_run(
                &db,
                "embed",
                started,
                timer.elapsed().as_secs_f64(),
                crate::cmds_lifecycle::BuildRun {
                    skipped,
                    ..Default::default()
                },
            );
        }
    };
    if !listed.contains(&true) {
        report_removed(removed);
        say(&format!(
            "Nothing to embed: no documents, knowledge or memories in {}.",
            ui::whole(folder.display())
        ));
        record(0);
        return ExitCode::SUCCESS;
    }

    let env = tools_search::semantic_env();
    if env.backend == EffectiveBackend::Unavailable {
        report_removed(removed);
        return exit_backend_unavailable();
    }
    warn_degraded(&env);
    let embedder = match Embedder::resolve() {
        Ok(embedder) => embedder,
        Err(e) => return command_error(&e),
    };
    let target = Target {
        conn: &conn,
        pin: &pin,
        bundle: &bundle,
        model: embedder.model(),
    };
    let corpora = match corpora(&target) {
        Ok(corpora) => corpora,
        Err(e) => return command_error(&e),
    };
    say(&format!(
        "Embedding documents, knowledge and memories with {}",
        embedder.model()
    ));

    let passes = match embed_corpora(&corpora, &embedder, args.batch_size, &target, timer) {
        Ok(passes) => passes,
        Err(message) => {
            report_removed(removed);
            return command_error(&message);
        }
    };
    let elapsed = timer.elapsed().as_secs_f64();
    print_summary(&corpora, &passes, removed, embedder.model(), elapsed);
    record(corpora.iter().map(|c| c.up_to_date).sum());
    ExitCode::SUCCESS
}

fn warn_degraded(env: &SemanticEnv) {
    if env.native_cold {
        ui::warning(
            "using the hash embedder: the native model is not cached, so retrieval is degraded.",
        );
        ui::hint(
            "for real vectors run: CAIRN_EMBED_BACKEND=native cairn embed --download-model, \
             then re-run cairn embed",
        );
    } else if env.hash_fallback {
        ui::warning(
            "using the hash embedder (dep-free): token-overlap vectors only, so retrieval is \
             degraded.",
        );
        ui::hint(
            "for real vectors point CAIRN_EMBED_BACKEND at a local OpenAI-compatible embeddings \
             server:",
        );
        ui::hint(
            "CAIRN_EMBED_BACKEND=omlx | ollama | server (server needs CAIRN_EMBED_BASE_URL), \
             then re-run: cairn embed",
        );
        ui::hint("or set CAIRN_EMBED_BACKEND=hash explicitly to silence this warning.");
    }
}

fn say(text: &str) {
    for line in ui::wrap(text, 0, display::layout_width()) {
        println!("{line}");
    }
}

fn report(mark: Mark, text: &str) {
    for line in ui::status(mark, text, display::layout_width()) {
        println!("{line}");
    }
}

/// The bundle folders and vector tables of the corpora, in the order of [`NAMES`].
const AREAS: [&str; 3] = ["wiki/documents/", "knowledge/", "memory/"];
const TABLES: [&str; 3] = [
    "document_embeddings",
    "knowledge_embeddings",
    "memory_embeddings",
];
const NAMES: [&str; 3] = ["documents", "knowledge", "memories"];

const NAMED_REJECTS: usize = 5;

/// Where the vectors of a run are written.
struct Target<'a> {
    conn: &'a Connection,
    pin: &'a StorePin,
    bundle: &'a Bundle,
    model: &'a str,
}

type Write = fn(&Target, &[Embedded]) -> Result<usize, String>;

/// One corpus of the knowledge side, ready to embed.
struct Corpus {
    name: &'static str,
    units: Vec<Unit>,
    up_to_date: usize,
    write: Write,
}

/// Drop the vectors of deleted files in the corpora marked in `reaped`.
fn reap(
    conn: &Connection,
    pin: &StorePin,
    bundle: &Bundle,
    reaped: [bool; 3],
) -> Result<[usize; 3], String> {
    if !reaped.contains(&true) {
        return Ok([0; 3]);
    }
    let concepts = BundleConcepts(bundle);
    let [documents, knowledge, memories] = reaped;
    let _guard = pin.write_lock()?;
    let mut removed = [0; 3];
    if documents {
        removed[0] = import::reap_orphan_vectors(conn, bundle)?;
    }
    if knowledge {
        removed[1] = embed_pass::reap_knowledge(conn, &concepts)?;
    }
    if memories {
        removed[2] = cairn_build::embeddings::reap_orphaned_memory_embeddings(conn, &concepts)?;
    }
    Ok(removed)
}

fn report_kept(conn: &Connection, db: &str, folder: &Path, reaped: [bool; 3]) {
    let kept: Vec<&str> = (0..NAMES.len())
        .filter(|&i| !reaped[i] && has_rows(conn, TABLES[i]))
        .map(|i| NAMES[i])
        .collect();
    if kept.is_empty() {
        return;
    }
    let folder_exists = folder.is_dir();
    let (kept, folder) = (kept.join(" and "), folder.display());
    say(&if folder_exists {
        format!(
            "Kept the vectors of {kept}: no files for them in {folder}. If you deleted those \
             files, remove the vectors with: cairn embed --db \"{db}\" --knowledge \"{folder}\""
        )
    } else {
        format!(
            "Kept the vectors of {kept}: there is no folder {folder}. If you deleted it, create \
             it again empty and repeat the command to remove the vectors."
        )
    });
}

/// Name the removals of a run that ends without a summary.
fn report_removed(removed: [usize; 3]) {
    let parts = removed_parts(removed);
    if !parts.is_empty() {
        say(&format!("Removed {}.", parts.join(", ")));
    }
}

fn has_rows(conn: &Connection, table: &str) -> bool {
    conn.query_row(&format!("SELECT 1 FROM {table} LIMIT 1"), [], |_| Ok(()))
        .is_ok()
}

/// What each corpus lacks under the target's model.
fn corpora(target: &Target) -> Result<[Corpus; 3], String> {
    let Target {
        conn,
        bundle,
        model,
        ..
    } = *target;
    let concepts = BundleConcepts(bundle);
    let passages = import::passage_backlog(conn, bundle, model);
    let knowledge = embed_pass::knowledge_backlog(conn, &concepts, model)?;
    let memories = embed_pass::memory_backlog(conn, &concepts, model)?;
    let passage_units = passages.pending.into_iter().map(|passage| Unit {
        key: format!("{}#{}", passage.page_id, passage.index),
        texts: vec![passage.text],
    });
    let [documents_name, knowledge_name, memories_name] = NAMES;
    Ok([
        Corpus {
            name: documents_name,
            units: passage_units.collect(),
            up_to_date: passages.up_to_date,
            write: write_passages,
        },
        Corpus {
            name: knowledge_name,
            units: knowledge.pending,
            up_to_date: knowledge.up_to_date,
            write: write_knowledge,
        },
        Corpus {
            name: memories_name,
            units: memories.pending,
            up_to_date: memories.up_to_date,
            write: write_memories,
        },
    ])
}

/// A passage is stored only while its page still gives the embedded text. The bundle lock,
/// which imports hold, is kept past the commit.
fn write_passages(target: &Target, batch: &[Embedded]) -> Result<usize, String> {
    let _pages_unchanging = target.bundle.lock().map_err(|e| e.0)?;
    let mut pages: HashMap<String, HashMap<usize, String>> = HashMap::new();
    embed_pass::commit(
        target.conn,
        target.pin,
        batch,
        &mut |conn, unit, vectors| {
            let (page_id, index) = unit
                .key
                .rsplit_once('#')
                .and_then(|(page_id, index)| Some((page_id, index.parse().ok()?)))
                .ok_or_else(|| format!("not a passage key: {}", unit.key))?;
            let current = pages
                .entry(page_id.to_string())
                .or_insert_with(|| import::passage_texts(target.bundle, page_id));
            if current.get(&index) != unit.texts.first() {
                return Ok(false);
            }
            let vector = vectors.first().ok_or("no vector for a passage")?;
            import::store_passage_vector(conn, target.model, page_id, index, vector)?;
            Ok(true)
        },
    )
}

// Knowledge and memory rows hold their text, so a later run replaces an outdated one.
fn write_knowledge(target: &Target, batch: &[Embedded]) -> Result<usize, String> {
    embed_pass::commit(
        target.conn,
        target.pin,
        batch,
        &mut |conn, unit, vectors| {
            embed_pass::store_knowledge(conn, target.model, unit, vectors).map(|()| true)
        },
    )
}

fn write_memories(target: &Target, batch: &[Embedded]) -> Result<usize, String> {
    embed_pass::commit(
        target.conn,
        target.pin,
        batch,
        &mut |conn, unit, vectors| {
            embed_pass::store_memory(conn, target.model, unit, vectors).map(|()| true)
        },
    )
}

/// Embed every corpus in turn, each under its own progress line.
fn embed_corpora(
    corpora: &[Corpus],
    embedder: &Embedder,
    batch_size: usize,
    target: &Target,
    timer: Instant,
) -> Result<Vec<PassCounts>, String> {
    let mut passes = Vec::with_capacity(corpora.len());
    for (position, corpus) in corpora.iter().enumerate() {
        let description = format!("Embedding {}", corpus.name);
        let mut drawn = false;
        let pass = embed_pass::run(
            embedder,
            &corpus.units,
            batch_size,
            &mut |batch| (corpus.write)(target, batch),
            &mut |done, total| {
                drawn = true;
                crate::cmds_lifecycle::plain_progress_draw(
                    &description,
                    done,
                    total,
                    timer.elapsed().as_secs_f64(),
                    "texts",
                );
            },
        );
        if drawn {
            println!();
        }
        match pass {
            Ok(counts) => passes.push(counts),
            Err(stopped) => {
                let later: usize = corpora[position + 1..].iter().map(|c| c.units.len()).sum();
                return Err(stop_message(&stopped.reason, stopped.left + later));
            }
        }
    }
    Ok(passes)
}

fn stop_message(reason: &str, left: usize) -> String {
    let texts = if left == 1 { "text has" } else { "texts have" };
    format!(
        "embedding stopped: {}; {} {texts} no vector yet. Run `cairn embed` again to continue.",
        reason.trim_end_matches('.'),
        fmt_int(left as i64)
    )
}

fn counted(n: usize, one: &str, many: &str) -> String {
    format!("{} {}", fmt_int(n as i64), ui::plural(n, one, many))
}

fn removed_parts(removed: [usize; 3]) -> Vec<String> {
    NAMES
        .iter()
        .zip(removed)
        .filter(|(_, count)| *count > 0)
        .enumerate()
        .map(|(position, (name, count))| {
            let count = if position == 0 {
                counted(count, "vector", "vectors")
            } else {
                fmt_int(count as i64)
            };
            format!("{count} of deleted {name}")
        })
        .collect()
}

fn push_rejected(rows: &mut Vec<(&str, String)>, passes: &[PassCounts]) {
    let mut names = passes.iter().flat_map(|pass| &pass.rejected);
    for (position, name) in names.by_ref().take(NAMED_REJECTS).enumerate() {
        let label = if position == 0 { "rejected" } else { "" };
        rows.push((label, name.clone()));
    }
    let more = names.count();
    if more > 0 {
        rows.push(("", format!("and {} more", fmt_int(more as i64))));
    }
}

fn print_summary(
    corpora: &[Corpus],
    passes: &[PassCounts],
    removed: [usize; 3],
    model: &str,
    elapsed: f64,
) {
    let count = |n: usize| fmt_int(n as i64);
    let mut rows: Vec<(&str, String)> = corpora
        .iter()
        .zip(passes)
        .map(|(corpus, pass)| {
            let line = format!(
                "{} embedded, {} up to date, {} failed",
                count(pass.embedded),
                count(corpus.up_to_date),
                count(pass.rejected.len())
            );
            (corpus.name, line)
        })
        .collect();
    let parts = removed_parts(removed);
    if !parts.is_empty() {
        rows.push(("removed", parts.join(", ")));
    }
    let changed: usize = passes.iter().map(|pass| pass.changed).sum();
    if changed > 0 {
        let passages = counted(changed, "passage", "passages");
        rows.push((
            "changed",
            format!("{passages} changed during the run, left for the next run"),
        ));
    }
    push_rejected(&mut rows, passes);
    rows.push(("model", model.to_string()));
    let embedded = passes.iter().map(|p| p.embedded).sum();
    report(
        Mark::Ok,
        &format!(
            "Embedded {} in {elapsed:.1}s",
            counted(embedded, "text", "texts")
        ),
    );
    for line in ui::rows(&rows, 2, display::layout_width()) {
        println!("{line}");
    }
}
