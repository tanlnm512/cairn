//! One isolated agent session: a fixture copy indexed by cairn with the current agent templates
//! installed, a private daemon serving its store, and a headless Claude Code run inside it.

use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::json;

use crate::flow_bench::corpus::{self, BenchTerm, FIXTURE, Gap};
use crate::flow_bench::git_init;

/// Built-in tools the session has; the rest of Claude Code's tools stay off.
const BUILTIN_TOOLS: &str = "Read,Grep,Glob,Bash,Skill,Agent";
/// Pre-approved under `dontAsk`, which denies every other call instead of prompting.
const ALLOWED_TOOLS: &str = "Read Grep Glob Skill Agent mcp__cairn Bash(cairn:*)";
const DAEMON_BOOT: Duration = Duration::from_secs(30);
const POLL: Duration = Duration::from_millis(200);

pub(crate) struct Agent<'a> {
    pub(crate) claude: &'a str,
    pub(crate) model: Option<&'a str>,
    pub(crate) budget_usd: f64,
    pub(crate) timeout: Duration,
}

pub(crate) struct Outcome {
    pub(crate) stream: String,
    pub(crate) wall_ms: u64,
    pub(crate) failure: Option<String>,
}

pub(crate) struct Sandbox {
    workspace: PathBuf,
    home: PathBuf,
    bin: PathBuf,
    mcp_config: PathBuf,
    daemon: Child,
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
    }
}

/// `program` with the sandbox's cairn home and binary first on PATH, and no inherited `CAIRN_*`.
fn scrubbed(program: impl AsRef<std::ffi::OsStr>, home: &Path, bin: &Path) -> Command {
    let mut cmd = Command::new(program);
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("CAIRN_") {
            cmd.env_remove(key);
        }
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    let dirs = std::iter::once(bin.to_path_buf()).chain(std::env::split_paths(&path));
    cmd.env("PATH", std::env::join_paths(dirs).unwrap_or(path))
        .env("CAIRN_HOME", home)
        .env("CAIRN_TELEMETRY", "off")
        .env("NO_COLOR", "1")
        .stdin(Stdio::null());
    cmd
}

fn run_checked(mut cmd: Command, what: &str) -> Result<(), String> {
    let output = cmd.output().map_err(|err| format!("{what}: {err}"))?;
    if output.status.success() {
        return Ok(());
    }
    Err(format!(
        "{what} failed ({}): {}{}",
        output.status,
        String::from_utf8_lossy(&output.stderr).trim(),
        String::from_utf8_lossy(&output.stdout).trim()
    ))
}

fn link_binary(cairn: &Path, bin: &Path) -> Result<(), String> {
    fs::create_dir_all(bin).map_err(|err| format!("mkdir {}: {err}", bin.display()))?;
    let name = cairn
        .file_name()
        .ok_or("the cairn binary path has no file name")?;
    let target = bin.join(name);
    #[cfg(unix)]
    let linked = std::os::unix::fs::symlink(cairn, &target);
    #[cfg(not(unix))]
    let linked = fs::copy(cairn, &target).map(|_| ());
    linked.map_err(|err| format!("link {}: {err}", target.display()))
}

fn free_port() -> Result<u16, String> {
    TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .map(|addr| addr.port())
        .map_err(|err| format!("no free loopback port: {err}"))
}

fn healthy(port: u16) -> bool {
    let Ok(mut stream) = TcpStream::connect(("127.0.0.1", port)) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let request =
        format!("GET /healthz HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n");
    if stream.write_all(request.as_bytes()).is_err() {
        return false;
    }
    let mut reply = String::new();
    let _ = stream.read_to_string(&mut reply);
    reply.starts_with("HTTP/1.1 200") && reply.contains("\"status\":\"ok\"")
}

fn write_mcp_config(sandbox: &Sandbox, port: u16) -> Result<(), String> {
    let key = fs::read_to_string(sandbox.home.join("mcp-api-key")).unwrap_or_default();
    let mut server = json!({"type": "http", "url": format!("http://127.0.0.1:{port}/mcp")});
    if !key.trim().is_empty() {
        server["headers"] = json!({"Authorization": format!("Bearer {}", key.trim())});
    }
    let body = serde_json::to_string_pretty(&json!({"mcpServers": {"cairn": server}}))
        .map_err(|err| err.to_string())?;
    // The installer registered the shared daemon's URL; the session must reach this one.
    for path in [&sandbox.mcp_config, &sandbox.workspace.join(".mcp.json")] {
        fs::write(path, &body).map_err(|err| format!("write {}: {err}", path.display()))?;
    }
    Ok(())
}

