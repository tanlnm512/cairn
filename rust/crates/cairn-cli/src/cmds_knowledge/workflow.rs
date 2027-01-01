//! `cairn knowledge workflow` commands.

use super::docs::{say, title_or_id};
use super::helpers::{
    add_replaces, cli_err, knowledge_bundle, open_db_existing, open_db_reader, resolve_bundle,
    usage_error, yaml_scalar_text,
};
use crate::cli_paths::db_path;
use crate::display;
use crate::json_compat;
use crate::store_paths::resolve_store;
use crate::ui;
use cairn_query::textfmt::os_error_text;
use cairn_query::tools_km::{self, Bundle, WorkflowStep};
use rusqlite::Connection;
use serde_json::json;
use std::process::ExitCode;
use yaml_rust2::Yaml;

/// One `--step` value: `name::description[::symbol[::file]]`, every field trimmed.
fn parse_step(raw: &str) -> Result<WorkflowStep, String> {
    const FIELDS: [&str; 4] = ["name", "description", "symbol", "file"];
    let parts: Vec<&str> = raw.split("::").map(str::trim).collect();
    if parts.len() > FIELDS.len() {
        return Err(format!(
            "--step takes '{}'; '{}' has {} fields. Use --steps-file for a description \
             that contains '::'.",
            FIELDS.join("::"),
            raw,
            parts.len()
        ));
    }
    if parts.first().is_none_or(|name| name.is_empty()) {
        return Err(format!("--step needs a name: '{raw}'."));
    }
    let field = |i: usize| {
        parts
            .get(i)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
    };
    Ok(WorkflowStep {
        name: field(0),
        description: field(1),
        symbol: field(2),
        file: field(3),
    })
}

/// The steps of a `--steps-file` document: a non-empty list of dicts keyed
/// name, description, symbol, and file, every value trimmed.
fn steps_from_yaml(value: &Yaml) -> Result<Vec<WorkflowStep>, String> {
    const KEYS: [&str; 4] = ["name", "description", "symbol", "file"];
    const SHAPE: &str = "--steps-file must contain a YAML/JSON list of step dicts.";
    let Yaml::Array(items) = value else {
        return Err(SHAPE.to_string());
    };
    if items.is_empty() {
        return Err(SHAPE.to_string());
    }
    let mut steps = Vec::new();
    for item in items {
        let Yaml::Hash(hash) = item else {
            return Err(SHAPE.to_string());
        };
        let unknown: Vec<String> = hash
            .keys()
            .filter_map(|key| match key {
                Yaml::String(key) if !KEYS.contains(&key.as_str()) => Some(key.clone()),
                _ => None,
            })
            .collect();
        if !unknown.is_empty() {
            return Err(format!(
                "--steps-file: unknown step {} {}; use {}.",
                ui::plural(unknown.len(), "key", "keys"),
                unknown.join(", "),
                KEYS.join(", ")
            ));
        }
        let get = |key: &str| {
            hash.get(&tools_km::ys(key))
                .and_then(yaml_scalar_text)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        };
        let step = WorkflowStep {
            name: get("name"),
            description: get("description"),
            symbol: get("symbol"),
            file: get("file"),
        };
        if step.name.is_none() {
            return Err("--steps-file: every step needs a non-empty name.".to_string());
        }
        steps.push(step);
    }
    Ok(steps)
}

