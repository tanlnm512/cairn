//! Daemon lifecycle: launchd plist, stray sweep, healthz reuse probe, daemon start.

use std::collections::{BTreeSet, HashSet};
use std::io::Write as _;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde_json::Value;

/// LaunchAgent label of the shared daemon.
pub const LABEL: &str = "dev.cairn.mcp";
pub const DEFAULT_PORT: u16 = 9876;
pub const DEFAULT_HOST: &str = "127.0.0.1";
/// SIGTERM wait budget before escalating to SIGKILL; exceeds the daemon's 5s drain window.
pub const TERM_WAIT_TIMEOUT: Duration = Duration::from_secs(8);
const LAUNCHCTL_TIMEOUT: Duration = Duration::from_secs(15);
const PROCBE_TIMEOUT: Duration = Duration::from_secs(5);
const HEALTHZ_TIMEOUT: Duration = Duration::from_secs(2);
const START_LOCK_TIMEOUT: Duration = Duration::from_secs(120);

/// `cairn serve <sub>` lifecycle subcommands: transient CLI invocations, never
/// servers -- the stray sweeper must not target them.
pub const SERVE_LIFECYCLE_SUBCOMMANDS: [&str; 4] = ["start", "stop", "status", "restart"];

pub fn is_macos() -> bool {
    cfg!(target_os = "macos")
}

pub fn agents_dir() -> PathBuf {
    home_dir().join("Library").join("LaunchAgents")
}

/// Bind suffix for non-default `(host, port)` pairs; None for the default `127.0.0.1:9876`.
fn bind_suffix(host: &str, port: u16) -> Option<String> {
    let bare = host.trim_matches(['[', ']']);
    if bare == DEFAULT_HOST && port == DEFAULT_PORT {
        return None;
    }
    if bare == DEFAULT_HOST {
        return Some(port.to_string());
    }
    let sanitized: String = bare
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = sanitized.trim_matches('_');
    let host_part = if trimmed.is_empty() { "bind" } else { trimmed };
    Some(format!("{host_part}-{port}"))
}

/// LaunchAgent label for `(host, port)`: `LABEL` on the default bind, suffixed otherwise.
pub fn label_for(host: &str, port: u16) -> String {
    match bind_suffix(host, port) {
        None => LABEL.to_string(),
        Some(suffix) => format!("{LABEL}.{suffix}"),
    }
}

pub fn plist_path() -> PathBuf {
    plist_path_for(DEFAULT_HOST, DEFAULT_PORT)
}

/// LaunchAgent plist path for `(host, port)`.
pub fn plist_path_for(host: &str, port: u16) -> PathBuf {
    agents_dir().join(format!("{}.plist", label_for(host, port)))
}

pub fn log_path() -> PathBuf {
    home_dir()
        .join("Library")
        .join("Logs")
        .join("cairn-mcp.log")
}

/// CAIRN_HOME for daemon state, resolved at call time (env override wins).
pub fn daemon_home() -> PathBuf {
    cairn_store::paths::current_cairn_home()
}

pub fn daemon_log_path() -> PathBuf {
    if is_macos() {
        log_path()
    } else {
        daemon_home().join("cairn-mcp.log")
    }
}

pub fn pidfile_path() -> PathBuf {
    pidfile_path_for(DEFAULT_HOST, DEFAULT_PORT)
}

/// Pidfile path for `(host, port)`.
pub fn pidfile_path_for(host: &str, port: u16) -> PathBuf {
    match bind_suffix(host, port) {
        None => daemon_home().join("mcp-daemon.pid"),
        Some(suffix) => daemon_home().join(format!("mcp-daemon-{suffix}.pid")),
    }
}

/// Start-lock path for `(host, port)`.
fn lockfile_path_for(host: &str, port: u16) -> PathBuf {
    match bind_suffix(host, port) {
        None => daemon_home().join("mcp-daemon.lock"),
        Some(suffix) => daemon_home().join(format!("mcp-daemon-{suffix}.lock")),
    }
}

/// Connect-lock path for `(host, port)`.
pub fn connect_lockfile_path_for(host: &str, port: u16) -> PathBuf {
    match bind_suffix(host, port) {
        None => daemon_home().join("mcp-connect.lock"),
        Some(suffix) => daemon_home().join(format!("mcp-connect-{suffix}.lock")),
    }
}

/// Parse a raw PID from `path` without checking liveness.
pub fn pidfile_pid_at(path: &Path) -> Option<u32> {
    let text = std::fs::read_to_string(path).ok()?;
    text.trim().parse::<u32>().ok()
}

/// Parse the raw PID from the default pidfile without checking liveness.
pub fn pidfile_pid() -> Option<u32> {
    pidfile_pid_at(&pidfile_path_for(DEFAULT_HOST, DEFAULT_PORT))
}

/// PID from `path` only when the process is alive and its cmdline is a `cairn serve` server.
pub fn live_pidfile_pid_at(path: &Path) -> Option<u32> {
    let pid = pidfile_pid_at(path)?;
    if !pid_alive(pid) {
        return None;
    }
    let cmdline = pid_cmdline(pid)?;
    is_cairn_serve_cmdline(&cmdline).then_some(pid)
}

/// Live, cmdline-verified PID for `(host, port)`, or None when absent or stale.
pub fn live_pidfile_pid_for(host: &str, port: u16) -> Option<u32> {
    live_pidfile_pid_at(&pidfile_path_for(host, port))
}

fn home_dir() -> PathBuf {
    cairn_store::home::platform_home().unwrap_or_else(|| PathBuf::from("/"))
}

/// True when `name` is this engine's binary file name (`cairn`, or
/// `cairn.exe` on Windows).
pub fn is_cairn_binary_name(name: &std::ffi::OsStr) -> bool {
    if name == "cairn" {
        return true;
    }
    #[cfg(windows)]
    if name == "cairn.exe" {
        return true;
    }
    false
}

// --- plist template ---------------------------------------------------------

/// Absolute path of the cairn executable to launch: CAIRN_BIN, then this
/// process when it is named `cairn`, then PATH lookup, then the ~/.local install.
pub fn cg_bin() -> String {
    let running = std::env::current_exe()
        .ok()
        .filter(|exe| exe.file_name().is_some_and(is_cairn_binary_name))
        .map(|exe| exe.to_string_lossy().into_owned());
    cg_bin_from(
        std::env::var("CAIRN_BIN").ok().as_deref(),
        running.as_deref(),
        which_cairn().as_deref(),
        &home_dir(),
    )
}

/// Pure core of `cg_bin`: first existing candidate wins, else `"cairn"` for launchd's PATH.
pub fn cg_bin_from(
    cairn_bin_env: Option<&str>,
    running_bin: Option<&str>,
    which: Option<&str>,
    home: &Path,
) -> String {
    let local_install = home
        .join(".local")
        .join("bin")
        .join("cairn")
        .to_string_lossy()
        .into_owned();
    for cand in [
        cairn_bin_env,
        running_bin,
        which,
        Some(local_install.as_str()),
    ] {
        if let Some(c) = cand
            && Path::new(c).exists()
        {
            return c.to_string();
        }
    }
    "cairn".to_string()
}

fn which_cairn() -> Option<String> {
    cairn_store::exec::which("cairn").map(|p| p.to_string_lossy().into_owned())
}

/// The LaunchAgent plist for a read-write-by-default `cairn serve run` daemon.
pub struct LaunchdPlist {
    pub label: String,
    pub program_arguments: Vec<String>,
    pub environment_variables: Vec<(String, String)>,
    pub run_at_load: bool,
    pub keep_alive: bool,
    pub stdout_path: String,
    pub stderr_path: String,
}

impl LaunchdPlist {
    /// Override the LaunchAgent label (used for non-default bind keys).
    fn with_label(mut self, label: String) -> Self {
        self.label = label;
        self
    }

    /// Add `--compact` to `ProgramArguments` when enabled.
    fn with_compact(mut self, compact: bool) -> Self {
        if compact && !self.program_arguments.iter().any(|a| a == "--compact") {
            self.program_arguments.push("--compact".to_string());
        }
        self
    }
}

