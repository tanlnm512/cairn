//! Module registry and drift gate: `cargo xtask module-map [--check|--json|--update-baseline]`.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use cairn_query::json_compat::dumps_sorted;
use clap::Parser as _;
use serde_json::{Map, Value, json};

use crate::rust_extract::{self, FileFacts};

const REGISTRY_PATH: &str = "docs/modules/modules.json";
const BASELINE_PATH: &str = "docs/modules/baseline.json";
const MAP_PATH: &str = "docs/modules/module-map.md";
const CRATE_DIRS: [&str; 8] = [
    "cairn-util",
    "cairn-store",
    "cairn-embed",
    "cairn-parse",
    "cairn-build",
    "cairn-query",
    "cairn-daemon",
    "cairn-cli",
];
/// Module id prefixes, lowest layer first.
const MODULE_CRATES: [&str; 8] = [
    "util", "store", "embed", "parse", "build", "query", "daemon", "cli",
];
/// Schema DDL and migration backfills in this module never count as table writes.
const DDL_EXEMPT_MODULE: &str = "store.schema";

type Result<T> = std::result::Result<T, String>;

fn fail<T>(message: impl Into<String>) -> Result<T> {
    Err(message.into())
}

// --- Registry ---

#[derive(Debug, Clone)]
struct Module {
    id: String,
    title: String,
    paths: Vec<String>,
    flows: Vec<String>,
    surfaces: Vec<String>,
    writes: Vec<String>,
    may_import: Vec<String>,
    tests: Vec<String>,
}

#[derive(Debug)]
struct Registry {
    max_prod_lines: usize,
    modules: Vec<Module>,
}

impl Registry {
    fn module_of(&self, rel: &str) -> Option<&Module> {
        self.modules
            .iter()
            .find(|m| m.paths.iter().any(|p| p == rel))
    }

    fn writer_of(&self, table: &str) -> Option<&str> {
        self.modules
            .iter()
            .find(|m| m.writes.iter().any(|t| t == table))
            .map(|m| m.id.as_str())
    }

    fn allowed(&self, from: &Module, target: &str) -> bool {
        from.may_import
            .iter()
            .any(|pattern| match pattern.as_str() {
                "*" => true,
                group if group.ends_with(".*") => target.starts_with(&group[..group.len() - 1]),
                id => id == target,
            })
    }

    fn crate_of(id: &str) -> &str {
        id.split('.').next().unwrap_or(id)
    }
}

fn load_registry(root: &Path) -> Result<Registry> {
    let raw = fs::read_to_string(root.join(REGISTRY_PATH))
        .map_err(|err| format!("read {}: {err}", REGISTRY_PATH))?;
    let document: Value =
        serde_json::from_str(&raw).map_err(|err| format!("parse {}: {err}", REGISTRY_PATH))?;
    let map = document
        .as_object()
        .ok_or_else(|| format!("{}: top level must be an object", REGISTRY_PATH))?;
    if !has_exact_keys(map, &["rules", "modules"]) {
        return fail(format!(
            "{}: expected exactly the keys rules, modules",
            REGISTRY_PATH
        ));
    }
    let rules = map
        .get("rules")
        .and_then(Value::as_object)
        .ok_or_else(|| format!("{}: rules must be an object", REGISTRY_PATH))?;
    if !has_exact_keys(rules, &["max_prod_lines_per_file"]) {
        return fail(format!(
            "{}: rules must name exactly max_prod_lines_per_file",
            REGISTRY_PATH
        ));
    }
    let max_prod_lines = rules
        .get("max_prod_lines_per_file")
        .and_then(Value::as_u64)
        .filter(|max| *max > 0)
        .ok_or_else(|| {
            format!(
                "{}: max_prod_lines_per_file must be a positive integer",
                REGISTRY_PATH
            )
        })? as usize;
    let entries = map
        .get("modules")
        .and_then(Value::as_array)
        .ok_or_else(|| format!("{}: modules must be an array", REGISTRY_PATH))?;

    let mut modules = Vec::new();
    let mut ids = BTreeSet::new();
    let mut claimed: BTreeMap<String, String> = BTreeMap::new();
    for entry in entries {
        let object = entry
            .as_object()
            .ok_or_else(|| format!("{}: each module must be an object", REGISTRY_PATH))?;
        if !has_exact_keys(
            object,
            &[
                "id",
                "title",
                "paths",
                "flows",
                "surfaces",
                "writes",
                "may_import",
                "tests",
            ],
        ) {
            return fail(format!(
                "{}: module keys must be exactly id, title, paths, flows, surfaces, writes, may_import, tests",
                REGISTRY_PATH
            ));
        }
        let module = Module {
            id: string_field(object, "id")?,
            title: string_field(object, "title")?,
            paths: string_array(object, "paths")?,
            flows: string_array(object, "flows")?,
            surfaces: string_array(object, "surfaces")?,
            writes: string_array(object, "writes")?,
            may_import: string_array(object, "may_import")?,
            tests: string_array(object, "tests")?,
        };
        if !ids.insert(module.id.clone()) {
            return fail(format!(
                "{}: duplicate module id {}",
                REGISTRY_PATH, module.id
            ));
        }
        for path in &module.paths {
            if let Some(owner) = claimed.get(path) {
                return fail(format!(
                    "{}: {} is claimed by both {owner} and {}",
                    REGISTRY_PATH, path, module.id
                ));
            }
            claimed.insert(path.clone(), module.id.clone());
        }
        modules.push(module);
    }
    let registry = Registry {
        max_prod_lines,
        modules,
    };
    validate_patterns(&registry)?;
    Ok(registry)
}

