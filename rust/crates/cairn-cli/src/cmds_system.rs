//! System commands: health/lifecycle surface (doctor, serve, connect, installers).

use std::process::ExitCode;

use clap::Subcommand;

use crate::cmds_agents;
use crate::cmds_connect;
use crate::cmds_dashboard;
use crate::cmds_doctor;
use crate::cmds_lifecycle;
use crate::cmds_serve;

#[derive(Subcommand)]
pub enum SystemCommand {
    /// Run system health checks; exits 0 on PASS/WARN-only.
    Doctor {
        /// SQLite DB path.
        #[arg(long)]
        db: Option<String>,
        /// Emit JSON.
        #[arg(long)]
        json: bool,
        /// Repoint stale cairn-owned stdio/SSE registrations to the daemon URL.
        #[arg(long)]
        fix: bool,
    },
    /// System status and health across all layers.
    Status {
        /// SQLite DB path.
        #[arg(long)]
        db: Option<String>,
        /// Knowledge directory path.
        #[arg(long)]
        knowledge: Option<String>,
    },
    /// Manually re-index size/mtime-drifted files.
    Sync {
        #[arg(long)]
        workspace: Option<String>,
        /// SQLite DB path.
        #[arg(long)]
        db: Option<String>,
    },
    /// Report tool metrics by default; --builds/--quality/--contention/--tasks/--tokens/--unused render telemetry sections (combinable).
    Metrics {
        /// SQLite DB path.
        #[arg(long)]
        db: Option<String>,
        /// Filter by tool name.
        #[arg(long = "tool")]
        tool_name: Option<String>,
        /// Emit JSON.
        #[arg(long)]
        json: bool,
        /// Recent build-run trend with the resolution mix.
        #[arg(long)]
        builds: bool,
        /// Retrieval quality: empty-result rate, truncations, backend mix.
        #[arg(long)]
        quality: bool,
        /// Lock-contention events grouped by site.
        #[arg(long)]
        contention: bool,
        /// LLM task-queue lifecycle: events by kind and task type.
        #[arg(long)]
        tasks: bool,
        /// Estimated token usage (request/response/mean/truncations) per tool.
        #[arg(long)]
        tokens: bool,
        /// MCP catalog tools with no recorded calls.
        #[arg(long)]
        unused: bool,
    },
    /// Print a redacted diagnostic bundle (versions, doctor checks, recent errors, config); never uploads.
    Report {
        /// SQLite DB path.
        #[arg(long)]
        db: Option<String>,
        /// Emit the bundle as JSON.
        #[arg(long)]
        json: bool,
        /// Write the bundle to this file as well as printing it.
        #[arg(long)]
        out: Option<String>,
    },
    /// Start or reuse the shared HTTP daemon and print its URL.
    Connect {
        /// HTTP daemon port (default: the managed daemon's configured port, or 9876).
        #[arg(long)]
        port: Option<u16>,
        /// HTTP daemon host (default: the managed daemon's configured host, or 127.0.0.1).
        #[arg(long)]
        host: Option<String>,
        /// Ignored; accepted for compatibility.
        #[arg(long = "impl")]
        impl_: Option<String>,
    },
    /// Start the loopback-only web dashboard.
    Dashboard {
        /// SQLite DB path (default: central store for this workspace).
        #[arg(long)]
        db: Option<String>,
        /// Bind host, loopback only.
        #[arg(long, default_value = "127.0.0.1")]
        host: String,
        /// Bind port.
        #[arg(long, default_value_t = 8765)]
        port: u16,
    },
    /// Wire cairn into AI coding clients.
    #[command(name = "install-agents")]
    InstallAgents {
        /// Override detection: install for these clients (repeatable). Skips the interactive prompt.
        #[arg(long = "client")]
        clients: Vec<String>,
        /// Workspace root (default: cwd).
        #[arg(long)]
        workspace: Option<String>,
        /// Where to write configs: 'workspace' (./.claude/) or 'global' (~/.claude/).
        #[arg(long)]
        scope: Option<String>,
        /// Also overwrite files edited since cairn wrote them, and files cairn did not write.
        #[arg(long)]
        force: bool,
        /// Show what would be written; change nothing.
        #[arg(long = "dry-run")]
        dry_run: bool,
        /// Also install git hooks (post-commit + post-checkout) in repos.
        #[arg(long = "git-hooks")]
        git_hooks: bool,
        /// Skip the interactive prompt; install for detected clients that don't already have cairn.
        #[arg(short = 'y', long)]
        yes: bool,
        /// Re-run the recorded installs (this workspace and global) without prompts: update cairn's unchanged files, remove ones it no longer ships, keep hand-edited ones.
        #[arg(long, conflicts_with_all = ["clients", "git_hooks"])]
        refresh: bool,
        /// With --refresh: refresh every indexed workspace.
        #[arg(
            long = "all-workspaces",
            requires = "refresh",
            conflicts_with = "workspace"
        )]
        all_workspaces: bool,
        /// Copy shared skills, commands and agents into client folders instead of symlinking them to .agents/.
        #[arg(long)]
        copy: bool,
    },
    /// Remove cairn entries from AI client configs.
    #[command(name = "uninstall-agents")]
    UninstallAgents {
        /// Which clients to remove from (repeatable). Default: detected.
        #[arg(long = "client")]
        clients: Vec<String>,
        /// Which install scope to remove: 'workspace', 'global', or 'all'.
        #[arg(long)]
        scope: Option<String>,
        /// Workspace root (default: resolved).
        #[arg(long)]
        workspace: Option<String>,
    },
    /// Uninstall cairn: agent wiring, hooks, graph store; the binary step reports its removal.
    Uninstall {
        /// Remove everything for ALL workspaces (the entire ~/.cairn).
        #[arg(long)]
        full: bool,
        /// Remove agent wiring only.
        #[arg(long = "agents-only")]
        agents_only: bool,
        /// Remove git hooks only.
        #[arg(long = "hooks-only")]
        hooks_only: bool,
        /// Remove graph + knowledge data only.
        #[arg(long = "graph-only")]
        graph_only: bool,
        /// Report the cairn binary and its removal command only.
        #[arg(long = "package-only")]
        package_only: bool,
        /// Limit agent removal to these clients (repeatable).
        #[arg(long = "client")]
        clients: Vec<String>,
        /// Agent-wiring scope to remove: 'workspace', 'global', or 'all'.
        #[arg(long, default_value = "workspace")]
        scope: String,
        /// Workspace root (default: resolved).
        #[arg(long)]
        workspace: Option<String>,
        /// Show what would be removed; change nothing.
        #[arg(long = "dry-run")]
        dry_run: bool,
        /// Skip confirmations (implied by --full).
        #[arg(short = 'y', long)]
        yes: bool,
    },
    /// Print the installed cairn version.
    Version,
    /// Detect how this binary was installed and upgrade it to the latest release.
    Upgrade {
        /// Only print the installed and latest versions.
        #[arg(long)]
        check: bool,
    },
    /// Hook management: git hooks, and the agent hook entrypoints.
    Hooks {
        #[command(subcommand)]
        command: HooksGroup,
    },
    /// Start the HTTP MCP server daemon in the foreground, or manage the shared daemon.
    Serve {
        /// SQLite DB path (default: central store).
        #[arg(long)]
        db: Option<String>,
        /// HTTP daemon port.
        #[arg(long)]
        port: Option<u16>,
        /// Open the graph DB read-only (default: read-write).
        #[arg(long)]
        read_only: bool,
        /// Open the graph DB read-write (default).
        #[arg(long, conflicts_with = "read_only")]
        read_write: bool,
        /// Removed: cairn serves streamable HTTP only.
        #[arg(long, hide = true)]
        transport: Option<String>,
        /// Bind host for the HTTP daemon (loopback).
        #[arg(long)]
        host: Option<String>,
        /// Bearer API key required by the HTTP daemon on non-loopback binds.
        #[arg(long = "api-key")]
        api_key: Option<String>,
        /// Allow the write tools on a keyless daemon.
        #[arg(long = "allow-writes")]
        allow_writes: bool,
        /// Omit outputSchema and structuredContent duplication to save wire tokens.
        #[arg(long)]
        compact: bool,
        #[command(subcommand)]
        command: Option<ServeGroup>,
    },
}