/// Render the plist for `bin` (the exec'd cairn binary) serving the given store.
#[allow(clippy::too_many_arguments)]
pub fn render_plist(
    bin: &str,
    port: u16,
    host: &str,
    workspace: Option<&str>,
    db_path: Option<&str>,
    knowledge_path: Option<&str>,
    read_only: bool,
    api_key: Option<&str>,
    allow_writes: bool,
) -> LaunchdPlist {
    let mut env: Vec<(String, String)> = vec![(
        "PATH".to_string(),
        std::env::var("PATH").unwrap_or_else(|_| "/usr/local/bin:/usr/bin:/bin".to_string()),
    )];
    // Propagate a non-default CAIRN_HOME so the daemon resolves config and
    // shared libs under the same store the invoking shell used.
    if let Ok(home) = std::env::var("CAIRN_HOME")
        && !home.trim().is_empty()
    {
        env.push(("CAIRN_HOME".to_string(), home));
    }
    for (key, value) in [
        ("CAIRN_WORKSPACE", workspace),
        ("CAIRN_DB", db_path),
        ("CAIRN_KNOWLEDGE", knowledge_path),
        // launchd does not inherit the shell env: without this a keyed
        // non-loopback daemon exits at the bind guard and crash-loops.
        ("CAIRN_MCP_API_KEY", api_key.filter(|k| !k.is_empty())),
    ] {
        if let Some(v) = value {
            env.push((key.to_string(), v.to_string()));
        }
    }
    let mut args = vec![
        bin.to_string(),
        "serve".to_string(),
        "run".to_string(),
        "--port".to_string(),
        port.to_string(),
        "--host".to_string(),
        host.to_string(),
    ];
    if read_only {
        args.push("--read-only".to_string());
        env.push(("CAIRN_READ_ONLY".to_string(), "1".to_string()));
    }
    if allow_writes {
        args.push("--allow-writes".to_string());
    }
    let log = log_path().to_string_lossy().into_owned();
    LaunchdPlist {
        label: LABEL.to_string(),
        program_arguments: args,
        environment_variables: env,
        run_at_load: true,
        keep_alive: true,
        stdout_path: log.clone(),
        stderr_path: log,
    }
}

fn xml_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Serialize the plist as launchd-loadable XML (string/bool/array/dict values only).
pub fn plist_xml(plist: &LaunchdPlist) -> String {
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \
         \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n<dict>\n",
    );
    let put_str = |out: &mut String, key: &str, value: &str| {
        out.push_str(&format!(
            "  <key>{key}</key>\n  <string>{}</string>\n",
            xml_escape(value)
        ));
    };
    put_str(&mut out, "Label", &plist.label);
    out.push_str("  <key>ProgramArguments</key>\n  <array>\n");
    for arg in &plist.program_arguments {
        out.push_str(&format!("    <string>{}</string>\n", xml_escape(arg)));
    }
    out.push_str("  </array>\n");
    out.push_str("  <key>EnvironmentVariables</key>\n  <dict>\n");
    for (key, value) in &plist.environment_variables {
        put_str(&mut out, &xml_escape(key), value);
    }
    out.push_str("  </dict>\n");
    out.push_str(&format!(
        "  <key>RunAtLoad</key>\n  <{}/>\n",
        if plist.run_at_load { "true" } else { "false" }
    ));
    out.push_str(&format!(
        "  <key>KeepAlive</key>\n  <{}/>\n",
        if plist.keep_alive { "true" } else { "false" }
    ));
    put_str(&mut out, "StandardOutPath", &plist.stdout_path);
    put_str(&mut out, "StandardErrorPath", &plist.stderr_path);
    out.push_str("</dict>\n</plist>\n");
    out
}

static PRIVATE_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Atomically write `contents` to `path` with owner-only (0600) permissions on Unix.
fn write_private_file(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let base = path.file_name().unwrap_or_default().to_string_lossy();
    let pid = std::process::id();
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(0o600);
    }
    let mut created = None;
    for _ in 0..64 {
        let seq = PRIVATE_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let candidate = path.with_file_name(format!(".{base}.tmp.{pid}.{nanos}.{seq}"));
        match opts.open(&candidate) {
            Ok(file) => {
                created = Some((candidate, file));
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    let Some((tmp, mut file)) = created else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "could not allocate a unique temporary file",
        ));
    };
    let write_res = (|| -> std::io::Result<()> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        }
        file.write_all(contents)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&tmp, path)?;
        Ok(())
    })();
    if write_res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    write_res
}

/// Write the rendered plist to `path` with 0600 permissions; returns the path written.
pub fn write_plist_file(path: &Path, plist: &LaunchdPlist) -> std::io::Result<PathBuf> {
    write_private_file(path, plist_xml(plist).as_bytes())?;
    Ok(path.to_path_buf())
}

// --- stray sweep ------------------------------------------------------------

/// True when `cmdline` is a real `cairn serve` server invocation (anchored,
/// subcommands excluded).
pub fn is_cairn_serve_cmdline(cmdline: &str) -> bool {
    let tokens: Vec<&str> = cmdline.split_whitespace().collect();
    if tokens.len() < 2 {
        return false;
    }
    let bin_is_cairn = Path::new(tokens[0])
        .file_name()
        .is_some_and(is_cairn_binary_name);
    if !bin_is_cairn || tokens[1] != "serve" {
        return false;
    }
    !(tokens.len() > 2 && SERVE_LIFECYCLE_SUBCOMMANDS.contains(&tokens[2]))
}

/// Full command line of `pid`; None when unreadable (never identify-and-kill blindly).
#[cfg(target_os = "linux")]
pub fn pid_cmdline(pid: u32) -> Option<String> {
    pid_cmdline_procfs(pid).or_else(|| pid_cmdline_ps(pid))
}

/// Full command line of `pid` via PowerShell CIM; None when unreadable.
#[cfg(windows)]
pub fn pid_cmdline(pid: u32) -> Option<String> {
    let script = format!("(Get-CimInstance Win32_Process -Filter 'ProcessId={pid}').CommandLine");
    let output = run_with_timeout(
        Command::new("powershell").args(["-NoProfile", "-NonInteractive", "-Command", &script]),
        PROCBE_TIMEOUT,
    )?;
    if !output.status.success() {
        return None;
    }
    let line = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if line.is_empty() { None } else { Some(line) }
}

/// Full command line of `pid` via ps; None when unreadable.
#[cfg(not(any(target_os = "linux", windows)))]
pub fn pid_cmdline(pid: u32) -> Option<String> {
    pid_cmdline_ps(pid)
}

/// Whitespace-joined `/proc/<pid>/cmdline`; None when absent or empty.
#[cfg(target_os = "linux")]
fn pid_cmdline_procfs(pid: u32) -> Option<String> {
    let raw = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    if raw.is_empty() {
        return None;
    }
    Some(
        String::from_utf8_lossy(&raw)
            .split('\0')
            .filter(|t| !t.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
            .trim()
            .to_string(),
    )
}

/// `ps -p <pid> -o command=` output; None when unreadable or empty.
#[cfg(not(windows))]
fn pid_cmdline_ps(pid: u32) -> Option<String> {
    let output = run_with_timeout(
        Command::new("ps").args(["-p", &pid.to_string(), "-o", "command="]),
        PROCBE_TIMEOUT,
    )?;
    if !output.status.success() {
        return None;
    }
    let line = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if line.is_empty() { None } else { Some(line) }
}

fn run_with_timeout(cmd: &mut Command, timeout: Duration) -> Option<std::process::Output> {
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().ok()?;
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return child.wait_with_output().ok(),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(_) => return None,
        }
    }
}

/// Pids whose cmdline mentions `cairn serve` — a deliberately over-matching superset.
#[cfg(windows)]
pub fn pgrep_candidates() -> Vec<u32> {
    let script = "Get-CimInstance Win32_Process -Filter \"CommandLine LIKE '%cairn serve%'\" \
                  | ForEach-Object { $_.ProcessId }";
    let Some(output) = run_with_timeout(
        Command::new("powershell").args(["-NoProfile", "-NonInteractive", "-Command", script]),
        PROCBE_TIMEOUT,
    ) else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    String::from_utf8_lossy(&output.stdout)
        .split_whitespace()
        .filter_map(|t| t.parse::<u32>().ok())
        .collect()
}

/// Pids whose cmdline mentions `cairn serve` — a deliberately over-matching superset.
#[cfg(not(windows))]
pub fn pgrep_candidates() -> Vec<u32> {
    let Some(output) = run_with_timeout(
        Command::new("pgrep").args(["-f", "cairn serve"]),
        PROCBE_TIMEOUT,
    ) else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    String::from_utf8_lossy(&output.stdout)
        .split_whitespace()
        .filter_map(|t| t.parse::<u32>().ok())
        .collect()
}