fn validate_patterns(registry: &Registry) -> Result<()> {
    for module in &registry.modules {
        for pattern in &module.may_import {
            if pattern == "*" {
                continue;
            }
            let valid = if let Some(prefix) = pattern.strip_suffix('*') {
                registry.modules.iter().any(|m| m.id.starts_with(prefix))
            } else {
                registry.modules.iter().any(|m| m.id == *pattern)
            };
            if !valid {
                return fail(format!(
                    "{}: {}.may_import names no module or group `{}`",
                    REGISTRY_PATH, module.id, pattern
                ));
            }
        }
        for table in &module.writes {
            if let Some(owner) = registry.writer_of(table)
                && owner != module.id
            {
                return fail(format!(
                    "{}: table {table} is declared by both {owner} and {}",
                    REGISTRY_PATH, module.id
                ));
            }
        }
    }
    Ok(())
}

fn string_field(map: &Map<String, Value>, key: &str) -> Result<String> {
    map.get(key)
        .and_then(Value::as_str)
        .map(str::to_string)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| format!("module.{key} must be a non-empty string"))
}

fn string_array(map: &Map<String, Value>, key: &str) -> Result<Vec<String>> {
    let Some(values) = map.get(key).and_then(Value::as_array) else {
        return Ok(Vec::new());
    };
    values
        .iter()
        .map(|value| {
            value
                .as_str()
                .map(str::to_string)
                .ok_or_else(|| format!("module.{key} must hold strings"))
        })
        .collect()
}

fn has_exact_keys(map: &Map<String, Value>, keys: &[&str]) -> bool {
    map.len() == keys.len() && keys.iter().all(|key| map.contains_key(*key))
}

// --- Baseline ---

/// Debt the gate tolerates: every entry must occur, every occurrence must be baselined.
#[derive(Debug, Default, PartialEq)]
struct Debt {
    illegal_imports: BTreeSet<(String, String)>,
    oversize_files: BTreeMap<String, usize>,
    extra_writers: BTreeSet<(String, String)>,
}

impl Debt {
    fn is_empty(&self) -> bool {
        self.illegal_imports.is_empty()
            && self.oversize_files.is_empty()
            && self.extra_writers.is_empty()
    }
}

fn baseline_document(debt: &Debt) -> Value {
    json!({
        "illegal_imports": debt.illegal_imports.iter().map(|(from, to)| json!({
            "from": from, "to": to,
        })).collect::<Vec<_>>(),
        "oversize_files": debt.oversize_files.iter().map(|(path, lines)| json!({
            "path": path, "lines": lines,
        })).collect::<Vec<_>>(),
        "extra_writers": debt.extra_writers.iter().map(|(table, module)| json!({
            "table": table, "module": module,
        })).collect::<Vec<_>>(),
    })
}

fn load_baseline(root: &Path) -> Result<Debt> {
    let raw = fs::read_to_string(root.join(BASELINE_PATH))
        .map_err(|err| format!("read {}: {err}", BASELINE_PATH))?;
    let document: Value =
        serde_json::from_str(&raw).map_err(|err| format!("parse {}: {err}", BASELINE_PATH))?;
    let map = document
        .as_object()
        .ok_or_else(|| format!("{}: top level must be an object", BASELINE_PATH))?;
    if !has_exact_keys(map, &["illegal_imports", "oversize_files", "extra_writers"]) {
        return fail(format!(
            "{}: expected exactly the keys illegal_imports, oversize_files, extra_writers",
            BASELINE_PATH
        ));
    }
    let mut debt = Debt::default();
    for entry in map["illegal_imports"].as_array().unwrap_or(&Vec::new()) {
        let object = entry_object(entry, "illegal_imports")?;
        if !has_exact_keys(object, &["from", "to"]) {
            return fail(format!(
                "{}: illegal_imports entries take from, to",
                BASELINE_PATH
            ));
        }
        debt.illegal_imports.insert((
            object_string(object, "from", BASELINE_PATH)?,
            object_string(object, "to", BASELINE_PATH)?,
        ));
    }
    for entry in map["oversize_files"].as_array().unwrap_or(&Vec::new()) {
        let object = entry_object(entry, "oversize_files")?;
        if !has_exact_keys(object, &["path", "lines"]) {
            return fail(format!(
                "{}: oversize_files entries take path, lines",
                BASELINE_PATH
            ));
        }
        debt.oversize_files.insert(
            object_string(object, "path", BASELINE_PATH)?,
            object
                .get("lines")
                .and_then(Value::as_u64)
                .ok_or_else(|| format!("{}: oversize lines must be a number", BASELINE_PATH))?
                as usize,
        );
    }
    for entry in map["extra_writers"].as_array().unwrap_or(&Vec::new()) {
        let object = entry_object(entry, "extra_writers")?;
        if !has_exact_keys(object, &["table", "module"]) {
            return fail(format!(
                "{}: extra_writers entries take table, module",
                BASELINE_PATH
            ));
        }
        debt.extra_writers.insert((
            object_string(object, "table", BASELINE_PATH)?,
            object_string(object, "module", BASELINE_PATH)?,
        ));
    }
    Ok(debt)
}

fn entry_object<'a>(entry: &'a Value, list: &str) -> Result<&'a Map<String, Value>> {
    entry
        .as_object()
        .ok_or_else(|| format!("baseline {list} entries must be objects"))
}

fn object_string(object: &Map<String, Value>, key: &str, file: &str) -> Result<String> {
    object
        .get(key)
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| format!("{file}: {key} must be a string"))
}

fn write_baseline(path: &Path, debt: &Debt) -> Result<()> {
    fs::write(
        path,
        format!("{}\n", dumps_sorted(&baseline_document(debt))),
    )
    .map_err(|err| format!("write {}: {err}", path.display()))
}

// --- Scan ---

fn scope_files(root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for dir in CRATE_DIRS {
        let src = root.join("rust/crates").join(dir).join("src");
        if src.is_dir() {
            files.extend(collect_rs(&src));
        }
    }
    files.sort_by_key(|path| posix(path));
    files
}

fn collect_rs(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return found;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            found.extend(collect_rs(&path));
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            found.push(path);
        }
    }
    found
}

fn posix(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

// --- Path resolution ---

struct Resolver<'a> {
    files: BTreeMap<String, BTreeSet<String>>,
    file_module: HashMap<&'a str, &'a str>,
}

