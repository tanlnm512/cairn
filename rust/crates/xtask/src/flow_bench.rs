//! `flow-bench`: story-to-flow benchmark over the conduit-mini fixture (step recall and precision,
//! planted acceptance-criterion gaps, token cost against a grep baseline).

pub(crate) mod corpus;
mod repeat;
pub(crate) mod score;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use cairn_query::json_compat::dumps_sorted;
use clap::Parser;
use serde_json::{Map, Value, json};

use crate::closure_bench::path_with_cargo_bin;
use crate::parity::{Halt, exit_code, make_scratch, rust_workspace, target_dir};
use corpus::{FIXTURE, Gap, Story};
use score::{Found, Reported, round4, tokens};

/// Probed in order; the first one the binary offers is the primary approach.
const APPROACHES: [&str; 4] = ["story", "ask", "ask-flow", "pack"];
const PACK_BUDGET: &str = "2000";
const LOWER_IS_WORSE: [&str; 5] = [
    "mean_recall",
    "mean_precision",
    "mean_order",
    "criteria_located",
    "gaps_detected",
];

fn note(msg: &str) {
    eprintln!("[flow-bench] {msg}");
}

#[derive(Parser)]
#[command(
    name = "flow-bench",
    about = "Story-to-flow benchmark: step recall/precision, planted gaps, token cost vs grep."
)]
struct Args {
    /// Drive this cairn binary instead of building from the tree.
    #[arg(long)]
    cairn_exe: Option<PathBuf>,
    /// Build and drive the debug binary instead of the release one.
    #[arg(long, conflicts_with = "cairn_exe")]
    debug: bool,
    /// Report path (default: <target>/flow-bench/report.json).
    #[arg(long)]
    json: Option<PathBuf>,
    /// Also write the report to rust/golden/bench/baseline.json.
    #[arg(long, conflicts_with = "compare")]
    record: bool,
    /// Fail when any metric regresses against rust/golden/bench/baseline.json.
    #[arg(long)]
    compare: bool,
    /// Max token-cost ratio against the baseline before --compare fails.
    #[arg(long, default_value_t = 1.10)]
    tolerance: f64,
    #[arg(long)]
    keep_scratch: bool,
}

struct Cairn {
    exe: PathBuf,
    home: PathBuf,
}

impl Cairn {
    fn command(&self, cwd: &Path) -> Command {
        let mut cmd = Command::new(&self.exe);
        for (key, _) in std::env::vars_os() {
            if key.to_string_lossy().starts_with("CAIRN_") {
                cmd.env_remove(key);
            }
        }
        cmd.current_dir(cwd)
            .env("CAIRN_HOME", &self.home)
            .env("CAIRN_TELEMETRY", "off")
            .env("NO_COLOR", "1");
        cmd
    }