/// Pids holding `db_path` open; None means verification failed (never conflated with empty).
pub fn db_holder_pids(db_path: &Path) -> Option<HashSet<u32>> {
    #[cfg(windows)]
    {
        // No lsof equivalent: report unverified so the sweep never kills blind.
        let _ = db_path;
        None
    }
    #[cfg(not(windows))]
    {
        let output = run_with_timeout(
            Command::new("lsof").args(["-F", "p"]).arg(db_path),
            PROCBE_TIMEOUT,
        )?;
        // lsof exits 1 when the file is open by no one; stderr set means real failure.
        let code = output.status.code();
        let failed = match code {
            Some(0) => false,
            Some(1) => !String::from_utf8_lossy(&output.stderr).trim().is_empty(),
            _ => true,
        };
        if failed {
            return None;
        }
        let mut holders = HashSet::new();
        for line in String::from_utf8_lossy(&output.stdout).lines() {
            let line = line.trim();
            if let Some(pid) = line.strip_prefix('p')
                && let Ok(pid) = pid.parse::<u32>()
            {
                holders.insert(pid);
            }
        }
        Some(holders)
    }
}

/// Direct child pids of `ppid` (best-effort, empty on failure).
pub fn children_of(ppid: u32) -> HashSet<u32> {
    let Some(output) = run_with_timeout(
        Command::new("pgrep").args(["-P", &ppid.to_string()]),
        PROCBE_TIMEOUT,
    ) else {
        return HashSet::new();
    };
    if !output.status.success() {
        return HashSet::new();
    }
    String::from_utf8_lossy(&output.stdout)
        .split_whitespace()
        .filter_map(|t| t.parse::<u32>().ok())
        .collect()
}

fn launchctl(args: &[&str]) -> Option<std::process::Output> {
    if !is_macos() {
        return None;
    }
    let mut cmd = Command::new("launchctl");
    cmd.args(args);
    run_with_timeout(&mut cmd, LAUNCHCTL_TIMEOUT)
}

/// True if the named LaunchAgent label is currently loaded.
pub fn is_loaded_label(label: &str) -> bool {
    launchctl(&["list", label])
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// PID of the running daemon for `label`, or None; parses both launchctl output formats.
pub fn running_pid_for_label(label: &str) -> Option<u32> {
    let output = launchctl(&["list", label])?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    // Modern plist-style output: "PID" = 6155;
    for window in stdout.match_indices("\"PID\"") {
        let rest = &stdout[window.0..];
        if let Some(eq) = rest.find('=')
            && let Some(semi) = rest.find(';')
            && eq < semi
            && let Ok(pid) = rest[eq + 1..semi].trim().parse::<u32>()
        {
            return Some(pid);
        }
    }
    // Tab-separated output: PID<Tab>Status<Tab>Label.
    for line in stdout.lines() {
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() >= 3
            && let Ok(pid) = parts[0].trim().parse::<u32>()
        {
            return Some(pid);
        }
    }
    None
}

/// PID of the default running daemon, or None.
pub fn running_pid() -> Option<u32> {
    running_pid_for_label(LABEL)
}

/// Managed LaunchAgent `(label, plist_path)` pairs under `dir`.
fn list_managed_plists_in(dir: &Path) -> Vec<(String, PathBuf)> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let Some(label) = name.strip_suffix(".plist") else {
            continue;
        };
        if label == LABEL || label.starts_with(&format!("{LABEL}.")) {
            found.push((label.to_string(), path));
        }
    }
    found.sort_by(|a, b| a.0.cmp(&b.0));
    found
}

/// Managed LaunchAgent `(label, plist_path)` pairs under `agents_dir()`.
fn list_managed_plists() -> Vec<(String, PathBuf)> {
    list_managed_plists_in(&agents_dir())
}

/// Managed daemon pidfile paths under `dir`.
fn list_managed_pidfiles_in(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if name == "mcp-daemon.pid" || (name.starts_with("mcp-daemon-") && name.ends_with(".pid")) {
            found.push(path);
        }
    }
    found.sort();
    found
}

/// Managed daemon pidfile paths under `daemon_home()`.
fn list_managed_pidfiles() -> Vec<PathBuf> {
    list_managed_pidfiles_in(&daemon_home())
}

fn protected_managed_pids() -> HashSet<u32> {
    let mut protected = HashSet::new();
    protected.insert(std::process::id());
    if is_macos() {
        let mut labels: HashSet<String> = list_managed_plists()
            .into_iter()
            .map(|(label, _)| label)
            .collect();
        labels.insert(LABEL.to_string());
        for label in labels {
            if let Some(pid) = running_pid_for_label(&label) {
                protected.insert(pid);
                protected.extend(children_of(pid));
            }
        }
    }
    for pf in list_managed_pidfiles() {
        if let Some(pid) = live_pidfile_pid_at(&pf) {
            protected.insert(pid);
            protected.extend(children_of(pid));
        }
    }
    protected
}

/// Inputs to the stray sweep that callers with their own daemon bookkeeping override.
pub struct SweepCtx<'a> {
    pub db_path: &'a Path,
    /// Pid recorded in the daemon pidfile (None when absent/unparsable).
    pub pidfile_pid: Option<u32>,
    /// Pids to never target: this process, the launchd daemon and its children.
    pub protected: HashSet<u32>,
}

/// Find `cairn serve` pids not managed by launchd that hold this db; never
/// kills unverified pids (empty on lsof failure).
pub fn find_strays_ctx(ctx: &SweepCtx<'_>) -> Vec<u32> {
    let mut protected = ctx.protected.clone();
    if let Some(pf) = ctx.pidfile_pid
        && !protected.contains(&pf)
        && let Some(cmdline) = pid_cmdline(pf)
        && is_cairn_serve_cmdline(&cmdline)
    {
        protected.insert(pf);
    }

    let server_pids: Vec<u32> = pgrep_candidates()
        .into_iter()
        .filter(|pid| !protected.contains(pid))
        .filter(|pid| {
            pid_cmdline(*pid)
                .map(|c| is_cairn_serve_cmdline(&c))
                .unwrap_or(false)
        })
        .collect();
    if server_pids.is_empty() {
        return Vec::new();
    }
    let Some(holders) = db_holder_pids(ctx.db_path) else {
        eprintln!(
            "cairn: stray sweep skipped -- could not verify which processes \
             hold the DB; not killing unverified `cairn serve` candidates"
        );
        return Vec::new();
    };
    server_pids
        .into_iter()
        .filter(|pid| holders.contains(pid))
        .collect()
}

/// Find strays against the real environment (managed launchd pids, pidfiles, own pid).
pub fn find_strays(db_path: &Path) -> Vec<u32> {
    find_strays_ctx(&SweepCtx {
        db_path,
        pidfile_pid: live_pidfile_pid_at(&pidfile_path()),
        protected: protected_managed_pids(),
    })
}

fn send_signal(pid: u32, signal: &str) -> bool {
    #[cfg(windows)]
    {
        // Windows has no signals: TERM is a best-effort close, KILL is force
        // with the child tree. A non-force kill of a console process reports
        // failure while the process lives, so only spawn failure is "not sent".
        let mut args: Vec<&str> = vec!["/T", "/PID"];
        if signal.eq_ignore_ascii_case("KILL") {
            args.insert(0, "/F");
        }
        Command::new("taskkill")
            .args(&args)
            .arg(pid.to_string())
            .status()
            .map(|_| true)
            .unwrap_or(false)
    }
    #[cfg(unix)]
    {
        let Ok(raw) = i32::try_from(pid) else {
            return false;
        };
        if raw <= 0 {
            return false;
        }
        let sig = match signal {
            "TERM" => libc::SIGTERM,
            "KILL" => libc::SIGKILL,
            "INT" => libc::SIGINT,
            _ => return false,
        };
        // SAFETY: `raw > 0` targets one process; `libc::kill` has no memory-safety preconditions.
        unsafe { libc::kill(raw, sig) == 0 }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (pid, signal);
        false
    }
}

/// Liveness probe (signal 0): true while the pid exists and is signallable.
fn pid_alive(pid: u32) -> bool {
    #[cfg(windows)]
    {
        let Some(output) = run_with_timeout(
            Command::new("tasklist").args(["/NH", "/FI", &format!("PID eq {pid}")]),
            PROCBE_TIMEOUT,
        ) else {
            return false;
        };
        tasklist_reports_pid(&String::from_utf8_lossy(&output.stdout), pid)
    }
    #[cfg(unix)]
    {
        let Ok(raw) = i32::try_from(pid) else {
            return false;
        };
        if raw <= 0 {
            return false;
        }
        // SAFETY: `raw > 0` probes one process with signal 0 without signalling process groups.
        unsafe { libc::kill(raw, 0) == 0 }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = pid;
        false
    }
}

