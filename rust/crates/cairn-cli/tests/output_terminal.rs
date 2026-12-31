//! What `cairn` draws in a terminal.
#![cfg(unix)]

mod common;

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, Read as _, Write as _};
use std::os::fd::{AsRawFd as _, FromRawFd as _};
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use regex::Regex;

use crate::common::{DocFixture, binary_command};

const CLIENTS: [&str; 4] = ["claude", "droid", "agy", "opencode"];
const DOWN: &str = "\x1b[B";
const ESCAPE: &str = "\x1b";
const ENTER: &str = "\r";
const CURSOR_QUERY: &str = "\x1b[6n";
const CLEAR_BELOW: &str = "\x1b[J";

/// A temporary HOME and workspace, and a PATH of stand-in client programs.
struct Setup {
    home: PathBuf,
    bin: PathBuf,
    root: DocFixture,
}

impl Setup {
    fn new(tag: &str) -> Setup {
        let root = DocFixture::new(tag);
        let setup = Setup {
            home: root.home.join("home"),
            bin: root.home.join("bin"),
            root,
        };
        std::fs::create_dir_all(&setup.home).expect("home");
        std::fs::create_dir_all(&setup.bin).expect("bin");
        for client in CLIENTS {
            let stand_in = setup.bin.join(client);
            std::fs::write(&stand_in, "#!/bin/sh\n").expect("stand-in");
            std::fs::set_permissions(&stand_in, std::fs::Permissions::from_mode(0o755))
                .expect("executable");
        }
        setup
    }

    fn command(&self, args: &[&str]) -> Command {
        let program = std::env::var_os("CAIRN_OUTPUT_BIN")
            .map_or_else(|| env!("CARGO_BIN_EXE_cairn").into(), PathBuf::from);
        let env = [("TERM", "xterm-256color")];
        let mut command = binary_command(&program, &self.home, Some(&self.root.ws), &env, args);
        command.env("PATH", &self.bin);
        for setting in [
            "COLUMNS",
            "NO_COLOR",
            "CLICOLOR",
            "CLICOLOR_FORCE",
            "XDG_CONFIG_HOME",
        ] {
            command.env_remove(setting);
        }
        command
    }

    fn files(&self) -> BTreeMap<PathBuf, Vec<u8>> {
        let mut files = BTreeMap::new();
        collect(&self.root.home, &mut files);
        files
    }
}

fn collect(dir: &Path, files: &mut BTreeMap<PathBuf, Vec<u8>>) {
    for entry in std::fs::read_dir(dir).expect("read dir") {
        let path = entry.expect("entry").path();
        if path.is_dir() {
            files.insert(path.clone(), Vec::new());
            collect(&path, files);
        } else {
            let bytes = std::fs::read(&path).expect("read file");
            files.insert(path, bytes);
        }
    }
}

/// A program on a pseudo-terminal that is its controlling terminal.
struct Terminal {
    master: File,
    child: Child,
    output: Vec<u8>,
    answered: usize,
    deadline: Instant,
}

impl Terminal {
    fn spawn(mut command: Command, columns: u16) -> Terminal {
        let (master, slave) = open_pty(columns);
        command
            .stdin(Stdio::from(slave.try_clone().expect("stdin")))
            .stdout(Stdio::from(slave.try_clone().expect("stdout")))
            .stderr(Stdio::from(slave));
        // SAFETY: only async-signal-safe calls between fork and exec.
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() < 0 || libc::ioctl(0, libc::TIOCSCTTY as _, 0) < 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let child = command.spawn().expect("spawn cairn");
        Terminal {
            master,
            child,
            output: Vec::new(),
            answered: 0,
            deadline: Instant::now() + Duration::from_secs(60),
        }
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.output).into_owned()
    }

    /// Read what has arrived and answer cursor position requests; false at the end of the output.
    fn read(&mut self) -> bool {
        assert!(Instant::now() < self.deadline, "stuck: {:?}", self.text());
        let mut ready = libc::pollfd {
            fd: self.master.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one initialized pollfd.
        if unsafe { libc::poll(&mut ready, 1, 100) } <= 0 {
            return true;
        }
        let mut buffer = [0; 4096];
        match self.master.read(&mut buffer) {
            Ok(0) | Err(_) => return false,
            Ok(read) => self.output.extend_from_slice(&buffer[..read]),
        }
        while self.text().matches(CURSOR_QUERY).count() > self.answered {
            self.send("\x1b[1;1R");
            self.answered += 1;
        }
        true
    }

    fn send(&mut self, keys: &str) {
        self.master.write_all(keys.as_bytes()).expect("send keys");
    }

    /// Wait for the picker's frame number `count`, drawn whole, and give it.
    fn frame(&mut self, count: usize) -> Vec<String> {
        loop {
            let frames = frames(&self.text());
            if let Some(frame) = frames.get(count - 1)
                && frame.last().is_some_and(|line| line.contains("esc abort"))
            {
                return frame.clone();
            }
            assert!(self.read(), "ended early: {:?}", self.text());
        }
    }

    /// Everything written until the program ends, and its exit code.
    fn finish(mut self) -> (String, Option<i32>) {
        while self.read() {}
        let status = self.child.wait().expect("wait for cairn");
        (self.text(), status.code())
    }
}