    fn run(&self, cwd: &Path, args: &[&str]) -> Result<String, String> {
        let output = self
            .command(cwd)
            .args(args)
            .output()
            .map_err(|err| format!("cannot run {}: {err}", self.exe.display()))?;
        if !output.status.success() {
            return Err(format!(
                "cairn {} failed ({}): {}{}",
                args.join(" "),
                output.status,
                String::from_utf8_lossy(&output.stderr).trim(),
                String::from_utf8_lossy(&output.stdout).trim()
            ));
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    fn offers(&self, cwd: &Path, subcommand: &str) -> bool {
        self.command(cwd)
            .args([subcommand, "--help"])
            .output()
            .is_ok_and(|output| output.status.success())
    }
}

pub(crate) fn build_cairn(debug: bool) -> Result<PathBuf, Halt> {
    let mut cmd = Command::new("cargo");
    cmd.args(["build", "-p", "cairn-cli"]);
    if !debug {
        cmd.arg("--release");
    }
    let status = cmd
        .current_dir(rust_workspace())
        .env("PATH", path_with_cargo_bin())
        .status()
        .map_err(|err| format!("cannot run cargo: {err}"))?;
    if !status.success() {
        return Err(format!("cargo build of cairn-cli failed: {status}").into());
    }
    let profile = if debug { "debug" } else { "release" };
    Ok(target_dir().join(profile).join("cairn"))
}

/// `cairn build` indexes repositories only; a bare `git init` makes the copy one.
pub(crate) fn git_init(repo: &Path) -> Result<(), String> {
    let status = Command::new("git")
        .args(["init", "-q"])
        .current_dir(repo)
        .status()
        .map_err(|err| format!("cannot run git: {err}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("git init in {} failed: {status}", repo.display()))
    }
}

struct Store {
    repo: PathBuf,
    db: String,
    knowledge: String,
}

fn build_store(
    cairn: &Cairn,
    source: &Path,
    dir: &Path,
    gap: Option<&Gap>,
) -> Result<Store, String> {
    let repo = dir.join(FIXTURE);
    corpus::copy_tree(source, &repo)?;
    if let Some(gap) = gap {
        corpus::plant(&repo, gap)?;
    }
    git_init(&repo)?;
    let db = dir.join("store.kg").to_string_lossy().into_owned();
    let workspace = repo.to_string_lossy().into_owned();
    cairn.run(&repo, &["build", "--workspace", &workspace, "--db", &db])?;
    Ok(Store {
        repo,
        db,
        knowledge: dir.join("knowledge").to_string_lossy().into_owned(),
    })
}

struct Answer {
    output: String,
    found: Vec<Found>,
    reported: Reported,
}

fn parse(output: &str, what: &str) -> Result<Value, String> {
    serde_json::from_str(output).map_err(|err| format!("{what}: output is not JSON: {err}"))
}

fn answer(cairn: &Cairn, store: &Store, approach: &str, story: &str) -> Result<Answer, String> {
    let db = store.db.as_str();
    let knowledge = store.knowledge.as_str();
    let ask = || {
        cairn.run(
            &store.repo,
            &["ask", "--json", "--db", db, "--knowledge", knowledge, story],
        )
    };
    match approach {
        "story" | "pack" => {
            let output = if approach == "pack" {
                let args = ["pack", "--json", "--budget", PACK_BUDGET, "--db", db];
                let tail = ["--knowledge", knowledge, "--task", story];
                cairn.run(&store.repo, &[&args[..], &tail[..]].concat())?
            } else {
                let args = ["story", "--json", "--db", db, "--knowledge", knowledge];
                cairn.run(&store.repo, &[&args[..], &[story]].concat())?
            };
            let value = parse(&output, approach)?;
            Ok(Answer {
                found: score::steps_from_answer(&value),
                reported: score::reported_from_json(&value),
                output,
            })
        }
        "ask" => {
            let output = ask()?;
            let value = parse(&output, approach)?;
            Ok(Answer {
                found: score::steps_from_ask(&value),
                reported: Reported::default(),
                output,
            })
        }
        "ask-flow" => {
            let asked = ask()?;
            let value = parse(&asked, approach)?;
            let Some(entry) = score::ask_entry(&value) else {
                return Ok(Answer {
                    output: asked,
                    found: Vec::new(),
                    reported: Reported::default(),
                });
            };
            let known = score::steps_from_ask(&value);
            let args = ["compass", "flow", "--dry-run", "--as-workflow", "--db", db];
            let tail = ["--knowledge", knowledge, entry.as_str()];
            // A leaf entry has no call sequence to trace; the agent is left with the entry alone.
            let (flow, found) = match cairn.run(&store.repo, &[&args[..], &tail[..]].concat()) {
                Ok(flow) => {
                    let found = score::steps_from_workflow(&flow, &known);
                    (flow, found)
                }
                Err(err) => {
                    let entry_only = known.iter().filter(|f| f.symbol == entry).take(1);
                    (err, entry_only.cloned().collect())
                }
            };
            Ok(Answer {
                found,
                reported: Reported::default(),
                output: asked + &flow,
            })
        }
        other => Err(format!("unknown approach {other}")),
    }
}

/// Output as the agent would read it, with scratch paths cut so token counts are stable.
fn charged_tokens(output: &str, scratch: &Path) -> usize {
    let mut text = output.to_string();
    let canonical = fs::canonicalize(scratch).unwrap_or_else(|_| scratch.to_path_buf());
    for prefix in [canonical, scratch.to_path_buf()] {
        text = text.replace(&format!("{}/", prefix.display()), "");
    }
    tokens(&text)
}

fn mean(values: &[f64]) -> f64 {
    if values.is_empty() {
        0.0
    } else {
        round4(values.iter().sum::<f64>() / values.len() as f64)
    }
}

struct Bench<'a> {
    cairn: &'a Cairn,
    scratch: &'a Path,
    stories: &'a [Story],
    gaps: &'a [Gap],
}

impl Bench<'_> {
    fn approach_block(
        &self,
        approach: &str,
        clean: &Store,
        planted: &[(&Gap, Store)],
    ) -> Result<Value, String> {
        let mut stories = Map::new();
        let (mut recall, mut precision, mut order) = (Vec::new(), Vec::new(), Vec::new());
        let (mut total_tokens, mut located, mut criteria, mut alarms) = (0, 0, 0, 0);
        for story in self.stories {
            let got = answer(self.cairn, clean, approach, &story.text)?;
            let steps = score::score_steps(&got.found, &story.expected.steps);
            let verdict = score::score_criteria(&got.reported, &story.expected.criteria, None);
            let cost = charged_tokens(&got.output, self.scratch);
            recall.push(steps.recall);
            precision.push(steps.precision);
            order.push(steps.order);
            total_tokens += cost;
            located += verdict.located;
            criteria += story.expected.criteria.len();
            alarms += verdict.false_alarms;
            stories.insert(
                story.name.clone(),
                json!({
                    "recall": steps.recall,
                    "precision": steps.precision,
                    "order": steps.order,
                    "returned": steps.returned,
                    "tokens": cost,
                    "criteria_located": verdict.located,
                    "false_alarms": verdict.false_alarms,
                }),
            );
        }
        let mut gaps = Map::new();
        let mut detected = 0;
        for (gap, store) in planted {
            let story = self
                .stories
                .iter()
                .find(|s| s.name == gap.story)
                .ok_or_else(|| format!("gap {}: unknown story {}", gap.id, gap.story))?;
            let got = answer(self.cairn, store, approach, &story.text)?;
            let verdict = score::score_criteria(
                &got.reported,
                &story.expected.criteria,
                Some(&gap.criterion),
            );
            detected += usize::from(verdict.detected);
            alarms += verdict.false_alarms;
            gaps.insert(
                gap.id.clone(),
                json!({"detected": verdict.detected, "false_alarms": verdict.false_alarms}),
            );
        }
        Ok(json!({
            "stories": stories,
            "gaps": gaps,
            "totals": {
                "mean_recall": mean(&recall),
                "mean_precision": mean(&precision),
                "mean_order": mean(&order),
                "tokens": total_tokens,
                "criteria_located": located,
                "criteria_total": criteria,
                "gaps_planted": self.gaps.len(),
                "gaps_detected": detected,
                "false_alarms": alarms,
            },
        }))
    }
}

fn grep_block(files: &[(String, String)], stories: &[Story]) -> Value {
    let mut per_story = Map::new();
    let (mut total, mut recall) = (0, Vec::new());
    for story in stories {
        let grep = corpus::grep_baseline(files, story);
        total += grep.tokens;
        recall.push(grep.file_recall);
        per_story.insert(
            story.name.clone(),
            json!({"tokens": grep.tokens, "files_read": grep.files_read, "file_recall": grep.file_recall}),
        );
    }
    json!({"stories": per_story, "totals": {"tokens": total, "mean_file_recall": mean(&recall)}})
}

fn measure(cairn: &Cairn, scratch: &Path) -> Result<Value, String> {
    let root = corpus::bench_root();
    corpus::validate(&root)?;
    let source = root.join(FIXTURE);
    let stories = corpus::load_stories(&root)?;
    let gaps = corpus::load_gaps(&root)?;
    let clean = build_store(cairn, &source, &scratch.join("clean"), None)?;
    let available: Vec<&str> = APPROACHES
        .into_iter()
        .filter(|name| *name != "story" || cairn.offers(&clean.repo, name))
        .collect();
    note(&format!("approaches: {}", available.join(", ")));
    let mut planted = Vec::new();
    for gap in &gaps {
        planted.push((
            gap,
            build_store(cairn, &source, &scratch.join(&gap.id), Some(gap))?,
        ));
    }
    let bench = Bench {
        cairn,
        scratch,
        stories: &stories,
        gaps: &gaps,
    };
    let grep = grep_block(&corpus::fixture_files(&source)?, &stories);
    let grep_tokens = grep["totals"]["tokens"].as_f64().unwrap_or(0.0);
    let mut approaches = Map::new();
    for approach in &available {
        let mut block = bench.approach_block(approach, &clean, &planted)?;
        let spent = block["totals"]["tokens"].as_f64().unwrap_or(0.0);
        block["totals"]["token_ratio_vs_grep"] = json!(if grep_tokens > 0.0 {
            round4(spent / grep_tokens)
        } else {
            0.0
        });
        approaches.insert((*approach).to_string(), block);
    }
    // Last: confirmed flows land in the clean store's bundle, which ask and pack also read.
    let repeat = if available.contains(&"story") {
        bench.repeat_block(&clean)?
    } else {
        Value::Null
    };
    Ok(json!({
        "fixture": FIXTURE,
        "stories": stories.len(),
        "primary": available.first().copied().unwrap_or_default(),
        "approaches": approaches,
        "repeat": repeat,
        "grep_baseline": grep,
    }))
}

/// Every metric that got worse than the baseline; an approach the baseline ran must still run.
fn regressions(baseline: &Value, now: &Value, tolerance: f64) -> Vec<String> {
    let mut found = Vec::new();
    let Some(recorded) = baseline["approaches"].as_object() else {
        return vec!["baseline has no approaches".to_string()];
    };
    for (name, base) in recorded {
        let Some(current) = now["approaches"].get(name) else {
            found.push(format!("{name}: approach no longer runs"));
            continue;
        };
        let metric = |block: &Value, key: &str| block["totals"][key].as_f64().unwrap_or(0.0);
        for key in LOWER_IS_WORSE {
            let (was, is) = (metric(base, key), metric(current, key));
            if is + 1e-9 < was {
                found.push(format!("{name}: {key} fell {was} -> {is}"));
            }
        }
        let (was, is) = (
            metric(base, "false_alarms"),
            metric(current, "false_alarms"),
        );
        if is > was {
            found.push(format!("{name}: false_alarms rose {was} -> {is}"));
        }
        let (was, is) = (metric(base, "tokens"), metric(current, "tokens"));
        if is > was * tolerance {
            found.push(format!("{name}: tokens {was} -> {is} exceed {tolerance}x"));
        }
        for (story, row) in base["stories"].as_object().into_iter().flatten() {
            let was = row["recall"].as_f64().unwrap_or(0.0);
            let is = current["stories"][story]["recall"].as_f64().unwrap_or(0.0);
            if is + 1e-9 < was {
                found.push(format!("{name}/{story}: recall fell {was} -> {is}"));
            }
        }
    }
    found.extend(repeat::regressions(baseline, now, tolerance));
    found
}

fn print_summary(report: &Value) {
    println!(
        "{:<11} {:>7} {:>9} {:>6} {:>7} {:>8} {:>5} {:>6}",
        "approach", "recall", "precision", "order", "tokens", "vs_grep", "gaps", "alarms"
    );
    for (name, block) in report["approaches"].as_object().into_iter().flatten() {
        let total = |key: &str| block["totals"][key].as_f64().unwrap_or(0.0);
        println!(
            "{name:<11} {:>7.4} {:>9.4} {:>6.4} {:>7} {:>8.4} {:>5} {:>6}",
            total("mean_recall"),
            total("mean_precision"),
            total("mean_order"),
            total("tokens"),
            total("token_ratio_vs_grep"),
            format!("{}/{}", total("gaps_detected"), total("gaps_planted")),
            total("false_alarms")
        );
    }
    let repeat = &report["repeat"]["totals"];
    if repeat.is_object() {
        println!(
            "repeat      cache_hits={}/{} run1_tokens={} run2_tokens={} run1_ms={} run2_ms={}",
            repeat["cache_hits"],
            report["stories"],
            repeat["run1_tokens"],
            repeat["run2_tokens"],
            repeat["latency_ms"]["run1"],
            repeat["latency_ms"]["run2"]
        );
    }
    let grep = &report["grep_baseline"]["totals"];
    println!(
        "grep        file_recall={} tokens={}  primary={}",
        grep["mean_file_recall"], grep["tokens"], report["primary"]
    );
}

pub(crate) fn write_json(path: &Path, value: &Value) -> Result<(), String> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent).map_err(|err| format!("mkdir {}: {err}", parent.display()))?;
    }
    fs::write(path, dumps_sorted(value) + "\n")
        .map_err(|err| format!("write {}: {err}", path.display()))
}

