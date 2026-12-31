//! `cairn sync`: what each form re-indexes, the follow-up work, the lines it prints and how it exits.

mod common;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use common::{Fixture, Run, cairn_command, run_cairn};
use rusqlite::Connection;

// Wide enough that no line of an answer wraps.
const ENV: [(&str, &str); 2] = [("CAIRN_TELEMETRY", "on"), ("COLUMNS", "1000")];
const NO_CHANGES: &str = "No changes detected. Graph is up to date.";

/// A workspace of git repositories with its store beside them.
struct Project {
    fx: Fixture,
}

impl Project {
    /// Each repository holds `files` in one commit; nothing is indexed yet.
    fn new(tag: &str, repos: &[&str], files: &[(&str, &str)]) -> Project {
        let fx = Fixture::new(tag);
        std::fs::remove_dir_all(&fx.repo).expect("remove the default repository");
        let project = Project { fx };
        for repo in repos {
            std::fs::create_dir_all(project.path(repo)).expect("repository");
            project.git(repo, &["init", "-q", "-b", "main"]);
            for (name, text) in files {
                project.write(&format!("{repo}/{name}"), text);
            }
            project.commit(repo, "first");
        }
        project
    }

    fn path(&self, relative: &str) -> PathBuf {
        self.fx.ws.join(relative)
    }

    fn write(&self, relative: &str, text: &str) {
        std::fs::write(self.path(relative), text).expect("write");
    }

    fn git(&self, repo: &str, args: &[&str]) {
        let output = Command::new("git")
            .args(args)
            .current_dir(self.path(repo))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "")
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
            .output()
            .expect("run git");
        assert!(output.status.success(), "git {args:?}: {output:?}");
    }

    fn commit(&self, repo: &str, message: &str) {
        self.git(repo, &["add", "-A"]);
        self.git(repo, &["commit", "-q", "--allow-empty", "-m", message]);
    }

    /// Run `cairn` in the workspace.
    fn cairn(&self, env: &[(&str, &str)], args: &[&str]) -> Run {
        let env = [&ENV[..], env].concat();
        run_cairn(&self.fx.home, Some(&self.fx.ws), &env, args, None)
    }

    fn ok(&self, args: &[&str]) -> Run {
        let run = self.cairn(&[], args);
        assert!(run.ok(), "{args:?}: {}", run.report());
        run
    }

    fn index(&self, extra: &[&str]) {
        let args = ["index", "--workspace", ".", "--db", &self.fx.db];
        self.ok(&[&args[..], extra].concat());
    }

    /// `cairn sync` on the store, exit 0.
    fn sync(&self, extra: &[&str]) -> Run {
        self.ok(&[&["sync", "--db", &self.fx.db][..], extra].concat())
    }

    /// Stdout and stderr of `cairn sync` as one stream, with the exit code.
    fn transcript(&self, extra: &[&str]) -> (Option<i32>, String) {
        let args = [&["sync", "--db", &self.fx.db][..], extra].concat();
        let log = self.path("transcript.log");
        let file = std::fs::File::create(&log).expect("transcript");
        let status = cairn_command(&self.fx.home, Some(&self.fx.ws), &ENV, &args)
            .stdout(Stdio::from(file.try_clone().expect("second handle")))
            .stderr(Stdio::from(file))
            .status()
            .expect("run cairn");
        let text = std::fs::read_to_string(&log).expect("transcript");
        std::fs::remove_file(&log).expect("remove transcript");
        (status.code(), text)
    }

    fn column(&self, sql: &str) -> BTreeSet<String> {
        let conn = Connection::open(&self.fx.db).expect("open store");
        let mut statement = conn.prepare(sql).expect("query");
        statement
            .query_map([], |row| row.get::<_, String>(0))
            .expect("rows")
            .map(|row| row.expect("row"))
            .collect()
    }

    fn functions(&self) -> BTreeSet<String> {
        self.column("SELECT name FROM symbols WHERE kind = 'function'")
    }

    fn closure_targets(&self) -> BTreeSet<String> {
        self.column("SELECT target_name FROM transitive_edges")
    }

    fn linked_names(&self) -> BTreeSet<String> {
        self.column("SELECT name FROM knowledge_code_links")
    }

    fn unfinished(&self) -> BTreeSet<String> {
        self.column("SELECT key FROM closure_state WHERE key LIKE 'unfinished_sync:%'")
    }

    fn mark_unfinished(&self, repo: &str, path: &str) {
        let record = serde_json::json!({
            "repo": repo, "path": path, "names": [], "overlay_probes": [], "failed_content": null,
        });
        Connection::open(&self.fx.db)
            .expect("open store")
            .execute(
                "INSERT INTO closure_state (key, value) VALUES (?1, ?2)",
                [format!("unfinished_sync:{repo}/{path}"), record.to_string()],
            )
            .expect("mark");
    }

    /// The build runs of one kind.
    fn runs(&self, kind: &str) -> usize {
        self.fx
            .build_runs()
            .iter()
            .filter(|(recorded, _)| recorded == kind)
            .count()
    }

    fn knowledge(&self) -> PathBuf {
        self.path(".knowledge")
    }

    fn confirm_flow(&self, story: &str, entry: &str) -> PathBuf {
        let args = [
            "story",
            story,
            "--entry",
            entry,
            "--confirm",
            "--db",
            &self.fx.db,
        ];
        self.ok(&args);
        let slug = story.to_lowercase().replace(' ', "-");
        let skill = self.path(&format!(".agents/skills/cairn-flow-{slug}/SKILL.md"));
        assert!(skill.is_file(), "no skill at {}", skill.display());
        skill
    }
}

