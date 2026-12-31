use std::path::{Path, PathBuf};
use std::process::Stdio;

use clap::CommandFactory;

use crate::common::binary_command;
use crate::fixture::program;

/// Wide enough that no help line is wrapped.
const UNWRAPPED: usize = 100_000;

fn help(home: &Path, columns: usize, command: &[String]) -> Vec<String> {
    let args: Vec<&str> = command
        .iter()
        .map(String::as_str)
        .chain(["--help"])
        .collect();
    let columns = columns.to_string();
    let env = [("COLUMNS", columns.as_str())];
    let output = binary_command(&program(), home, Some(home), &env, &args)
        .env_remove("NO_COLOR")
        .env_remove("CLICOLOR")
        .env_remove("CLICOLOR_FORCE")
        .stdin(Stdio::null())
        .output()
        .expect("spawn cairn");
    assert!(output.status.success(), "{args:?}: {output:?}");
    let text = String::from_utf8(output.stdout).expect("utf8 help");
    text.lines()
        .map(|line| line.trim_end().to_string())
        .filter(|line| !line.is_empty())
        .collect()
}

fn command_paths(command: &clap::Command, path: &[String], paths: &mut Vec<Vec<String>>) {
    paths.push(path.to_vec());
    for sub in command.get_subcommands() {
        if !sub.is_hide_set() && sub.get_name() != "help" {
            let below = [path, &[sub.get_name().to_string()]].concat();
            command_paths(sub, &below, paths);
        }
    }
}

fn words(line: &str) -> Vec<&str> {
    line.split_whitespace().collect()
}

fn indent(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

/// The column the later lines of `line` start at: that of its description, else its own indent.
fn text_column(line: &str) -> usize {
    if let Some(usage) = line.strip_prefix("Usage: ") {
        return line.len() - usage.len();
    }
    let text = line.trim_start();
    match text.find("  ") {
        Some(gap) => line.len() - text[gap..].trim_start().len(),
        None => indent(line),
    }
}

/// Every line of `narrow` is a filled piece of one line of `wide`, under that line's text column.
fn assert_wrapped_once(wide: &[String], narrow: &[String], width: usize, command: &[String]) {
    let mut rest = narrow.iter();
    for logical in wide {
        let wanted = words(logical);
        let mut group = vec![rest.next().expect("a line for every unwrapped line")];
        let mut found = words(group[0]);
        while found.len() < wanted.len() {
            let line = rest.next().expect("the rest of a wrapped line");
            found.extend(words(line));
            group.push(line);
        }
        assert_eq!(found, wanted, "{command:?} at {width}");
        for line in &group {
            assert!(
                line.chars().count() <= width || words(line).len() == 1,
                "{command:?} at {width}: too long: {line:?}"
            );
        }
        let mut column = text_column(logical);
        // A narrow option list gives the name its own line and the description the next.
        if group.len() > 1 && group[0] == logical[..column].trim_end() {
            group.remove(0);
            column = indent(group[0]);
        }
        for pair in group.windows(2) {
            assert_eq!(indent(pair[1]), column, "{command:?} at {width}: {pair:?}");
            let next = words(pair[1])[0].chars().count();
            assert!(
                pair[0].chars().count() + 1 + next > width,
                "{command:?} at {width}: not filled: {pair:?}"
            );
        }
    }
    assert_eq!(rest.next(), None, "{command:?} at {width}: lines left over");
}

#[test]
fn help_is_wrapped_once() {
    let home = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("help-is-wrapped-once");
    std::fs::create_dir_all(&home).expect("home");
    let mut paths = Vec::new();
    command_paths(&cairn_cli::cli::Cli::command(), &[], &mut paths);
    for command in &paths {
        let wide = help(&home, UNWRAPPED, command);
        for width in [60, 100] {
            assert_wrapped_once(&wide, &help(&home, width, command), width, command);
        }
    }

    let narrow = help(&home, 60, &[]).join("\n");
    for rows in [
        "  init              Register this workspace with cairn's\n                    central store\n",
        "  index             Index the workspace step by step, ending\n                    with route and link counts\n",
    ] {
        assert!(narrow.contains(rows), "{narrow}");
    }
}