fn execute(args: &Args) -> Result<u8, Halt> {
    let exe = match &args.cairn_exe {
        Some(exe) => exe.clone(),
        None => build_cairn(args.debug)?,
    };
    let scratch = make_scratch("cairn-flow-bench-")?;
    note(&format!("scratch {}", scratch.display()));
    let cairn = Cairn {
        exe,
        home: scratch.join("home"),
    };
    let measured = measure(&cairn, &scratch);
    if args.keep_scratch {
        note(&format!("scratch kept: {}", scratch.display()));
    } else {
        let _ = fs::remove_dir_all(&scratch);
    }
    let report = measured?;
    print_summary(&report);
    let out = args
        .json
        .clone()
        .unwrap_or_else(|| target_dir().join("flow-bench").join("report.json"));
    write_json(&out, &report)?;
    note(&format!("wrote {}", out.display()));
    let baseline_path = corpus::bench_root().join("baseline.json");
    if args.record {
        write_json(&baseline_path, &report)?;
        note(&format!("recorded {}", baseline_path.display()));
    }
    if !args.compare {
        return Ok(0);
    }
    let text = fs::read_to_string(&baseline_path)
        .map_err(|err| format!("read {}: {err}", baseline_path.display()))?;
    let baseline: Value = serde_json::from_str(&text)
        .map_err(|err| format!("parse {}: {err}", baseline_path.display()))?;
    let failures = regressions(&baseline, &report, args.tolerance);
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
        std::iter::once("flow-bench".to_string()).chain(args.iter().cloned()),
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

    fn report(recall: f64, tokens: u64, alarms: u64) -> Value {
        json!({"approaches": {"ask-flow": {
            "totals": {"mean_recall": recall, "tokens": tokens, "false_alarms": alarms},
            "stories": {"login": {"recall": recall}},
        }}})
    }

    #[test]
    fn compare_flags_quality_drops_token_growth_and_lost_approaches() {
        let base = report(0.5, 100, 0);
        assert!(regressions(&base, &report(0.5, 110, 0), 1.1).is_empty());
        assert_eq!(regressions(&base, &report(0.4, 111, 1), 1.1).len(), 4);
        assert_eq!(
            regressions(&base, &json!({"approaches": {}}), 1.1),
            ["ask-flow: approach no longer runs"]
        );
    }
}
