//! `cairn census`: preview of what an index run would cover.

use std::io::IsTerminal as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use cairn_build::census::{Census, RepoExcludes, merge_excludes, take_census};
use cairn_build::config::{CairnConfig, load_config};
use cairn_build::scip::indexers::lookup_indexer;
use cairn_query::tools_nav::is_test_symbol;

use super::args::CensusArgs;
use super::init_config::default_workspace;
use super::shared::{command_error, fmt_int};
use crate::display;
use crate::store_paths;
use crate::targz::{AtomicOpts, Mode, write_renamed_with};

/// A user's `cairn.json`: synced, the replaced file's permission bits.
const SYNCED_PRESERVING: AtomicOpts = AtomicOpts {
    fsync: true,
    mode: Mode::Preserve,
};

/// census handler: print the preview, then write the suggested excludes once confirmed.
pub(super) fn census(args: CensusArgs) -> ExitCode {
    let workspace =
        store_paths::resolve_path(Path::new(&default_workspace(args.workspace.as_deref())));
    let is_test = |path: &str| is_test_symbol(path, "", "").is_some();
    let taken = load_config(&workspace).and_then(|config| {
        take_census(&workspace.to_string_lossy(), &is_test).map(|census| (config, census))
    });
    let (config, census) = match taken {
        Ok(taken) => taken,
        Err(message) => return command_error(&printable(&message)),
    };
    if census.files == 0 {
        display::console_print(&format!(
            "No source files found under {}.",
            shown_path(&workspace)
        ));
        if !census.skipped.is_empty() {
            display::kv("skipped", &skipped_text(&census.skipped));
        }
        return ExitCode::SUCCESS;
    }

    print_preview(&workspace, &config, &census);
    println!();
    if census.suggestions.is_empty() {
        display::console_print("No excludes to suggest. Nothing written.");
        return ExitCode::SUCCESS;
    }
    print_suggestions(&census.suggestions);
    if !args.yes {
        if !(std::io::stdin().is_terminal() && std::io::stdout().is_terminal()) {
            display::console_print(
                "Nothing written. Run `cairn census --yes` to add these excludes.",
            );
            return ExitCode::SUCCESS;
        }
        if !confirm(&census.suggestions) {
            println!("Nothing written.");
            return ExitCode::SUCCESS;
        }
    }
    for repo in &census.suggestions {
        if let Err(message) = add_excludes(repo) {
            return command_error(&printable(&message));
        }
        display::success(&format!(
            "Added {} to {}. Run `cairn index` to apply them.",
            excludes_text(repo.excludes.len()),
            shown_path(&repo.config)
        ));
    }
    ExitCode::SUCCESS
}

fn print_preview(workspace: &Path, config: &CairnConfig, census: &Census) {
    let count = |n: usize| fmt_int(n as i64);
    display::console_print(&format!("Census of {}", shown_path(workspace)));
    display::kv("files", &format!("{} to index", count(census.files)));
    for (language, files) in &census.by_language {
        display::kv(language, &count(*files));
    }
    display::kv(
        "tests",
        &format!("{} (indexed and marked as tests)", count(census.tests)),
    );
    display::kv("fixtures", &count(census.fixtures));
    display::kv("generated", &count(census.generated));
    display::kv("skipped", &skipped_text(&census.skipped));
    let mut label = "scip";
    for (language, _) in &census.by_language {
        display::kv(label, &scip_text(workspace, config, language));
        label = "";
    }
}

fn skipped_text(skipped: &[(String, usize)]) -> String {
    let total: usize = skipped.iter().map(|(_, files)| files).sum();
    if total == 0 {
        return "0".to_string();
    }
    let reasons: Vec<String> = skipped
        .iter()
        .map(|(reason, files)| format!("{} {reason}", fmt_int(*files as i64)))
        .collect();
    format!("{} ({})", fmt_int(total as i64), reasons.join(", "))
}

