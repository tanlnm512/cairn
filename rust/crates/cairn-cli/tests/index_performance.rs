//! Index time and index file size stay within the agreed limits of earlier versions.

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use common::{Fixture, cairn_command};
use rusqlite::Connection;

/// The last version without `cairn index`.
const BEFORE_INDEX_COMMAND: &str = "3822d162893103ee5e1057b3c853333a96085a65";
const BEFORE_INDEX_COMMAND_FILES: i64 = 368;
/// The last version that stores code vectors.
const WITH_CODE_VECTORS: &str = "426c61108cb445779646e0a32182eff5d6d85a14";
const WITH_CODE_VECTORS_FILES: i64 = 451;
const REPOSITORY_LIMIT: f64 = 1.2;
const INDEX_FILE_LIMIT_BYTES: u64 = 46_000_000;

const MODULES: usize = 500;
const FILES_PER_MODULE: usize = 3;
const CALLS_THROUGH_INTERFACE_PER_MODULE: usize = 2;
const ROUTES_PER_MODULE: usize = 2;
const GENERATED_LIMIT: f64 = 1.5;

const MEASURED_RUNS: usize = 5;

struct Workload {
    name: &'static str,
    workspace: PathBuf,
    limit: f64,
    files: i64,
    /// Routes and inferred links the new version has to store; None leaves them unchecked.
    routes_and_inferred: Option<(i64, i64)>,
}

/// One command of one version, measured on one workload.
struct Series<'a> {
    label: String,
    binary: &'a Path,
    command: &'a str,
    db: PathBuf,
    seconds: Vec<f64>,
    failures: usize,
    stored: Stored,
}

#[derive(Default)]
struct Stored {
    parse_errors: i64,
    files: i64,
    symbols: i64,
    links: i64,
    routes: i64,
    inferred: i64,
    code_vectors: i64,
}

impl Stored {
    fn read(db: &Path) -> Stored {
        let conn = Connection::open(db).expect("open store");
        let count = |table: &str| {
            let known: bool = conn
                .query_row(
                    "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE name = ?1)",
                    [table],
                    |row| row.get(0),
                )
                .expect("table lookup");
            if !known {
                return 0;
            }
            conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                row.get(0)
            })
            .expect("count")
        };
        Stored {
            parse_errors: count("parse_errors"),
            files: count("files"),
            symbols: count("symbols"),
            links: count("edges"),
            routes: count("routes"),
            inferred: count("inferred_links"),
            code_vectors: count("embeddings"),
        }
    }
}

impl Series<'_> {
    /// Runs the command once and returns its wall time in seconds.
    fn run(&mut self, home: &Path, workload: &Workload) -> f64 {
        let args = [
            self.command,
            "--workspace",
            workload.workspace.to_str().expect("utf8"),
            "--db",
            self.db.to_str().expect("utf8"),
        ];
        let mut command = version_command(home, self.binary, &args);
        let started = Instant::now();
        let output = command.output().expect("run cairn");
        let seconds = started.elapsed().as_secs_f64();
        if !output.status.success() {
            self.failures += 1;
            eprintln!(
                "{}: {}",
                self.label,
                String::from_utf8_lossy(&output.stderr)
            );
            return seconds;
        }
        self.stored = Stored::read(&self.db);
        if self.stored.files != workload.files || self.stored.parse_errors != 0 {
            self.failures += 1;
        }
        seconds
    }

    fn median(&self) -> f64 {
        let mut sorted = self.seconds.clone();
        sorted.sort_by(f64::total_cmp);
        sorted[sorted.len() / 2]
    }

    fn spread(&self) -> f64 {
        let slowest = self.seconds.iter().copied().fold(f64::MIN, f64::max);
        let fastest = self.seconds.iter().copied().fold(f64::MAX, f64::min);
        slowest - fastest
    }
}

/// A cairn command of the given version, in the pinned test environment.
fn version_command(home: &Path, binary: &Path, args: &[&str]) -> Command {
    let env: [(&str, &str); 0] = [];
    let pinned = cairn_command(home, Some(home), &env, args);
    let mut command = Command::new(binary);
    command.args(pinned.get_args());
    if let Some(folder) = pinned.get_current_dir() {
        command.current_dir(folder);
    }
    for (key, value) in pinned.get_envs() {
        match value {
            Some(value) => command.env(key, value),
            None => command.env_remove(key),
        };
    }
    command
}

