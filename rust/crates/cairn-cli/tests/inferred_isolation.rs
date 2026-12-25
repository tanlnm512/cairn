//! Answers that promise precise results are the same with and without inferred links.

mod common;

use std::path::Path;
use std::process::Command;

use axum::body::Body;
use axum::http::Request;
use cairn_cli::dashboard::{AppState, router};
use common::{Fixture, run_cairn};
use regex::Regex;
use rusqlite::Connection;
use tower::ServiceExt as _;

/// `FlatDiscount.label` has one precise call here and enough inferred ones to pass for a helper.
const TILL: &str = r#"import { Controller, Get } from "@nestjs/common";
import { FlatDiscount } from "../pricing/flat-discount";
import { PriceRule } from "../pricing/price-rule";

@Controller("till")
export class TillController {
  constructor(private readonly discount: FlatDiscount) {}

  @Get("label")
  showLabel(): string {
    return this.discount.label();
  }
}

export class Receipt {
  constructor(private readonly rule: PriceRule) {}

  header(): string {
    return this.rule.label();
  }

  total(): string {
    return this.rule.label();
  }

  footer(): string {
    return this.rule.label();
  }
}
"#;

/// Each answer except that of `dataflow build` would change if the inferred links were ordinary links.
const QUESTIONS: [&[&str]; 18] = [
    &["stats"],
    &["callees", "create"],
    &["callees", "create", "--fuzzy"],
    &["callees", "header", "--json"],
    &[
        "path",
        "--from",
        "OrdersService.create",
        "--to",
        "SqlOrderRepo.save",
    ],
    &["blast", "--base", "HEAD~1"],
    &["blast", "--base", "HEAD~1", "--fuzzy", "--format", "json"],
    &["review", "--base", "HEAD~1"],
    &["report"],
    &["map", "--json"],
    &["viz", "--symbol", "save"],
    &["viz", "--scope", "impact", "--symbol", "toRow"],
    &[
        "search",
        "save",
        "--scope",
        "code",
        "--include-callers",
        "--json",
    ],
    &["dataflow", "build"],
    &["dataflow", "lookup", "save"],
    &["compass", "generate", "src/orders", "--dry-run"],
    &["compass", "flow", "priceOf", "--dry-run"],
    &TILL_STORY,
];

const TILL_STORY: [&str; 4] = ["story", "Show the till label", "--entry", "GET /till/label"];

const DASHBOARD_PAGES: [&str; 6] = [
    "/projects",
    "/database",
    "/graph?scope=symbol&focus=save",
    "/graph/neighbors?name=save",
    "/graph/inspect?name=save",
    "/editor/symbol?name=save",
];

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("folder");
    for entry in std::fs::read_dir(from).expect("read folder") {
        let entry = entry.expect("entry");
        let target = to.join(entry.file_name());
        if entry.file_type().expect("file type").is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).expect("copy file");
        }
    }
}

fn git(repo: &Path, args: &[&str]) {
    let output = Command::new("git")
        .args(args)
        .current_dir(repo)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_AUTHOR_NAME", "fixture")
        .env("GIT_AUTHOR_EMAIL", "fixture@example.invalid")
        .env("GIT_COMMITTER_NAME", "fixture")
        .env("GIT_COMMITTER_EMAIL", "fixture@example.invalid")
        .output()
        .expect("run git");
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// The indexed NestJS shop as a git repository whose last commit changes `SqlOrderRepo.save`.
fn shop() -> Fixture {
    let project = Fixture::new("inferred-isolation");
    std::fs::remove_file(project.repo.join("mod.py")).expect("remove the default source");
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../tests/fixtures/nestjs-shop");
    copy_dir(&source, &project.repo);
    std::fs::create_dir(project.repo.join("src/till")).expect("folder");
    std::fs::write(project.repo.join("src/till/till.controller.ts"), TILL).expect("source");
    git(&project.repo, &["init", "-q", "-b", "main", "."]);
    git(&project.repo, &["add", "."]);
    git(&project.repo, &["commit", "-q", "-m", "shop"]);

    let changed = project.repo.join("src/orders/sql-order.repo.ts");
    let before = std::fs::read_to_string(&changed).expect("source");
    let after = before
        .replace("[order.id, order.total]", "[order.id, order.total, 0]")
        .replace("($1, $2)", "($1, $2, $3)");
    assert_ne!(after, before);
    std::fs::write(changed, after).expect("source");
    git(&project.repo, &["commit", "-q", "-a", "-m", "currency"]);
    let (ok, output) = project.build_from_repo();
    assert!(ok, "{output}");
    project
}

fn count(conn: &Connection, sql: &str) -> i64 {
    conn.query_row(sql, [], |row| row.get(0)).expect("count")
}

/// Leaves out the current time, the state of a running daemon, and the row count that the database
/// page gives for the table of inferred links under the table's own name.
fn comparable(text: &str) -> String {
    let own_count = Regex::new(r#"("name": "inferred_links", "rows": )\d+"#).expect("pattern");
    let text: Vec<&str> = text
        .lines()
        .filter(|line| !line.starts_with("generated: ") && !line.contains(" daemon: "))
        .collect();
    own_count.replace_all(&text.join("\n"), "$1#").into_owned()
}

/// Every question with its answer, from the command line and from the dashboard.
async fn answers(project: &Fixture) -> Vec<(String, String)> {
    let mut answers = Vec::new();
    for question in QUESTIONS {
        let args = [question, &["--db", &project.db]].concat();
        let env = [("CAIRN_NO_REFRESH", "1")];
        let run = run_cairn(&project.home, Some(&project.repo), &env, &args, None);
        assert!(
            matches!(run.code, Some(0 | 1)) && !run.stderr.contains("rror"),
            "{question:?}: {}",
            run.report()
        );
        answers.push((question.join(" "), comparable(&run.combined())));
    }
    let app = router(AppState::new(Some(project.db.clone()), None));
    for page in DASHBOARD_PAGES {
        let request = Request::builder().uri(page).body(Body::empty());
        let response = app
            .clone()
            .oneshot(request.expect("request"))
            .await
            .expect("response");
        assert!(response.status().is_success(), "{page}");
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body");
        let body = String::from_utf8(body.to_vec()).expect("utf8");
        answers.push((page.to_string(), comparable(&body)));
    }
    answers
}

#[tokio::test]
async fn precise_results_ignore_inferred_links() {
    let project = shop();
    // SAFETY: the only test of this process.
    unsafe {
        std::env::set_var("HOME", &project.home);
        std::env::set_var("CAIRN_HOME", &project.home);
    }
    let conn = Connection::open(&project.db).expect("open store");
    let label_calls = "SELECT COUNT(*) FROM inferred_links l JOIN symbols s ON s.id = l.target_id
        WHERE s.qualified_name = 'flat-discount.FlatDiscount.label'";
    assert_eq!(count(&conn, label_calls), 4);

    let present = answers(&project).await;
    let (_, story) = &present[QUESTIONS.len() - 1];
    assert!(
        story.contains("  3.     label  src/pricing/flat-discount.ts:8\n"),
        "a method with one precise call is a step, not a helper: {story}"
    );

    conn.execute("DELETE FROM inferred_links", [])
        .expect("delete the inferred links");
    let deleted = answers(&project).await;
    for ((question, present), (_, deleted)) in present.iter().zip(&deleted) {
        assert_eq!(present, deleted, "{question}");
    }
}
