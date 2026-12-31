//! Root help presentation: clap styles, grouped command sections, examples.

use std::collections::HashSet;

use clap::Command;
use clap::builder::styling::{AnsiColor, Color, Style, Styles};

use crate::display::{LABEL, layout_width, paint_with};
use crate::ui;

/// clap's styles: only section titles and the error prefix have colour or bold.
pub const STYLES: Styles = Styles::plain()
    .header(Style::new().bold())
    .usage(Style::new().bold())
    .error(
        Style::new()
            .bold()
            .fg_color(Some(Color::Ansi(AnsiColor::Red))),
    );

/// The one width help is wrapped at, by cairn and by clap alike.
pub fn width() -> usize {
    layout_width().unwrap_or(100)
}

/// Root help template: native usage/options blocks, grouped sections as after-help.
pub const ROOT_TEMPLATE: &str = "\
{before-help}{about-with-newline}
{usage-heading} {usage}

{options}{after-help}\
";

/// Root help section order; every visible top-level command appears once.
const SECTIONS: &[(&str, &[&str])] = &[
    (
        "Graph store",
        &[
            "init",
            "index",
            "census",
            "sync",
            "import-scip",
            "checkpoint",
            "embed",
        ],
    ),
    (
        "Query the graph",
        &[
            "def", "callers", "callees", "search", "grep", "path", "impact", "deps", "map", "tree",
        ],
    ),
    (
        "Understand & review",
        &["context", "story", "rationale", "viz"],
    ),
    (
        "Knowledge & memory",
        &[
            "knowledge",
            "memory",
            "skill",
            "term",
            "validate",
            "validate-paths",
            "verify",
        ],
    ),
    (
        "System",
        &[
            "config",
            "doctor",
            "status",
            "metrics",
            "report",
            "connect",
            "dashboard",
            "serve",
            "hooks",
            "install-agents",
            "uninstall-agents",
            "uninstall",
            "upgrade",
            "version",
        ],
    ),
];

/// Per-command `Examples:` footers, applied to the parsed command tree.
const EXAMPLES: &[(&str, &str)] = &[
    (
        "index",
        "Examples:\n  cairn index\n  cairn index --workspace ../shop --db /tmp/shop.kg",
    ),
    (
        "census",
        "Examples:\n  cairn census\n  cairn census --workspace ../shop --yes",
    ),
    (
        "sync",
        "Examples:\n  cairn sync\n  cairn sync --repo cairn --diff-ref HEAD~1..HEAD",
    ),
    (
        "search",
        "Examples:\n  cairn search \"how the store path is resolved\"\n  cairn search --scope code --mode keyword --kind function \"build_graph*\"\n  cairn search --scope memory --tier tribal --json \"release flow\"",
    ),
    (
        "def",
        "Examples:\n  cairn def build_graph\n  cairn def --json build_graph",
    ),
    ("callers", "Examples:\n  cairn callers build_graph"),
    (
        "story",
        "Examples:\n  cairn story --file story.md\n  cairn story --json --entry-id <id> \"As a reader I want to comment on an article\"",
    ),
    (
        "install-agents",
        "Examples:\n  cairn install-agents --client claude --scope workspace\n  cairn install-agents --refresh --all-workspaces",
    ),
];

/// Break each usage line longer than the help width; clap wraps all help text but that one.
pub fn wrap_usages(cmd: &mut Command) {
    const HEADING: usize = "Usage: ".len();
    for sub in cmd.get_subcommands_mut().filter(|sc| visible(sc)) {
        let usage = sub.render_usage().to_string();
        if usage.chars().count() > width() {
            let broken = ui::wrap(&usage, HEADING, Some(width())).join("\n");
            *sub = sub.clone().override_usage(broken[HEADING..].to_string());
        }
        wrap_usages(sub);
    }
}

/// A subcommand that shows in the root listing (clap's auto `help` excluded).
fn visible(sc: &Command) -> bool {
    !sc.is_hide_set() && sc.get_name() != "help"
}

/// Grouped command sections for the root help; unlisted commands fall into "Other".
pub fn root_after_help(cmd: &Command, color: bool) -> String {
    let listed: HashSet<&str> = SECTIONS
        .iter()
        .flat_map(|(_, names)| names.iter().copied())
        .collect();
    let mut other: Vec<&str> = cmd
        .get_subcommands()
        .filter(|sc| visible(sc) && !listed.contains(sc.get_name()))
        .map(|sc| sc.get_name())
        .collect();
    other.sort_unstable();

    let name_width = cmd
        .get_subcommands()
        .filter(|sc| visible(sc))
        .map(|sc| sc.get_name().len())
        .max()
        .unwrap_or(0);
    let indent = 2 + name_width + 2;
    let wrap = |text: &str, hang| ui::wrap(text, hang, Some(width())).join("\n");

    let mut out = String::new();
    let mut render = |title: &str, names: &[&str]| {
        if !names.is_empty() {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(&paint_with(color, LABEL, title));
            out.push('\n');
            for name in names {
                let about = cmd
                    .find_subcommand(name)
                    .and_then(|sc| sc.get_about())
                    .map(|about| about.to_string())
                    .unwrap_or_default();
                out.push_str(&wrap(&format!("  {name:<name_width$}  {about}"), indent));
                out.push('\n');
            }
        }
    };
    for (title, names) in SECTIONS {
        render(title, names);
    }
    if !other.is_empty() {
        render("Other", &other);
    }
    out.push('\n');
    out.push_str(&wrap(
        "Run 'cairn <command> --help' for more information on a command.",
        0,
    ));
    out
}

