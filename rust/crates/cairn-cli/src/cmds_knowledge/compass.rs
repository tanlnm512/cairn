//! `cairn compass` commands.

use super::helpers::{
    agent_command, backend_failure, cli_err, memory_bundle, open_db_reader, spawn_agent,
};
use crate::json_compat;
use cairn_query::tasks;
use cairn_query::textfmt::title_bool;
use cairn_query::tools_km::{self, Bundle, Concept};
use rusqlite::Connection;
use std::path::Path;
use std::process::ExitCode;
use yaml_rust2::Yaml;

/// The compass guides under `compass/`; promoted memories filed there are not guides.
fn compass_guide_ids(bundle: &Bundle) -> Vec<String> {
    bundle
        .list_concepts(Some("compass/"))
        .into_iter()
        .filter(|cid| !tools_km::is_promoted_memory(cid))
        .collect()
}

pub(super) fn compass_list(knowledge: Option<&str>) -> ExitCode {
    let bundle = memory_bundle(knowledge, None);
    let ids = compass_guide_ids(&bundle);
    if ids.is_empty() {
        println!("No compass files. Generate with: cairn compass generate <module>");
        return ExitCode::SUCCESS;
    }
    for cid in &ids {
        match bundle.read_concept(cid) {
            Ok(c) => {
                let title = c.title.unwrap_or_default();
                println!("  {:40} {cid}", title);
            }
            Err(e) => println!("  {cid} (read error: {e})"),
        }
    }
    ExitCode::SUCCESS
}

