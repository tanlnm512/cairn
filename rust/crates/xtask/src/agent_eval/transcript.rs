//! Metrics from one `claude -p --output-format stream-json --verbose` transcript.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

/// Tool-call categories, in report order.
pub(crate) const CATEGORIES: [&str; 9] = [
    "cairn_mcp",
    "cairn_cli",
    "grep",
    "glob",
    "read",
    "instructions",
    "skill",
    "subagent",
    "other",
];

const CAIRN_MCP_PREFIX: &str = "mcp__cairn__";
const GREP_PROGRAMS: [&str; 5] = ["grep", "rg", "egrep", "ag", "ack"];
const GLOB_PROGRAMS: [&str; 4] = ["find", "fd", "ls", "tree"];
const READ_PROGRAMS: [&str; 6] = ["cat", "head", "tail", "sed", "less", "awk"];
/// Where the installed skill, agents and instructions live in the session's workspace.
const INSTRUCTION_DIRS: [&str; 2] = ["/.agents/", "/.claude/"];

#[derive(Debug, Default, PartialEq)]
pub(crate) struct Transcript {
    pub(crate) model: Option<String>,
    pub(crate) tools: BTreeMap<String, usize>,
    pub(crate) categories: BTreeMap<&'static str, usize>,
    pub(crate) tool_calls: usize,
    pub(crate) tool_errors: usize,
    pub(crate) denials: usize,
    /// `cairn term add` calls: no user can approve one in a headless run.
    pub(crate) terms_added: usize,
    /// Every model's input including cache reads and writes, subagents included.
    pub(crate) input_tokens: u64,
    pub(crate) output_tokens: u64,
    pub(crate) cost_usd: f64,
    pub(crate) turns: u64,
    /// The run reached a non-error `result` event.
    pub(crate) completed: bool,
    pub(crate) answer: String,
}

fn program(segment: &str) -> Option<&str> {
    let word = segment
        .split_whitespace()
        .find(|word| !word.contains('='))?;
    Some(
        word.rsplit('/')
            .next()
            .unwrap_or(word)
            .trim_matches(['"', '\'']),
    )
}

fn bash_category(command: &str) -> &'static str {
    let programs: Vec<&str> = command
        .split(['&', '|', ';', '\n', '(', ')'])
        .filter_map(program)
        .collect();
    let runs = |set: &[&str]| programs.iter().any(|p| set.contains(p));
    if programs.contains(&"cairn") {
        "cairn_cli"
    } else if runs(&GREP_PROGRAMS) {
        "grep"
    } else if runs(&GLOB_PROGRAMS) {
        "glob"
    } else if runs(&READ_PROGRAMS) {
        "read"
    } else {
        "other"
    }
}

pub(crate) fn category(name: &str, input: &Value) -> &'static str {
    let text = |key: &str| input.get(key).and_then(Value::as_str).unwrap_or_default();
    match name {
        _ if name.starts_with(CAIRN_MCP_PREFIX) => "cairn_mcp",
        "Grep" => "grep",
        "Glob" => "glob",
        "Read"
            if INSTRUCTION_DIRS
                .iter()
                .any(|d| text("file_path").contains(d)) =>
        {
            "instructions"
        }
        "Read" => "read",
        "Bash" => bash_category(text("command")),
        "Skill" => "skill",
        "Task" | "Agent" => "subagent",
        _ => "other",
    }
}

fn add_usage(usage: &Value, input: &mut u64, output: &mut u64) {
    let count = |key: &str| usage.get(key).and_then(Value::as_u64).unwrap_or(0);
    *input += count("input_tokens")
        + count("cache_read_input_tokens")
        + count("cache_creation_input_tokens");
    *output += count("output_tokens");
}

/// Per-model totals of the `result` event, which count subagents too.
fn model_usage(result: &Value) -> Option<(u64, u64)> {
    let models = result.get("modelUsage")?.as_object()?;
    let mut totals = (0, 0);
    for usage in models.values() {
        let count = |key: &str| usage.get(key).and_then(Value::as_u64).unwrap_or(0);
        totals.0 += count("inputTokens")
            + count("cacheReadInputTokens")
            + count("cacheCreationInputTokens");
        totals.1 += count("outputTokens");
    }
    Some(totals)
}