/// A memory last written `days` ago.
fn remember(knowledge: &Path, tier: &str, name: &str, days: u64) {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_secs();
    let at = cairn_query::tools_km::format_iso_utc((now - days * 86_400) as i64);
    let folder = knowledge.join("memory").join(tier);
    std::fs::create_dir_all(&folder).expect("tier folder");
    let text = format!(
        "---\ntype: Raw-pattern\ntitle: {name}\ndescription: {name}\ngenerated:\n  by: test\n  \
         at: '{at}'\nokf_version: '0.2'\nmemory_status: {tier}\nmemory_tier: {tier}\n\
         memory_type: pattern\n---\n\nBody of {name}.\n"
    );
    std::fs::write(folder.join(format!("{name}.md")), text).expect("memory");
}

fn aged_memories(knowledge: &Path) {
    remember(knowledge, "raw", "raw-six", 6);
    remember(knowledge, "raw", "raw-eight", 8);
    remember(knowledge, "tribal", "tribal-89", 89);
    remember(knowledge, "tribal", "tribal-91", 91);
}

/// The aged memories that left their tier.
fn archived(knowledge: &Path) -> Vec<&'static str> {
    [
        ("raw", "raw-six"),
        ("raw", "raw-eight"),
        ("tribal", "tribal-89"),
        ("tribal", "tribal-91"),
    ]
    .into_iter()
    .filter(|(tier, name)| {
        !knowledge
            .join("memory")
            .join(tier)
            .join(format!("{name}.md"))
            .exists()
    })
    .map(|(_, name)| name)
    .collect()
}

fn names(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|name| name.to_string()).collect()
}

/// Output lines without the status mark in front.
fn lines(text: &str) -> Vec<&str> {
    text.lines()
        .map(|line| line.trim_start_matches(['✓', '!', '✗']).trim())
        .filter(|line| !line.is_empty())
        .collect()
}

/// Each of `parts` starts a later line than the one before it.
#[track_caller]
fn assert_in_order(text: &str, parts: &[&str]) {
    let mut rest = lines(text).into_iter();
    for part in parts {
        assert!(
            rest.any(|line| line.starts_with(part)),
            "{part:?} is missing or out of order in:\n{text}"
        );
    }
}

