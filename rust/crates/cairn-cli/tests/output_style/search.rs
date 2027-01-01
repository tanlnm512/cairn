//! The text of `cairn search`, and whether the ids that `search` and `story` print open what they name.

use serde_json::Value;

use crate::fixture::Workspace;

const QUERY: &str = "order";

fn searched(tag: &str) -> Workspace {
    let workspace = Workspace::new(tag);
    workspace.cairn(&[
        "memory",
        "record",
        "decision",
        "Order retries",
        "--body",
        "Retry an order through `vanished_order_retry`.",
    ]);
    workspace
}

fn field<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key]
        .as_str()
        .unwrap_or_else(|| panic!("no {key} in {value}"))
}

fn hits(answer: &Value) -> &[Value] {
    answer["hits"].as_array().expect("hits")
}

fn expected_line(hit: &Value, column: usize) -> String {
    let layer = field(hit, "layer");
    let id = field(hit, "id");
    let bare = id
        .strip_prefix("know:")
        .or_else(|| id.strip_prefix("mem:"))
        .unwrap_or(id);
    let place = match layer {
        "code" => format!(
            "{}:{}  ({})",
            field(hit, "file_path"),
            hit["line"],
            field(hit, "repo")
        ),
        "memory" => format!("{bare}  {}", field(hit, "location")),
        _ => hit["page_id"].as_str().unwrap_or(bare).to_string(),
    };
    format!("{layer:column$}  {}  {place}", field(hit, "title"))
}

/// The text that the `--json` answer of the same search stands for, where no width is set.
fn expected_text(answer: &Value) -> Vec<String> {
    let count = hits(answer).len();
    let noun = if count == 1 { "hit" } else { "hits" };
    let mut lines = vec![format!("{count} {noun} for \"{}\"", field(answer, "query"))];
    let cached = &answer["cached"];
    if !cached.is_null() {
        lines.push(format!("Cached: accepted {} path ", field(cached, "tool")));
    }
    let column = hits(answer)
        .iter()
        .map(|hit| field(hit, "layer").len())
        .max()
        .unwrap_or(0);
    for hit in hits(answer) {
        lines.push(expected_line(hit, column));
        for label in ["callers", "callees"] {
            let shown: Vec<String> = hit[label]
                .as_array()
                .into_iter()
                .flatten()
                .map(|n| {
                    format!(
                        "{} {} ({})",
                        field(n, "kind"),
                        field(n, "name"),
                        field(n, "file_path")
                    )
                })
                .collect();
            if !shown.is_empty() {
                lines.push(format!("      {label}: {}", shown.join(", ")));
            }
        }
    }
    lines
}

/// The answer as data and as text, the two checked against each other.
#[track_caller]
fn compared(workspace: &Workspace, options: &[&str]) -> (Value, Vec<String>) {
    let args = [&["search", QUERY], options].concat();
    let data = workspace.cairn(&[&args[..], &["--json"]].concat());
    let answer: Value = serde_json::from_str(&data).expect("search JSON");
    let mut lines: Vec<String> = workspace.cairn(&args).lines().map(str::to_string).collect();
    let expected = expected_text(&answer);
    if !answer["cached"].is_null() {
        assert!(
            lines[1].starts_with(&expected[1])
                && lines[1].ends_with("; --no-cache searches afresh"),
            "{}",
            lines[1]
        );
        lines[1].clone_from(&expected[1]);
    }
    assert_eq!(lines, expected, "{options:?}");
    (answer, lines)
}

fn accept_a_path(workspace: &Workspace) {
    let db = workspace.cairn(&["config", "--db"]);
    let conn = rusqlite::Connection::open(db.trim()).expect("index");
    let knowledge = workspace.knowledge.to_str().expect("utf8 knowledge folder");
    let bundle = cairn_query::tools_km::Bundle::new(knowledge);
    cairn_query::tools_flow::record_answer_text(&conn, &bundle, "search", QUERY, "`create`")
        .expect("path recorded");
}

