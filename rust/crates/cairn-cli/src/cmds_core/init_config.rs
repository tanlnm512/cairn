//! `cairn init` and `cairn config`.

use super::args::{ConfigArgs, InitArgs};
use super::build_update::{print_lines, record_full_build};
use super::shared::{command_error, conn_store_workspace, fmt_int};
use crate::display;
use crate::json_compat;
use crate::link_update::{self, Event};
use crate::store_paths;
use crate::targz::{AtomicOpts, Mode, write_renamed_with};
use crate::ui::{self, Mark};
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

/// A secret file: synced, owner-readable and -writable only.
const SECRET: AtomicOpts = AtomicOpts {
    fsync: true,
    mode: Mode::Fixed(0o600),
};

/// The longest label of the build steps and of the store paths above them.
const BUILD_LABEL_WIDTH: usize = "Persisting graph".len();
const STORE_LABEL_WIDTH: usize = "knowledge".len();
/// The longest label at the margin of `config`.
const CONFIG_LABEL_WIDTH: usize = "workspace".len();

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

    let mut missing_links = None;
    let mut built = false;
    let holds_graph = cairn_build::builder::store_file_holds_graph(&store.db);
    let builds = !args.no_build && !holds_graph;
    let label_width = if builds {
        BUILD_LABEL_WIDTH
    } else {
        STORE_LABEL_WIDTH
    };
    print_lines(vec![ui::heading(&format!("Initializing {}", ws.display()))]);
    for (label, path) in [
        ("store", &store.home),
        ("graph", &store.db),
        ("knowledge", &store.knowledge),
    ] {
        print_lines(ui::row(
            label,
            &path.to_string_lossy(),
            label_width,
            2,
            None,
        ));
    }

    if builds {
        let width = display::layout_width();
        let step = |label: &str, value: &str| {
            print_lines(ui::row(label, value, label_width, 2, width));
        };
        let started = Instant::now();
        let db = store.db.to_string_lossy().into_owned();
        let ws_str = ws.to_string_lossy().into_owned();
        match cairn_build::builder::build_graph(&ws_str, &db, None, None) {
            Ok((summary, timings)) => {
                step(
                    "Scanning files",
                    &format!("{} found", fmt_int(summary.files as i64)),
                );
                step("Parsing code", "done");
                step("Resolving refs", "done");
                step("Persisting graph", "done");
                if summary.files == 0 {
                    ui::warning("no source files found");
                } else {
                    let done = format!(
                        "Indexed {} {} in {:.1}s",
                        fmt_int(summary.files as i64),
                        ui::plural(summary.files, "file", "files"),
                        started.elapsed().as_secs_f64()
                    );
                    print_lines(ui::status(Mark::Ok, &done, width));
                    let counts = [
                        ("nodes", fmt_int(summary.symbols as i64)),
                        ("edges", fmt_int(summary.edges as i64)),
                    ];
                    print_lines(ui::rows(&counts, 2, width));
                }
                record_full_build(&db, started, &summary, &timings);
                missing_links = summary.links.missing_links_note();
                built = true;
            }
            Err(message) => {
                print_lines(ui::status(Mark::Fail, "Scanning files failed", width));
                return command_error(&message);
            }
        }
    } else if holds_graph {
        ui::warning("graph already present; use `cairn index` to rebuild.");
    }

    if args.with_hooks
        && crate::cmds_system::run_hooks_install(args.ws_arg.clone()) != ExitCode::SUCCESS
    {
        ui::warning("git hooks not installed; run `cairn hooks install` for details");
    }

    ui::hint("`cairn config` to verify; `cairn serve` for the MCP server.");
    if let Some(note) = missing_links {
        ui::missing_links_warning(note);
    }
    if built {
        let db = store.db.to_string_lossy();
        link_update::after(
            Event::CodeChanged,
            &store.db,
            &store.knowledge,
            Path::new(&conn_store_workspace(&db)),
        );
    }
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
        ui::hint("`cairn connect` starts or reuses the daemon, prints the URL.");
        return ExitCode::SUCCESS;
    }

    if args.list_all {
        let reg = store_paths::load_registry();
        if reg.is_empty() {
            print_lines(ui::wrap(
                "No workspaces registered. Run `cairn init` in a workspace root.",
                0,
                display::layout_width(),
            ));
            let registry = store_paths::cairn_home()
                .map(|home| home.join("workspaces.json"))
                .unwrap_or_default();
            println!("Registry would live at: {}", registry.display());
            return ExitCode::SUCCESS;
        }
        let registry = store_paths::cairn_home()
            .map(|home| home.join("workspaces.json"))
            .unwrap_or_default();
        print_lines(vec![ui::heading(&format!(
            "Registry {}",
            registry.display()
        ))]);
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
    let width = display::layout_width();
    let config_row = |label: &str, value: &str, width: Option<usize>| {
        print_lines(ui::row(label, value, CONFIG_LABEL_WIDTH, 0, width));
    };
    config_row("workspace", &ws, None);
    config_row("store", &home, None);
    println!("  .kg         {db}{db_state}");
    println!("  .knowledge  {knowledge}");
    let cairn_home = store.home.parent().unwrap_or(&store.home).to_string_lossy();
    config_row(
        "home",
        &format!("{}  (override with CAIRN_HOME)", ui::whole(&cairn_home)),
        width,
    );

    // Embedding backend line: real backend vs the hash fallback.
    let env = cairn_query::tools_search::semantic_env();
    match env.backend {
        cairn_query::tools_search::EffectiveBackend::Unavailable => {
            config_row(
                "embed",
                "unusable backend (embedding backend unavailable)",
                width,
            );
        }
        backend => {
            let note = if env.hash_fallback {
                "! hash fallback (token-overlap vectors)"
            } else if backend == cairn_query::tools_search::EffectiveBackend::Hash {
                "(CAIRN_EMBED_BACKEND=hash)"
            } else if backend == cairn_query::tools_search::EffectiveBackend::Native {
                "(CAIRN_EMBED_BACKEND=native)"
            } else {
                "(backend: server)"
            };
            config_row("embed", &format!("{}  {note}", env.model), width);
            if env.hash_fallback {
                config_row(
                    "",
                    "for real vectors of documents, knowledge and memories: CAIRN_EMBED_BACKEND=omlx | ollama | server (+ CAIRN_EMBED_BASE_URL)",
                    width,
                );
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
    print_lines(vec![ui::heading(&format!("repo_namespaces ({source})"))]);
    if namespaces.is_empty() {
        println!("  (empty — cross_repo_deps will find no cross-repo links)");
    } else {
        let mut sorted = namespaces.clone();
        sorted.sort();
        for (ns, owner) in sorted {
            println!("  {ns} -> {owner}");
        }
    }

    print_lines(scip_config_lines(&scip_cfg));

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
            ui::heading("scip indexes"),
            "  (none configured — SCIP edges stay off)".to_string(),
        ];
    }
    let mut lines = Vec::new();
    if !cfg.scip_indexes.is_empty() {
        lines.push(ui::heading("scip indexes"));
        let mut sorted = cfg.scip_indexes.clone();
        sorted.sort();
        for (lang, index_path) in sorted {
            lines.push(format!("  {lang} -> {index_path}"));
        }
    }
    if !cfg.scip_generated.is_empty() {
        lines.push(ui::heading("scip generated"));
        let mut sorted = cfg.scip_generated.clone();
        sorted.sort();
        for lang in sorted {
            lines.push(format!("  {lang}"));
        }
    }
    if !cfg.scip_commands.is_empty() {
        lines.push(ui::heading("scip commands"));
        let mut sorted = cfg.scip_commands.clone();
        sorted.sort();
        for (lang, argv) in sorted {
            lines.push(format!("  {lang} -> {}", argv.join(" ")));
        }
    }
    lines
}

/// Parsed `cairn.json` (repo_namespaces) for CLI consumers; scip keys
/// come from [`cairn_build::config::load_config`].
pub struct WorkspaceConfig {
    pub repo_namespaces: Option<Vec<(String, String)>>,
}

/// Load `cairn.json` from the workspace root; defaults when absent or invalid.
pub fn load_config(workspace: PathBuf) -> WorkspaceConfig {
    let path = workspace.join("cairn.json");
    let empty = WorkspaceConfig {
        repo_namespaces: None,
    };
    let Ok(text) = std::fs::read_to_string(&path) else {
        return empty;
    };
    let Ok(parsed) = serde_json::from_str::<Value>(&text) else {
        ui::warning(&format!(
            "{}: invalid JSON; ignoring config",
            path.display()
        ));
        return empty;
    };
    let Some(object) = parsed.as_object() else {
        ui::warning(&format!(
            "{}: top-level JSON must be an object; ignoring config",
            path.display()
        ));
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
    let repo_namespaces = object.get("repo_namespaces").and_then(|_| {
        let map = string_map("repo_namespaces");
        if map.is_empty() { None } else { Some(map) }
    });
    WorkspaceConfig { repo_namespaces }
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