/// Attach the per-command example footers; unknown names are skipped.
pub fn apply_examples(cmd: &mut Command) {
    for &(name, text) in EXAMPLES {
        if let Some(sub) = cmd.find_subcommand_mut(name) {
            *sub = sub.clone().after_help(text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::Cli;
    use crate::display::RESET;
    use clap::CommandFactory;

    fn visible_commands() -> Vec<String> {
        Cli::command()
            .get_subcommands()
            .filter(|sc| visible(sc))
            .map(|sc| sc.get_name().to_string())
            .collect()
    }

    /// `text` with every run of whitespace collapsed to one space.
    fn single_spaced(text: &str) -> String {
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn sections_cover_every_visible_top_level_command() {
        let listed: HashSet<&str> = SECTIONS
            .iter()
            .flat_map(|(_, names)| names.iter().copied())
            .collect();
        let visible = visible_commands();
        assert_eq!(visible.len(), listed.len(), "section/command count drift");
        for name in &visible {
            assert!(
                listed.contains(name.as_str()),
                "command {name} missing from SECTIONS"
            );
        }
        let cmd = Cli::command();
        for (_, names) in SECTIONS {
            for name in *names {
                let sc = cmd
                    .find_subcommand(name)
                    .unwrap_or_else(|| panic!("SECTIONS lists unknown command {name}"));
                assert!(!sc.is_hide_set(), "SECTIONS lists hidden command {name}");
            }
        }
    }

    #[test]
    fn root_after_help_renders_every_command_with_its_about() {
        let cmd = Cli::command();
        let text = root_after_help(&cmd, false);
        let collapsed = single_spaced(&text);
        for name in visible_commands() {
            assert!(text.contains(name.as_str()), "after_help missing {name}");
        }
        for sc in cmd.get_subcommands().filter(|sc| visible(sc)) {
            if let Some(about) = sc.get_about() {
                assert!(
                    collapsed.contains(&single_spaced(&about.to_string())),
                    "after_help about drift for {}",
                    sc.get_name()
                );
            }
        }
        assert!(!text.contains("Other"), "a command fell out of SECTIONS");
    }

    #[test]
    fn a_long_about_wraps_with_a_hanging_indent() {
        let _env = crate::test_env::EnvScope::new("help-width");
        // SAFETY: EnvScope holds the env lock for the rest of this test.
        unsafe { std::env::set_var("COLUMNS", "60") };
        let text = root_after_help(&Cli::command(), false);
        // SAFETY: still holding the env lock.
        unsafe { std::env::remove_var("COLUMNS") };

        let rows: Vec<&str> = text.lines().collect();
        let start = rows
            .iter()
            .position(|line| line.starts_with("  metrics "))
            .expect("metrics row");
        let wrapped: Vec<&&str> = rows[start + 1..]
            .iter()
            .take_while(|line| line.starts_with("   "))
            .collect();
        assert!(!wrapped.is_empty(), "the metrics about must wrap: {text}");
        let width = visible_commands().iter().map(String::len).max().unwrap();
        let column = " ".repeat(2 + width + 2);
        for line in wrapped {
            assert_eq!(
                &line[..line.len() - line.trim_start().len()],
                column,
                "a wrapped about must align with its column, not read as a command: {line:?}"
            );
        }
    }

    #[test]
    fn root_after_help_paints_when_color_is_on() {
        let cmd = Cli::command();
        let plain = root_after_help(&cmd, false);
        let styled = root_after_help(&cmd, true);
        assert!(!plain.contains('\x1b'));
        let title_bold_and_name_plain = format!("{LABEL}Graph store{RESET}\n  init ");
        assert!(styled.contains(&title_bold_and_name_plain), "{styled}");
    }

    #[test]
    fn examples_land_on_real_commands() {
        let mut cmd = Cli::command();
        apply_examples(&mut cmd);
        for &(name, text) in EXAMPLES {
            let sc = cmd
                .find_subcommand(name)
                .unwrap_or_else(|| panic!("EXAMPLES names unknown command {name}"));
            assert_eq!(
                sc.get_after_help().map(|h| h.to_string()),
                Some(text.to_string())
            );
        }
    }

    #[test]
    fn index_example_for_another_workspace_names_its_own_store() {
        let (_, text) = EXAMPLES
            .iter()
            .find(|(name, _)| *name == "index")
            .expect("index examples");
        for line in text.lines().filter(|line| line.contains("--workspace")) {
            assert!(
                line.contains("--db"),
                "replaces the current workspace's index: {line}"
            );
        }
    }
}
