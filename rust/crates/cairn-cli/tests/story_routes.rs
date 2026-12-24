//! `cairn story` from NestJS and router-style routes, on real indexes.

mod common;

use std::path::{Path, PathBuf};

use cairn_build::scip::proto;
use common::{Fixture, Run, run_cairn};
use prost::Message;
use serde_json::{Value, json};

const BULK_STORY: &str = "As a clerk I want to import orders in bulk.";
const BULK_ROUTE: &str = "POST /orders/bulk";
const NOTE: &str = "This index has no routes or inferred links. Run `cairn index` to add them.\n";

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../tests/fixtures")
        .join(name)
}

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

/// A repository holding only a copy of the fixture `source`; not built.
fn project(tag: &str, source: &str) -> Fixture {
    let project = Fixture::new(tag);
    std::fs::remove_file(project.repo.join("mod.py")).expect("remove the default source");
    copy_dir(&fixture(source), &project.repo);
    project
}

/// The NestJS shop, where the test implementation of `OrderRepo` calls a helper.
fn shop(tag: &str) -> Fixture {
    let project = project(tag, "nestjs-shop");
    edit(
        &project.repo.join("src/orders/orders.service.spec.ts"),
        |spec| {
            let calling = spec.replace(
                "this.rows.set(order.id, order);",
                "this.rows.set(order.id, copyOf(order));",
            );
            assert_ne!(calling, spec);
            calling + "\nfunction copyOf(order: Order): Order {\n  return { ...order };\n}\n"
        },
    );
    build(&project);
    project
}

/// Builds from inside the repository, where the stories are asked too: source paths resolve there.
fn build(project: &Fixture) {
    let (ok, output) = project.build_from_repo();
    assert!(ok, "{output}");
}

fn edit(path: &Path, change: impl FnOnce(String) -> String) {
    let source = std::fs::read_to_string(path).expect("read source");
    std::fs::write(path, change(source)).expect("write source");
}

fn story(project: &Fixture, env: &[(&str, &str)], args: &[&str]) -> Run {
    let args = [&["story", "--db", &project.db], args].concat();
    run_cairn(&project.home, Some(&project.repo), env, &args, None)
}

fn answer(project: &Fixture, args: &[&str]) -> String {
    let run = story(project, &[], args);
    assert!(run.ok() && run.stderr.is_empty(), "{}", run.report());
    run.stdout
}

fn steps(report: &str) -> Vec<&str> {
    report
        .lines()
        .skip_while(|line| *line != "Steps:")
        .skip(1)
        .take_while(|line| line.starts_with("  "))
        .collect()
}

const BULK_STEPS: [&str; 14] = [
    "  1. create  src/orders/orders.controller.ts:9  route POST /orders/bulk",
    "  2.   create  src/orders/orders.controller.ts:10  handler",
    "  3.     create  src/orders/orders.service.ts:15",
    "  4.       priceOf  src/pricing/pricing.service.ts:9",
    "  5.         apply  src/pricing/price-rule.ts:10  inferred via PriceRule, implemented by PriceRule",
    "  6.           round  src/pricing/price-rule.ts:14  inferred",
    "  7.           discount  src/pricing/flat-discount.ts:4  inferred via PriceRule, extended by FlatDiscount",
    "  8.           discount  src/pricing/percent-discount.ts:5  inferred via PriceRule, extended by PercentDiscount",
    "  9.       record  src/audit/audit-log.ts:8",
    "  10.         push  src/shared/event-queue.ts:4",
    "  11.       save  src/orders/file-order.repo.ts:10  inferred via OrderRepo, implemented by FileOrderRepo",
    "  12.       save  src/orders/sql-order.repo.ts:14  inferred via OrderRepo, implemented by SqlOrderRepo",
    "  13.         toRow  src/orders/sql-order.repo.ts:6  inferred",
    "  14.       save  src/orders/orders.service.spec.ts:12  inferred via OrderRepo, implemented by InMemoryOrderRepo [test]",
];

