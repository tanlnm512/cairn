//! What the fields and the text of an entry link it to, and what they do not.

mod common;

use std::path::PathBuf;

use common::{Fixture, Run, run_cairn};
use rusqlite::Connection;

const PAY: &str = "def refund_card(order):\n    return order\n";
const PAY_FILE: (&str, &str) = ("shop/pay.py", PAY);

/// An indexed project with a knowledge folder of its own.
struct Project {
    fixture: Fixture,
    knowledge: PathBuf,
}

impl Project {
    fn new(tag: &str, sources: &[(&str, &str)]) -> Project {
        let fixture = Fixture::new(tag);
        for (path, source) in sources {
            let path = fixture.repo.join(path);
            std::fs::create_dir_all(path.parent().expect("parent")).expect("source folder");
            std::fs::write(path, source).expect("source");
        }
        let knowledge = fixture.ws.join("knowledge");
        let project = Project { fixture, knowledge };
        let workspace = project.fixture.ws.to_str().expect("utf8");
        project.cairn(&["index", "--workspace", workspace]);
        project
    }

    fn run(&self, args: &[&str]) -> Run {
        let env = [
            ("CAIRN_DB", self.fixture.db.as_ref()),
            ("CAIRN_WORKSPACE", self.fixture.ws.as_os_str()),
            ("CAIRN_KNOWLEDGE", self.knowledge.as_os_str()),
        ];
        run_cairn(&self.fixture.home, Some(&self.fixture.ws), &env, args, None)
    }

    fn cairn(&self, args: &[&str]) -> String {
        let run = self.run(args);
        assert!(run.ok(), "{args:?}: {}", run.report());
        run.stdout
    }

    /// Write an entry titled after the last part of its id.
    fn entry(&self, id: &str, fields: &str, body: &str) {
        let (folder, name) = id.rsplit_once('/').expect("id with a folder");
        let folder = self.knowledge.join(folder);
        std::fs::create_dir_all(&folder).expect("entry folder");
        let text = format!("---\ntype: Note\ntitle: {name}\n{fields}---\n\n{body}\n");
        std::fs::write(folder.join(format!("{name}.md")), text).expect("entry");
    }

    /// The neighbours of `id` and what made no link, without headings, sorted.
    fn links(&self, id: &str) -> Vec<String> {
        let output = self.cairn(&["knowledge", "related", id]);
        let mut lines = output.lines();
        let header = lines.next().expect("header");
        let mut found: Vec<String> = lines
            .filter(|line| !["Entries", "Code", "Not linked"].contains(line))
            .map(|line| line.trim().to_string())
            .collect();
        found.sort();
        let count = found.iter().filter(|line| is_neighbour(line)).count();
        let expected = match count {
            0 => format!("No links for '{id}'."),
            1 => format!("1 neighbour of '{id}'"),
            _ => format!("{count} neighbours of '{id}'"),
        };
        assert_eq!(header, expected, "{output}");
        found
    }

    #[track_caller]
    fn assert_links(&self, id: &str, expected: &[&str]) {
        let mut expected = expected.to_vec();
        expected.sort_unstable();
        assert_eq!(self.links(id), expected, "links of {id}");
    }

    #[track_caller]
    fn assert_refused(&self, id: &str, why: &str) {
        let run = self.run(&["knowledge", "related", id]);
        assert_eq!(run.code, Some(1), "{id}: {}", run.report());
        assert_eq!(run.stderr.trim(), format!("error: {why}"), "{id}");
    }

    #[track_caller]
    fn assert_unreviewed(&self, id: &str) {
        let why = format!("'{id}' is an unreviewed memory and not in the graph until it is kept.");
        self.assert_refused(id, &why);
    }

    #[track_caller]
    fn assert_unknown(&self, id: &str) {
        let why = format!(
            "unknown entry: '{id}'. Use an id as printed by import, `cairn knowledge list` or \
             `cairn search`."
        );
        self.assert_refused(id, &why);
    }

