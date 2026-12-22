//! Unified search: one ranked list over code, documents and memories, shared
//! by `cairn search` and the MCP `search` tool.

mod cache;
mod code;
mod docs;
mod fuse;
mod memory;
mod neighbors;
mod pages;
mod render;
mod request;
mod stores;
mod votes;

use std::collections::{BTreeMap, HashMap};

use rusqlite::Connection;

use crate::tools_federation::try_registered_stores;
use crate::tools_flow::{Provenance, Translation, translate, unknown_word_hint};
use crate::tools_km::Bundle;
use crate::tools_search::{
    EffectiveBackend, SemanticEnv, backend_name, embed_query, offline_semantic_env, semantic_env,
};
use fuse::{LIST_WEIGHT, RankedList, fuse};

pub use cache::RouteCache;
pub use fuse::{ListName, RRF_K};
pub use neighbors::{NEIGHBOR_CAP, Neighbor, Neighbors};
pub use render::{empty_text, render_json, render_text};
pub use request::{
    DEFAULT_LIMIT, DEFAULT_THRESHOLD, MAX_LIMIT, Mode, RawRequest, Scope, SearchRequest, Surface,
};
pub use votes::{Booster, MEMORY_VOTE_WEIGHT};

/// Every keyword and vector ranking contributes at least this many entries.
pub const MIN_POOL: usize = 50;

const HASH_NOTE: &str = "the hash embedder's vectors reflect token overlap only; configure an \
                         embedding backend for meaning search (see cairn doctor).";
const PAGES_SEMANTIC_NOTE: &str =
    "generated pages have no vectors and were not searched in semantic mode.";

/// Why a search did not answer: a usage error (exit 2) or a failure (exit 1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SearchError {
    Usage(String),
    Failed(String),
}

impl SearchError {
    pub fn message(&self) -> &str {
        match self {
            SearchError::Usage(message) | SearchError::Failed(message) => message,
        }
    }
}

/// The layer a hit comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layer {
    Code,
    Docs,
    Memory,
}

impl Layer {
    const ALL: [Layer; 3] = [Layer::Code, Layer::Docs, Layer::Memory];

    pub fn as_str(self) -> &'static str {
        match self {
            Layer::Code => "code",
            Layer::Docs => "docs",
            Layer::Memory => "memory",
        }
    }
}

/// Which docs store a docs hit comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocSource {
    Passage,
    Page,
    Knowledge,
}

impl DocSource {
    pub fn as_str(self) -> &'static str {
        match self {
            DocSource::Passage => "passage",
            DocSource::Page => "page",
            DocSource::Knowledge => "knowledge",
        }
    }
}

/// Code-hit details.
#[derive(Debug, Clone)]
pub struct CodeHit {
    pub symbol_id: String,
    pub kind: String,
    pub name: String,
    pub qualified_name: Option<String>,
    pub file_path: String,
    pub line: Option<i64>,
    pub repo: String,
    /// Set with `--include-callers`.
    pub neighbors: Option<Neighbors>,
}

/// Docs-hit details; `page_id` and `heading_path` are set for passages.
#[derive(Debug, Clone)]
pub struct DocsHit {
    pub source: DocSource,
    pub page_id: Option<String>,
    pub heading_path: Option<String>,
}

/// Memory-hit details as memory recall shows them.
#[derive(Debug, Clone)]
pub struct MemoryHit {
    pub memory_type: String,
    pub tier: String,
    pub stance: Option<String>,
    /// Fraction of file and symbol references that resolve; `None` without references.
    pub refs_verified: Option<f64>,
    pub superseded: bool,
    pub stale: bool,
}

/// Layer-specific hit details.
#[derive(Debug, Clone)]
pub enum HitDetail {
    Code(CodeHit),
    Docs(DocsHit),
    Memory(MemoryHit),
}

/// One ranked hit.
#[derive(Debug, Clone)]
pub struct SearchHit {
    pub layer: Layer,
    /// Layer-prefixed id: `sym:`, `doc:PAGE#N`, `wiki:`, `know:` or `mem:`.
    pub id: String,
    pub title: String,
    pub location: String,
    pub score: f64,
    pub via: Vec<ListName>,
    /// Every memory whose vote lifted this hit, best match first.
    pub boosted_by: Vec<Booster>,
    pub excerpt: Option<String>,
    pub detail: HitDetail,
}

/// Ranking knobs the benchmark varies; no CLI flag or MCP parameter sets them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tuning {
    /// Fusion weight of the memory vote list; 0.0 turns memory votes off.
    pub memory_vote_weight: f64,
}

impl Default for Tuning {
    fn default() -> Self {
        Self {
            memory_vote_weight: MEMORY_VOTE_WEIGHT,
        }
    }
}

/// One search answer: hits best first, capped by the limit, and notes without
/// their `Note: ` prefix.
#[derive(Debug, Clone)]
pub struct SearchResponse {
    pub query: String,
    pub scope: Scope,
    pub mode: Mode,
    /// The configured embedding backend name; `None` in keyword mode.
    pub backend: Option<String>,
    /// The accepted path that answered (scope code) or was pinned first (scope all).
    pub cached: Option<Provenance>,
    pub hits: Vec<SearchHit>,
    pub notes: Vec<String>,
    /// Set when nothing matched by word: how to teach cairn the word.
    pub term_hint: Option<String>,
    /// Set with `--all-stores` only.
    pub stores: Option<StoresReport>,
}

