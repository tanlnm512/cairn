//! Bounded auto-generation of missing SCIP indexes via known indexer binaries.

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// A real index run is a heavyweight step (full compile); bound it generously.
const INDEX_TIMEOUT: Duration = Duration::from_secs(30 * 60);
/// Pipe drains get this long after a normal exit before the wait is abandoned.
const NORMAL_DRAIN_GRACE: Duration = Duration::from_secs(2);
/// Pipe drains get this long after a timeout or a wait error.
const TIMEOUT_DRAIN_GRACE: Duration = Duration::from_millis(200);
/// Longest stderr tail kept for the failure log.
const MAX_STDERR_BYTES: usize = 64 * 1024;

/// skipped_files.reason values for generation failures; the column is CHECK-free
/// TEXT and skipped_by_reason aggregates whatever values land there.
const GEN_MISSING_BINARY: &str = "scip_gen_missing_binary";
const GEN_NONZERO_EXIT: &str = "scip_gen_nonzero_exit";
const GEN_TIMEOUT: &str = "scip_gen_timeout";
const GEN_OS_ERROR: &str = "scip_gen_os_error";
/// No registered indexer for the language, or a scip.commands entry that
/// cannot express a command.
const GEN_MISCONFIGURED: &str = "scip_gen_misconfigured";

/// How to invoke one known SCIP indexer: PATH binary, argv template, env template, install hint.
#[derive(Debug, Clone, Copy)]
struct IndexerSpec {
    language: &'static str,
    tool: &'static str,
    build_command: fn(repo: &str, out: &str) -> Vec<String>,
    env: fn(out: &str) -> Vec<(String, String)>,
    install_hint: &'static str,
}

fn no_env(_out: &str) -> Vec<(String, String)> {
    Vec::new()
}

fn swift_cmd(repo: &str, out: &str) -> Vec<String> {
    // scip-swift: `scip-swift index <repo> --output <out>` (macOS/Xcode only).
    cmd(vec!["scip-swift", "index", repo, "--output", out])
}

fn scip_java_cmd(_repo: &str, out: &str) -> Vec<String> {
    // scip-java: `scip-java index --output <out>`, run from the project root.
    cmd(vec!["scip-java", "index", "--output", out])
}

fn scip_typescript_cmd(_repo: &str, out: &str) -> Vec<String> {
    // scip-typescript: `scip-typescript index --output <out>`.
    cmd(vec!["scip-typescript", "index", "--output", out])
}

fn scip_python_cmd(repo: &str, out: &str) -> Vec<String> {
    // scip-python: `scip-python index <repo> --output=<out>`; npm, not pip.
    cmd(vec![
        "scip-python",
        "index",
        repo,
        &format!("--output={out}"),
    ])
}

fn scip_go_cmd(_repo: &str, out: &str) -> Vec<String> {
    // scip-go: `scip-go --output=<out>` (no `index` subcommand).
    cmd(vec!["scip-go", &format!("--output={out}")])
}

fn rust_cmd(repo: &str, _out: &str) -> Vec<String> {
    // rust-analyzer scip subcommand: the output path comes from RA_SCIPOUT, not a flag.
    cmd(vec!["rust-analyzer", "scip", repo])
}

fn rust_env(out: &str) -> Vec<(String, String)> {
    vec![("RA_SCIPOUT".to_string(), out.to_string())]
}

fn cmd(parts: Vec<&str>) -> Vec<String> {
    parts.into_iter().map(str::to_string).collect()
}

const SCIP_JAVA_HINT: &str = "scip-java is the canonical SCIP indexer for Java AND Kotlin (the old \
scip-kotlin has been merged in). It requires a Gradle or Maven build. \
CAVEAT: plain `scip-java index` is known to fail on some Android/Gradle \
builds; for those, generate the index with a project-specific pipeline \
and point `scip.commands` at it (or commit the index and list it in \
`scip.indexes`). See https://github.com/sourcegraph/scip-java";

