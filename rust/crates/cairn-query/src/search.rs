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
use crate::tools_flow::{Provenance, translate, unknown_word_hint};
use crate::tools_km::{Bundle, DOCUMENT_PAGES_PREFIX};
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
const CODE_NOT_SEARCHED: &str = "code has no semantic search and was not searched";
/// Bundle folders whose texts can hold vectors.
const VECTOR_PREFIXES: [&str; 3] = [DOCUMENT_PAGES_PREFIX, "knowledge/", "memory/"];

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
    /// The configured embedding backend name; `None` when the search may not use vectors.
    pub backend: Option<String>,
    /// Whether the query was embedded.
    pub ranked_by_vectors: bool,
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
}

/// Run a search with the configured embedding backend, which is probed only
/// when the search may use vectors. `None` for `route` leaves the route cache out.
pub fn run(
    conn: &Connection,
    bundle: &Bundle,
    request: &SearchRequest,
    route: Option<RouteCache<'_>>,
) -> Result<SearchResponse, SearchError> {
    let vectors_allowed = may_use_vectors(request, bundle);
    let env = if vectors_allowed {
        semantic_env()
    } else {
        offline_semantic_env()
    };
    let ranking = Ranking {
        env: &env,
        tuning: Tuning::default(),
        vectors_allowed,
    };
    ranked(conn, bundle, request, route, &ranking)
}

/// Search the code layer of every registered workspace store, as
/// `--all-stores` does, without opening a local store.
pub fn run_all_stores(request: &SearchRequest) -> Result<SearchResponse, SearchError> {
    search_registered(request)
}

fn search_registered(request: &SearchRequest) -> Result<SearchResponse, SearchError> {
    let registered = try_registered_stores().map_err(SearchError::Failed)?;
    stores::search(request, registered)
}

/// Code is ranked by words only, so only documents, knowledge and memories can ask for vectors.
fn may_use_vectors(request: &SearchRequest, bundle: &Bundle) -> bool {
    if !request.mode.uses_vectors() {
        return false;
    }
    match request.scope {
        Scope::Code => false,
        Scope::Docs | Scope::Memory => true,
        Scope::All => {
            request.mode == Mode::Semantic
                || bundle
                    .list_concepts(None)
                    .iter()
                    .any(|id| VECTOR_PREFIXES.iter().any(|prefix| id.starts_with(prefix)))
        }
    }
}

fn code_not_searched_note(surface: Surface) -> String {
    format!(
        "{CODE_NOT_SEARCHED}; use {} to include it.",
        surface.flag_value("mode", "hybrid")
    )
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
    let ranking = Ranking {
        env,
        tuning,
        vectors_allowed: may_use_vectors(request, bundle),
    };
    ranked(conn, bundle, request, route, &ranking)
}

struct Ranking<'a> {
    env: &'a SemanticEnv,
    tuning: Tuning,
    vectors_allowed: bool,
}

