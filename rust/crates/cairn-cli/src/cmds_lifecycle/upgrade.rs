//! Self-upgrade across install channels.

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use serde_json::Value;

use crate::display;
use crate::json_compat;
use crate::targz::{AtomicOpts, Mode, write_renamed_with};
use crate::ui::{self, Mark};

/// A persisted cairn file: synced before it replaces its target.
pub(super) const SYNCED: AtomicOpts = AtomicOpts {
    fsync: true,
    mode: Mode::Umask,
};

const UPGRADE_REPO_URL: &str = "https://github.com/tanlnm512/cairn";
const INSTALLER_SCRIPT_URL: &str =
    "https://raw.githubusercontent.com/tanlnm512/cairn/main/scripts/install.sh";
pub(super) const WHEEL_PACKAGE: &str = "cairn-intel";
pub(super) const INSTALL_MANIFEST: &str = ".cairn-install.json";

pub struct UpgradeArgs {
    pub check: bool,
}

/// Upgrade channel inferred from the installed files around the running binary.
pub(super) enum InstallChannel {
    Installer {
        mode: String,
        pinned: bool,
        install_dir: String,
    },
    UvTool,
    Pipx,
    Pip(PathBuf),
    Cargo,
    Unknown,
}

impl InstallChannel {
    pub(super) fn name(&self) -> &'static str {
        match self {
            InstallChannel::Installer { .. } => "installer",
            InstallChannel::UvTool => "uv",
            InstallChannel::Pipx => "pipx",
            InstallChannel::Pip(_) => "pip",
            InstallChannel::Cargo => "cargo",
            InstallChannel::Unknown => "unknown",
        }
    }
}

pub fn run_upgrade(args: UpgradeArgs) -> ExitCode {
    let current = env!("CARGO_PKG_VERSION");
    let Some(latest) = latest_release() else {
        if args.check {
            say(&format!(
                "cairn {current} (could not reach GitHub Releases)"
            ));
        } else {
            ui::warning("cannot reach GitHub Releases; no upgrade check.");
        }
        return ExitCode::FAILURE;
    };
    if args.check {
        say(&format!("cairn {current} (latest: {latest})"));
        return ExitCode::SUCCESS;
    }
    if is_up_to_date(current, &latest) {
        report(Mark::Ok, &format!("cairn {current} (already up to date)"));
        return ExitCode::SUCCESS;
    }
    if !is_plain_version(&latest) {
        ui::warning(&format!(
            "unexpected version from GitHub ({latest}); not upgrading"
        ));
        return ExitCode::FAILURE;
    }
    let exe = match std::env::current_exe() {
        Ok(exe) => exe,
        Err(_) => return upgrade_manual_hint(),
    };
    let resolved = std::fs::canonicalize(&exe).unwrap_or(exe);
    let channel = detect_channel_at(&resolved, &cargo_home());
    upgrade_for_channel(current, &latest, &resolved, &channel)
}

/// Dispatch an upgrade for `channel`, printing manual instructions when unknown.
pub(super) fn upgrade_for_channel(
    current: &str,
    latest: &str,
    resolved: &Path,
    channel: &InstallChannel,
) -> ExitCode {
    if matches!(channel, InstallChannel::Unknown) {
        return upgrade_manual_hint();
    }
    if let InstallChannel::Installer { mode, pinned, .. } = channel {
        if mode == "source" {
            ui::hint("local checkout install; upgrade there: ./scripts/install.sh --source");
            return ExitCode::FAILURE;
        }
        if *pinned {
            ui::hint(&format!(
                "pinned with --version; move it with scripts/install.sh --version {latest}"
            ));
            return ExitCode::FAILURE;
        }
    }
    say(&format!(
        "Upgrading cairn {current} -> {latest} via {} ({})",
        channel.name(),
        ui::whole(resolved.display())
    ));
    if !run_channel_upgrade(channel, latest) {
        return ExitCode::FAILURE;
    }
    report(Mark::Ok, &format!("Upgraded cairn -> {latest}"));
    daemon_restart_hint();
    let workspace = crate::store_paths::resolve_workspace(None);
    let refresh = crate::agent_install::refresh_hint(&workspace, latest);
    if let Some((note, commands)) = refresh.split_first() {
        ui::hint(note);
        for command in commands {
            eprintln!("{command}");
        }
    }
    ExitCode::SUCCESS
}

