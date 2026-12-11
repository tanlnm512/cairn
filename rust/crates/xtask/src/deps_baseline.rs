//! Runtime-dependency drift gate: `cargo xtask deps-baseline [--check|--json|--update]`.
//! External runtime deps per workspace crate are frozen in scripts/deps-baseline.json;
//! the gate fails on drift in either direction; path deps are plumbing and stay out.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::{Command, ExitCode};

use cairn_query::json_compat::dumps_sorted;
use serde_json::{Map, Value, json};

use crate::check_doc_links::repo_root;

const BASELINE_PATH: &str = "scripts/deps-baseline.json";
const SCHEMA: &str = "cairn-deps-baseline/1";

type Deps = BTreeMap<String, BTreeSet<String>>;

pub fn run(args: &[String]) -> ExitCode {
    let update = args.iter().any(|flag| flag == "--update");
    let as_json = args.iter().any(|flag| flag == "--json");
    let result = measure(&repo_root()).and_then(|current| gate(&repo_root(), current, update));
    match result {
        Ok(()) => {
            if as_json {
                println!("{}", json!({"ok": true, "new": [], "stale": []}));
            }
            ExitCode::SUCCESS
        }
        Err(message) => {
            if as_json {
                println!("{}", json!({"ok": false, "message": message}));
            } else {
                eprintln!("{message}");
            }
            ExitCode::FAILURE
        }
    }
}

/// External runtime dependency set per workspace crate, read from cargo metadata.
fn measure(root: &Path) -> Result<Deps, String> {
    let output = Command::new("cargo")
        .args([
            "metadata",
            "--manifest-path",
            "Cargo.toml",
            "--no-deps",
            "--format-version",
            "1",
        ])
        .current_dir(root)
        .output()
        .map_err(|error| format!("cargo metadata failed to spawn: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "cargo metadata failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let metadata: Value = serde_json::from_slice(&output.stdout)
        .map_err(|error| format!("cargo metadata JSON: {error}"))?;
    let packages = metadata["packages"]
        .as_array()
        .ok_or_else(|| "cargo metadata: no packages array".to_string())?;
    let mut deps = Deps::new();
    for package in packages {
        let name = package_name(package)?;
        deps.insert(name, package_runtime_deps(package)?);
    }
    Ok(deps)
}

fn package_name(package: &Value) -> Result<String, String> {
    package["name"]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| "cargo metadata: package without a name".to_string())
}

/// Normal (non-dev, non-build) dependencies declared outside the workspace.
fn package_runtime_deps(package: &Value) -> Result<BTreeSet<String>, String> {
    let items = package["dependencies"]
        .as_array()
        .ok_or_else(|| "cargo metadata: package without dependencies".to_string())?;
    let mut set = BTreeSet::new();
    for dep in items {
        if !dep["kind"].is_null() || dep.get("path").is_some() {
            continue;
        }
        set.insert(package_name(dep)?);
    }
    Ok(set)
}

fn gate(root: &Path, current: Deps, update: bool) -> Result<(), String> {
    let baseline_path = root.join(BASELINE_PATH);
    if update {
        write_baseline(&baseline_path, &current)?;
        println!("recorded {} crates into {}", current.len(), BASELINE_PATH);
        return Ok(());
    }
    if !baseline_path.is_file() {
        return Err(format!(
            "baseline {BASELINE_PATH} is missing -- run `cargo xtask deps-baseline --update` to seed it"
        ));
    }
    let baseline = load_baseline(&baseline_path)?;
    let (new, stale) = diff(&current, &baseline);
    if new.is_empty() && stale.is_empty() {
        return Ok(());
    }
    let mut message = format!("runtime dependencies drifted against {BASELINE_PATH}:\n");
    for entry in &new {
        message.push_str(&format!(
            "  new runtime dependency {entry} -- record a decision (docs/) and run \
             `cargo xtask deps-baseline --update`, or remove it\n"
        ));
    }
    for entry in &stale {
        message.push_str(&format!(
            "  stale baseline entry {entry} -- run `cargo xtask deps-baseline --update`\n"
        ));
    }
    Err(message)
}

/// "crate/dep" pairs on either side of the baseline, sorted.
fn diff(current: &Deps, baseline: &Deps) -> (Vec<String>, Vec<String>) {
    let mut new = Vec::new();
    let mut stale = Vec::new();
    for (name, deps) in current {
        match baseline.get(name) {
            Some(frozen) => {
                for dep in deps.difference(frozen) {
                    new.push(format!("{name}/{dep}"));
                }
                for dep in frozen.difference(deps) {
                    stale.push(format!("{name}/{dep}"));
                }
            }
            None => {
                for dep in deps {
                    new.push(format!("{name}/{dep}"));
                }
                if deps.is_empty() {
                    new.push(format!("{name}/<crate>"));
                }
            }
        }
    }
    for (name, deps) in baseline {
        if !current.contains_key(name) {
            for dep in deps {
                stale.push(format!("{name}/{dep}"));
            }
        }
    }
    new.sort();
    stale.sort();
    (new, stale)
}

fn load_baseline(path: &Path) -> Result<Deps, String> {
    let text =
        std::fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))?;
    let doc: Value =
        serde_json::from_str(&text).map_err(|error| format!("{}: {error}", path.display()))?;
    let crates = doc["crates"]
        .as_object()
        .ok_or_else(|| format!("{}: missing \"crates\" object", path.display()))?;
    let mut deps = Deps::new();
    for (name, list) in crates {
        let entries = list
            .as_array()
            .ok_or_else(|| format!("{}: crate {name} entries must be an array", path.display()))?;
        let mut set = BTreeSet::new();
        for entry in entries {
            set.insert(
                entry
                    .as_str()
                    .ok_or_else(|| {
                        format!("{}: crate {name} entries must be strings", path.display())
                    })?
                    .to_string(),
            );
        }
        deps.insert(name.clone(), set);
    }
    Ok(deps)
}

