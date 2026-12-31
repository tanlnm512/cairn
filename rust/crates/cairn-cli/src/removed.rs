//! The answers to removed commands and options, given before the command line is parsed.

const NAME_MATCHES: &str = "name matches already show when nothing precise is found";
const NOTHING: &str = "nothing replaces it";
const BY_NAME: &str = "use a qualified name or '--strict'";

/// The first matching row answers, so a subcommand stands before its group.
const COMMANDS: &[(&[&str], &str)] = &[
    (
        &["compass", "flow"],
        "use the MCP tool generate_flow or 'cairn knowledge workflow add'",
    ),
    (&["compass"], NOTHING),
    (&["wiki", "generate"], NOTHING),
    (&["wiki", "status"], NOTHING),
    (&["wiki", "retry"], NOTHING),
    (&["wiki", "export"], NOTHING),
    (&["wiki", "enrich"], NOTHING),
    (&["wiki", "import"], "use 'cairn knowledge import PATH'"),
    (&["wiki", "show"], "use 'cairn knowledge show ID'"),
    (&["wiki", "remove"], "use 'cairn knowledge remove ID'"),
    (&["wiki"], "use 'cairn knowledge'"),
    (&["task"], NOTHING),
    (
        &["dataflow"],
        "use 'cairn impact SYMBOL' or 'cairn callers SYMBOL'",
    ),
    (&["pack"], "use 'cairn search', or the MCP tool explore"),
    (
        &["review"],
        "use 'cairn impact --diff --base REF', and 'cairn memory record' for what a review taught",
    ),
    (&["build"], "use 'cairn index'"),
    (&["stats"], "use 'cairn status --details'"),
    (&["blast"], "use 'cairn impact --diff'"),
    (
        &["knowledge", "ingest"],
        "use 'cairn knowledge import --staged'",
    ),
];

const OPTIONS: &[(&[&str], &str, &str)] = &[
    (&["callers"], "--fuzzy", NAME_MATCHES),
    (&["callees"], "--fuzzy", NAME_MATCHES),
    (&["impact"], "--fuzzy", NOTHING),
    (&["path"], "--fuzzy", NOTHING),
    (
        &["search"],
        "--all-stores",
        "run 'cairn search' in each workspace",
    ),
    (&["impact"], "--guard", BY_NAME),
    (&["impact"], "--threshold", BY_NAME),
    (&["skill", "generate"], "--polish", NOTHING),
    (&["metrics"], "--tasks", NOTHING),
];

/// The line a removed command or option answers with; `args` excludes argv[0].
pub(crate) fn removed_line(args: &[String]) -> Option<String> {
    let typed: Vec<&str> = args
        .iter()
        .map(String::as_str)
        .take_while(|&arg| arg != "--")
        .collect();
    let path = command_path(&typed)?;
    removed_command(&path).or_else(|| removed_option(&path, &typed))
}

/// The command word and the word after it, past options and `help`.
fn command_path<'a>(typed: &[&'a str]) -> Option<[&'a str; 2]> {
    let mut args = typed.iter().copied();
    let mut words = std::iter::from_fn(move || {
        loop {
            match args.next()? {
                "--color" => {
                    args.next();
                }
                arg if arg.starts_with('-') => {}
                word => return Some(word),
            }
        }
    });
    let command = words.find(|&word| word != "help")?;
    let subcommand = match command {
        "compass" | "wiki" | "knowledge" => words.find(|&word| word != "help"),
        _ => words.next(),
    };
    Some([command, subcommand.unwrap_or_default()])
}

fn removed_command(path: &[&str]) -> Option<String> {
    let (name, instead) = COMMANDS.iter().find(|(name, _)| path.starts_with(name))?;
    Some(removal(&format!("cairn {}", name.join(" ")), instead))
}

fn removed_option(path: &[&str], typed: &[&str]) -> Option<String> {
    typed.iter().find_map(|arg| {
        let option = arg.split_once('=').map_or(*arg, |(option, _)| option);
        OPTIONS
            .iter()
            .find(|(name, removed, _)| path.starts_with(name) && option == *removed)
            .map(|(_, removed, instead)| removal(removed, instead))
    })
}

fn removal(name: &str, instead: &str) -> String {
    format!("'{name}' was removed; {instead}.")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(args: &[&str]) -> Option<String> {
        let args: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
        removed_line(&args)
    }

    #[test]
    fn kept_names_and_words_after_a_double_dash_are_not_removed() {
        for args in [
            &["search", "--threshold", "0.5", "refund"][..],
            &["search", "--", "--all-stores"],
            &["search", "pack"],
            &["callers", "--", "--fuzzy"],
            &["--", "pack"],
            &["search", "stats"],
            &["knowledge", "show", "ingest"],
            &["update"],
            &["build-graph"],
            &["skill", "install", "--polish"],
        ] {
            assert_eq!(line(args), None, "{args:?}");
        }
    }

    #[test]
    fn a_color_value_is_not_read_as_the_command() {
        let expected = "'--tasks' was removed; nothing replaces it.";
        let answer = line(&["--color", "never", "metrics", "--tasks"]);
        assert_eq!(answer.as_deref(), Some(expected));
    }
}
