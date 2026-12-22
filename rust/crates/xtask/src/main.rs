//! Repository dev gates and replay oracles: `cargo xtask <command> [args]`.

use std::process::ExitCode;

mod agent_eval;
mod baseline;
mod bump;
mod check_doc_links;
mod cli_golden;
mod cli_smoke;
mod closure_bench;
mod comment_style;
mod conformance_table;
mod corner_store;
mod deps_baseline;
mod flow_bench;
mod flow_coverage;
mod golden_record;
mod kg_diff;
mod kg_normalize;
mod module_map;
mod parity;
#[cfg(test)]
mod release_contract;
mod rust_extract;
mod scip_fixture;
mod search_bench;
mod skill_evals;
mod verify_protection;

const COMMANDS: &[&str] = &[
    "parity",
    "golden-record",
    "cli-golden",
    "kg-normalize",
    "kg-diff",
    "corner-store",
    "deps-baseline",
    "flow-coverage",
    "flow-bench",
    "module-map",
    "baseline",
    "closure-bench",
    "comment-style",
    "check-doc-links",
    "conformance-table",
    "verify-protection",
    "skill-evals",
    "agent-eval",
    "cli-smoke",
    "scip-fixture",
    "search-bench",
    "bump",
];

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some((command, rest)) = args.split_first() else {
        eprintln!(
            "usage: cargo xtask <command> [args]\ncommands: {}",
            COMMANDS.join(", ")
        );
        return ExitCode::from(2);
    };
    match command.as_str() {
        "parity" => parity::run(rest),
        "golden-record" => golden_record::run(rest),
        "cli-golden" => cli_golden::run(rest),
        "kg-normalize" => kg_normalize::run(rest),
        "kg-diff" => kg_diff::run(rest),
        "corner-store" => corner_store::run(rest),
        "deps-baseline" => deps_baseline::run(rest),
        "flow-coverage" => flow_coverage::run(rest),
        "flow-bench" => flow_bench::run(rest),
        "module-map" => module_map::run(rest),
        "baseline" => baseline::run(rest),
        "closure-bench" => closure_bench::run(rest),
        "comment-style" => comment_style::run(rest),
        "check-doc-links" => check_doc_links::run(rest),
        "conformance-table" => conformance_table::run(rest),
        "verify-protection" => verify_protection::run(rest),
        "skill-evals" => skill_evals::run(rest),
        "agent-eval" => agent_eval::run(rest),
        "cli-smoke" => cli_smoke::run(rest),
        "scip-fixture" => scip_fixture::run(rest),
        "search-bench" => search_bench::run(rest),
        "bump" => bump::run(rest),
        other => {
            eprintln!(
                "unknown command `{other}`; commands: {}",
                COMMANDS.join(", ")
            );
            ExitCode::from(2)
        }
    }
}