/// What an `--all-stores` search adds to its answer.
#[derive(Debug, Clone)]
pub struct StoresReport {
    /// The workspace of each hit, in hit order.
    pub workspaces: Vec<String>,
    /// Why each unsearched store was not searched, keyed by workspace path.
    pub errors: BTreeMap<String, String>,
}

/// A ranked entry's source record, turned into a hit once the list is cut.
enum Item {
    Symbol(code::Symbol),
    Passage(docs::PassageItem),
    Knowledge(docs::KnowledgeItem),
    Page(pages::PageItem),
    Memory(Box<crate::tools_km::Concept>),
}

/// Everything one layer pass hands to fusion.
#[derive(Default)]
struct Gathered {
    lists: Vec<RankedList>,
    items: HashMap<String, Item>,
    notes: Vec<String>,
}

impl Gathered {
    fn add(&mut self, name: ListName, entries: Vec<(String, Item)>) {
        let mut keys = Vec::with_capacity(entries.len());
        for (key, item) in entries {
            self.items.entry(key.clone()).or_insert(item);
            keys.push(key);
        }
        self.lists.push(RankedList {
            name,
            weight: LIST_WEIGHT,
            keys,
        });
    }

    fn layer_unavailable(&mut self, layer: &str, reason: &str) {
        self.notes.push(format!(
            "{layer} layer unavailable: {}.",
            reason.trim_end_matches('.')
        ));
    }

    fn docs_store_unavailable(&mut self, store: &str, reason: &str) {
        self.notes.push(format!(
            "docs layer partly unavailable ({store}): {}.",
            reason.trim_end_matches('.')
        ));
    }
}

/// What every layer ranking reads.
struct LayerCtx<'a> {
    conn: &'a Connection,
    bundle: &'a Bundle,
    request: &'a SearchRequest,
    env: &'a SemanticEnv,
    query_vec: Option<(&'a [u8], usize)>,
    pool: usize,
    translation: Option<&'a Translation>,
}

/// Run a search with the configured embedding backend; keyword mode resolves
/// it without any network probe because it never embeds. `None` for `route`
/// leaves the route cache out.
pub fn run(
    conn: &Connection,
    bundle: &Bundle,
    request: &SearchRequest,
    route: Option<RouteCache<'_>>,
) -> Result<SearchResponse, SearchError> {
    run_with(
        conn,
        bundle,
        request,
        route,
        &env_for(request.mode),
        Tuning::default(),
    )
}

/// Search the code layer of every registered workspace store, as
/// `--all-stores` does, without opening a local store.
pub fn run_all_stores(request: &SearchRequest) -> Result<SearchResponse, SearchError> {
    search_registered(request, &env_for(request.mode))
}

fn search_registered(
    request: &SearchRequest,
    env: &SemanticEnv,
) -> Result<SearchResponse, SearchError> {
    let registered = try_registered_stores().map_err(SearchError::Failed)?;
    stores::search(request, env, registered)
}

fn env_for(mode: Mode) -> SemanticEnv {
    if mode.uses_vectors() {
        semantic_env(None)
    } else {
        offline_semantic_env(None)
    }
}