#[test]
fn search_prints_one_line_per_hit() {
    let workspace = searched("style-search");

    let (answer, lines) = compared(&workspace, &[]);
    for wanted in [
        "docs    Orders are saved once  knowledge/business-rule/orders-are-saved-once",
        "code    method orders.service.SqlOrderRepo.save  src/orders.service.ts:5  (api)",
    ] {
        assert!(
            lines.iter().any(|line| line == wanted),
            "{wanted}: {lines:#?}"
        );
    }
    assert!(
        hits(&answer).iter().any(|hit| !hit["page_id"].is_null()),
        "no document hit: {answer}"
    );
    assert!(
        lines.iter().any(|line| line.contains("(drafts, ")),
        "{lines:#?}"
    );
    assert!(
        lines.iter().any(|line| line.ends_with(" [STALE]")),
        "{lines:#?}"
    );
    for hit in hits(&answer) {
        assert!(hit["score"].is_number() && hit["via"].is_array(), "{hit}");
    }
    assert!(answer.to_string().contains("\"id\":\"sym:"), "{answer}");

    let narrow = workspace.run_with(&[("COLUMNS", "30")], &["search", QUERY]);
    assert_eq!(narrow.stdout.lines().collect::<Vec<_>>(), lines);

    let (_, lines) = compared(&workspace, &["--scope", "code", "--include-callers"]);
    for label in ["      callers: ", "      callees: "] {
        assert!(
            lines.iter().any(|line| line.starts_with(label)),
            "{lines:#?}"
        );
    }
    let (_, lines) = compared(&workspace, &["--scope", "memory"]);
    assert!(
        lines[1..].iter().all(|line| line.starts_with("memory  ")),
        "{lines:#?}"
    );
    let (_, lines) = compared(&workspace, &["--scope", "code"]);
    assert!(
        lines[1..].iter().all(|line| line.starts_with("code  ")),
        "{lines:#?}"
    );

    let nothing = workspace.run(&["search", "zzqqnothing"]);
    assert_eq!(nothing.code, Some(1), "{}", nothing.report());
    assert_eq!(nothing.stdout, "");
    assert!(
        nothing
            .stderr
            .starts_with("No results for 'zzqqnothing'.\n"),
        "{}",
        nothing.report()
    );
    for prefix in ["error:", "warning:", "hint:", "Note:"] {
        assert!(
            !nothing.stderr.lines().any(|line| line.starts_with(prefix)),
            "{}",
            nothing.report()
        );
    }

    accept_a_path(&workspace);
    let (answer, _) = compared(&workspace, &[]);
    assert!(!answer["cached"].is_null(), "{answer}");
}

/// The fields of a printed line, which two or more spaces separate.
fn fields(line: &str) -> Vec<&str> {
    line.split("  ")
        .map(str::trim)
        .filter(|field| !field.is_empty())
        .collect()
}

#[test]
fn printed_ids_are_accepted() {
    let workspace = searched("style-ids");

    let text = workspace.cairn(&["search", QUERY]);
    let mut opened = std::collections::BTreeSet::new();
    for line in text.lines().skip(1) {
        let shown = fields(line);
        let (layer, title, id) = (shown[0], shown[1], shown.get(2).copied());
        match layer {
            "docs" => {
                let id = id.expect("document id");
                let page = workspace.cairn(&["knowledge", "show", id]);
                let name = title.split(" \u{203a} ").next().unwrap_or(title);
                assert!(page.contains(name), "{id} is not {name:?}: {page}");
                opened.insert("docs");
            }
            "memory" => {
                let id = id.expect("memory id");
                let name = title.split('"').nth(1).expect("quoted title");
                let promoted = workspace.cairn(&["memory", "promote", id]);
                let entry = promoted
                    .trim()
                    .strip_prefix("Promoted to ")
                    .expect("promoted entry");
                let page = workspace.cairn(&["knowledge", "show", entry]);
                assert!(page.contains(name), "{id} is not {name:?}: {page}");
                opened.insert("memory");
            }
            _ => {}
        }
    }
    assert_eq!(Vec::from_iter(opened), ["docs", "memory"], "{text}");

    let story = "Create an order";
    let text = workspace.cairn(&["story", story]);
    let candidates: Vec<Vec<&str>> = text
        .lines()
        .skip_while(|line| !line.starts_with("Other candidates"))
        .skip(1)
        .take_while(|line| line.starts_with("  "))
        .map(fields)
        .collect();
    assert!(!candidates.is_empty(), "{text}");
    for candidate in candidates {
        let (label, at) = (candidate[1], candidate[2]);
        let id = candidate[3].strip_prefix("id=").expect("candidate id");
        let picked = workspace.cairn(&["story", story, "--entry-id", id]);
        let entry = picked
            .lines()
            .find(|line| line.starts_with("Entry: "))
            .expect("entry line");
        assert!(
            entry.contains(&format!("Entry: {label}  {at}  ")),
            "{id}: {entry}"
        );
    }
}
