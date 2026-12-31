//! Refreshing the agent files of an older release leaves no removed name behind.

mod common;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use common::{Fixture, cairn_command, run_cairn};
use regex::Regex;
use serde_json::Value;
use sha2::Digest as _;

const BASELINE: &str = "74209c94af58875e8e65ee475c63b6b7eb4dca69";

const TASK_QUEUE: &str = ".agents/skills/cairn/references/task-queue.md";
const FUZZY_EVAL: &str = ".agents/skills/cairn/evals/rule08-precise-then-fuzzy.md";
const AUDIT: &str = ".agents/commands/cairn-audit.md";
const REFRESH: &str = ".agents/commands/cairn-refresh.md";

fn succeed(command: &mut Command) {
    let status = command.status().expect("start command");
    assert!(status.success(), "{command:?}: {status}");
}

/// The release binary of the Baseline, built once from a clone and then kept.
fn baseline_binary(source: &Path) -> PathBuf {
    const PROFILE: &str = "baseline";
    let temp = Path::new(env!("CARGO_TARGET_TMPDIR"));
    let kept = temp.join(format!("cairn-{BASELINE}{}", std::env::consts::EXE_SUFFIX));
    if kept.is_file() {
        return kept;
    }
    let repository = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let git = || {
        let mut git = Command::new("git");
        git.env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null");
        git
    };
    succeed(
        git()
            .args(["clone", "--quiet", "--no-checkout"])
            .args([repository.as_path(), source]),
    );
    succeed(
        git()
            .arg("-C")
            .arg(source)
            .args(["checkout", "--quiet", "--detach", BASELINE]),
    );
    let target_dir = temp.parent().expect("target directory");
    // A profile of its own, because "release" would replace the binary of this build.
    succeed(
        Command::new(env!("CARGO"))
            .args(["build", "--quiet", "--locked", "--package", "cairn-cli"])
            .args(["--config", &format!("profile.{PROFILE}.inherits='release'")])
            .args(["--profile", PROFILE])
            .arg("--target-dir")
            .arg(target_dir)
            .current_dir(source),
    );
    let output = target_dir.join(PROFILE);
    let built = output.join(format!("cairn{}", std::env::consts::EXE_SUFFIX));
    std::fs::rename(built, &kept).expect("keep the Baseline binary");
    std::fs::remove_dir_all(output).expect("remove the Baseline build output");
    kept
}

struct Install {
    fixture: Fixture,
}

impl Install {
    fn new(tag: &str) -> Install {
        let fixture = Fixture::new(tag);
        // Points the daemon probe at a closed port, away from a daemon of this machine.
        let agents = fixture.home.join("Library/LaunchAgents");
        std::fs::create_dir_all(&agents).expect("agents dir");
        std::fs::write(
            agents.join("dev.cairn.mcp.plist"),
            "<key>ProgramArguments</key><array><string>--port</string><string>1</string></array>",
        )
        .expect("plist");
        std::fs::create_dir_all(fixture.home.join("no-clients")).expect("PATH dir");
        Install { fixture }
    }

    /// Run `release`, or the binary under test, on this setup and return its output.
    fn run(&self, release: Option<&Path>, args: &[&str]) -> String {
        let home = &self.fixture.home;
        let env = [
            ("PATH", home.join("no-clients")),
            ("APPDATA", home.join("appdata")),
            ("XDG_CONFIG_HOME", home.join(".config")),
            ("CAIRN_KNOWLEDGE", home.join("knowledge")),
            ("CAIRN_WORKSPACE", self.fixture.ws.clone()),
            ("CAIRN_DB", PathBuf::from(&self.fixture.db)),
        ];
        let mut command = cairn_command(home, Some(&self.fixture.ws), &env, args);
        if let Some(binary) = release {
            let mut released = Command::new(binary);
            released.args(args).current_dir(&self.fixture.ws);
            for (key, value) in command.get_envs() {
                match value {
                    Some(value) => released.env(key, value),
                    None => released.env_remove(key),
                };
            }
            command = released;
        }
        let output = command.output().expect("run cairn");
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(output.status.success(), "{release:?} {args:?}: {text}");
        text
    }

    fn install(&self, release: Option<&Path>) {
        self.run(
            release,
            &["install-agents", "--client", "all", "--scope", "workspace"],
        );
    }

    fn path(&self, relative: &str) -> PathBuf {
        self.fixture.ws.join(relative)
    }