#[derive(Subcommand)]
pub enum HooksGroup {
    /// Install git hooks.
    Install {
        /// Workspace root (default: resolved workspace).
        #[arg(long)]
        workspace: Option<String>,
    },
    /// Uninstall git hooks.
    Uninstall {
        /// Workspace root (default: resolved workspace).
        #[arg(long)]
        workspace: Option<String>,
    },
    /// Run an agent hook entrypoint over the JSON payload on stdin.
    #[command(hide = true)]
    Run {
        /// post_edit, session_end, post_tool_failure, or session_start.
        entrypoint: String,
    },
}

#[derive(Subcommand)]
pub enum ServeGroup {
    /// Run the HTTP MCP server daemon in the foreground.
    Run {
        /// SQLite DB path (default: central store).
        #[arg(long)]
        db: Option<String>,
        /// HTTP daemon port.
        #[arg(long)]
        port: Option<u16>,
        /// Open the graph DB read-only (default: read-write).
        #[arg(long)]
        read_only: bool,
        /// Open the graph DB read-write (default).
        #[arg(long, conflicts_with = "read_only")]
        read_write: bool,
        /// Removed: cairn serves streamable HTTP only.
        #[arg(long, hide = true)]
        transport: Option<String>,
        /// Bind host for the HTTP daemon (loopback).
        #[arg(long)]
        host: Option<String>,
        /// Bearer API key required by the HTTP daemon on non-loopback binds.
        #[arg(long = "api-key")]
        api_key: Option<String>,
        /// Allow the write tools on a keyless daemon.
        #[arg(long = "allow-writes")]
        allow_writes: bool,
        /// Omit outputSchema and structuredContent duplication to save wire tokens.
        #[arg(long)]
        compact: bool,
    },
    /// Start the daemon in the background.
    Start {
        /// SQLite DB path (default: central store).
        #[arg(long)]
        db: Option<String>,
        /// HTTP daemon port (default: the managed daemon's configured port, or 9876).
        #[arg(long)]
        port: Option<u16>,
        /// Bind host (default: the managed daemon's configured host, or 127.0.0.1).
        #[arg(long)]
        host: Option<String>,
        /// Open the graph DB read-only (default: read-write).
        #[arg(long)]
        read_only: bool,
        /// Open the graph DB read-write (default).
        #[arg(long, conflicts_with = "read_only")]
        read_write: bool,
        /// Bearer API key required by the HTTP daemon on non-loopback binds.
        #[arg(long = "api-key")]
        api_key: Option<String>,
        /// Allow the write tools on a keyless daemon.
        #[arg(long = "allow-writes")]
        allow_writes: bool,
        /// Omit outputSchema and structuredContent duplication to save wire tokens.
        #[arg(long)]
        compact: bool,
    },
    /// Stop the daemon.
    Stop {
        /// HTTP daemon port (default: the managed daemon's configured port).
        #[arg(long)]
        port: Option<u16>,
        /// HTTP daemon host (default: the managed daemon's configured host).
        #[arg(long)]
        host: Option<String>,
    },
    /// Print daemon status.
    Status {
        /// HTTP daemon port (default: the managed daemon's configured port).
        #[arg(long)]
        port: Option<u16>,
        /// HTTP daemon host (default: the managed daemon's configured host).
        #[arg(long)]
        host: Option<String>,
    },
    /// Restart the daemon.
    Restart {
        /// SQLite DB path (default: preserved from running daemon, or central store).
        #[arg(long)]
        db: Option<String>,
        /// HTTP daemon port (default: the managed daemon's configured port).
        #[arg(long)]
        port: Option<u16>,
        /// HTTP daemon host (default: the managed daemon's configured host).
        #[arg(long)]
        host: Option<String>,
        /// Open the graph DB read-only.
        #[arg(long)]
        read_only: bool,
        /// Open the graph DB read-write.
        #[arg(long, conflicts_with = "read_only")]
        read_write: bool,
        /// Bearer API key override.
        #[arg(long = "api-key")]
        api_key: Option<String>,
        /// Allow the write tools on a keyless daemon.
        #[arg(long = "allow-writes")]
        allow_writes: bool,
        /// Omit outputSchema and structuredContent duplication to save wire tokens.
        #[arg(long)]
        compact: bool,
    },
}