/// True when `tasklist /NH` output has a row whose image runs as `pid`.
#[cfg(windows)]
fn tasklist_reports_pid(stdout: &str, pid: u32) -> bool {
    let wanted = pid.to_string();
    stdout.lines().any(|line| {
        line.split_whitespace()
            .nth(1)
            .is_some_and(|field| field == wanted)
    })
}

/// Outcome of `terminate_pid`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminateOutcome {
    /// Process was absent, already dead, or did not match `cmd_check`.
    NotSignalled,
    /// Process exited cleanly after SIGTERM.
    Terminated,
    /// Process did not exit within timeout and was terminated with SIGKILL.
    Killed,
    /// Process remained alive after SIGKILL.
    StillAlive,
}

/// SIGTERM, wait, then SIGKILL; `cmd_check` re-verification aborts on pid reuse.
pub fn terminate_pid(
    pid: u32,
    timeout: Duration,
    cmd_check: Option<&dyn Fn(&str) -> bool>,
) -> TerminateOutcome {
    let still_ours = || match cmd_check {
        None => true,
        Some(check) => pid_cmdline(pid).map(|c| check(&c)).unwrap_or(false),
    };
    if !still_ours() {
        return TerminateOutcome::NotSignalled;
    }
    if !send_signal(pid, "TERM") {
        return TerminateOutcome::NotSignalled;
    }
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if !pid_alive(pid) {
            return TerminateOutcome::Terminated;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    if !still_ours() {
        return TerminateOutcome::Terminated;
    }
    let _ = send_signal(pid, "KILL");
    let kill_deadline = Instant::now() + Duration::from_secs(1);
    while Instant::now() < kill_deadline {
        if !pid_alive(pid) || !still_ours() {
            return TerminateOutcome::Killed;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    if !pid_alive(pid) || !still_ours() {
        TerminateOutcome::Killed
    } else {
        TerminateOutcome::StillAlive
    }
}

/// Find and kill stray `cairn serve` processes; returns the count killed.
pub fn sweep_strays_ctx(ctx: &SweepCtx<'_>, log: bool) -> usize {
    let strays = find_strays_ctx(ctx);
    let mut killed = 0usize;
    for pid in &strays {
        let outcome = terminate_pid(*pid, TERM_WAIT_TIMEOUT, Some(&is_cairn_serve_cmdline));
        if matches!(
            outcome,
            TerminateOutcome::Terminated | TerminateOutcome::Killed
        ) {
            killed += 1;
            if log {
                eprintln!("cairn: stray sweeper killed orphan cairn serve pid {pid}");
            }
        }
    }
    killed
}

/// Find and kill strays against the real environment; returns the count killed.
pub fn sweep_strays(db_path: &Path, log: bool) -> usize {
    sweep_strays_ctx(
        &SweepCtx {
            db_path,
            pidfile_pid: live_pidfile_pid_at(&pidfile_path()),
            protected: protected_managed_pids(),
        },
        log,
    )
}

// --- reuse probe: mcp_url + bounded HTTP GET /healthz ------------------------

/// Format `host` and `port` as `host:port`, bracketing IPv6 literals.
pub fn format_host_port(host: &str, port: u16) -> String {
    let bare = host.trim_matches(['[', ']']);
    if bare.contains(':') {
        format!("[{bare}]:{port}")
    } else {
        format!("{bare}:{port}")
    }
}

/// Parse an IPv4 or IPv6 bind host (with or without brackets) and port into a `SocketAddr`.
pub fn parse_bind_addr(host: &str, port: u16) -> Result<SocketAddr, String> {
    let bare = host.trim_matches(['[', ']']);
    let ip: IpAddr = bare.parse().map_err(|e| {
        format!("invalid bind host '{host}': expected an IP address such as 127.0.0.1 or ::1 ({e})")
    })?;
    Ok(SocketAddr::new(ip, port))
}

pub fn mcp_url(port: u16, host: &str) -> String {
    format!("http://{}/mcp", format_host_port(host, port))
}

fn xml_unescape(text: &str) -> String {
    text.replace("&quot;", "\"")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

/// Bounded HTTP/1.1 GET with optional extra headers; brackets IPv6 literals for Host.
fn http_get_with_headers(
    host: &str,
    port: u16,
    path: &str,
    extra_headers: &[&str],
    timeout: Duration,
) -> Option<(u16, Vec<u8>)> {
    let bare = host.trim_matches(['[', ']']);
    let wire_host = if bare.contains(':') {
        format!("[{bare}]")
    } else {
        bare.to_string()
    };
    cairn_query::http::request(&wire_host, port, "GET", path, None, extra_headers, timeout)
        .ok()
        .map(|reply| (reply.status, reply.body))
}

/// Bounded HTTP/1.1 GET returning (status, body); None on any transport or
/// parse failure. Loopback-tool grade: no TLS, no redirects, no keep-alive.
pub fn http_get(host: &str, port: u16, path: &str, timeout: Duration) -> Option<(u16, Vec<u8>)> {
    http_get_with_headers(host, port, path, &[], timeout)
}

/// True when a parsed `/healthz` JSON payload reports a healthy cairn daemon.
pub fn healthz_payload_ok(payload: &Value) -> bool {
    let status_ok = payload.get("status").and_then(Value::as_str) == Some("ok");
    let has_cairn_marker = payload.get("store_id").is_some()
        || payload.get("db").is_some()
        || payload.get("impl").is_some();
    status_ok && has_cairn_marker
}

/// True when the daemon answers GET /healthz with HTTP 200 and a healthy cairn payload.
pub fn healthz_responds(port: u16, host: &str) -> bool {
    healthz_json(port, host).is_some_and(|payload| healthz_payload_ok(&payload))
}

/// Parsed `/healthz` JSON object with optional Bearer key, or None when status != 200.
pub fn healthz_json_with_key(port: u16, host: &str, api_key: Option<&str>) -> Option<Value> {
    let auth_header = api_key
        .filter(|k| !k.is_empty())
        .map(|k| format!("Authorization: Bearer {k}"));
    let headers: Vec<&str> = auth_header.iter().map(String::as_str).collect();
    let (status, body) = http_get_with_headers(host, port, "/healthz", &headers, HEALTHZ_TIMEOUT)?;
    if status != 200 {
        return None;
    }
    let value: Value = serde_json::from_slice(&body).ok()?;
    value.is_object().then_some(value)
}

/// Parsed /healthz JSON object, or None when the daemon does not answer 200.
pub fn healthz_json(port: u16, host: &str) -> Option<Value> {
    healthz_json_with_key(port, host, None)
}

// --- bind and config discovery --------------------------------------------------

/// Extract the (--port, --host) pair from a `serve run` argv; Nones when absent.
pub fn args_bind(args: &[&str]) -> (Option<u16>, Option<String>) {
    let mut port = None;
    let mut host = None;
    let mut iter = args.iter();
    while let Some(tok) = iter.next() {
        if *tok == "--port"
            && let Some(next) = iter.next()
            && let Ok(p) = next.parse::<u16>()
        {
            port = Some(p);
        } else if *tok == "--host"
            && let Some(next) = iter.next()
        {
            host = Some((*next).to_string());
        }
    }
    (port, host)
}

/// ProgramArguments strings of the LaunchAgent plist at `path`, when parseable.
pub fn plist_program_arguments(path: &Path) -> Option<Vec<String>> {
    let text = std::fs::read_to_string(path).ok()?;
    let start = text.find("<key>ProgramArguments</key>")? + "<key>ProgramArguments</key>".len();
    let rest = &text[start..];
    let array = rest.get(..rest.find("</array>")?)?;
    let mut args = Vec::new();
    let mut search = array;
    while let Some(open) = search.find("<string>") {
        let after = &search[open + "<string>".len()..];
        let close = after.find("</string>")?;
        args.push(xml_unescape(&after[..close]));
        search = &after[close + "</string>".len()..];
    }
    Some(args)
}

/// EnvironmentVariables key/value pairs of the LaunchAgent plist at `path`, when parseable.
fn plist_environment_variables(path: &Path) -> Option<Vec<(String, String)>> {
    let text = std::fs::read_to_string(path).ok()?;
    let start =
        text.find("<key>EnvironmentVariables</key>")? + "<key>EnvironmentVariables</key>".len();
    let rest = &text[start..];
    let dict_open = rest.find("<dict>")?;
    let after_open = &rest[dict_open + "<dict>".len()..];
    let dict = after_open.get(..after_open.find("</dict>")?)?;
    let mut pairs = Vec::new();
    let mut search = dict;
    while let Some(key_open) = search.find("<key>") {
        let after_key = &search[key_open + "<key>".len()..];
        let key_close = after_key.find("</key>")?;
        let key = xml_unescape(&after_key[..key_close]);
        let rest_after_key = &after_key[key_close + "</key>".len()..];
        let val_open = rest_after_key.find("<string>")?;
        let after_val = &rest_after_key[val_open + "<string>".len()..];
        let val_close = after_val.find("</string>")?;
        let val = xml_unescape(&after_val[..val_close]);
        pairs.push((key, val));
        search = &after_val[val_close + "</string>".len()..];
    }
    Some(pairs)
}

/// Effective configuration recovered from a running or plist-configured daemon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManagedDaemonConfig {
    pub port: Option<u16>,
    pub host: Option<String>,
    pub api_key: Option<String>,
    pub allow_writes: bool,
    pub read_only: bool,
    pub compact: bool,
    pub db: Option<String>,
}

fn env_is_affirmative(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

/// Parse daemon flags and environment into a `ManagedDaemonConfig`.
fn parse_managed_config(args: &[&str], env: &[(String, String)]) -> ManagedDaemonConfig {
    let (port, host) = args_bind(args);
    let mut allow_writes = false;
    let mut read_only_flag = None;
    let mut compact = false;
    let mut db = None;
    let mut api_key_flag = None;
    let mut iter = args.iter();
    while let Some(tok) = iter.next() {
        match *tok {
            "--allow-writes" => allow_writes = true,
            "--read-only" => read_only_flag = Some(true),
            "--read-write" => read_only_flag = Some(false),
            "--compact" => compact = true,
            "--db" => {
                if let Some(next) = iter.next() {
                    db = Some((*next).to_string());
                }
            }
            "--api-key" => {
                if let Some(next) = iter.next()
                    && !next.is_empty()
                {
                    api_key_flag = Some((*next).to_string());
                }
            }
            _ => {}
        }
    }
    let env_get = |name: &str| {
        env.iter()
            .rev()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.clone())
            .filter(|v| !v.is_empty())
    };
    let api_key = api_key_flag.or_else(|| env_get("CAIRN_MCP_API_KEY"));
    let read_only = read_only_flag
        .unwrap_or_else(|| env_get("CAIRN_READ_ONLY").is_some_and(|v| env_is_affirmative(&v)));
    let db = db.or_else(|| env_get("CAIRN_DB"));
    ManagedDaemonConfig {
        port,
        host,
        api_key,
        allow_writes,
        read_only,
        compact,
        db,
    }
}

#[cfg(target_os = "linux")]
fn pid_environ(pid: u32) -> Vec<(String, String)> {
    let Ok(raw) = std::fs::read(format!("/proc/{pid}/environ")) else {
        return Vec::new();
    };
    String::from_utf8_lossy(&raw)
        .split('\0')
        .filter_map(|entry| {
            let (k, v) = entry.split_once('=')?;
            Some((k.to_string(), v.to_string()))
        })
        .collect()
}

#[cfg(not(target_os = "linux"))]
fn pid_environ(_pid: u32) -> Vec<(String, String)> {
    Vec::new()
}

/// Recover the managed daemon's saved configuration for `(host, port)`, if any.
pub fn daemon_config_for(host: &str, port: u16) -> Option<ManagedDaemonConfig> {
    if is_macos() {
        let plist = plist_path_for(host, port);
        if let Some(args) = plist_program_arguments(&plist) {
            let env = plist_environment_variables(&plist).unwrap_or_default();
            let refs: Vec<&str> = args.iter().map(String::as_str).collect();
            return Some(parse_managed_config(&refs, &env));
        }
    }
    let pid = live_pidfile_pid_for(host, port)?;
    let cmdline = pid_cmdline(pid)?;
    let args: Vec<String> = cmdline.split_whitespace().map(String::from).collect();
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let env = pid_environ(pid);
    Some(parse_managed_config(&refs, &env))
}

/// (port, host) the managed daemon was started with, from its plist or live pidfile argv;
/// Nones when undiscoverable.
pub fn daemon_bind() -> (Option<u16>, Option<String>) {
    if is_macos() {
        if let Some(args) = plist_program_arguments(&plist_path()) {
            let refs: Vec<&str> = args.iter().map(String::as_str).collect();
            let bind = args_bind(&refs);
            if bind.0.is_some() || bind.1.is_some() {
                return bind;
            }
        }
        let plists = list_managed_plists();
        if plists.len() == 1
            && let Some(args) = plist_program_arguments(&plists[0].1)
        {
            let refs: Vec<&str> = args.iter().map(String::as_str).collect();
            return args_bind(&refs);
        }
    }
    let default_pf = pidfile_path();
    if let Some(pid) = live_pidfile_pid_at(&default_pf)
        && let Some(cmdline) = pid_cmdline(pid)
    {
        let args: Vec<String> = cmdline.split_whitespace().map(String::from).collect();
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let bind = args_bind(&refs);
        if bind.0.is_some() || bind.1.is_some() {
            return bind;
        }
    }
    let live_pfs: Vec<u32> = list_managed_pidfiles()
        .into_iter()
        .filter_map(|pf| live_pidfile_pid_at(&pf))
        .collect();
    if live_pfs.len() == 1
        && let Some(cmdline) = pid_cmdline(live_pfs[0])
    {
        let args: Vec<String> = cmdline.split_whitespace().map(String::from).collect();
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        return args_bind(&refs);
    }
    (None, None)
}

/// Parse a bind suffix (`9877`, `0_0_0_0-9877`, `1-9876`) back into `(host, port)`.
fn parse_bind_suffix(suffix: &str) -> Option<(String, u16)> {
    if let Ok(port) = suffix.parse::<u16>() {
        return Some((DEFAULT_HOST.to_string(), port));
    }
    let (host_part, port_str) = suffix.rsplit_once('-')?;
    let port = port_str.parse::<u16>().ok()?;
    if host_part == "1" {
        return Some(("::1".to_string(), port));
    }
    if let Ok(ip) = host_part.replace('_', ".").parse::<Ipv4Addr>() {
        return Some((ip.to_string(), port));
    }
    if let Ok(ip) = host_part.replace('_', ":").parse::<Ipv6Addr>() {
        return Some((ip.to_string(), port));
    }
    None
}

/// Normalize optional `(host, port)` bind fields with defaults and IP canonicalization.
fn normalize_bind(host: Option<String>, port: Option<u16>) -> (String, u16) {
    let port = port.unwrap_or(DEFAULT_PORT);
    let raw_host = host.unwrap_or_else(|| DEFAULT_HOST.to_string());
    let host = parse_bind_addr(&raw_host, port)
        .map(|addr| addr.ip().to_string())
        .unwrap_or(raw_host);
    (host, port)
}

/// True when the plist's `CAIRN_HOME` matches `target_home` (or the plist carries no env dict).
fn plist_matches_home(path: &Path, target_home: &Path, default_home: &Path) -> bool {
    let Some(env) = plist_environment_variables(path) else {
        return true;
    };
    let plist_home = env
        .iter()
        .rev()
        .find(|(k, v)| k == "CAIRN_HOME" && !v.trim().is_empty())
        .map(|(_, v)| {
            let expanded = if let Some(rest) = v.trim().strip_prefix("~/") {
                home_dir().join(rest)
            } else if v.trim() == "~" {
                home_dir()
            } else {
                PathBuf::from(v.trim())
            };
            cairn_store::paths::resolve_path(&expanded)
        })
        .unwrap_or_else(|| default_home.to_path_buf());
    plist_home == target_home
}

/// Enumerate every managed daemon `(host, port)` bind under `agents` and `home`.
fn managed_daemon_binds_in(
    agents: &Path,
    home: &Path,
    default_home: &Path,
    include_plists: bool,
) -> Vec<(String, u16)> {
    let target_home = cairn_store::paths::resolve_path(home);
    let resolved_default = cairn_store::paths::resolve_path(default_home);
    let mut binds: BTreeSet<(String, u16)> = BTreeSet::new();
    if include_plists {
        for (label, path) in list_managed_plists_in(agents) {
            if !plist_matches_home(&path, &target_home, &resolved_default) {
                continue;
            }
            let bind = plist_program_arguments(&path)
                .map(|args| {
                    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
                    args_bind(&refs)
                })
                .filter(|(p, h)| p.is_some() || h.is_some())
                .map(|(p, h)| normalize_bind(h, p))
                .or_else(|| {
                    if label == LABEL {
                        Some((DEFAULT_HOST.to_string(), DEFAULT_PORT))
                    } else {
                        label
                            .strip_prefix(&format!("{LABEL}."))
                            .and_then(parse_bind_suffix)
                    }
                });
            if let Some(bind) = bind {
                binds.insert(bind);
            }
        }
    }
    for pf in list_managed_pidfiles_in(home) {
        let from_live = live_pidfile_pid_at(&pf)
            .and_then(pid_cmdline)
            .map(|cmdline| {
                let args: Vec<String> = cmdline.split_whitespace().map(String::from).collect();
                let refs: Vec<&str> = args.iter().map(String::as_str).collect();
                args_bind(&refs)
            })
            .filter(|(p, h)| p.is_some() || h.is_some())
            .map(|(p, h)| normalize_bind(h, p));
        let bind = from_live.or_else(|| {
            let name = pf.file_name()?.to_str()?;
            if name == "mcp-daemon.pid" {
                Some((DEFAULT_HOST.to_string(), DEFAULT_PORT))
            } else {
                name.strip_prefix("mcp-daemon-")
                    .and_then(|rest| rest.strip_suffix(".pid"))
                    .and_then(parse_bind_suffix)
            }
        });
        if let Some(bind) = bind {
            binds.insert(bind);
        }
    }
    binds.into_iter().collect()
}

/// Enumerate every managed daemon `(host, port)` configured for this `CAIRN_HOME`.
pub fn managed_daemon_binds() -> Vec<(String, u16)> {
    managed_daemon_binds_in(
        &agents_dir(),
        &daemon_home(),
        &home_dir().join(".cairn"),
        is_macos(),
    )
}

/// True when any managed daemon for this `CAIRN_HOME` is running via launchd or pidfile.
pub fn any_managed_daemon_live() -> bool {
    for (host, port) in managed_daemon_binds() {
        if is_macos() {
            let plist = plist_path_for(&host, port);
            if plist.exists() && running_pid_for_label(&label_for(&host, port)).is_some() {
                return true;
            }
        }
        if live_pidfile_pid_for(&host, port).is_some() {
            return true;
        }
    }
    false
}

// --- launchd load / unload --------------------------------------------------------

fn current_uid() -> Option<String> {
    let out = run_with_timeout(Command::new("id").arg("-u"), PROCBE_TIMEOUT)?;
    if !out.status.success() {
        return None;
    }
    let uid = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!uid.is_empty() && uid.bytes().all(|b| b.is_ascii_digit())).then_some(uid)
}

fn is_not_loaded_stderr(stderr: &str) -> bool {
    let lower = stderr.to_ascii_lowercase();
    lower.trim().is_empty()
        || lower.contains("could not find specified service")
        || lower.contains("could not find service")
        || lower.contains("not loaded")
        || lower.contains("no such process")
}

/// Classify a `launchctl bootout`/`unload` exit status and stderr against load state.
fn classify_launchctl_unload(
    status: Option<i32>,
    stderr: &str,
    still_loaded: bool,
) -> Result<(), String> {
    match status {
        Some(0) => {
            if still_loaded {
                Err("launchctl unload exited 0 but the LaunchAgent is still loaded".to_string())
            } else {
                Ok(())
            }
        }
        None => Err("launchctl unload was terminated by signal".to_string()),
        Some(code) => {
            if !still_loaded && is_not_loaded_stderr(stderr) {
                Ok(())
            } else {
                let detail = stderr.trim();
                if detail.is_empty() {
                    Err(format!("launchctl unload failed (exit {code})"))
                } else {
                    Err(format!("launchctl unload failed (exit {code}): {detail}"))
                }
            }
        }
    }
}

/// Load (and start) the LaunchAgent plist at `path`; Err carries the failure reason.
fn load_for(path: &Path) -> Result<(), String> {
    if !is_macos() {
        return Err("LaunchAgent daemon management is macOS-only.".to_string());
    }
    if !path.exists() {
        return Err(format!(
            "{} not found. Run `cairn serve start` first to create it.",
            path.display()
        ));
    }
    match launchctl(&["load", &path.to_string_lossy()]) {
        None => Err(format!(
            "launchctl load timed out after {}s",
            LAUNCHCTL_TIMEOUT.as_secs()
        )),
        Some(output) if output.status.success() => Ok(()),
        Some(output) => {
            let detail = String::from_utf8_lossy(&output.stderr).trim().to_string();
            if detail.is_empty() {
                Err("launchctl load failed".to_string())
            } else {
                Err(format!("launchctl load failed: {detail}"))
            }
        }
    }
}

/// Unload (and stop) the named LaunchAgent; distinguishes already-unloaded from errors.
pub fn unload_for(label: &str, path: &Path) -> Result<(), String> {
    if !is_macos() {
        return Err("LaunchAgent daemon management is macOS-only.".to_string());
    }
    if !is_loaded_label(label) && !path.exists() {
        return Ok(());
    }
    if let Some(uid) = current_uid() {
        let target = format!("gui/{uid}/{label}");
        match launchctl(&["bootout", &target]) {
            None => {
                return Err(format!(
                    "launchctl bootout timed out after {}s",
                    LAUNCHCTL_TIMEOUT.as_secs()
                ));
            }
            Some(output) => {
                let stderr = String::from_utf8_lossy(&output.stderr);
                let still_loaded = is_loaded_label(label);
                if classify_launchctl_unload(output.status.code(), &stderr, still_loaded).is_ok() {
                    return Ok(());
                }
                if !path.exists() {
                    return classify_launchctl_unload(output.status.code(), &stderr, still_loaded);
                }
            }
        }
    }
    if !path.exists() {
        return Ok(());
    }
    match launchctl(&["unload", &path.to_string_lossy()]) {
        None => Err(format!(
            "launchctl unload timed out after {}s",
            LAUNCHCTL_TIMEOUT.as_secs()
        )),
        Some(output) => {
            let stderr = String::from_utf8_lossy(&output.stderr);
            classify_launchctl_unload(output.status.code(), &stderr, is_loaded_label(label))
        }
    }
}

// --- daemon start -------------------------------------------------------------------

/// Store wiring a daemon start needs for the plist/env it launches with.
pub struct StoreBinding {
    pub workspace: PathBuf,
    pub db: PathBuf,
    pub knowledge: PathBuf,
}

/// Inputs to `ensure_daemon_running`.
pub struct StartDaemonOptions<'a> {
    pub port: u16,
    pub host: &'a str,
    pub api_key: Option<&'a str>,
    pub allow_writes: bool,
    pub read_only: bool,
    pub compact: bool,
    pub store: &'a StoreBinding,
}

/// Bounded exclusive flock over `path`; Err carries the timeout/failure text.
pub fn lockfile_guard(
    path: &Path,
    timeout: Duration,
    poll: Duration,
) -> Result<std::fs::File, String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .read(true)
        .open(path)
        .map_err(|e| e.to_string())?;
    let deadline = Instant::now() + timeout;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(std::fs::TryLockError::WouldBlock) => {
                if Instant::now() >= deadline {
                    return Err(format!(
                        "timed out after {}s waiting for the daemon start lock ({})",
                        timeout.as_secs(),
                        path.display()
                    ));
                }
                std::thread::sleep(poll);
            }
            Err(error) => return Err(error.to_string()),
        }
    }
}

