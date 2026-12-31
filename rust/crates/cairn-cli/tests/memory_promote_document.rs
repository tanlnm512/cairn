//! `memory promote` turns a memory into a knowledge document and loses nothing on the way.

mod common;

use std::collections::BTreeMap;
use std::path::Path;
use std::process::{Child, Stdio};
use std::time::{Duration, Instant};

use common::{DocFixture, Run, cairn_command};
use serde_json::Value;
use yaml_rust2::{Yaml, YamlLoader};

const TYPES: [&str; 4] = ["decision", "pattern", "mistake", "workaround"];

fn run(fx: &DocFixture, args: &[&str]) -> Run {
    let env = [("CAIRN_KNOWLEDGE", &fx.knowledge), ("CAIRN_DB", &fx.db)];
    common::run_cairn(&fx.home, Some(&fx.ws), &env, args, None)
}

fn ok(fx: &DocFixture, args: &[&str]) -> String {
    let done = run(fx, args);
    assert!(done.ok(), "{args:?}: {}", done.report());
    done.stdout
}

fn json(fx: &DocFixture, args: &[&str]) -> Value {
    let done = run(fx, args);
    serde_json::from_str(&done.stdout).unwrap_or_else(|e| panic!("{e}: {}", done.report()))
}

fn put(fx: &DocFixture, id: &str, text: &str) {
    fx.write_ws(&format!("knowledge/{id}.md"), text.as_bytes());
}

fn read(fx: &DocFixture, id: &str) -> String {
    std::fs::read_to_string(fx.page_file(id)).unwrap_or_else(|e| panic!("{id}: {e}"))
}

/// An entry that links to each of `targets`.
fn entry(fx: &DocFixture, id: &str, targets: &[&str]) {
    let links: String = targets
        .iter()
        .map(|to| format!("  - concept_id: {to}\n    relation: relates-to\n"))
        .collect();
    let front = if links.is_empty() {
        String::new()
    } else {
        format!("relates_to:\n{links}")
    };
    put(
        fx,
        id,
        &format!("---\ntype: Knowledge-spec\ntitle: {id}\n{front}---\nNote.\n"),
    );
}

/// A tribal memory as a user's folder holds it; `fields` are further frontmatter lines.
fn memory(fx: &DocFixture, id: &str, mtype: &str, title: &str, fields: &str, body: &str) {
    put(
        fx,
        id,
        &format!(
            "---\ntype: Tribal-{mtype}\ntitle: '{title}'\nmemory_type: {mtype}\n\
             memory_tier: tribal\nmemory_status: tribal\nmemory_score: 0.7\n\
             promotion_history:\n  - date: '2026-01-01T00:00:00Z'\n    action: captured\n    \
             score: 0.7\n{fields}---\n\n{body}\n"
        ),
    );
}

/// The frontmatter and body of an entry.
fn parts(fx: &DocFixture, id: &str) -> (Yaml, String) {
    let text = read(fx, id);
    let (front, body) = text
        .strip_prefix("---\n")
        .and_then(|rest| rest.split_once("\n---\n"))
        .unwrap_or_else(|| panic!("{id}: {text}"));
    let front = YamlLoader::load_from_str(front)
        .expect("frontmatter")
        .remove(0);
    (front, body.trim().to_string())
}

fn strings(value: &Yaml) -> Vec<&str> {
    let items = value.as_vec().expect("list");
    items.iter().map(|v| v.as_str().expect("text")).collect()
}

/// Every file under `root` that a command keeps; the log and the lock are not content.
fn files(root: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut found = BTreeMap::new();
    let mut folders = vec![root.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for item in std::fs::read_dir(&folder).expect("folder").flatten() {
            let path = item.path();
            if path.is_dir() {
                folders.push(path);
            } else if !["log.md", ".okf.lock"]
                .iter()
                .any(|n| item.file_name() == *n)
            {
                let name = path.strip_prefix(root).expect("under root");
                let name = name.to_string_lossy().replace('\\', "/");
                found.insert(name, std::fs::read(&path).expect("file"));
            }
        }
    }
    found
}