/// The steps named by `--steps-file` or `--step`; a usage-shaped input is a
/// usage error and an unreadable file a plain one.
fn workflow_steps(
    steps_raw: &[String],
    steps_file: Option<&str>,
) -> Result<Vec<WorkflowStep>, ExitCode> {
    const USAGE: &str = "knowledge workflow add [OPTIONS]";
    let Some(path) = steps_file else {
        if steps_raw.is_empty() {
            return Err(usage_error(
                USAGE,
                "--step (repeatable) or --steps-file required.",
            ));
        }
        let mut steps = Vec::new();
        for raw in steps_raw {
            match parse_step(raw) {
                Ok(step) => steps.push(step),
                Err(msg) => return Err(usage_error(USAGE, &msg)),
            }
        }
        return Ok(steps);
    };
    if !steps_raw.is_empty() {
        ui::warning("--step is ignored because --steps-file is given.");
    }
    let text = std::fs::read_to_string(path).map_err(|e| cli_err(&os_error_text(&e, path)))?;
    let docs = yaml_rust2::YamlLoader::load_from_str(&text)
        .map_err(|e| usage_error(USAGE, &format!("--steps-file is not valid YAML/JSON: {e}.")))?;
    if docs.len() > 1 {
        return Err(usage_error(
            USAGE,
            &format!(
                "--steps-file holds {} YAML documents; pass exactly one.",
                docs.len()
            ),
        ));
    }
    const SHAPE: &str = "--steps-file must contain a YAML/JSON list of step dicts.";
    docs.first()
        .map_or_else(|| Err(SHAPE.to_string()), steps_from_yaml)
        .map_err(|msg| usage_error(USAGE, &msg))
}

pub(super) fn workflow_add(
    title: &str,
    steps_raw: &[String],
    steps_file: Option<&str>,
    tags: &str,
    affects: &str,
    affects_modules: &str,
    resource: &str,
) -> ExitCode {
    let steps = match workflow_steps(steps_raw, steps_file) {
        Ok(steps) => steps,
        Err(code) => return code,
    };
    let paths = resolve_store(None);
    if paths.ensure().is_err() {
        return cli_err("could not create the store directories");
    }
    let bundle = resolve_bundle(&paths.knowledge);
    let replaced = add_replaces(&bundle, title, "workflow");
    let count = steps.len();
    match tools_km::add_workflow(
        &bundle,
        title,
        steps,
        tools_km::split_csv(tags),
        tools_km::split_csv(affects_modules),
        tools_km::split_csv(affects),
        if resource.is_empty() {
            None
        } else {
            Some(resource)
        },
    ) {
        Ok(cid) => {
            let note = if replaced {
                " (replaced an existing workflow with the same title)"
            } else {
                ""
            };
            let noun = ui::plural(count, "step", "steps");
            say(&format!("Stored: {cid}{note} ({count} {noun})"), 0);
            ExitCode::SUCCESS
        }
        Err(e) => cli_err(&e.0),
    }
}

pub(super) fn workflow_trace(reference: &str, as_json: bool) -> ExitCode {
    let bundle = knowledge_bundle(None, None);
    let concept = match tools_km::resolve_workflow(&bundle, reference) {
        Ok(Some(concept)) => concept,
        Ok(None) => {
            let missing = format!(
                "No workflow found matching '{reference}'. Try `cairn search --scope docs {reference}` \
                 or `cairn knowledge list --type workflow`."
            );
            for line in ui::wrap(&missing, 0, display::layout_width()) {
                eprintln!("{line}");
            }
            return ExitCode::FAILURE;
        }
        Err(e) => return cli_err(&e.0),
    };
    if as_json {
        let obj = json!({
            "concept_id": tools_km::normalize_doc_id(&bundle, &concept.concept_id),
            "title": concept.title,
            "doc_status": concept
                .ext("doc_status")
                .map(json_compat::yaml_to_value)
                .unwrap_or(json!("active")),
            "steps": concept
                .ext("steps")
                .map(json_compat::yaml_to_value)
                .unwrap_or(json!([])),
        });
        println!("{}", json_compat::dumps(&obj));
        return ExitCode::SUCCESS;
    }
    let doc_status = concept.ext_str("doc_status").unwrap_or("active");
    let status_note = if doc_status != "active" {
        format!(" [{doc_status}]")
    } else {
        String::new()
    };
    let concept_id = tools_km::normalize_doc_id(&bundle, &concept.concept_id);
    let title = title_or_id(concept.title.as_deref(), &concept_id);
    let shown_id = if title == concept_id {
        String::new()
    } else {
        format!(" ({concept_id})")
    };
    println!(
        "{}",
        ui::heading(&format!("{title}{status_note}{shown_id}"))
    );
    let steps = match concept.ext("steps") {
        Some(Yaml::Array(items)) => items,
        _ => &Vec::new(),
    };
    for (i, step) in steps.iter().enumerate() {
        let n = i + 1;
        let field = |key: &str| -> Option<String> {
            match step {
                Yaml::Hash(hash) => hash
                    .get(&Yaml::String(key.to_string()))
                    .and_then(yaml_scalar_text),
                _ => None,
            }
        };
        let name = field("name").unwrap_or_else(|| format!("Step {n}"));
        println!("  {n}. {name}");
        if let Some(desc) = field("description").filter(|d| !d.is_empty()) {
            say(&format!("     {desc}"), 5);
        }
        if let Some(sym) = field("symbol").filter(|s| !s.is_empty()) {
            println!("     symbol: {sym}");
        }
        if let Some(file) = field("file").filter(|f| !f.is_empty()) {
            println!("     file: {file}");
        }
    }
    ExitCode::SUCCESS
}

