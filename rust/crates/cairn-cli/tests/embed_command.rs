//! `cairn embed`: the vectors of documents, knowledge and memories.

mod common;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use common::{FakeServer, Fixture, Run, borrowed, no_backend_env, run_cairn};
use rusqlite::Connection;

type Env<'a> = [(&'a str, &'a str)];

/// Passages, knowledge documents and memories of the shared split-search fixture.
const TEXTS: [usize; 3] = [7, 10, 11];
const CORPORA: [&str; 3] = ["documents", "knowledge", "memories"];
const TABLES: [&str; 3] = [
    "document_embeddings",
    "knowledge_embeddings",
    "memory_embeddings",
];

struct Project {
    fx: Fixture,
    docs: PathBuf,
    knowledge: PathBuf,
}

impl Project {
    /// An indexed one-file repository with an empty knowledge folder at `knowledge`,
    /// relative to the workspace.
    fn new(tag: &str, knowledge: &str) -> Project {
        let fx = Fixture::new(tag);
        let project = Project {
            docs: fx.ws.join("docs"),
            knowledge: fx.ws.join(knowledge),
            fx,
        };
        let ws = text(&project.fx.ws);
        project.ok(&[], &["index", "--workspace", &ws, "--db", &project.fx.db]);
        project
    }

    /// The shared fixture's documents (imported without vectors), knowledge and memories.
    fn with_texts(tag: &str) -> Project {
        let project = Project::new(tag, ".knowledge");
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/split-search");
        copy_dir(&fixture.join("docs"), &project.docs);
        for folder in ["knowledge", "memory"] {
            copy_dir(
                &fixture.join("bundle").join(folder),
                &project.knowledge.join(folder),
            );
        }
        project.import(&no_backend_env());
        project
    }

    fn write(&self, rel: &str, body: &str) {
        let path = self.fx.ws.join(rel);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("dir");
        std::fs::write(path, body).expect("write");
    }

    fn run(&self, env: &Env, args: &[&str]) -> Run {
        let mut all = vec![("COLUMNS", "1000")];
        all.extend_from_slice(env);
        run_cairn(&self.fx.home, Some(&self.fx.ws), &all, args, None)
    }

    fn ok(&self, env: &Env, args: &[&str]) -> Run {
        let run = self.run(env, args);
        assert!(run.ok(), "{args:?}: {}", run.report());
        run
    }

    fn import(&self, env: &Env) {
        let (docs, knowledge) = (text(&self.docs), text(&self.knowledge));
        let args = ["knowledge", "import", &docs, "--db", &self.fx.db];
        self.ok(env, &[&args[..], &["--knowledge", &knowledge]].concat());
    }

    fn embed(&self, env: &Env, options: &[&str]) -> Run {
        self.run(env, &[&["embed", "--db", &self.fx.db], options].concat())
    }

    fn conn(&self) -> Connection {
        Connection::open(&self.fx.db).expect("open store")
    }

    /// Every stored row of the three knowledge-side tables, in a fixed order.
    fn vectors(&self) -> [Vec<String>; 3] {
        let conn = self.conn();
        [
            "doc_id, passage_index, model, dim, split_ver, hex(vec)",
            "doc_id, chunk_index, model, dim, chunk, hex(vec)",
            "doc_id, chunk_index, model, dim, chunk, hex(vec)",
        ]
        .iter()
        .zip(TABLES)
        .map(|(columns, table)| {
            let row = columns.replace(", ", " || '|' || ");
            let sql = format!("SELECT {row} FROM {table} ORDER BY 1");
            let mut stmt = conn.prepare(&sql).expect("prepare");
            let rows = stmt.query_map([], |r| r.get(0)).expect("query");
            rows.map(|r| r.expect("row")).collect()
        })
        .collect::<Vec<_>>()
        .try_into()
        .expect("three tables")
    }

    fn vector_counts(&self) -> [usize; 3] {
        self.vectors().map(|rows| rows.len())
    }

    fn code_vectors(&self) -> i64 {
        let sql = "SELECT (SELECT COUNT(*) FROM embeddings) + (SELECT COUNT(*) FROM embeddings_mv)";
        self.conn().query_row(sql, [], |r| r.get(0)).expect("count")
    }
}

