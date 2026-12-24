//! Shared display theme and color resolution for the CLI.

use std::io::{IsTerminal, Write as _};
use std::sync::OnceLock;

use clap::ValueEnum;

pub const RESET: &str = "\x1b[0m";
pub const SUCCESS: &str = "\x1b[1;32m"; // bold green
pub const WARNING: &str = "\x1b[1;33m"; // bold yellow
pub const ERROR: &str = "\x1b[1;31m"; // bold red
pub const INFO: &str = "\x1b[36m"; // cyan
pub const DIM: &str = "\x1b[2m";
pub const LABEL: &str = "\x1b[1m"; // bold
pub const NUMBER: &str = "\x1b[1;34m"; // bold blue

/// The `--color` flag's tri-state.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum ColorMode {
    Auto,
    Always,
    Never,
}

impl ColorMode {
    /// Parse a `--color` value ("auto" | "always" | "never", case-insensitive).
    pub fn parse_value(value: &str) -> Option<Self> {
        Self::value_variants().iter().copied().find(|mode| {
            mode.to_possible_value()
                .is_some_and(|pv| pv.matches(value, true))
        })
    }
}

static COLOR: OnceLock<bool> = OnceLock::new();

/// Pin the invocation's color decision; the first call wins.
pub fn init_color_mode(color: bool) {
    let _ = COLOR.set(color);
}

/// Resolve the color decision for one invocation (flag, then env, then tty).
pub fn resolve_color_mode(mode: ColorMode, tty: bool) -> bool {
    match mode {
        ColorMode::Always => true,
        ColorMode::Never => false,
        ColorMode::Auto => color_auto(
            env_value("NO_COLOR"),
            env_value("CLICOLOR_FORCE"),
            env_value("CLICOLOR"),
            tty,
        ),
    }
}

fn env_value(key: &str) -> Option<String> {
    std::env::var_os(key).map(|v| v.to_string_lossy().into_owned())
}