    /// The names the rebuild command reports, after its line of counts.
    fn rebuild(&self) -> Vec<String> {
        let run = self.run(&["knowledge", "rebuild"]);
        assert!(run.ok(), "{}", run.report());
        let mut lines = run.stdout.lines().map(str::to_string);
        let counts = lines.next().expect("counts");
        assert!(
            counts.starts_with("Rebuilt knowledge index:"),
            "{}",
            run.stdout
        );
        lines
            .chain(run.stderr.lines().map(str::to_string))
            .collect()
    }

    /// The ids of the entries `cairn impact` lists for `symbol`.
    fn impact_entries(&self, symbol: &str) -> Vec<String> {
        // A symbol without callers exits 1 and still shows its entries.
        let run = self.run(&["impact", symbol, "--no-refresh"]);
        let part = run.stdout.split_once("Knowledge (").map(|(_, part)| part);
        part.unwrap_or_default()
            .lines()
            .filter_map(|line| line.strip_prefix("      ")?.split("  ").next())
            .map(str::to_string)
            .collect()
    }
}

fn is_neighbour(line: &str) -> bool {
    line.starts_with("->") || line.starts_with("<-")
}

fn memory(tier: &str, fields: &str) -> String {
    format!("memory_status: {tier}\nmemory_tier: {tier}\nmemory_type: decision\n{fields}")
}

fn step(field: &str, symbol: &str, file: &str) -> String {
    format!("{field}:\n- symbol: {symbol}\n  file: {file}\n")
}

#[test]
fn every_kind_of_entry_and_nothing_else_is_in_the_graph() {
    let project = Project::new("kg-kinds", &[PAY_FILE]);
    let body = "`refund_card()` pays back.";
    let by_step = "- symbol: refund_card\n  file: shop/pay.py\n";
    let entries = [
        (
            "wiki/documents/imported",
            "doc_source: manual\n".to_string(),
        ),
        ("knowledge/spec/written", String::new()),
        ("memory/raw/noted", memory("raw", "")),
        ("memory/tribal/kept", memory("tribal", "")),
        ("memory/archived/old", memory("archived", "")),
        ("compass/promoted-retry", String::new()),
        ("wiki/features/promoted-stock", String::new()),
    ];
    for (id, fields) in &entries {
        project.entry(id, fields, body);
    }
    let by_steps = [
        ("knowledge/workflow/cancel", format!("steps:\n{by_step}")),
        (
            "memory/tribal/flow",
            memory(
                "tribal",
                &format!("path_tool: story\npath_steps:\n{by_step}"),
            ),
        ),
        (
            "memory/tribal/answer",
            memory(
                "tribal",
                &format!("path_tool: explore\npath_steps:\n{by_step}"),
            ),
        ),
    ];
    for (id, fields) in &by_steps {
        project.entry(id, fields, "How it goes.");
    }
    let unreviewed = [
        ("memory/pending/seen", "pending"),
        ("memory/drafts/weak", "drafts"),
    ];
    for (id, tier) in unreviewed {
        project.entry(id, &memory(tier, ""), body);
    }
    let others = [
        "wiki/features/overview",
        "compass/shop",
        "terms/storno",
        "_tasks/abc123",
    ];
    for id in others {
        project.entry(id, "", body);
    }
    let naming = format!(
        "{body} See {}, `{}`, {} and {}.",
        others[0], others[1], others[2], others[3]
    );
    project.entry("knowledge/spec/naming", "", &naming);

    assert_eq!(project.rebuild(), Vec::<String>::new());

    let code = "-> references  symbol refund_card  repo/shop/pay.py:1";
    for (id, _) in &entries {
        project.assert_links(id, &[&format!("{code}  (code name)")]);
    }
    for (id, _) in &by_steps {
        project.assert_links(id, &[&format!("{code}  (step)")]);
    }
    project.assert_links("knowledge/spec/naming", &[&format!("{code}  (code name)")]);
    for (id, _) in unreviewed {
        project.assert_unreviewed(id);
    }
    for id in others {
        project.assert_unknown(id);
    }
}

