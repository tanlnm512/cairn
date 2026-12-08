//! `cairn init` and `cairn config`.

use super::args::{ConfigArgs, InitArgs};
use super::build_update::record_full_build;
use super::shared::{command_error, fmt_int};
use crate::display;
use crate::json_compat;
use crate::rail::Rail;
use crate::store_paths;
use crate::targz::{AtomicOpts, Mode, write_renamed_with};
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

/// A secret file: synced, owner-readable and -writable only.
const SECRET: AtomicOpts = AtomicOpts {
    fsync: true,
    mode: Mode::Fixed(0o600),
};

/// init handler: register + first build.
pub(super) fn init(args: InitArgs) -> ExitCode {
    let ws = match &args.ws_arg {
        Some(ws) => store_paths::resolve_path(Path::new(ws)),
        None => store_paths::resolve_workspace(None),
    };
    if !ws.is_dir() {
        return command_error(&format!("workspace directory not found: {}", ws.display()));
    }
    if let Err(e) = store_paths::register_workspace(&ws) {
        return command_error(&format!("could not register workspace: {e}"));
    }
    let store = store_paths::resolve_store(Some(&ws));
    if let Err(e) = store.ensure() {
        return command_error(&format!("could not create the store: {e}"));
    }

    ensure_api_key();

    let mut rail = Rail::new("Initializing cairn");
    rail.step("Initialized in", Some(&ws.to_string_lossy()));
    rail.step("Store", Some(&store.home.to_string_lossy()));
    rail.detail(".kg", &store.db.to_string_lossy());
    rail.detail(".knowledge", &store.knowledge.to_string_lossy());

    let holds_graph = cairn_build::builder::store_file_holds_graph(&store.db);
    if !args.no_build && !holds_graph {
        rail.start("Scanning files");
        let started = Instant::now();
        let db = store.db.to_string_lossy().into_owned();
        let ws_str = ws.to_string_lossy().into_owned();
        match cairn_build::builder::build_graph(&ws_str, &db, None, None) {
            Ok((summary, timings)) => {
                rail.finish(&format!("{} found", fmt_int(summary.files as i64)));
                rail.start("Parsing code");
                rail.finish("done");
                rail.start("Resolving refs");
                rail.finish("done");
                rail.start("Persisting graph");
                rail.finish("done");
                if summary.files == 0 {
                    rail.warn("No source files found");
                } else {
                    rail.step(
                        &format!("Indexed {} files", fmt_int(summary.files as i64)),
                        None,
                    );
                    rail.stat(&format!(
                        "{} nodes, {} edges in {:.1}s",
                        fmt_int(summary.symbols as i64),
                        fmt_int(summary.edges as i64),
                        started.elapsed().as_secs_f64()
                    ));
                }
                record_full_build(&db, started, &summary, &timings);
            }
            Err(message) => {
                rail.fail_close();
                return command_error(&message);
            }
        }
    } else if holds_graph {
        rail.warn("Graph already present. Use `cairn build` to rebuild.");
    }

    if args.with_hooks
        && crate::cmds_system::run_hooks_install(args.ws_arg.clone()) != ExitCode::SUCCESS
    {
        rail.warn("git hooks not installed; run `cairn hooks install` for details");
    }

    rail.close("Done");
    display::dim("`cairn config` to verify; `cairn serve` for the MCP server.");
    ExitCode::SUCCESS
}

/// OS CSPRNG bytes for key material; None when the source is unavailable.
fn os_random_bytes(out: &mut [u8]) -> Option<()> {
    #[cfg(unix)]
    {
        use std::io::Read as _;
        std::fs::File::open("/dev/urandom")
            .and_then(|mut f| f.read_exact(out))
            .ok()?;
        Some(())
    }
    #[cfg(windows)]
    {
        #[link(name = "bcrypt")]
        unsafe extern "system" {
            fn BCryptGenRandom(
                halgorithm: *mut core::ffi::c_void,
                pbbuffer: *mut u8,
                cbbuffer: u32,
                dwflags: u32,
            ) -> i32;
        }
        const BCRYPT_USE_SYSTEM_PREFERRED_RNG: u32 = 0x0000_0002;
        let status = unsafe {
            BCryptGenRandom(
                core::ptr::null_mut(),
                out.as_mut_ptr(),
                out.len() as u32,
                BCRYPT_USE_SYSTEM_PREFERRED_RNG,
            )
        };
        (status == 0).then_some(())
    }
}