/// Run a system command.
pub fn run(command: SystemCommand) -> ExitCode {
    match command {
        SystemCommand::Doctor { db, json, fix } => cmds_doctor::run(cmds_doctor::DoctorArgs {
            db,
            as_json: json,
            fix,
        }),
        SystemCommand::Status { db, knowledge } => {
            cmds_lifecycle::run_status(cmds_lifecycle::StatusArgs { db, knowledge })
        }
        SystemCommand::Sync { workspace, db } => {
            cmds_lifecycle::run_sync(cmds_lifecycle::SyncArgs { workspace, db })
        }
        SystemCommand::Metrics {
            db,
            tool_name,
            json,
            builds,
            quality,
            contention,
            tasks,
            tokens,
            unused,
        } => cmds_lifecycle::run_metrics(cmds_lifecycle::MetricsArgs {
            db,
            tool: tool_name,
            as_json: json,
            builds,
            quality,
            contention,
            tasks,
            tokens,
            unused,
        }),
        SystemCommand::Report { db, json, out } => {
            cmds_lifecycle::run_report(cmds_lifecycle::ReportArgs {
                db,
                as_json: json,
                out,
            })
        }
        SystemCommand::Uninstall {
            full,
            agents_only,
            hooks_only,
            graph_only,
            package_only,
            clients,
            scope,
            workspace,
            dry_run,
            yes,
        } => cmds_lifecycle::run_uninstall(cmds_lifecycle::UninstallArgs {
            full,
            agents_only,
            hooks_only,
            graph_only,
            package_only,
            clients,
            scope,
            workspace,
            dry_run,
            yes,
        }),
        SystemCommand::Version => cmds_lifecycle::run_version(),
        SystemCommand::Upgrade { check } => {
            cmds_lifecycle::run_upgrade(cmds_lifecycle::UpgradeArgs { check })
        }
        SystemCommand::Connect { port, host, impl_ } => {
            cmds_connect::run(cmds_connect::ConnectArgs { port, host, impl_ })
        }
        SystemCommand::Dashboard { db, host, port } => {
            cmds_dashboard::run(cmds_dashboard::DashboardArgs { db, host, port })
        }
        SystemCommand::InstallAgents {
            clients,
            workspace,
            scope,
            force,
            dry_run,
            git_hooks,
            yes,
            refresh,
            all_workspaces,
            copy,
        } => cmds_agents::run_install(cmds_agents::InstallAgentsArgs {
            clients,
            workspace,
            scope,
            force,
            dry_run,
            git_hooks,
            yes,
            refresh,
            all_workspaces,
            copy,
        }),
        SystemCommand::UninstallAgents {
            clients,
            scope,
            workspace,
        } => cmds_agents::run_uninstall(cmds_agents::UninstallAgentsArgs {
            clients,
            scope,
            workspace,
        }),
        SystemCommand::Serve {
            db,
            port,
            read_only,
            read_write,
            transport,
            host,
            api_key,
            allow_writes,
            compact,
            command,
        } => {
            let outer = OuterServeFlags {
                db,
                port,
                read_only: read_only_state(read_only, read_write),
                transport,
                host,
                api_key,
                allow_writes,
                compact,
            };
            dispatch_serve(outer, command)
        }
        SystemCommand::Hooks { command } => match command {
            HooksGroup::Install { workspace } => run_hooks_install(workspace),
            HooksGroup::Uninstall { workspace } => run_hooks_uninstall(workspace),
            HooksGroup::Run { entrypoint } => crate::agent_hooks::run(&entrypoint),
        },
    }
}