fn stale_issues(d: &tools_km::StaleStep) -> String {
    let mut issues = Vec::new();
    if !d.symbol_ok {
        issues.push(format!("symbol '{}' not found", d.symbol));
    }
    if !d.file_ok {
        issues.push(format!("file '{}' not found", d.file));
    }
    issues.join(", ")
}

/// What a sync would do to one workflow: its stale anchors and its step delta.
struct SyncPreview {
    report: tools_km::WorkflowStalenessReport,
    delta: tools_km::WorkflowSyncResult,
}

/// Compute a workflow's sync preview without writing; None when the ref resolves to nothing.
fn sync_preview(
    conn: &Connection,
    bundle: &Bundle,
    reference: &str,
    max_steps: usize,
) -> Result<Option<SyncPreview>, tools_km::ToolError> {
    let Some(report) = tools_km::check_workflow_staleness(conn, bundle, reference)? else {
        return Ok(None);
    };
    let delta = tools_km::sync_workflow_opts(conn, bundle, reference, max_steps, false)?;
    Ok(delta.map(|delta| SyncPreview { report, delta }))
}

impl SyncPreview {
    /// True when a sync would leave the workflow as it is.
    fn changes_nothing(&self) -> bool {
        self.delta.error.is_none() && self.delta.added.is_empty() && self.delta.removed.is_empty()
    }
}

/// Print one workflow's preview: its stale anchors (at most `stale_cap` lines),
/// then the step delta a sync would write or why it cannot re-trace; true when
/// a sync would write.
fn print_sync_preview(preview: &SyncPreview, stale_cap: usize) -> bool {
    let report = &preview.report;
    let delta = &preview.delta;
    if report.stale_count() > 0 {
        println!(
            "  {}/{} {} stale:",
            report.stale_count(),
            report.total_steps,
            ui::plural(report.total_steps, "step", "steps")
        );
        for d in report.stale_details.iter().take(stale_cap) {
            println!("    {}: {}", d.step, stale_issues(d));
        }
        if report.stale_details.len() > stale_cap {
            println!(
                "      ... and {} more",
                report.stale_details.len() - stale_cap
            );
        }
    }
    if let Some(error) = &delta.error {
        println!("  cannot sync: {error}");
        return false;
    }
    if delta.added.is_empty() && delta.removed.is_empty() {
        return false;
    }
    println!(
        "  would sync: {} -> {} {} (+{}, -{})",
        delta.old_step_count,
        delta.new_step_count,
        ui::plural(delta.new_step_count, "step", "steps"),
        delta.added.len(),
        delta.removed.len()
    );
    let listed = |names: &[String]| {
        names
            .iter()
            .take(8)
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(", ")
    };
    if !delta.added.is_empty() {
        println!("    added: {}", listed(&delta.added));
    }
    if !delta.removed.is_empty() {
        println!("    removed: {}", listed(&delta.removed));
    }
    true
}