/// One change of each kind in `repo`, after it was indexed.
fn change_every_way(project: &Project, repo: &str) {
    let same_size = project.path(&format!("{repo}/same_size.py"));
    std::fs::write(&same_size, format!("def {repo}_bbb():\n    return 1\n")).expect("edit");
    let file = std::fs::File::options()
        .write(true)
        .open(&same_size)
        .expect("open");
    file.set_modified(SystemTime::now() - Duration::from_secs(3600))
        .expect("set mtime");
    project.write(
        &format!("{repo}/added.py"),
        &format!("def {repo}_added():\n    return 1\n"),
    );
    std::fs::remove_file(project.path(&format!("{repo}/gone.py"))).expect("delete");
    project.git(repo, &["checkout", "-q", "--", "restored.py"]);
}

#[test]
fn sync_finds_every_file_that_differs_from_the_index() {
    let project = Project::new("sync-finds", &["alpha", "beta"], &[]);
    for repo in ["alpha", "beta"] {
        for (file, name) in [
            ("same_size.py", "aaa"),
            ("gone.py", "gone"),
            ("restored.py", "committed"),
            ("unfinished.py", "unfinished"),
        ] {
            let text = format!("def {repo}_{name}():\n    return 1\n");
            project.write(&format!("{repo}/{file}"), &text);
        }
        project.commit(repo, "sources");
        let edited = format!("def {repo}_edited():\n    return 2\n");
        project.write(&format!("{repo}/restored.py"), &edited);
    }
    project.index(&[]);
    let indexed =
        |repo: &str| ["aaa", "gone", "edited", "unfinished"].map(|name| format!("{repo}_{name}"));
    let current = |repo: &str| {
        ["bbb", "added", "committed", "unfinished"].map(|name| format!("{repo}_{name}"))
    };
    for repo in ["alpha", "beta"] {
        change_every_way(&project, repo);
    }
    // A stopped pass anywhere is finished by the next one, so only the named repository has one.
    project.mark_unfinished("alpha", "unfinished.py");

    let one = project.sync(&["--repo", "alpha"]);
    assert!(
        one.stdout.contains("Synced: 4 reindexed, 1 deleted"),
        "{}",
        one.report()
    );
    let mixed: BTreeSet<String> = current("alpha")
        .into_iter()
        .chain(indexed("beta"))
        .collect();
    assert_eq!(project.functions(), mixed);
    assert!(project.unfinished().is_empty());

    let rest = project.sync(&["--workspace", "."]);
    assert!(
        rest.stdout.contains("Synced: 3 reindexed, 1 deleted"),
        "{}",
        rest.report()
    );
    let all: BTreeSet<String> = current("alpha")
        .into_iter()
        .chain(current("beta"))
        .collect();
    assert_eq!(project.functions(), all);

    project.write("alpha/late.py", "def late():\n    return 1\n");
    std::fs::create_dir_all(project.fx.home.join("other/.git")).expect("outside repository");
    let absolute = project.path("alpha");
    let forms = [
        &[][..],
        &["--diff-ref", "HEAD"],
        &["--file", "alpha/late.py"],
    ];
    for name in [
        "nosuch",
        "../other",
        "./alpha",
        "Alpha",
        absolute.to_str().expect("utf8"),
    ] {
        for form in forms {
            let args = ["sync", "--repo", name, "--db", &project.fx.db];
            let unknown = project.cairn(&[], &[&args[..], form].concat());
            assert_eq!(unknown.code, Some(1), "{form:?}: {}", unknown.report());
            let refusal = format!("Error: repository '{name}' was not discovered under ");
            assert!(unknown.stderr.starts_with(&refusal), "{}", unknown.report());
            assert!(
                unknown
                    .stderr
                    .trim_end()
                    .ends_with("known repositories: alpha, beta"),
                "{}",
                unknown.report()
            );
        }
    }
    assert_eq!(project.functions(), all);

    let single = Project::new("sync-finds-submodule", &[], &[]);
    single.git(".", &["init", "-q"]);
    std::fs::create_dir(single.path("sub")).expect("submodule");
    single.write("sub/.git", "gitdir: ../.git/modules/sub\n");
    // Without it the index leaves a submodule's files out.
    single.write("cairn.json", r#"{"include_nested_repos": true}"#);
    single.write("sub/in.py", "def in_old():\n    return 1\n");
    single.write("out.py", "def out_old():\n    return 1\n");
    single.index(&[]);
    single.write("sub/in.py", "def in_changed():\n    return 1\n");
    single.write("out.py", "def out_changed():\n    return 1\n");

    let narrowed = single.sync(&["--repo", "sub"]);
    assert!(
        narrowed.stdout.contains("Synced: 1 reindexed, 0 deleted"),
        "{}",
        narrowed.report()
    );
    assert_eq!(single.functions(), names(&["in_changed", "out_old"]));

    let args = ["sync", "--repo", "sub", "--db", &single.fx.db, "--file"];
    let outside = single.cairn(&[], &[&args[..], &["out.py"]].concat());
    assert_eq!(outside.code, Some(1), "{}", outside.report());
    assert!(
        outside.stdout.contains("is not under repository path"),
        "{}",
        outside.report()
    );
    single.write("sub/in.py", "def in_again():\n    return 1\n");
    let inside = single.sync(&["--repo", "sub", "--file", "sub/in.py"]);
    assert_eq!(lines(&inside.stdout), ["Reindexed in.py in repo sub"]);
    assert_eq!(single.functions(), names(&["in_again", "out_old"]));

    // A submodule folder named as the repository itself, which is the workspace folder `ws`.
    std::fs::create_dir(single.path("ws")).expect("submodule");
    single.write("ws/.git", "gitdir: ../.git/modules/ws\n");
    let whole = single.sync(&["--repo", "ws"]);
    assert!(
        whole.stdout.contains("Synced: 1 reindexed, 0 deleted"),
        "{}",
        whole.report()
    );
    assert_eq!(single.functions(), names(&["in_again", "out_changed"]));
    single.write("out.py", "def out_again():\n    return 1\n");
    let root_file = single.sync(&["--repo", "ws", "--file", "out.py"]);
    assert_eq!(lines(&root_file.stdout), ["Reindexed out.py in repo ws"]);
    assert_eq!(single.functions(), names(&["in_again", "out_again"]));
}

/// Two indexed repositories, each with a committed change and a file git knows nothing of.
/// Both have the ref `base`; only `alpha` has `alpha-only`.
fn ranged(tag: &str) -> Project {
    let project = Project::new(
        tag,
        &["alpha", "beta"],
        &[("kept.py", "def kept():\n    return 1\n")],
    );
    for repo in ["alpha", "beta"] {
        project.git(repo, &["tag", "base"]);
    }
    project.git("alpha", &["tag", "alpha-only"]);
    project.index(&[]);
    for repo in ["alpha", "beta"] {
        let committed = format!("def {repo}_committed():\n    return 1\n");
        project.write(&format!("{repo}/committed.py"), &committed);
        project.commit(repo, "second");
        let outside = format!("def {repo}_outside():\n    return 1\n");
        project.write(&format!("{repo}/outside.py"), &outside);
    }
    project
}

#[test]
fn sync_diff_ref_takes_only_the_files_git_names() {
    let both = names(&["kept", "alpha_committed", "beta_committed"]);
    let alpha = names(&["kept", "alpha_committed"]);
    for (number, range) in ["base..HEAD", "base...HEAD", "base"]
        .into_iter()
        .enumerate()
    {
        let project = ranged(&format!("sync-range-{number}"));
        let run = project.sync(&["--diff-ref", range]);
        assert!(
            run.stdout.contains("Synced: 2 reindexed, 0 deleted"),
            "{range}: {}",
            run.report()
        );
        assert_eq!(project.functions(), both, "{range}");

        let project = ranged(&format!("sync-range-repo-{number}"));
        project.sync(&["--diff-ref", range, "--repo", "alpha"]);
        assert_eq!(project.functions(), alpha, "{range}");
    }

    let project = ranged("sync-range-one-has-it");
    let run = project.sync(&["--diff-ref", "alpha-only..HEAD"]);
    assert!(
        run.stdout
            .contains("skipping repo beta: --diff-ref endpoint 'alpha-only'"),
        "{}",
        run.report()
    );
    assert_eq!(project.functions(), alpha);

    let project = ranged("sync-range-none-has-it");
    let args = ["sync", "--diff-ref", "nope..HEAD", "--db", &project.fx.db];
    let run = project.cairn(&[], &args);
    assert_eq!(run.code, Some(1), "{}", run.report());
    assert!(
        run.stderr
            .contains("--diff-ref 'nope..HEAD' resolves in no repository"),
        "{}",
        run.report()
    );
    assert_eq!(project.functions(), names(&["kept"]));
}

#[test]
fn sync_file_takes_one_file_and_refuses_wrong_pairs() {
    let project = Project::new(
        "sync-file",
        &["alpha"],
        &[
            ("a.py", "def a_old():\n    return 1\n"),
            ("b.py", "def b_old():\n    return 1\n"),
        ],
    );
    project.index(&[]);
    project.write("alpha/a.py", "def a_first():\n    return 1\n");
    project.write("alpha/b.py", "def b_changed():\n    return 1\n");

    let run = project.sync(&["--file", "alpha/a.py"]);
    assert_eq!(lines(&run.stdout), ["Reindexed a.py in repo alpha"]);
    assert_eq!(project.functions(), names(&["a_first", "b_old"]));

    project.write("alpha/a.py", "def a_second_time():\n    return 1\n");
    project.sync(&["--file", "alpha/a.py", "--repo", "alpha"]);
    assert_eq!(project.functions(), names(&["a_second_time", "b_old"]));

    let outside = project.fx.home.join("outside.py");
    std::fs::write(&outside, "def outside():\n    return 1\n").expect("write");
    let quiet = project.sync(&["--file", outside.to_str().expect("utf8")]);
    assert!(
        quiet.stdout.is_empty() && quiet.stderr.is_empty(),
        "{}",
        quiet.report()
    );

    for pair in [
        &["--diff-ref", "HEAD"][..],
        &["--no-decay"],
        &["--knowledge", "other"],
    ] {
        let args = ["sync", "--file", "alpha/b.py", "--db", &project.fx.db];
        let run = project.cairn(&[], &[&args[..], pair].concat());
        assert_eq!(run.code, Some(2), "{pair:?}: {}", run.report());
        assert!(
            run.stderr.contains("cannot be used with"),
            "{}",
            run.report()
        );
    }
    assert_eq!(project.functions(), names(&["a_second_time", "b_old"]));

    let knowledge = project.knowledge();
    project.sync(&[
        "--diff-ref",
        "HEAD",
        "--repo",
        "alpha",
        "--workspace",
        ".",
        "--knowledge",
        knowledge.to_str().expect("utf8"),
        "--no-decay",
    ]);
    assert_eq!(project.functions(), names(&["a_second_time", "b_changed"]));
}

const APP: &str = "def alpha_entry():\n    return helper()\n\n\ndef helper():\n    return 1\n";
const APP_CHANGED: &str = "def alpha_entry():\n    return added_later()\n\n\n\
    def added_later():\n    return helper()\n\n\ndef helper():\n    return 2\n";

/// An indexed store with a confirmed flow whose skill file is gone, aged memories and an entry
/// naming a function still to be added.
fn follow_up(tag: &str, index: &[&str]) -> (Project, PathBuf) {
    let project = Project::new(tag, &["alpha"], &[("app.py", APP)]);
    project.index(index);
    let skill = project.confirm_flow("Enter alpha", "alpha_entry");
    std::fs::remove_file(&skill).expect("remove the skill");
    let body = "Call `added_later` from the entry.";
    let args = ["memory", "record", "pattern", "Naming", "--body", body];
    project.ok(&[&args[..], &["--db", &project.fx.db]].concat());
    aged_memories(&project.knowledge());
    (project, skill)
}

/// The edit that `follow_up` waits for, committed.
fn edit_app(project: &Project) {
    project.write("alpha/app.py", APP_CHANGED);
    project.git("alpha", &["commit", "-q", "-am", "add a function"]);
}

#[test]
fn sync_does_the_follow_up_work_of_both_commands() {
    let forms = [
        &[][..],
        &["--repo", "alpha"],
        &["--diff-ref", "HEAD~1..HEAD"],
    ];
    for (number, form) in forms.into_iter().enumerate() {
        let (project, skill) = follow_up(&format!("sync-follow-{number}"), &["--with-closure"]);
        assert!(!project.closure_targets().contains("added_later"));
        assert!(!project.linked_names().contains("added_later"));
        edit_app(&project);

        let run = project.sync(form);
        assert_eq!(
            archived(&project.knowledge()),
            ["raw-eight", "tribal-91"],
            "{form:?}: {}",
            run.report()
        );
        assert!(skill.is_file(), "{form:?}: {}", run.report());
        assert!(
            project.closure_targets().contains("added_later"),
            "{form:?}"
        );
        assert!(project.linked_names().contains("added_later"), "{form:?}");
    }

    let (project, skill) = follow_up("sync-follow-unchanged", &[]);
    let run = project.sync(&[]);
    assert!(run.stdout.contains(NO_CHANGES), "{}", run.report());
    assert_eq!(archived(&project.knowledge()), ["raw-eight", "tribal-91"]);
    assert!(skill.is_file(), "{}", run.report());

    let (project, skill) = follow_up("sync-follow-no-decay", &[]);
    edit_app(&project);
    project.sync(&["--no-decay"]);
    assert!(archived(&project.knowledge()).is_empty());
    assert!(skill.is_file());
    assert!(project.closure_targets().is_empty(), "a closure appeared");

    let (project, skill) = follow_up("sync-follow-read-only", &[]);
    let args = ["sync", "--db", &project.fx.db];
    let run = project.cairn(&[("CAIRN_READ_ONLY", "1")], &args);
    assert!(run.ok(), "{}", run.report());
    assert!(!skill.exists(), "read-only mode rendered a skill");

    let (project, _) = follow_up("sync-follow-knowledge", &[]);
    let chosen = project.path("chosen-knowledge");
    aged_memories(&chosen);
    project.sync(&["--knowledge", chosen.to_str().expect("utf8")]);
    assert_eq!(archived(&chosen), ["raw-eight", "tribal-91"]);
    assert!(archived(&project.knowledge()).is_empty());

    let (project, _) = follow_up("sync-follow-unwritable", &[]);
    let archive = project.knowledge().join("memory").join("archived");
    std::fs::write(&archive, "in the way").expect("block the archive");
    let run = project.sync(&[]);
    assert!(
        run.stdout.contains("Memory decay failed (non-critical)"),
        "{}",
        run.report()
    );
}

#[test]
fn sync_file_does_only_the_follow_up_for_that_file() {
    let other = "def beta_entry():\n    return other_helper()\n\n\n\
        def other_helper():\n    return 1\n";
    let project = Project::new(
        "sync-file-follow",
        &["alpha"],
        &[("app.py", APP), ("b.py", other)],
    );
    project.index(&["--with-closure"]);
    let touched = project.confirm_flow("Enter alpha", "alpha_entry");
    let untouched = project.confirm_flow("Enter beta", "beta_entry");
    let read = |skill: &Path| std::fs::read_to_string(skill).expect("skill");
    let (touched_before, untouched_before) = (read(&touched), read(&untouched));
    let body = "Call `added_later` from the entry.";
    let args = ["memory", "record", "pattern", "Naming", "--body", body];
    project.ok(&[&args[..], &["--db", &project.fx.db]].concat());
    aged_memories(&project.knowledge());
    project.write("alpha/app.py", APP_CHANGED);
    project.write("alpha/b.py", &other.replace("return 1", "return 3"));

    let run = project.sync(&["--file", "alpha/app.py"]);
    assert!(
        archived(&project.knowledge()).is_empty(),
        "{}",
        run.report()
    );
    assert_ne!(read(&touched), touched_before, "{}", run.report());
    assert_eq!(read(&untouched), untouched_before, "{}", run.report());
    assert!(!project.closure_targets().contains("added_later"));
    assert!(project.linked_names().contains("added_later"));
}

/// One class per implementation and one call per line, past what an index holds as inferred links.
fn past_the_link_cap(tag: &str) -> Project {
    let classes: String = (0..500)
        .map(|i| format!("export class Repo{i} implements Store {{\n  save(): void {{}}\n}}\n"))
        .collect();
    let classes = format!("import {{ Store }} from './contracts';\n{classes}");
    let caller = format!(
        "import {{ Store }} from './contracts';\nexport function run(store: Store) {{\n{}}}\n",
        "  store.save();\n".repeat(401)
    );
    Project::new(
        tag,
        &["alpha"],
        &[
            ("contracts.ts", "export interface Store { save(): void; }\n"),
            ("repos.ts", &classes),
            ("caller.ts", &caller),
        ],
    )
}

/// The store of an older release, which holds no routes and no inferred links.
fn older_index(tag: &str) -> Project {
    let recorded = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../tests/fixtures/nestjs-baseline/older-index");
    let project = Project::new(tag, &[], &[]);
    for folder in ["scripts", "src"] {
        let target = project.path(folder);
        std::fs::create_dir(&target).expect("folder");
        for entry in std::fs::read_dir(recorded.join("project").join(folder)).expect("sources") {
            let entry = entry.expect("entry");
            std::fs::copy(entry.path(), target.join(entry.file_name())).expect("copy source");
        }
    }
    project.git(".", &["init", "-q"]);
    std::fs::copy(recorded.join("store.kg"), &project.fx.db).expect("copy index");
    project
}

#[test]
fn sync_prints_its_lines_in_order() {
    let project = Project::new(
        "sync-lines",
        &["alpha"],
        &[
            ("app.py", APP),
            ("gone.py", "def gone():\n    return 1\n"),
            ("cairn.json", r#"{"exclude": ["skipped/"]}"#),
        ],
    );
    project.index(&[]);
    let unchanged = project.sync(&[]);
    assert_eq!(lines(&unchanged.stdout), [NO_CHANGES]);
    assert!(unchanged.stderr.is_empty(), "{}", unchanged.report());

    let skill = project.confirm_flow("Enter alpha", "alpha_entry");
    std::fs::remove_file(skill).expect("remove the skill");
    remember(&project.knowledge(), "raw", "raw-old", 30);
    project.write("alpha/app.py", APP_CHANGED);
    std::fs::remove_file(project.path("alpha/gone.py")).expect("delete");
    let (code, text) = project.transcript(&[]);
    assert_eq!(code, Some(0), "{text}");
    assert_in_order(
        &text,
        &[
            "Syncing 2 files",
            "Synced: 1 reindexed, 1 deleted",
            "Flow skill cairn-flow-enter-alpha: rendered",
            "Memory decay: archived 1 stale raw memories, 0 stale tribal memories",
        ],
    );
    assert!(!text.contains("Updated:"), "{text}");

    let project = Project::new(
        "sync-lines-file",
        &["alpha"],
        &[
            ("app.py", APP),
            ("cairn.json", r#"{"exclude": ["skipped/"]}"#),
        ],
    );
    project.index(&[]);
    std::fs::create_dir(project.path("alpha/skipped")).expect("folder");
    project.write("alpha/skipped/no.py", "def no():\n    return 1\n");
    project.write("alpha/NOTES.md", "# notes\n");
    project.write("alpha/app.py", APP_CHANGED);
    for (file, expected) in [
        ("alpha/app.py", "Reindexed app.py in repo alpha"),
        (
            "alpha/skipped/no.py",
            "Skipped (excluded) skipped/no.py in repo alpha",
        ),
        (
            "alpha/NOTES.md",
            "no reindexable change for NOTES.md in repo alpha",
        ),
    ] {
        let run = project.sync(&["--file", file]);
        // `sync --file` prints the native separator.
        let stdout = run.stdout.replace('\\', "/");
        assert_eq!(lines(&stdout), [expected], "{}", run.report());
    }
    std::fs::remove_file(project.path("alpha/app.py")).expect("delete");
    let run = project.sync(&["--file", "alpha/app.py"]);
    assert_eq!(
        lines(&run.stdout),
        ["Removed app.py from repo alpha"],
        "{}",
        run.report()
    );

    let older = older_index("sync-lines-older");
    let note = "This index has no routes or inferred links.";
    for outcome in ["Synced: ", NO_CHANGES] {
        let (code, text) = older.transcript(&[]);
        assert_eq!(code, Some(0), "{text}");
        assert_in_order(&text, &[outcome, note]);
    }

    let cut = past_the_link_cap("sync-lines-cut");
    cut.index(&[]);
    cut.write("alpha/added.ts", "export function added() {}\n");
    let (code, text) = cut.transcript(&[]);
    assert_eq!(code, Some(0), "{text}");
    assert_in_order(
        &text,
        &[
            "Synced: 1 reindexed, 0 deleted",
            "Some inferred links are missing",
        ],
    );
}

#[cfg(unix)]
#[test]
fn sync_lists_at_most_five_of_the_files_it_cannot_read() {
    use std::os::unix::fs::PermissionsExt as _;

    let project = Project::new("sync-unreadable", &["alpha"], &[("app.py", APP)]);
    project.index(&[]);
    for number in 0..6 {
        let file = format!("alpha/locked{number}.py");
        project.write(&file, "def locked():\n    return 1\n");
        std::fs::set_permissions(project.path(&file), std::fs::Permissions::from_mode(0o000))
            .expect("lock the file");
    }
    let (code, text) = project.transcript(&[]);
    assert_eq!(code, Some(1), "{text}");
    assert_in_order(&text, &["Synced with 6 error(s): 0 reindexed, 0 deleted"]);
    assert_eq!(text.matches("Permission denied").count(), 5, "{text}");
    assert_in_order(&text, &["... and 1 more"]);
}

#[test]
fn sync_exit_codes_and_run_record() {
    let project = Project::new("sync-exit", &["alpha"], &[("app.py", APP)]);
    project.index(&[]);
    project.sync(&[]);
    project.sync(&["--file", "alpha/app.py"]);
    project.sync(&["--diff-ref", "HEAD"]);
    assert_eq!(project.runs("sync"), 0, "a run that re-indexed nothing");

    project.write("alpha/app.py", APP_CHANGED);
    project.sync(&[]);
    assert_eq!(project.runs("sync"), 1);
    project.write("alpha/app.py", APP);
    project.sync(&["--file", "alpha/app.py"]);
    assert_eq!(project.runs("sync"), 2);
    project.write("alpha/app.py", APP_CHANGED);
    project.git("alpha", &["commit", "-q", "-am", "add a function"]);
    project.sync(&["--diff-ref", "HEAD~1..HEAD"]);
    assert_eq!(project.runs("sync"), 3);
    project.sync(&[]);
    assert_eq!(project.runs("sync"), 3);
    assert_eq!(project.runs("incremental"), 0);
    let metrics = project.ok(&["metrics", "--builds", "--db", &project.fx.db]);
    assert_eq!(
        metrics.stdout.matches("│ sync ").count(),
        3,
        "{}",
        metrics.stdout
    );

    let bare = Project::new("sync-exit-bare", &[], &[]);
    for form in [&[][..], &["--diff-ref", "HEAD"]] {
        let args = ["sync", "--db", &bare.fx.db];
        let run = bare.cairn(&[], &[&args[..], form].concat());
        assert_eq!(run.code, Some(1), "{form:?}: {}", run.report());
        assert!(
            run.stderr.contains("no repositories discovered under "),
            "{form:?}: {}",
            run.report()
        );
    }
    assert!(
        !Path::new(&bare.fx.db).exists(),
        "a refused run made a store"
    );

    let forms = [
        &[][..],
        &["--diff-ref", "HEAD"],
        &["--file", "alpha/app.py"],
    ];
    let refused = |project: &Project, why: &str| {
        for form in forms {
            let args = ["sync", "--db", &project.fx.db];
            let run = project.cairn(&[], &[&args[..], form].concat());
            assert_eq!(run.code, Some(1), "{why} {form:?}: {}", run.report());
            assert!(run.stderr.contains(why), "{form:?}: {}", run.report());
        }
    };
    project.write("alpha/app.py", APP);
    let lock = cairn_store::swap::build_lock(Path::new(&project.fx.db)).expect("hold the lock");
    refused(&project, "Cannot acquire build lock");
    drop(lock);

    let broken = Project::new("sync-exit-broken", &["alpha"], &[("app.py", APP)]);
    broken.write("store.kg", "not a database, whatever its name says");
    refused(&broken, "open store");
}
