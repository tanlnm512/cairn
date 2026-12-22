//! `agent-eval`: run headless Claude Code on the bench fixture with the current cairn agent
//! integration wired in, and score its tool use, tokens, time and answers. Local only.

mod session;
mod tasks;
mod transcript;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::Duration;

use clap::Parser;
use serde_json::{Map, Value, json};

use crate::flow_bench::corpus;
use crate::flow_bench::score::{ratio, round4};
use crate::flow_bench::{build_cairn, write_json};
use crate::parity::{Halt, exit_code, make_scratch, target_dir};
use session::{Agent, Outcome};
use tasks::Case;
use transcript::CATEGORIES;

const BASELINE_FILE: &str = "baseline.json";
/// Averaged per task, then summed across tasks.
const ADDITIVE: [&str; 9] = [
    "tool_calls",
    "tool_errors",
    "denials",
    "input_tokens",
    "output_tokens",
    "cost_usd",
    "wall_ms",
    "turns",
    "false_alarms",
];
/// Averaged per task, then averaged across tasks.
const RATES: [&str; 7] = [
    "score",
    "recall",
    "precision",
    "gap_detected",
    "completed",
    "structured",
    "cairn_share",
];

fn note(msg: &str) {
    eprintln!("[agent-eval] {msg}");
}

#[derive(Parser)]
#[command(
    name = "agent-eval",
    about = "Run headless Claude Code on the bench fixture with cairn wired in; score tool use, \
             tokens, time and answers. Local only: it spends model tokens, so CI never runs it."
)]
struct Args {
    /// Only these task ids (comma-separated or repeated).
    #[arg(long, value_delimiter = ',')]
    tasks: Vec<String>,
    /// Model alias or name for `claude --model` (default: the account's default model).
    #[arg(long)]
    model: Option<String>,
    /// Runs per task; a task's metrics are the mean over its runs.
    #[arg(long, default_value_t = 1)]
    runs: usize,
    /// Also write the report to the baseline; with --tasks only those tasks are replaced.
    #[arg(long, conflicts_with = "compare")]
    record: bool,
    /// Fail when a metric regresses against the baseline beyond the tolerances.
    #[arg(long)]
    compare: bool,
    /// Largest allowed absolute drop of a task's score or the mean score.
    #[arg(long, default_value_t = 0.1)]
    score_tolerance: f64,
    /// Largest allowed growth ratio of total tokens, tool calls and Grep/Glob scans.
    #[arg(long, default_value_t = 1.25)]
    cost_tolerance: f64,
    /// Largest allowed growth ratio of total wall time.
    #[arg(long, default_value_t = 1.5)]
    time_tolerance: f64,
    /// Spend cap per run, passed to `claude --max-budget-usd`.
    #[arg(long, default_value_t = 2.0)]
    budget_usd: f64,
    /// Seconds before a run is killed and counted as not completed.
    #[arg(long, default_value_t = 600)]
    timeout: u64,
    /// Claude Code executable.
    #[arg(long, default_value = "claude")]
    claude: String,
    /// Drive this cairn binary instead of building from the tree.
    #[arg(long)]
    cairn_exe: Option<PathBuf>,
    /// Build and drive the debug binary instead of the release one.
    #[arg(long, conflicts_with = "cairn_exe")]
    debug: bool,
    /// Report path (default: <target>/agent-eval/report.json).
    #[arg(long)]
    json: Option<PathBuf>,
    #[arg(long)]
    keep_scratch: bool,
}

struct Tolerance {
    score: f64,
    cost: f64,
    time: f64,
}

fn row(run: usize, case: &Case, outcome: &Outcome) -> Value {
    let got = transcript::parse(&outcome.stream);
    let verdict = case.score(&got.answer);
    let cairn_calls = ["cairn_mcp", "cairn_cli"]
        .iter()
        .filter_map(|c| got.categories.get(c))
        .sum::<usize>();
    let mut row = json!({
        "run": run,
        "model": got.model,
        "completed": got.completed && outcome.failure.is_none(),
        "score": if got.terms_added > 0 { 0.0 } else { verdict.score },
        "terms_added": got.terms_added,
        "structured": verdict.structured,
        "recall": verdict.recall,
        "precision": verdict.precision,
        "gap_detected": verdict.gap_detected,
        "false_alarms": verdict.false_alarms,
        "tool_calls": got.tool_calls,
        "cairn_share": ratio(cairn_calls, got.tool_calls),
        "tool_errors": got.tool_errors,
        "denials": got.denials,
        "input_tokens": got.input_tokens,
        "output_tokens": got.output_tokens,
        "cost_usd": round4(got.cost_usd),
        "wall_ms": outcome.wall_ms,
        "turns": got.turns,
        "tools": got.tools,
    });
    for category in CATEGORIES {
        row[category] = json!(got.categories.get(category).copied().unwrap_or(0));
    }
    if let Some(failure) = &outcome.failure {
        row["error"] = json!(failure);
    }
    row
}