fn text(path: &Path) -> String {
    path.to_str().expect("utf8 path").to_string()
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("dir");
    for entry in std::fs::read_dir(from).expect("read dir") {
        let entry = entry.expect("entry");
        let target = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).expect("copy");
        }
    }
}

/// `[embedded, up to date, failed]` of each corpus in a successful run.
fn counts(run: &Run) -> [[usize; 3]; 3] {
    assert!(run.ok(), "{}", run.report());
    CORPORA.map(|corpus| {
        let row = run
            .stdout
            .lines()
            .map(|line| line.trim_matches(['│', ' ']))
            .find_map(|line| line.strip_prefix(corpus))
            .unwrap_or_else(|| panic!("no {corpus} line: {}", run.report()));
        let numbers: Vec<usize> = row
            .split_whitespace()
            .filter_map(|word| word.parse().ok())
            .collect();
        numbers.try_into().expect("three counts")
    })
}

/// The summary row labelled `label` with its continuation rows; empty when there is none.
fn summary_row(run: &Run, label: &str) -> Vec<String> {
    let mut rows = run.stdout.lines().filter(|line| line.starts_with('│'));
    let value = |line: &str| line.trim_matches(['│', ' ']).to_string();
    let Some(first) = rows.find(|line| value(line).starts_with(label)) else {
        return Vec::new();
    };
    let mut row = vec![value(first)[label.len()..].trim_start().to_string()];
    let continued = rows.take_while(|line| line.starts_with("│    "));
    row.extend(continued.map(value));
    row
}

fn assert_boxed(run: &Run) {
    let widths = run
        .stdout
        .lines()
        .filter(|line| line.starts_with(['╭', '│', '╰']));
    for line in widths {
        assert_eq!(line.chars().count(), 80, "{line}");
    }
}

#[test]
fn embed_equals_the_three_separate_commands() {
    let one = Project::with_texts("embed-one");
    let three = Project::with_texts("embed-three");
    std::fs::remove_dir_all(&one.docs).expect("delete originals");
    assert_eq!(one.vector_counts(), [0, 0, 0]);

    let first = one.embed(&[], &[]);
    assert_eq!(counts(&first), TEXTS.map(|n| [n, 0, 0]));
    assert_eq!(summary_row(&first, "removed"), [""; 0]);
    for corpus in CORPORA {
        let progress = format!("Embedding {corpus}  [");
        assert!(first.stdout.contains(&progress), "{}", first.report());
    }
    assert_boxed(&first);

    let db = &three.fx.db;
    let knowledge = text(&three.knowledge);
    three.import(&[]);
    three.ok(
        &[("CAIRN_KNOWLEDGE", &knowledge)],
        &["knowledge", "embed", "--db", db],
    );
    three.ok(
        &[],
        &["memory", "embed", "--db", db, "--knowledge", &knowledge],
    );

    let vectors = one.vectors();
    assert_eq!(vectors, three.vectors());
    assert!(
        vectors
            .iter()
            .flatten()
            .all(|row| row.contains("|hash-256-v1|"))
    );
    assert_eq!(one.code_vectors(), 0);

    let second = one.embed(&[], &[]);
    assert_eq!(counts(&second), TEXTS.map(|n| [0, n, 0]));
    assert_eq!(one.vectors(), vectors);
}

fn knowledge_doc(title: &str, body: &str) -> String {
    format!("---\ntype: spec\ntitle: {title}\n---\n{body}\n")
}

fn memory(title: &str, body: &str) -> String {
    format!(
        "---\ntype: tribal-decision\ntitle: {title}\nmemory_tier: tribal\n\
         memory_type: decision\n---\n{body}\n"
    )
}

fn holds(vectors: &[Vec<String>; 3], name: &str) -> [usize; 3] {
    let needle = format!("/{name}|");
    std::array::from_fn(|i| vectors[i].iter().filter(|r| r.contains(&needle)).count())
}

