//! Shared golden-replay harness: repo root, scratch stores, scrub rules.

#![allow(dead_code)]

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};

use regex::Regex;
use serde_json::{Value, json};

static ENV_LOCK: Mutex<()> = Mutex::new(());

/// Process-env pin held for the fixture lifetime; restores saved values on drop.
pub struct EnvPin {
    saved: Vec<(&'static str, Option<OsString>)>,
    _guard: MutexGuard<'static, ()>,
}

impl EnvPin {
    /// Save the named vars, apply the overrides, and hold the env lock until drop.
    pub fn new(overrides: &[(&'static str, Option<&str>)]) -> Self {
        let guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut saved = Vec::new();
        for (k, _) in overrides {
            if !saved.iter().any(|(seen, _)| seen == k) {
                saved.push((*k, std::env::var_os(k)));
            }
        }
        for (k, v) in overrides {
            // SAFETY: serialized via ENV_LOCK for all tests in this binary.
            unsafe {
                match v {
                    Some(val) => std::env::set_var(k, val),
                    None => std::env::remove_var(k),
                }
            }
        }
        Self {
            saved,
            _guard: guard,
        }
    }
}

impl Drop for EnvPin {
    fn drop(&mut self) {
        for (k, v) in &self.saved {
            // SAFETY: still holding ENV_LOCK.
            unsafe {
                match v {
                    Some(val) => std::env::set_var(k, val),
                    None => std::env::remove_var(k),
                }
            }
        }
    }
}

pub fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .canonicalize()
        .expect("repo root")
}

/// The store a fixture replays over: its `replay_store` pointer when present,
/// else the legacy checked-in default.
pub fn fixture_store(root: &Path, fixture: &Value, default: &str) -> PathBuf {
    root.join(fixture["replay_store"].as_str().unwrap_or(default))
}

/// Copy-on-create scratch store; removes the directory on drop. The second
/// field holds the fixture env pin (`CAIRN_EMBED_BACKEND`/`CAIRN_HOME`).
pub struct TempStore(pub PathBuf, Option<EnvPin>);

impl TempStore {
    /// Scratch store copied from `src`, with the embed backend and
    /// `CAIRN_HOME` pinned to the scratch directory.
    pub fn from_fixture(src: &Path, tag: &str) -> Self {
        // Counter not clock: parallel test threads read the same clock tick.
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "cairn-query-{tag}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).expect("temp dir");
        fs::copy(src, dir.join(src.file_name().expect("store name"))).expect("copy fixture store");
        let home = dir.to_string_lossy().into_owned();
        Self(
            dir,
            Some(EnvPin::new(&[
                ("CAIRN_EMBED_BACKEND", Some("hash")),
                ("CAIRN_HOME", Some(home.as_str())),
            ])),
        )
    }

    pub fn db(&self, src: &Path) -> PathBuf {
        self.0.join(src.file_name().expect("store name"))
    }
}

impl Drop for TempStore {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// `"\n".join(sorted(text.splitlines()))`.
pub fn sorted_lines(text: &str) -> String {
    let mut lines: Vec<&str> = text.lines().collect();
    lines.sort();
    lines.join("\n")
}

// --- fixture normalization (the recorder's scrub rules) ----------------------

pub type Rule = Box<dyn Fn(&str) -> String>;

pub fn re_replace(pattern: &str, replacement: &'static str) -> Rule {
    let re = Regex::new(pattern).expect("rule regex");
    Box::new(move |text: &str| re.replace_all(text, replacement).to_string())
}

fn round_float(text: &str) -> String {
    let re = Regex::new(r"\b\d+\.\d{5,}\b").expect("float regex");
    re.replace_all(text, |caps: &regex::Captures| {
        format!("{:.4}", caps[0].parse::<f64>().unwrap_or(0.0))
    })
    .to_string()
}

fn mask_id6(text: &str) -> String {
    // Port of the lookbehind rule (?<=[-_.])[0-9a-f]{6}\b.
    let re = Regex::new(r"([-_.])[0-9a-f]{6}\b").expect("id6 regex");
    re.replace_all(text, "${1}<ID6>").to_string()
}

fn no_op(text: &str) -> String {
    text.to_string()
}

/// One recorder scrub rule by fixture-declared name; unknown names are no-ops.
fn rule_by_name(name: &str) -> Rule {
    match name {
        "iso_ts" => re_replace(
            r"\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:?\d{2})?",
            "<ISO>",
        ),
        "epoch" => re_replace(r"\b1[0-9]{9}\.\d+\b", "<EPOCH>"),
        "date" => re_replace(r"\d{4}-\d{2}-\d{2}", "<DATE>"),
        "duration" => re_replace(r"\b\d+\.\d+ ?m?s\b|\b\d+ ?ms\b", "<DUR>"),
        "age" => re_replace(r"\bjust now\b|\b\d+[smhd] old\b", "<AGE>"),
        "id12" => re_replace(r"\b[0-9a-f]{12}\b", "<ID>"),
        "id6" => Box::new(mask_id6 as fn(&str) -> String),
        "float" => Box::new(round_float as fn(&str) -> String),
        _ => Box::new(no_op as fn(&str) -> String),
    }
}

/// The fixture's declared normalization rules, in order. Path rules
/// (store_home/home/workspace) were already applied at capture time; replay
/// responses carry store-relative paths only, so they map to no-ops.
pub fn normalization_rules(fixture: &Value) -> Vec<Rule> {
    fixture["normalization"]["rules"]
        .as_array()
        .expect("rules list")
        .iter()
        .map(|r| rule_by_name(r.as_str().expect("rule name")))
        .collect()
}

/// The recorder's scrub rules in fixed order, without the capture-local path rules.
pub fn scrub_rules() -> Vec<Rule> {
    [
        "iso_ts", "epoch", "date", "duration", "age", "id12", "id6", "float",
    ]
    .iter()
    .map(|name| rule_by_name(name))
    .collect()
}

pub fn normalize_value(value: &Value, rules: &[Rule]) -> Value {
    match value {
        Value::String(text) => {
            Value::String(rules.iter().fold(text.clone(), |acc, rule| rule(&acc)))
        }
        Value::Array(items) => {
            Value::Array(items.iter().map(|v| normalize_value(v, rules)).collect())
        }
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(k, v)| (k.clone(), normalize_value(v, rules)))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// The served-tool response envelope the recorder captured.
pub fn envelope(text: String) -> Value {
    json!({
        "isError": false,
        "content": [{"type": "text", "text": text}],
        "structuredContent": {"result": text},
    })
}