/// The affirmative env values: 1/true/yes/on, case-insensitive and trimmed.
pub fn env_flag_value(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

/// True when `key` is set to an affirmative value (see [`env_flag_value`]).
pub fn env_flag(key: &str) -> bool {
    env_value(key).is_some_and(|value| env_flag_value(&value))
}

/// Precedence: NO_COLOR (non-empty) > CLICOLOR_FORCE (non-empty, != 0) > CLICOLOR=0 > tty.
fn color_auto(
    no_color: Option<String>,
    force: Option<String>,
    clicolor: Option<String>,
    tty: bool,
) -> bool {
    let set_nonempty = |v: &Option<String>| v.as_deref().is_some_and(|v| !v.is_empty());
    if set_nonempty(&no_color) {
        return false;
    }
    if force.as_deref().is_some_and(|v| !v.is_empty() && v != "0") {
        return true;
    }
    if clicolor.as_deref() == Some("0") {
        return false;
    }
    tty
}

/// True iff color is on for stdout under the resolved color mode.
pub fn color_enabled() -> bool {
    *COLOR.get_or_init(|| resolve_color_mode(ColorMode::Auto, std::io::stdout().is_terminal()))
}

/// Wrap `text` in `style` escapes; plain text when color is off.
pub fn paint(style: &str, text: &str) -> String {
    paint_with(color_enabled(), style, text)
}

/// Wrap `text` in `style` escapes; plain text when color is off.
pub(crate) fn paint_with(color: bool, style: &str, text: &str) -> String {
    if color {
        format!("{style}{text}{RESET}")
    } else {
        text.to_string()
    }
}

/// Columns console text wraps at: a positive `COLUMNS`, else a positive
/// terminal width, else 100.
pub(crate) fn console_width() -> usize {
    // Without a terminal, asking for its size starts a process.
    static TERMINAL: OnceLock<Option<usize>> = OnceLock::new();
    let positive = |width: Option<usize>| width.filter(|columns| *columns > 0);
    let columns = std::env::var("COLUMNS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok());
    let terminal = || {
        *TERMINAL.get_or_init(|| {
            crossterm::terminal::size()
                .ok()
                .map(|(columns, _)| columns as usize)
        })
    };
    positive(columns)
        .or_else(|| positive(terminal()))
        .unwrap_or(100)
}

/// Greedy word wrap at the console width, trailing whitespace kept at each break.
pub fn console_print(line: &str) {
    for row in wrapped(line, console_width()) {
        println!("{row}");
    }
}

/// Print `question` wrapped like [`console_print`]; the cursor stays behind it.
pub fn console_ask(question: &str) {
    print!("{}", wrapped(question, console_width()).join("\n"));
    let _ = std::io::stdout().flush();
}

/// Columns `text` takes on screen.
pub(crate) fn visible_width(text: &str) -> usize {
    visible_offsets(text).count()
}

/// Byte offset of each character that takes a column; colour codes take none.
fn visible_offsets(text: &str) -> impl Iterator<Item = usize> {
    let mut code_end = 0;
    text.char_indices().filter_map(move |(at, _)| {
        if at >= code_end {
            code_end = at + color_code_len(&text[at..]);
        }
        (at >= code_end).then_some(at)
    })
}

/// Bytes of the colour code `text` starts with, else 0.
fn color_code_len(text: &str) -> usize {
    let Some(code) = text.strip_prefix("\x1b[") else {
        return 0;
    };
    let parameters = code.trim_start_matches(|c: char| c.is_ascii_digit() || c == ';');
    match parameters.strip_prefix('m') {
        Some(rest) => text.len() - rest.len(),
        None => 0,
    }
}

fn wrapped(line: &str, width: usize) -> Vec<String> {
    if visible_width(line) <= width {
        return vec![line.to_string()];
    }
    let mut rows = Vec::new();
    let mut current = String::new();
    let mut chunk = String::new();
    for ch in line.chars() {
        chunk.push(ch);
        if ch == ' ' {
            flush_chunk(&mut rows, &mut current, &chunk, width);
            chunk.clear();
        }
    }
    if !chunk.is_empty() {
        flush_chunk(&mut rows, &mut current, &chunk, width);
    }
    if !current.is_empty() {
        rows.push(current);
    }
    rows
}

/// Greedy word placement; a word longer than the width hard-breaks at the boundary.
fn flush_chunk(rows: &mut Vec<String>, current: &mut String, chunk: &str, width: usize) {
    if visible_width(current) + visible_width(chunk) > width && !current.is_empty() {
        rows.push(std::mem::take(current));
    }
    if visible_width(current) + visible_width(chunk) <= width {
        current.push_str(chunk);
        return;
    }
    // The chunk alone exceeds the width: split it at the boundary.
    let mut rest = chunk;
    while let Some(boundary) = visible_offsets(rest).nth(width) {
        rows.push(rest[..boundary].to_string());
        rest = &rest[boundary..];
    }
    current.push_str(rest);
}

pub fn success(msg: &str) {
    console_print(&format!("{} {msg}", paint(SUCCESS, "✓")));
}

pub fn warning(msg: &str) {
    console_print(&format!("{} {msg}", paint(WARNING, "!")));
}

pub fn error(msg: &str) {
    console_print(&format!("{} {msg}", paint(ERROR, "✗")));
}

pub fn info(msg: &str) {
    console_print(&format!("{} {msg}", paint(INFO, "⠿")));
}

pub fn dim(msg: &str) {
    console_print(&paint(DIM, msg));
}

/// The `label  value` line `kv` prints: the label padded to 14 columns, both parts painted.
fn kv_text(color: bool, label: &str, value: &str) -> String {
    format!(
        "{} {}",
        paint_with(color, LABEL, &format!("{label:14}")),
        paint_with(color, NUMBER, value)
    )
}

/// Print a styled `label  value` line with the label padded to 14 columns.
pub fn kv(label: &str, value: &str) {
    console_print(&kv_text(color_enabled(), label, value));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_tokens_match_the_display_theme() {
        assert_eq!(SUCCESS, "\x1b[1;32m");
        assert_eq!(WARNING, "\x1b[1;33m");
        assert_eq!(ERROR, "\x1b[1;31m");
        assert_eq!(INFO, "\x1b[36m");
        assert_eq!(DIM, "\x1b[2m");
        assert_eq!(LABEL, "\x1b[1m");
        assert_eq!(NUMBER, "\x1b[1;34m");
    }

    #[test]
    fn paint_toggles_with_color() {
        assert_eq!(paint_with(false, INFO, "x"), "x");
        assert_eq!(paint_with(true, INFO, "x"), format!("{INFO}x{RESET}"));
    }

    #[test]
    fn kv_pads_the_raw_label_before_styling() {
        let line = kv_text(false, "db", "store.kg");
        assert!(
            line.contains(&format!("{:14}", "db")),
            "raw label must be padded before styling: {line}"
        );
        assert!(line.ends_with("store.kg"), "{line}");
    }

    #[test]
    fn color_auto_precedence_matches_the_contract() {
        let cases = [
            ((None, None, None, true), true),
            ((None, None, None, false), false),
            ((Some("1".into()), None, None, true), false),
            ((Some("1".into()), None, None, false), false),
            ((Some(String::new()), None, None, true), true),
            ((None, Some("1".into()), None, false), true),
            ((None, Some("0".into()), None, false), false),
            ((None, None, Some("0".into()), true), false),
            ((None, None, Some("1".into()), true), true),
            ((None, None, Some("1".into()), false), false),
            ((Some("1".into()), Some("1".into()), None, false), false),
            ((None, Some("1".into()), Some("0".into()), false), true),
        ];
        for ((no_color, force, clicolor, tty), expected) in cases {
            assert_eq!(
                color_auto(no_color, force, clicolor, tty),
                expected,
                "precedence case failed"
            );
        }
    }

    #[test]
    fn mode_overrides_the_environment_and_tty() {
        assert!(resolve_color_mode(ColorMode::Always, false));
        assert!(resolve_color_mode(ColorMode::Always, true));
        assert!(!resolve_color_mode(ColorMode::Never, true));
        assert!(!resolve_color_mode(ColorMode::Never, false));
    }

    #[test]
    fn parse_value_accepts_the_three_modes_case_insensitively() {
        assert_eq!(ColorMode::parse_value("auto"), Some(ColorMode::Auto));
        assert_eq!(ColorMode::parse_value("ALWAYS"), Some(ColorMode::Always));
        assert_eq!(ColorMode::parse_value("Never"), Some(ColorMode::Never));
        assert_eq!(ColorMode::parse_value("bogus"), None);
        assert_eq!(ColorMode::parse_value(""), None);
    }

    #[test]
    fn env_flag_value_accepts_the_affirmative_spellings() {
        for value in ["1", "true", "TRUE", "Yes", " on ", "ON"] {
            assert!(env_flag_value(value), "{value:?}");
        }
        for value in ["", " ", "0", "false", "no", "off", "y", "enabled"] {
            assert!(!env_flag_value(value), "{value:?}");
        }
    }

    #[test]
    fn console_width_reads_a_positive_columns_before_the_terminal() {
        let _env = crate::test_env::EnvScope::new("console-columns");
        // SAFETY: EnvScope holds the env lock for the rest of this test.
        unsafe { std::env::set_var("COLUMNS", "40") };
        assert_eq!(console_width(), 40);
        for blank in ["0", "-3", "wide", ""] {
            // SAFETY: still holding the env lock.
            unsafe { std::env::set_var("COLUMNS", blank) };
            assert!(console_width() >= 1, "{blank:?}: {}", console_width());
        }
        // SAFETY: still holding the env lock.
        unsafe { std::env::remove_var("COLUMNS") };
        assert!(console_width() >= 1);
    }
}