#[test]
fn embed_refreshes_changed_texts_and_reaps_orphans() {
    let project = Project::new("embed-refresh", "../elsewhere/kb");
    let kb = "../elsewhere/kb";
    for name in ["changed", "deleted", "kept"] {
        project.write(
            &format!("docs/{name}.md"),
            &format!("The {name} passage.\n"),
        );
        let doc = knowledge_doc(name, "A rule.");
        project.write(&format!("{kb}/knowledge/{name}.md"), &doc);
        let note = memory(name, "A decision.");
        project.write(&format!("{kb}/memory/tribal/{name}.md"), &note);
    }
    project.import(&no_backend_env());
    let folder = text(&project.knowledge);
    let options = ["--knowledge", folder.as_str()];
    assert_eq!(counts(&project.embed(&[], &options)), [[3, 0, 0]; 3]);
    let before = project.vectors();

    project.write("docs/changed.md", "The passage, rewritten.\n");
    project.import(&no_backend_env());
    let doc = knowledge_doc("changed", "Another rule.");
    project.write(&format!("{kb}/knowledge/changed.md"), &doc);
    let note = memory("changed", "Another decision.");
    project.write(&format!("{kb}/memory/tribal/changed.md"), &note);
    for gone in [
        "wiki/documents/deleted.md",
        "knowledge/deleted.md",
        "memory/tribal/deleted.md",
    ] {
        std::fs::remove_file(project.knowledge.join(gone)).expect("delete");
    }

    let kept = project.embed(&[], &[&options[..], &["--no-reap"]].concat());
    assert_eq!(counts(&kept), [[1, 1, 0]; 3]);
    assert_eq!(summary_row(&kept, "removed"), [""; 0]);
    let refreshed = project.vectors();
    assert_eq!(holds(&refreshed, "deleted"), [1, 1, 1]);
    for (old, new) in before.iter().zip(&refreshed) {
        let rewritten = new.iter().filter(|row| !old.contains(row)).count();
        assert_eq!(rewritten, 1, "{old:?} {new:?}");
    }

    let reaped = project.embed(&[], &options);
    assert_eq!(counts(&reaped), [[0, 2, 0]; 3]);
    assert_eq!(
        summary_row(&reaped, "removed"),
        [
            "1 vector of deleted documents,",
            "1 of deleted knowledge,",
            "1 of deleted memories"
        ]
    );
    assert_boxed(&reaped);
    let reaped = project.vectors();
    assert_eq!(holds(&reaped, "deleted"), [0, 0, 0]);
    assert_eq!(reaped.clone().map(|rows| rows.len()), [2, 2, 2]);

    let misnamed = project.ok(
        &[],
        &["embed", "--db", &project.fx.db, "--knowledge", "no-kb"],
    );
    assert!(misnamed.stdout.contains("Nothing to embed"));
    let kept = "Kept the vectors of documents and knowledge and memories: there is no folder no-kb";
    assert!(misnamed.stdout.contains(kept), "{}", misnamed.report());
    assert_eq!(project.vectors(), reaped);

    let server = FakeServer::spawn();
    let env = server.env();
    let other_model = project.embed(&borrowed(&env), &options);
    assert_eq!(counts(&other_model), [[2, 0, 0]; 3]);
    assert_eq!(server.recorded().len(), 6);

    // The folder beside the store, which is only guessed here, holds nothing but a memory.
    let before = project.vectors();
    project.write(".knowledge/memory/tribal/other.md", &memory("other", "x"));
    let guessed = project.embed(&borrowed(&env), &[]);
    let kept = "Kept the vectors of documents and knowledge: no files for them";
    assert!(guessed.stdout.contains(kept), "{}", guessed.report());
    assert_eq!(project.vectors()[..2], before[..2]);

    // In the named folder the files were deleted; the count is told although the backend is gone.
    std::fs::remove_dir_all(project.knowledge.join("knowledge")).expect("empty");
    let named = project.embed(&no_backend_env(), &options);
    assert_eq!(named.code, Some(1), "{}", named.report());
    let removed = format!("Removed {} vectors of deleted knowledge", before[1].len());
    assert!(named.combined().contains(&removed), "{}", named.report());
    assert_eq!(project.vector_counts()[1], 0);

    let suggested = guessed
        .stdout
        .lines()
        .find_map(|line| line.split_once("remove the vectors with: cairn embed "))
        .expect("a command")
        .1;
    let args: Vec<&str> = suggested
        .split('"')
        .map(str::trim)
        .filter(|arg| !arg.is_empty())
        .collect();
    project.ok(&borrowed(&env), &[&["embed"][..], &args].concat());
    assert_eq!(project.vector_counts(), [0, 0, 1]);
}