fn say(text: &str) {
    for line in ui::wrap(text, 0, display::layout_width()) {
        println!("{line}");
    }
}

fn report(mark: Mark, text: &str) {
    for line in ui::status(mark, text, display::layout_width()) {
        println!("{line}");
    }
}

/// Classify the install channel from the installed files around EXE.
pub(super) fn detect_channel_at(exe: &Path, cargo_home: &Path) -> InstallChannel {
    let exe = std::fs::canonicalize(exe).unwrap_or_else(|_| exe.to_path_buf());
    if let Some(dir) = exe.parent()
        && let Ok(body) = std::fs::read_to_string(dir.join(INSTALL_MANIFEST))
        && let Ok(manifest) = serde_json::from_str::<Value>(&body)
    {
        return InstallChannel::Installer {
            mode: manifest["mode"].as_str().unwrap_or("release").into(),
            pinned: manifest["pinned"].as_bool().unwrap_or(false),
            install_dir: manifest["install_dir"].as_str().unwrap_or_default().into(),
        };
    }
    if let Some(venv) = exe
        .ancestors()
        .skip(1)
        .find(|p| p.join("pyvenv.cfg").is_file())
    {
        if venv.join("uv-receipt.json").is_file() {
            return InstallChannel::UvTool;
        }
        if venv.join("pipx_metadata.json").is_file() {
            return InstallChannel::Pipx;
        }
        return InstallChannel::Pip(venv_python(venv));
    }
    let cargo_bin = cargo_home.join("bin");
    let cargo_bin = std::fs::canonicalize(&cargo_bin).unwrap_or(cargo_bin);
    if exe.parent() == Some(cargo_bin.as_path()) && cargo_has_cairn_cli(cargo_home) {
        return InstallChannel::Cargo;
    }
    InstallChannel::Unknown
}

/// The interpreter owning a venv install: one beside the venv bin dir, else PATH python3.
fn venv_python(venv: &Path) -> PathBuf {
    let (bin, names): (&str, &[&str]) = if cfg!(windows) {
        ("Scripts", &["python.exe", "python3.exe"])
    } else {
        ("bin", &["python3", "python"])
    };
    names
        .iter()
        .map(|name| venv.join(bin).join(name))
        .find(|candidate| candidate.is_file())
        .unwrap_or_else(|| PathBuf::from("python3"))
}

/// Cargo root for this install: $CARGO_HOME, else ~/.cargo.
fn cargo_home() -> PathBuf {
    if let Ok(home) = std::env::var("CARGO_HOME") {
        return PathBuf::from(home);
    }
    std::env::var("HOME")
        .map(|home| PathBuf::from(home).join(".cargo"))
        .unwrap_or_else(|_| PathBuf::from(".cargo"))
}

/// Whether the cargo install record lists cairn-cli.
fn cargo_has_cairn_cli(cargo_home: &Path) -> bool {
    [".crates.toml", ".crates2.json"].iter().any(|name| {
        std::fs::read_to_string(cargo_home.join(name))
            .map(|body| body.contains("cairn-cli"))
            .unwrap_or(false)
    })
}

