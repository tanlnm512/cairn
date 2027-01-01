//! The building blocks of all text output. Layout functions return lines; the caller prints them.

use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use crate::display::{
    ERROR, HINT, LABEL, SUCCESS, WARNING, layout_width, paint, paint_with, stderr_color_enabled,
    visible_width,
};

/// Spaces between a label and its value.
const LABEL_GAP: usize = 3;
/// Spaces between table columns.
const COLUMN_GAP: &str = "  ";
/// Indent of the later lines of a status line or a message.
const HANG: usize = 2;
/// Stands for a space that must not become a line break.
const HELD_SPACE: &str = "\u{E000}";

/// Paths that hold a space: the folders most printed paths start with, and what the user named.
static SPACED_PATHS: LazyLock<Vec<String>> = LazyLock::new(|| {
    let mut folders: Vec<String> = [
        std::env::home_dir(),
        std::env::current_dir().ok(),
        crate::store_paths::cairn_home(),
    ]
    .into_iter()
    .flatten()
    .chain(
        ["CAIRN_DB", "CAIRN_KNOWLEDGE", "CAIRN_WORKSPACE"]
            .into_iter()
            .filter_map(std::env::var_os)
            .map(PathBuf::from),
    )
    .map(|folder| folder.to_string_lossy().into_owned())
    .chain(["Library/Application Support".to_string()])
    .chain(typed_paths())
    .filter(|path| path.contains(' '))
    .collect();
    // A nested folder must match before the one around it is rewritten.
    folders.sort_by_key(|folder| std::cmp::Reverse(folder.len()));
    folders
});

/// The arguments, and option values after `=`, that name a path.
fn typed_paths() -> impl Iterator<Item = String> {
    std::env::args_os()
        .skip(1)
        .map(|argument| argument.to_string_lossy().into_owned())
        .map(|argument| match argument.split_once('=') {
            Some((option, value)) if option.starts_with("--") => value.to_string(),
            _ => argument,
        })
        .filter(|argument| {
            let path = Path::new(argument);
            path.is_absolute() || path.parent().is_some_and(|folder| folder.is_dir())
        })
}

/// A path for a message: no line break falls inside it. Only for text that goes to this module.
pub fn whole(path: impl std::fmt::Display) -> String {
    path.to_string().replace(' ', HELD_SPACE)
}

/// The sign of a status line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    Ok,
    Warn,
    Fail,
}

/// A table column; a numeric one is right aligned.
#[derive(Clone, Copy, Debug)]
pub struct Column<'a> {
    pub title: &'a str,
    pub numeric: bool,
}

impl<'a> Column<'a> {
    pub const fn text(title: &'a str) -> Self {
        Self {
            title,
            numeric: false,
        }
    }

    pub const fn number(title: &'a str) -> Self {
        Self {
            title,
            numeric: true,
        }
    }
}

pub fn heading(text: &str) -> String {
    paint(LABEL, text)
}

/// Label and value lines with the values in one column; a long value continues there.
pub fn rows<L: AsRef<str>, V: AsRef<str>>(
    pairs: &[(L, V)],
    indent: usize,
    width: Option<usize>,
) -> Vec<String> {
    let label_width = pairs
        .iter()
        .map(|(label, _)| visible_width(label.as_ref()))
        .max()
        .unwrap_or(0);
    pairs
        .iter()
        .flat_map(|(label, value)| row(label.as_ref(), value.as_ref(), label_width, indent, width))
        .collect()
}

/// One entry of [`rows`] under a label width fixed beforehand.
pub fn row(
    label: &str,
    value: &str,
    label_width: usize,
    indent: usize,
    width: Option<usize>,
) -> Vec<String> {
    let padding = label_width.saturating_sub(visible_width(label)) + LABEL_GAP;
    let lead = format!("{:indent$}{label}{:padding$}", "", "");
    let column = visible_width(&lead);
    lay(&lead, value, column, width)
}

/// A header line and one line per row; never wrapped.
pub fn table<R: AsRef<[String]>>(columns: &[Column], rows: &[R], indent: usize) -> Vec<String> {
    let widths: Vec<usize> = columns
        .iter()
        .enumerate()
        .map(|(at, column)| {
            rows.iter()
                .filter_map(|row| row.as_ref().get(at))
                .map(|cell| visible_width(cell))
                .fold(visible_width(column.title), usize::max)
        })
        .collect();
    let line = |cells: &[&str]| {
        let padded: Vec<String> = cells
            .iter()
            .zip(columns)
            .zip(&widths)
            .map(|((cell, column), width)| {
                let padding = width.saturating_sub(visible_width(cell));
                if column.numeric {
                    format!("{:padding$}{cell}", "")
                } else {
                    format!("{cell}{:padding$}", "")
                }
            })
            .collect();
        padded.join(COLUMN_GAP).trim_end().to_string()
    };
    let titles: Vec<&str> = columns.iter().map(|column| column.title).collect();
    let header = format!("{:indent$}{}", "", heading(&line(&titles)));
    let body = rows.iter().map(|row| {
        let cells: Vec<&str> = row.as_ref().iter().map(String::as_str).collect();
        format!("{:indent$}{}", "", line(&cells))
    });
    std::iter::once(header).chain(body).collect()
}

/// The result line of a command: its sign, then the text.
pub fn status(mark: Mark, text: &str, width: Option<usize>) -> Vec<String> {
    let (style, sign) = match mark {
        Mark::Ok => (SUCCESS, "✓"),
        Mark::Warn => (WARNING, "!"),
        Mark::Fail => (ERROR, "✗"),
    };
    lay(&format!("{} ", paint(style, sign)), text, HANG, width)
}