#[test]
fn embed_never_stores_the_vector_of_a_page_that_changed_meanwhile() {
    let project = Project::new("embed-racing", ".knowledge");
    project.write("docs/page.md", "The old passage.\n");
    project.import(&no_backend_env());

    let ws = project.fx.ws.clone();
    let home = project.fx.home.clone();
    let db = project.fx.db.clone();
    let (docs, knowledge) = (text(&project.docs), text(&project.knowledge));
    // The server answers only after another process has imported a new text.
    let server = FakeServer::with_responder(move |_| {
        std::fs::write(Path::new(&docs).join("page.md"), "The new passage.\n").expect("write");
        let args = [
            "knowledge",
            "import",
            &docs,
            "--db",
            &db,
            "--knowledge",
            &knowledge,
        ];
        let import = run_cairn(&home, Some(&ws), &[("COLUMNS", "1000")], &args, None);
        assert!(import.ok(), "{}", import.report());
        vec![1.0, 0.0]
    });
    let run = project.embed(&borrowed(&server.env()), &[]);

    assert_eq!(counts(&run)[0], [0, 0, 0]);
    assert_eq!(
        summary_row(&run, "changed"),
        ["1 passage changed during the run, left for the next run"]
    );
    assert_eq!(server.recorded(), ["The old passage."]);
    let stored = project.vectors();
    assert_eq!(stored[0].len(), 1);
    assert!(stored[0][0].contains("|hash-256-v1|"), "{:?}", stored[0]);

    let bundle = cairn_query::tools_km::Bundle::new(&project.knowledge);
    let held = bundle.lock().expect("lock");
    let locked = project.embed(&borrowed(&FakeServer::spawn().env()), &[]);
    drop(held);
    assert_eq!(locked.code, Some(1), "{}", locked.report());
    assert!(
        locked.stderr.contains("embedding stopped: "),
        "{}",
        locked.report()
    );
    assert_eq!(project.vectors(), stored);
}

#[test]
fn embed_options_are_the_kept_ones_and_knowledge() {
    let project = Project::new("embed-options", "kb");
    project.write("kb/memory/tribal/one.md", &memory("One", "First."));
    project.write("kb/memory/tribal/two.md", &memory("Two", "Second."));
    let folder = text(&project.knowledge);

    let run = project.embed(&[], &["--batch-size", "1", "--knowledge", &folder]);
    assert_eq!(counts(&run)[2], [2, 0, 0]);

    let help = project.ok(&[], &["embed", "--help"]).stdout;
    assert!(
        help.starts_with("Embed documents, knowledge and memories"),
        "{help}"
    );
    for kept in [
        "--db",
        "--batch-size",
        "--no-reap",
        "--download-model",
        "--knowledge",
    ] {
        assert!(help.contains(kept), "{kept}: {help}");
    }

    project.write("kb/memory/tribal/three.md", &memory("Three", "Third."));
    let stored = project.vectors();
    for removed in [
        &["--limit", "5"][..],
        &["--no-multivector"],
        &["--build-index"],
    ] {
        assert!(!help.contains(removed[0]), "{help}");
        let run = project.embed(&[], &[&["--knowledge", &folder], removed].concat());
        assert_eq!(run.code, Some(2), "{}", run.report());
        let refusal = format!("unexpected argument '{}'", removed[0]);
        assert!(run.stderr.contains(&refusal), "{}", run.report());
        assert_eq!(project.vectors(), stored);
    }
}