/// Keyed by the scanner language name (the `cairn.json` `scip.indexes` key).
/// Languages not in this registry are never auto-generated; a committed index
/// for them is still consumed unchanged.
const KNOWN_INDEXERS: &[IndexerSpec] = &[
    IndexerSpec {
        language: "go",
        tool: "scip-go",
        build_command: scip_go_cmd,
        env: no_env,
        install_hint: "scip-go is the SCIP indexer for Go. Install: \
`go install github.com/scip-code/scip-go/cmd/scip-go@latest`. \
See https://github.com/scip-code/scip-go",
    },
    IndexerSpec {
        language: "java",
        tool: "scip-java",
        build_command: scip_java_cmd,
        env: no_env,
        install_hint: SCIP_JAVA_HINT,
    },
    IndexerSpec {
        // scip-kotlin is archived; scip-java indexes mixed Java+Kotlin sources.
        language: "kotlin",
        tool: "scip-java",
        build_command: scip_java_cmd,
        env: no_env,
        install_hint: SCIP_JAVA_HINT,
    },
    IndexerSpec {
        language: "python",
        tool: "scip-python",
        build_command: scip_python_cmd,
        env: no_env,
        install_hint: "scip-python is the SCIP indexer for Python. It's an npm package \
(@sourcegraph/scip-python), not pip: \
`npm install -g @sourcegraph/scip-python`. \
See https://github.com/sourcegraph/scip-python",
    },
    IndexerSpec {
        language: "rust",
        tool: "rust-analyzer",
        build_command: rust_cmd,
        env: rust_env,
        install_hint: "rust-analyzer's `scip` subcommand indexes Rust (output via the \
RA_SCIPOUT env var). Install rust-analyzer via rustup or your \
toolchain. See https://github.com/rust-lang/rust-analyzer",
    },
    IndexerSpec {
        language: "swift",
        tool: "scip-swift",
        build_command: swift_cmd,
        env: no_env,
        install_hint: "scip-swift is the SCIP indexer for Swift. Build it from source on a \
Mac (macOS/Xcode only): https://github.com/phuongddx/scip-swift",
    },
    IndexerSpec {
        language: "typescript",
        tool: "scip-typescript",
        build_command: scip_typescript_cmd,
        env: no_env,
        install_hint: "scip-typescript is the SCIP indexer for TypeScript/JavaScript. \
Install: `npm install -g @sourcegraph/scip-typescript`. \
See https://github.com/sourcegraph/scip-typescript",
    },
];

/// The registered indexer spec for `language`, or None.
fn spec_for(language: &str) -> Option<&'static IndexerSpec> {
    KNOWN_INDEXERS.iter().find(|spec| spec.language == language)
}

/// The SCIP indexer that covers a language, as found on this machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IndexerLookup {
    /// The `cairn.json` `scip` key its index is configured under.
    pub config_language: &'static str,
    pub tool: &'static str,
    pub installed: bool,
}

/// Look up the known indexer for `language` on PATH without running it; None when there is none.
pub fn lookup_indexer(language: &str) -> Option<IndexerLookup> {
    // scip-typescript indexes both languages under one key.
    let key = if language == "javascript" {
        "typescript"
    } else {
        language
    };
    let spec = spec_for(key)?;
    let path_env = std::env::var("PATH").unwrap_or_default();
    Some(IndexerLookup {
        config_language: spec.language,
        tool: spec.tool,
        installed: find_on_path(&path_env, spec.tool).is_some(),
    })
}

/// True when `path` is a regular file with at least one byte.
fn has_nonempty_output(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() > 0)
}

/// Remove the output of a failed run; a leftover would read as a present index.
fn discard_output(path: &Path) {
    let _ = std::fs::remove_file(path);
}

/// One generation attempt: ok=true, or a scip_gen_* reason with a human detail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GenerationResult {
    pub ok: bool,
    pub reason: Option<&'static str>,
    pub detail: String,
}

impl GenerationResult {
    fn success() -> Self {
        Self {
            ok: true,
            reason: None,
            detail: String::new(),
        }
    }
}