fn number(value: &Value) -> Option<f64> {
    match value {
        Value::Bool(flag) => Some(f64::from(u8::from(*flag))),
        other => other.as_f64(),
    }
}

fn mean(values: &[f64]) -> Option<f64> {
    (!values.is_empty()).then(|| round4(values.iter().sum::<f64>() / values.len() as f64))
}

fn metric_keys() -> impl Iterator<Item = &'static str> {
    RATES.into_iter().chain(ADDITIVE).chain(CATEGORIES)
}

fn task_block(case: &Case, rows: Vec<Value>) -> Value {
    let mut means = Map::new();
    for key in metric_keys() {
        let values: Vec<f64> = rows.iter().filter_map(|row| number(&row[key])).collect();
        if let Some(value) = mean(&values) {
            means.insert(key.to_string(), json!(value));
        }
    }
    json!({"kind": case.task.kind.label(), "mean": means, "runs": rows})
}

/// Totals over task means: rates averaged, counts summed, so merged baselines stay consistent.
fn totals(tasks: &Map<String, Value>) -> Value {
    let column = |key: &str| -> Vec<f64> {
        tasks
            .values()
            .filter_map(|task| task["mean"][key].as_f64())
            .collect()
    };
    let mut out = Map::new();
    out.insert("tasks".into(), json!(tasks.len()));
    for key in RATES {
        if let Some(value) = mean(&column(key)) {
            out.insert(key.into(), json!(value));
        }
    }
    for key in ADDITIVE.into_iter().chain(CATEGORIES) {
        out.insert(key.into(), json!(round4(column(key).iter().sum())));
    }
    let scans = ["grep", "glob"]
        .iter()
        .map(|key| out[*key].as_f64().unwrap_or(0.0))
        .sum::<f64>();
    out.insert("scans".into(), json!(round4(scans)));
    Value::Object(out)
}

/// Every metric worse than the baseline beyond `tolerance`, over the tasks both ran.
fn regressions(baseline: &Value, now: &Value, tolerance: &Tolerance, full: bool) -> Vec<String> {
    let (Some(recorded), Some(current)) = (baseline["tasks"].as_object(), now["tasks"].as_object())
    else {
        return vec!["baseline or report has no tasks".to_string()];
    };
    let mut found = Vec::new();
    let (mut was_tasks, mut is_tasks) = (Map::new(), Map::new());
    let get = |value: &Value, key: &str| value[key].as_f64().unwrap_or(0.0);
    for (id, base) in recorded {
        let Some(task) = current.get(id) else {
            if full {
                found.push(format!("{id}: task no longer runs"));
            }
            continue;
        };
        for key in ["score", "completed"] {
            let (was, is) = (get(&base["mean"], key), get(&task["mean"], key));
            let slack = if key == "score" { tolerance.score } else { 0.0 };
            if is + slack + 1e-9 < was {
                found.push(format!("{id}: {key} fell {was} -> {is}"));
            }
        }
        was_tasks.insert(id.clone(), base.clone());
        is_tasks.insert(id.clone(), task.clone());
    }
    let (was, is) = (totals(&was_tasks), totals(&is_tasks));
    let (was_score, is_score) = (get(&was, "score"), get(&is, "score"));
    if is_score + tolerance.score + 1e-9 < was_score {
        found.push(format!("mean score fell {was_score} -> {is_score}"));
    }
    for (key, ratio, slack) in [
        ("input_tokens", tolerance.cost, 0.0),
        ("output_tokens", tolerance.cost, 0.0),
        ("tool_calls", tolerance.cost, 1.0),
        ("scans", tolerance.cost, 1.0),
        ("wall_ms", tolerance.time, 0.0),
    ] {
        let (before, after) = (get(&was, key), get(&is, key));
        if after > (before * ratio).max(before + slack) {
            found.push(format!("{key} {before} -> {after} exceeds {ratio}x"));
        }
    }
    let (before, after) = (get(&was, "false_alarms"), get(&is, "false_alarms"));
    if after > before + 1e-9 {
        found.push(format!("false_alarms rose {before} -> {after}"));
    }
    found
}