fn succeed(command: &mut Command) {
    let status = command.status().expect("start command");
    assert!(status.success(), "{command:?}: {status}");
}

/// A clone of this repository with `commit` checked out.
fn clone_at(target: &Path, commit: &str) {
    let repository = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let git = || {
        let mut git = Command::new("git");
        git.env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null");
        git
    };
    succeed(
        git()
            .args(["clone", "--quiet", "--no-checkout"])
            .args([&repository, target]),
    );
    succeed(
        git()
            .arg("-C")
            .arg(target)
            .args(["checkout", "--quiet", "--detach", commit]),
    );
}

/// The release binary of `commit`, built from its checkout `source` once and then kept.
fn baseline_binary(source: &Path, commit: &str) -> PathBuf {
    const PROFILE: &str = "baseline";
    let kept = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("cairn-{commit}{}", std::env::consts::EXE_SUFFIX));
    if kept.is_file() {
        return kept;
    }
    let target_dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .parent()
        .expect("target directory");
    // A profile of its own, because "release" would replace the binary under test.
    succeed(
        Command::new(env!("CARGO"))
            .args(["build", "--quiet", "--locked", "--package", "cairn-cli"])
            .args(["--config", &format!("profile.{PROFILE}.inherits='release'")])
            .args(["--profile", PROFILE])
            .arg("--target-dir")
            .arg(target_dir)
            .current_dir(source),
    );
    let output = target_dir.join(PROFILE);
    std::fs::rename(
        output.join(format!("cairn{}", std::env::consts::EXE_SUFFIX)),
        &kept,
    )
    .expect("keep the Baseline binary");
    std::fs::remove_dir_all(output).expect("remove the Baseline build output");
    kept
}

/// NestJS modules of a controller, a service, and an interface with its implementation.
fn generate_nest_project(root: &Path) {
    std::fs::create_dir_all(root.join(".git")).expect("repo marker");
    for number in 0..MODULES {
        let folder = root.join(format!("src/module{number}"));
        std::fs::create_dir_all(&folder).expect("module folder");
        let sources: [(&str, String); FILES_PER_MODULE] = [
            ("controller", controller(number)),
            ("service", service(number)),
            ("repo", repo(number)),
        ];
        for (kind, source) in sources {
            std::fs::write(folder.join(format!("module{number}.{kind}.ts")), source)
                .expect("source");
        }
    }
}

fn controller(n: usize) -> String {
    format!(
        r#"import {{ Body, Controller, Get, Param, Post }} from "@nestjs/common";
import {{ Module{n}Service }} from "./module{n}.service";
import {{ Module{n}Record }} from "./module{n}.repo";

@Controller("module{n}")
export class Module{n}Controller {{
  constructor(private readonly service: Module{n}Service) {{}}

  @Get(":id")
  async findOne(@Param("id") id: string): Promise<Module{n}Record> {{
    return this.service.findOne(id);
  }}

  @Post()
  async create(@Body() body: Module{n}Record): Promise<string> {{
    return this.service.create(body);
  }}
}}
"#
    )
}

fn service(n: usize) -> String {
    format!(
        r#"import {{ Inject, Injectable, NotFoundException }} from "@nestjs/common";
import {{ Module{n}Record, Module{n}Repo }} from "./module{n}.repo";

@Injectable()
export class Module{n}Service {{
  constructor(@Inject("Module{n}Repo") private readonly repo: Module{n}Repo) {{}}

  async findOne(id: string): Promise<Module{n}Record> {{
    const record = await this.repo.findOne(id);
    if (!record) {{
      throw new NotFoundException(id);
    }}
    return record;
  }}

  async create(record: Module{n}Record): Promise<string> {{
    this.validate(record);
    await this.repo.save(record);
    return record.id;
  }}

  private validate(record: Module{n}Record): void {{
    if (record.name.trim().length === 0) {{
      throw new Error("name is empty");
    }}
  }}
}}
"#
    )
}