struct OuterServeFlags {
    db: Option<String>,
    port: Option<u16>,
    read_only: Option<bool>,
    transport: Option<String>,
    host: Option<String>,
    api_key: Option<String>,
    allow_writes: bool,
    compact: bool,
}

fn read_only_state(read_only: bool, read_write: bool) -> Option<bool> {
    if read_only {
        Some(true)
    } else if read_write {
        Some(false)
    } else {
        None
    }
}

fn usage_err(msg: &str) -> ExitCode {
    eprintln!("cairn: error: {msg}");
    ExitCode::from(2)
}

fn merge_opt<T>(flag: &str, outer: Option<T>, inner: Option<T>) -> Result<Option<T>, String> {
    match (outer, inner) {
        (Some(_), Some(_)) => Err(format!(
            "{flag} cannot be specified both before and after the subcommand"
        )),
        (Some(v), None) | (None, Some(v)) => Ok(Some(v)),
        (None, None) => Ok(None),
    }
}

fn merge_bool(flag: &str, outer: bool, inner: bool) -> Result<bool, String> {
    if outer && inner {
        Err(format!(
            "{flag} cannot be specified both before and after the subcommand"
        ))
    } else {
        Ok(outer || inner)
    }
}

fn reject_unsupported_outer(sub: &str, outer: &OuterServeFlags) -> Result<(), String> {
    let disallowed = [
        ("--db", outer.db.is_some()),
        ("--read-only", outer.read_only == Some(true)),
        ("--read-write", outer.read_only == Some(false)),
        ("--api-key", outer.api_key.is_some()),
        ("--allow-writes", outer.allow_writes),
        ("--compact", outer.compact),
    ];
    for (flag, set) in disallowed {
        if set {
            return Err(format!("{flag} is not supported by `cairn serve {sub}`"));
        }
    }
    Ok(())
}