fn write_baseline(path: &Path, deps: &Deps) -> Result<(), String> {
    let mut crates = Map::new();
    for (name, set) in deps {
        crates.insert(name.clone(), json!(set.iter().collect::<Vec<_>>()));
    }
    let doc = json!({"schema": SCHEMA, "crates": crates});
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("{}: {error}", parent.display()))?;
    }
    std::fs::write(path, format!("{}\n", dumps_sorted(&doc)))
        .map_err(|error| format!("{}: {error}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dep(name: &str, kind: Value, path: Option<&str>) -> Value {
        let mut object = json!({"name": name, "kind": kind});
        if let Some(path) = path {
            object["path"] = json!(path);
        }
        object
    }

    #[test]
    fn only_normal_external_dependencies_enter_the_baseline() {
        let package = json!({
            "name": "cairn-cli",
            "dependencies": [
                dep("clap", Value::Null, None),
                dep("anyhow", json!("dev"), None),
                dep("cc", json!("build"), None),
                dep("cairn-store", Value::Null, Some("../cairn-store")),
            ],
        });
        assert_eq!(
            package_runtime_deps(&package).unwrap(),
            BTreeSet::from(["clap".to_string()])
        );
    }

    #[test]
    fn diff_names_new_and_stale_entries_per_crate() {
        let mut current = Deps::new();
        current.insert(
            "cairn-cli".to_string(),
            BTreeSet::from(["clap".to_string()]),
        );
        current.insert("cairn-new".to_string(), BTreeSet::new());
        let mut baseline = Deps::new();
        baseline.insert(
            "cairn-cli".to_string(),
            BTreeSet::from(["clap".to_string(), "regex".to_string()]),
        );
        baseline.insert(
            "cairn-gone".to_string(),
            BTreeSet::from(["walkdir".to_string()]),
        );
        let (new, stale) = diff(&current, &baseline);
        assert_eq!(new, vec!["cairn-new/<crate>".to_string()]);
        assert_eq!(
            stale,
            vec![
                "cairn-cli/regex".to_string(),
                "cairn-gone/walkdir".to_string()
            ]
        );
    }
}