/// Run a search under an explicit embedding env and tuning.
pub fn run_with(
    conn: &Connection,
    bundle: &Bundle,
    request: &SearchRequest,
    route: Option<RouteCache<'_>>,
    env: &SemanticEnv,
    tuning: Tuning,
) -> Result<SearchResponse, SearchError> {
    if request.all_stores {
        return search_registered(request, env);
    }
    let layers: Vec<Layer> = Layer::ALL
        .into_iter()
        .filter(|layer| request.scope.includes(*layer))
        .collect();
    let bundle_ok = bundle.root.is_dir();
    let searchable = |layer: Layer| layer == Layer::Code || bundle_ok;
    let backend = request.mode.uses_vectors().then(backend_name);
    let hash_note =
        (backend.is_some() && env.backend == EffectiveBackend::Hash).then(|| HASH_NOTE.to_string());
    let kind = request.kind.as_deref();
    let consult_cache = || cache::consult(conn, bundle, request, route);
    if request.scope == Scope::Code
        && let Some(answer) = consult_cache()
    {
        let hits: Vec<SearchHit> = cache::hits(conn, &answer, kind, request.limit)
            .into_iter()
            .map(|hit| with_neighbors(conn, request, hit))
            .collect();
        let no_cached_symbol_of_kind = kind.is_some() && hits.is_empty();
        if !no_cached_symbol_of_kind {
            cache::count_reuse(conn, route, &answer);
            return Ok(SearchResponse {
                query: request.query.clone(),
                scope: request.scope,
                mode: request.mode,
                backend,
                cached: Some(answer.provenance),
                hits,
                notes: hash_note.into_iter().collect(),
                term_hint: None,
                stores: None,
            });
        }
    }

    let mut notes = Vec::new();
    let mut without_vectors: Vec<Layer> = Vec::new();
    let mut query_vec: Option<(Vec<u8>, usize)> = None;
    if request.mode.uses_vectors() {
        let embedder = backend_label(env);
        let with_vectors: Vec<Layer> = layers
            .iter()
            .copied()
            .filter(|layer| searchable(*layer) && layer_vectors_exist(conn, env, *layer))
            .collect();
        without_vectors = layers
            .iter()
            .copied()
            .filter(|layer| searchable(*layer) && !with_vectors.contains(layer))
            .collect();
        match embed_for(env, &request.query, !with_vectors.is_empty()) {
            Ok(vector) => query_vec = Some(vector),
            Err(reason) if request.mode == Mode::Semantic => {
                return Err(semantic_failure(request, &embedder, &reason));
            }
            Err(reason) => notes.push(fallback_note(&embedder, &reason)),
        }
    }

    let pinned_answer = if request.scope == Scope::All {
        consult_cache()
    } else {
        None
    };
    if let Some(answer) = &pinned_answer {
        cache::count_reuse(conn, route, answer);
    }
    let pinned = pinned_answer
        .as_ref()
        .map(|answer| cache::hits(conn, answer, kind, request.limit))
        .unwrap_or_default();

    let names_searched = request.mode.uses_keyword() && request.scope.includes(Layer::Code);
    let translation = names_searched
        .then(|| translate(conn, bundle, &request.query))
        .flatten();
    let pool = request.limit.max(MIN_POOL);
    let ctx = LayerCtx {
        conn,
        bundle,
        request,
        env,
        query_vec: query_vec
            .as_ref()
            .map(|(blob, dim)| (blob.as_slice(), *dim)),
        pool,
        translation: translation.as_ref(),
    };
    let mut gathered = Gathered::default();
    for layer in layers {
        if !searchable(layer) {
            gathered.layer_unavailable(
                layer.as_str(),
                &format!("no knowledge bundle at {}", bundle.root.display()),
            );
        } else if request.mode == Mode::Semantic && without_vectors.contains(&layer) {
            gathered.layer_unavailable(
                layer.as_str(),
                &format!("no vectors for model {}", env.model),
            );
        } else {
            match layer {
                Layer::Code => code::gather(&ctx, &mut gathered),
                Layer::Docs => docs::gather(&ctx, &mut gathered),
                Layer::Memory => memory::gather(&ctx, &mut gathered),
            }
        }
        if layer == Layer::Docs && request.mode == Mode::Semantic {
            gathered.notes.push(PAGES_SEMANTIC_NOTE.to_string());
        }
    }
    notes.append(&mut gathered.notes);
    notes.extend(hash_note);
    let no_word_matched = gathered
        .lists
        .iter()
        .all(|list| list.name != ListName::Keyword || list.keys.is_empty());
    let term_hint = match &translation {
        Some(translation) => {
            notes.push(format!("{}.", translation.line()));
            None
        }
        None if names_searched && no_word_matched && pinned.is_empty() => {
            unknown_word_hint(conn, &request.query)
        }
        None => None,
    };

    let memories_vote =
        tuning.memory_vote_weight > 0.0 && request.scope.includes(Layer::Code) && bundle_ok;
    let ballots = if memories_vote {
        votes::tally(&ctx, &gathered.items)
    } else {
        Vec::new()
    };

    let mut fused = fuse(&gathered.lists);
    let mut boosts = votes::apply(&mut fused, ballots, tuning.memory_vote_weight);
    if request.scope == Scope::Code && ctx.query_vec.is_some() {
        fused = code::rerank(&request.query, fused, &gathered.items, request.limit, env);
    }
    fused.retain(|entry| !pinned.iter().any(|hit| hit.id == entry.key));
    fused.truncate(request.limit - pinned.len());

    let mut titles: HashMap<String, String> = HashMap::new();
    let ranked = fused.into_iter().filter_map(|entry| {
        let item = gathered.items.remove(&entry.key)?;
        let mut hit = finish(conn, bundle, &mut titles, item);
        hit.boosted_by = boosts.remove(&entry.key).unwrap_or_default();
        hit.id = entry.key;
        hit.score = entry.score;
        hit.via = entry.via;
        Some(hit)
    });
    let hits = pinned
        .into_iter()
        .chain(ranked)
        .map(|hit| with_neighbors(conn, request, hit))
        .collect();

    Ok(SearchResponse {
        query: request.query.clone(),
        scope: request.scope,
        mode: request.mode,
        backend,
        cached: pinned_answer.map(|answer| answer.provenance),
        hits,
        notes,
        term_hint,
        stores: None,
    })
}

fn with_neighbors(conn: &Connection, request: &SearchRequest, mut hit: SearchHit) -> SearchHit {
    if request.include_callers
        && let HitDetail::Code(code) = &mut hit.detail
    {
        code.neighbors = Some(neighbors::neighbors_of(conn, &code.symbol_id));
    }
    hit
}

/// The backend a note or an error names: the effective embedder when it
/// runs locally, else the configured name.
fn backend_label(env: &SemanticEnv) -> String {
    match env.backend {
        EffectiveBackend::Hash => "hash".to_string(),
        EffectiveBackend::Native => "native".to_string(),
        EffectiveBackend::Server | EffectiveBackend::Unavailable => backend_name(),
    }
}

fn semantic_failure(request: &SearchRequest, backend: &str, reason: &str) -> SearchError {
    SearchError::Failed(format!(
        "semantic mode needs query vectors: backend {backend}: {reason}; use {} or keyword, or \
         run cairn doctor",
        request.surface.flag_value("mode", "hybrid")
    ))
}

fn fallback_note(backend: &str, reason: &str) -> String {
    format!("vector ranking unavailable (backend {backend}: {reason}); results are keyword only.")
}

/// The one query embedding of a search, or why there is none.
fn embed_for(
    env: &SemanticEnv,
    query: &str,
    any_vectors: bool,
) -> Result<(Vec<u8>, usize), String> {
    if env.backend != EffectiveBackend::Unavailable && !any_vectors {
        return Err(format!("no vectors for model {}", env.model));
    }
    embed_query(env, query)
}