fn holding(files: &BTreeMap<String, Vec<u8>>, text: &str) -> Vec<String> {
    let holds = |bytes: &[u8]| String::from_utf8_lossy(bytes).contains(text);
    files
        .iter()
        .filter(|(name, bytes)| name.contains(text) || holds(bytes))
        .map(|(name, _)| name.clone())
        .collect()
}

fn promoted_id(done: &Run) -> String {
    assert!(done.ok(), "{}", done.report());
    let id = done.stdout.trim_end().strip_prefix("Promoted to ");
    let id = id.unwrap_or_else(|| panic!("{}", done.report()));
    assert!(id.starts_with("knowledge/decision/"), "{}", done.report());
    id.to_string()
}

fn found(fx: &DocFixture, query: &str, scope: &str) -> String {
    let args = [
        "search", query, "--scope", scope, "--mode", "keyword", "--json",
    ];
    json(fx, &args)["hits"].to_string()
}

#[test]
fn promote_stores_a_knowledge_document_that_keeps_links_and_is_found() {
    let fx = DocFixture::new("promote-document");
    let old = |mtype: &str| format!("memory/tribal/{mtype}-rule-1a2b3c");
    let replaced = "memory/archived/former-rule-1a2b3c";
    for mtype in TYPES {
        let [out, linking, asked, refused] =
            ["out", "in", "asked", "refused"].map(|role| format!("knowledge/spec/{role}-{mtype}"));
        let history = if mtype == "pattern" {
            format!("memory_supersedes:\n  - {replaced}\n")
        } else {
            String::new()
        };
        let fields = format!(
            "description: Why {mtype}\nresource: shop/orders.py\ntags:\n- money\n\
             relates_to:\n  - concept_id: {out}\n    relation: relates-to\n{history}"
        );
        let title = format!("The {mtype} rule");
        let body = format!("Settle refunds by {mtype}word.");
        memory(&fx, &old(mtype), mtype, &title, &fields, &body);
        entry(&fx, &out, &[]);
        entry(&fx, &linking, &[&old(mtype)]);
        entry(&fx, &asked, &[]);
        entry(&fx, &refused, &[]);
    }
    let former = format!("memory_superseded_by: {}\n", old("pattern"));
    memory(&fx, replaced, "pattern", "Former rule", &former, "Gone.");
    ok(
        &fx,
        &[
            "knowledge",
            "add",
            "--type",
            "decision",
            "--title",
            "The decision rule",
        ]
        .iter()
        .chain(&["--body", "An older decision."])
        .copied()
        .collect::<Vec<_>>(),
    );
    let taken = "knowledge/decision/the-decision-rule";
    let taken_text = read(&fx, taken);
    ok(&fx, &["knowledge", "rebuild"]);

    let answers: String = TYPES
        .iter()
        .flat_map(|mtype| {
            let memory = old(mtype);
            ["asked", "refused"].map(|role| {
                format!("knowledge/spec/{role}-{mtype} relates-to {memory} same rule\n")
            })
        })
        .collect();
    let answers = fx.write_ws("answers.txt", answers.as_bytes());
    let from = answers.to_str().expect("utf8");
    ok(&fx, &["knowledge", "suggest", "--from", from]);
    let waiting = json(&fx, &["knowledge", "review", "--json"]);
    let refused: Vec<&str> = waiting
        .as_array()
        .expect("suggestions")
        .iter()
        .filter(|row| {
            row["from"]
                .as_str()
                .is_some_and(|f| f.contains("/refused-"))
        })
        .map(|row| row["id"].as_str().expect("id"))
        .collect();
    assert_eq!(refused.len(), TYPES.len(), "{waiting}");
    ok(&fx, &["knowledge", "review", "--drop", &refused.join(",")]);

    for mtype in TYPES {
        let memory_id = old(mtype);
        let id = promoted_id(&run(&fx, &["memory", "promote", &memory_id]));
        if mtype == "decision" {
            assert!(id.starts_with(&format!("{taken}-")), "{id}");
            assert_eq!(read(&fx, taken), taken_text);
        } else {
            assert_eq!(id, format!("knowledge/decision/the-{mtype}-rule"));
        }

        let (front, body) = parts(&fx, &id);
        let text = |key: &str| front[key].as_str().unwrap_or_default().to_string();
        assert_eq!(text("type"), "Knowledge-decision");
        assert_eq!(text("title"), format!("The {mtype} rule"));
        assert_eq!(text("description"), format!("Why {mtype}"));
        assert_eq!(text("resource"), "shop/orders.py");
        assert_eq!(body, format!("Settle refunds by {mtype}word."));
        assert_eq!(strings(&front["tags"]), ["money", mtype]);
        assert_eq!(text("tier"), "asserted");
        assert_eq!(text("doc_status"), "active");
        for key in [
            "memory_tier",
            "memory_status",
            "memory_type",
            "memory_score",
        ] {
            assert!(front[key].is_badvalue(), "{key}");
        }
        let history: Vec<&str> = front["promotion_history"]
            .as_vec()
            .expect("history")
            .iter()
            .map(|row| row["action"].as_str().expect("action"))
            .collect();
        assert_eq!(history, ["captured", "force_promote"]);

        assert!(!fx.page_file(&memory_id).exists());
        let kept = files(&fx.knowledge_path());
        assert_eq!(holding(&kept, &memory_id), Vec::<String>::new());
        let related = ok(&fx, &["knowledge", "related", &id]);
        for role in ["out", "in"] {
            let other = format!("knowledge/spec/{role}-{mtype}");
            assert!(related.contains(&other), "{related}");
            let back = ok(&fx, &["knowledge", "related", &other]);
            assert!(back.contains(&id) && !back.contains(&memory_id), "{back}");
        }
        let waiting = json(&fx, &["knowledge", "review", "--json"]).to_string();
        assert!(
            waiting.contains(&id) && !waiting.contains(&memory_id),
            "{waiting}"
        );
        let asked = format!("knowledge/spec/asked-{mtype}");
        let dropped = format!("knowledge/spec/refused-{mtype}");
        let review_list = kept
            .iter()
            .filter(|(name, _)| !name.ends_with(".md"))
            .map(|(_, bytes)| String::from_utf8_lossy(bytes).into_owned())
            .collect::<String>();
        for named in [&id, &asked, &dropped] {
            assert!(review_list.contains(named.as_str()), "{review_list}");
        }

        let listed = ok(&fx, &["memory", "list"]);
        assert!(!listed.contains(&format!("The {mtype} rule")), "{listed}");
        let listed = json(&fx, &["knowledge", "list", "--json"]).to_string();
        assert!(listed.contains(&id), "{listed}");
        let word = format!("{mtype}word");
        for scope in ["all", "docs"] {
            let hits = found(&fx, &word, scope);
            assert!(hits.contains(&id), "{scope}: {hits}");
        }
        let hits = found(&fx, &word, "memory");
        assert!(!hits.contains(&id), "{hits}");

        let forget = run(&fx, &["memory", "forget", &id]);
        assert!(
            !forget.ok() && fx.page_file(&id).exists(),
            "{}",
            forget.report()
        );
        ok(&fx, &["knowledge", "remove", &id]);
        assert!(!fx.page_file(&id).exists());
    }
    let (former, _) = parts(&fx, replaced);
    let successor = former["memory_superseded_by"].as_str().expect("successor");
    assert_eq!(successor, "knowledge/decision/the-pattern-rule");
}