fn repo(n: usize) -> String {
    format!(
        r#"import {{ Injectable }} from "@nestjs/common";

export interface Module{n}Record {{
  id: string;
  name: string;
}}

export interface Module{n}Repo {{
  findOne(id: string): Promise<Module{n}Record | undefined>;
  save(record: Module{n}Record): Promise<void>;
}}

@Injectable()
export class InMemoryModule{n}Repo implements Module{n}Repo {{
  private readonly records = new Map<string, Module{n}Record>();

  async findOne(id: string): Promise<Module{n}Record | undefined> {{
    return this.records.get(id);
  }}

  async save(record: Module{n}Record): Promise<void> {{
    this.records.set(record.id, record);
  }}
}}
"#
    )
}

/// Measures each (name, binary, command) on one workload against the first one, prints the figures
/// and returns every broken condition.
fn measure(home: &Path, workload: &Workload, commands: &[(&str, &Path, &str)]) -> Vec<String> {
    let mut series: Vec<Series> = commands
        .iter()
        .map(|&(name, binary, command)| Series {
            label: format!("{} | {name}", workload.name),
            binary,
            command,
            db: home.join(format!("{}-{name}.kg", workload.name).replace(' ', "-")),
            seconds: Vec::new(),
            failures: 0,
            stored: Stored::default(),
        })
        .collect();
    for one in &mut series {
        one.run(home, workload);
    }
    // The commands take turns, so a slow phase of the machine reaches all of them.
    for _ in 0..MEASURED_RUNS {
        for one in &mut series {
            let seconds = one.run(home, workload);
            one.seconds.push(seconds);
        }
    }

    let baseline_median = series[0].median();
    let headroom = (workload.limit - 1.0) * baseline_median;
    let mut broken = Vec::new();
    for one in &series {
        let (median, spread) = (one.median(), one.spread());
        println!(
            "{}: median {median:.3} s ({:.2} of baseline, limit {}), spread {spread:.3} s, runs {:.3?}",
            one.label,
            median / baseline_median,
            workload.limit,
            one.seconds
        );
        let stored = &one.stored;
        println!(
            "    {} failed runs, {} parse errors, {} files, {} symbols, {} links, {} routes, {} inferred",
            one.failures,
            stored.parse_errors,
            stored.files,
            stored.symbols,
            stored.links,
            stored.routes,
            stored.inferred
        );
        if one.failures > 0 {
            broken.push(format!(
                "{}: {} runs failed, had parse errors or did not read {} files",
                one.label, one.failures, workload.files
            ));
        }
        if spread > headroom {
            broken.push(format!(
                "{}: spread {spread:.3} s is wider than the headroom of {headroom:.3} s",
                one.label
            ));
        }
    }
    for one in &series[1..] {
        if one.median() > workload.limit * baseline_median {
            broken.push(format!(
                "{}: over {} times baseline",
                one.label, workload.limit
            ));
        }
        let found = (one.stored.routes, one.stored.inferred);
        if workload
            .routes_and_inferred
            .is_some_and(|expected| expected != found)
        {
            broken.push(format!(
                "{}: {found:?} routes and inferred links",
                one.label
            ));
        }
    }
    broken
}

/// Held by every test here, so that no other one's work is inside a measured time.
fn quiet_machine() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(PoisonError::into_inner)
}

fn require_release() {
    if cfg!(debug_assertions) {
        panic!("run with --release: the limits compare release builds");
    }
}

#[test]
#[ignore = "builds the Baseline version and measures wall time on a quiet machine"]
fn build_and_index_stay_within_baseline_limits() {
    require_release();
    let _quiet = quiet_machine();
    let fixture = Fixture::new("index-performance");
    let repository = fixture.home.join("repository");
    let generated = fixture.home.join("generated");
    clone_at(&repository, BEFORE_INDEX_COMMAND);
    generate_nest_project(&generated);
    let baseline = baseline_binary(&repository, BEFORE_INDEX_COMMAND);
    let new = Path::new(env!("CARGO_BIN_EXE_cairn"));

    let workloads = [
        Workload {
            name: "this repository",
            workspace: repository,
            limit: REPOSITORY_LIMIT,
            files: BEFORE_INDEX_COMMAND_FILES,
            routes_and_inferred: None,
        },
        Workload {
            name: "generated NestJS",
            workspace: generated,
            limit: GENERATED_LIMIT,
            files: (MODULES * FILES_PER_MODULE) as i64,
            routes_and_inferred: Some((
                (MODULES * ROUTES_PER_MODULE) as i64,
                (MODULES * CALLS_THROUGH_INTERFACE_PER_MODULE) as i64,
            )),
        },
    ];
    let commands: [(&str, &Path, &str); 3] = [
        ("baseline build", &baseline, "build"),
        ("new build", new, "build"),
        ("new index", new, "index"),
    ];
    let broken: Vec<String> = workloads
        .iter()
        .flat_map(|workload| measure(&fixture.home, workload, &commands))
        .collect();
    assert!(broken.is_empty(), "{broken:#?}");
}

