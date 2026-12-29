//! `cairn knowledge task` queue commands.

use super::helpers::{cli_err, knowledge_bundle, open_db_existing, require_db_dir};
use crate::store_paths::{current_cairn_home, load_registry, resolve_path, resolve_store};
use cairn_query::tasks;
use cairn_query::textfmt::os_error_text;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const TASK_RESULT_MAX_BYTES: u64 = 1024 * 1024;

pub(super) fn task_list(
    status: Option<&str>,
    kind: Option<&str>,
    kind_prefix: Option<&str>,
    knowledge: Option<&str>,
) -> ExitCode {
    let bundle = knowledge_bundle(knowledge, None);
    let tasks = match tasks::list_tasks(&bundle, status, kind, kind_prefix) {
        Ok(tasks) => tasks,
        Err(e) => return cli_err(&e.0),
    };
    if tasks.is_empty() {
        println!("No tasks.");
        return ExitCode::SUCCESS;
    }
    for t in tasks {
        println!(
            "  [{:<11}] {:<20} {}  {}",
            t.status, t.task_kind, t.id, t.resource
        );
    }
    ExitCode::SUCCESS
}

pub(super) fn task_show(task_id: &str, knowledge: Option<&str>) -> ExitCode {
    let bundle = knowledge_bundle(knowledge, None);
    let task = match tasks::get_task(&bundle, task_id) {
        Ok(task) => task,
        Err(e) => return cli_err(&e.0),
    };
    let Some(t) = task else {
        eprintln!("No task '{task_id}'.");
        return ExitCode::FAILURE;
    };
    println!("# Task {}", t.id);
    println!(
        "kind: {}   status: {}   attempt: {}",
        t.task_kind, t.status, t.attempt
    );
    println!("resource: {}", t.resource);
    if !t.assigned_to.is_empty() || !t.claimed_at.is_empty() {
        let owner = if t.assigned_to.is_empty() {
            "unowned"
        } else {
            t.assigned_to.as_str()
        };
        let since = if t.claimed_at.is_empty() {
            String::new()
        } else {
            format!("   claimed_at: {}", t.claimed_at)
        };
        println!("assigned_to: {owner}{since}");
    }
    println!();
    if !t.facts.is_empty() {
        println!("## Facts");
        for (key, val) in &t.facts {
            println!(
                "  {}: {}",
                tasks::yaml_display(key),
                tasks::yaml_display(val)
            );
        }
        println!();
    }
    println!("## Output spec");
    println!("{}", tasks::output_spec(&t.task_kind, &t.facts));
    println!();
    if t.status == "done" {
        if let Some(result) = tasks::read_result(&bundle, task_id) {
            println!("## Result");
            println!("{result}");
        }
    } else if t.status == "pending" {
        println!("To process: `cairn task claim {task_id}`");
    } else if t.status == "in-progress" {
        println!("Claimed; finish it with `cairn task complete {task_id}`.");
    }
    ExitCode::SUCCESS
}

pub(super) fn task_claim(task_id: &str, assigned_to: &str, knowledge: Option<&str>) -> ExitCode {
    let bundle = knowledge_bundle(knowledge, None);
    match tasks::claim_task(&bundle, task_id, assigned_to) {
        Ok(Some(_)) => {
            println!("Claimed {task_id}. Write your result, then:");
            let owner = if assigned_to.is_empty() {
                "<your-id>"
            } else {
                assigned_to
            };
            println!("  cairn task complete {task_id} --as {owner} --result-file <path>");
            if assigned_to.is_empty() {
                eprintln!(
                    "Note: the claim is unowned; any agent can complete or reclaim it. \
                     Pass --as <id> to hold it."
                );
            }
            ExitCode::SUCCESS
        }
        Ok(None) => {
            eprintln!("Could not claim '{task_id}' (not pending or not found).");
            ExitCode::FAILURE
        }
        Err(e) => cli_err(&e.0),
    }
}

/// The default task identity: host:pid of the invoking agent.
fn default_task_identity() -> String {
    let host = std::env::var("HOSTNAME")
        .or_else(|_| std::env::var("COMPUTERNAME"))
        .unwrap_or_default();
    let host = if host.is_empty() {
        "localhost".to_string()
    } else {
        host
    };
    format!("{host}:{}", std::process::id())
}

/// The registered workspace owning the store at `db`: the registry entry whose
/// key names the store's directory under the cairn home; None for any other layout.
fn workspace_of_store(db: Option<&str>) -> PathBuf {
    let store = resolve_store(None);
    let Some(db) = db else {
        return store.workspace;
    };
    let db = Path::new(db);
    let owner = db.parent().and_then(|dir| {
        let key = dir.file_name()?.to_str()?;
        (resolve_path(dir) == resolve_path(&current_cairn_home().join(key))).then_some((dir, key))
    });
    let registered = owner.and_then(|(_, key)| {
        load_registry()
            .into_iter()
            .find(|(_, registered)| registered == key)
            .map(|(workspace, _)| PathBuf::from(workspace))
    });
    registered.unwrap_or(store.workspace)
}