#[test]
fn story_follows_nest_route_to_each_implementation() {
    let project = shop("story-nest");

    let by_text = answer(&project, &[BULK_STORY]);
    let by_label = answer(&project, &[BULK_STORY, "--entry", BULK_ROUTE]);
    for (report, picked) in [(&by_text, "auto"), (&by_label, "entry")] {
        let entry = report.lines().nth(1).expect("entry line");
        assert!(
            entry.starts_with(&format!(
                "Entry: POST /orders/bulk -> create  src/orders/orders.controller.ts:9  [{picked}; "
            )),
            "{entry}"
        );
        assert_eq!(steps(report), BULK_STEPS);
    }
    let other_entry = answer(&project, &[BULK_STORY, "--entry", "GET /orders/:id"]);
    assert!(
        other_entry
            .lines()
            .skip_while(|line| !line.starts_with("Other candidates"))
            .take_while(|line| *line != "Steps:")
            .any(|line| line
                .contains("  POST /orders/bulk -> create  src/orders/orders.controller.ts:9  id=")),
        "{other_entry}"
    );

    let leaves = by_label
        .lines()
        .find(|line| line.starts_with("Leaves the repo"))
        .expect("calls into libraries");
    assert!(leaves.contains("query (save src/orders/sql-order.repo.ts:15, inferred)"));
    assert!(!leaves.contains("orders.service.ts"), "{leaves}");

    for line in [
        "  s3[\"3. create\"]",
        "  s12[\"12. save (inferred) via OrderRepo, implemented by SqlOrderRepo\"]",
        "  s13[\"13. toRow (inferred)\"]",
        "  s14[\"14. save (inferred) via OrderRepo, implemented by InMemoryOrderRepo [test]\"]",
        "  s2 --> s3",
        "  s3 --> s12",
        "  s12 --> s13",
        "  s3 --> s14",
    ] {
        assert!(by_label.lines().any(|l| l == line), "{line} in {by_label}");
    }

    let report = answer(&project, &[BULK_STORY, "--entry", BULK_ROUTE, "--json"]);
    let report: Value = serde_json::from_str(&report).expect("story JSON");
    assert_eq!(report["entry"]["label"], "POST /orders/bulk -> create");
    let marks: Vec<Value> = report["steps"]
        .as_array()
        .expect("steps")
        .iter()
        .map(|s| json!([s["parent"], s["inferred"], s["reason"], s["test"]]))
        .collect();
    assert_eq!(marks.len(), BULK_STEPS.len());
    assert_eq!(
        json!(marks[..4]),
        json!([
            [null, null, null, null],
            [1, null, null, null],
            [2, null, null, null],
            [3, null, null, null],
        ])
    );
    assert_eq!(
        json!(marks[10..]),
        json!([
            [3, true, "via OrderRepo, implemented by FileOrderRepo", null],
            [3, true, "via OrderRepo, implemented by SqlOrderRepo", null],
            [12, true, null, null],
            [
                3,
                true,
                "via OrderRepo, implemented by InMemoryOrderRepo",
                true
            ],
        ])
    );
}

#[test]
fn an_interface_call_a_scip_index_gives_no_target_is_no_exit_of_the_story() {
    let project = shop("story-scip");
    let service = "src/orders/orders.service.ts";
    let wide = |source: String| source.replace("await this.repo", "/* é */ await this.repo");
    edit(&project.repo.join(service), wide);
    build(&project);
    let source = std::fs::read_to_string(project.repo.join(service)).expect("service");
    let call = |name: &str, symbol: &str| {
        let (line, column) = source
            .lines()
            .enumerate()
            .find_map(|(line, text)| {
                let (before, _) = text.split_once(name)?;
                Some((line as i32, before.encode_utf16().count() as i32))
            })
            .expect("a line with the call");
        proto::Occurrence {
            symbol: format!("scip-typescript npm core 1.0.0 src/`ports.ts`/{symbol}()."),
            typed_range: Some(proto::occurrence::TypedRange::SingleLineRange(
                proto::SingleLineRange {
                    line,
                    start_character: column,
                    end_character: column + name.len() as i32,
                },
            )),
            ..proto::Occurrence::default()
        }
    };
    let index = proto::Index {
        documents: vec![proto::Document {
            relative_path: service.to_string(),
            occurrences: vec![
                call("save", "OrderRepo#save"),
                call("record", "AuditLog#record"),
            ],
            ..proto::Document::default()
        }],
        ..proto::Index::default()
    };
    std::fs::write(project.repo.join("index.scip"), index.encode_to_vec()).expect("index");
    let import = ["import-scip", "index.scip", "--db", &project.db];
    let imported = run_cairn::<&str, &str>(&project.home, Some(&project.repo), &[], &import, None);
    assert!(imported.ok(), "{}", imported.report());

    let report = answer(&project, &[BULK_STORY, "--entry", BULK_ROUTE]);
    let saves = |line: &&&str| line.contains(" save ") && line.contains("inferred via OrderRepo");
    assert_eq!(steps(&report).iter().filter(saves).count(), 3, "{report}");
    let exits = report
        .lines()
        .find_map(|line| line.strip_prefix("Leaves the repo (unresolved calls): "))
        .expect("exits");
    assert!(
        exits.starts_with("AuditLog#record (create src/orders/orders.service.ts:18), appendFile ("),
        "{exits}"
    );
    assert!(!exits.contains("#save"), "{exits}");
}