fn layer_vectors_exist(conn: &Connection, env: &SemanticEnv, layer: Layer) -> bool {
    match layer {
        Layer::Code => code::vectors_exist(conn, env),
        Layer::Docs => docs::vectors_exist(conn, env),
        Layer::Memory => crate::tools_km::memory_vectors_exist(conn, env),
    }
}

fn finish(
    conn: &Connection,
    bundle: &Bundle,
    titles: &mut HashMap<String, String>,
    item: Item,
) -> SearchHit {
    let (layer, title, location, excerpt, detail) = match item {
        Item::Symbol(symbol) => {
            let (title, location, hit) = code::finish(conn, symbol);
            (Layer::Code, title, location, None, HitDetail::Code(hit))
        }
        Item::Passage(passage) => {
            let (title, location, excerpt, hit) = docs::finish_passage(bundle, titles, passage);
            (Layer::Docs, title, location, excerpt, HitDetail::Docs(hit))
        }
        Item::Knowledge(knowledge) => {
            let (title, location, excerpt, hit) = docs::finish_knowledge(knowledge);
            (Layer::Docs, title, location, excerpt, HitDetail::Docs(hit))
        }
        Item::Page(page) => {
            let (title, location, excerpt, hit) = pages::finish(page);
            (Layer::Docs, title, location, excerpt, HitDetail::Docs(hit))
        }
        Item::Memory(concept) => {
            let (title, location, excerpt, hit) = memory::finish(conn, *concept);
            (
                Layer::Memory,
                title,
                location,
                excerpt,
                HitDetail::Memory(hit),
            )
        }
    };
    SearchHit {
        layer,
        id: String::new(),
        title,
        location,
        score: 0.0,
        via: Vec::new(),
        boosted_by: Vec::new(),
        excerpt,
        detail,
    }
}

/// Why a bundle directory that exists cannot be listed, if it cannot.
fn unreadable_dir(bundle: &Bundle, rel: &str) -> Option<String> {
    let dir = bundle.root.join(rel);
    if !dir.is_dir() {
        return None;
    }
    std::fs::read_dir(&dir).err().map(|e| e.to_string())
}

