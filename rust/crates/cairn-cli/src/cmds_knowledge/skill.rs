//! `cairn knowledge skill` generation.

use super::helpers::{cli_err, knowledge_path_arg, open_db_reader, resolve_bundle};
use crate::store_paths::resolve_store;
use crate::targz::{AtomicOpts, io_at};
use cairn_query::skillgen;
use cairn_query::textfmt::os_error_text;
use rusqlite::Connection;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// Resolve each selector token on its own; a token matching nothing is retried
/// as `<repo>/<token>`, so `--repo` picks the repo of an ambiguous directory prefix.
fn resolve_skill_selectors(
    conn: &Connection,
    selectors: &[String],
    repo: Option<&str>,
) -> skillgen::SelectorResolution {
    let mut resolution = skillgen::SelectorResolution::default();
    for token in selectors.iter().flat_map(|s| s.split_whitespace()) {
        let mut resolved = skillgen::resolve_selector(conn, token);
        if !resolved.unmatched.is_empty()
            && let Some(repo) = repo
        {
            let retry = skillgen::resolve_selector(conn, &format!("{repo}/{token}"));
            if retry.unmatched.is_empty() {
                resolved = retry;
            }
        }
        for candidate in resolved.candidates {
            if !resolution.candidates.contains(&candidate) {
                resolution.candidates.push(candidate);
            }
        }
        for unmatched in resolved.unmatched {
            if !resolution.unmatched.contains(&unmatched) {
                resolution.unmatched.push(unmatched);
            }
        }
    }
    resolution.candidates.sort();
    resolution
}

/// Write `content` to each path through a sibling temp file renamed into place.
fn write_skill_files(writes: &[(PathBuf, &str)]) -> Result<(), ExitCode> {
    for (path, content) in writes {
        if let Some(parent) = path.parent()
            && let Err(e) = std::fs::create_dir_all(parent)
        {
            return Err(cli_err(&format!(
                "could not create the skill directory: {}",
                os_error_text(&e, &parent.display().to_string())
            )));
        }
        crate::targz::write_renamed_with(path, content.as_bytes(), &AtomicOpts::default())
            .map_err(|e| cli_err(&format!("could not write {}: {e}", path.display())))?;
    }
    Ok(())
}

/// Remove `references/*.md` files an earlier run left behind and this run does not emit; a symlinked `references` is left alone.
fn prune_stale_references(target: &Path, references: &[(String, String)]) -> std::io::Result<()> {
    let dir = target.join("references");
    let meta = match std::fs::symlink_metadata(&dir) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(io_at(&e, &dir)),
    };
    if meta.file_type().is_symlink() {
        return Ok(());
    }
    let entries = std::fs::read_dir(&dir).map_err(|e| io_at(&e, &dir))?;
    for entry in entries {
        let path = entry.map_err(|e| io_at(&e, &dir))?.path();
        let emitted = references
            .iter()
            .any(|(filename, _)| target.join(filename) == path);
        if !emitted
            && path.extension().is_some_and(|e| e == "md")
            && let Err(e) = std::fs::remove_file(&path)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            return Err(io_at(&e, &path));
        }
    }
    Ok(())
}