/// Create the persisted API key when the file holds no usable key (0600 on Unix); an existing key is never overwritten.
fn ensure_api_key() {
    let key_file = store_paths::current_cairn_home().join("mcp-api-key");
    if cairn_daemon::auth::persisted_api_key().is_some() {
        return;
    }
    if let Some(parent) = key_file.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let mut bytes = [0u8; 32];
    if os_random_bytes(&mut bytes).is_none() {
        return;
    }
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut token = String::with_capacity(43);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        let (chars, keep) = match chunk.len() {
            3 => (4, 4),
            2 => (3, 3),
            _ => (2, 2),
        };
        for i in 0..chars {
            let idx = ((n >> (18 - 6 * i)) & 0x3F) as usize;
            token.push(ALPHABET[idx] as char);
        }
        let _ = keep;
    }
    let _ = write_renamed_with(&key_file, format!("{token}\n").as_bytes(), &SECRET);
}

/// config handler: resolved store paths, registry, and the machine probes.
pub(super) fn config(args: ConfigArgs) -> ExitCode {
    if args.db_only {
        println!("{}", store_paths::resolve_store(None).db.display());
        return ExitCode::SUCCESS;
    }

    if args.as_json {
        let store = store_paths::resolve_store(None);
        let mut object = Map::new();
        object.insert(
            "cairn_home".into(),
            Value::from(
                store
                    .home
                    .parent()
                    .unwrap_or(&store.home)
                    .to_string_lossy()
                    .to_string(),
            ),
        );
        object.insert(
            "workspace".into(),
            Value::from(store.workspace.to_string_lossy().to_string()),
        );
        object.insert(
            "db".into(),
            Value::from(store.db.to_string_lossy().to_string()),
        );
        object.insert(
            "knowledge".into(),
            Value::from(store.knowledge.to_string_lossy().to_string()),
        );
        let scip = match cairn_build::config::load_config(&store.workspace) {
            Ok(cfg) => scip_config_json(&cfg),
            Err(message) => return command_error(&message),
        };
        object.insert("scip".into(), scip);
        println!("{}", json_compat::dumps_compact(&Value::Object(object)));
        return ExitCode::SUCCESS;
    }

    if args.mcp_config {
        let mut entry = Map::new();
        entry.insert("type".into(), Value::from("http"));
        entry.insert(
            "url".into(),
            Value::from(crate::agent_install::daemon_mcp_url()),
        );
        if let Some(key) = cairn_daemon::auth::client_key() {
            let mut headers = Map::new();
            headers.insert("Authorization".into(), Value::from(format!("Bearer {key}")));
            entry.insert("headers".into(), Value::Object(headers));
        }
        let mut server = Map::new();
        server.insert("cairn".into(), Value::Object(entry));
        let mut snippet = Map::new();
        snippet.insert("mcpServers".into(), Value::Object(server));
        println!("{}", json_compat::dumps(&Value::Object(snippet)));
        eprintln!("Run `cairn connect` to start or reuse the daemon and print its URL.");
        return ExitCode::SUCCESS;
    }

    if args.list_all {
        let reg = store_paths::load_registry();
        if reg.is_empty() {
            println!("No workspaces registered. Run `cairn init` in a workspace root.");
            let registry = store_paths::cairn_home()
                .map(|home| home.join("workspaces.json"))
                .unwrap_or_default();
            println!("Registry would live at: {}", registry.display());
            return ExitCode::SUCCESS;
        }
        let registry = store_paths::cairn_home()
            .map(|home| home.join("workspaces.json"))
            .unwrap_or_default();
        println!("Registry: {}", registry.display());
        let cwd = store_paths::resolve_workspace(None)
            .to_string_lossy()
            .to_string();
        for (ws_path, key) in &reg {
            let mark = if *ws_path == cwd {
                " <- cwd context"
            } else {
                ""
            };
            println!("  {key}  {ws_path}{mark}");
        }
        return ExitCode::SUCCESS;
    }

    let store = store_paths::resolve_store(None);
    // cairn.json is validated before the report's first line.
    let scip_cfg = match cairn_build::config::load_config(&store.workspace) {
        Ok(cfg) => cfg,
        Err(message) => return command_error(&message),
    };
    let ws = store.workspace.to_string_lossy().into_owned();
    let home = store.home.to_string_lossy().into_owned();
    let db = store.db.to_string_lossy().into_owned();
    let knowledge = store.knowledge.to_string_lossy().into_owned();
    let db_state = if store.db.exists() {
        " (exists)"
    } else {
        " (missing)"
    };
    println!("workspace:  {ws}");
    println!("store:      {home}");
    println!("  .kg:         {db}{db_state}");
    println!("  .knowledge:  {knowledge}");
    println!(
        "home:       {}  (override with CAIRN_HOME)",
        store.home.parent().unwrap_or(&store.home).display()
    );

    // Embedding backend line: real backend vs the hash fallback.
    let env = cairn_query::tools_search::semantic_env(None);
    match env.backend {
        cairn_query::tools_search::EffectiveBackend::Unavailable => {
            println!("embed:      unusable backend (embedding backend unavailable)");
        }
        backend => {
            if env.hash_fallback {
                println!(
                    "embed:      {}  ⚠ hash fallback (token-overlap vectors)",
                    env.model
                );
                println!(
                    "            for real vectors: CAIRN_EMBED_BACKEND=omlx | ollama | server (+ CAIRN_EMBED_BASE_URL)"
                );
            } else if backend == cairn_query::tools_search::EffectiveBackend::Hash {
                println!("embed:      {}  (CAIRN_EMBED_BACKEND=hash)", env.model);
            } else if backend == cairn_query::tools_search::EffectiveBackend::Native {
                println!("embed:      {}  (CAIRN_EMBED_BACKEND=native)", env.model);
            } else {
                println!("embed:      {}  (backend: server)", env.model);
            }
        }
    }

    let cfg = load_config(store.workspace.clone());
    let env_raw = std::env::var("CAIRN_REPO_NAMESPACES").ok();
    let env_usable = env_raw.as_deref().is_some_and(|raw| {
        serde_json::from_str::<Value>(raw)
            .ok()
            .and_then(|v| {
                v.as_object().map(|o| {
                    o.iter().any(|(k, v)| {
                        !k.trim().is_empty() && v.as_str().is_some_and(|s| !s.trim().is_empty())
                    })
                })
            })
            .unwrap_or(false)
    });
    let source = if env_usable {
        "CAIRN_REPO_NAMESPACES".to_string()
    } else if cfg.repo_namespaces.is_some() {
        store
            .workspace
            .join("cairn.json")
            .to_string_lossy()
            .into_owned()
    } else {
        "built-in default".to_string()
    };
    let namespaces = cairn_query::graph::resolve_namespaces(&store.workspace, env_raw.as_deref());
    println!("repo_namespaces ({source}):");
    if namespaces.is_empty() {
        println!("  (empty — cross_repo_deps will find no cross-repo links)");
    } else {
        let mut sorted = namespaces.clone();
        sorted.sort();
        for (ns, owner) in sorted {
            println!("  {ns} -> {owner}");
        }
    }

    for line in scip_config_lines(&scip_cfg) {
        println!("{line}");
    }

    println!();
    println!("MCP config for an agent (URL + key, needs the daemon):");
    println!("  cairn config --mcp-config");
    ExitCode::SUCCESS
}