/// Resolved subcommand dispatch target for `cairn serve`, factored for contract tests.
enum ResolvedServe {
    Foreground(cmds_serve::ServeForegroundArgs),
    Start(cmds_serve::ServeStartArgs),
    Stop {
        port: Option<u16>,
        host: Option<String>,
    },
    Status(cmds_serve::ServeStatusArgs),
    Restart(cmds_serve::ServeRestartArgs),
    RemovedTransport {
        port: Option<u16>,
        host: Option<String>,
    },
}

fn resolve_serve(
    outer: OuterServeFlags,
    command: Option<ServeGroup>,
) -> Result<ResolvedServe, String> {
    if outer.transport.is_some() {
        return Ok(ResolvedServe::RemovedTransport {
            port: outer.port,
            host: outer.host,
        });
    }
    match command {
        None => Ok(ResolvedServe::Foreground(cmds_serve::ServeForegroundArgs {
            db: outer.db,
            port: outer.port,
            read_only: outer.read_only,
            host: outer.host,
            api_key: outer.api_key,
            allow_writes: outer.allow_writes,
            compact: outer.compact,
        })),
        Some(ServeGroup::Run {
            db,
            port,
            read_only,
            read_write,
            transport,
            host,
            api_key,
            allow_writes,
            compact,
        }) => {
            let port = merge_opt("--port", outer.port, port)?;
            let host = merge_opt("--host", outer.host, host)?;
            if transport.is_some() {
                return Ok(ResolvedServe::RemovedTransport { port, host });
            }
            Ok(ResolvedServe::Foreground(cmds_serve::ServeForegroundArgs {
                db: merge_opt("--db", outer.db, db)?,
                port,
                read_only: merge_opt(
                    "--read-only/--read-write",
                    outer.read_only,
                    read_only_state(read_only, read_write),
                )?,
                host,
                api_key: merge_opt("--api-key", outer.api_key, api_key)?,
                allow_writes: merge_bool("--allow-writes", outer.allow_writes, allow_writes)?,
                compact: merge_bool("--compact", outer.compact, compact)?,
            }))
        }
        Some(ServeGroup::Start {
            db,
            port,
            host,
            read_only,
            read_write,
            api_key,
            allow_writes,
            compact,
        }) => Ok(ResolvedServe::Start(cmds_serve::ServeStartArgs {
            db: merge_opt("--db", outer.db, db)?,
            port: merge_opt("--port", outer.port, port)?,
            host: merge_opt("--host", outer.host, host)?,
            read_only: merge_opt(
                "--read-only/--read-write",
                outer.read_only,
                read_only_state(read_only, read_write),
            )?,
            api_key: cmds_serve::StartApiKey::Resolve(merge_opt(
                "--api-key",
                outer.api_key,
                api_key,
            )?),
            allow_writes: merge_bool("--allow-writes", outer.allow_writes, allow_writes)?,
            compact: merge_bool("--compact", outer.compact, compact)?,
        })),
        Some(ServeGroup::Stop { port, host }) => {
            reject_unsupported_outer("stop", &outer)?;
            Ok(ResolvedServe::Stop {
                port: merge_opt("--port", outer.port, port)?,
                host: merge_opt("--host", outer.host, host)?,
            })
        }
        Some(ServeGroup::Status { port, host }) => {
            reject_unsupported_outer("status", &outer)?;
            Ok(ResolvedServe::Status(cmds_serve::ServeStatusArgs {
                port: merge_opt("--port", outer.port, port)?,
                host: merge_opt("--host", outer.host, host)?,
            }))
        }
        Some(ServeGroup::Restart {
            db,
            port,
            host,
            read_only,
            read_write,
            api_key,
            allow_writes,
            compact,
        }) => {
            let allow_writes = merge_bool("--allow-writes", outer.allow_writes, allow_writes)?;
            let compact = merge_bool("--compact", outer.compact, compact)?;
            Ok(ResolvedServe::Restart(cmds_serve::ServeRestartArgs {
                db: merge_opt("--db", outer.db, db)?,
                port: merge_opt("--port", outer.port, port)?,
                host: merge_opt("--host", outer.host, host)?,
                read_only: merge_opt(
                    "--read-only/--read-write",
                    outer.read_only,
                    read_only_state(read_only, read_write),
                )?,
                api_key: merge_opt("--api-key", outer.api_key, api_key)?,
                allow_writes: allow_writes.then_some(true),
                compact: compact.then_some(true),
            }))
        }
    }
}