/// Generate and write the skill at `target`, then advance its optional polish stage.
#[allow(clippy::too_many_arguments)]
pub(super) fn skill_generate(
    selectors: &[String],
    output: Option<&str>,
    top_k: i64,
    top_n: i64,
    repo: Option<&str>,
    db: Option<&str>,
    polish: bool,
    knowledge: Option<&str>,
) -> ExitCode {
    let conn = match open_db_reader(db) {
        Ok(conn) => conn,
        Err(code) => return code,
    };
    if let Some(repo) = repo {
        let known: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM repos WHERE id = ?1)",
                [repo],
                |r| r.get(0),
            )
            .unwrap_or(false);
        if !known {
            return cli_err(&format!(
                "--repo '{repo}' is not a repo in this store; run `cairn build` or omit --repo."
            ));
        }
    }
    let resolution = resolve_skill_selectors(&conn, selectors, repo);
    if !resolution.unmatched.is_empty() || resolution.candidates.is_empty() {
        let listed = if resolution.unmatched.is_empty() {
            "no candidates resolved".to_string()
        } else {
            resolution.unmatched.join(", ")
        };
        eprintln!("Error: Unresolved selector: {listed}; no skill written.");
        return ExitCode::FAILURE;
    }
    let assembly_bundle = resolve_bundle(&skillgen::knowledge_path_for(
        &conn,
        &resolve_store(None).knowledge,
    ));
    let draft = match skillgen::assemble_draft(
        &conn,
        &assembly_bundle,
        &resolution,
        top_k as usize,
        top_n as usize,
    ) {
        Ok(draft) => draft,
        Err(e) => return cli_err(&e.0),
    };

    let stem = if draft.module.is_empty() {
        selectors[0].clone()
    } else {
        draft.module.clone()
    };
    let slug = {
        let slug = skillgen::slugify(&stem);
        if slug.is_empty() {
            "skill".to_string()
        } else {
            slug
        }
    };
    let target = match output {
        Some(output) => PathBuf::from(output),
        None => match skillgen::landing_dir(&crate::store_paths::resolve_workspace(None), &slug) {
            Ok(target) => target,
            Err(e) => return cli_err(&e),
        },
    };
    let mut sections: Vec<(&str, String)> = Vec::new();
    if !draft.compass_body.is_empty() {
        sections.push(("Module Compass", draft.compass_body.clone()));
    }
    if !draft.symbols.is_empty() {
        sections.push((
            "Key Symbols",
            draft
                .symbols
                .iter()
                .map(|s| format!("- {s}"))
                .collect::<Vec<_>>()
                .join("\n"),
        ));
    }
    if !draft.memories.is_empty() {
        sections.push(("Module Memory", draft.memories.join("\n")));
    }
    let section_refs: Vec<(&str, &str)> = sections
        .iter()
        .map(|(heading, markdown)| (*heading, markdown.as_str()))
        .collect();
    let (inline, references) =
        skillgen::split_references(&section_refs, skillgen::REFERENCE_SPLIT_CHARS);
    let description = format!(
        "Module context for {stem}. Load when asked about {stem} structure, call \
         graphs, or blast radius before editing its files."
    );
    let inline_refs: Vec<(&str, &str)> = inline
        .iter()
        .map(|(heading, markdown)| (heading.as_str(), markdown.as_str()))
        .collect();
    let rendered =
        match skillgen::render_skill(&format!("cairn-{slug}"), &description, &inline_refs) {
            Ok(rendered) => rendered,
            Err(e) => return cli_err(&e),
        };
    // Critic gate on the exact bytes destined for disk; rejection writes nothing.
    let gate = skillgen::verify_draft(&conn, &rendered);
    if !gate.ok {
        eprintln!(
            "Error: Unverified references: {}; no skill written.",
            gate.failing_refs.join(", ")
        );
        return ExitCode::FAILURE;
    }
    for (_, content) in &references {
        let gate = skillgen::verify_draft(&conn, content);
        if !gate.ok {
            eprintln!(
                "Error: Unverified references: {}; no skill written.",
                gate.failing_refs.join(", ")
            );
            return ExitCode::FAILURE;
        }
    }
    if std::fs::create_dir_all(&target).is_err() {
        return cli_err("could not create the skill directory");
    }
    let mut writes: Vec<(PathBuf, &str)> = vec![(target.join("SKILL.md"), rendered.as_str())];
    writes.extend(
        references
            .iter()
            .map(|(filename, content)| (target.join(filename), content.as_str())),
    );
    if let Err(code) = write_skill_files(&writes) {
        return code;
    }
    if let Err(e) = prune_stale_references(&target, &references) {
        return cli_err(&format!("could not remove a stale reference file: {e}"));
    }
    println!("Wrote SKILL.md: {}", target.join("SKILL.md").display());
    if polish {
        // Polish is optional; its failure must not suppress the written skill.
        let polish_bundle = resolve_bundle(&knowledge_path_arg(knowledge));
        match skillgen::run_polish_stage(
            &polish_bundle,
            &conn,
            &slug,
            &rendered,
            &target.join("SKILL.md").to_string_lossy(),
        ) {
            Ok(outcome) => {
                if settle_polish(outcome, &target) != ExitCode::SUCCESS {
                    return ExitCode::FAILURE;
                }
            }
            Err(e) => eprintln!(
                "Polish stage unavailable ({}); the deterministic skill stands.",
                e.0
            ),
        }
    }
    ExitCode::SUCCESS
}

/// Report a polish outcome, applying an accepted result over the written draft;
/// a failed apply is an error exit.
pub(super) fn settle_polish(outcome: skillgen::PolishOutcome, target: &Path) -> ExitCode {
    let skill_md = target.join("SKILL.md");
    match outcome.state.as_str() {
        "applied" => {
            if let Err(code) = write_skill_files(&[(skill_md.clone(), outcome.rendered.as_str())]) {
                return code;
            }
            println!(
                "Applied polished SKILL.md (task {} passed the critic gate).",
                outcome.task_id
            );
        }
        "queued" => {
            println!(
                "Queued polish task {}; any agent with the cairn skill can process it:",
                outcome.task_id
            );
            println!("  cairn task list --kind skill-polish --status pending");
            println!(
                "  cairn task claim <id> --as <your-id> && cairn task complete <id> --as <your-id> --result-file <path>"
            );
            println!("Rerun 'cairn skill generate --polish' after completion to apply the result.");
        }
        "pending" => {
            println!(
                "Polish task {} is still in flight; rerun 'cairn skill generate --polish' once it \
                 completes.",
                outcome.task_id
            );
        }
        // rejected | unavailable: the deterministic skill stands.
        _ => {
            let mut detail = outcome.reason.clone();
            if !outcome.failing_refs.is_empty() {
                let listed = outcome.failing_refs.join(", ");
                detail = if detail.is_empty() {
                    listed
                } else {
                    format!("{detail}; unverified references: {listed}")
                };
            }
            eprintln!(
                "Polish task {} not applied ({detail}); the deterministic skill stands.",
                outcome.task_id
            );
        }
    }
    ExitCode::SUCCESS
}