fn ranked(
    conn: &Connection,
    bundle: &Bundle,
    request: &SearchRequest,
    route: Option<RouteCache<'_>>,
    ranking: &Ranking<'_>,
) -> Result<SearchResponse, SearchError> {
    let &Ranking {
        env,
        tuning,
        vectors_allowed,
    } = ranking;
    if request.all_stores {
        return search_registered(request);
    }
    let mut layers: Vec<Layer> = Layer::ALL
        .into_iter()
        .filter(|layer| request.scope.includes(*layer))
        .collect();
    let mut notes = Vec::new();
    if request.mode == Mode::Semantic && layers.contains(&Layer::Code) {
        layers.retain(|layer| *layer != Layer::Code);
        notes.push(code_not_searched_note(request.surface));
    }
    let bundle_ok = bundle.root.is_dir();
    let searchable = |layer: Layer| layer == Layer::Code || bundle_ok;
    let backend = vectors_allowed.then(backend_name);
    let hash_note =
        (backend.is_some() && env.backend == EffectiveBackend::Hash).then(|| HASH_NOTE.to_string());
    let kind = request.kind.as_deref();
    let consult_cache = || cache::consult(conn, bundle, request, route);
    if request.scope == Scope::Code
        && let Some(answer) = consult_cache()
    {
        let hits: Vec<SearchHit> = cache::hits(&answer, kind, request.limit)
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
                ranked_by_vectors: false,
                cached: Some(answer.provenance),
                hits,
                notes,
                term_hint: None,
                stores: None,
            });
        }
    }

    let mut without_vectors: Vec<Layer> = Vec::new();
    let mut query_vec: Option<(Vec<u8>, usize)> = None;
    if vectors_allowed {
        let embedder = backend_label(env);
        let (with_vectors, without): (Vec<Layer>, Vec<Layer>) = layers
            .iter()
            .copied()
            .filter(|layer| *layer != Layer::Code && searchable(*layer))
            .partition(|layer| layer_vectors_exist(conn, env, *layer));
        without_vectors = without;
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
        .map(|answer| cache::hits(answer, kind, request.limit))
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
                Layer::Code => code::gather(conn, request, translation.as_ref(), &mut gathered),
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
    if request.scope == Scope::Code {
        code::exact_names_first(&request.query, &mut fused, &gathered.items);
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
        ranked_by_vectors: query_vec.is_some(),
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
        Layer::Code => false,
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
            let (title, location, hit) = code::finish(symbol);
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
            backend: EffectiveBackend::Hash,
            hash_fallback: false,
            native_cold: false,
            model: HASH_MODEL.to_string(),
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

    fn hash_blob(text: &str) -> (i64, Vec<u8>) {
        let floats: Vec<f32> = crate::tools_search::hash_vec(text)
            .iter()
            .map(|v| *v as f32)
            .collect();
        (
            floats.len() as i64,
            crate::tools_search::floats_to_blob(&floats),
        )
    }

    fn add_code_vector(conn: &Connection) {
        let (dim, vec) = hash_blob("post ledger");
        conn.execute(
            "INSERT INTO embeddings (symbol_id, model, dim, vec, chunk) VALUES ('s1', ?1, ?2, ?3, 'post ledger')",
            rusqlite::params![HASH_MODEL, dim, vec],
        )
        .expect("embedding");
    }

    fn add_knowledge_vector(conn: &Connection) {
        let (dim, vec) = hash_blob("ledger policy");
        conn.execute(
            "INSERT INTO knowledge_embeddings (doc_id, model, dim, vec, chunk)
             VALUES ('knowledge/decision/ledger-policy', ?1, ?2, ?3, 'ledger policy')",
            rusqlite::params![HASH_MODEL, dim, vec],
        )
        .expect("embedding");
    }

    fn hash_search(
        conn: &Connection,
        bundle: &Bundle,
        request: &SearchRequest,
    ) -> Result<SearchResponse, SearchError> {
        run_with(conn, bundle, request, None, &hash_env(), VOTES_OFF)
    }

    #[test]
    fn code_is_ranked_by_the_words_of_the_query_and_never_by_stored_vectors() {
        let (_dir, conn, bundle) = workspace();
        add_code_vector(&conn);
        for mode in ["hybrid", "keyword"] {
            let response = hash_search(&conn, &bundle, &request("posting ledger", mode, "code"))
                .expect("answer");
            assert_eq!(ids(&response), [("code", "sym:s1")], "{mode}");
            let hit = &response.hits[0];
            assert_eq!(hit.via, [ListName::Keyword]);
            assert_eq!(format!("{:.4}", hit.score), "0.0164");
            assert_eq!(response.backend, None);
            assert!(!response.ranked_by_vectors);
            assert!(response.notes.is_empty(), "{:?}", response.notes);
        }
    }

    #[test]
    fn without_query_vectors_hybrid_falls_back_and_semantic_fails() {
        let (_dir, conn, bundle) = workspace();
        add_code_vector(&conn);
        let env = hash_env();
        let hybrid = |scope: &str| {
            with_env(&[("CAIRN_EMBED_BACKEND", OsStr::new("local"))], || {
                run_with(
                    &conn,
                    &bundle,
                    &request("ledger", "hybrid", scope),
                    None,
                    &env,
                    Tuning::default(),
                )
            })
            .expect("answer")
        };
        let all = hybrid("all");
        assert_eq!(all.backend.as_deref(), Some("local"));
        assert!(!all.ranked_by_vectors);
        assert_eq!(
            all.notes,
            [
                format!(
                    "vector ranking unavailable (backend hash: no vectors for model {HASH_MODEL}); results are keyword only."
                ),
                HASH_NOTE.to_string(),
            ]
        );
        let code = hybrid("code");
        assert_eq!(ids(&code), [("code", "sym:s1")]);
        assert_eq!(code.backend, None);
        assert!(code.notes.is_empty(), "{:?}", code.notes);
        for scope in ["docs", "all"] {
            let semantic = hash_search(&conn, &bundle, &request("ledger", "semantic", scope));
            assert_eq!(
                semantic.map(|r| r.hits.len()),
                Err(SearchError::Failed(format!(
                    "semantic mode needs query vectors: backend hash: no vectors for model {HASH_MODEL}; use --mode hybrid or keyword, or run cairn doctor"
                ))),
                "{scope}"
            );
        }
    }

    #[test]
    fn semantic_mode_over_every_layer_leaves_code_out_and_says_so_first() {
        let (dir, conn, bundle) = workspace();
        add_knowledge_vector(&conn);
        crate::tools_flow::record_answer_text(
            &conn,
            &bundle,
            "search",
            "ledger policy",
            "`post_ledger`",
        )
        .expect("recorded");
        let route = RouteCache {
            workspace: dir.path(),
            writable: true,
        };
        let mut asked = request("ledger policy", "semantic", "all");
        for (surface, hybrid) in [
            (Surface::Cli, "--mode hybrid"),
            (Surface::Mcp, "mode=hybrid"),
        ] {
            asked.surface = surface;
            let note = format!(
                "code has no semantic search and was not searched; use {hybrid} to include it."
            );
            let response = run_with(&conn, &bundle, &asked, Some(route), &hash_env(), VOTES_OFF)
                .expect("answer");
            assert_eq!(
                ids(&response),
                [("docs", "know:knowledge/decision/ledger-policy")]
            );
            assert!(response.cached.is_none());
            assert!(response.ranked_by_vectors);
            assert_eq!(response.notes.first(), Some(&note));

            let mut unmatched = request("unrelated words", "semantic", "all");
            unmatched.surface = surface;
            unmatched.threshold = 1.0;
            let nothing = hash_search(&conn, &bundle, &unmatched).expect("answer");
            assert!(nothing.hits.is_empty(), "{:?}", nothing.hits);
            let empty = empty_text(&nothing, surface);
            assert_eq!(
                empty.split_once('\n').map(|(_, notes)| notes),
                Some(format!("Note: {note}").as_str()),
                "{empty}"
            );
        }
    }

    #[test]
    fn the_embedding_backend_is_used_only_for_documents_knowledge_and_memories() {
        use std::io::{Read, Write};
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let base = format!("http://{}/v1", listener.local_addr().expect("addr"));
        let contacts = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&contacts);
        std::thread::spawn(move || {
            while let Ok((mut stream, _)) = listener.accept() {
                counted.fetch_add(1, Ordering::SeqCst);
                let _ = stream.read(&mut [0u8; 512]);
                let _ = stream.write_all(b"HTTP/1.1 503 Unavailable\r\nContent-Length: 0\r\n\r\n");
            }
        });
        let (dir, conn, bundle) = workspace();
        let pages_only = Bundle::new(dir.path().join("pages-only"));
        write(
            &pages_only.root,
            "wiki/pages/ledger-overview.md",
            "---\ntype: Wiki\ntitle: Ledger overview\n---\nThe ledger module.\n",
        );
        let env = [
            ("CAIRN_EMBED_BACKEND", OsStr::new("server")),
            ("CAIRN_EMBED_BASE_URL", OsStr::new(&base)),
        ];
        with_env(&env, || {
            for (bundle, mode, scope) in [
                (&bundle, "hybrid", "code"),
                (&bundle, "keyword", "all"),
                (&pages_only, "hybrid", "all"),
            ] {
                let response =
                    run(&conn, bundle, &request("ledger", mode, scope), None).expect("answer");
                assert_eq!(response.backend, None, "{mode} {scope}");
                assert!(response.notes.is_empty(), "{:?}", response.notes);
            }
            let knowledge =
                run(&conn, &bundle, &request("ledger", "hybrid", "all"), None).expect("answer");
            assert_eq!(knowledge.backend.as_deref(), Some("server"));
            assert!(contacts.load(Ordering::SeqCst) > 0);
        });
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
        assert!(first.notes.is_empty(), "{:?}", first.notes);
        let cached = first.cached.expect("cached");
        assert_eq!(
            (cached.tool.as_str(), cached.intent.as_str()),
            ("search", "ledger")
        );
        let again = search("hybrid", "code", true).cached.expect("cached");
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
             INSERT INTO symbols (id, file_id, name, qualified_name, kind, line_start, docstring) VALUES
                 ('a', 'fa', 'ledger_open', 'books.ledger_open', 'function', 1, 'Opens the ledger.'),
                 ('b', 'fb', 'ledger_close', 'books.ledger_close', 'function', 1, NULL),
                 ('c', 'fc', 'audit_trail', 'books.audit_trail', 'function', 1, NULL);",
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
    fn equal_votes_follow_the_file_order_of_their_candidates() {
        let text = memory("tribal", "", "Use `ledger_open` then `ledger_close`.");
        let (_dir, conn, bundle) = vote_store(&[("memory/tribal/both-rule.md", &text)]);
        assert_eq!(
            ranked(&code_search(&bundle, &conn, Tuning::default())),
            [
                ("sym:a", "0.0245".to_string(), 1),
                ("sym:b", "0.0243".to_string(), 1),
            ]
        );
    }

    #[test]
    fn a_hit_named_as_the_query_leads_whatever_memories_vote() {
        let text = memory(
            "tribal",
            "",
            "Instead of ledger_open, close through `ledger_close`.",
        );
        let (_dir, conn, bundle) = vote_store(&[("memory/tribal/close-rule.md", &text)]);
        let response = hash_search(&conn, &bundle, &request("Ledger_Open", "keyword", "code"))
            .expect("answer");
        assert_eq!(ids(&response), [("code", "sym:a"), ("code", "sym:b")]);
        let voted = run_with(
            &conn,
            &bundle,
            &request("Ledger_Open", "keyword", "code"),
            None,
            &hash_env(),
            Tuning::default(),
        )
        .expect("answer");
        assert_eq!(ids(&voted), [("code", "sym:a"), ("code", "sym:b")]);
        assert_eq!(voted.hits[1].boosted_by.len(), 1);
        assert!(voted.hits[1].score > voted.hits[0].score);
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

    /// Alpha holds `post_ledger` with a code vector, beta `ledger_close`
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
        add_code_vector(&Connection::open(&alpha.db).expect("alpha"));
        let beta = store_with(dir, "bbbbbbbbbbbbbbbb", "/ws/beta", &symbol("ledger_close"));
        let gamma = store_with(dir, "cccccccccccccccc", "/ws/gamma", "");
        std::fs::write(&gamma.db, b"not a sqlite database").expect("corrupt");
        let delta = store_with(dir, "dddddddddddddddd", "/ws/delta", "");
        vec![gamma, beta, delta, alpha]
    }

    fn all_stores(query: &str, mode: &str) -> SearchRequest {
        let mut request = request(query, mode, "code");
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
            stores::search(&all_stores("ledger", mode), stores)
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

        let hybrid = search("hybrid", stores_of()).expect("answer");
        assert_eq!(attributed(&hybrid), attributed(&keyword));
        assert_eq!(hybrid.backend, None);
        assert_eq!(hybrid.notes.len(), 2, "{:?}", hybrid.notes);

        let exact =
            stores::search(&all_stores("ledger_close", "hybrid"), stores_of()).expect("answer");
        assert_eq!(exact.hits[0].title, "function books.ledger_close");
        assert_eq!(
            exact.stores.as_ref().expect("report").workspaces[0],
            "/ws/beta"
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
            run_all_stores(&all_stores("ledger", "keyword"))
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