pub(crate) fn parse(stream: &str) -> Transcript {
    let mut out = Transcript::default();
    let mut seen_tools = BTreeSet::new();
    let mut seen_messages = BTreeSet::new();
    let (mut streamed_in, mut streamed_out) = (0, 0);
    let mut result = None;
    for event in stream
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
    {
        match event["type"].as_str() {
            Some("system") if event["subtype"] == "init" => {
                out.model = event["model"].as_str().map(str::to_owned);
            }
            Some("assistant") => {
                let message = &event["message"];
                // One API message streams as several events that repeat its usage.
                if let Some(id) = message["id"].as_str()
                    && seen_messages.insert(id.to_owned())
                {
                    add_usage(&message["usage"], &mut streamed_in, &mut streamed_out);
                }
                for block in message["content"].as_array().into_iter().flatten() {
                    if block["type"] != "tool_use" {
                        continue;
                    }
                    let id = block["id"].as_str().unwrap_or_default().to_owned();
                    if !id.is_empty() && !seen_tools.insert(id) {
                        continue;
                    }
                    let name = block["name"].as_str().unwrap_or_default();
                    *out.tools.entry(name.to_owned()).or_default() += 1;
                    *out.categories
                        .entry(category(name, &block["input"]))
                        .or_default() += 1;
                    out.tool_calls += 1;
                    out.terms_added += usize::from(
                        block["input"]["command"]
                            .as_str()
                            .is_some_and(|command| command.contains("cairn term add")),
                    );
                }
            }
            Some("user") => {
                let content = event["message"]["content"].as_array();
                out.tool_errors += content
                    .into_iter()
                    .flatten()
                    .filter(|block| block["type"] == "tool_result" && block["is_error"] == true)
                    .count();
            }
            Some("result") => result = Some(event),
            _ => {}
        }
    }
    let Some(result) = result else {
        (out.input_tokens, out.output_tokens) = (streamed_in, streamed_out);
        return out;
    };
    (out.input_tokens, out.output_tokens) =
        model_usage(&result).unwrap_or((streamed_in, streamed_out));
    out.cost_usd = result["total_cost_usd"].as_f64().unwrap_or(0.0);
    out.turns = result["num_turns"].as_u64().unwrap_or(0);
    out.denials = result["permission_denials"].as_array().map_or(0, Vec::len);
    out.completed = result["is_error"] == false && result["subtype"] == "success";
    out.answer = result["result"].as_str().unwrap_or_default().to_owned();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flow_bench::corpus::bench_root;

    fn sample() -> String {
        let path = bench_root().join("agent-eval").join("sample.stream.jsonl");
        std::fs::read_to_string(path).unwrap()
    }

    #[test]
    fn sample_stream_yields_tool_mix_tokens_and_answer() {
        let stream = sample();
        let got = parse(&stream);
        let mix: Vec<(&str, usize)> = got.categories.iter().map(|(k, v)| (*k, *v)).collect();
        assert_eq!(
            mix,
            [
                ("cairn_cli", 1),
                ("cairn_mcp", 1),
                ("grep", 1),
                ("instructions", 1),
                ("read", 1),
                ("subagent", 1),
            ]
        );
        assert_eq!(
            (got.tool_calls, got.tool_errors, got.denials, got.turns),
            (6, 1, 1, 4)
        );
        assert_eq!((got.input_tokens, got.output_tokens), (6191, 63));
        assert_eq!(got.model.as_deref(), Some("claude-haiku-5-5"));
        assert!(got.completed && got.answer.ends_with("```"));

        let cut = stream
            .lines()
            .filter(|l| !l.contains("\"type\":\"result\""))
            .collect::<Vec<_>>();
        let unfinished = parse(&cut.join("\n"));
        assert_eq!(
            (unfinished.input_tokens, unfinished.output_tokens),
            (6191, 55)
        );
        assert!(!unfinished.completed);
    }
}
