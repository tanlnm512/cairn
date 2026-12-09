//! Task record and its OKF concept (de)serialization.

use std::time::{SystemTime, UNIX_EPOCH};

use yaml_rust2::Yaml;
use yaml_rust2::yaml::Hash;

use crate::textfmt::{repr_single_quoted, title_bool};
use crate::tools_km::{Bundle, Concept, ToolError};

use super::complete::MAX_REVISE_CYCLES;
use super::specs_doclink::output_spec;

pub const TASK_DIR: &str = "_tasks";

pub(super) fn ys(s: impl Into<String>) -> Yaml {
    Yaml::String(s.into())
}

pub(super) fn ystr(v: Option<&Yaml>) -> String {
    match v {
        Some(Yaml::String(s)) => s.clone(),
        Some(Yaml::Real(s)) => s.clone(),
        Some(Yaml::Integer(i)) => i.to_string(),
        Some(Yaml::Boolean(b)) => title_bool(*b).into(),
        _ => String::new(),
    }
}

/// `str()` of a loaded YAML value: strings bare, everything else via `yaml_repr`.
pub fn yaml_display(v: &Yaml) -> String {
    match v {
        Yaml::String(s) => s.clone(),
        other => yaml_repr(other),
    }
}

fn yaml_repr(v: &Yaml) -> String {
    match v {
        Yaml::String(s) => repr_single_quoted(s),
        Yaml::Boolean(b) => title_bool(*b).into(),
        Yaml::Integer(i) => i.to_string(),
        Yaml::Real(s) => s.clone(),
        Yaml::Null => "None".into(),
        Yaml::Array(items) => {
            let inner: Vec<String> = items.iter().map(yaml_repr).collect();
            format!("[{}]", inner.join(", "))
        }
        Yaml::Hash(h) => {
            let inner: Vec<String> = h
                .iter()
                .map(|(k, val)| format!("{}: {}", yaml_repr(k), yaml_repr(val)))
                .collect();
            format!("{{{}}}", inner.join(", "))
        }
        other => format!("{other:?}"),
    }
}

pub(super) fn set_ext(extensions: &mut Vec<(String, Yaml)>, key: &str, value: Yaml) {
    extensions.retain(|(k, _)| k != key);
    extensions.push((key.to_string(), value));
}

pub(super) fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

#[derive(Clone, Debug)]
pub struct Task {
    pub id: String,
    pub task_kind: String,
    pub resource: String,
    pub facts: Hash,
    pub status: String,
    pub assigned_to: String,
    pub result_path: String,
    pub attempt: i64,
    pub created_at: String,
    pub completed_at: String,
    pub claimed_at: String,
}

impl Default for Task {
    fn default() -> Self {
        Self {
            id: String::new(),
            task_kind: String::new(),
            resource: String::new(),
            facts: Hash::new(),
            status: "pending".into(),
            assigned_to: String::new(),
            result_path: String::new(),
            attempt: 1,
            created_at: String::new(),
            completed_at: String::new(),
            claimed_at: String::new(),
        }
    }
}

impl Task {
    pub fn concept_id(&self) -> String {
        format!("{TASK_DIR}/{}", self.id)
    }

    pub fn result_concept_id(&self) -> String {
        format!("{TASK_DIR}/{}.result", self.id)
    }

    pub fn fact(&self, key: &str) -> Option<&Yaml> {
        self.facts.get(&ys(key))
    }

    pub fn fact_str(&self, key: &str) -> String {
        match self.fact(key) {
            Some(Yaml::String(s)) => s.clone(),
            Some(Yaml::Real(s)) => s.clone(),
            Some(Yaml::Integer(i)) => i.to_string(),
            _ => String::new(),
        }
    }
}

fn facts_hash(value: Option<&Yaml>) -> Hash {
    match value {
        Some(Yaml::Hash(h)) => h.clone(),
        _ => Hash::new(),
    }
}