fn dispatch_serve(outer: OuterServeFlags, command: Option<ServeGroup>) -> ExitCode {
    match resolve_serve(outer, command) {
        Err(msg) => usage_err(&msg),
        Ok(ResolvedServe::RemovedTransport { port, host }) => {
            cmds_serve::refuse_removed_transport(port, host.as_deref())
        }
        Ok(ResolvedServe::Foreground(args)) => cmds_serve::run_foreground(args),
        Ok(ResolvedServe::Start(args)) => cmds_serve::run_start(args),
        Ok(ResolvedServe::Stop { port, host }) => cmds_serve::run_stop_at(port, host),
        Ok(ResolvedServe::Status(args)) => cmds_serve::run_status(args),
        Ok(ResolvedServe::Restart(args)) => cmds_serve::run_restart(args),
    }
}

/// click.ClickException rendering: "Error: <msg>" on stderr, exit 1.
fn cli_err(msg: &str) -> ExitCode {
    eprintln!("Error: {msg}");
    ExitCode::FAILURE
}

fn hook_workspace(arg: Option<&str>) -> std::path::PathBuf {
    crate::store_paths::resolve_workspace(arg.map(std::path::Path::new))
}

pub(crate) fn run_hooks_install(workspace: Option<String>) -> ExitCode {
    let ws = hook_workspace(workspace.as_deref());
    let repos = crate::agent_install::discover_hook_repos(&ws);
    if repos.is_empty() {
        return cli_err(crate::agent_install::NO_GIT_REPOS_GUIDANCE);
    }
    match crate::agent_install::install_git_hooks(&repos) {
        Ok(installed) if installed.is_empty() => {
            println!("No hooks installed; existing non-cairn hooks were left untouched");
            ExitCode::SUCCESS
        }
        Ok(installed) => {
            println!(
                "Installed git hooks in {} {}: {}",
                installed.len(),
                if installed.len() == 1 {
                    "repo"
                } else {
                    "repos"
                },
                installed.join(", ")
            );
            ExitCode::SUCCESS
        }
        Err(msg) => cli_err(&msg),
    }
}