/// Degrade one attempt: log the cause and the install hint, return the skip outcome.
fn failure(
    spec: &IndexerSpec,
    reason: &'static str,
    detail: &str,
    log: &mut dyn FnMut(&str),
) -> GenerationResult {
    let prefix = format!("  scip[{}]: ", spec.language);
    log(&format!("{prefix}{detail}; falling back to tree-sitter"));
    log(&format!("{prefix}{}", spec.install_hint));
    GenerationResult {
        ok: false,
        reason: Some(reason),
        detail: format!("{detail}; {}", spec.install_hint),
    }
}

/// Attempt one bounded index generation, classifying failure as a scip_gen_* reason. Never panics.
pub fn generate_index_result(
    language: &str,
    output_path: &Path,
    repo_path: &str,
    log: &mut dyn FnMut(&str),
) -> GenerationResult {
    let Some(spec) = spec_for(language) else {
        return GenerationResult {
            ok: false,
            reason: Some(GEN_MISCONFIGURED),
            detail: format!("no registered indexer for '{language}'"),
        };
    };

    if has_nonempty_output(output_path) {
        // Never rebuild an existing index -- the user (or CI) owns regeneration.
        return GenerationResult::success();
    }

    let path_env = std::env::var("PATH").unwrap_or_default();
    match run_tool(spec, output_path, repo_path, &path_env, INDEX_TIMEOUT, log) {
        Ok(()) => GenerationResult::success(),
        Err(ToolFailure::Timeout) => failure(
            spec,
            GEN_TIMEOUT,
            &format!("{} timed out after {}s", spec.tool, INDEX_TIMEOUT.as_secs()),
            log,
        ),
        Err(ToolFailure::Invocation(e)) => failure(
            spec,
            GEN_OS_ERROR,
            &format!("{} invocation failed ({e})", spec.tool),
            log,
        ),
        Err(ToolFailure::MissingBinary) => failure(
            spec,
            GEN_MISSING_BINARY,
            &format!("index missing and '{}' not on PATH", spec.tool),
            log,
        ),
        Err(ToolFailure::NonZeroExit(code)) => failure(
            spec,
            GEN_NONZERO_EXIT,
            &format!("{0} exited {code} without producing an index", spec.tool),
            log,
        ),
    }
}

/// Run a `scip.commands`-configured indexer: `$out`/`$repo` argv template,
/// argv[0] resolved on PATH, same failure taxonomy as the registry — for
/// builds the fixed per-language specs cannot express.
pub fn run_configured_command(
    language: &str,
    argv_template: &[String],
    output_path: &Path,
    repo_path: &str,
    log: &mut dyn FnMut(&str),
) -> GenerationResult {
    if has_nonempty_output(output_path) {
        // Never rebuild an existing index -- the user (or CI) owns regeneration.
        return GenerationResult::success();
    }
    let argv: Vec<String> = argv_template
        .iter()
        .map(|part| {
            part.replace("$out", &output_path.to_string_lossy())
                .replace("$repo", repo_path)
        })
        .collect();
    let Some((tool, args)) = argv.split_first() else {
        return GenerationResult {
            ok: false,
            reason: Some(GEN_MISCONFIGURED),
            detail: "empty scip.commands entry".to_string(),
        };
    };
    let path_env = std::env::var("PATH").unwrap_or_default();
    let prefix = format!("  scip[{language}]: ");
    match exec_generation(
        &prefix,
        tool,
        args,
        &[],
        &path_env,
        repo_path,
        output_path,
        INDEX_TIMEOUT,
        log,
    ) {
        Ok(()) => GenerationResult::success(),
        Err(ToolFailure::Timeout) => configured_fail(
            &prefix,
            log,
            GEN_TIMEOUT,
            format!("{tool} timed out after {}s", INDEX_TIMEOUT.as_secs()),
        ),
        Err(ToolFailure::Invocation(e)) => configured_fail(
            &prefix,
            log,
            GEN_OS_ERROR,
            format!("{tool} invocation failed ({e})"),
        ),
        Err(ToolFailure::MissingBinary) => configured_fail(
            &prefix,
            log,
            GEN_MISSING_BINARY,
            format!("index missing and '{tool}' not on PATH"),
        ),
        Err(ToolFailure::NonZeroExit(code)) => configured_fail(
            &prefix,
            log,
            GEN_NONZERO_EXIT,
            format!("{tool} exited {code} without producing an index"),
        ),
    }
}