fn wait_for_healthz(port: u16, host: &str) -> bool {
    for _ in 0..60 {
        if healthz_responds(port, host) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    false
}

fn write_pidfile_at(path: &Path, pid: u32) -> std::io::Result<()> {
    write_private_file(path, format!("{pid}\n").as_bytes())
}

/// Kill a verified pidfile daemon that holds this db but is not serving healthz.
fn cycle_wedged_daemon(port: u16, host: &str, db_path: &Path) {
    let pf_path = pidfile_path_for(host, port);
    let Some(pf_pid) = pidfile_pid_at(&pf_path) else {
        return;
    };
    if healthz_responds(port, host) {
        return;
    }
    let Some(cmdline) = pid_cmdline(pf_pid) else {
        let _ = std::fs::remove_file(&pf_path);
        return;
    };
    if !is_cairn_serve_cmdline(&cmdline) {
        let _ = std::fs::remove_file(&pf_path);
        return;
    }
    let Some(holders) = db_holder_pids(db_path) else {
        return;
    };
    if !holders.contains(&pf_pid) {
        return;
    }
    let _ = terminate_pid(pf_pid, TERM_WAIT_TIMEOUT, Some(&is_cairn_serve_cmdline));
    let _ = std::fs::remove_file(&pf_path);
}

/// Launch a detached `serve run` child (the non-macOS daemonize fallback).
fn spawn_daemonized(bin: &str, opts: &StartDaemonOptions<'_>) -> std::io::Result<u32> {
    let log_path = daemon_log_path();
    if let Some(parent) = log_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let mut log_opts = std::fs::OpenOptions::new();
    log_opts.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        log_opts.mode(0o600);
    }
    let log = log_opts.open(&log_path)?;
    let log_err = log.try_clone()?;
    let mut cmd = Command::new(bin);
    cmd.args([
        "serve",
        "run",
        "--port",
        &opts.port.to_string(),
        "--host",
        opts.host,
    ])
    .stdin(Stdio::null())
    .stdout(Stdio::from(log))
    .stderr(Stdio::from(log_err))
    .env("CAIRN_WORKSPACE", &opts.store.workspace)
    .env("CAIRN_DB", &opts.store.db)
    .env("CAIRN_KNOWLEDGE", &opts.store.knowledge);
    if let Some(key) = opts.api_key.filter(|k| !k.is_empty()) {
        cmd.env("CAIRN_MCP_API_KEY", key);
    }
    if opts.read_only {
        cmd.arg("--read-only").env("CAIRN_READ_ONLY", "1");
    }
    if opts.allow_writes {
        cmd.arg("--allow-writes");
    }
    if opts.compact {
        cmd.arg("--compact");
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        cmd.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    }
    Ok(cmd.spawn()?.id())
}