fn claude_version(claude: &str) -> Result<String, String> {
    let output = Command::new(claude)
        .arg("--version")
        .output()
        .map_err(|err| {
            format!("cannot run {claude}: {err}; install Claude Code or pass --claude")
        })?;
    if !output.status.success() {
        return Err(format!("{claude} --version failed: {}", output.status));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

fn measure(
    cases: &[Case],
    cairn: &Path,
    scratch: &Path,
    transcripts: &Path,
    agent: &Agent<'_>,
    runs: usize,
) -> Result<Map<String, Value>, String> {
    let mut tasks = Map::new();
    for case in cases {
        let id = &case.task.id;
        let prompt = case.prompt();
        let mut rows = Vec::new();
        for run in 1..=runs {
            let sandbox = session::prepare(
                cairn,
                &scratch.join(format!("{id}-{run}")),
                case.gap.as_ref(),
                &case.task.terms,
            )?;
            let transcript = transcripts.join(format!("{id}-{run}.jsonl"));
            let outcome = sandbox.run_agent(agent, &prompt, &transcript)?;
            drop(sandbox);
            let row = row(run, case, &outcome);
            note(&format!(
                "{id} run {run}: score={} calls={} cairn={} tokens_in={} secs={}{}",
                row["score"],
                row["tool_calls"],
                row["cairn_mcp"],
                row["input_tokens"],
                outcome.wall_ms / 1000,
                outcome
                    .failure
                    .as_deref()
                    .map(|f| format!(" ({f})"))
                    .unwrap_or_default()
            ));
            rows.push(row);
        }
        tasks.insert(id.clone(), task_block(case, rows));
    }
    Ok(tasks)
}

fn print_summary(report: &Value) {
    println!(
        "{:<26} {:>6} {:>6} {:>5} {:>4} {:>4} {:>4} {:>5} {:>9} {:>7} {:>7} {:>6}",
        "task",
        "score",
        "calls",
        "mcp",
        "cli",
        "grep",
        "glob",
        "read",
        "in_tok",
        "out_tok",
        "usd",
        "secs"
    );
    let line = |name: &str, m: &Value| {
        let get = |key: &str| m[key].as_f64().unwrap_or(0.0);
        println!(
            "{name:<26} {:>6.3} {:>6.1} {:>5.1} {:>4.1} {:>4.1} {:>4.1} {:>5.1} {:>9.0} {:>7.0} {:>7.3} {:>6.1}",
            get("score"),
            get("tool_calls"),
            get("cairn_mcp"),
            get("cairn_cli"),
            get("grep"),
            get("glob"),
            get("read"),
            get("input_tokens"),
            get("output_tokens"),
            get("cost_usd"),
            get("wall_ms") / 1000.0
        );
    };
    for (id, task) in report["tasks"].as_object().into_iter().flatten() {
        line(id, &task["mean"]);
    }
    line("total", &report["totals"]);
}

fn read_json(path: &Path) -> Result<Value, String> {
    let text = fs::read_to_string(path).map_err(|err| format!("read {}: {err}", path.display()))?;
    serde_json::from_str(&text).map_err(|err| format!("parse {}: {err}", path.display()))
}

fn record(path: &Path, report: &Value, partial: bool) -> Result<(), String> {
    let mut merged = report.clone();
    if partial && path.exists() {
        let mut tasks = read_json(path)?["tasks"]
            .as_object()
            .cloned()
            .unwrap_or_default();
        for (id, task) in report["tasks"].as_object().into_iter().flatten() {
            tasks.insert(id.clone(), task.clone());
        }
        merged["totals"] = totals(&tasks);
        merged["tasks"] = Value::Object(tasks);
    }
    write_json(path, &merged)
}

fn execute(args: &Args) -> Result<u8, Halt> {
    if std::env::var_os("CI").is_some() {
        return Err(
            "agent-eval spends model tokens and runs only locally; refusing under CI".into(),
        );
    }
    if args.runs == 0 {
        return Err("--runs must be at least 1".into());
    }
    let root = corpus::bench_root();
    let mut cases = tasks::load(&root)?;
    let unknown: Vec<&str> = args
        .tasks
        .iter()
        .filter(|id| !cases.iter().any(|case| &case.task.id == *id))
        .map(String::as_str)
        .collect();
    if !unknown.is_empty() {
        return Err(format!("unknown task ids: {}", unknown.join(", ")).into());
    }
    if !args.tasks.is_empty() {
        cases.retain(|case| args.tasks.contains(&case.task.id));
    }
    let claude_version = claude_version(&args.claude)?;
    let exe = match &args.cairn_exe {
        Some(exe) => exe.clone(),
        None => build_cairn(args.debug)?,
    };
    let exe = fs::canonicalize(&exe).map_err(|err| format!("{}: {err}", exe.display()))?;
    let out_dir = target_dir().join("agent-eval");
    let transcripts = out_dir.join("transcripts");
    fs::create_dir_all(&transcripts)
        .map_err(|err| format!("mkdir {}: {err}", transcripts.display()))?;
    let scratch = make_scratch("cairn-agent-eval-")?;
    note(&format!("{claude_version}; scratch {}", scratch.display()));
    let agent = Agent {
        claude: &args.claude,
        model: args.model.as_deref(),
        budget_usd: args.budget_usd,
        timeout: Duration::from_secs(args.timeout),
    };
    let measured = measure(&cases, &exe, &scratch, &transcripts, &agent, args.runs);
    if args.keep_scratch {
        note(&format!("scratch kept: {}", scratch.display()));
    } else {
        let _ = fs::remove_dir_all(&scratch);
    }
    let tasks = measured?;
    let report = json!({
        "claude_version": claude_version,
        "requested_model": args.model.as_deref().unwrap_or("default"),
        "runs": args.runs,
        "totals": totals(&tasks),
        "tasks": tasks,
    });
    print_summary(&report);
    let out = args
        .json
        .clone()
        .unwrap_or_else(|| out_dir.join("report.json"));
    write_json(&out, &report)?;
    note(&format!(
        "wrote {}; transcripts in {}",
        out.display(),
        transcripts.display()
    ));
    let baseline_path = root.join("agent-eval").join(BASELINE_FILE);
    if args.record {
        record(&baseline_path, &report, !args.tasks.is_empty())?;
        note(&format!("recorded {}", baseline_path.display()));
    }
    if !args.compare {
        return Ok(0);
    }
    let baseline = read_json(&baseline_path)?;
    if baseline["requested_model"] != report["requested_model"] {
        note(&format!(
            "baseline model {} differs from this run's {}; deltas mix models",
            baseline["requested_model"], report["requested_model"]
        ));
    }
    let tolerance = Tolerance {
        score: args.score_tolerance,
        cost: args.cost_tolerance,
        time: args.time_tolerance,
    };
    let failures = regressions(&baseline, &report, &tolerance, args.tasks.is_empty());
    if failures.is_empty() {
        println!("compare: no regression against {}", baseline_path.display());
        return Ok(0);
    }
    for failure in failures {
        println!("FAIL {failure}");
    }
    Ok(1)
}

pub fn run(args: &[String]) -> ExitCode {
    let args = match Args::try_parse_from(
        std::iter::once("agent-eval".to_string()).chain(args.iter().cloned()),
    ) {
        Ok(args) => args,
        Err(err) => {
            let _ = err.print();
            return ExitCode::from(u8::try_from(err.exit_code()).unwrap_or(2));
        }
    };
    exit_code(execute(&args))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(score: f64, input_tokens: u64, grep: u64) -> Value {
        json!({"tasks": {"impact": {"mean": {
            "score": score, "completed": 1.0, "input_tokens": input_tokens,
            "tool_calls": 4, "grep": grep, "wall_ms": 1000,
        }}}})
    }

    #[test]
    fn compare_flags_score_drops_cost_growth_and_lost_tasks() {
        let tolerance = Tolerance {
            score: 0.1,
            cost: 1.25,
            time: 1.5,
        };
        let base = report(1.0, 1000, 0);
        assert!(regressions(&base, &report(0.9, 1250, 1), &tolerance, true).is_empty());
        assert_eq!(
            regressions(&base, &report(0.8, 1300, 2), &tolerance, true).len(),
            4
        );
        let gone = json!({"tasks": {}});
        assert_eq!(
            regressions(&base, &gone, &tolerance, true),
            ["impact: task no longer runs"]
        );
        assert!(regressions(&base, &gone, &tolerance, false).is_empty());
    }
}