/// `run_configured_command` failure wrapper: log the detail and return the
/// degraded result; a separate fn so the `log` borrow ends before use.
fn configured_fail(
    prefix: &str,
    log: &mut dyn FnMut(&str),
    reason: &'static str,
    detail: String,
) -> GenerationResult {
    log(&format!("{prefix}{detail}"));
    GenerationResult {
        ok: false,
        reason: Some(reason),
        detail,
    }
}

#[derive(Debug)]
enum ToolFailure {
    MissingBinary,
    NonZeroExit(i32),
    Timeout,
    Invocation(String),
}

/// Shared generation pipeline of the registry and configured-command paths:
/// prepare the output parent, resolve the tool on PATH, log, and exec.
#[allow(clippy::too_many_arguments)]
fn exec_generation(
    prefix: &str,
    tool: &str,
    args: &[String],
    env: &[(String, String)],
    path_env: &str,
    repo_path: &str,
    output_path: &Path,
    timeout: Duration,
    log: &mut dyn FnMut(&str),
) -> Result<(), ToolFailure> {
    if let Some(parent) = output_path.parent()
        && let Err(e) = std::fs::create_dir_all(parent)
    {
        return Err(ToolFailure::Invocation(e.to_string()));
    }
    // Execute the which-resolved binary so the probe and the exec cannot
    // disagree about what is on PATH.
    let resolved = find_on_path(path_env, tool).ok_or(ToolFailure::MissingBinary)?;
    log(&format!(
        "{prefix}generating index with {tool} -> {}",
        output_path.display()
    ));
    exec_tool_argv(resolved, args, env, repo_path, output_path, timeout, log)
}

/// Run the spec's indexer once under the bounded timeout and classify the outcome.
fn run_tool(
    spec: &IndexerSpec,
    output_path: &Path,
    repo_path: &str,
    path_env: &str,
    timeout: Duration,
    log: &mut dyn FnMut(&str),
) -> Result<(), ToolFailure> {
    let argv = (spec.build_command)(repo_path, &output_path.to_string_lossy());
    let Some((_, args)) = argv.split_first() else {
        return Err(ToolFailure::Invocation(
            "empty command template".to_string(),
        ));
    };
    exec_generation(
        &format!("  scip[{}]: ", spec.language),
        spec.tool,
        args,
        &(spec.env)(&output_path.to_string_lossy()),
        path_env,
        repo_path,
        output_path,
        timeout,
        log,
    )
}

/// Drain `reader` keeping at most `cap` trailing bytes.
fn read_tail(reader: &mut impl std::io::Read, cap: usize) -> Vec<u8> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        match reader.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if buf.len() > cap {
                    let drop_len = buf.len() - cap;
                    buf.drain(..drop_len);
                }
            }
        }
    }
    buf
}

/// Kill and reap `child`; descendants the tool spawned may outlive it.
fn kill_child(child: &mut std::process::Child) {
    let _ = child.kill();
    let _ = child.wait();
}

/// Wait up to `grace` for a pipe drain thread to finish; detach if a writer
/// that inherited the pipe is still holding it open.
fn recv_with_grace<T>(
    rx: std::sync::mpsc::Receiver<T>,
    handle: std::thread::JoinHandle<()>,
    grace: Duration,
) -> Option<T> {
    match rx.recv_timeout(grace) {
        Ok(val) => {
            let _ = handle.join();
            Some(val)
        }
        Err(_) => None,
    }
}