#[test]
fn a_promoted_flow_keeps_its_data_and_code_links() {
    let password = ["hunter2", "horse"].concat();
    // Redaction reads the end of this file name as a key.
    let file = "shop/task-assignment-confirmation-panel.py";
    let fx = DocFixture::new("promote-flow");
    fx.write_ws(file, b"def confirm_assignment(task):\n    return task\n");
    std::fs::create_dir_all(fx.ws.join(".git")).expect("repository marker");
    let id = "memory/tribal/path-assign-1a2b3c";
    let fields = format!(
        "resource: {file}\ntags:\n- path\nmemory_is_latest: false\nvalid_until: '2026-02-01T00:00:00Z'\n\
         memory_stance: preferred\nsession_origin: path-cache\npath_tool: story\n\
         path_intent: Assign a task\npath_terms:\n  assign: 3.0\n  {password}: 0.5\n\
         path_steps:\n- symbol: confirm_assignment\n  qualified: confirm_assignment\n  \
         file: {file}\n  line: 1\n  detail: 'password=\"{password}\"'\n\
         path_confirmations: 3\npath_story: 'Assign a task with password=\"{password}\"'\n\
         path_criteria:\n- id: AC1\n  status: found\n"
    );
    memory(&fx, id, "path", "Path: Assign a task", &fields, "Accepted.");
    let workspace = fx.ws.to_str().expect("utf8 workspace");
    ok(&fx, &["index", "--workspace", workspace]);
    let linked = ok(&fx, &["knowledge", "related", id, "--json"]);
    assert!(linked.contains("confirm_assignment"), "{linked}");
    let (before, _) = parts(&fx, id);

    let promoted = promoted_id(&run(&fx, &["memory", "promote", id]));

    let (after, _) = parts(&fx, &promoted);
    assert_eq!(after["resource"].as_str(), Some(file));
    for key in [
        "memory_is_latest",
        "valid_until",
        "memory_stance",
        "session_origin",
        "path_tool",
        "path_intent",
        "path_confirmations",
        "path_criteria",
    ] {
        assert!(!before[key].is_badvalue(), "{key}");
        assert_eq!(after[key], before[key], "{key}");
    }
    let step = &after["path_steps"][0];
    assert_eq!(step["file"].as_str(), Some(file));
    assert_eq!(step["symbol"].as_str(), Some("confirm_assignment"));
    assert_eq!(step["detail"].as_str(), Some("[REDACTED_SECRET]"));
    assert_eq!(
        after["path_story"].as_str(),
        Some("Assign a task with [REDACTED_SECRET]")
    );
    let kept = files(&fx.knowledge_path());
    assert_eq!(holding(&kept, &password), Vec::<String>::new());
    assert_eq!(
        ok(&fx, &["knowledge", "related", &promoted, "--json"]),
        linked
    );
    let impact = run(&fx, &["impact", "confirm_assignment"]).stdout;
    assert!(
        !impact.contains("Knowledge"),
        "a replaced entry is not current: {impact}"
    );
}