impl<'a> Resolver<'a> {
    /// Map every in-scope file to its owning module id.
    fn new(registry: &'a Registry, rels: &'a [String]) -> Self {
        let mut files: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut file_module = HashMap::new();
        for rel in rels {
            let (crate_name, in_src) = split_crate(rel).unwrap_or_default();
            files
                .entry(crate_name.to_string())
                .or_default()
                .insert(in_src.to_string());
            if let Some(module) = registry.module_of(rel) {
                file_module.insert(rel.as_str(), module.id.as_str());
            }
        }
        Self { files, file_module }
    }

    /// Resolve a tracked path root (`crate::`, `super::`, `self::`, `cairn_x::`) to its module id.
    fn resolve(&self, from_rel: &str, path: &str) -> Option<&'a str> {
        let (from_crate, from_src) = split_crate(from_rel)?;
        let segments: Vec<&str> = path.split("::").collect();
        let (crate_name, base) = match *segments.first()? {
            "crate" => (from_crate.to_string(), String::new()),
            "super" => (from_crate.to_string(), super_base(from_src)),
            "self" => (from_crate.to_string(), self_base(from_src)),
            root => {
                let stem = root.strip_prefix("cairn_")?;
                (format!("cairn-{stem}"), String::new())
            }
        };
        let files = self.files.get(&crate_name)?;
        let module_of_file = |file: &str| -> Option<&'a str> {
            let rel = format!("rust/crates/{crate_name}/src/{file}");
            self.file_module.get(rel.as_str()).copied()
        };
        if segments.len() == 1 {
            // A bare root names its module itself (`use super::*;`, `use crate;`).
            let target = match segments[0] {
                "self" => from_src.to_string(),
                "super" => {
                    let dir = dir_of(from_src);
                    let stem = from_src.rsplit('/').next().unwrap_or(from_src);
                    if stem == "mod.rs" || dir.is_empty() {
                        "lib.rs".to_string()
                    } else if files.contains(&format!("{dir}.rs")) {
                        format!("{dir}.rs")
                    } else {
                        format!("{dir}/mod.rs")
                    }
                }
                _ => "lib.rs".to_string(),
            };
            return module_of_file(&target);
        }
        let mut dir = base;
        for segment in &segments[1..] {
            let candidate = if dir.is_empty() {
                (*segment).to_string()
            } else {
                format!("{dir}/{segment}")
            };
            if files.contains(&format!("{candidate}.rs")) {
                return module_of_file(&format!("{candidate}.rs"));
            }
            if files.contains(&format!("{candidate}/mod.rs")) {
                return module_of_file(&format!("{candidate}/mod.rs"));
            }
            let prefix = format!("{candidate}/");
            if files.iter().any(|file| file.starts_with(&prefix)) {
                dir = candidate;
            } else {
                return None;
            }
        }
        None
    }
}

/// ("cairn-cli", "cmds_core.rs") for a repo-relative in-scope path.
fn split_crate(rel: &str) -> Option<(&str, &str)> {
    let rest = rel.strip_prefix("rust/crates/")?;
    let (crate_name, tail) = rest.split_once('/')?;
    let in_src = tail.strip_prefix("src/")?;
    Some((crate_name, in_src))
}

/// Directory holding the children of the module that owns `from`'s parent.
fn super_base(from_src: &str) -> String {
    let stem = from_src.rsplit('/').next().unwrap_or(from_src);
    if stem == "mod.rs" {
        let parent = Path::new(from_src)
            .parent()
            .and_then(Path::parent)
            .and_then(Path::to_str);
        return parent.unwrap_or_default().to_string();
    }
    dir_of(from_src)
}

/// Directory holding the children of the module that owns `from`.
fn self_base(from_src: &str) -> String {
    let stem = from_src.rsplit('/').next().unwrap_or(from_src);
    if stem == "mod.rs" {
        dir_of(from_src)
    } else {
        from_src.trim_end_matches(".rs").to_string()
    }
}

fn dir_of(path: &str) -> String {
    Path::new(path)
        .parent()
        .and_then(Path::to_str)
        .unwrap_or_default()
        .to_string()
}

// --- Check ---

struct Measurement {
    registry: Registry,
    facts: BTreeMap<String, FileFacts>,
    edges: BTreeSet<(String, String)>,
    illegal: BTreeSet<(String, String)>,
    oversize: BTreeMap<String, usize>,
    writers: BTreeSet<(String, String)>,
    errors: Vec<String>,
}

fn measure(root: &Path) -> Result<Measurement> {
    let registry = load_registry(root)?;
    let mut errors = Vec::new();
    let rels: Vec<String> = scope_files(root)
        .iter()
        .map(|path| posix(path.strip_prefix(root).unwrap_or(path)))
        .collect();
    let abs: Vec<String> = registry
        .modules
        .iter()
        .flat_map(|m| m.paths.iter().cloned())
        .collect();

    let scope: BTreeSet<&String> = rels.iter().collect();
    let registered: BTreeSet<&String> = abs.iter().collect();
    for rel in scope.difference(&registered) {
        errors.push(format!("orphan file (no owning module): {rel}"));
    }
    for rel in registered.difference(&scope) {
        errors.push(format!(
            "registered path is not an in-scope source file: {rel}"
        ));
    }
    for module in &registry.modules {
        for path in &module.paths {
            if !root.join(path).is_file() {
                errors.push(format!("registered path does not exist: {path}"));
            }
        }
    }
    if !errors.is_empty() {
        return Ok(Measurement {
            registry,
            facts: BTreeMap::new(),
            edges: BTreeSet::new(),
            illegal: BTreeSet::new(),
            oversize: BTreeMap::new(),
            writers: BTreeSet::new(),
            errors,
        });
    }

    let mut facts = BTreeMap::new();
    for rel in &rels {
        let path = root.join(rel);
        let bytes = fs::read(&path).map_err(|err| format!("read {rel}: {err}"))?;
        let extracted =
            rust_extract::extract(rel, &bytes).map_err(|err| format!("{rel}: {err}"))?;
        facts.insert(rel.clone(), extracted);
    }

    let resolver = Resolver::new(&registry, &rels);
    let mut edges = BTreeSet::new();
    let mut illegal = BTreeSet::new();
    for (rel, file_facts) in &facts {
        let Some(from) = registry.module_of(rel) else {
            continue;
        };
        for import in &file_facts.imports {
            let Some(target) = resolver.resolve(rel, import) else {
                continue;
            };
            if target == from.id {
                continue;
            }
            edges.insert((from.id.clone(), target.to_string()));
            if !registry.allowed(from, target) {
                illegal.insert((from.id.clone(), target.to_string()));
            }
        }
    }

    let mut oversize = BTreeMap::new();
    for (rel, file_facts) in &facts {
        if file_facts.prod_lines > registry.max_prod_lines {
            oversize.insert(rel.clone(), file_facts.prod_lines);
        }
    }

    let mut writers = BTreeSet::new();
    for (rel, file_facts) in &facts {
        let Some(module) = registry.module_of(rel) else {
            continue;
        };
        if module.id == DDL_EXEMPT_MODULE {
            continue;
        }
        for table in &file_facts.writes {
            if registry.writer_of(table) != Some(module.id.as_str()) {
                writers.insert((table.clone(), module.id.clone()));
            }
        }
    }

    Ok(Measurement {
        registry,
        facts,
        edges,
        illegal,
        oversize,
        writers,
        errors,
    })
}