/// Spawn the resolved indexer binary and babysit it to completion: drained
/// pipes, a bounded deadline, and the nonzero/missing-output contract. The
/// child stays in the caller's process group so an interrupt reaches it.
#[allow(clippy::too_many_arguments)]
fn exec_tool_argv(
    resolved: std::path::PathBuf,
    args: &[String],
    env: &[(String, String)],
    repo_path: &str,
    output_path: &Path,
    timeout: Duration,
    log: &mut dyn FnMut(&str),
) -> Result<(), ToolFailure> {
    let mut command = Command::new(resolved);
    command
        .args(args)
        .current_dir(repo_path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command.envs(env.iter().cloned());

    let mut child = command
        .spawn()
        .map_err(|e| ToolFailure::Invocation(e.to_string()))?;
    // Drain both pipes so a chatty indexer cannot deadlock on full buffers.
    let mut stdout_pipe = child.stdout.take();
    let mut stderr_pipe = child.stderr.take();
    let (out_tx, out_rx) = std::sync::mpsc::channel();
    let (err_tx, err_rx) = std::sync::mpsc::channel();
    let out_handle = std::thread::spawn(move || {
        if let Some(pipe) = stdout_pipe.as_mut() {
            let _ = std::io::copy(pipe, &mut std::io::sink());
        }
        let _ = out_tx.send(());
    });
    let err_handle = std::thread::spawn(move || {
        let buf = stderr_pipe
            .as_mut()
            .map(|pipe| read_tail(pipe, MAX_STDERR_BYTES))
            .unwrap_or_default();
        let _ = err_tx.send(buf);
    });

    enum WaitOutcome {
        Exited(std::process::ExitStatus),
        Timeout,
        WaitError(String),
    }

    let deadline = Instant::now() + timeout;
    let outcome = loop {
        match child.try_wait() {
            Ok(Some(status)) => break WaitOutcome::Exited(status),
            Ok(None) if Instant::now() >= deadline => {
                kill_child(&mut child);
                break WaitOutcome::Timeout;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => {
                kill_child(&mut child);
                break WaitOutcome::WaitError(e.to_string());
            }
        }
    };

    let grace = match outcome {
        WaitOutcome::Exited(_) => NORMAL_DRAIN_GRACE,
        WaitOutcome::Timeout | WaitOutcome::WaitError(_) => TIMEOUT_DRAIN_GRACE,
    };
    let stderr = recv_with_grace(err_rx, err_handle, grace).unwrap_or_default();
    let _ = recv_with_grace(out_rx, out_handle, grace);

    let code = match outcome {
        WaitOutcome::Exited(status) => status.code().unwrap_or(-1),
        WaitOutcome::Timeout => {
            discard_output(output_path);
            return Err(ToolFailure::Timeout);
        }
        WaitOutcome::WaitError(msg) => {
            discard_output(output_path);
            return Err(ToolFailure::Invocation(msg));
        }
    };
    if code != 0 || !has_nonempty_output(output_path) {
        discard_output(output_path);
        let stderr_text = String::from_utf8_lossy(&stderr).into_owned();
        let all_lines: Vec<&str> = stderr_text.trim().lines().collect();
        let tail = &all_lines[all_lines.len().saturating_sub(5)..];
        if !tail.is_empty() {
            log(&format!("    {}", tail.join("\n    ")));
        }
        return Err(ToolFailure::NonZeroExit(code));
    }
    Ok(())
}

/// First executable `tool` on a PATH-style string, scanned in order; empty
/// entries probe nothing.
fn find_on_path(path_env: &str, tool: &str) -> Option<std::path::PathBuf> {
    if tool.contains('/') {
        return cairn_store::exec::is_executable(Path::new(tool)).then(|| tool.into());
    }
    let path_var: std::ffi::OsString = path_env.into();
    std::env::split_paths(&path_var).find_map(|dir| {
        if dir.as_os_str().is_empty() {
            return None;
        }
        cairn_store::exec::exec_candidates(&dir, tool)
            .into_iter()
            .find(|cand| cairn_store::exec::is_executable(cand))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_covers_the_language_table() {
        let mut languages: Vec<&'static str> = KNOWN_INDEXERS.iter().map(|s| s.language).collect();
        languages.sort_unstable();
        assert_eq!(
            languages,
            vec![
                "go",
                "java",
                "kotlin",
                "python",
                "rust",
                "swift",
                "typescript"
            ]
        );
        assert_eq!(spec_for("kotlin").map(|s| s.tool), Some("scip-java"));
        assert!(spec_for("cobol").is_none());
    }

    #[test]
    fn build_commands_match_the_templates() {
        let cases: &[(&str, &str, &str, Vec<&str>)] = &[
            (
                "swift",
                "/repo",
                "/out/index.scip",
                vec![
                    "scip-swift",
                    "index",
                    "/repo",
                    "--output",
                    "/out/index.scip",
                ],
            ),
            (
                "java",
                "/repo",
                "/out/index.scip",
                vec!["scip-java", "index", "--output", "/out/index.scip"],
            ),
            (
                "kotlin",
                "/repo",
                "/out/index.scip",
                vec!["scip-java", "index", "--output", "/out/index.scip"],
            ),
            (
                "typescript",
                "/repo",
                "/out/index.scip",
                vec!["scip-typescript", "index", "--output", "/out/index.scip"],
            ),
            (
                "python",
                "/repo",
                "/out/index.scip",
                vec!["scip-python", "index", "/repo", "--output=/out/index.scip"],
            ),
            (
                "go",
                "/repo",
                "/out/index.scip",
                vec!["scip-go", "--output=/out/index.scip"],
            ),
            (
                "rust",
                "/repo",
                "/out/index.scip",
                vec!["rust-analyzer", "scip", "/repo"],
            ),
        ];
        for (language, repo, out, expected) in cases {
            let spec = spec_for(language).expect("registered");
            assert_eq!(
                (spec.build_command)(repo, out),
                *expected,
                "language {language}"
            );
        }
        assert_eq!(
            (spec_for("rust").unwrap().env)("/out/index.scip"),
            vec![("RA_SCIPOUT".to_string(), "/out/index.scip".to_string())]
        );
        for language in ["swift", "java", "kotlin", "typescript", "python", "go"] {
            assert!(
                (spec_for(language).unwrap().env)("/o").is_empty(),
                "{language}"
            );
        }
    }

    #[test]
    fn unregistered_language_and_existing_index_short_circuit() {
        let dir = std::env::temp_dir().join(format!("scip-gen-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp");
        let out = dir.join("short-circuit.scip");

        let mut logs: Vec<String> = Vec::new();
        let res =
            generate_index_result("cobol", &out, "/nonexistent", &mut |l| logs.push(l.into()));
        assert!(!res.ok);
        assert_eq!(res.reason, Some(GEN_MISCONFIGURED));
        assert_eq!(res.detail, "no registered indexer for 'cobol'");

        std::fs::write(&out, b"scip-bytes").expect("seed output");
        let res = generate_index_result("python", &out, "/nonexistent", &mut |_| {});
        assert!(res.ok);
        assert_eq!(res.reason, None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(unix)]
    fn run_tool_classifies_missing_binary_nonzero_exit_and_success() {
        let dir = std::env::temp_dir().join(format!("scip-run-{}", std::process::id()));
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).expect("bin dir");
        let fake = bin.join("scip-fake");
        std::fs::write(&fake, "#!/bin/sh\necho boom >&2\nexit 3\n").expect("fake script");
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).expect("chmod");

        let spec = IndexerSpec {
            language: "fixture",
            tool: "scip-fake",
            build_command: |_repo, _out| vec!["scip-fake".to_string()],
            env: no_env,
            install_hint: "install the fixture tool",
        };
        let out = dir.join("index.scip");

        // Missing binary: PATH without the bin dir.
        let mut logs: Vec<String> = Vec::new();
        let res = generate_with(&spec, &out, &dir.to_string_lossy(), "", &mut |l| {
            logs.push(l.to_string())
        });
        assert!(!res.ok);
        assert_eq!(res.reason, Some(GEN_MISSING_BINARY));
        assert!(res.detail.contains("not on PATH"), "{}", res.detail);
        assert!(
            res.detail.ends_with("; install the fixture tool"),
            "{}",
            res.detail
        );
        assert!(
            logs.iter()
                .any(|l| l.contains("falling back to tree-sitter"))
        );

        // Nonzero exit: stderr tail is logged, reason is scip_gen_nonzero_exit.
        let mut logs: Vec<String> = Vec::new();
        let res = generate_with(
            &spec,
            &out,
            &dir.to_string_lossy(),
            &bin.to_string_lossy(),
            &mut |l| logs.push(l.to_string()),
        );
        assert!(!res.ok);
        assert_eq!(res.reason, Some(GEN_NONZERO_EXIT), "detail: {}", res.detail);
        assert!(
            res.detail.contains("exited 3 without producing an index"),
            "{}",
            res.detail
        );
        assert!(logs.iter().any(|l| l.contains("boom")), "{logs:?}");

        // Success: the fake tool writes the output file, run is ok.
        std::fs::write(
            &fake,
            "#!/bin/sh\nfor a in \"$@\"; do case \"$a\" in --output=*) echo scip > \"${a#--output=}\";; esac; done\n",
        )
        .expect("fake script");
        let spec_python_shape = IndexerSpec {
            language: "fixture",
            tool: "scip-fake",
            build_command: |_repo, out| vec!["scip-fake".to_string(), format!("--output={out}")],
            env: no_env,
            install_hint: "install the fixture tool",
        };
        let mut logs: Vec<String> = Vec::new();
        let res = generate_with(
            &spec_python_shape,
            &out,
            &dir.to_string_lossy(),
            &bin.to_string_lossy(),
            &mut |l| logs.push(l.to_string()),
        );
        assert!(res.ok, "{}", res.detail);
        assert_eq!(res.reason, None);
        assert!(out.exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// generate_index_result with an injectable PATH for hermetic tests.
    #[cfg(unix)]
    fn generate_with(
        spec: &IndexerSpec,
        output_path: &Path,
        repo_path: &str,
        path_env: &str,
        log: &mut dyn FnMut(&str),
    ) -> GenerationResult {
        if has_nonempty_output(output_path) {
            return GenerationResult::success();
        }
        match run_tool(spec, output_path, repo_path, path_env, INDEX_TIMEOUT, log) {
            Ok(()) => GenerationResult::success(),
            Err(ToolFailure::MissingBinary) => failure(
                spec,
                GEN_MISSING_BINARY,
                &format!("index missing and '{}' not on PATH", spec.tool),
                log,
            ),
            Err(ToolFailure::NonZeroExit(code)) => failure(
                spec,
                GEN_NONZERO_EXIT,
                &format!("{0} exited {code} without producing an index", spec.tool),
                log,
            ),
            Err(ToolFailure::Timeout) => failure(
                spec,
                GEN_TIMEOUT,
                &format!("{} timed out after {}s", spec.tool, INDEX_TIMEOUT.as_secs()),
                log,
            ),
            Err(ToolFailure::Invocation(e)) => failure(
                spec,
                GEN_OS_ERROR,
                &format!("{} invocation failed ({e})", spec.tool),
                log,
            ),
        }
    }

    #[test]
    fn find_on_path_skips_non_executables_and_empty_entries() {
        let dir = std::env::temp_dir().join(format!("scip-which-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        std::fs::write(dir.join("tool"), b"not executable").expect("plain file");
        #[cfg(unix)]
        {
            // Non-executable candidates are skipped, matching shutil.which on POSIX.
            assert_eq!(find_on_path(&dir.to_string_lossy(), "tool"), None);
        }
        #[cfg(windows)]
        {
            // No exec bit exists on Windows: a readable plain file is a candidate.
            assert_eq!(
                find_on_path(&dir.to_string_lossy(), "tool"),
                Some(dir.join("tool"))
            );
        }
        // An empty PATH entry probes nothing: no cwd-relative lookup, as in
        // `cairn_store::exec::which`.
        let sep = if cfg!(windows) { ";" } else { ":" };
        assert_eq!(find_on_path(sep, "tool"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(unix)]
    fn failed_or_empty_generation_removes_partial_output() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!("scip-partial-{}", std::process::id()));
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).expect("bin dir");
        let fake = bin.join("scip-partial");
        let out = dir.join("index.scip");

        let spec = IndexerSpec {
            language: "fixture",
            tool: "scip-partial",
            build_command: |_repo, out| vec!["scip-partial".to_string(), out.to_string()],
            env: no_env,
            install_hint: "install the fixture tool",
        };

        // Nonzero exit after writing partial output must delete the partial file.
        std::fs::write(&fake, "#!/bin/sh\necho partial > \"$1\"\nexit 2\n").expect("script");
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        let res = generate_with(
            &spec,
            &out,
            &dir.to_string_lossy(),
            &bin.to_string_lossy(),
            &mut |_| {},
        );
        assert!(!res.ok);
        assert_eq!(res.reason, Some(GEN_NONZERO_EXIT));
        assert!(
            !out.exists(),
            "partial output must be removed on nonzero exit"
        );

        // Zero-byte output on exit 0 must fail and remove the empty file.
        std::fs::write(&fake, "#!/bin/sh\n: > \"$1\"\nexit 0\n").expect("script");
        let res = generate_with(
            &spec,
            &out,
            &dir.to_string_lossy(),
            &bin.to_string_lossy(),
            &mut |_| {},
        );
        assert!(!res.ok, "empty output must not count as success");
        assert_eq!(res.reason, Some(GEN_NONZERO_EXIT));
        assert!(!out.exists(), "empty output must be removed");

        // Subsequent valid run regenerates without being blocked by prior leftovers.
        std::fs::write(&fake, "#!/bin/sh\necho valid > \"$1\"\n").expect("script");
        let res = generate_with(
            &spec,
            &out,
            &dir.to_string_lossy(),
            &bin.to_string_lossy(),
            &mut |_| {},
        );
        assert!(res.ok, "{}", res.detail);
        assert_eq!(std::fs::read_to_string(&out).expect("read").trim(), "valid");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(unix)]
    fn timeout_kills_the_indexer_removes_partial_output_and_stops_draining() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!("scip-timeout-{}", std::process::id()));
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).expect("bin dir");
        let fake = bin.join("scip-hang");
        let out = dir.join("index.scip");
        let indexer_pid_file = dir.join("indexer.pid");
        let helper_pid_file = dir.join("helper.pid");
        // A helper inherits both pipes and outlives the indexer by a wide margin.
        std::fs::write(
            &fake,
            format!(
                "#!/bin/sh\necho partial > \"$1\"\necho $$ > \"{}\"\nsleep 60 &\necho $! > \"{}\"\nsleep 60\n",
                indexer_pid_file.display(),
                helper_pid_file.display()
            ),
        )
        .expect("script");
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).expect("chmod");

        let spec = IndexerSpec {
            language: "fixture",
            tool: "scip-hang",
            build_command: |_repo, out| vec!["scip-hang".to_string(), out.to_string()],
            env: no_env,
            install_hint: "install the fixture tool",
        };
        let read_pid = |file: &Path| {
            std::fs::read_to_string(file)
                .ok()
                .and_then(|text| text.trim().parse::<u32>().ok())
        };
        let alive = |pid: u32| {
            Command::new("kill")
                .args(["-0", &pid.to_string()])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|status| status.success())
        };

        let timeout = Duration::from_secs(2);
        let started = Instant::now();
        let err = run_tool(
            &spec,
            &out,
            &dir.to_string_lossy(),
            &bin.to_string_lossy(),
            timeout,
            &mut |_| {},
        );
        let elapsed = started.elapsed();

        assert!(matches!(err, Err(ToolFailure::Timeout)), "{err:?}");
        assert!(!out.exists(), "partial output must be removed on timeout");
        assert!(
            elapsed < timeout + Duration::from_secs(3),
            "the drain waited for the helper's pipe: {elapsed:?}"
        );
        let indexer_pid = read_pid(&indexer_pid_file).expect("the indexer must have started");
        assert!(
            !alive(indexer_pid),
            "indexer pid {indexer_pid} was not reaped"
        );
        if let Some(helper) = read_pid(&helper_pid_file) {
            let _ = Command::new("kill").arg(helper.to_string()).status();
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn recv_with_grace_stops_draining_after_grace_period() {
        let (tx, rx) = std::sync::mpsc::channel::<Vec<u8>>();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let handle = std::thread::spawn(move || {
            let _ = release_rx.recv();
            let _ = tx.send(b"late".to_vec());
        });

        let started = Instant::now();
        let got = recv_with_grace(rx, handle, Duration::from_millis(50));
        let elapsed = started.elapsed();

        let _ = release_tx.send(());
        assert!(got.is_none());
        assert!(elapsed < Duration::from_secs(1), "blocked for {elapsed:?}");
    }
}
