//! `cairn closure` subcommand: streaming transitive-closure rebuild over a store.

use std::path::Path;
use std::process::ExitCode;
use std::time::Instant;

use cairn_build::closure::{CLOSURE_MAX_DEPTH, build_transitive_closure};

/// Run the subcommand; prints the outcome JSON and timing to stdout.
pub fn run(args: &[String]) -> ExitCode {
    let parsed = match parse_args(args) {
        Ok(parsed) => parsed,
        Err(msg) => {
            eprintln!("error: {msg}");
            return ExitCode::from(2);
        }
    };
    let db = Path::new(&parsed.db);
    if crate::display::env_flag("CAIRN_READ_ONLY") {
        eprintln!("error: CAIRN_READ_ONLY is set; the closure cannot be rebuilt");
        return ExitCode::FAILURE;
    }
    // A rebuild is a writer: it holds the build lock and never creates the store.
    let lock = match cairn_store::swap::build_lock(db) {
        Ok(lock) => lock,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    let mut conn = match cairn_store::schema::open_existing(db) {
        Ok(conn) => conn,
        Err(e) => {
            eprintln!("error: open store {}: {e}", parsed.db);
            return ExitCode::FAILURE;
        }
    };
    let started = Instant::now();
    let outcome = build_transitive_closure(&mut conn, parsed.depth);
    drop(conn);
    drop(lock);
    match outcome {
        Ok(outcome) => {
            let json = match serde_json::to_string(&outcome) {
                Ok(json) => json,
                Err(e) => {
                    eprintln!("error: outcome serialization failed: {e}");
                    return ExitCode::FAILURE;
                }
            };
            println!("{json}");
            println!("timings: closure={:.1}ms", elapsed_ms(started));
            ExitCode::SUCCESS
        }
        Err(msg) => {
            eprintln!("error: {msg}");
            ExitCode::FAILURE
        }
    }
}

fn elapsed_ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}

struct Parsed {
    db: String,
    depth: usize,
}

fn parse_args(args: &[String]) -> Result<Parsed, String> {
    let mut db: Option<String> = None;
    let mut depth = CLOSURE_MAX_DEPTH;
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        let (flag, glued) = match arg.split_once('=') {
            Some((f, v)) if f == "--db" || f == "--depth" => (f, Some(v)),
            _ => (arg, None),
        };
        let value = |i: &mut usize| -> Result<String, String> {
            match glued {
                Some(v) => Ok(v.to_string()),
                None => {
                    *i += 1;
                    args.get(*i)
                        .cloned()
                        .ok_or_else(|| format!("{flag} needs a value"))
                }
            }
        };
        match flag {
            "--db" => db = Some(value(&mut i)?),
            "--depth" => {
                depth = value(&mut i)?
                    .parse()
                    .map_err(|_| "--depth needs a number")?;
                if depth == 0 || depth > CLOSURE_MAX_DEPTH {
                    return Err(format!("--depth must be between 1 and {CLOSURE_MAX_DEPTH}"));
                }
            }
            other => return Err(format!("unknown argument: {other}")),
        }
        i += 1;
    }
    let db = db.ok_or("--db is required")?;
    Ok(Parsed { db, depth })
}

#[cfg(test)]
mod tests {
    use super::run;
    use std::path::{Path, PathBuf};

    fn scratch(tag: &str) -> (crate::test_env::EnvScope, PathBuf) {
        let env = crate::test_env::EnvScope::new(tag);
        let dir = env.dir().join("store");
        std::fs::create_dir_all(&dir).expect("scratch dir");
        (env, dir.join("t.kg"))
    }

    #[derive(Debug, PartialEq, Eq)]
    enum Outcome {
        Success,
        Failure,
        Usage,
    }

    fn exit(code: std::process::ExitCode) -> Outcome {
        if code == std::process::ExitCode::SUCCESS {
            Outcome::Success
        } else if code == std::process::ExitCode::from(2) {
            Outcome::Usage
        } else {
            Outcome::Failure
        }
    }

    /// A store holding one symbol so the build has something to close over.
    fn seeded(db: &Path) {
        let conn = cairn_store::schema::open_initialized(db).expect("create store");
        conn.execute_batch(
            "INSERT INTO repos (id, name, path) VALUES ('r', 'r', '.');
             INSERT INTO files (id, repo_id, path, language) VALUES ('f', 'r', 'a.py', 'python');
             INSERT INTO symbols (id, file_id, name, kind) VALUES ('s1', 'f', 'leaf', 'function'),
               ('s2', 'f', 'top', 'function');
             INSERT INTO edges (id, source_id, target_id, kind) VALUES ('e1', 's2', 's1', 'calls');",
        )
        .expect("seed rows");
        conn.close().expect("close");
    }

    fn state(db: &Path, key: &str) -> Option<String> {
        let conn = rusqlite::Connection::open(db).expect("open");
        conn.query_row(
            "SELECT value FROM closure_state WHERE key = ?1",
            [key],
            |r| r.get::<_, String>(0),
        )
        .ok()
    }

    #[test]
    fn a_missing_store_is_never_created() {
        let (_env, db) = scratch("closure-missing");
        let missing = db.with_file_name("absent.kg");
        let code = run(&["--db".to_string(), missing.to_string_lossy().into_owned()]);
        assert_eq!(exit(code), Outcome::Failure, "a missing store is an error");
        assert!(
            !missing.exists(),
            "the read/check command must not create the store"
        );
    }

    #[test]
    fn depth_outside_the_supported_range_is_a_usage_error() {
        let (env, db) = scratch("closure-depth");
        seeded(&db);
        let db_arg = db.to_string_lossy().into_owned();
        for depth in ["0", "5", "1000000", "-1", "x"] {
            let code = run(&[
                "--db".to_string(),
                db_arg.clone(),
                "--depth".to_string(),
                depth.to_string(),
            ]);
            assert_eq!(
                exit(code),
                Outcome::Usage,
                "--depth {depth} must be a usage error"
            );
        }
        assert_eq!(
            state(&db, "stale"),
            None,
            "a rejected depth must not touch the closure"
        );
        // The full default depth is accepted and stamps the closure fresh.
        assert_eq!(exit(run(&["--db".to_string(), db_arg])), Outcome::Success);
        assert_eq!(state(&db, "stale").as_deref(), Some("0"));
        assert_eq!(state(&db, "depth").as_deref(), Some("4"));
        drop(env);
    }

    #[test]
    fn read_only_refuses_to_rebuild_and_reports_the_reason() {
        let (env, db) = scratch("closure-ro");
        seeded(&db);
        // SAFETY: every env-mutating test holds the EnvScope lock.
        unsafe { std::env::set_var("CAIRN_READ_ONLY", "1") };
        let code = run(&["--db".to_string(), db.to_string_lossy().into_owned()]);
        unsafe { std::env::remove_var("CAIRN_READ_ONLY") };
        assert_eq!(
            exit(code),
            Outcome::Failure,
            "a rebuild under CAIRN_READ_ONLY is refused"
        );
        assert_eq!(
            state(&db, "stale"),
            None,
            "nothing may be written under CAIRN_READ_ONLY"
        );
        drop(env);
    }
}