/// Cycles among the edges that remain after baselined illegal ones are dropped.
fn find_cycles(
    edges: &BTreeSet<(String, String)>,
    baselined: &BTreeSet<(String, String)>,
) -> Vec<Vec<String>> {
    let mut live: BTreeMap<&String, Vec<&String>> = BTreeMap::new();
    for (from, to) in edges {
        if baselined.contains(&(from.clone(), to.clone())) {
            continue;
        }
        live.entry(from).or_default().push(to);
    }
    let mut state: HashMap<&String, u8> = HashMap::new(); // 1 = on stack, 2 = settled
    let mut cycles = Vec::new();
    for start in live.keys() {
        if state.get(*start).copied() == Some(2) {
            continue;
        }
        let mut path: Vec<&String> = vec![start];
        let mut cursors: Vec<usize> = vec![0];
        state.insert(*start, 1);
        while let Some(node) = path.last().copied() {
            let neighbors = live.get(node).cloned().unwrap_or_default();
            let position = *cursors.last().expect("cursors track path");
            if position >= neighbors.len() {
                state.insert(node, 2);
                path.pop();
                cursors.pop();
                continue;
            }
            *cursors.last_mut().expect("cursors track path") = position + 1;
            let next = neighbors[position];
            match state.get(next).copied() {
                Some(2) => {}
                Some(1) => {
                    if let Some(from) = path.iter().position(|step| *step == next) {
                        let mut cycle: Vec<String> =
                            path[from..].iter().map(|step| (*step).clone()).collect();
                        cycle.push(next.clone());
                        cycles.push(cycle);
                    }
                }
                _ => {
                    state.insert(next, 1);
                    path.push(next);
                    cursors.push(0);
                }
            }
        }
    }
    cycles
}

// --- Render ---

fn render_map(registry: &Registry, baseline: &Debt) -> String {
    let mut out = String::new();
    out.push_str("# Module map\n\n");
    out.push_str("<!-- Generated by `cargo xtask module-map` from modules.json + baseline.json. \
Regenerate with `cargo xtask module-map`; do not edit. How to read and change it: [index.md](index.md). -->\n\n");
    out.push_str("One owning module per engine source file under `rust/crates/cairn-{util,store,embed,parse,build,query,daemon,cli}/src`. \
`may_import` is the allowed import edge list the drift gate enforces; the debt lists in \
[baseline.json](baseline.json) name the edges, sizes and table writers still tolerated. \
Flows are the [business-flow IDs](../flows/index.md).\n\n");
    for crate_name in MODULE_CRATES {
        let modules: Vec<&Module> = registry
            .modules
            .iter()
            .filter(|m| Registry::crate_of(&m.id) == crate_name)
            .collect();
        if modules.is_empty() {
            continue;
        }
        out.push_str(&format!("## `cairn-{crate_name}`\n\n"));
        out.push_str("| Module | Responsibility | Files | Flows | Surfaces | Writes | Allowed imports | Tests |\n");
        out.push_str("|---|---|---|---|---|---|---|---|\n");
        for module in modules {
            out.push_str(&format!(
                "| `{}` | {} | {} | {} | {} | {} | {} | {} |\n",
                module.id,
                module.title,
                code_list(&module.paths),
                code_list(&module.flows),
                code_list(&module.surfaces),
                code_list(&module.writes),
                code_list(&module.may_import),
                code_list(&module.tests),
            ));
        }
        out.push('\n');
    }
    out.push_str("## Table ownership\n\n");
    out.push_str("The one module allowed to run `INSERT`/`REPLACE`/`UPDATE`/`DELETE` on each table; \
schema DDL in `store.schema` is exempt, and store-swap copies between databases are not table writes.\n\n");
    out.push_str("| Table | Writer |\n|---|---|\n");
    let mut owned: BTreeMap<&str, &str> = BTreeMap::new();
    for module in &registry.modules {
        for table in &module.writes {
            owned.insert(table, &module.id);
        }
    }
    for (table, module) in &owned {
        out.push_str(&format!("| `{table}` | `{module}` |\n"));
    }
    out.push_str("\n## Debt baseline\n\n");
    out.push_str("Shrink-only: the gate fails on debt outside these lists and on entries that no longer occur. \
`cargo xtask module-map --update-baseline` rewrites the file and refuses growth.\n\n");
    out.push_str("### Illegal imports\n\n");
    for (from, to) in &baseline.illegal_imports {
        out.push_str(&format!("- `{from}` → `{to}`\n"));
    }
    if baseline.illegal_imports.is_empty() {
        out.push_str("None.\n");
    }
    out.push_str("\n### Oversize files\n\n");
    for path in baseline.oversize_files.keys() {
        out.push_str(&format!("- `{path}`\n"));
    }
    if baseline.oversize_files.is_empty() {
        out.push_str("None.\n");
    }
    out.push_str("\n### Extra table writers\n\n");
    for (table, module) in &baseline.extra_writers {
        out.push_str(&format!("- `{table}` also written by `{module}`\n"));
    }
    if baseline.extra_writers.is_empty() {
        out.push_str("None.\n");
    }
    out
}