fn scip_text(workspace: &Path, config: &CairnConfig, language: &str) -> String {
    let indexer = lookup_indexer(language);
    let covers = |key: &str| {
        key == language || indexer.is_some_and(|indexer| indexer.config_language == key)
    };
    let committed = config
        .scip_indexes
        .iter()
        .filter(|(key, _)| covers(key))
        .map(|(_, index)| Some(workspace.join(index)));
    let generated = config
        .scip_generated
        .iter()
        .filter(|key| covers(key))
        .map(|key| {
            cairn_build::scip::store_scip_dir(&workspace.to_string_lossy())
                .map(|dir| dir.join(format!("{key}.scip")))
        });
    let indexes: Vec<Option<PathBuf>> = committed.chain(generated).collect();
    let state = if indexes.is_empty() {
        "not configured"
    } else if indexes.iter().flatten().any(|index| has_content(index)) {
        "configured and present"
    } else {
        "configured but missing"
    };
    let installed = match indexer {
        Some(indexer) if indexer.installed => format!("{} installed", indexer.tool),
        Some(indexer) => format!("{} not installed", indexer.tool),
        None => "no known indexer".to_string(),
    };
    format!("{language}: {state}, {installed}")
}

fn has_content(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|meta| meta.is_file() && meta.len() > 0)
}

fn print_suggestions(suggestions: &[RepoExcludes]) {
    for repo in suggestions {
        display::console_print(&format!(
            "Suggested excludes for {}",
            shown_path(&repo.config)
        ));
        let rows: Vec<(String, String, &str)> = repo
            .excludes
            .iter()
            .map(|exclude| {
                let files = match exclude.files {
                    1 => "1 file".to_string(),
                    files => format!("{} files", fmt_int(files as i64)),
                };
                (printable(&exclude.pattern), files, exclude.kind)
            })
            .collect();
        let files_width = rows.iter().map(|row| row.1.len()).max().unwrap_or(0);
        let kind_width = rows.iter().map(|row| row.2.len()).max().unwrap_or(0);
        let beside_pattern = "  ".len() + "     ".len() + files_width + "  ".len() + kind_width;
        let room = display::console_width().saturating_sub(beside_pattern);
        // A longer pattern wraps by itself and must not push the other rows over the edge.
        let pattern_width = rows
            .iter()
            .map(|row| row.0.chars().count())
            .filter(|width| *width <= room)
            .max()
            .unwrap_or(0);
        for (pattern, files, kind) in &rows {
            display::console_print(&format!(
                "  {pattern:pattern_width$}     {files:files_width$}  {kind}"
            ));
        }
        println!();
    }
}

fn shown_path(path: &Path) -> String {
    printable(&path.to_string_lossy())
}

/// Inert text for a repository path: a control character could rewrite the lines above the question.
fn printable(text: &str) -> String {
    text.chars().fold(String::new(), |mut text, ch| {
        if ch.is_control() {
            text.extend(ch.escape_default());
        } else {
            text.push(ch);
        }
        text
    })
}

fn excludes_text(count: usize) -> String {
    match count {
        1 => "1 exclude".to_string(),
        count => format!("{} excludes", fmt_int(count as i64)),
    }
}

/// One question that names every file to change; anything but a typed yes declines.
fn confirm(suggestions: &[RepoExcludes]) -> bool {
    let total = suggestions.iter().map(|repo| repo.excludes.len()).sum();
    let files: Vec<String> = suggestions
        .iter()
        .map(|repo| shown_path(&repo.config))
        .collect();
    display::console_ask(&format!(
        "Add {} to {}? [y/N]: ",
        excludes_text(total),
        files.join(", ")
    ));
    let mut answer = String::new();
    if !matches!(std::io::stdin().read_line(&mut answer), Ok(read) if read > 0) {
        println!();
        return false;
    }
    matches!(answer.trim().to_lowercase().as_str(), "y" | "yes")
}

/// Append the suggestions to the file as it is now, which may differ from the scanned one.
fn add_excludes(repo: &RepoExcludes) -> Result<(), String> {
    let path = &repo.config;
    let failed = |reason: String| format!("{}: {reason}", path.display());
    if path.is_symlink() {
        return Err(failed(
            "is a symbolic link, add the excludes to its target by hand".to_string(),
        ));
    }
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => "{}\n".to_string(),
        Err(e) => return Err(failed(e.to_string())),
    };
    let patterns: Vec<&str> = repo
        .excludes
        .iter()
        .map(|exclude| exclude.pattern.as_str())
        .collect();
    let merged = merge_excludes(&text, &patterns).map_err(failed)?;
    write_renamed_with(path, merged.as_bytes(), &SYNCED_PRESERVING)
        .map_err(|e| failed(format!("cannot write: {e}")))
}
