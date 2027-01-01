//! Shared display theme and color resolution for the CLI.

use std::io::IsTerminal;
use std::sync::OnceLock;

use clap::ValueEnum;

pub use crate::env_vars::env_flag;
use crate::env_vars::env_value;

pub const RESET: &str = "\x1b[0m";
pub const SUCCESS: &str = "\x1b[1;32m"; // bold green
pub const WARNING: &str = "\x1b[1;33m"; // bold yellow
pub const ERROR: &str = "\x1b[1;31m"; // bold red
pub const DIM: &str = "\x1b[2m";
pub const LABEL: &str = "\x1b[1m"; // bold
pub const HINT: &str = "\x1b[1;36m"; // bold cyan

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

static STDERR_COLOR: OnceLock<bool> = OnceLock::new();

/// Pin the color decision for stderr; the first call wins.
pub fn init_stderr_color_mode(color: bool) {
    let _ = STDERR_COLOR.set(color);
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

/// True iff color is on for stderr under the resolved color mode.
pub fn stderr_color_enabled() -> bool {
    *STDERR_COLOR
        .get_or_init(|| resolve_color_mode(ColorMode::Auto, std::io::stderr().is_terminal()))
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

fn columns_from_env() -> Option<usize> {
    std::env::var("COLUMNS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .filter(|columns| *columns > 0)
}

fn terminal_columns() -> Option<usize> {
    static TERMINAL: OnceLock<Option<usize>> = OnceLock::new();
    *TERMINAL.get_or_init(|| {
        crossterm::terminal::size()
            .ok()
            .map(|(columns, _)| columns as usize)
            .filter(|columns| *columns > 0)
    })
}

/// The width text is laid out at: a positive `COLUMNS`, else the width of a terminal on stdout.
pub fn layout_width() -> Option<usize> {
    columns_from_env().or_else(|| {
        // Without a terminal, asking for its size starts a process.
        std::io::stdout()
            .is_terminal()
            .then(terminal_columns)
            .flatten()
    })
}

/// Columns `text` takes on screen; colour codes take none.
pub(crate) fn visible_width(text: &str) -> usize {
    let mut code_end = 0;
    text.char_indices()
        .filter(|(at, _)| {
            if *at >= code_end {
                code_end = at + color_code_len(&text[*at..]);
            }
            *at >= code_end
        })
        .count()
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_tokens_match_the_display_theme() {
        assert_eq!(SUCCESS, "\x1b[1;32m");
        assert_eq!(WARNING, "\x1b[1;33m");
        assert_eq!(ERROR, "\x1b[1;31m");
        assert_eq!(DIM, "\x1b[2m");
        assert_eq!(LABEL, "\x1b[1m");
        assert_eq!(HINT, "\x1b[1;36m");
    }

    #[test]
    fn paint_toggles_with_color() {
        assert_eq!(paint_with(false, HINT, "x"), "x");
        assert_eq!(paint_with(true, HINT, "x"), format!("{HINT}x{RESET}"));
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
    fn layout_width_reads_a_positive_columns_before_the_terminal() {
        let _env = crate::test_env::EnvScope::new("layout-columns");
        // SAFETY: EnvScope holds the env lock for the rest of this test.
        unsafe { std::env::set_var("COLUMNS", "40") };
        assert_eq!(layout_width(), Some(40));
        for blank in ["0", "-3", "wide", ""] {
            // SAFETY: still holding the env lock.
            unsafe { std::env::set_var("COLUMNS", blank) };
            if !std::io::stdout().is_terminal() {
                assert_eq!(layout_width(), None, "{blank:?}");
            }
        }
        // SAFETY: still holding the env lock.
        unsafe { std::env::remove_var("COLUMNS") };
    }
}