fn code_list(values: &[String]) -> String {
    if values.is_empty() {
        return "—".to_string();
    }
    values
        .iter()
        .map(|value| format!("`{value}`"))
        .collect::<Vec<_>>()
        .join(", ")
}

// --- Diff against the baseline ---

struct Diff {
    new: Debt,
    stale: Debt,
}

impl Diff {
    fn measure(current: &Measurement, baseline: &Debt) -> Diff {
        let mut new = Debt::default();
        let mut stale = Debt::default();
        new.illegal_imports = current
            .illegal
            .difference(&baseline.illegal_imports)
            .cloned()
            .collect();
        stale.illegal_imports = baseline
            .illegal_imports
            .difference(&current.illegal)
            .cloned()
            .collect();
        for (path, lines) in &current.oversize {
            if !baseline.oversize_files.contains_key(path) {
                new.oversize_files.insert(path.clone(), *lines);
            }
        }
        for path in baseline.oversize_files.keys() {
            if !current.oversize.contains_key(path) {
                stale.oversize_files.insert(path.clone(), 0);
            }
        }
        new.extra_writers = current
            .writers
            .difference(&baseline.extra_writers)
            .cloned()
            .collect();
        stale.extra_writers = baseline
            .extra_writers
            .difference(&current.writers)
            .cloned()
            .collect();
        Diff { new, stale }
    }
}

fn debt_entry_label(list: &str, entry: &str) -> String {
    format!("{list}: {entry}")
}

fn describe_debt(debt: &Debt) -> Vec<String> {
    let mut lines = Vec::new();
    for (from, to) in &debt.illegal_imports {
        lines.push(debt_entry_label(
            "illegal_imports",
            &format!("{from} → {to}"),
        ));
    }
    for path in debt.oversize_files.keys() {
        lines.push(debt_entry_label("oversize_files", path));
    }
    for (table, module) in &debt.extra_writers {
        lines.push(debt_entry_label(
            "extra_writers",
            &format!("{table} by {module}"),
        ));
    }
    lines
}

fn debt_json(debt: &Debt) -> Value {
    json!({
        "illegal_imports": debt.illegal_imports.len(),
        "oversize_files": debt.oversize_files.len(),
        "extra_writers": debt.extra_writers.len(),
    })
}

fn debt_labels(debt: &Debt) -> Value {
    json!(describe_debt(debt))
}

// --- Command ---

#[derive(Debug, clap::Parser)]
struct Args {
    /// Fail on registry errors, new or stale debt, cycles, or a stale map.
    #[arg(long)]
    check: bool,
    /// Print the machine-readable result.
    #[arg(long)]
    json: bool,
    /// Seed baseline.json from current debt; refuses to overwrite an existing file.
    #[arg(long)]
    init: bool,
    /// Rewrite baseline.json from current debt; refuses growth.
    #[arg(long)]
    update_baseline: bool,
}

fn find_root() -> PathBuf {
    let mut dir = std::env::current_dir().unwrap_or_default();
    loop {
        if dir.join(REGISTRY_PATH).is_file() {
            return dir;
        }
        if !dir.pop() {
            return std::env::current_dir().unwrap_or_default();
        }
    }
}

pub fn run(rest: &[String]) -> ExitCode {
    let args = match Args::try_parse_from(
        std::iter::once("module-map".to_string()).chain(rest.iter().cloned()),
    ) {
        Ok(args) => args,
        Err(err) => {
            eprintln!("module-map: {err}");
            return ExitCode::from(2);
        }
    };
    let root = find_root();
    match execute(&root, &args) {
        Ok(code) => code,
        Err(message) => {
            eprintln!("module-map: {message}");
            ExitCode::from(1)
        }
    }
}

fn execute(root: &Path, args: &Args) -> Result<ExitCode> {
    let current = measure(root)?;
    let seeding = args.init && !root.join(BASELINE_PATH).exists();
    let loaded = if seeding {
        Debt::default()
    } else {
        load_baseline(root)?
    };

    // --init seeds the baseline once; --update-baseline re-anchors it shrink-only.
    let baseline = if args.init {
        let path = root.join(BASELINE_PATH);
        if path.exists() {
            return fail(format!("baseline already exists: {}", path.display()));
        }
        write_baseline(&path, &current_debt(&current))?;
        current_debt(&current)
    } else if args.update_baseline {
        let grown: Vec<String> = describe_debt(&Diff::measure(&current, &loaded).new);
        if !grown.is_empty() {
            return fail(format!(
                "baseline update refused; new debt appeared:\n  {}",
                grown.join("\n  ")
            ));
        }
        write_baseline(&root.join(BASELINE_PATH), &current_debt(&current))?;
        current_debt(&current)
    } else {
        loaded
    };
    let diff = Diff::measure(&current, &baseline);
    let cycles = find_cycles(&current.edges, &baseline.illegal_imports);

    let mut failures: Vec<String> = Vec::new();
    if !current.errors.is_empty() {
        failures.extend(current.errors.clone());
    }
    if !diff.new.is_empty() {
        failures.push(format!(
            "new debt (add to the plan, not the baseline): {}",
            describe_debt(&diff.new).join("; ")
        ));
    }
    if !diff.stale.is_empty() {
        failures.push(format!(
            "stale baseline entries (run --update-baseline): {}",
            describe_debt(&diff.stale).join("; ")
        ));
    }
    if !cycles.is_empty() {
        for cycle in &cycles {
            failures.push(format!("import cycle: {}", cycle.join(" → ")));
        }
    }

    let rendered = render_map(&current.registry, &baseline);
    let map_path = root.join(MAP_PATH);
    let on_disk = fs::read_to_string(&map_path).ok();
    let map_stale = on_disk.as_deref() != Some(rendered.as_str());
    if map_stale {
        if args.check {
            failures.push(format!(
                "{MAP_PATH} is stale; run `cargo xtask module-map` to regenerate"
            ));
        } else {
            if let Some(parent) = map_path.parent() {
                fs::create_dir_all(parent).map_err(|err| format!("mkdir: {err}"))?;
            }
            fs::write(&map_path, &rendered).map_err(|err| format!("write {MAP_PATH}: {err}"))?;
        }
    }

    let ok = failures.is_empty();
    if args.json {
        println!("{}", dumps_sorted(&payload(&current, &diff, &cycles, ok)));
    } else {
        print_summary(&current, &diff, &cycles, ok, &failures);
    }
    if ok {
        Ok(ExitCode::SUCCESS)
    } else {
        if !args.json {
            for failure in &failures {
                eprintln!("module-map: {failure}");
            }
        }
        Ok(ExitCode::from(1))
    }
}