#[test]
fn unreviewed_memories_enter_the_graph_when_kept() {
    let project = Project::new("kg-unreviewed", &[PAY_FILE]);
    let body = "`refund_card()` as in memory/tribal/target.";
    project.entry("memory/tribal/target", &memory("tribal", ""), "Refunds.");
    project.entry("memory/pending/first", &memory("pending", ""), body);
    project.entry("memory/pending/second", &memory("pending", ""), body);
    let sure = "memory_signals:\n  agent_confidence: 1.0\n  freshness: 1.0\n";
    project.entry("memory/drafts/scored", &memory("drafts", sure), body);
    project.entry("memory/tribal/demoted", &memory("tribal", ""), body);
    project.entry("knowledge/spec/naming", "", "See memory/tribal/demoted.");
    project.rebuild();

    let to_code = "-> references  symbol refund_card  repo/shop/pay.py:1  (code name)";
    let to_target = "-> references  target  memory/tribal/target  (entry id)";
    let from = |id: &str| {
        let name = id.rsplit('/').next().expect("name");
        format!("<- references  {name}  {id}  (entry id)")
    };
    project.assert_links("memory/tribal/target", &[&from("memory/tribal/demoted")]);
    for id in [
        "memory/pending/first",
        "memory/pending/second",
        "memory/drafts/scored",
    ] {
        project.assert_unreviewed(id);
    }
    assert_eq!(
        project.impact_entries("refund_card"),
        ["memory/tribal/demoted"]
    );

    let kept = project.cairn(&["memory", "review", "--keep", "memory/pending/first"]);
    let kept = kept.trim().strip_prefix("Kept -> ").expect("new id");
    project.cairn(&["memory", "review", "--drop", "memory/pending/second"]);
    project.cairn(&["memory", "batch-critic"]);
    let demoted = project.cairn(&[
        "memory",
        "demote",
        "memory/tribal/demoted",
        "--tier",
        "drafts",
    ]);
    let demoted = demoted
        .split_whitespace()
        .find(|word| word.starts_with("memory/drafts/"))
        .expect("new id");

    // A move gives the id a random ending; the title stays.
    let tribal = std::fs::read_dir(project.knowledge.join("memory/tribal")).expect("tribal");
    let scored = tribal
        .filter_map(|file| {
            let name = file.expect("file").file_name();
            Some(name.to_str()?.strip_suffix(".md")?.to_string())
        })
        .find(|name| name.starts_with("scored"))
        .expect("the scored memory is tribal");
    let scored = format!("memory/tribal/{scored}");
    for id in [kept, &scored] {
        project.assert_links(id, &[to_target, to_code]);
    }
    let incoming = [("first", kept), ("scored", &scored)]
        .map(|(name, id)| format!("<- references  {name}  {id}  (entry id)"));
    project.assert_links("memory/tribal/target", &[&incoming[0], &incoming[1]]);
    project.assert_unknown("memory/pending/second");
    project.assert_unreviewed(demoted);
    project.assert_links(
        "knowledge/spec/naming",
        &["memory/tribal/demoted: no such entry"],
    );
    let mut shown = project.impact_entries("refund_card");
    shown.sort();
    assert_eq!(shown, [kept, &scored]);
}