/// Sync workflows from their entry symbols: a preview writes nothing and opens
/// the store read-only; a real sync needs an existing store.
pub(super) fn workflow_sync(
    reference: Option<&str>,
    all: bool,
    dry_run: bool,
    max_steps: i64,
    db: Option<&str>,
    knowledge: Option<&str>,
) -> ExitCode {
    const USAGE: &str = "knowledge workflow sync [OPTIONS] [REFERENCE]";
    if reference.is_some() && all {
        return usage_error(USAGE, "pass a workflow ref or --all, not both.");
    }
    if reference.is_none() && !all {
        return usage_error(USAGE, "provide a workflow ref or use --all.");
    }
    let bundle = knowledge_bundle(knowledge, db);
    let max_steps = max_steps as usize;

    if dry_run {
        if all {
            let workflows = tools_km::list_documents(&bundle, Some("workflow"), None, None);
            if workflows.is_empty() {
                say("No workflows to sync.", 0);
                return ExitCode::SUCCESS;
            }
            let conn = match open_db_reader(db) {
                Ok(conn) => conn,
                Err(code) => return code,
            };
            let mut previews = Vec::new();
            for w in &workflows {
                let cid = tools_km::normalize_doc_id(&bundle, &w.concept_id);
                match sync_preview(&conn, &bundle, &cid, max_steps) {
                    Ok(Some(preview)) => previews.push(preview),
                    Ok(None) => continue,
                    Err(e) => return cli_err(&e.0),
                }
            }
            let touched: Vec<&SyncPreview> = previews
                .iter()
                .filter(|preview| !preview.changes_nothing())
                .collect();
            let head = format!(
                "Sync preview for {} {}; nothing is written.",
                previews.len(),
                ui::plural(previews.len(), "workflow", "workflows")
            );
            println!("{}", ui::heading(&head));
            let mut would_sync = false;
            for preview in &touched {
                println!();
                let id = &preview.report.concept_id;
                println!("  {} ({id})", title_or_id(Some(&preview.report.title), id));
                would_sync |= print_sync_preview(preview, 8);
            }
            let unchanged = previews.len() - touched.len();
            if unchanged > 0 {
                println!();
                let noun = ui::plural(unchanged, "workflow", "workflows");
                let rest = format!("  {unchanged} {noun} up to date: a sync would change nothing.");
                say(&rest, 2);
            }
            if would_sync {
                ui::hint("omit --dry-run to sync.");
            }
            return ExitCode::SUCCESS;
        }
        let reference = reference.expect("ref or --all validated");
        let resolved = match tools_km::resolve_workflow(&bundle, reference) {
            Ok(resolved) => resolved,
            Err(e) => return cli_err(&e.0),
        };
        let Some(workflow) = resolved else {
            eprintln!("No workflow found matching '{reference}'.");
            return ExitCode::FAILURE;
        };
        let conn = match open_db_reader(db) {
            Ok(conn) => conn,
            Err(code) => return code,
        };
        let cid = tools_km::normalize_doc_id(&bundle, &workflow.concept_id);
        let preview = match sync_preview(&conn, &bundle, &cid, max_steps) {
            Ok(Some(preview)) => preview,
            Ok(None) => {
                eprintln!("No workflow found matching '{reference}'.");
                return ExitCode::FAILURE;
            }
            Err(e) => return cli_err(&e.0),
        };
        let report = &preview.report;
        let title = title_or_id(Some(&report.title), &report.concept_id);
        if report.stale_count() == 0 && preview.changes_nothing() {
            let noun = ui::plural(report.total_steps, "step", "steps");
            let current = format!(
                "'{title}' is up to date ({} {noun}, no staleness).",
                report.total_steps
            );
            say(&current, 0);
            return ExitCode::SUCCESS;
        }
        let head = format!("'{title}' ({})", report.concept_id);
        println!("{}", ui::heading(&head));
        if print_sync_preview(&preview, usize::MAX) {
            ui::hint("omit --dry-run to sync.");
        }
        return ExitCode::SUCCESS;
    }

    if all {
        let workflows = tools_km::list_documents(&bundle, Some("workflow"), None, None);
        if workflows.is_empty() {
            say("No workflows to sync.", 0);
            return ExitCode::SUCCESS;
        }
        let conn = match open_db_existing(&db_path(db)) {
            Ok(conn) => conn,
            Err(code) => return code,
        };
        let noun = ui::plural(workflows.len(), "workflow", "workflows");
        let head = format!("Syncing {} {noun}...", workflows.len());
        println!("{}", ui::heading(&head));
        let (mut synced, mut skipped, mut failed) = (0usize, 0usize, 0usize);
        for w in &workflows {
            let cid = tools_km::normalize_doc_id(&bundle, &w.concept_id);
            let result = match tools_km::sync_workflow(&conn, &bundle, &cid, max_steps) {
                Ok(Some(result)) => result,
                Ok(None) => continue,
                Err(e) => {
                    let title = title_or_id(w.title.as_deref(), &cid);
                    ui::error(&format!("{title}: {}", e.0));
                    failed += 1;
                    continue;
                }
            };
            let title = title_or_id(Some(&result.title), &result.concept_id);
            if let Some(error) = &result.error {
                println!("  SKIP  {title}: {error}");
                skipped += 1;
            } else {
                println!(
                    "  OK  {title}: {} -> {} {} (+{}, -{})",
                    result.old_step_count,
                    result.new_step_count,
                    ui::plural(result.new_step_count, "step", "steps"),
                    result.added.len(),
                    result.removed.len()
                );
                synced += 1;
            }
        }
        println!();
        let failures = match failed {
            0 => String::new(),
            _ => format!(", {failed} failed"),
        };
        say(
            &format!("Sync complete: {synced} synced, {skipped} skipped{failures}."),
            0,
        );
        if failed > 0 || (synced == 0 && skipped > 0) {
            return ExitCode::FAILURE;
        }
        return ExitCode::SUCCESS;
    }

    let reference = reference.expect("ref or --all validated");
    let resolved = match tools_km::resolve_workflow(&bundle, reference) {
        Ok(resolved) => resolved,
        Err(e) => return cli_err(&e.0),
    };
    let Some(workflow) = resolved else {
        eprintln!("No workflow found matching '{reference}'.");
        return ExitCode::FAILURE;
    };
    let conn = match open_db_existing(&db_path(db)) {
        Ok(conn) => conn,
        Err(code) => return code,
    };
    let cid = tools_km::normalize_doc_id(&bundle, &workflow.concept_id);
    let result = match tools_km::sync_workflow(&conn, &bundle, &cid, max_steps) {
        Ok(result) => result,
        Err(e) => return cli_err(&e.0),
    };
    let Some(result) = result else {
        eprintln!("No workflow found matching '{reference}'.");
        return ExitCode::FAILURE;
    };
    let title = title_or_id(Some(&result.title), &result.concept_id);
    if let Some(error) = &result.error {
        ui::error(&format!("sync '{title}': {error}"));
        return ExitCode::FAILURE;
    }
    say(&format!("Synced '{title}' ({})", result.concept_id), 0);
    println!(
        "  steps: {} -> {}",
        result.old_step_count, result.new_step_count
    );
    if !result.added.is_empty() {
        let shown: Vec<&str> = result.added.iter().take(8).map(String::as_str).collect();
        println!("  added: {}", shown.join(", "));
    }
    if !result.removed.is_empty() {
        let shown: Vec<&str> = result.removed.iter().take(8).map(String::as_str).collect();
        println!("  removed: {}", shown.join(", "));
    }
    ExitCode::SUCCESS
}