#[test]
fn confirmed_nest_story_answers_again_after_a_rebuild() {
    let project = shop("story-confirmed");
    answer(&project, &[BULK_STORY, "--entry", BULK_ROUTE, "--confirm"]);

    edit(
        &project.repo.join("src/orders/orders.controller.ts"),
        |source| format!("// Orders\n{source}"),
    );
    build(&project);

    let again = answer(&project, &[BULK_STORY]);
    let entry = again.lines().nth(1).expect("entry line");
    assert!(
        entry.starts_with(
            "Entry: POST /orders/bulk -> create  src/orders/orders.controller.ts:10  [cached; "
        ),
        "{entry}"
    );
    let mut moved = BULK_STEPS;
    moved[0] = "  1. create  src/orders/orders.controller.ts:10  route POST /orders/bulk";
    moved[1] = "  2.   create  src/orders/orders.controller.ts:11  handler";
    assert_eq!(steps(&again), moved);
}

/// What a cached answer and a recheck say, whatever kept the implementations out.
const CUT: &str = "implementations of an interface or abstract class may be missing: \
                   they were not part of this flow when it was confirmed";
const INCOMPLETE: &str = "\n## Incomplete\n\nImplementations of an interface or abstract class \
                          that this flow calls were not part of it when it was confirmed: a \
                          depth or size limit kept them out, or only middleware the story is not \
                          about calls them. ";

#[test]
fn a_flow_confirmed_without_its_implementations_says_so_when_it_answers() {
    let project = shop("story-confirmed-cut");
    let json = |args: &[&str]| -> Value {
        serde_json::from_str(&answer(&project, &[args, &["--json"]].concat())).expect("JSON")
    };
    let stored = |confirmed: &Value| {
        let memory = confirmed["confirmed"]["memory"].as_str().expect("memory");
        let folder = Path::new(&project.db).with_file_name(".knowledge");
        std::fs::read_to_string(folder.join(format!("{memory}.md"))).expect("stored flow")
    };
    let skill = || {
        let name = "cairn-flow-as-a-clerk-i-want-to-import-orders-in-bulk";
        let folder = project.repo.join(".agents/skills").join(name);
        std::fs::read_to_string(folder.join("SKILL.md")).expect("flow skill")
    };
    let shallow = ["--max-depth", "1"];
    let by_route = [BULK_STORY, "--entry", BULK_ROUTE, "--confirm"];

    let cut = json(&[&by_route[..], &shallow].concat());
    assert_eq!(cut["implementations_missing"], true);
    assert!(skill().contains(INCOMPLETE), "{}", skill());
    let advised = json(&[BULK_STORY, "--no-cache"]);
    assert_eq!(advised["steps"].as_array().map(Vec::len), Some(14));
    let confirmed_again = json(&[BULK_STORY, "--confirm"]);
    assert_eq!(confirmed_again["entry"]["picked"], "cached");
    for cached in [&confirmed_again, &json(&[BULK_STORY])] {
        assert_eq!(cached["implementations_missing"], true, "{cached}");
        assert_eq!(cached["exits"], json!([]));
    }
    let text = answer(&project, &[BULK_STORY]);
    let line = format!("  ({CUT})");
    assert!(text.lines().any(|l| l == line), "{text}");

    let recheck = [&["--recheck"][..], &shallow].concat();
    let text = answer(&project, &recheck);
    let line = format!("  {CUT}");
    assert!(text.starts_with("unchanged: "), "{text}");
    assert!(text.lines().any(|l| l == line), "{text}");
    assert_eq!(json(&recheck)["flows"][0]["implementations_missing"], true);

    let whole = json(&by_route);
    assert!(!stored(&whole).contains("implementations_missing"));
    assert!(!skill().contains("Incomplete"), "{}", skill());
    let cached = json(&[BULK_STORY]);
    assert_eq!(cached["entry"]["picked"], "cached");
    let rechecked = json(&["--recheck"]);
    for report in [&whole, &cached, &rechecked["flows"][0]] {
        assert_eq!(report.get("implementations_missing"), None, "{report}");
    }
}

#[test]
fn a_flow_with_closed_middleware_does_not_blame_a_limit() {
    let project = Fixture::new("story-middleware");
    for (name, source) in [
        (
            "routes.ts",
            "import { authenticate } from './session';\nimport { createOrder } from './orders';\n\
             export function mount(router) {\n  \
             router.post('/orders', authenticate, createOrder);\n}\n",
        ),
        (
            "session.ts",
            "export interface SessionStore { load(token: string): void; }\n\
             export class DbSessions implements SessionStore {\n  \
             load(token: string) { return token; }\n}\n\
             export function authenticate(token: string, sessions: SessionStore) {\n  \
             sessions.load(token);\n}\n",
        ),
        (
            "orders.ts",
            "export function createOrder(order) {\n  return order;\n}\n",
        ),
    ] {
        std::fs::write(project.repo.join(name), source).expect("source");
    }
    build(&project);

    let deepest = ["Create an order", "--max-depth", "20"];
    let fresh = answer(&project, &[&deepest[..], &["--confirm"]].concat());
    let call = "load (authenticate session.ts:6, implementations not shown)";
    assert!(fresh.contains(call), "{fresh}");
    let cached = answer(&project, &deepest);
    let line = format!("  ({CUT})");
    assert!(cached.lines().any(|l| l == line), "{cached}");
    let recheck = answer(&project, &["--recheck", "--max-depth", "20"]);
    let line = format!("  {CUT}");
    assert!(recheck.lines().any(|l| l == line), "{recheck}");
    let skill = project
        .repo
        .join(".agents/skills/cairn-flow-create-an-order/SKILL.md");
    let skill = std::fs::read_to_string(skill).expect("flow skill");
    assert!(skill.contains(INCOMPLETE), "{skill}");
}