#[test]
fn each_way_of_naming_makes_its_link() {
    let admin = ("shop/admin/config.py", "LIMIT = 1\n");
    let project = Project::new("kg-ways", &[PAY_FILE, admin]);
    let guide = project.fixture.ws.join("docs/guide.md");
    let source = format!("doc_source: {}\n", guide.display());
    project.entry("wiki/documents/guide", &source, "A guide.");
    project.entry("knowledge/spec/target", "", "A target.");

    let symbol = "-> references  symbol refund_card  repo/shop/pay.py:1";
    let entry = "-> references  target  knowledge/spec/target";
    let file = "-> references  file repo/shop/pay.py";
    let steps = |field: &str| step(field, "refund_card", "shop/pay.py");
    let path = |tool: &str| {
        memory(
            "tribal",
            &format!("path_tool: {tool}\n{}", steps("path_steps")),
        )
    };
    let ways: [(&str, String, &str, String); 16] = [
        (
            "knowledge/spec/declared",
            "relates_to:\n- knowledge/spec/target\n".into(),
            "",
            "-> relates-to  target  knowledge/spec/target  (declared)".into(),
        ),
        (
            "knowledge/spec/by-source",
            "relates_to:\n- {concept_id: docs/guide.md, relation: supersedes}\n".into(),
            "",
            "-> supersedes  guide  wiki/documents/guide  (declared)".into(),
        ),
        (
            "knowledge/spec/accepted",
            "relates_to:\n- {concept_id: knowledge/spec/target, kind: inferred, reason: same money}\n"
                .into(),
            "",
            "-> relates-to  target  knowledge/spec/target  (accepted: same money)".into(),
        ),
        ("memory/tribal/flow", path("story"), "", format!("{symbol}  (step)")),
        ("memory/tribal/answer", path("explore"), "", format!("{symbol}  (step)")),
        ("knowledge/workflow/flow", steps("steps"), "", format!("{symbol}  (step)")),
        (
            "knowledge/spec/file-resource",
            "resource: shop/pay.py\n".into(),
            "",
            format!("{file}  (resource)"),
        ),
        (
            "knowledge/spec/folder-resource",
            "resource: shop/admin\n".into(),
            "",
            "-> references  folder repo/shop/admin  (resource)".into(),
        ),
        (
            "knowledge/spec/symbol-resource",
            "resource: refund_card\n".into(),
            "",
            format!("{symbol}  (resource)"),
        ),
        (
            "knowledge/spec/symbol-in-file",
            "resource: refund_card#shop/pay.py\n".into(),
            "",
            format!("{symbol}  (resource)"),
        ),
        (
            "knowledge/spec/markdown",
            String::new(),
            "[it](knowledge/spec/target)",
            format!("{entry}  (markdown link)"),
        ),
        (
            "knowledge/spec/plain-id",
            String::new(),
            "See knowledge/spec/target.",
            format!("{entry}  (entry id)"),
        ),
        (
            "knowledge/spec/ticked-id",
            String::new(),
            "See `knowledge/spec/target`.",
            format!("{entry}  (entry id)"),
        ),
        (
            "knowledge/spec/id-with-ending",
            String::new(),
            "See knowledge/spec/target.md.",
            format!("{entry}  (entry id)"),
        ),
        (
            "knowledge/spec/path",
            String::new(),
            "In `shop/pay.py`.",
            format!("{file}  (path)"),
        ),
        (
            "knowledge/spec/code-name",
            String::new(),
            "Call `refund_card`.",
            format!("{symbol}  (code name)"),
        ),
    ];
    for (id, fields, body, _) in &ways {
        project.entry(id, fields, body);
    }
    project.entry(
        "memory/tribal/old",
        &memory(
            "tribal",
            "memory_is_latest: false\nmemory_superseded_by: memory/tribal/new\n",
        ),
        "Before.",
    );
    project.entry(
        "memory/tribal/new",
        &memory("tribal", "memory_supersedes: [memory/tribal/old]\n"),
        "After.",
    );
    project.rebuild();

    for (id, _, _, expected) in &ways {
        project.assert_links(id, &[expected]);
    }
    project.assert_links(
        "memory/tribal/new",
        &["<-> supersedes  old  memory/tribal/old  (revision)  [replaced]"],
    );
    project.assert_links(
        "memory/tribal/old",
        &["<-> superseded-by  new  memory/tribal/new  (revision)"],
    );
}

#[test]
fn several_mentions_make_one_link_per_relation() {
    let project = Project::new("kg-once", &[PAY_FILE]);
    let fields = "resource: refund_card\nrelates_to:\n\
                  - {concept_id: knowledge/spec/one, relation: relates-to}\n\
                  - {concept_id: knowledge/spec/two, relation: supersedes}\n\
                  - {concept_id: knowledge/spec/two, relation: references}\n";
    let body = "[two](knowledge/spec/two) is knowledge/spec/two. `refund_card()`. \
                This is knowledge/spec/one, [here](knowledge/spec/one).";
    project.entry("knowledge/spec/one", fields, body);
    project.entry("knowledge/spec/two", "", "Back to knowledge/spec/one.");
    project.rebuild();

    project.assert_links(
        "knowledge/spec/one",
        &[
            "<-> references  two  knowledge/spec/two  (declared)",
            "-> supersedes  two  knowledge/spec/two  (declared)",
            "-> references  symbol refund_card  repo/shop/pay.py:1  (resource)",
        ],
    );
    project.assert_links(
        "knowledge/spec/two",
        &[
            "<-> references  one  knowledge/spec/one  (entry id)",
            "<- supersedes  one  knowledge/spec/one  (declared)",
        ],
    );
}