fn run_hooks_uninstall(workspace: Option<String>) -> ExitCode {
    let ws = hook_workspace(workspace.as_deref());
    let repos = crate::agent_install::discover_hook_repos(&ws);
    let removed = crate::agent_install::uninstall_git_hooks(&repos);
    println!(
        "Removed hooks from {} repos: {}",
        removed.len(),
        removed.join(", ")
    );
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use clap::{Command, Parser, Subcommand};

    use super::*;

    fn tree<T: Subcommand>() -> Command {
        T::augment_subcommands(Command::new("cairn"))
    }

    #[test]
    fn serve_run_parses_the_lifecycle_daemon_argv() {
        for (read_only, allow_writes) in [(false, true), (true, false)] {
            let plist = cairn_daemon::lifecycle::render_plist(
                "cairn",
                9876,
                "127.0.0.1",
                None,
                None,
                None,
                read_only,
                None,
                allow_writes,
            );
            let cli = crate::cli::Cli::try_parse_from(plist.program_arguments.clone())
                .expect("lifecycle-composed serve argv must parse");
            let crate::cli::Command::System(SystemCommand::Serve {
                command:
                    Some(ServeGroup::Run {
                        allow_writes: parsed,
                        ..
                    }),
                ..
            }) = cli.command
            else {
                panic!("expected serve run");
            };
            assert_eq!(parsed, allow_writes);
        }
    }

    #[test]
    fn version_prints_the_package_version() {
        assert_eq!(run(SystemCommand::Version), ExitCode::SUCCESS);
    }

    #[test]
    fn version_about_describes_printing_the_version() {
        let about = tree::<SystemCommand>()
            .find_subcommand("version")
            .expect("version subcommand")
            .get_about()
            .map(|s| s.to_string())
            .unwrap_or_default();
        assert_eq!(about, "Print the installed cairn version");
    }

    #[test]
    fn hooks_install_and_uninstall_manage_repo_hooks() {
        let _env = crate::test_env::EnvScope::new("hooks-cli");
        let dir = std::env::temp_dir().join(format!(
            "cairn-hooks-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        let ws = dir.join("ws");
        let repo = ws.join("repo");
        std::fs::create_dir_all(repo.join(".git/hooks")).expect("repo");
        std::fs::create_dir_all(dir.join("empty")).expect("empty dir");
        let ws_arg = ws.to_string_lossy().to_string();

        let code = run(SystemCommand::Hooks {
            command: HooksGroup::Install {
                workspace: Some(ws_arg.clone()),
            },
        });
        assert_eq!(code, ExitCode::SUCCESS);
        let post_commit = repo.join(".git/hooks/post-commit");
        let post_checkout = repo.join(".git/hooks/post-checkout");
        assert!(post_commit.exists() && post_checkout.exists());

        let code = run(SystemCommand::Hooks {
            command: HooksGroup::Uninstall {
                workspace: Some(ws_arg),
            },
        });
        assert_eq!(code, ExitCode::SUCCESS);
        assert!(!post_commit.exists() && !post_checkout.exists());

        let code = run(SystemCommand::Hooks {
            command: HooksGroup::Install {
                workspace: Some(dir.join("empty").to_string_lossy().to_string()),
            },
        });
        assert_eq!(code, ExitCode::FAILURE, "no-repos guidance is an error");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn parse_serve(argv: &[&str]) -> Result<ResolvedServe, String> {
        let cli = crate::cli::Cli::try_parse_from(argv).expect("argv must parse");
        let crate::cli::Command::System(SystemCommand::Serve {
            db,
            port,
            read_only,
            read_write,
            transport,
            host,
            api_key,
            allow_writes,
            compact,
            command,
        }) = cli.command
        else {
            panic!("expected serve");
        };
        resolve_serve(
            OuterServeFlags {
                db,
                port,
                read_only: read_only_state(read_only, read_write),
                transport,
                host,
                api_key,
                allow_writes,
                compact,
            },
            command,
        )
    }

    #[test]
    fn serve_outer_flags_forward_or_reject_instead_of_dropping() {
        let ResolvedServe::Status(status) =
            parse_serve(&["cairn", "serve", "--port", "9001", "status"]).expect("forward status")
        else {
            panic!("expected status");
        };
        assert_eq!(status.port, Some(9001));

        let ResolvedServe::Start(start) = parse_serve(&[
            "cairn",
            "serve",
            "--read-only",
            "--compact",
            "--db",
            "/tmp/x.kg",
            "start",
            "--port",
            "9002",
        ])
        .expect("forward start") else {
            panic!("expected start");
        };
        assert_eq!(start.port, Some(9002));
        assert_eq!(start.read_only, Some(true));
        assert!(start.compact);
        assert_eq!(start.db.as_deref(), Some("/tmp/x.kg"));

        let ResolvedServe::Stop { port, host } =
            parse_serve(&["cairn", "serve", "--port", "9003", "--host", "::1", "stop"])
                .expect("forward stop")
        else {
            panic!("expected stop");
        };
        assert_eq!(port, Some(9003));
        assert_eq!(host.as_deref(), Some("::1"));

        // Incompatible outer flags on status/stop must error instead of dropping silently.
        let err = parse_serve(&["cairn", "serve", "--read-only", "status"])
            .err()
            .expect("unsupported flag on status");
        assert!(err.contains("--read-only"), "{err}");
        let err = parse_serve(&["cairn", "serve", "--db", "/tmp/x.kg", "stop"])
            .err()
            .expect("unsupported flag on stop");
        assert!(err.contains("--db"), "{err}");

        // Duplicate flag before and after subcommand must error.
        let err = parse_serve(&["cairn", "serve", "--port", "1", "status", "--port", "2"])
            .err()
            .expect("duplicate port");
        assert!(err.contains("--port"), "{err}");
    }
}