/// A memory with a link in each direction, in a folder that has a built store.
fn linked_memory(tag: &str, body: &str, linking: usize) -> (DocFixture, &'static str) {
    let fx = DocFixture::new(tag);
    let id = "memory/tribal/kept-rule-1a2b3c";
    let fields = "tags:\n- money\nrelates_to:\n  - concept_id: knowledge/spec/out\n    \
                  relation: relates-to\n";
    memory(&fx, id, "decision", "Kept rule", fields, body);
    entry(&fx, "knowledge/spec/out", &[]);
    for n in 0..linking {
        entry(&fx, &format!("knowledge/spec/in-{n}"), &[id]);
    }
    ok(&fx, &["knowledge", "rebuild"]);
    (fx, id)
}

fn copy_folder(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("folder");
    for item in std::fs::read_dir(from).expect("folder").flatten() {
        let target = to.join(item.file_name());
        if item.path().is_dir() {
            copy_folder(&item.path(), &target);
        } else {
            std::fs::copy(item.path(), target).expect("copy");
        }
    }
}

fn start(fx: &DocFixture, id: &str) -> Child {
    let args = [
        "memory",
        "promote",
        id,
        "--db",
        &fx.db,
        "--knowledge",
        &fx.knowledge,
    ];
    let env: [(&str, &str); 0] = [];
    let mut command = cairn_command(&fx.home, Some(&fx.ws), &env, &args);
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    command.spawn().expect("start promote")
}