fn current_debt(current: &Measurement) -> Debt {
    Debt {
        illegal_imports: current.illegal.clone(),
        oversize_files: current.oversize.clone(),
        extra_writers: current.writers.clone(),
    }
}

fn payload(current: &Measurement, diff: &Diff, cycles: &[Vec<String>], ok: bool) -> Value {
    json!({
        "ok": ok,
        "modules": current.registry.modules.len(),
        "edges": current.edges.len(),
        "cycles": cycles,
        "debt": debt_json(&current_debt(current)),
        "new": debt_labels(&diff.new),
        "stale": debt_labels(&diff.stale),
    })
}

fn print_summary(
    current: &Measurement,
    diff: &Diff,
    cycles: &[Vec<String>],
    ok: bool,
    failures: &[String],
) {
    println!(
        "module-map: {} modules, {} files, {} import edges",
        current.registry.modules.len(),
        current.facts.len(),
        current.edges.len()
    );
    for crate_name in MODULE_CRATES {
        let modules: Vec<&Module> = current
            .registry
            .modules
            .iter()
            .filter(|m| Registry::crate_of(&m.id) == crate_name)
            .collect();
        if modules.is_empty() {
            continue;
        }
        let files: usize = modules.iter().map(|m| m.paths.len()).sum();
        let lines: usize = modules
            .iter()
            .flat_map(|m| m.paths.iter())
            .filter_map(|p| current.facts.get(p))
            .map(|f| f.prod_lines)
            .sum();
        println!(
            "  cairn-{crate_name}: {} modules, {files} files, {lines} prod lines",
            modules.len()
        );
        for module in modules {
            let lines: usize = module
                .paths
                .iter()
                .filter_map(|p| current.facts.get(p))
                .map(|f| f.prod_lines)
                .sum();
            println!(
                "    {:24} {:2} files {lines:>6} lines",
                module.id,
                module.paths.len()
            );
        }
    }
    let debt = current_debt(current);
    println!(
        "  debt: {} illegal imports, {} oversize files, {} extra writers",
        debt.illegal_imports.len(),
        debt.oversize_files.len(),
        debt.extra_writers.len()
    );
    if !diff.new.is_empty() || !diff.stale.is_empty() || !cycles.is_empty() {
        for line in describe_debt(&diff.new) {
            println!("  new: {line}");
        }
        for line in describe_debt(&diff.stale) {
            println!("  stale: {line}");
        }
        for cycle in cycles {
            println!("  cycle: {}", cycle.join(" → "));
        }
    }
    if ok {
        println!("  ok");
    } else {
        for failure in failures {
            println!("  FAIL: {failure}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REGISTRY: &str = r#"{
  "rules": {"max_prod_lines_per_file": 10},
  "modules": [
    {"id": "store.core", "title": "t", "paths": ["rust/crates/cairn-store/src/lib.rs"], "flows": [], "surfaces": [], "writes": ["repos"], "may_import": [], "tests": []},
    {"id": "store.schema", "title": "t", "paths": ["rust/crates/cairn-store/src/schema.rs"], "flows": [], "surfaces": [], "writes": ["symbols_fts"], "may_import": ["store.core"], "tests": []},
    {"id": "query.graph", "title": "t", "paths": ["rust/crates/cairn-query/src/graph.rs"], "flows": [], "surfaces": [], "writes": ["edges"], "may_import": ["query.util", "store.*"], "tests": []},
    {"id": "query.util", "title": "t", "paths": ["rust/crates/cairn-query/src/textfmt.rs"], "flows": [], "surfaces": [], "writes": [], "may_import": [], "tests": []},
    {"id": "query.km", "title": "t", "paths": ["rust/crates/cairn-query/src/tools_km.rs", "rust/crates/cairn-query/src/tools_km/tests.rs"], "flows": [], "surfaces": [], "writes": ["memory_refs"], "may_import": ["query.graph", "query.util"], "tests": []},
    {"id": "cli.app", "title": "t", "paths": ["rust/crates/cairn-cli/src/lib.rs"], "flows": [], "surfaces": [], "writes": [], "may_import": ["cli.*", "query.*", "store.*"], "tests": []},
    {"id": "cli.core", "title": "t", "paths": ["rust/crates/cairn-cli/src/cmds_core.rs"], "flows": [], "surfaces": [], "writes": [], "may_import": ["cli.app", "cli.shared", "query.*", "store.*"], "tests": []},
    {"id": "cli.shared", "title": "t", "paths": ["rust/crates/cairn-cli/src/store_paths.rs"], "flows": [], "surfaces": [], "writes": [], "may_import": ["store.*"], "tests": []}
  ]
}"#;

    const EMPTY_BASELINE: &str =
        r#"{"illegal_imports": [], "oversize_files": [], "extra_writers": []}"#;

    fn fixture(files: &[(&str, &str)]) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::Builder::new()
            .prefix("cairn-module-map-")
            .tempdir()
            .expect("fixture dir");
        let root = dir.path().to_path_buf();
        fs::create_dir_all(root.join("docs/modules")).expect("docs dir");
        fs::write(root.join(REGISTRY_PATH), REGISTRY).expect("registry");
        write_files(&root, files);
        (dir, root)
    }

    fn write_files(root: &Path, files: &[(&str, &str)]) {
        let defaults = [
            (
                "rust/crates/cairn-store/src/lib.rs",
                "pub mod schema;\npub fn open() {}\n",
            ),
            (
                "rust/crates/cairn-store/src/schema.rs",
                "const DDL: &str = \"CREATE TABLE symbols_fts\";\nconst SEED: &str = \"INSERT INTO symbols_fts VALUES (1)\";\n",
            ),
            (
                "rust/crates/cairn-query/src/graph.rs",
                "use crate::tools_km::Bundle;\nconst SQL: &str = \"INSERT INTO edges VALUES (1)\";\n",
            ),
            (
                "rust/crates/cairn-query/src/textfmt.rs",
                "pub fn fmt() {}\n",
            ),
            (
                "rust/crates/cairn-query/src/tools_km.rs",
                "use crate::graph::SymbolSet;\nconst SQL: &str = \"INSERT INTO memory_refs VALUES (1)\";\n",
            ),
            (
                "rust/crates/cairn-query/src/tools_km/tests.rs",
                "use super::Bundle;\n",
            ),
            (
                "rust/crates/cairn-cli/src/lib.rs",
                "pub mod cmds_core;\npub mod store_paths;\n",
            ),
            (
                "rust/crates/cairn-cli/src/cmds_core.rs",
                "use crate::store_paths::resolve;\nuse cairn_query::tools_km::Bundle;\n",
            ),
            (
                "rust/crates/cairn-cli/src/store_paths.rs",
                "pub fn resolve() {}\n",
            ),
        ];
        for (rel, body) in defaults.iter().chain(files.iter()) {
            let path = root.join(rel);
            fs::create_dir_all(path.parent().expect("parent")).expect("dirs");
            fs::write(path, body).expect("fixture file");
        }
    }

    fn with_baseline(root: &Path, document: &str) {
        fs::write(root.join(BASELINE_PATH), document).expect("baseline");
    }

    fn args(check: bool, update_baseline: bool) -> Args {
        Args {
            check,
            json: false,
            init: false,
            update_baseline,
        }
    }

    fn failures_of(root: &Path) -> Vec<String> {
        let current = measure(root).expect("measurement");
        let baseline = load_baseline(root).expect("baseline");
        let diff = Diff::measure(&current, &baseline);
        let mut found = current.errors.clone();
        found.extend(describe_debt(&diff.new));
        found.extend(describe_debt(&diff.stale));
        for cycle in find_cycles(&current.edges, &baseline.illegal_imports) {
            found.push(format!("import cycle: {}", cycle.join(" -> ")));
        }
        found
    }

    #[test]
    fn orphans_overlaps_and_missing_paths_are_registry_errors() {
        let (_dir, root) = fixture(&[("rust/crates/cairn-cli/src/extra.rs", "pub fn x() {}\n")]);
        let found = measure(&root).expect("measurement").errors;
        assert!(
            found.iter().any(|err| err.contains("orphan file")),
            "{found:?}"
        );

        let (_dir, root) = fixture(&[]);
        let duplicate = REGISTRY.replace(
            "rust/crates/cairn-query/src/textfmt.rs",
            "rust/crates/cairn-query/src/graph.rs",
        );
        fs::write(root.join(REGISTRY_PATH), duplicate).expect("registry");
        let found = measure(&root);
        assert!(found.is_err());

        let (_dir, root) = fixture(&[]);
        let missing = REGISTRY.replace("src/textfmt.rs", "src/absent.rs");
        fs::write(root.join(REGISTRY_PATH), missing).expect("registry");
        let found = measure(&root).expect("measurement").errors;
        assert!(
            found.iter().any(|err| err.contains("does not exist")),
            "{found:?}"
        );
    }

    #[test]
    fn paths_resolve_to_their_owning_module() {
        let (_dir, root) = fixture(&[]);
        let registry = load_registry(&root).expect("registry");
        let rels = scope_files(&root)
            .iter()
            .map(|path| posix(path.strip_prefix(&root).unwrap_or(path)))
            .collect::<Vec<_>>();
        let resolver = Resolver::new(&registry, &rels);
        let cases: &[(&str, &str, Option<&str>)] = &[
            (
                "rust/crates/cairn-cli/src/cmds_core.rs",
                "crate::store_paths::x",
                Some("cli.shared"),
            ),
            (
                "rust/crates/cairn-cli/src/cmds_core.rs",
                "cairn_query::tools_km::Bundle",
                Some("query.km"),
            ),
            (
                "rust/crates/cairn-query/src/graph.rs",
                "crate::textfmt::x",
                Some("query.util"),
            ),
            (
                "rust/crates/cairn-query/src/tools_km/tests.rs",
                "super",
                Some("query.km"),
            ),
            (
                "rust/crates/cairn-query/src/tools_km/tests.rs",
                "super::Bundle",
                None,
            ),
            (
                "rust/crates/cairn-query/src/graph.rs",
                "crate::no_such_module::x",
                None,
            ),
            (
                "rust/crates/cairn-query/src/graph.rs",
                "crate::tools_km::Bundle",
                Some("query.km"),
            ),
        ];
        for (from, path, want) in cases {
            assert_eq!(
                resolver.resolve(from, path).map(str::to_string),
                want.map(str::to_string),
                "resolve({from}, {path})"
            );
        }
    }

    #[test]
    fn check_is_clean_when_the_baseline_covers_the_debt() {
        let (_dir, root) = fixture(&[]);
        let covered = r#"{
            "illegal_imports": [{"from": "query.graph", "to": "query.km"}],
            "oversize_files": [],
            "extra_writers": []
        }"#;
        with_baseline(&root, covered);
        let measurement = measure(&root).expect("measurement");
        let baseline = load_baseline(&root).expect("baseline");
        let diff = Diff::measure(&measurement, &baseline);
        assert!(
            measurement.errors.is_empty(),
            "errors: {:?}",
            measurement.errors
        );
        assert!(
            diff.new.is_empty() && diff.stale.is_empty(),
            "new: {:?} stale: {:?}",
            diff.new,
            diff.stale
        );
    }

    #[test]
    fn new_debt_fails_and_update_refuses_growth() {
        let (_dir, root) = fixture(&[]);
        with_baseline(&root, EMPTY_BASELINE);
        let found = failures_of(&root);
        assert!(
            found
                .iter()
                .any(|line| line.contains("query.graph → query.km")),
            "{found:?}"
        );
        let refused = execute(&root, &args(false, true));
        assert!(refused.is_err(), "update must refuse to add debt");
        let covered = r#"{
            "illegal_imports": [{"from": "query.graph", "to": "query.km"}],
            "oversize_files": [],
            "extra_writers": []
        }"#;
        with_baseline(&root, covered);
        let accepted = execute(&root, &args(false, true));
        assert!(accepted.is_ok());
        let rewritten = fs::read_to_string(root.join(BASELINE_PATH)).expect("baseline");
        assert!(rewritten.contains("query.graph"));
    }

    #[test]
    fn stale_baseline_entries_fail_the_check() {
        let (_dir, root) = fixture(&[]);
        let stale = r#"{
            "illegal_imports": [{"from": "query.graph", "to": "query.km"}],
            "oversize_files": [],
            "extra_writers": [{"table": "files", "module": "cli.core"}]
        }"#;
        with_baseline(&root, stale);
        let found = failures_of(&root);
        assert!(
            found.iter().any(|line| line.contains("files by cli.core")),
            "{found:?}"
        );
    }

    #[test]
    fn cycles_are_illegal_even_when_each_edge_is_allowed() {
        let (_dir, root) = fixture(&[]);
        // graph -> km is illegal (baselined it breaks the km -> graph cycle); without the
        // baseline entry the allowed km -> graph edge closes a cycle on its own.
        with_baseline(&root, EMPTY_BASELINE);
        let current = measure(&root).expect("measurement");
        let baseline = load_baseline(&root).expect("baseline");
        let found = find_cycles(&current.edges, &baseline.illegal_imports);
        assert!(
            found
                .iter()
                .any(|cycle| cycle.contains(&"query.graph".to_string())),
            "{found:?}"
        );
        let covered = r#"{
            "illegal_imports": [{"from": "query.graph", "to": "query.km"}],
            "oversize_files": [],
            "extra_writers": []
        }"#;
        with_baseline(&root, covered);
        let current = measure(&root).expect("measurement");
        let baseline = load_baseline(&root).expect("baseline");
        assert!(find_cycles(&current.edges, &baseline.illegal_imports).is_empty());
    }

    #[test]
    fn oversize_files_are_debt_and_the_exemption_holds() {
        let (_dir, root) = fixture(&[
            (
                "rust/crates/cairn-store/src/schema.rs",
                "const SEED: &str = \"INSERT INTO symbols_fts VALUES (1)\";\nconst WRITE: &str = \"INSERT INTO edges VALUES (1)\";\nl1\nl2\nl3\nl4\nl5\nl6\nl7\nl8\nl9\nl10\n",
            ),
            (
                "rust/crates/cairn-query/src/graph.rs",
                "use crate::tools_km::Bundle;\nconst SQL: &str = \"INSERT INTO edges VALUES (1)\";\nconst OTHER: &str = \"INSERT INTO repos VALUES (1)\";\n",
            ),
        ]);
        with_baseline(&root, EMPTY_BASELINE);
        let measurement = measure(&root).expect("measurement");
        assert!(
            measurement
                .oversize
                .contains_key("rust/crates/cairn-store/src/schema.rs"),
            "{:?}",
            measurement.oversize
        );
        // store.schema's INSERT INTO edges is DDL-exempt; query.graph writing repos (owned
        // by store.core) is extra-writer debt.
        assert!(
            measurement
                .writers
                .contains(&("repos".to_string(), "query.graph".to_string()))
        );
        assert!(
            !measurement
                .writers
                .contains(&("edges".to_string(), "store.schema".to_string()))
        );
    }

    #[test]
    fn render_is_deterministic_and_the_default_run_refreshes_the_map() {
        let (_dir, root) = fixture(&[]);
        let covered = r#"{
            "illegal_imports": [{"from": "query.graph", "to": "query.km"}],
            "oversize_files": [],
            "extra_writers": []
        }"#;
        with_baseline(&root, covered);
        let measurement = measure(&root).expect("measurement");
        let baseline = load_baseline(&root).expect("baseline");
        let first = render_map(&measurement.registry, &baseline);
        let second = render_map(&measurement.registry, &baseline);
        assert_eq!(first, second);
        execute(&root, &args(false, false)).expect("default run");
        let on_disk = fs::read_to_string(root.join(MAP_PATH)).expect("map");
        assert_eq!(on_disk, first);
    }

    #[test]
    fn a_stale_map_fails_the_check() {
        let (_dir, root) = fixture(&[]);
        let covered = r#"{
            "illegal_imports": [{"from": "query.graph", "to": "query.km"}],
            "oversize_files": [],
            "extra_writers": []
        }"#;
        with_baseline(&root, covered);
        execute(&root, &args(false, false)).expect("default run writes the map");
        fs::write(root.join(MAP_PATH), "# Module map\nstale\n").expect("map edit");
        let current = measure(&root).expect("measurement");
        let baseline = load_baseline(&root).expect("baseline");
        let rendered = render_map(&current.registry, &baseline);
        let on_disk = fs::read_to_string(root.join(MAP_PATH)).expect("map");
        assert_ne!(on_disk, rendered);
        let result = execute(&root, &args(true, false)).expect("runs");
        assert_eq!(result, ExitCode::from(1));
    }
}
