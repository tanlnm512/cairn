//! The `system version` command.

use std::process::ExitCode;

pub fn run_version() -> ExitCode {
    println!("cairn {}", env!("CARGO_PKG_VERSION"));
    ExitCode::SUCCESS
}