#[test]
#[ignore = "builds the Baseline version and measures wall time on a quiet machine"]
fn index_time_stays_within_the_baseline_limit() {
    require_release();
    let _quiet = quiet_machine();
    let fixture = Fixture::new("index-time");
    let repository = fixture.home.join("repository");
    clone_at(&repository, WITH_CODE_VECTORS);
    let baseline = baseline_binary(&repository, WITH_CODE_VECTORS);
    let new = Path::new(env!("CARGO_BIN_EXE_cairn"));

    let workload = Workload {
        name: "this repository",
        workspace: repository,
        limit: REPOSITORY_LIMIT,
        files: WITH_CODE_VECTORS_FILES,
        routes_and_inferred: None,
    };
    let broken = measure(
        &fixture.home,
        &workload,
        &[
            ("baseline index", &baseline, "index"),
            ("new index", new, "index"),
        ],
    );
    assert!(broken.is_empty(), "{broken:#?}");
}

#[test]
#[ignore = "builds the Baseline version of this repository"]
fn index_file_stays_within_its_size_limit() {
    let _quiet = quiet_machine();
    let fixture = Fixture::new("index-size");
    let repository = fixture.home.join("repository");
    clone_at(&repository, WITH_CODE_VECTORS);
    let baseline = baseline_binary(&repository, WITH_CODE_VECTORS);
    let new = Path::new(env!("CARGO_BIN_EXE_cairn"));
    let workspace = repository.to_str().expect("utf8");
    let fresh = fixture.home.join("fresh.kg");
    let upgraded = fixture.home.join("upgraded.kg");
    let run = |binary: &Path, args: &[&str], db: &Path| {
        let mut command = version_command(&fixture.home, binary, args);
        succeed(command.arg("--db").arg(db));
    };
    let index = ["index", "--workspace", workspace];
    // Counting closes the store, which folds its write-ahead log into the measured file.
    let measured = |name: &str, db: &Path| {
        let stored = Stored::read(db);
        let bytes = std::fs::metadata(db).expect("index file").len();
        println!(
            "{name}: {bytes} bytes (limit {INDEX_FILE_LIMIT_BYTES}), {} files, {} symbols, {} parse errors, {} code vectors",
            stored.files, stored.symbols, stored.parse_errors, stored.code_vectors
        );
        (stored, bytes)
    };

    run(&baseline, &index, &upgraded);
    run(&baseline, &["embed"], &upgraded);
    let (old, old_bytes) = measured("baseline index with code vectors", &upgraded);
    assert!(old.code_vectors > 0, "the old index holds no code vectors");
    assert!(
        old_bytes > INDEX_FILE_LIMIT_BYTES,
        "the old index is not over the limit: {old_bytes} bytes"
    );

    let mut broken = Vec::new();
    for (name, db) in [
        ("new index, none before", &fresh),
        ("new index over the old one", &upgraded),
    ] {
        run(new, &index, db);
        let (stored, bytes) = measured(name, db);
        if stored.files != WITH_CODE_VECTORS_FILES || stored.parse_errors != 0 {
            broken.push(format!(
                "{name}: did not read {WITH_CODE_VECTORS_FILES} files without errors"
            ));
        }
        if bytes > INDEX_FILE_LIMIT_BYTES {
            broken.push(format!("{name}: {bytes} bytes is over the limit"));
        }
    }
    assert!(broken.is_empty(), "{broken:#?}");
}