fn finish(child: Child) -> Run {
    let out = child.wait_with_output().expect("promote");
    Run {
        code: out.status.code(),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

/// The documents under `knowledge/decision/` that hold `body`, the title and the tags.
fn complete_documents(fx: &DocFixture, title: &str, body: &str) -> Vec<String> {
    files(&fx.knowledge_path())
        .into_keys()
        .filter(|name| name.starts_with("knowledge/decision/") && name.ends_with(".md"))
        .map(|name| name.trim_end_matches(".md").to_string())
        .filter(|id| {
            let (front, stored) = parts(fx, id);
            stored == body
                && front["title"].as_str() == Some(title)
                && strings(&front["tags"]) == ["money", "decision"]
        })
        .collect()
}

fn a_failed_write_leaves_the_memory_and_its_links() {
    let (fx, id) = linked_memory("promote-blocked", "Keep this.", 2);
    fx.write_ws("knowledge/knowledge/decision", b"not a folder");
    let before = files(&fx.knowledge_path());

    let done = run(&fx, &["memory", "promote", id]);

    assert!(
        !done.ok() && !done.stderr.trim().is_empty(),
        "{}",
        done.report()
    );
    assert_eq!(files(&fx.knowledge_path()), before);
}

fn a_killed_promote_keeps_all_of_the_text() {
    let body = "Refunds settle overnight.\n".repeat(8000);
    let body = body.trim();
    let (template, id) = linked_memory("promote-killed", body, 60);
    let original = read(&template, id);
    let fresh = || {
        let fx = DocFixture::new("promote-killed-copy");
        copy_folder(&template.ws, &fx.ws);
        fx
    };
    let whole = fresh();
    let started = Instant::now();
    promoted_id(&finish(start(&whole, id)));
    let normal = started.elapsed();

    for moment in 0..36u32 {
        let fx = fresh();
        let mut child = start(&fx, id);
        std::thread::sleep(normal * moment / 30);
        child.kill().expect("kill");
        child.wait().expect("wait");

        let memory_is_whole =
            std::fs::read_to_string(fx.page_file(id)).is_ok_and(|text| text == original);
        assert!(
            memory_is_whole || !complete_documents(&fx, "Kept rule", body).is_empty(),
            "killed after {:?} of {normal:?}",
            Duration::from_nanos((normal.as_nanos() as u64) * u64::from(moment) / 30)
        );
    }
}

fn simultaneous_promotes_overwrite_nothing() {
    let fx = DocFixture::new("promote-together");
    let [first, second] = ["memory/tribal/same-1a2b3c", "memory/tribal/same-4d5e6f"];
    for (id, body) in [(first, "The first text."), (second, "The second text.")] {
        memory(&fx, id, "decision", "Same title", "tags:\n- money\n", body);
    }
    let twice = "memory/tribal/twice-1a2b3c";
    memory(
        &fx,
        twice,
        "decision",
        "Twice",
        "tags:\n- money\n",
        "Only once.",
    );
    ok(&fx, &["knowledge", "rebuild"]);

    let both = [start(&fx, first), start(&fx, second)].map(finish);
    let ids = both.map(|done| promoted_id(&done));
    assert_ne!(ids[0], ids[1]);
    assert_eq!(parts(&fx, &ids[0]).1, "The first text.");
    assert_eq!(parts(&fx, &ids[1]).1, "The second text.");

    let both = [start(&fx, twice), start(&fx, twice)].map(finish);
    let done = both.iter().filter(|run| run.ok()).count();
    assert_eq!(done, 1, "{} / {}", both[0].report(), both[1].report());
    assert_eq!(complete_documents(&fx, "Twice", "Only once.").len(), 1);
}

fn secrets_are_redacted_as_added_knowledge_is() {
    let github = format!("ghp_{}", "a1B2".repeat(9));
    let password = ["hunter2", "horse"].concat();
    let api = format!("sk-{}", "Zz9".repeat(8));
    let title = format!("Rotate {github} weekly");
    let body = format!("password=\"{password}\"\n<private>{password}</private>");
    let description = format!("password=\"{password}\" for staging");
    let resource = format!("https://bot:{password}@example.test/rules");

    let fx = DocFixture::new("promote-secrets");
    let id = "memory/tribal/rotation-1a2b3c";
    let fields =
        format!("description: '{description}'\nresource: {resource}\ntags:\n- money\n- {api}\n");
    memory(&fx, id, "decision", &title, &fields, &body);
    ok(&fx, &["knowledge", "rebuild"]);

    let promoted = promoted_id(&run(&fx, &["memory", "promote", id]));
    let added = ok(
        &fx,
        &[
            "knowledge",
            "add",
            "--type",
            "spec",
            "--title",
            &title,
            "--body",
            &body,
            "--tags",
            &format!("money,{api}"),
            "--description",
            &description,
            "--resource",
            &resource,
        ],
    );
    let added_id = files(&fx.knowledge_path())
        .into_keys()
        .find(|name| name.starts_with("knowledge/spec/"))
        .unwrap_or_else(|| panic!("{added}"));
    let (added, added_body) = parts(&fx, added_id.trim_end_matches(".md"));
    let (stored, stored_body) = parts(&fx, &promoted);

    let secrets = [github.as_str(), password.as_str(), api.as_str()];
    let kept = files(&fx.knowledge_path());
    for secret in secrets {
        assert_eq!(holding(&kept, secret), Vec::<String>::new());
        let in_a_name = secret.to_ascii_lowercase().replace('_', "-");
        assert!(!promoted.contains(&in_a_name), "{promoted}");
    }
    assert!(added_body.contains("[REDACTED"), "{added_body}");
    assert_eq!(stored_body, added_body);
    for key in ["title", "description", "resource"] {
        let value = added[key].as_str().expect(key);
        assert!(value.contains("REDACTED"), "{key}: {value}");
        assert_eq!(stored[key].as_str(), Some(value), "{key}");
    }
    let mut tags = strings(&added["tags"]);
    tags.push("decision");
    assert_eq!(strings(&stored["tags"]), tags);
}

#[test]
fn old_promoted_memory_is_not_found_and_can_be_forgotten() {
    let recorded = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/removals");
    let fx = DocFixture::new("old-promoted");
    copy_folder(&recorded.join("project"), &fx.ws.join("repo"));
    std::fs::create_dir_all(fx.ws.join("repo/.git")).expect("repository marker");
    let id = "compass/promoted-promotion-recorded-here-59ff53";
    let old = std::fs::read_to_string(recorded.join(format!("bundle/{id}.md")));
    put(&fx, id, &old.expect("recorded entry"));
    let title = "Promotion recorded here";
    let memory_control = "memory/tribal/control-1a2b3c";
    memory(&fx, memory_control, "decision", title, "", title);
    let document_control = "knowledge/spec/control";
    put(
        &fx,
        document_control,
        &format!("---\ntype: Knowledge-spec\ntitle: {title}\n---\n{title}.\n"),
    );
    let workspace = fx.ws.to_str().expect("utf8 workspace");
    ok(&fx, &["index", "--workspace", workspace]);
    ok(&fx, &["knowledge", "rebuild"]);

    let impact = ok(&fx, &["impact", "refund_card"]);
    let knowledge = impact.split_once("Knowledge (");
    assert!(
        knowledge.is_some_and(|(_, part)| part.contains(id)),
        "{impact}"
    );
    for (scope, control) in [
        ("all", memory_control),
        ("docs", document_control),
        ("memory", memory_control),
    ] {
        let hits = ok(&fx, &["search", title, "--scope", scope]);
        assert!(hits.contains(control), "{scope}: {hits}");
        assert!(!hits.contains(id), "{scope}: {hits}");
    }
    assert!(fx.page_file(id).is_file(), "{id}");
    ok(&fx, &["memory", "forget", id]);
    assert!(!fx.page_file(id).exists(), "{id}");
}

#[test]
fn failed_or_stopped_promote_loses_nothing_and_secrets_are_redacted() {
    a_failed_write_leaves_the_memory_and_its_links();
    a_killed_promote_keeps_all_of_the_text();
    simultaneous_promotes_overwrite_nothing();
    secrets_are_redacted_as_added_knowledge_is();
}