/// The bytes of a `--result-file` at most `TASK_RESULT_MAX_BYTES` long.
fn read_task_result(path: &Path) -> Result<String, ExitCode> {
    let too_large = |len: u64| {
        cli_err(&format!(
            "result file is too large ({} bytes; the limit is {} bytes): {}",
            len,
            TASK_RESULT_MAX_BYTES,
            path.display()
        ))
    };
    match std::fs::metadata(path) {
        Ok(meta) if meta.len() > TASK_RESULT_MAX_BYTES => Err(too_large(meta.len())),
        Ok(_) => std::fs::read_to_string(path).map_err(|e| {
            cli_err(&format!(
                "Cannot read result file: {}",
                os_error_text(&e, &path.display().to_string())
            ))
        }),
        Err(e) => Err(cli_err(&format!(
            "Cannot read result file: {}",
            os_error_text(&e, &path.display().to_string())
        ))),
    }
}

pub(super) fn task_complete(
    task_id: &str,
    result: Option<&str>,
    result_file: Option<&str>,
    claimer: &str,
    db: Option<&str>,
    knowledge: Option<&str>,
) -> ExitCode {
    let claimer = if claimer.is_empty() {
        default_task_identity()
    } else {
        claimer.to_string()
    };
    let claimer = claimer.as_str();
    let bundle = knowledge_bundle(knowledge, db);
    let result = if let Some(path) = result_file {
        match read_task_result(Path::new(path)) {
            Ok(text) => text,
            Err(code) => return code,
        }
    } else {
        result.unwrap_or_default().to_string()
    };
    if result.is_empty() {
        eprintln!("No result provided. Use --result or --result-file.");
        return ExitCode::FAILURE;
    }
    // The store parent must exist; never fabricate one
    let db_file = match require_db_dir(db) {
        Ok(path) => path,
        Err(code) => return code,
    };
    let conn = match open_db_existing(&db_file) {
        Ok(conn) => conn,
        Err(code) => return code,
    };
    let workspace = workspace_of_store(db);
    let outcome = match tasks::complete_task(
        &bundle,
        task_id,
        &result,
        Some(&conn),
        Some(claimer),
        Some(&workspace),
    ) {
        Ok(outcome) => outcome,
        Err(e) => return cli_err(&e.0),
    };
    if outcome.refused {
        let reasons = if outcome.errors.is_empty() {
            "unknown".to_string()
        } else {
            outcome.errors.join("; ")
        };
        eprintln!("Task {task_id} was not completed: {reasons}.");
        return ExitCode::FAILURE;
    }
    if outcome.dropped {
        eprintln!(
            "Task {task_id} dropped after {} failed attempts.",
            tasks::MAX_REVISE_CYCLES + 1
        );
        for err in &outcome.errors {
            eprintln!("  Error: {err}");
        }
        return ExitCode::FAILURE;
    }
    if outcome.revised {
        println!("Task {task_id} had errors. A revise task has been spawned.");
        eprintln!("Errors:");
        for err in &outcome.errors {
            eprintln!("  - {err}");
        }
        println!("Quality score: {:.2}", outcome.quality);
    } else if outcome.promoted {
        println!("Task {task_id} completed and promoted.");
        // Only a doc-link completion has pairs.
        if outcome.pairs_to_review > 0 {
            println!(
                "{} pair(s) wait for review: cairn knowledge review",
                outcome.pairs_to_review
            );
        }
        if outcome.pairs_skipped > 0 {
            println!(
                "{} pair(s) skipped: linked already or dropped before.",
                outcome.pairs_skipped
            );
        }
    } else if !outcome.errors.is_empty() {
        eprintln!(
            "Task {task_id} was not completed; it remains in-progress and can be completed again."
        );
        for err in &outcome.errors {
            eprintln!("  Error: {err}");
        }
        return ExitCode::FAILURE;
    } else {
        println!("Task {task_id} completed. Result stored.");
        println!("Quality score: {:.2}", outcome.quality);
    }
    ExitCode::SUCCESS
}

pub(super) fn task_drop(task_id: &str, by: &str, force: bool, knowledge: Option<&str>) -> ExitCode {
    let bundle = knowledge_bundle(knowledge, None);
    let by = if by.is_empty() {
        default_task_identity()
    } else {
        by.to_string()
    };
    let outcome = match tasks::drop_task(&bundle, task_id, Some(by.as_str()), force) {
        Ok(outcome) => outcome,
        Err(e) => return cli_err(&e.0),
    };
    if !outcome.dropped {
        let joined = outcome.errors.join("; ");
        let reasons = if joined.is_empty() {
            "not droppable".to_string()
        } else {
            joined
        };
        eprintln!("Could not drop '{task_id}': {reasons}");
        return ExitCode::FAILURE;
    }
    println!("Dropped {task_id}.");
    ExitCode::SUCCESS
}