/// The `scip` block of `cairn config --json`: {} or the configured
/// indexes/generated/commands fragments.
fn scip_config_json(cfg: &cairn_build::config::CairnConfig) -> Value {
    let mut scip = Map::new();
    if !cfg.scip_indexes.is_empty() {
        let mut indexes = Map::new();
        for (lang, path) in &cfg.scip_indexes {
            indexes.insert(lang.clone(), Value::from(path.clone()));
        }
        scip.insert("indexes".into(), Value::Object(indexes));
    }
    if !cfg.scip_generated.is_empty() {
        let mut langs = cfg.scip_generated.clone();
        langs.sort();
        scip.insert(
            "generated".into(),
            Value::Array(langs.into_iter().map(Value::from).collect()),
        );
    }
    if !cfg.scip_commands.is_empty() {
        let mut commands = Map::new();
        for (lang, argv) in &cfg.scip_commands {
            commands.insert(
                lang.clone(),
                Value::Array(argv.iter().map(|part| Value::from(part.clone())).collect()),
            );
        }
        scip.insert("commands".into(), Value::Object(commands));
    }
    Value::Object(scip)
}

/// The scip section lines of `cairn config` (text display).
fn scip_config_lines(cfg: &cairn_build::config::CairnConfig) -> Vec<String> {
    if cfg.scip_indexes.is_empty() && cfg.scip_generated.is_empty() && cfg.scip_commands.is_empty()
    {
        return vec![
            "scip indexes:".to_string(),
            "  (none configured — SCIP edges stay off)".to_string(),
        ];
    }
    let mut lines = Vec::new();
    if !cfg.scip_indexes.is_empty() {
        lines.push("scip indexes:".to_string());
        let mut sorted = cfg.scip_indexes.clone();
        sorted.sort();
        for (lang, index_path) in sorted {
            lines.push(format!("  {lang} -> {index_path}"));
        }
    }
    if !cfg.scip_generated.is_empty() {
        lines.push("scip generated:".to_string());
        let mut sorted = cfg.scip_generated.clone();
        sorted.sort();
        for lang in sorted {
            lines.push(format!("  {lang}"));
        }
    }
    if !cfg.scip_commands.is_empty() {
        lines.push("scip commands:".to_string());
        let mut sorted = cfg.scip_commands.clone();
        sorted.sort();
        for (lang, argv) in sorted {
            lines.push(format!("  {lang} -> {}", argv.join(" ")));
        }
    }
    lines
}