/// Copy the fixture into `dir` (planting `gap`), index it, add `terms`, install the agent
/// integration for Claude Code, and serve its store from a private daemon.
pub(crate) fn prepare(
    cairn: &Path,
    dir: &Path,
    gap: Option<&Gap>,
    terms: &[BenchTerm],
) -> Result<Sandbox, String> {
    let workspace = dir.join(FIXTURE);
    corpus::copy_tree(&corpus::bench_root().join(FIXTURE), &workspace)?;
    if let Some(gap) = gap {
        corpus::plant(&workspace, gap)?;
    }
    git_init(&workspace)?;
    let (home, bin, user_home) = (
        dir.join("cairn-home"),
        dir.join("bin"),
        dir.join("user-home"),
    );
    link_binary(cairn, &bin)?;
    fs::create_dir_all(&user_home)
        .map_err(|err| format!("mkdir {}: {err}", user_home.display()))?;
    let mut init = scrubbed(cairn, &home, &bin);
    init.current_dir(&workspace)
        .arg("init")
        .arg("--workspace")
        .arg(&workspace);
    run_checked(init, "cairn init")?;
    for term in terms {
        let mut add = scrubbed(cairn, &home, &bin);
        add.current_dir(&workspace).args(term.add_args());
        run_checked(add, "cairn term add")?;
    }
    let mut install = scrubbed(cairn, &home, &bin);
    // A private HOME keeps the installer's global-hook repair away from the real ~/.claude.
    install
        .current_dir(&workspace)
        .env("HOME", &user_home)
        .args([
            "install-agents",
            "--client",
            "claude",
            "--scope",
            "workspace",
            "--yes",
        ])
        .arg("--workspace")
        .arg(&workspace);
    run_checked(install, "cairn install-agents")?;
    let port = free_port()?;
    let log_path = dir.join("daemon.log");
    let log = fs::File::create(&log_path).map_err(|err| format!("create daemon log: {err}"))?;
    let err_log = log.try_clone().map_err(|err| err.to_string())?;
    let mut serve = scrubbed(cairn, &home, &bin);
    serve
        .current_dir(&workspace)
        .args(["serve", "run", "--port", &port.to_string()])
        .stdout(log)
        .stderr(err_log);
    let daemon = serve.spawn().map_err(|err| format!("cairn serve: {err}"))?;
    let mut sandbox = Sandbox {
        workspace,
        home,
        bin,
        mcp_config: dir.join("mcp.json"),
        daemon,
    };
    let started = Instant::now();
    while !healthy(port) {
        let exited = sandbox.daemon.try_wait().ok().flatten();
        if exited.is_some() || started.elapsed() > DAEMON_BOOT {
            let log = fs::read_to_string(&log_path).unwrap_or_default();
            return Err(format!(
                "cairn daemon on port {port} never became healthy: {log}"
            ));
        }
        std::thread::sleep(POLL);
    }
    write_mcp_config(&sandbox, port)?;
    Ok(sandbox)
}

fn claude_args(prompt: &str, mcp_config: &Path, agent: &Agent<'_>) -> Vec<String> {
    let mut args: Vec<String> = [
        "-p",
        prompt,
        "--output-format",
        "stream-json",
        "--verbose",
        "--no-session-persistence",
        "--strict-mcp-config",
        "--setting-sources",
        "project,local",
        "--permission-mode",
        "dontAsk",
        "--tools",
        BUILTIN_TOOLS,
        "--allowedTools",
        ALLOWED_TOOLS,
    ]
    .map(str::to_owned)
    .to_vec();
    args.push("--mcp-config".into());
    args.push(mcp_config.to_string_lossy().into_owned());
    args.push("--max-budget-usd".into());
    args.push(agent.budget_usd.to_string());
    if let Some(model) = agent.model {
        args.push("--model".into());
        args.push(model.into());
    }
    args
}

impl Sandbox {
    /// Run one headless Claude Code session on `prompt`, streaming its JSON events to `transcript`.
    pub(crate) fn run_agent(
        &self,
        agent: &Agent<'_>,
        prompt: &str,
        transcript: &Path,
    ) -> Result<Outcome, String> {
        let out = fs::File::create(transcript)
            .map_err(|err| format!("create {}: {err}", transcript.display()))?;
        let err_path = transcript.with_extension("stderr");
        let err = fs::File::create(&err_path)
            .map_err(|err| format!("create {}: {err}", err_path.display()))?;
        let mut cmd = scrubbed(agent.claude, &self.home, &self.bin);
        cmd.current_dir(&self.workspace)
            .args(claude_args(prompt, &self.mcp_config, agent))
            .stdout(out)
            .stderr(err);
        let started = Instant::now();
        let mut child = cmd
            .spawn()
            .map_err(|err| format!("cannot run {}: {err}", agent.claude))?;
        let status = loop {
            if let Some(status) = child.try_wait().map_err(|err| err.to_string())? {
                break Some(status);
            }
            if started.elapsed() > agent.timeout {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            std::thread::sleep(POLL);
        };
        let wall_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let failure = match status {
            None => Some(format!("timed out after {}s", agent.timeout.as_secs())),
            Some(status) if !status.success() => {
                let stderr = fs::read_to_string(&err_path).unwrap_or_default();
                Some(format!("claude exited {status}: {}", stderr.trim()))
            }
            Some(_) => None,
        };
        Ok(Outcome {
            stream: fs::read_to_string(transcript).unwrap_or_default(),
            wall_ms,
            failure,
        })
    }
}