#[test]
fn embed_without_texts_says_so_and_exits_zero() {
    let project = Project::new("embed-empty", ".knowledge");

    let folder = text(&project.knowledge);
    let said = format!("Nothing to embed: no documents, knowledge or memories in {folder}");
    for env in [Vec::new(), no_backend_env().to_vec()] {
        let run = project.embed(&env, &[]);

        assert_eq!(run.code, Some(0), "{}", run.report());
        assert!(run.stdout.contains(&said), "{}", run.report());
        assert!(!run.stdout.contains("Kept"), "{}", run.report());
    }
    assert_eq!(project.vector_counts(), [0, 0, 0]);
    assert_eq!(project.code_vectors(), 0);
}

#[test]
fn embed_keeps_finished_work_when_the_backend_fails() {
    // One model name across the stand-in servers, whose addresses differ.
    let env = |server: &FakeServer| {
        let mut env = server.env();
        env.push(("CAIRN_EMBED_MODEL_STAMP", "stand-in".to_string()));
        env
    };
    let project = Project::with_texts("embed-backend");
    let options = ["--batch-size", "4"];

    let unreachable = project.embed(&no_backend_env(), &options);
    assert_eq!(unreachable.code, Some(1), "{}", unreachable.report());
    assert!(
        unreachable
            .combined()
            .contains("Embedding server unavailable"),
        "{}",
        unreachable.report()
    );
    assert_eq!(project.vector_counts(), [0, 0, 0]);

    let answered = AtomicUsize::new(0);
    // The panic ends the server thread, so it stays silent from then on.
    let stopping = FakeServer::with_responder(move |_| {
        assert!(answered.fetch_add(1, Ordering::SeqCst) < 4, "server stops");
        vec![1.0, 0.0]
    });
    let stopped = project.embed(&borrowed(&env(&stopping)), &options);
    assert_eq!(stopped.code, Some(1), "{}", stopped.report());
    let left = TEXTS.iter().sum::<usize>() - 4;
    let said = format!("; {left} texts have no vector yet. Run `cairn embed` again to continue.");
    assert!(
        stopped.stderr.contains("Error: embedding stopped: ") && stopped.stderr.contains(&said),
        "{}",
        stopped.report()
    );
    assert_eq!(project.vector_counts(), [4, 0, 0]);

    project.write(
        ".knowledge/knowledge/refused.md",
        &knowledge_doc("Refused", "REJECT"),
    );
    let rejecting = FakeServer::with_responder(|text| {
        // A vector that is no number fails the request for this text alone.
        if text.contains("REJECT") {
            vec![f64::NAN]
        } else {
            vec![1.0, 0.0]
        }
    });
    let resumed = project.embed(&borrowed(&env(&rejecting)), &options);
    assert_eq!(counts(&resumed), [[3, 4, 0], [10, 0, 1], [11, 0, 0]]);
    assert_eq!(summary_row(&resumed, "rejected"), ["knowledge/refused"]);

    for n in 1..=6 {
        project.write(
            &format!(".knowledge/memory/tribal/refused-{n}.md"),
            &memory("Refused", "REJECT"),
        );
    }
    let many = project.embed(&borrowed(&env(&rejecting)), &options);
    let mut named = vec!["knowledge/refused".to_string()];
    named.extend((1..=4).map(|n| format!("memory/tribal/refused-{n}")));
    named.push("and 2 more".to_string());
    assert_eq!(summary_row(&many, "rejected"), named);
    assert_boxed(&many);

    let working = FakeServer::spawn();
    let again = project.embed(&borrowed(&env(&working)), &options);
    assert_eq!(counts(&again), [[0, 7, 0], [1, 10, 0], [6, 11, 0]]);
    assert_eq!(working.recorded()[0], "Refused REJECT\n");
}

#[test]
fn embed_refuses_while_the_build_lock_is_held() {
    let project = Project::new("embed-locked", ".knowledge");
    project.write(".knowledge/memory/tribal/one.md", &memory("One", "First."));

    let held = cairn_store::swap::build_lock(Path::new(&project.fx.db)).expect("lock");
    let locked = project.embed(&[], &[]);
    drop(held);
    assert_eq!(locked.code, Some(1), "{}", locked.report());
    assert!(
        locked.stderr.contains("Cannot acquire build lock"),
        "{}",
        locked.report()
    );
    assert_eq!(project.vector_counts(), [0, 0, 0]);

    assert_eq!(counts(&project.embed(&[], &[]))[2], [1, 0, 0]);
}