/// Parsed `cairn.json` (repo_namespaces/taint) for CLI consumers; scip keys
/// come from [`cairn_build::config::load_config`].
pub struct WorkspaceConfig {
    pub repo_namespaces: Option<Vec<(String, String)>>,
    pub taint_sources: Vec<(String, Vec<String>)>,
    pub taint_sinks: Vec<(String, Vec<String>)>,
}

/// Load `cairn.json` from the workspace root; defaults when absent or invalid.
pub fn load_config(workspace: PathBuf) -> WorkspaceConfig {
    let path = workspace.join("cairn.json");
    let empty = WorkspaceConfig {
        repo_namespaces: None,
        taint_sources: vec![],
        taint_sinks: vec![],
    };
    let Ok(text) = std::fs::read_to_string(&path) else {
        return empty;
    };
    let Ok(parsed) = serde_json::from_str::<Value>(&text) else {
        eprintln!("warning: {}: invalid JSON; ignoring config", path.display());
        return empty;
    };
    let Some(object) = parsed.as_object() else {
        eprintln!(
            "warning: {}: top-level JSON must be an object; ignoring config",
            path.display()
        );
        return empty;
    };
    let string_map = |key: &str| -> Vec<(String, String)> {
        object
            .get(key)
            .and_then(Value::as_object)
            .map(|map| {
                map.iter()
                    .filter_map(|(k, v)| {
                        let v = v.as_str()?;
                        if k.trim().is_empty() || v.trim().is_empty() {
                            None
                        } else {
                            Some((k.trim().to_string(), v.trim().to_string()))
                        }
                    })
                    .collect()
            })
            .unwrap_or_default()
    };
    let name_table = |key: &str| -> Vec<(String, Vec<String>)> {
        object
            .get("taint")
            .and_then(|taint| taint.get(key))
            .and_then(Value::as_object)
            .map(|map| {
                map.iter()
                    .filter_map(|(category, names)| {
                        let list: Vec<String> = names
                            .as_array()?
                            .iter()
                            .filter_map(|n| n.as_str().map(String::from))
                            .collect();
                        if category.trim().is_empty() {
                            None
                        } else {
                            Some((category.trim().to_string(), list))
                        }
                    })
                    .collect()
            })
            .unwrap_or_default()
    };
    let repo_namespaces = object.get("repo_namespaces").and_then(|_| {
        let map = string_map("repo_namespaces");
        if map.is_empty() { None } else { Some(map) }
    });
    WorkspaceConfig {
        repo_namespaces,
        taint_sources: name_table("sources"),
        taint_sinks: name_table("sinks"),
    }
}

/// The `--workspace` value, else the workspace the cwd resolves to.
pub(super) fn default_workspace(explicit: Option<&str>) -> String {
    explicit.map_or_else(
        || {
            store_paths::resolve_workspace(None)
                .to_string_lossy()
                .into_owned()
        },
        str::to_string,
    )
}