#[test]
fn a_recheck_goes_as_deep_as_the_flow_was_confirmed() {
    let project = Fixture::new("story-depth");
    let chain: String = (0..12)
        .map(|i| format!("export function stage{i}() {{\n  stage{}();\n}}\n", i + 1))
        .collect();
    std::fs::write(
        project.repo.join("chain.ts"),
        chain + "export function stage12() {}\n",
    )
    .expect("source");
    build(&project);
    let confirm = ["Run the stages", "--entry", "stage0", "--confirm", "--json"];
    let steps_and_depth = |args: &[&str]| {
        let report: Value = serde_json::from_str(&answer(&project, args)).expect("story JSON");
        let memory = report["confirmed"]["memory"].as_str().expect("memory");
        let folder = Path::new(&project.db).with_file_name(".knowledge");
        let flow = std::fs::read_to_string(folder.join(format!("{memory}.md"))).expect("flow");
        let depth = flow
            .lines()
            .find_map(|line| line.strip_prefix("path_max_depth: "))
            .map(str::to_string);
        (report["steps"].as_array().map(Vec::len), depth)
    };
    for (depth, steps) in [("20", 13), ("2", 3)] {
        let deep = [&confirm[..], &["--max-depth", depth]].concat();
        let stored = (Some(steps), Some(depth.to_string()));
        assert_eq!(steps_and_depth(&deep), stored);
        let from_cache = ["Run the stages", "--confirm", "--json"];
        assert_eq!(steps_and_depth(&from_cache), stored, "confirmed again");
        let recheck = answer(&project, &["--recheck"]);
        assert!(recheck.starts_with("unchanged: "), "{recheck}");
    }
    let other_depth = story(&project, &[], &["--recheck", "--max-depth", "3"]);
    assert_eq!(other_depth.code, Some(1), "{}", other_depth.report());
    assert!(other_depth.stdout.contains("new steps: stage3 "));

    assert_eq!(steps_and_depth(&confirm), (Some(9), None));
    let recheck = answer(&project, &["--recheck"]);
    assert!(recheck.starts_with("unchanged: "), "{recheck}");
}

#[test]
fn router_call_story_matches_recorded_baseline() {
    let project = project("story-router", "nestjs-baseline/router-story/project");
    build(&project);
    let recorded = fixture("nestjs-baseline/router-story");
    let story_file = recorded.join("story.md");
    let story_file = story_file.to_str().expect("utf8 path");
    for (flags, name) in [(&[][..], "story.txt"), (&["--json"][..], "story.json")] {
        let expected = std::fs::read_to_string(recorded.join(name)).expect("recording");
        let args = [&["--file", story_file], flags].concat();
        assert_eq!(answer(&project, &args), expected, "{name}");
    }
}

#[test]
fn older_index_note_follows_the_code_a_story_shows() {
    let project = project("story-older", "nestjs-baseline/older-index/project");
    std::fs::copy(fixture("nestjs-baseline/older-index/store.kg"), &project.db)
        .expect("older index");
    let notes = |env: &[(&str, &str)], args: &[&str], code: i32, note: &str| {
        let run = story(&project, env, args);
        assert_eq!(run.code, Some(code), "{args:?}: {}", run.report());
        assert_eq!(run.stderr, note, "{args:?}");
    };
    let read_only = [("CAIRN_READ_ONLY", "1")];
    notes(&read_only, &["Create a payment"], 0, NOTE);
    notes(&[], &["Create a payment", "--json"], 0, NOTE);
    notes(&[], &["Pay", "--entry", "POST /payments"], 1, NOTE);

    let python = ["Settle the payments", "--entry", "settle", "--confirm"];
    notes(&[], &python, 0, "");
    notes(&[], &["--recheck"], 0, "");
    let typescript = ["Create a payment", "--entry", "createPayment", "--confirm"];
    notes(&[], &typescript, 0, NOTE);
    notes(&[], &["--recheck"], 0, NOTE);
}