fn ensure_running_launchd(
    opts: &StartDaemonOptions<'_>,
) -> Result<(Option<u32>, String, bool), String> {
    let label = label_for(opts.host, opts.port);
    let plist_file = plist_path_for(opts.host, opts.port);
    if is_loaded_label(&label) {
        if healthz_responds(opts.port, opts.host) {
            return Ok((
                running_pid_for_label(&label),
                mcp_url(opts.port, opts.host),
                false,
            ));
        }
        // KeepAlive respawn window: the job is loaded but not yet serving --
        // wait it out before any write/load attempt.
        if wait_for_healthz(opts.port, opts.host) {
            return Ok((
                running_pid_for_label(&label),
                mcp_url(opts.port, opts.host),
                false,
            ));
        }
        unload_for(&label, &plist_file)?;
    }
    sweep_strays(&opts.store.db, true);
    let plist = render_plist(
        &cg_bin(),
        opts.port,
        opts.host,
        Some(&opts.store.workspace.to_string_lossy()),
        Some(&opts.store.db.to_string_lossy()),
        Some(&opts.store.knowledge.to_string_lossy()),
        opts.read_only,
        opts.api_key,
        opts.allow_writes,
    )
    .with_label(label.clone())
    .with_compact(opts.compact);
    write_plist_file(&plist_file, &plist).map_err(|e| e.to_string())?;
    load_for(&plist_file)?;
    if !wait_for_healthz(opts.port, opts.host) {
        // KeepAlive would respawn a daemon that cannot serve: unload and remove plist.
        if unload_for(&label, &plist_file).is_ok() || !is_loaded_label(&label) {
            let _ = std::fs::remove_file(&plist_file);
        }
        return Err("daemon loaded but healthz not responding".to_string());
    }
    Ok((
        running_pid_for_label(&label),
        mcp_url(opts.port, opts.host),
        true,
    ))
}