    fn read(&self, relative: &str) -> String {
        std::fs::read_to_string(self.path(relative)).expect(relative)
    }

    /// Every text file of the workspace and the home folder, links left out.
    fn files(&self) -> BTreeMap<PathBuf, String> {
        let mut found = BTreeMap::new();
        let mut folders = vec![self.fixture.ws.clone(), self.fixture.home.clone()];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder).expect("list") {
                let entry = entry.expect("entry");
                let kind = entry.file_type().expect("file type");
                if kind.is_dir() {
                    folders.push(entry.path());
                } else if kind.is_file()
                    && let Ok(text) = std::fs::read_to_string(entry.path())
                {
                    found.insert(entry.path(), text);
                }
            }
        }
        found
    }

    /// The instruction, skill, command and agent files, by workspace path.
    fn agent_files(&self) -> BTreeMap<PathBuf, String> {
        self.files()
            .into_iter()
            .filter(|(path, _)| {
                path.extension()
                    .is_some_and(|ext| ext == "md" || ext == "mdc")
            })
            .filter_map(|(path, text)| {
                let relative = path.strip_prefix(&self.fixture.ws).ok()?;
                Some((relative.to_path_buf(), text))
            })
            .collect()
    }
}

/// The removed names `text` holds.
fn removed_names(text: &str) -> Vec<String> {
    let removed = Regex::new(
        r"(?i)compass|dataflow|fuzzy|\bwiki\b|task[- ]queue|cairn (task|pack|review|build|update|stats|blast)\b|`(build|update|stats|blast)\b|knowledge ingest|--(guard|polish|all-stores)|all_stores|skill-polish|metrics --tasks",
    )
    .expect("removed");
    removed
        .find_iter(text)
        .map(|found| found.as_str().to_string())
        .collect()
}

fn assert_no_removed_name(install: &Install, edited: &[&str]) {
    let edited: Vec<PathBuf> = edited.iter().map(|file| install.path(file)).collect();
    let named: Vec<(PathBuf, Vec<String>)> = install
        .files()
        .into_iter()
        .filter(|(path, _)| !edited.contains(path))
        .map(|(path, text)| (path, removed_names(&text)))
        .filter(|(_, names)| !names.is_empty())
        .collect();
    assert!(named.is_empty(), "removed names in {named:#?}");
}

#[test]
#[ignore = "builds the Baseline version of this repository"]
fn refresh_of_a_baseline_install_removes_old_names_from_agent_files() {
    let untouched = Install::new("refresh-untouched");
    let edited = Install::new("refresh-edited");
    let fresh = Install::new("refresh-fresh");
    // A folder of its own, so that the clone is not read as part of an install.
    let release = baseline_binary(&Fixture::new("refresh-release").home.join("source"));

    untouched.install(Some(&release));
    edited.install(Some(&release));
    for file in [TASK_QUEUE, FUZZY_EVAL] {
        assert!(untouched.path(file).is_file(), "{file}");
    }
    let mine: Vec<(&str, String)> = [TASK_QUEUE, AUDIT]
        .into_iter()
        .map(|file| (file, format!("{}\nmy own line\n", edited.read(file))))
        .collect();
    for (file, text) in &mine {
        std::fs::write(edited.path(file), text).expect("hand edit");
    }

    untouched.run(None, &["install-agents", "--refresh"]);
    let report = edited.run(None, &["install-agents", "--refresh"]);
    fresh.install(None);

    for file in [TASK_QUEUE, FUZZY_EVAL] {
        assert!(untouched.path(file).symlink_metadata().is_err(), "{file}");
    }
    assert_eq!(untouched.agent_files(), fresh.agent_files());
    assert!(!fresh.read(REFRESH).contains("argument"));
    assert_no_removed_name(&untouched, &[]);
    assert_no_removed_name(&fresh, &[]);

    for (file, text) in &mine {
        assert_eq!(&edited.read(file), text, "{file}: {report}");
    }
    let kept = format!(
        "kept {}: cairn no longer ships it, but it was edited",
        edited.path(TASK_QUEUE).display()
    );
    assert!(report.contains(&kept), "{report}");
    assert!(report.contains("hand-edited"), "{report}");
    assert!(edited.path(FUZZY_EVAL).symlink_metadata().is_err());
    assert_no_removed_name(&edited, &[TASK_QUEUE, AUDIT]);
}