/// `text` broken at spaces, later lines indented by `hang`; a word stays whole and no width adds no break.
pub fn wrap(text: &str, hang: usize, width: Option<usize>) -> Vec<String> {
    lay("", text, hang, width)
}

pub fn plural<'a, N: PartialEq + From<u8>>(count: N, one: &'a str, many: &'a str) -> &'a str {
    if count == N::from(1) { one } else { many }
}

pub fn error(text: &str) {
    message(ERROR, "error:", text);
}

pub fn warning(text: &str) {
    message(WARNING, "warning:", text);
}

pub fn hint(text: &str) {
    message(HINT, "hint:", text);
}

pub fn older_index_hint() {
    hint("this index has no routes or inferred links; run `cairn index`.");
}

/// The note of the link counts, worded to stay short behind its prefix.
pub fn missing_links_warning(note: &str) {
    warning(&note.trim_start_matches("Some ").replacen(" taken", "", 1));
}

fn message(style: &str, prefix: &str, text: &str) {
    let prefix = paint_with(stderr_color_enabled(), style, prefix);
    for line in lay(&format!("{prefix} "), text, HANG, layout_width()) {
        eprintln!("{line}");
    }
}

/// `text` behind `lead`, broken at its spaces and line ends.
fn lay(lead: &str, text: &str, hang: usize, width: Option<usize>) -> Vec<String> {
    let held = match width {
        None => text.to_string(),
        Some(_) => SPACED_PATHS.iter().fold(text.to_string(), |text, path| {
            text.replace(path.as_str(), &whole(path))
        }),
    };
    break_lines(lead, &held, hang, width)
        .iter()
        .map(|line| line.replace(HELD_SPACE, " "))
        .collect()
}

fn break_lines(lead: &str, text: &str, hang: usize, width: Option<usize>) -> Vec<String> {
    let pad = " ".repeat(hang);
    let mut lines = Vec::new();
    for paragraph in text.split('\n') {
        let mut line = if lines.is_empty() {
            lead.to_string()
        } else {
            pad.clone()
        };
        let mut has_word = false;
        for chunk in paragraph.split_inclusive(' ') {
            let word = chunk.trim_end_matches(' ');
            let overflows =
                width.is_some_and(|width| visible_width(&line) + visible_width(word) > width);
            if has_word && !word.is_empty() && overflows {
                lines.push(line.trim_end_matches(' ').to_string());
                line = pad.clone();
            }
            line.push_str(chunk);
            has_word |= !word.is_empty();
        }
        lines.push(line.trim_end_matches(' ').to_string());
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(lines: &[String]) -> Vec<String> {
        let codes = regex::Regex::new("\x1b\\[[0-9;]*m").expect("pattern");
        lines
            .iter()
            .map(|line| codes.replace_all(line, "").into_owned())
            .collect()
    }

    #[test]
    fn rows_align_values_and_continue_under_their_column() {
        let pairs = [("graph", "1 repo"), ("resolution", "3 exact / 0 ambiguous")];
        assert_eq!(
            rows(&pairs, 2, Some(30)),
            [
                "  graph        1 repo",
                "  resolution   3 exact / 0",
                "               ambiguous",
            ]
        );
        assert_eq!(
            row("Parse", "85 files", 13, 2, None),
            ["  Parse           85 files"]
        );
    }

    #[test]
    fn a_table_aligns_numbers_right_and_has_no_borders() {
        let columns = [Column::text("kind"), Column::number("count")];
        let body = [
            ["function".to_string(), "1300".to_string()],
            ["enum".to_string(), "33".to_string()],
        ];
        assert_eq!(
            plain(&table(&columns, &body, 2)),
            [
                "  kind      count",
                "  function   1300",
                "  enum         33"
            ]
        );
    }

    #[test]
    fn status_lines_and_messages_hang_two_spaces() {
        assert_eq!(
            plain(&status(Mark::Warn, "synced with errors", Some(14))),
            ["! synced with", "  errors"]
        );
        assert_eq!(
            lay("warning: ", "graph already present", HANG, Some(20)),
            ["warning: graph", "  already present"]
        );
    }

    #[test]
    fn a_word_that_does_not_fit_stays_whole() {
        let path = "/work/home/.cairn/store/.knowledge";
        assert_eq!(
            wrap(&format!("see {path} now"), 2, Some(10)),
            ["see".to_string(), format!("  {path}"), "  now".to_string()]
        );
        assert_eq!(
            row("knowledge", path, 9, 0, Some(20)),
            [format!("knowledge   {path}")]
        );
        assert_eq!(wrap("a b", 0, Some(0)), ["a", "b"]);
    }

    #[test]
    fn a_whole_path_keeps_its_spaces_and_gets_no_break() {
        let text = format!("added to {} now", whole("/work/My Repo/cairn.json"));
        assert_eq!(
            wrap(&text, 0, Some(8)),
            ["added to", "/work/My Repo/cairn.json", "now"]
        );
        assert_eq!(
            wrap(&text, 0, None),
            ["added to /work/My Repo/cairn.json now"]
        );
    }

    #[test]
    fn no_width_adds_no_break() {
        let long = "word ".repeat(60) + "end";
        assert_eq!(wrap(&long, 2, None), [long.as_str()]);
        assert_eq!(wrap("one\ntwo", 2, None), ["one", "  two"]);
    }

    #[test]
    fn only_a_count_of_one_is_singular() {
        assert_eq!(plural(1_usize, "repo", "repos"), "repo");
        assert_eq!(plural(0_i64, "repo", "repos"), "repos");
        assert_eq!(plural(2_u64, "repo", "repos"), "repos");
    }
}