fn open_pty(columns: u16) -> (File, File) {
    let (mut master, mut slave) = (0, 0);
    let mut size = libc::winsize {
        ws_row: 40,
        ws_col: columns,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    // SAFETY: openpty fills the two descriptors, which the files then own.
    unsafe {
        let opened = libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &raw mut size,
        );
        assert_eq!(opened, 0, "openpty: {}", io::Error::last_os_error());
        libc::fcntl(master, libc::F_SETFD, libc::FD_CLOEXEC);
        libc::fcntl(slave, libc::F_SETFD, libc::FD_CLOEXEC);
        (File::from_raw_fd(master), File::from_raw_fd(slave))
    }
}

fn without_codes(text: &str) -> String {
    let codes = Regex::new("\x1b\\[[0-9;?]*[A-Za-z]").expect("pattern");
    codes.replace_all(text, "").replace('\r', "")
}

/// The lines of each drawing of a picker, colour codes kept.
fn frames(output: &str) -> Vec<Vec<String>> {
    let movement = Regex::new("\x1b\\[[0-9;?]*[A-Za-ln-z]").expect("pattern");
    output
        .split(CLEAR_BELOW)
        .skip(1)
        .map(|drawn| {
            let end = movement
                .find(drawn)
                .map_or(drawn.len(), |found| found.start());
            &drawn[..end]
        })
        .filter(|drawn| !drawn.is_empty())
        .map(|drawn| drawn.split("\r\n").map(str::to_string).collect())
        .collect()
}

#[test]
fn help_in_a_narrow_terminal_is_wrapped_once() {
    let setup = Setup::new("terminal-help");
    let piped = setup
        .command(&["--help"])
        .env("COLUMNS", "100")
        .output()
        .expect("spawn cairn");
    let piped = String::from_utf8(piped.stdout).expect("utf8 help");

    let mut command = setup.command(&["--help"]);
    command.env("COLUMNS", "100");
    let (drawn, code) = Terminal::spawn(command, 70).finish();
    let drawn = without_codes(&drawn);

    assert_eq!(code, Some(0), "{drawn}");
    assert_eq!(
        drawn, piped,
        "the width of COLUMNS alone decides the breaks"
    );
    assert!(
        drawn.lines().any(|line| line.chars().count() > 70),
        "{drawn}"
    );
}

const GREEN_MARKS: [&str; 2] = ["\x1b[1;32m●\x1b[0m", "\x1b[1;32m◉\x1b[0m"];

/// The plain lines of a frame, its colours checked: heading bold, marked rows green, keys dim.
fn check_frame(frame: &[String], columns: u16) -> Vec<String> {
    let [heading, rows @ .., keys] = frame else {
        panic!("short frame: {frame:?}");
    };
    assert!(
        heading.starts_with("\x1b[1m") && heading.ends_with("\x1b[0m"),
        "{heading:?}"
    );
    assert!(
        keys.starts_with("\x1b[2m") && keys.ends_with("\x1b[0m"),
        "{keys:?}"
    );
    for row in rows {
        let mut unmarked = row.clone();
        for mark in GREEN_MARKS {
            unmarked = unmarked.replace(mark, "");
        }
        assert!(
            !unmarked.contains('\x1b'),
            "only a mark has colour: {row:?}"
        );
        assert!(!unmarked.contains(['●', '◉', '…']), "{row:?}");
    }
    let lines: Vec<String> = frame.iter().map(|line| without_codes(line)).collect();
    for line in &lines {
        assert!(line.chars().count() < usize::from(columns), "{line:?}");
    }
    lines
}