/// Why a store table cannot be read, if it cannot.
fn table_error(conn: &Connection, table: &str) -> Option<String> {
    conn.prepare(&format!("SELECT 1 FROM {table} LIMIT 1"))
        .and_then(|mut stmt| stmt.exists([]))
        .err()
        .map(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;

    use super::*;
    use crate::tools_federation::RegisteredStore;
    use crate::tools_search::HASH_MODEL;

    const VOTES_OFF: Tuning = Tuning {
        memory_vote_weight: 0.0,
    };

    fn hash_env() -> SemanticEnv {
        SemanticEnv {
            fusion_enabled: true,
            backend: EffectiveBackend::Hash,
            hash_fallback: false,
            native_cold: false,
            model: HASH_MODEL.to_string(),
            rerank_on: false,
            rerank_override: None,
            reranker_available: false,
            ann_enabled: false,
            min_margin: 0.45,
            server_base_url: None,
            server_api_key: None,
        }
    }

    fn with_env<T>(vars: &[(&str, &OsStr)], body: impl FnOnce() -> T) -> T {
        let _guard = crate::EMBED_ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let saved: Vec<_> = vars
            .iter()
            .map(|(key, _)| (*key, std::env::var_os(key)))
            .collect();
        // SAFETY: every env-mutating embedding test holds EMBED_ENV_LOCK.
        unsafe {
            for (key, value) in vars {
                std::env::set_var(key, value);
            }
        }
        let outcome = body();
        // SAFETY: still holding EMBED_ENV_LOCK.
        unsafe {
            for (key, value) in saved {
                match value {
                    Some(value) => std::env::set_var(key, value),
                    None => std::env::remove_var(key),
                }
            }
        }
        outcome
    }

    fn write(root: &std::path::Path, rel: &str, text: &str) {
        let path = root.join(rel);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("dir");
        std::fs::write(path, text).expect("write");
    }

    /// A store with one `ledger` function and a bundle holding a passage, a
    /// knowledge document, a wiki page, a compass guide and a tribal memory.
    fn workspace() -> (tempfile::TempDir, Connection, Bundle) {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().join(".knowledge");
        write(
            &root,
            "wiki/documents/ledger-guide.md",
            "---\ntype: Document\ntitle: Ledger guide\n---\n# Ledger guide\n\n## Posting\n\nEvery ledger entry balances.\n",
        );
        write(
            &root,
            "knowledge/decision/ledger-policy.md",
            "---\ntype: Decision\ntitle: Ledger policy\ndescription: How the ledger closes\n---\nClose the ledger monthly.\n",
        );
        write(
            &root,
            "wiki/pages/ledger-overview.md",
            "---\ntype: Wiki\ntitle: Ledger overview\n---\nThe ledger module.\n",
        );
        write(
            &root,
            "compass/ledger.md",
            "---\ntype: Compass\ntitle: Ledger compass\n---\nStart at the ledger.\n",
        );
        write(
            &root,
            "memory/tribal/ledger-rule.md",
            "---\ntype: tribal-decision\ntitle: Ledger rule\nmemory_tier: tribal\nmemory_type: decision\nmemory_stance: preferred\n---\nPost through `post_ledger`.\n",
        );
        let conn = Connection::open_in_memory().expect("db");
        cairn_store::schema::apply_schema(&conn).expect("schema");
        conn.execute_batch(
            "INSERT INTO repos (id, name, path) VALUES ('app', 'app', '/app');
             INSERT INTO files (id, repo_id, path, language) VALUES ('f1', 'app', 'src/ledger.rs', 'rust');
             INSERT INTO symbols (id, file_id, name, qualified_name, kind, line_start)
                 VALUES ('s1', 'f1', 'post_ledger', 'ledger::post_ledger', 'function', 12);",
        )
        .expect("seed");
        (dir, conn, Bundle::new(root))
    }

    fn request(query: &str, mode: &str, scope: &str) -> SearchRequest {
        RawRequest {
            query: query.to_string(),
            mode: Some(mode.to_string()),
            scope: Some(scope.to_string()),
            ..RawRequest::default()
        }
        .validate()
        .expect("valid request")
    }

    fn ids(response: &SearchResponse) -> Vec<(&'static str, &str)> {
        response
            .hits
            .iter()
            .map(|hit| (hit.layer.as_str(), hit.id.as_str()))
            .collect()
    }

    #[test]
    fn each_scope_ranks_its_layers_under_prefixed_ids() {
        let (_dir, conn, bundle) = workspace();
        let env = hash_env();
        let run = |scope: &str| {
            run_with(
                &conn,
                &bundle,
                &request("ledger", "keyword", scope),
                None,
                &env,
                VOTES_OFF,
            )
            .expect("answer")
        };
        let code = run("code");
        assert_eq!(ids(&code), [("code", "sym:s1")]);
        let hit = &code.hits[0];
        assert_eq!(hit.title, "function ledger::post_ledger");
        assert_eq!(hit.location, "src/ledger.rs:12  [app]");
        assert_eq!(hit.via, [ListName::Keyword]);
        assert_eq!(format!("{:.4}", hit.score), "0.0164");
        assert_eq!(code.backend, None);
        assert!(code.notes.is_empty(), "{:?}", code.notes);

        let docs_response = run("docs");
        let mut docs = ids(&docs_response);
        docs.sort();
        assert_eq!(
            docs,
            [
                ("docs", "doc:wiki/documents/ledger-guide#0"),
                ("docs", "know:knowledge/decision/ledger-policy"),
                ("docs", "wiki:compass/ledger"),
                ("docs", "wiki:wiki/pages/ledger-overview"),
            ]
        );
        let memory = run("memory");
        assert_eq!(ids(&memory), [("memory", "mem:memory/tribal/ledger-rule")]);
        assert_eq!(memory.hits[0].title, "decision \"Ledger rule\"");
        assert_eq!(
            memory.hits[0].location,
            "(tribal, refs-verified=1.0, stance=preferred)"
        );
        assert_eq!(run("all").hits.len(), 6);
    }

    #[test]
    fn a_missing_bundle_is_named_while_code_answers() {
        let (dir, conn, _) = workspace();
        let bundle = Bundle::new(dir.path().join("absent"));
        let response = run_with(
            &conn,
            &bundle,
            &request("ledger", "keyword", "all"),
            None,
            &hash_env(),
            Tuning::default(),
        )
        .expect("answer");
        assert_eq!(ids(&response), [("code", "sym:s1")]);
        let missing = bundle.root.display();
        assert_eq!(
            response.notes,
            [
                format!("docs layer unavailable: no knowledge bundle at {missing}."),
                format!("memory layer unavailable: no knowledge bundle at {missing}."),
            ]
        );
    }

    #[test]
    fn hybrid_fuses_the_keyword_and_vector_rank_of_one_symbol() {
        let (_dir, conn, bundle) = workspace();
        let floats: Vec<f32> = crate::tools_search::hash_vec("post ledger")
            .iter()
            .map(|v| *v as f32)
            .collect();
        conn.execute(
            "INSERT INTO embeddings (symbol_id, model, dim, vec, chunk) VALUES ('s1', ?1, ?2, ?3, 'post ledger')",
            rusqlite::params![
                HASH_MODEL,
                floats.len() as i64,
                crate::tools_search::floats_to_blob(&floats)
            ],
        )
        .expect("embedding");
        let response = run_with(
            &conn,
            &bundle,
            &request("ledger", "hybrid", "code"),
            None,
            &hash_env(),
            VOTES_OFF,
        )
        .expect("answer");
        assert_eq!(ids(&response), [("code", "sym:s1")]);
        let hit = &response.hits[0];
        assert_eq!(hit.via, [ListName::Keyword, ListName::Vector]);
        assert_eq!(format!("{:.4}", hit.score), "0.0328");
        assert_eq!(response.notes, [HASH_NOTE]);
    }

    #[test]
    fn without_query_vectors_hybrid_falls_back_and_semantic_fails() {
        let (_dir, conn, bundle) = workspace();
        let env = hash_env();
        let hybrid = with_env(&[("CAIRN_EMBED_BACKEND", OsStr::new("local"))], || {
            run_with(
                &conn,
                &bundle,
                &request("ledger", "hybrid", "code"),
                None,
                &env,
                Tuning::default(),
            )
        })
        .expect("answer");
        assert_eq!(ids(&hybrid), [("code", "sym:s1")]);
        assert_eq!(hybrid.backend.as_deref(), Some("local"));
        assert_eq!(
            hybrid.notes,
            [
                format!(
                    "vector ranking unavailable (backend hash: no vectors for model {HASH_MODEL}); results are keyword only."
                ),
                HASH_NOTE.to_string(),
            ]
        );
        let semantic = run_with(
            &conn,
            &bundle,
            &request("ledger", "semantic", "docs"),
            None,
            &env,
            Tuning::default(),
        );
        assert_eq!(
            semantic.map(|r| r.hits.len()),
            Err(SearchError::Failed(format!(
                "semantic mode needs query vectors: backend hash: no vectors for model {HASH_MODEL}; use --mode hybrid or keyword, or run cairn doctor"
            )))
        );
    }

    #[test]
    fn an_accepted_path_answers_code_and_is_pinned_once_over_every_layer() {
        let (dir, conn, bundle) = workspace();
        let recorded = crate::tools_flow::record_answer_text(
            &conn,
            &bundle,
            "search",
            "ledger",
            "`post_ledger`",
        )
        .expect("recorded");
        let memory = recorded
            .split_once("-> ")
            .and_then(|(_, rest)| rest.split_once(' '))
            .map(|(id, _)| id.to_string())
            .expect("memory id");
        let route = RouteCache {
            workspace: dir.path(),
            writable: true,
        };
        let search = |mode: &str, scope: &str, cache: bool| {
            let mut request = request("ledger", mode, scope);
            request.cache = cache;
            run_with(
                &conn,
                &bundle,
                &request,
                Some(route),
                &hash_env(),
                VOTES_OFF,
            )
            .expect("answer")
        };

        let first = search("hybrid", "code", true);
        assert_eq!(ids(&first), [("code", "sym:s1")]);
        assert_eq!(first.notes, [HASH_NOTE]);
        let cached = first.cached.expect("cached");
        assert_eq!(
            (cached.tool.as_str(), cached.intent.as_str()),
            ("search", "ledger")
        );
        let again = search("semantic", "code", true).cached.expect("cached");
        assert_eq!(again.reuses, cached.reuses + 1);

        let all = search("hybrid", "all", true);
        assert!(all.cached.is_some());
        let uncached = search("hybrid", "all", false);
        let mut fresh = ids(&uncached);
        assert!(fresh.contains(&("code", "sym:s1")) && fresh.len() > 1);
        fresh.retain(|hit| *hit != ("code", "sym:s1"));
        fresh.insert(0, ("code", "sym:s1"));
        assert_eq!(ids(&all), fresh);

        for (mode, scope, cache) in [
            ("keyword", "code", true),
            ("hybrid", "docs", true),
            ("hybrid", "memory", true),
            ("hybrid", "code", false),
        ] {
            assert!(
                search(mode, scope, cache).cached.is_none(),
                "{mode} {scope} {cache}"
            );
        }

        let file = bundle.root.join(format!("{memory}.md"));
        let legacy = std::fs::read_to_string(&file)
            .expect("path memory")
            .replace("path_tool: search", "path_tool: semantic_search");
        std::fs::write(&file, &legacy).expect("legacy path");
        let old = search("hybrid", "code", true);
        assert_eq!(ids(&old), [("code", "sym:s1")]);
        assert_eq!(old.cached.expect("cached").tool, "search");
        assert_eq!(std::fs::read_to_string(&file).expect("unchanged"), legacy);
    }

    #[test]
    fn a_kind_filter_narrows_a_cached_answer_or_leaves_the_cache_out() {
        let (dir, conn, bundle) = workspace();
        conn.execute_batch(
            "INSERT INTO symbols (id, file_id, name, qualified_name, kind, line_start) VALUES
                 ('s2', 'f1', 'LedgerBook', 'ledger::LedgerBook', 'class', 3),
                 ('s3', 'f1', 'ledger_total', 'ledger::ledger_total', 'method', 20);",
        )
        .expect("seed");
        crate::tools_flow::record_answer_text(
            &conn,
            &bundle,
            "search",
            "ledger",
            "`post_ledger` and `LedgerBook`",
        )
        .expect("recorded");
        let route = RouteCache {
            workspace: dir.path(),
            writable: true,
        };
        let of_kind = |kind: &str| {
            let mut request = request("ledger", "hybrid", "code");
            request.kind = Some(kind.to_string());
            run_with(
                &conn,
                &bundle,
                &request,
                Some(route),
                &hash_env(),
                VOTES_OFF,
            )
            .expect("answer")
        };

        let class = of_kind("class");
        assert_eq!(ids(&class), [("code", "sym:s2")]);
        assert!(class.cached.is_some());

        let method = of_kind("method");
        assert_eq!(ids(&method), [("code", "sym:s3")]);
        assert_eq!(method.hits[0].via, [ListName::Keyword]);
        assert!(method.cached.is_none());
    }

    /// `ledger_open` ranks above `ledger_close` by keyword for "ledger";
    /// `audit_trail` exists but does not match the query.
    fn vote_store(memories: &[(&str, &str)]) -> (tempfile::TempDir, Connection, Bundle) {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().join(".knowledge");
        for (rel, text) in memories {
            write(&root, rel, text);
        }
        let conn = Connection::open_in_memory().expect("db");
        cairn_store::schema::apply_schema(&conn).expect("schema");
        conn.execute_batch(
            "INSERT INTO repos (id, name, path) VALUES ('app', 'app', '/app');
             INSERT INTO files (id, repo_id, path, language) VALUES
                 ('fa', 'app', 'src/open.rs', 'rust'),
                 ('fb', 'app', 'src/close.rs', 'rust'),
                 ('fc', 'app', 'src/audit.rs', 'rust');
             INSERT INTO symbols (id, file_id, name, qualified_name, kind, line_start) VALUES
                 ('a', 'fa', 'ledger_open', 'books.ledger_open', 'function', 1),
                 ('b', 'fb', 'ledger_close', 'books.ledger_close', 'function', 1),
                 ('c', 'fc', 'audit_trail', 'books.audit_trail', 'function', 1);",
        )
        .expect("seed");
        (dir, conn, Bundle::new(root))
    }

    fn memory(tier: &str, extra: &str, body: &str) -> String {
        format!(
            "---\ntype: tribal-decision\ntitle: Ledger rule\nmemory_tier: {tier}\nmemory_type: decision\n{extra}---\n{body}\n"
        )
    }

    fn ranked(response: &SearchResponse) -> Vec<(&str, String, usize)> {
        response
            .hits
            .iter()
            .map(|hit| {
                (
                    hit.id.as_str(),
                    format!("{:.4}", hit.score),
                    hit.boosted_by.len(),
                )
            })
            .collect()
    }

    fn code_search(bundle: &Bundle, conn: &Connection, tuning: Tuning) -> SearchResponse {
        run_with(
            conn,
            bundle,
            &request("ledger", "keyword", "code"),
            None,
            &hash_env(),
            tuning,
        )
        .expect("answer")
    }

    #[test]
    fn a_voting_memory_lifts_only_the_candidates_it_names() {
        let unboosted = vec![
            ("sym:a", "0.0164".to_string(), 0),
            ("sym:b", "0.0161".to_string(), 0),
        ];
        for body in [
            "Close through `ledger_close` and log to `audit_trail`.",
            "Close through `books.ledger_close()`.",
            "Closing lives in `src/close.rs`.",
        ] {
            let text = memory("tribal", "memory_stance: preferred\n", body);
            let (_dir, conn, bundle) = vote_store(&[("memory/tribal/close-rule.md", &text)]);
            assert_eq!(ranked(&code_search(&bundle, &conn, VOTES_OFF)), unboosted);

            let response = code_search(&bundle, &conn, Tuning::default());
            assert_eq!(
                ranked(&response),
                [
                    ("sym:b", "0.0243".to_string(), 1),
                    ("sym:a", "0.0164".to_string(), 0),
                ],
                "{body}"
            );
            assert_eq!(
                response.hits[0].boosted_by,
                [Booster {
                    id: "mem:memory/tribal/close-rule".to_string(),
                    title: "Ledger rule".to_string(),
                    stance: Some("preferred".to_string()),
                }]
            );
        }
    }

    #[test]
    fn memories_that_may_not_vote_leave_the_ranking_untouched() {
        let names_close = "Close through `ledger_close`.";
        let cases = [
            ("raw", memory("raw", "", names_close)),
            ("drafts", memory("drafts", "", names_close)),
            ("archived", memory("archived", "", names_close)),
            ("pending", memory("pending", "", names_close)),
            (
                "contested",
                memory("tribal", "memory_stance: contested\n", names_close),
            ),
            (
                "superseded",
                memory("tribal", "memory_is_latest: false\n", names_close),
            ),
            (
                "unresolved",
                memory("tribal", "", "Close through `ledger_close` and `gone_fn`."),
            ),
            (
                "no refs",
                memory("tribal", "", "Close the ledger at month end."),
            ),
        ];
        for (case, text) in cases {
            let (_dir, conn, bundle) = vote_store(&[("memory/m/close-rule.md", &text)]);
            assert_eq!(
                ranked(&code_search(&bundle, &conn, Tuning::default())),
                [
                    ("sym:a", "0.0164".to_string(), 0),
                    ("sym:b", "0.0161".to_string(), 0),
                ],
                "{case}"
            );
        }
    }

    fn store_with(
        dir: &std::path::Path,
        key: &str,
        workspace: &str,
        seed: &str,
    ) -> RegisteredStore {
        let home = dir.join(key);
        std::fs::create_dir_all(&home).expect("store dir");
        let db = home.join(".kg");
        if !seed.is_empty() {
            let conn = Connection::open(&db).expect("db");
            cairn_store::schema::apply_schema(&conn).expect("schema");
            conn.execute_batch(seed).expect("seed");
        }
        RegisteredStore {
            workspace: workspace.to_string(),
            key: key.to_string(),
            home,
            db,
        }
    }

    /// Alpha holds `post_ledger` with a hash vector, beta `ledger_close`
    /// under the same symbol id and no vector, gamma a corrupt database and
    /// delta no database at all.
    fn registered(dir: &std::path::Path) -> Vec<RegisteredStore> {
        let symbol = |name: &str| {
            format!(
                "INSERT INTO repos (id, name, path) VALUES ('app', 'app', '/app');
                 INSERT INTO files (id, repo_id, path, language) VALUES ('f1', 'app', 'src/ledger.rs', 'rust');
                 INSERT INTO symbols (id, file_id, name, qualified_name, kind, line_start)
                     VALUES ('s1', 'f1', '{name}', 'books.{name}', 'function', 7);"
            )
        };
        let alpha = store_with(dir, "aaaaaaaaaaaaaaaa", "/ws/alpha", &symbol("post_ledger"));
        let floats: Vec<f32> = crate::tools_search::hash_vec("post ledger")
            .iter()
            .map(|v| *v as f32)
            .collect();
        Connection::open(&alpha.db)
            .expect("alpha")
            .execute(
                "INSERT INTO embeddings (symbol_id, model, dim, vec, chunk) VALUES ('s1', ?1, ?2, ?3, 'post ledger')",
                rusqlite::params![
                    HASH_MODEL,
                    floats.len() as i64,
                    crate::tools_search::floats_to_blob(&floats)
                ],
            )
            .expect("embedding");
        let beta = store_with(dir, "bbbbbbbbbbbbbbbb", "/ws/beta", &symbol("ledger_close"));
        let gamma = store_with(dir, "cccccccccccccccc", "/ws/gamma", "");
        std::fs::write(&gamma.db, b"not a sqlite database").expect("corrupt");
        let delta = store_with(dir, "dddddddddddddddd", "/ws/delta", "");
        vec![gamma, beta, delta, alpha]
    }

    fn all_stores(mode: &str) -> SearchRequest {
        let mut request = request("ledger", mode, "code");
        request.all_stores = true;
        request
    }

    fn attributed(response: &SearchResponse) -> Vec<(&str, &str, String, Vec<ListName>)> {
        let workspaces = &response.stores.as_ref().expect("stores report").workspaces;
        response
            .hits
            .iter()
            .zip(workspaces)
            .map(|(hit, workspace)| {
                (
                    hit.id.as_str(),
                    workspace.as_str(),
                    format!("{:.4}", hit.score),
                    hit.via.clone(),
                )
            })
            .collect()
    }

    #[test]
    fn all_stores_fuses_every_searchable_store_and_names_the_rest() {
        let dir = tempfile::tempdir().expect("tempdir");
        let homes = std::cell::Cell::new(0);
        let stores_of = || {
            homes.set(homes.get() + 1);
            registered(&dir.path().join(homes.get().to_string()))
        };
        let search = |mode: &str, stores: Vec<RegisteredStore>| {
            stores::search(&all_stores(mode), &hash_env(), stores)
        };
        let stores = stores_of();
        let delta_db = stores[2].db.display().to_string();
        let unsearched = |response: &SearchResponse| -> Vec<String> {
            response
                .notes
                .iter()
                .filter(|note| note.starts_with("store "))
                .cloned()
                .collect()
        };

        let keyword = search("keyword", stores).expect("answer");
        assert_eq!(
            attributed(&keyword),
            [
                (
                    "sym:s1",
                    "/ws/alpha",
                    "0.0164".to_string(),
                    vec![ListName::Keyword]
                ),
                (
                    "sym:s1",
                    "/ws/beta",
                    "0.0164".to_string(),
                    vec![ListName::Keyword]
                ),
            ]
        );
        assert_eq!(keyword.hits[0].title, "function books.post_ledger");
        assert_eq!(keyword.hits[1].title, "function books.ledger_close");
        assert_eq!(keyword.backend, None);
        let errors = &keyword.stores.as_ref().expect("stores report").errors;
        assert_eq!(
            errors.keys().collect::<Vec<_>>(),
            ["/ws/delta", "/ws/gamma"]
        );
        let notes = unsearched(&keyword);
        assert_eq!(
            notes[0],
            format!("store /ws/delta not searched: no graph DB at {delta_db}.")
        );
        assert!(
            notes[1].starts_with("store /ws/gamma not searched: ") && notes.len() == 2,
            "{notes:?}"
        );

        let hybrid = with_env(&[("CAIRN_EMBED_BACKEND", OsStr::new("local"))], || {
            search("hybrid", stores_of())
        })
        .expect("answer");
        assert_eq!(hybrid.backend.as_deref(), Some("local"));
        assert_eq!(
            attributed(&hybrid),
            [
                (
                    "sym:s1",
                    "/ws/alpha",
                    "0.0328".to_string(),
                    vec![ListName::Keyword, ListName::Vector]
                ),
                (
                    "sym:s1",
                    "/ws/beta",
                    "0.0164".to_string(),
                    vec![ListName::Keyword]
                ),
            ]
        );
        assert_eq!(hybrid.notes.last().map(String::as_str), Some(HASH_NOTE));
        assert!(
            !hybrid
                .notes
                .iter()
                .any(|note| note.starts_with("vector ranking"))
        );

        let semantic = search("semantic", stores_of()).expect("answer");
        assert_eq!(
            attributed(&semantic),
            [(
                "sym:s1",
                "/ws/alpha",
                "0.0164".to_string(),
                vec![ListName::Vector]
            )]
        );
        assert_eq!(
            unsearched(&semantic)[0],
            format!("store /ws/beta not searched: no vectors for model {HASH_MODEL}.")
        );

        assert_eq!(
            search("keyword", Vec::new()).map(|r| r.hits.len()),
            Err(SearchError::Failed("No stores are registered.".to_string()))
        );
        let mut unreadable = stores_of();
        unreadable.retain(|store| store.workspace == "/ws/gamma" || store.workspace == "/ws/delta");
        assert_eq!(
            search("hybrid", unreadable).map(|r| r.hits.len()),
            Err(SearchError::Failed(
                "No store could be searched.".to_string()
            ))
        );
    }

    #[test]
    fn all_stores_names_a_registry_it_cannot_parse() {
        let dir = tempfile::tempdir().expect("tempdir");
        let registry = dir.path().join("workspaces.json");
        std::fs::write(&registry, "not a registry").expect("registry");
        let error = with_env(&[("CAIRN_HOME", dir.path().as_os_str())], || {
            run_all_stores(&all_stores("keyword"))
        })
        .expect_err("unparseable registry");
        let named = "workspaces.json is not a parseable workspace registry (";
        assert!(
            matches!(
                &error,
                SearchError::Failed(message) if message.contains(named) && message.ends_with(')')
            ),
            "{error:?}"
        );
    }
}