#[test]
fn fences_tags_web_addresses_and_shell_words_make_no_link() {
    let web = ("web/pay.ts", "export function check(): void {}\n");
    let project = Project::new("kg-nothing", &[PAY_FILE, web]);
    let shared = "tags: [orders]\naffects_modules: [shop]\naffects_repos: [repo]\n";
    project.entry("knowledge/spec/other", shared, "Another.");
    let body = "```\nknowledge/spec/other `shop/pay.py` [o](knowledge/spec/other) `refund_card()`\n```\n\
                [web](https://example.com/knowledge/spec/other) [mail](mailto:a@example.com) \
                ![drawing](shop/pay.py) SHOP-12, `no_such_name()`, `shop/missing.py`, `check`.";
    project.entry(
        "knowledge/spec/quiet",
        &format!("{shared}resource: https://example.com/shop/pay.py\n"),
        body,
    );
    project.entry("knowledge/spec/ticket", "resource: SHOP-12\n", "Ticket.");
    project.entry(
        "wiki/documents/own-source",
        "doc_source: shop/pay.py\nresource: shop/pay.py\n",
        "Its own file.",
    );

    assert_eq!(project.rebuild(), Vec::<String>::new());

    for id in [
        "knowledge/spec/quiet",
        "knowledge/spec/ticket",
        "wiki/documents/own-source",
    ] {
        project.assert_links(id, &[]);
    }
}

#[test]
fn code_names_fit_by_spelling_qualifier_and_brackets() {
    let books = "class Book:\n    def close(self):\n        return 1\n\n\n\
                 class OrderBook:\n    def close(self):\n        return 2\n";
    let web = ("web/pay.ts", "export function check(): void {}\n");
    let project = Project::new("kg-names", &[("shop/books.py", books), web]);
    let function = "-> references  symbol pay.check  repo/web/pay.ts:1";
    let method = "-> references  symbol Book.close  repo/shop/books.py:2  (code name)";
    let named = [
        (
            "brackets",
            String::new(),
            "`check()`",
            format!("{function}  (code name)"),
        ),
        (
            "qualified",
            String::new(),
            "`pay.check`",
            format!("{function}  (code name)"),
        ),
        (
            "step",
            step("steps", "check", "web/pay.ts"),
            "",
            format!("{function}  (step)"),
        ),
        (
            "resource",
            "resource: check\n".into(),
            "",
            format!("{function}  (resource)"),
        ),
        ("dot", String::new(), "`Book.close`", method.into()),
        ("colons", String::new(), "`Book::close`", method.into()),
    ];
    let unfit = [("case", "`Check()`"), ("other-type", "`Book.check`")];
    for (name, fields, body, _) in &named {
        project.entry(&format!("knowledge/spec/{name}"), fields, body);
    }
    for (name, body) in unfit {
        project.entry(&format!("knowledge/spec/{name}"), "", body);
    }

    assert_eq!(project.rebuild(), Vec::<String>::new());

    for (name, _, _, expected) in &named {
        project.assert_links(&format!("knowledge/spec/{name}"), &[expected]);
    }
    for (name, _) in unfit {
        project.assert_links(&format!("knowledge/spec/{name}"), &[]);
    }
}