/// The row a client must show: its description only when the whole row fits.
fn client_row(number: usize, pointer: char, mark: char, name: &str, columns: u16) -> String {
    let row = format!(" {pointer} {mark} {number}. {name}");
    let reason = if name == "cursor" {
        "Cursor.app in /Applications".to_string()
    } else {
        format!("{name} CLI on PATH")
    };
    let described = format!("{row}  — {reason} · cairn: not installed");
    if described.chars().count() < usize::from(columns) {
        described
    } else {
        row
    }
}

/// The client names of the rows; a Cursor app of this machine adds one.
fn row_names(rows: &[String]) -> Vec<String> {
    let names: Vec<String> = rows
        .iter()
        .map(|row| {
            let after_number = row.split_once(". ").expect("numbered row").1;
            after_number.split("  — ").next().unwrap_or("").to_string()
        })
        .collect();
    let stand_ins: Vec<&String> = names.iter().filter(|name| *name != "cursor").collect();
    assert_eq!(stand_ins, CLIENTS, "every name whole");
    names
}

#[test]
fn picker_keeps_names_and_leaves_without_writing() {
    let setup = Setup::new("terminal-picker");
    let before = setup.files();

    for columns in [100, 60] {
        let mut terminal = Terminal::spawn(setup.command(&["install-agents"]), columns);
        let first = check_frame(&terminal.frame(1), columns);
        let names = row_names(&first[1..first.len() - 1]);
        let rows = |pointed: usize, unmarked: Option<usize>| -> Vec<String> {
            let mut lines = vec!["Select clients to install cairn for:".to_string()];
            for (at, name) in names.iter().enumerate() {
                let pointer = if at == pointed { '❯' } else { ' ' };
                let mark = if unmarked == Some(at) { '○' } else { '●' };
                lines.push(client_row(at + 1, pointer, mark, name, columns));
            }
            lines.push("↑↓ move · space toggle · a all · enter ok · esc abort".to_string());
            lines
        };
        assert_eq!(first, rows(0, None));
        if columns == 60 {
            assert!(
                first.iter().any(|line| line.ends_with("opencode")),
                "{first:?}"
            );
            assert!(first[1].contains("claude CLI on PATH"), "{first:?}");
        }

        terminal.send(DOWN);
        assert_eq!(check_frame(&terminal.frame(2), columns), rows(1, None));
        terminal.send(" ");
        assert_eq!(check_frame(&terminal.frame(3), columns), rows(1, Some(1)));
        terminal.send(ESCAPE);
        let (output, code) = terminal.finish();
        assert!(without_codes(&output).contains("Aborted."), "{output:?}");
        assert_eq!(code, Some(0));

        let mut terminal = Terminal::spawn(setup.command(&["install-agents"]), columns);
        terminal.frame(1);
        terminal.send(ENTER);
        let scopes = check_frame(&terminal.frame(2), columns);
        let workspace = " ❯ ◉ 1. workspace";
        let global = "   ◯ 2. global";
        let described = [
            format!(
                "{workspace}  — write to ./.agents/, ./.claude/, ./.cursor/ etc. (per-project)"
            ),
            format!(
                "{global}  — write to ~/.agents/, ~/.claude/, ~/.cursor/ etc. (all projects inherit)"
            ),
        ];
        let expected = if columns == 100 {
            described
        } else {
            [workspace.to_string(), global.to_string()]
        };
        assert_eq!(scopes[0], "Select config scope:");
        assert_eq!(scopes[1..3], expected);
        assert_eq!(scopes[3..], ["↑↓ move · enter ok · esc abort"]);
        terminal.send(ESCAPE);
        let (output, code) = terminal.finish();
        let output = without_codes(&output);
        assert!(output.contains("Selected: claude, "), "{output:?}");
        assert!(output.contains("Aborted."), "{output:?}");
        assert_eq!(code, Some(0));
    }

    assert_eq!(setup.files(), before, "an aborted run writes nothing");
}
