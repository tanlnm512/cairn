//! An index from a release without routes and inferred links keeps answering, and says what it lacks.

mod common;

use std::path::{Path, PathBuf};

use common::{Fixture, Run, run_cairn};

const NOTE: &str = "This index has no routes or inferred links. Run `cairn index` to add them.\n";

const PAY_CALLERS: &str = "\
src/payments.controller.ts:10  method createPayment  (repo)  [calls exact]
src/payments.service.ts:6  class PaymentsService  (repo)  [contains exact]
";
const PAY_IMPACT: &str = "\
Total impacted: 1

Depth 0 (1):
  createPayment                  src/payments.controller.ts  (repo)
";
const PYTHON_CALLERS: &str = "\
scripts/settle.py:2  function settle  (repo)  [calls exact]
scripts/settle.py:5  module settle  (repo)  [contains exact]
";

/// Commands that do not depend on routes or inferred links, with their usual exit code.
const OTHER_COMMANDS: [(&[&str], i32); 16] = [
    (&["stats"], 0),
    (&["def", "pay"], 0),
    (&["callees", "createPayment"], 0),
    (&["path", "--from", "createPayment", "--to", "pay"], 0),
    (&["map"], 0),
    (&["tree", "repo"], 0),
    (&["deps", "repo"], 1),
    (&["search", "payment", "--scope", "code"], 0),
    (&["grep", "charge"], 0),
    (&["viz", "--symbol", "pay"], 0),
    (&["compass", "generate", "src", "--dry-run"], 0),
    (&["rationale"], 0),
    (&["status"], 0),
    (&["metrics"], 0),
    (&["report"], 0),
    (&["doctor"], 0),
];

fn recorded() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../tests/fixtures/nestjs-baseline/older-index")
}

/// The recorded project with a copy of its older index.
fn older_project() -> Fixture {
    let project = Fixture::new("older-index");
    std::fs::remove_file(project.repo.join("mod.py")).expect("remove the default source");
    for folder in ["scripts", "src"] {
        let target = project.repo.join(folder);
        std::fs::create_dir(&target).expect("folder");
        for entry in std::fs::read_dir(recorded().join("project").join(folder)).expect("sources") {
            let entry = entry.expect("entry");
            std::fs::copy(entry.path(), target.join(entry.file_name())).expect("copy source");
        }
    }
    std::fs::copy(recorded().join("store.kg"), &project.db).expect("copy index");
    project
}

fn cairn(project: &Fixture, env: &[(&str, &str)], args: &[&str]) -> Run {
    let args = [args, &["--db", &project.db]].concat();
    run_cairn(&project.home, Some(&project.repo), env, &args, None)
}

/// Runs a command that has to succeed with exactly `stderr` on the error stream.
fn answer(project: &Fixture, env: &[(&str, &str)], args: &[&str], stderr: &str) -> String {
    let run = cairn(project, env, args);
    assert!(run.ok(), "{args:?}: {}", run.report());
    assert_eq!(run.stderr, stderr, "{args:?}");
    run.stdout
}

/// Asks about the TypeScript code, which gives `note`, and about the Python code, which never does.
fn ask(project: &Fixture, env: &[(&str, &str)], pay_callers: &str, note: &str) {
    let answer = |args: &[&str], note: &str| answer(project, env, args, note);
    assert_eq!(answer(&["callers", "pay"], note), pay_callers);
    assert!(answer(&["impact", "pay"], note).contains("createPayment"));
    assert!(
        answer(&["story", "Create a payment"], note).contains("  pay  src/payments.service.ts:")
    );
    assert_eq!(answer(&["callers", "net_amount"], ""), PYTHON_CALLERS);
}

#[test]
fn older_index_answers_with_one_note_until_reindexed() {
    let project = older_project();
    for env in [&[("CAIRN_READ_ONLY", "1")][..], &[]] {
        ask(&project, env, PAY_CALLERS, NOTE);
        assert_eq!(answer(&project, env, &["impact", "pay"], NOTE), PAY_IMPACT);
        for (args, code) in OTHER_COMMANDS {
            let run = cairn(&project, env, args);
            assert_eq!(run.code, Some(code), "{env:?} {args:?}: {}", run.report());
            assert_eq!(run.stderr, "", "{env:?} {args:?}");
        }
    }

    let controller = project.repo.join("src/payments.controller.ts");
    let source = std::fs::read_to_string(&controller).expect("source");
    let body = source
        .trim_end()
        .strip_suffix('}')
        .expect("end of the class");
    let edited = format!(
        "{body}\n  async retry(): Promise<string> {{\n    return this.payments.pay(1);\n  }}\n}}\n"
    );
    std::fs::write(&controller, edited).expect("edit");
    let synced = answer(&project, &[], &["sync"], NOTE);
    assert!(synced.contains("Synced: 1 reindexed"), "{synced}");
    assert!(answer(&project, &[], &["sync"], NOTE).contains("No changes detected"));
    let (first, rest) = PAY_CALLERS.split_once('\n').expect("two rows");
    let with_retry = format!(
        "{first}\nsrc/payments.controller.ts:14  method retry  (repo)  [calls exact]\n{rest}"
    );
    ask(&project, &[], &with_retry, NOTE);

    answer(&project, &[], &["index"], "");
    ask(&project, &[], &with_retry, "");
    answer(&project, &[], &["sync"], "");
    let through_interface = ["callers", "card.gateway.CardGateway.charge"];
    assert!(answer(&project, &[], &through_interface, "").contains("Inferred (1), "));
    let by_route = ["story", "Pay", "--entry", "POST /payments"];
    assert!(
        answer(&project, &[], &by_route, "").contains("Entry: POST /payments -> createPayment")
    );
}