#[test]
fn paths_and_relative_links_find_their_target() {
    let tax = "def add_tax(price):\n    return price\n";
    let sources = [
        PAY_FILE,
        ("legacy/shop/pay.py", PAY),
        ("deep/lib/money/tax.py", tax),
    ];
    let project = Project::new("kg-paths", &sources);
    let docs = [
        (
            "one/first.md",
            "# first\n\n[second](../two/deep/second.md#later), [code](../../repo/shop/pay.py#L1).\n",
        ),
        (
            "two/deep/second.md",
            "# second\n\n[first](../../one/first.md#top), [code](../../../repo/shop/pay.py#L2).\n",
        ),
    ];
    for (path, text) in docs {
        let path = project.fixture.ws.join("docs").join(path);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("docs folder");
        std::fs::write(path, text).expect("document");
    }
    let docs = project.fixture.ws.join("docs");
    project.cairn(&["knowledge", "import", docs.to_str().expect("utf8")]);
    let pay = "-> references  file repo/shop/pay.py";
    let end = "-> references  file repo/deep/lib/money/tax.py  (path)";
    let folder = "-> references  folder repo/deep/lib  (path)";
    let paths: [(&str, &str, Option<String>); 8] = [
        ("full", "shop/pay.py", Some(format!("{pay}  (path)"))),
        (
            "with-repo",
            "repo/shop/pay.py",
            Some(format!("{pay}  (path)")),
        ),
        ("end", "money/tax.py", Some(end.into())),
        ("line", "shop/pay.py:1", Some(format!("{pay}  (path)"))),
        ("range", "shop/pay.py:1-2", Some(format!("{pay}  (path)"))),
        ("bare", "tax.py", None),
        ("unindexed", "shop/missing.py", None),
        ("folder", "deep/lib/", Some(folder.into())),
    ];
    for (name, path, _) in &paths {
        project.entry(&format!("knowledge/spec/{name}"), "", &format!("`{path}`"));
    }

    assert_eq!(project.rebuild(), Vec::<String>::new());

    for (name, _, expected) in &paths {
        let expected: Vec<&str> = expected.iter().map(String::as_str).collect();
        project.assert_links(&format!("knowledge/spec/{name}"), &expected);
    }
    let mut shown = project.impact_entries("add_tax");
    shown.sort();
    assert_eq!(shown, ["knowledge/spec/end"]);
    let (first, second) = ("wiki/documents/one/first", "wiki/documents/two/deep/second");
    project.assert_links(
        first,
        &[
            &format!("<-> references  second  {second}  (markdown link)"),
            &format!("{pay}  (markdown link)"),
        ],
    );
    project.assert_links(
        second,
        &[
            &format!("<-> references  first  {first}  (markdown link)"),
            &format!("{pay}  (markdown link)"),
        ],
    );
}

#[test]
fn links_appear_when_the_target_does() {
    let project = Project::new("kg-later", &[]);
    let source = project.fixture.ws.join("docs/early.md");
    let fields = format!(
        "doc_source: {}\nrelates_to:\n- docs/later.md\n",
        source.display()
    );
    let body = "[next](later.md) is wiki/documents/later: `later_total()` in `shop/later.py`.";
    project.entry("wiki/documents/early", &fields, body);
    let file = project.knowledge.join("wiki/documents/early.md");
    let written = std::fs::read(&file).expect("entry");
    project.rebuild();

    project.assert_links(
        "wiki/documents/early",
        &[
            "docs/later.md: no such entry",
            "later.md: no such entry",
            "wiki/documents/later: no such entry",
        ],
    );

    let later = source.with_file_name("later.md");
    std::fs::create_dir_all(later.parent().expect("parent")).expect("docs folder");
    std::fs::write(&later, "# later\n\nArrived.\n").expect("document");
    project.cairn(&["knowledge", "import", later.to_str().expect("utf8")]);
    let code = project.fixture.repo.join("shop/later.py");
    std::fs::create_dir_all(code.parent().expect("parent")).expect("source folder");
    std::fs::write(code, "def later_total():\n    return 0\n").expect("source");
    project.cairn(&["sync"]);

    project.assert_links(
        "wiki/documents/early",
        &[
            "-> relates-to  later  wiki/documents/later  (declared)",
            "-> references  later  wiki/documents/later  (markdown link)",
            "-> references  symbol later_total  repo/shop/later.py:1  (code name)",
            "-> references  file repo/shop/later.py  (path)",
        ],
    );
    assert_eq!(std::fs::read(&file).expect("entry"), written);
}