pub(super) fn task_to_concept(task: &Task) -> Concept {
    let mut lines = vec![format!("# Task: {}", task.task_kind), String::new()];
    lines.push(format!("**Resource:** `{}`  ", task.resource));
    lines.push(format!("**Status:** {}  ", task.status));
    lines.push(format!(
        "**Attempt:** {}/{}",
        task.attempt,
        MAX_REVISE_CYCLES + 1
    ));
    lines.push(String::new());
    if !task.facts.is_empty() {
        lines.push("## Facts (graph-grounded — do not invent beyond these)".into());
        for (key, val) in &task.facts {
            lines.push(format!("**{}:** {}", yaml_display(key), yaml_display(val)));
        }
        lines.push(String::new());
    }
    lines.push("## Output spec".into());
    lines.push(output_spec(&task.task_kind, &task.facts));
    lines.push(format!(
        "\nWrite your result, then run: `cairn task complete {}`",
        task.id
    ));
    let body = format!("{}\n", lines.join("\n"));
    Concept {
        type_: "Task".into(),
        title: Some(format!("{}: {}", task.task_kind, task.resource)),
        description: None,
        resource: Some(task.resource.clone()),
        tags: vec![task.task_kind.clone()],
        timestamp: Some(task.created_at.clone()),
        generated_by: None,
        status: Some(task.status.clone()),
        stale_after: None,
        concept_id: task.concept_id(),
        body,
        extensions: vec![
            ("task_kind".into(), ys(&task.task_kind)),
            ("assigned_to".into(), ys(&task.assigned_to)),
            ("attempt".into(), Yaml::Integer(task.attempt)),
            ("result_path".into(), ys(&task.result_path)),
            ("completed_at".into(), ys(&task.completed_at)),
            ("claimed_at".into(), ys(&task.claimed_at)),
            ("facts".into(), Yaml::Hash(task.facts.clone())),
        ],
    }
}

pub(super) fn concept_to_task(concept: &Concept) -> Task {
    let get = |key: &str| concept.ext_str(key).unwrap_or_default().to_string();
    Task {
        id: concept
            .concept_id
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(&concept.concept_id)
            .to_string(),
        task_kind: get("task_kind"),
        resource: concept.resource.clone().unwrap_or_default(),
        facts: facts_hash(concept.ext("facts")),
        status: concept
            .status
            .clone()
            .or_else(|| concept.ext_str("status").map(String::from))
            .unwrap_or_else(|| "pending".into()),
        assigned_to: get("assigned_to"),
        result_path: get("result_path"),
        attempt: concept.ext_f64("attempt").unwrap_or(1.0) as i64,
        created_at: concept.timestamp.clone().unwrap_or_default(),
        completed_at: get("completed_at"),
        claimed_at: get("claimed_at"),
    }
}

pub(super) fn read(bundle: &Bundle, task_id: &str) -> Result<Option<Task>, ToolError> {
    match bundle.read_concept(&format!("{TASK_DIR}/{task_id}")) {
        Ok(concept) if concept.type_ == "Task" => Ok(Some(concept_to_task(&concept))),
        Ok(_) => Ok(None),
        // an id escaping the bundle root or a missing file reads as not found
        Err(e)
            if e.0.starts_with("concept_id escapes bundle root")
                // io NotFound text: Unix vs Windows phrasing
                || e.0.contains("No such file or directory")
                || e.0.contains("cannot find the file") =>
        {
            Ok(None)
        }
        Err(e) => Err(e),
    }
}

pub fn get_task(bundle: &Bundle, task_id: &str) -> Result<Option<Task>, ToolError> {
    read(bundle, task_id)
}

pub fn read_result(bundle: &Bundle, task_id: &str) -> Option<String> {
    let task = Task {
        id: task_id.to_string(),
        ..Default::default()
    };
    bundle
        .read_concept(&task.result_concept_id())
        .ok()
        .map(|c| c.body)
}

static TASK_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// A 12-hex task id (48 bits) from time, pid, and sequence entropy.
pub(super) fn new_task_id() -> String {
    use std::sync::atomic::Ordering;
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let mut z = nanos
        ^ (std::process::id() as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15)
        ^ TASK_SEQ
            .fetch_add(1, Ordering::Relaxed)
            .wrapping_add(1)
            .wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^= z >> 31;
    format!("{:012x}", z & 0x0000_ffff_ffff_ffff)
}