fn ensure_running_daemonize(
    opts: &StartDaemonOptions<'_>,
) -> Result<(Option<u32>, String, bool), String> {
    if healthz_responds(opts.port, opts.host) {
        return Ok((
            live_pidfile_pid_for(opts.host, opts.port),
            mcp_url(opts.port, opts.host),
            false,
        ));
    }
    cycle_wedged_daemon(opts.port, opts.host, &opts.store.db);
    sweep_strays(&opts.store.db, true);
    let pid = spawn_daemonized(&cg_bin(), opts)
        .map_err(|e| format!("failed to start the daemon: {e}"))?;
    let pf = pidfile_path_for(opts.host, opts.port);
    let _ = write_pidfile_at(&pf, pid);
    if !wait_for_healthz(opts.port, opts.host) {
        let _ = terminate_pid(pid, TERM_WAIT_TIMEOUT, Some(&is_cairn_serve_cmdline));
        let _ = std::fs::remove_file(&pf);
        return Err("daemon started but healthz not responding".to_string());
    }
    Ok((Some(pid), mcp_url(opts.port, opts.host), true))
}

/// Refuse an invalid bind host or a keyless non-loopback IP bind before writing any plist.
pub fn keyless_remote_bind_refused(host: &str, port: u16, api_key: Option<&str>) -> Option<String> {
    let bind = match parse_bind_addr(host, port) {
        Ok(addr) => addr,
        Err(msg) => return Some(msg),
    };
    if api_key.is_some_and(|k| !k.is_empty()) || bind.ip().is_loopback() {
        return None;
    }
    Some(format!(
        "refusing to start a keyless daemon on non-loopback host '{host}': pass --api-key or set CAIRN_MCP_API_KEY"
    ))
}

/// Bring up the shared HTTP daemon; Ok carries (pid, mcp_url, started).
pub fn ensure_daemon_running(
    opts: &StartDaemonOptions<'_>,
) -> Result<(Option<u32>, String, bool), String> {
    if let Some(message) = keyless_remote_bind_refused(opts.host, opts.port, opts.api_key) {
        return Err(message);
    }
    let normalized_host = parse_bind_addr(opts.host, opts.port)?.ip().to_string();
    let normalized = StartDaemonOptions {
        host: &normalized_host,
        ..*opts
    };
    let _lock = lockfile_guard(
        &lockfile_path_for(normalized.host, normalized.port),
        START_LOCK_TIMEOUT,
        Duration::from_millis(50),
    )?;
    if is_macos() {
        ensure_running_launchd(&normalized)
    } else {
        ensure_running_daemonize(&normalized)
    }
}