const FLOW_SKILL: &str = ".agents/skills/cairn-flow-delete-an-item/SKILL.md";
const SHIP: &str = ".agents/commands/cairn-ship.md";
const FLOW_SOURCE: &str = "class Forbidden(Exception):\n    pass\n\n\n\
def delete_item(item_id, user):\n    item = find_item(item_id)\n    if item.owner != user:\n        \
raise Forbidden(\"only the owner may delete an item\")\n    remove_item(item)\n\n\n\
def find_item(item_id):\n    return None\n\n\n\
def remove_item(item):\n    return item\n";

impl Install {
    /// Put the installed files into the wording of the 0.29.0 release, recorded as cairn wrote
    /// them.
    fn reword_as_0_29(&self) {
        let record = self.path(".agents/.cairn-manifest.json");
        let mut manifest: Value =
            serde_json::from_str(&std::fs::read_to_string(&record).expect("manifest"))
                .expect("manifest json");
        for (file, text) in self.agent_files() {
            if file == Path::new(FLOW_SKILL) {
                continue;
            }
            let old = text
                .replace("cairn sync", "cairn update")
                .replace("cairn index", "cairn build")
                .replace("cairn status --details", "cairn stats");
            if old == text {
                continue;
            }
            std::fs::write(self.fixture.ws.join(&file), &old).expect("older file");
            let key = file.to_string_lossy().replace('\\', "/");
            let sha: String = sha2::Sha256::digest(old.as_bytes())
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect();
            let entry = manifest["files"].get_mut(&key).expect("recorded file");
            entry["sha256"] = Value::from(sha);
        }
        std::fs::write(&record, manifest.to_string()).expect("manifest");
    }
}

#[test]
fn installed_agent_files_and_hooks_name_only_new_forms() {
    let project = Install::new("new-forms");
    let fresh = Install::new("new-forms-fresh");
    let source = project.fixture.repo.join("mod.py");
    std::fs::write(&source, FLOW_SOURCE).expect("source");
    project.run(None, &["index"]);
    project.install(None);
    project.run(
        None,
        &[
            "story",
            "# Delete an item\n\nAC1: Only the owner may delete an item.\n",
            "--entry",
            "delete_item",
            "--confirm",
        ],
    );

    project.reword_as_0_29();
    for file in ["AGENTS.md", SHIP] {
        assert!(project.read(file).contains("cairn update"), "{file}");
    }
    let mine = format!("{}\nmy own line\n", project.read(SHIP));
    std::fs::write(project.path(SHIP), &mine).expect("hand edit");

    let report = project.run(None, &["install-agents", "--refresh"]);
    fresh.install(None);

    assert_eq!(project.read(SHIP), mine, "{report}");
    assert_no_removed_name(&project, &[SHIP]);
    assert_no_removed_name(&fresh, &[]);
    assert!(fresh.read("AGENTS.md").contains("cairn sync"));

    let settings: Value =
        serde_json::from_str(&project.read(".claude/settings.json")).expect("settings json");
    let commands = settings["hooks"].to_string();
    assert!(commands.contains("hooks run post_edit"), "{commands}");

    let edited = format!("{FLOW_SOURCE}\n\ndef added_by_the_agent():\n    return 1\n");
    std::fs::write(&source, edited).expect("edit");
    let payload = serde_json::json!({"tool_input": {"file_path": &source}}).to_string();
    // Build runs are recorded only with telemetry on.
    let knowledge = project.fixture.home.join("knowledge");
    let env = [
        ("CAIRN_TELEMETRY", "on".as_ref()),
        ("CAIRN_KNOWLEDGE", knowledge.as_os_str()),
        ("CAIRN_WORKSPACE", project.fixture.ws.as_os_str()),
        ("CAIRN_DB", project.fixture.db.as_ref()),
    ];
    let hook = run_cairn(
        &project.fixture.home,
        Some(&project.fixture.ws),
        &env,
        &["hooks", "run", "post_edit"],
        Some(&payload),
    );
    assert!(hook.ok(), "{}", hook.report());
    assert_eq!(
        project.fixture.build_runs()[0].0,
        "sync",
        "{}",
        hook.report()
    );
    let found = project.run(None, &["def", "added_by_the_agent", "--no-refresh"]);
    assert!(found.contains("mod.py"), "{found}");
    assert!(project.read(FLOW_SKILL).contains("`cairn sync`"));
}