/// Whether `cargo binstall` is installed (upgrades from release binaries instead of source).
fn cargo_binstall_available() -> bool {
    // binstall's --version takes a version requirement; -V reports its own.
    Command::new("cargo")
        .args(["binstall", "-V"])
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

/// Run the channel's upgrade command; returns whether it succeeded.
fn run_channel_upgrade(channel: &InstallChannel, latest: &str) -> bool {
    let argv: Vec<String> = match channel {
        InstallChannel::Installer { install_dir, .. } => {
            return upgrade_via_installer(latest, install_dir);
        }
        InstallChannel::UvTool => vec![
            "uv".into(),
            "tool".into(),
            "upgrade".into(),
            WHEEL_PACKAGE.into(),
        ],
        InstallChannel::Pipx => vec!["pipx".into(), "upgrade".into(), WHEEL_PACKAGE.into()],
        InstallChannel::Pip(python) => vec![
            python.to_string_lossy().into_owned(),
            "-m".into(),
            "pip".into(),
            "install".into(),
            "--upgrade".into(),
            WHEEL_PACKAGE.into(),
        ],
        InstallChannel::Cargo => {
            if cargo_binstall_available() {
                vec![
                    "cargo".into(),
                    "binstall".into(),
                    "--git".into(),
                    UPGRADE_REPO_URL.into(),
                    "cairn-cli".into(),
                    "--force".into(),
                    "--no-confirm".into(),
                    "--version".into(),
                    latest.into(),
                ]
            } else {
                vec![
                    "cargo".into(),
                    "install".into(),
                    "--git".into(),
                    UPGRADE_REPO_URL.into(),
                    "cairn-cli".into(),
                    "--version".into(),
                    latest.into(),
                    "--locked".into(),
                    "--force".into(),
                ]
            }
        }
        InstallChannel::Unknown => return false,
    };
    exec_upgrade(argv)
}

/// Re-run the standalone installer to LATEST into the recorded dir and clear pin state.
fn upgrade_via_installer(latest: &str, install_dir: &str) -> bool {
    let Ok(workdir) = create_unique_temp_dir("cairn-upgrade") else {
        ui::error("no temp directory for the installer script");
        return false;
    };
    let script = workdir.join("install.sh");
    let ok = if !fetch_file(INSTALLER_SCRIPT_URL, &script) {
        ui::error(&format!(
            "installer download failed: {INSTALLER_SCRIPT_URL}"
        ));
        false
    } else {
        let ran = Command::new("sh")
            .arg(&script)
            .args(["--version", latest, "--install-dir", install_dir])
            .status()
            .map(|status| status.success())
            .unwrap_or(false);
        if ran
            && !install_dir.is_empty()
            && let Err(e) = unpin_install_manifest(Path::new(install_dir))
        {
            ui::warning(&format!(
                "upgraded, but the install manifest is still pinned: {e}"
            ));
        }
        ran
    };
    let _ = std::fs::remove_dir_all(&workdir);
    ok
}

/// Create a fresh temp directory exclusively using a unique name.
pub(super) fn create_unique_temp_dir(prefix: &str) -> std::io::Result<PathBuf> {
    let base = std::env::temp_dir();
    let pid = std::process::id();
    for attempt in 0..32u32 {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let candidate = base.join(format!("{prefix}-{pid}-{nanos}-{attempt}"));
        match std::fs::create_dir(&candidate) {
            Ok(()) => return Ok(candidate),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "could not allocate a unique temporary directory",
    ))
}

/// Set `pinned: false` in the installer manifest so future upgrades remain allowed.
pub(super) fn unpin_install_manifest(install_dir: &Path) -> std::io::Result<()> {
    let manifest_path = install_dir.join(INSTALL_MANIFEST);
    let body = std::fs::read_to_string(&manifest_path)?;
    let mut manifest: Value = serde_json::from_str(&body).map_err(std::io::Error::other)?;
    if let Some(obj) = manifest.as_object_mut() {
        obj.insert("pinned".to_string(), Value::Bool(false));
    }
    let body = format!("{}\n", json_compat::dumps(&manifest));
    write_renamed_with(&manifest_path, body.as_bytes(), &SYNCED)
}

/// Download a URL via curl, falling back to wget; the binary ships no TLS stack.
fn fetch_file(url: &str, out: &Path) -> bool {
    let out = out.to_string_lossy().into_owned();
    let mut cmd = Command::new("curl");
    cmd.args(["-fsSL", url, "-o", &out]);
    if cmd.status().map(|status| status.success()).unwrap_or(false) {
        return true;
    }
    Command::new("wget")
        .args(["-qO", &out, url])
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

/// Run the upgrade argv with streamed output, surfacing failures.
fn exec_upgrade(argv: Vec<String>) -> bool {
    println!("Running: {}", argv.join(" "));
    match Command::new(&argv[0]).args(&argv[1..]).status() {
        Ok(status) if status.success() => true,
        Ok(status) => {
            let code = status
                .code()
                .map_or_else(|| "signal".to_string(), |code| code.to_string());
            ui::error(&format!("{} failed ({code})", argv[0]));
            false
        }
        Err(e) => {
            ui::error(&format!("cannot run {}: {e}", argv[0]));
            false
        }
    }
}

/// Latest released version from the GitHub Releases API; the probe rides curl.
fn latest_release() -> Option<String> {
    let output = Command::new("curl")
        .args([
            "-fsSL",
            "--max-time",
            "5",
            "-H",
            "Accept: application/vnd.github+json",
            "https://api.github.com/repos/tanlnm512/cairn/releases/latest",
        ])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let body: Value = serde_json::from_slice(&output.stdout).ok()?;
    let tag = body["tag_name"].as_str()?.trim().trim_start_matches('v');
    (!tag.is_empty()).then(|| tag.to_string())
}

/// Whether a version string is plain dotted digits (guards argv into package managers).
fn is_plain_version(version: &str) -> bool {
    !version.is_empty() && version.chars().all(|c| c.is_ascii_digit() || c == '.')
}

pub(super) fn is_up_to_date(current: &str, latest: &str) -> bool {
    let parse = |v: &str| -> Vec<u64> {
        v.trim_start_matches('v')
            .split('.')
            .map(|part| part.split(['-', '+']).next().unwrap_or(""))
            .map(|part| part.parse::<u64>().unwrap_or(0))
            .collect()
    };
    let (mut current, mut latest) = (parse(current), parse(latest));
    let width = current.len().max(latest.len());
    current.resize(width, 0);
    latest.resize(width, 0);
    current >= latest
}

/// True when any managed daemon process is live (launchd PID or verified pidfile process).
pub(super) fn daemon_is_live() -> bool {
    cairn_daemon::lifecycle::any_managed_daemon_live()
}

/// Hint when the shared daemon still serves the pre-upgrade binary.
fn daemon_restart_hint() {
    if daemon_is_live() {
        ui::hint("daemon is still running the old binary; restart it: cairn serve restart");
    }
}

/// Per-channel manual upgrade commands shown when the install channel is unknown.
pub(super) fn upgrade_manual_hint_lines() -> Vec<String> {
    vec![
        "Cannot detect how this cairn was installed; upgrade with one of:".to_string(),
        format!(
            "  uv tool upgrade {WHEEL_PACKAGE} | pipx upgrade {WHEEL_PACKAGE} | \
             pip install --upgrade {WHEEL_PACKAGE}"
        ),
        format!("  curl -LsSf {INSTALLER_SCRIPT_URL} | sh"),
        format!(
            "  cargo binstall --git {UPGRADE_REPO_URL} cairn-cli | \
             cargo install --git {UPGRADE_REPO_URL} cairn-cli"
        ),
    ]
}

/// No recognized install channel; print the manual per-channel upgrade commands.
fn upgrade_manual_hint() -> ExitCode {
    let lines = upgrade_manual_hint_lines();
    ui::warning(&lines[0]);
    for line in &lines[1..] {
        eprintln!("{line}");
    }
    ExitCode::FAILURE
}