/// DB-lock holder identities as `command(pid)` strings, sorted; empty when lsof is unavailable.
pub fn db_holder_identities(db_path: &Path) -> Vec<String> {
    let Some(output) = run_with_timeout(Command::new("lsof").arg(db_path), PROCBE_TIMEOUT) else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    let mut holders: Vec<String> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .skip(1)
        .filter_map(|line| {
            let mut cols = line.split_whitespace();
            let command = cols.next()?;
            let pid = cols.next()?;
            Some(format!("{command}({pid})"))
        })
        .collect();
    holders.sort();
    holders.dedup();
    holders
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(windows)]
    fn tasklist_output_reports_only_exact_pid_rows() {
        let stdout = "cairn.exe                  1234 Console                    1     4,096 K\r\n\
                      INFO: No tasks are running which match the specified criteria.\r\n";
        assert!(tasklist_reports_pid(stdout, 1234));
        assert!(
            !tasklist_reports_pid(stdout, 123),
            "prefix pid must not match"
        );
        assert!(!tasklist_reports_pid(stdout, 12345));
        assert!(!tasklist_reports_pid(
            "INFO: No tasks are running.\r\n",
            1234
        ));
    }

    #[test]
    fn cairn_binary_names_match_per_platform() {
        assert!(is_cairn_binary_name(std::ffi::OsStr::new("cairn")));
        assert!(!is_cairn_binary_name(std::ffi::OsStr::new("cairn-agent")));
        if cfg!(windows) {
            assert!(is_cairn_binary_name(std::ffi::OsStr::new("cairn.exe")));
        } else {
            assert!(!is_cairn_binary_name(std::ffi::OsStr::new("cairn.exe")));
        }
    }

    #[test]
    fn keyless_remote_bind_refusal_matrix() {
        let refused = keyless_remote_bind_refused("0.0.0.0", 9876, None);
        let message = refused.expect("keyless non-loopback bind must be refused");
        assert!(message.contains("non-loopback host '0.0.0.0'"), "{message}");
        assert!(
            keyless_remote_bind_refused("192.0.2.9", 9876, None).is_some(),
            "any non-loopback IP is refused keyless"
        );
        assert!(
            keyless_remote_bind_refused("::", 9876, None).is_some(),
            "unspecified IPv6 is refused keyless"
        );
        assert!(
            keyless_remote_bind_refused("0.0.0.0", 9876, Some("")).is_some(),
            "empty api key on non-loopback host must be refused"
        );
        assert!(
            keyless_remote_bind_refused("::", 9876, Some("")).is_some(),
            "empty api key on non-loopback IPv6 must be refused"
        );
        assert!(keyless_remote_bind_refused("0.0.0.0", 9876, Some("k")).is_none());
        assert!(keyless_remote_bind_refused("127.0.0.1", 9876, None).is_none());
        assert!(keyless_remote_bind_refused("::1", 9876, None).is_none());
        assert!(keyless_remote_bind_refused("[::1]", 9876, None).is_none());
        // Hostnames fail pre-flight bind validation whether keyed or keyless.
        assert!(keyless_remote_bind_refused("localhost", 9876, None).is_some());
        assert!(keyless_remote_bind_refused("localhost", 9876, Some("k")).is_some());
    }

    #[test]
    fn bind_keyed_labels_pidfiles_and_locks_separate_ports() {
        assert_eq!(label_for("127.0.0.1", 9876), "dev.cairn.mcp");
        assert_eq!(label_for("127.0.0.1", 9877), "dev.cairn.mcp.9877");
        assert_eq!(label_for("::1", 9876), "dev.cairn.mcp.1-9876");
        assert_eq!(label_for("[::1]", 9876), "dev.cairn.mcp.1-9876");
        assert_eq!(
            pidfile_path_for("127.0.0.1", 9876)
                .file_name()
                .and_then(|n| n.to_str()),
            Some("mcp-daemon.pid")
        );
        assert_eq!(
            pidfile_path_for("127.0.0.1", 9877)
                .file_name()
                .and_then(|n| n.to_str()),
            Some("mcp-daemon-9877.pid")
        );
        assert_eq!(
            lockfile_path_for("127.0.0.1", 9876)
                .file_name()
                .and_then(|n| n.to_str()),
            Some("mcp-daemon.lock")
        );
        assert_eq!(
            lockfile_path_for("127.0.0.1", 9877)
                .file_name()
                .and_then(|n| n.to_str()),
            Some("mcp-daemon-9877.lock")
        );
        assert_eq!(
            connect_lockfile_path_for("127.0.0.1", 9877)
                .file_name()
                .and_then(|n| n.to_str()),
            Some("mcp-connect-9877.lock")
        );
    }

    #[test]
    fn plist_env_and_managed_config_round_trip_key_and_flags() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("cairn-lc-cfg-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("dev.cairn.mcp.9877.plist");
        let plist = render_plist(
            "/usr/local/bin/cairn",
            9877,
            "0.0.0.0",
            Some("/ws"),
            Some("/store/.kg"),
            Some("/store/.knowledge"),
            true,
            Some("k1-secret"),
            false,
        )
        .with_label(label_for("0.0.0.0", 9877))
        .with_compact(true);
        write_plist_file(&path, &plist).expect("write plist");

        let args = plist_program_arguments(&path).expect("args");
        let env = plist_environment_variables(&path).expect("env");
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let cfg = parse_managed_config(&refs, &env);
        assert_eq!(cfg.port, Some(9877));
        assert_eq!(cfg.host.as_deref(), Some("0.0.0.0"));
        assert_eq!(cfg.api_key.as_deref(), Some("k1-secret"));
        assert!(!cfg.allow_writes);
        assert!(cfg.read_only);
        assert!(cfg.compact);
        assert_eq!(cfg.db.as_deref(), Some("/store/.kg"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn classify_launchctl_unload_distinguishes_already_unloaded_from_errors() {
        assert!(classify_launchctl_unload(Some(0), "", false).is_ok());
        assert!(classify_launchctl_unload(Some(0), "", true).is_err());
        assert!(
            classify_launchctl_unload(Some(113), "Could not find specified service", false).is_ok()
        );
        assert!(
            classify_launchctl_unload(Some(113), "Could not find specified service", true).is_err()
        );
        assert!(classify_launchctl_unload(Some(1), "Operation not permitted", false).is_err());
        assert!(classify_launchctl_unload(None, "", false).is_err());
    }

    #[test]
    fn live_pidfile_rejects_stale_and_non_cairn_pids() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("cairn-pf-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let pf = dir.join("mcp-daemon.pid");

        // Dead/unreachable PID must not report as live.
        std::fs::write(&pf, "99999999\n").expect("write dead pid");
        assert_eq!(pidfile_pid_at(&pf), Some(99_999_999));
        assert_eq!(live_pidfile_pid_at(&pf), None);

        // Current test process is alive, but its cmdline is not `cairn serve`.
        std::fs::write(&pf, format!("{}\n", std::process::id())).expect("write self pid");
        assert_eq!(pidfile_pid_at(&pf), Some(std::process::id()));
        assert_eq!(live_pidfile_pid_at(&pf), None);

        // terminate_pid returns NotSignalled for a dead/non-cairn pid.
        assert_eq!(
            terminate_pid(
                std::process::id(),
                Duration::from_millis(100),
                Some(&is_cairn_serve_cmdline)
            ),
            TerminateOutcome::NotSignalled
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn pid_alive_probes_in_process_and_rejects_non_positive_pids() {
        assert!(pid_alive(std::process::id()));
        assert!(!pid_alive(0));
        assert!(!pid_alive(u32::MAX));
    }

    #[test]
    fn write_private_file_avoids_symlink_clobber_and_concurrent_collision() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("cairn-priv-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let target = dir.join("secret.plist");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let victim = dir.join("victim.txt");
            std::fs::write(&victim, b"untouched").expect("victim");
            let predictable = dir.join(format!(".secret.plist.tmp.{}", std::process::id()));
            std::os::unix::fs::symlink(&victim, &predictable).expect("symlink");
            write_private_file(&target, b"payload").expect("write private");
            assert_eq!(
                std::fs::read(&victim).expect("read victim"),
                b"untouched",
                "predictable temp symlink must never be followed"
            );
            let mode = std::fs::metadata(&target)
                .expect("meta")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }

        let handles: Vec<_> = (0..4)
            .map(|idx| {
                let p = target.clone();
                std::thread::spawn(move || {
                    for iter in 0..8 {
                        write_private_file(&p, format!("w{idx}-{iter}").as_bytes())
                            .expect("concurrent write");
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().expect("thread join");
        }
        assert!(target.is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn managed_daemon_binds_enumerates_plists_and_pidfiles_for_home() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("cairn-binds-{}-{nanos}", std::process::id()));
        let agents = dir.join("LaunchAgents");
        let home = dir.join("cairn-home");
        let other_home = dir.join("other-home");
        std::fs::create_dir_all(&agents).expect("agents");
        std::fs::create_dir_all(&home).expect("home");
        std::fs::create_dir_all(&other_home).expect("other");

        // Default and custom plists for this home.
        let mut default_plist = render_plist(
            "/bin/cairn",
            9876,
            "127.0.0.1",
            None,
            None,
            None,
            false,
            None,
            false,
        );
        default_plist
            .environment_variables
            .push(("CAIRN_HOME".into(), home.to_string_lossy().into_owned()));
        write_plist_file(&agents.join("dev.cairn.mcp.plist"), &default_plist).expect("default");

        let mut custom_plist = render_plist(
            "/bin/cairn",
            9877,
            "127.0.0.1",
            None,
            None,
            None,
            false,
            None,
            false,
        )
        .with_label(label_for("127.0.0.1", 9877));
        custom_plist
            .environment_variables
            .push(("CAIRN_HOME".into(), home.to_string_lossy().into_owned()));
        write_plist_file(&agents.join("dev.cairn.mcp.9877.plist"), &custom_plist).expect("custom");

        // Plist belonging to another CAIRN_HOME must be excluded.
        let mut other_plist = render_plist(
            "/bin/cairn",
            9888,
            "127.0.0.1",
            None,
            None,
            None,
            false,
            None,
            false,
        )
        .with_label(label_for("127.0.0.1", 9888));
        other_plist.environment_variables.push((
            "CAIRN_HOME".into(),
            other_home.to_string_lossy().into_owned(),
        ));
        write_plist_file(&agents.join("dev.cairn.mcp.9888.plist"), &other_plist).expect("other");

        // Pidfiles for default (deduped) and a custom bind.
        std::fs::write(home.join("mcp-daemon.pid"), "99999999\n").expect("pf default");
        std::fs::write(home.join("mcp-daemon-9879.pid"), "99999999\n").expect("pf custom");
        std::fs::write(home.join("mcp-daemon-0_0_0_0-9880.pid"), "99999999\n").expect("pf remote");

        let binds = managed_daemon_binds_in(&agents, &home, &dir.join(".cairn"), true);
        assert_eq!(
            binds,
            vec![
                ("0.0.0.0".to_string(), 9880),
                ("127.0.0.1".to_string(), 9876),
                ("127.0.0.1".to_string(), 9877),
                ("127.0.0.1".to_string(), 9879),
            ]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