#[test]
fn ambiguous_names_make_no_link_and_are_reported() {
    let sum = "def add_up(values):\n    return sum(values)\n";
    let ledger = "import os\n\n\nclass Ledger:\n    pass\n";
    let sources = [
        ("shop/one.py", sum),
        ("shop/two.py", sum),
        ("shop/three.py", sum),
        ("shop/Ledger.py", ledger),
        ("eu/money/tax.py", "RATE = 1\n"),
        ("us/money/tax.py", "RATE = 2\n"),
    ];
    let project = Project::new("kg-ambiguous", &sources);
    project.entry(
        "knowledge/spec/which",
        "",
        "`add_up`, `money/tax.py`, `Ledger`.",
    );
    for (id, tool, file) in [
        ("memory/tribal/flow", "story", "shop/one.py"),
        ("memory/tribal/answer", "explore", "shop/two.py"),
    ] {
        let fields = format!("path_tool: {tool}\n{}", step("path_steps", "add_up", file));
        let body = format!("1. `add_up` in `{file}`");
        project.entry(id, &memory("tribal", &fields), &body);
    }
    let workflow_step = "Sum::Add them::add_up::shop/three.py";
    project.cairn(&[
        "knowledge",
        "workflow",
        "add",
        "--title",
        "Total",
        "--step",
        workflow_step,
    ]);

    let pointer = "relates_to:\n- memory/tribal/gone\n";
    project.entry(
        "memory/tribal/pointing",
        &memory("tribal", pointer),
        "Text.",
    );

    let mut reported = project.rebuild();
    reported.sort();
    assert_eq!(
        reported,
        [
            "knowledge/spec/which: add_up: fits 3 symbols",
            "knowledge/spec/which: money/tax.py: fits 2 files",
            "warning: memory/tribal/pointing declares relates_to 'memory/tribal/gone' matching \
             no entry or resource path; kept in frontmatter, not indexed.",
        ]
    );
    project.assert_links(
        "knowledge/spec/which",
        &[
            "-> references  symbol Ledger  repo/shop/Ledger.py:4  (code name)",
            "add_up: fits 3 symbols",
            "money/tax.py: fits 2 files",
        ],
    );
    for (id, file) in [
        ("memory/tribal/flow", "shop/one.py"),
        ("memory/tribal/answer", "shop/two.py"),
        ("knowledge/workflow/total", "shop/three.py"),
    ] {
        project.assert_links(
            id,
            &[
                &format!("-> references  symbol add_up  repo/{file}:1  (step)"),
                &format!("-> references  file repo/{file}  (path)"),
            ],
        );
    }
}

#[test]
fn files_indexed_twice_count_once() {
    let sum = "def add_up(values):\n    return sum(values)\n";
    let project = Project::new(
        "kg-twice",
        &[PAY_FILE, ("shop/one.py", sum), ("shop/two.py", sum)],
    );
    let store = Connection::open(&project.fixture.db).expect("open store");
    store
        .execute_batch(
            "INSERT INTO repos (id, name, path, language, git_remote, indexed_at)
                 SELECT 'copy', 'copy', path, language, git_remote, indexed_at FROM repos;
             INSERT INTO files (id, repo_id, path, language, hash)
                 SELECT 'copy-' || id, 'copy', path, language, hash FROM files;
             INSERT INTO symbols (id, file_id, name, qualified_name, kind, line_start, line_end,
                     column_start, column_end)
                 SELECT 'copy-' || id, 'copy-' || file_id, name, qualified_name, kind, line_start,
                     line_end, column_start, column_end FROM symbols;",
        )
        .expect("index every file under a second repository");
    drop(store);
    project.entry(
        "knowledge/spec/once",
        "",
        "`refund_card()` in `shop/pay.py`.",
    );
    project.entry("knowledge/spec/both", "", "`add_up`");

    assert_eq!(
        project.rebuild(),
        ["knowledge/spec/both: add_up: fits 2 symbols"]
    );

    project.assert_links(
        "knowledge/spec/once",
        &[
            "-> references  symbol refund_card  repo/shop/pay.py:1  (code name)",
            "-> references  file repo/shop/pay.py  (path)",
        ],
    );
    project.assert_links("knowledge/spec/both", &["add_up: fits 2 symbols"]);
    assert_eq!(
        project.impact_entries("refund_card"),
        ["knowledge/spec/once"]
    );
}