/// Critic-validate every compass guide: one error per critic error, read
/// failure, or critic failure; any error or failed guide exits 1.
pub(super) fn compass_validate(db: Option<&str>, knowledge: Option<&str>) -> ExitCode {
    let bundle = memory_bundle(knowledge, db);
    let ids = compass_guide_ids(&bundle);
    if ids.is_empty() {
        if !bundle.root.is_dir() {
            println!("Knowledge bundle not found: {}", bundle.root.display());
            return ExitCode::FAILURE;
        }
        println!("No compass files to validate.");
        return ExitCode::SUCCESS;
    }
    let conn = match open_db_reader(db) {
        Ok(conn) => conn,
        Err(code) => return code,
    };
    let mut total_errors = 0i64;
    let mut any_failed = false;
    for cid in &ids {
        match bundle.read_concept(cid) {
            Err(e) => {
                println!("  [ERROR] {cid} (read error: {e})");
                total_errors += 1;
            }
            Ok(concept) => match tools_km::critic_concept(&concept, &conn) {
                Err(e) => {
                    println!("  [ERROR] {cid} (critic failed: {})", e.0);
                    total_errors += 1;
                }
                Ok(result) => {
                    let status = if result.passed { "OK" } else { "FAIL" };
                    println!("  [{status}] {cid} (quality={:.2})", result.quality_score);
                    any_failed |= !result.passed;
                    total_errors += result.errors.len() as i64;
                    for e in &result.errors {
                        println!("      ERROR: {e}");
                    }
                    for w in &result.warnings {
                        println!("      warn: {w}");
                    }
                }
            },
        }
    }
    println!(
        "\n{total_errors} total errors across {} compass files.",
        ids.len()
    );
    if total_errors > 0 || any_failed {
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

fn critic_verdict_lines(result: &tools_km::CriticResult) {
    println!(
        "  passed: {}  quality: {:.2}  errors: {}  warnings: {}",
        title_bool(result.passed),
        result.quality_score,
        result.errors.len(),
        result.warnings.len()
    );
    for e in &result.errors {
        println!("  ERROR: {e}");
    }
    for w in &result.warnings {
        println!("  warn: {w}");
    }
}

fn module_error_exit(module: &str, e: &tools_km::ModuleResolutionError) -> ExitCode {
    println!("Cannot generate compass for '{module}': {}", e.0);
    ExitCode::FAILURE
}

/// Run the agent CLI `argv` under a hard timeout: its stdout on a zero exit,
/// else why it produced nothing.
fn exec_agent(argv: &[String]) -> Result<String, String> {
    const EXEC_TIMEOUT_S: u64 = 120;
    let mut command = agent_command(argv);
    let out = spawn_agent(&mut command, std::time::Duration::from_secs(EXEC_TIMEOUT_S))?;
    if out.code != Some(0) {
        return Err(backend_failure(&out));
    }
    Ok(out.stdout)
}

/// Queue the task and poll it for the result: the new task's id, and its
/// result text once it completes.
fn queue_wait(
    bundle: &Bundle,
    kind: &str,
    resource: &str,
    facts: &yaml_rust2::yaml::Hash,
    timeout_s: u64,
) -> Result<(String, Option<String>), tools_km::ToolError> {
    const POLL_INTERVAL_S: u64 = 2;
    const MAX_WAIT_S: u64 = 600;
    let task = tasks::create_task(bundle, kind, resource, facts.clone(), 0)?;
    let deadline =
        std::time::Instant::now() + std::time::Duration::from_secs(timeout_s.min(MAX_WAIT_S));
    loop {
        if let Ok(Some(t)) = tasks::get_task(bundle, &task.id) {
            if t.status == "done" {
                let draft = tasks::read_result(bundle, &task.id);
                return Ok((task.id, draft));
            }
            if t.status == "failed" || t.status == "dropped" {
                return Ok((task.id, None));
            }
        }
        if std::time::Instant::now() >= deadline {
            return Ok((task.id, None));
        }
        std::thread::sleep(std::time::Duration::from_secs(POLL_INTERVAL_S));
    }
}

/// Run a synthesize/revise prompt through the agent CLI, then the task queue
/// unless `dry_run`, which queues nothing; every task created lands in `queued`.
fn agent_backend_run(
    cli: &str,
    prompt_id: &str,
    facts: &yaml_rust2::yaml::Hash,
    bundle: &Bundle,
    dry_run: bool,
    queued: &mut Vec<(String, String)>,
) -> Result<String, String> {
    let prompt = format!(
        "[cairn task: {prompt_id}]\n\nUse the cairn skill to process this. \
         Facts (graph-grounded):\n{}\n\n## Output spec\n{}\n\nOutput ONLY the \
         result content, nothing else.",
        json_compat::dumps(&json_compat::yaml_to_value(&Yaml::Hash(facts.clone()))),
        tasks::output_spec(prompt_id, &yaml_rust2::yaml::Hash::new()),
    );
    let argv: Vec<String> = match cli {
        "claude" => vec![
            cli.to_string(),
            "-p".into(),
            prompt,
            "--allowedTools".into(),
            "Read,Glob,Grep".into(),
        ],
        "droid" => vec![cli.to_string(), "exec".into(), prompt],
        _ => vec![cli.to_string(), "exec".into(), "--prompt".into(), prompt],
    };
    let failure = match exec_agent(&argv) {
        Ok(out) if !out.trim().is_empty() => return Ok(out),
        Ok(_) => "returned an empty draft".to_string(),
        Err(reason) => reason,
    };
    if dry_run {
        return Err(format!(
            "agent CLI {failure}; no task is queued in a dry run"
        ));
    }
    let resource = match facts.get(&Yaml::String("resource".into())) {
        Some(Yaml::String(s)) => s.clone(),
        _ => prompt_id.to_string(),
    };
    let (task_id, draft) = queue_wait(bundle, prompt_id, &resource, facts, 120).map_err(|e| {
        format!(
            "agent CLI {failure}; queueing the {prompt_id} task failed: {}",
            e.0
        )
    })?;
    queued.push((prompt_id.to_string(), task_id.clone()));
    match draft.filter(|draft| !draft.trim().is_empty()) {
        Some(draft) => Ok(draft),
        None => Err(format!(
            "agent CLI {failure}; the {prompt_id} task {task_id} ended without a draft"
        )),
    }
}

/// One generator->critic->revise outcome for the agent-sync path.
struct CompassLlmOutcome {
    concept: Concept,
    /// "llm" for an accepted agent draft; "deterministic-fallback" otherwise.
    mode: String,
    cycles: usize,
    fact_errors: Vec<String>,
    trace: Vec<(usize, Vec<String>, f64)>,
    /// Why the agent path yielded no draft, for a fallback outcome.
    agent_error: Option<String>,
    /// Every (kind, id) task queued while waiting on the agent CLI.
    queued: Vec<(String, String)>,
}

/// Draft a compass through the agent CLI's synthesize/revise loop; when the
/// agent yields nothing, the deterministic guide is the fallback outcome.
fn generate_compass_with_llm(
    conn: &Connection,
    bundle: &Bundle,
    module: &str,
    repo: Option<&str>,
    cli: &str,
    dry_run: bool,
) -> Result<CompassLlmOutcome, tools_km::ModuleResolutionError> {
    let facts = tools_km::gather_module_facts(conn, module, repo)?;
    let resolved_repo = facts.repo.as_deref();
    let facts_yaml = tools_km::compass_facts_yaml(&facts);
    let mut trace: Vec<(usize, Vec<String>, f64)> = Vec::new();
    let mut queued: Vec<(String, String)> = Vec::new();
    let mut draft = String::new();
    let mut fact_errors: Vec<String> = Vec::new();
    for cycle in 0..=(tasks::MAX_REVISE_CYCLES as usize) {
        let run = if cycle == 0 {
            agent_backend_run(
                cli,
                "compass-synthesize",
                &facts_yaml,
                bundle,
                dry_run,
                &mut queued,
            )
        } else {
            let mut revise = facts_yaml.clone();
            revise.insert(
                Yaml::String("previous_draft".into()),
                Yaml::String(draft.clone()),
            );
            revise.insert(
                Yaml::String("errors".into()),
                Yaml::Array(fact_errors.iter().map(tools_km::ys).collect()),
            );
            agent_backend_run(cli, "compass-revise", &revise, bundle, dry_run, &mut queued)
        };
        let next = match run {
            Ok(next) => tools_km::strip_private_data(&next),
            Err(reason) => {
                let concept =
                    tools_km::generate_compass(conn, bundle, &facts.module, resolved_repo)?;
                return Ok(CompassLlmOutcome {
                    concept,
                    mode: "deterministic-fallback".to_string(),
                    cycles: cycle,
                    fact_errors: Vec::new(),
                    trace,
                    agent_error: Some(reason),
                    queued,
                });
            }
        };
        let tmp = Concept {
            type_: "Compass".to_string(),
            resource: Some(facts.module.clone()),
            body: next.clone(),
            ..Default::default()
        };
        match tools_km::critic_concept(&tmp, conn) {
            Ok(result) => {
                fact_errors = result.errors.clone();
                trace.push((cycle, result.errors, result.quality_score));
            }
            Err(e) => return Err(tools_km::ModuleResolutionError(e.0)),
        }
        draft = next;
        if fact_errors.is_empty() {
            break;
        }
    }
    let concept =
        tools_km::compass_concept_from_body(conn, bundle, &facts.module, resolved_repo, &draft)?;
    Ok(CompassLlmOutcome {
        concept,
        mode: "llm".to_string(),
        cycles: trace.len(),
        fact_errors,
        trace,
        agent_error: None,
        queued,
    })
}

/// The agent-sync path: the agent CLI drafts, the deterministic generator
/// stands in when it yields nothing, and either outcome faces the critic.
fn compass_generate_sync(
    conn: &Connection,
    bundle: &Bundle,
    module: &str,
    repo: Option<&str>,
    cli: &str,
    dry_run: bool,
    show_rejections: bool,
) -> ExitCode {
    let outcome = match generate_compass_with_llm(conn, bundle, module, repo, cli, dry_run) {
        Ok(outcome) => outcome,
        Err(e) => return module_error_exit(module, &e),
    };
    let concept = outcome.concept;
    let Ok(result) = tools_km::critic_concept(&concept, conn) else {
        return cli_err("critic execution failed");
    };
    if show_rejections {
        println!("--- critic trace ({} cycle(s)) ---", outcome.trace.len());
        for (cycle, errors, quality) in &outcome.trace {
            let verdict = if errors.is_empty() { "ok" } else { "REJECTED" };
            println!(
                "  cycle {cycle}: quality={quality:.2} ({} error(s)) [{verdict}]",
                errors.len()
            );
            for e in errors.iter().take(3) {
                println!("    - {e}");
            }
        }
        println!();
    }
    if let Some(reason) = &outcome.agent_error {
        println!(
            "LLM backend '{cli}' produced no draft ({reason}); the deterministic compass stands."
        );
    }
    for (kind, id) in &outcome.queued {
        println!("Queued {kind} task {id} while waiting on the agent CLI.");
    }
    let fact_errors = &outcome.fact_errors;
    if dry_run {
        println!(
            "Would write compass ({}): {}",
            outcome.mode, concept.concept_id
        );
        println!("  revise cycles: {}", outcome.cycles);
        println!(
            "  critic verdict: passed={} quality={:.2} errors={} warnings={}",
            title_bool(result.passed),
            result.quality_score,
            result.errors.len(),
            result.warnings.len()
        );
        for e in fact_errors.iter().take(5) {
            println!("    {e}");
        }
        println!("\n--- body (not written) ---\n");
        println!("{}", concept.body);
        return ExitCode::SUCCESS;
    }
    if !fact_errors.is_empty() {
        println!(
            "compass {}: NOT written — {} unresolved fact error(s) after {} revise cycle(s):",
            concept.concept_id,
            fact_errors.len(),
            outcome.cycles
        );
        for e in fact_errors.iter().take(5) {
            println!("    {e}");
        }
        return ExitCode::FAILURE;
    }
    if !result.passed {
        println!(
            "Compass rejected by critic (quality={:.2}, {} error(s)) — not written.",
            result.quality_score,
            result.errors.len()
        );
        for e in &result.errors {
            println!("  ERROR: {e}");
        }
        for w in &result.warnings {
            println!("  warn: {w}");
        }
        return ExitCode::FAILURE;
    }
    let mut concept = concept;
    if let Err(e) = bundle.write_concept(&mut concept) {
        return cli_err(&e.0);
    }
    println!(
        "Generated compass ({}): {}",
        outcome.mode, concept.concept_id
    );
    println!("  revise cycles: {}", outcome.cycles);
    println!("  fact errors: {}", fact_errors.len());
    for e in fact_errors.iter().take(5) {
        println!("    {e}");
    }
    println!("\n--- body ---\n");
    println!("{}", concept.body);
    ExitCode::SUCCESS
}

/// The queue path: one compass-synthesize task carries the facts, and the
/// revise cycles run in the queue.
fn compass_generate_queued(
    conn: &Connection,
    bundle: &Bundle,
    module: &str,
    repo: Option<&str>,
    dry_run: bool,
    show_rejections: bool,
) -> ExitCode {
    if show_rejections {
        println!(
            "(queue backend: revise cycles run in the task queue; there is no critic trace to show)"
        );
    }
    let facts = match tools_km::gather_module_facts(conn, module, repo) {
        Ok(facts) => facts,
        Err(e) => return module_error_exit(module, &e),
    };
    if dry_run {
        println!("--- dry-run: task not queued ---");
        println!(
            "Would queue compass-synthesize task for `{}` ({} symbols, {} key file(s)).",
            facts.module,
            facts.symbol_count,
            facts.key_files.len()
        );
        println!("Re-run without --dry-run to enqueue it.");
        return ExitCode::SUCCESS;
    }
    let task = match tasks::create_task(
        bundle,
        "compass-synthesize",
        &facts.module,
        tools_km::compass_facts_yaml(&facts),
        0,
    ) {
        Ok(task) => task,
        Err(e) => return cli_err(&e.0),
    };
    println!("Queued compass task: {}", task.id);
    println!("Any agent with the cairn skill can process it:");
    println!(
        "  cairn task show {}        # view the task + facts",
        task.id
    );
    println!("  cairn task claim {}       # claim it", task.id);
    println!(
        "  cairn task complete {} --result-file <path>   # submit result",
        task.id
    );
    println!("On completion, run: cairn compass validate  (deterministic critic)");
    ExitCode::SUCCESS
}

#[allow(clippy::too_many_arguments)]
pub(super) fn compass_generate(
    module: &str,
    repo: Option<&str>,
    db: Option<&str>,
    knowledge: Option<&str>,
    use_llm: bool,
    dry_run: bool,
    show_rejections: bool,
) -> ExitCode {
    let bundle = memory_bundle(knowledge, db);
    let conn = match open_db_reader(db) {
        Ok(conn) => conn,
        Err(code) => return code,
    };
    let backend = std::env::var("CAIRN_LLM_BACKEND")
        .unwrap_or_else(|_| "file-queue".to_string())
        .to_lowercase();

    if use_llm && matches!(backend.as_str(), "droid" | "opencode" | "claude") {
        if let Some(cli) = crate::agent_install::which(&backend)
            .is_some()
            .then_some(backend.as_str())
        {
            return compass_generate_sync(
                &conn,
                &bundle,
                module,
                repo,
                cli,
                dry_run,
                show_rejections,
            );
        }
        eprintln!("LLM backend '{backend}' not found on PATH; using the deterministic generator.");
    } else if use_llm {
        return compass_generate_queued(&conn, &bundle, module, repo, dry_run, show_rejections);
    }

    let concept = match tools_km::generate_compass(&conn, &bundle, module, repo) {
        Ok(concept) => concept,
        Err(e) => return module_error_exit(module, &e),
    };
    let Ok(result) = tools_km::critic_concept(&concept, &conn) else {
        return cli_err("critic execution failed");
    };
    if dry_run {
        println!("--- critic verdict (dry-run; nothing written) ---");
        critic_verdict_lines(&result);
        println!("\n--- body (not written) ---\n");
        println!("{}", concept.body);
        return ExitCode::SUCCESS;
    }
    if !result.passed {
        println!(
            "Compass rejected by critic (quality={:.2}, {} error(s)) — not written.",
            result.quality_score,
            result.errors.len()
        );
        for e in &result.errors {
            println!("  ERROR: {e}");
        }
        for w in &result.warnings {
            println!("  warn: {w}");
        }
        println!(
            "\nThe deterministic generator is graph-sourced, so this usually means \
             a stale graph (run `cairn build`) or a generator bug."
        );
        return ExitCode::FAILURE;
    }
    let mut concept = concept;
    if let Err(e) = bundle.write_concept(&mut concept) {
        return cli_err(&e.0);
    }
    println!("Generated compass: {}", concept.concept_id);
    println!(
        "  quality: {:.2}, errors: {}",
        result.quality_score,
        result.errors.len()
    );
    for e in &result.errors {
        println!("  ERROR: {e}");
    }
    println!("\n--- body ---\n");
    println!("{}", concept.body);
    ExitCode::SUCCESS
}

pub(super) fn compass_gaps(db: Option<&str>, knowledge: Option<&str>) -> ExitCode {
    let bundle = memory_bundle(knowledge, db);
    let conn = match open_db_reader(db) {
        Ok(conn) => conn,
        Err(code) => return code,
    };
    let gaps = tools_km::detect_gaps(&conn, &bundle);
    if gaps.is_empty() {
        let symbols: i64 = conn
            .query_row("SELECT COUNT(*) FROM symbols", [], |r| r.get(0))
            .unwrap_or(0);
        if symbols == 0 {
            println!(
                "No indexed symbols in the store: no modules to cover (run `cairn build` first)."
            );
        } else {
            println!("No coverage gaps (all modules have compass files).");
        }
        return ExitCode::SUCCESS;
    }
    println!("{} modules without compass coverage:", gaps.len());
    for g in &gaps {
        println!("  {g}");
    }
    ExitCode::SUCCESS
}

#[allow(clippy::too_many_arguments)]
pub(super) fn compass_flow(
    entry: &str,
    db: Option<&str>,
    knowledge: Option<&str>,
    dry_run: bool,
    as_workflow: bool,
    max_steps: Option<i64>,
    use_llm: bool,
    entry_id: Option<&str>,
) -> ExitCode {
    let bundle = memory_bundle(knowledge, db);
    let conn = match open_db_reader(db) {
        Ok(conn) => conn,
        Err(code) => return code,
    };
    if let Some(id) = entry_id
        && cairn_query::graph::find_definition_by_id(&conn, id).is_none()
    {
        return cli_err(&format!(
            "unknown --entry-id '{id}': no symbol in this store has that id."
        ));
    }

    if entry_id.is_none() {
        let defs: Vec<_> = cairn_query::graph::find_definition(&conn, entry, 50)
            .unwrap_or_default()
            .into_iter()
            .filter(|d| d.name == entry || d.qualified_name.as_deref() == Some(entry))
            .collect();
        if defs.len() > 1 {
            println!(
                "`{entry}` is ambiguous: {} symbols share the name.",
                defs.len()
            );
            for d in &defs {
                println!("  {}  {} ({})", d.id, d.file_path, d.repo);
            }
            println!(
                "Re-run with --entry-id <id>, or use `cairn compass flow-gaps --generate` \
                 for the batch path."
            );
            return ExitCode::FAILURE;
        }
    }

    let facts = match tools_km::gather_flow_facts(&conn, entry, entry_id) {
        Ok(facts) => facts,
        Err(e) => return cli_err(&e.to_string()),
    };
    if facts.total_steps <= 1 {
        println!("No outgoing calls traced from `{entry}` -- nothing to document.");
        println!("Verify the symbol exists and has resolved callees (run `cairn build` first).");
        return ExitCode::FAILURE;
    }

    if use_llm {
        if as_workflow || max_steps.is_some() {
            println!(
                "(--as-workflow and --max-steps are ignored with --use-llm: the queue promotes \
                 a compass, not a workflow)"
            );
        }
        if dry_run {
            println!("--- dry-run: task not queued ---");
            println!(
                "Would queue flow-synthesize task for `{entry}` ({} step(s)).",
                facts.total_steps
            );
            println!("Re-run without --dry-run to enqueue it.");
            return ExitCode::SUCCESS;
        }
        let key = match tools_km::flow_coverage_key(&conn, entry, entry_id, &facts) {
            Ok(key) => key,
            Err(e) => return cli_err(&e.to_string()),
        };
        let task = match tasks::create_task(
            &bundle,
            "flow-synthesize",
            &key,
            tools_km::flow_facts_yaml(&facts),
            0,
        ) {
            Ok(task) => task,
            Err(e) => return cli_err(&e.0),
        };
        println!(
            "Traced {} step(s) from `{entry}` across {} module(s).",
            facts.total_steps,
            facts.modules.len()
        );
        println!("Queued flow task: {}", task.id);
        println!("Any agent with the cairn skill can process it:");
        println!(
            "  cairn task show {}        # view the task + facts",
            task.id
        );
        println!("  cairn task claim {}       # claim it", task.id);
        println!(
            "  cairn task complete {} --result-file <path>   # submit result",
            task.id
        );
        let safe_id = key.replace(['/', '.', '#'], "-");
        println!("On completion, the critic auto-promotes to compass/flow-{safe_id}.");
        return ExitCode::SUCCESS;
    }

    println!(
        "Traced {} step(s) from `{entry}` across {} module(s).",
        facts.total_steps,
        facts.modules.len()
    );
    if !facts.branches.is_empty() {
        println!("  branch points: {}", facts.branches.len());
    }
    if !facts.leaves.is_empty() {
        println!("  terminal calls: {}", facts.leaves.len());
    }
    println!();

    let concept = match tools_km::generate_flow_compass(&conn, entry, entry_id, &facts, None, None)
    {
        Ok(concept) => concept,
        Err(e) => return cli_err(&e.to_string()),
    };
    let Ok(result) = tools_km::critic_concept(&concept, &conn) else {
        return cli_err("critic execution failed");
    };

    let mut steps = Vec::new();
    if as_workflow {
        steps = tools_km::flow_to_workflow(&facts, max_steps.unwrap_or(20) as usize);
        if dry_run {
            println!("--- workflow steps (not written) ---");
            for (i, step) in steps.iter().enumerate() {
                println!("  {}. {}", i + 1, step.name.clone().unwrap_or_default());
                if let Some(desc) = &step.description
                    && !desc.is_empty()
                {
                    println!("     {desc}");
                }
            }
            println!();
        }
    }

    if dry_run {
        println!("--- flow trace ---");
        for line in &facts.chain_lines {
            println!("  {line}");
        }
        println!("\n--- critic verdict (dry-run; nothing written) ---");
        critic_verdict_lines(&result);
        println!("\n--- body (not written) ---\n");
        println!("{}", concept.body);
        return ExitCode::SUCCESS;
    }

    if !result.passed {
        println!(
            "Flow compass rejected by critic (quality={:.2}, {} error(s)) -- not written.",
            result.quality_score,
            result.errors.len()
        );
        for e in &result.errors {
            println!("  ERROR: {e}");
        }
        for w in &result.warnings {
            println!("  warn: {w}");
        }
        println!(
            "\nThe flow body is graph-sourced, so this usually means a stale graph \
             (run `cairn build`) or a generator bug."
        );
        return ExitCode::FAILURE;
    }

    let mut concept = concept;
    if let Err(e) = bundle.write_concept(&mut concept) {
        return cli_err(&e.0);
    }
    println!("Generated flow compass: {}", concept.concept_id);
    println!(
        "  quality: {:.2}, errors: {}",
        result.quality_score,
        result.errors.len()
    );
    println!("\n--- body ---\n");
    println!("{}", concept.body);

    if as_workflow {
        let workflow_cid = match tools_km::generate_flow_workflow(
            &bundle,
            entry,
            &facts,
            max_steps.unwrap_or(20) as usize,
        ) {
            Ok(cid) => cid,
            Err(e) => {
                return cli_err(&format!(
                    "flow compass {} was written, but its workflow was not: {}",
                    concept.concept_id, e.0
                ));
            }
        };
        println!(
            "Generated flow workflow: {workflow_cid} ({} steps)",
            steps.len()
        );
        println!("  Trace with: cairn knowledge workflow trace \"Flow: {entry}\"");
    }
    ExitCode::SUCCESS
}

/// pathlib `Path(suffix).parent/stem` rendering for a colliding flow title.
fn flow_gap_suffix_stem(resource: &str, fname: &str) -> String {
    let suffix = match resource.split_once('#') {
        Some((_, s)) => s,
        None => fname,
    };
    if suffix.contains('/') {
        let path = Path::new(suffix);
        let parent = path.parent().and_then(|p| p.to_str()).unwrap_or("");
        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or(suffix);
        format!("{parent}/{stem}")
    } else {
        Path::new(suffix)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(suffix)
            .to_string()
    }
}

pub(super) fn compass_flow_gaps(
    min_edges: i64,
    generate: bool,
    limit: i64,
    dry_run: bool,
    db: Option<&str>,
    knowledge: Option<&str>,
) -> ExitCode {
    let bundle = memory_bundle(knowledge, db);
    let conn = match open_db_reader(db) {
        Ok(conn) => conn,
        Err(code) => return code,
    };
    if limit != 0 && !generate {
        println!("(--limit applies only with --generate)");
    }
    let result = match tools_km::detect_flow_gaps(&conn, &bundle, min_edges) {
        Ok(result) => result,
        Err(e) => return cli_err(&e.0),
    };
    for cid in &result.unreadable {
        println!("WARNING: unreadable flow compass file skipped: {cid}");
    }
    let uncovered = result.uncovered;
    let covered = result.covered;
    if uncovered.is_empty() && covered.is_empty() {
        println!(
            "No candidate flows found (min-edges={min_edges}). Run `cairn build` first, \
             or lower --min-edges."
        );
        return ExitCode::SUCCESS;
    }

    if generate {
        let targets: &[tools_km::FlowGapEntry] = if limit <= 0 {
            &uncovered
        } else {
            let n = (limit as usize).min(uncovered.len());
            &uncovered[..n]
        };
        println!(
            "Generating {} flow compass(es) (min-edges={}, {} already documented)...",
            targets.len(),
            min_edges,
            covered.len()
        );
        if dry_run {
            println!("(dry-run: nothing will be written)");
        }
        println!();

        let (mut generated, mut rejected, mut skipped, mut errors) =
            (0usize, 0usize, 0usize, 0usize);
        for entry in targets {
            let fname = entry.file.rsplit('/').next().unwrap_or(&entry.file);
            let display_title = if entry.colliding {
                format!(
                    "Flow: {} ({})",
                    entry.name,
                    flow_gap_suffix_stem(&entry.resource, fname)
                )
            } else {
                format!("Flow: {}", entry.name)
            };
            let entry_id = Some(entry.id.as_str());
            let facts = match tools_km::gather_flow_facts(&conn, &entry.name, entry_id) {
                Ok(facts) => facts,
                Err(e) => {
                    println!("  ERROR {display_title} ({e})");
                    errors += 1;
                    continue;
                }
            };
            if facts.total_steps <= 1 {
                println!("  SKIP  {:40} (no outgoing calls)", entry.name);
                skipped += 1;
                continue;
            }
            let concept = match tools_km::generate_flow_compass(
                &conn,
                &entry.name,
                entry_id,
                &facts,
                Some(&entry.resource),
                Some(&display_title),
            ) {
                Ok(concept) => concept,
                Err(e) => {
                    println!("  ERROR {display_title} ({e})");
                    errors += 1;
                    continue;
                }
            };
            let critic_result = match tools_km::critic_concept(&concept, &conn) {
                Ok(result) => result,
                Err(e) => {
                    println!("  ERROR {display_title} ({})", e.0);
                    errors += 1;
                    continue;
                }
            };
            if !critic_result.passed {
                println!(
                    "  REJECT {display_title} (quality={:.2})",
                    critic_result.quality_score
                );
                for e in &critic_result.errors {
                    println!("    ERROR: {e}");
                }
                for w in &critic_result.warnings {
                    println!("    warn: {w}");
                }
                rejected += 1;
                continue;
            }
            if dry_run {
                println!("  WOULD  {display_title}");
                generated += 1;
                continue;
            }
            let mut concept = concept;
            if let Err(e) = bundle.write_concept(&mut concept) {
                println!("  ERROR {display_title} ({})", e.0);
                errors += 1;
                continue;
            }
            println!(
                "  OK    {display_title}  (steps={}, quality={:.2})",
                facts.total_steps, critic_result.quality_score
            );
            generated += 1;
        }

        println!();
        let action = if dry_run {
            "would generate"
        } else {
            "generated"
        };
        println!(
            "Batch complete: {action} {generated}, {rejected} rejected, {skipped} skipped, \
             {errors} error(s)."
        );
        if !dry_run && (rejected > 0 || errors > 0) {
            return ExitCode::FAILURE;
        }
        return ExitCode::SUCCESS;
    }

    if !uncovered.is_empty() {
        println!(
            "{} undocumented flow(s) (min-edges={}, {} already documented):",
            uncovered.len(),
            min_edges,
            covered.len()
        );
        for e in &uncovered {
            let fname = e.file.rsplit('/').next().unwrap_or(&e.file);
            println!("  {:40} out={:3}  {}", e.name, e.out_edges, fname);
        }
    } else {
        println!(
            "All candidate flows are documented ({} total).",
            covered.len()
        );
    }
    if !covered.is_empty() {
        println!("\nAlready documented ({}):", covered.len());
        for e in &covered {
            let fname = e.file.rsplit('/').next().unwrap_or(&e.file);
            println!("  {:40} out={:3}  {}  [DONE]", e.name, e.out_edges, fname);
        }
    }
    ExitCode::SUCCESS
}
