//! `--all-stores`: the code layer of every registered workspace store, fused
//! as one list in which each hit names its workspace.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use rusqlite::Connection;

use super::fuse::{RankedList, fuse};
use super::{
    EffectiveBackend, Gathered, HASH_NOTE, HitDetail, Item, Layer, LayerCtx, MIN_POOL, Mode,
    SearchError, SearchHit, SearchRequest, SearchResponse, StoresReport, backend_label, code,
    embed_for, table_error, with_neighbors,
};
use crate::tools_federation::RegisteredStore;
use crate::tools_km::Bundle;
use crate::tools_search::{SemanticEnv, backend_name};

const NONE_REGISTERED: &str = "No stores are registered.";
const NONE_SEARCHABLE: &str = "No store could be searched.";

/// A registered store that opened and answers symbol queries.
struct OpenStore {
    workspace: String,
    conn: Connection,
    has_vectors: bool,
}

/// Search each registered store's code layer in the requested mode; a
/// store that cannot be searched becomes a note and an `errors` entry.
pub(super) fn search(
    request: &SearchRequest,
    env: &SemanticEnv,
    registered: Vec<RegisteredStore>,
) -> Result<SearchResponse, SearchError> {
    if registered.is_empty() {
        return Err(SearchError::Failed(NONE_REGISTERED.to_string()));
    }
    let mut errors: BTreeMap<String, String> = BTreeMap::new();
    let mut stores: Vec<OpenStore> = Vec::new();
    for store in registered {
        match open(&store, env) {
            Ok(open) => stores.push(open),
            Err(reason) => {
                errors.insert(store.workspace, reason);
            }
        }
    }
    if stores.is_empty() {
        return Err(SearchError::Failed(NONE_SEARCHABLE.to_string()));
    }

    let backend = request.mode.uses_vectors().then(backend_name);
    let mut notes = Vec::new();
    let mut query_vec: Option<(Vec<u8>, usize)> = None;
    if request.mode.uses_vectors() {
        let embedder = backend_label(env);
        let any_vectors = stores.iter().any(|store| store.has_vectors);
        match embed_for(env, &request.query, any_vectors) {
            Ok(vector) => query_vec = Some(vector),
            Err(reason) if request.mode == Mode::Semantic => {
                return Err(super::semantic_failure(request, &embedder, &reason));
            }
            Err(reason) => notes.push(super::fallback_note(&embedder, &reason)),
        }
    }
    if request.mode == Mode::Semantic {
        stores.retain(|store| {
            if !store.has_vectors {
                errors.insert(
                    store.workspace.clone(),
                    format!("no vectors for model {}", env.model),
                );
            }
            store.has_vectors
        });
    }

    let pool = request.limit.max(MIN_POOL);
    let mut gathered = Gathered::default();
    let mut owners: HashMap<String, usize> = HashMap::new();
    let mut searched = 0;
    for (index, store) in stores.iter().enumerate() {
        let bundle = Bundle::new(Path::new(&store.workspace).join(".knowledge"));
        let ctx = LayerCtx {
            conn: &store.conn,
            bundle: &bundle,
            request,
            env,
            query_vec: query_vec
                .as_ref()
                .filter(|_| store.has_vectors)
                .map(|(blob, dim)| (blob.as_slice(), *dim)),
            pool,
            translation: None,
        };
        let mut found = Gathered::default();
        code::gather(&ctx, &mut found);
        if let Some(note) = found.notes.first() {
            let reason = note
                .strip_prefix("code layer unavailable: ")
                .unwrap_or(note)
                .trim_end_matches('.');
            errors.insert(store.workspace.clone(), reason.to_string());
            continue;
        }
        searched += 1;
        for list in found.lists {
            let keys = list
                .keys
                .into_iter()
                .map(|id| {
                    let key = fusion_key(&id, &store.workspace);
                    if let Some(item) = found.items.remove(&id) {
                        gathered.items.insert(key.clone(), item);
                        owners.insert(key.clone(), index);
                    }
                    key
                })
                .collect();
            gathered.lists.push(RankedList { keys, ..list });
        }
    }
    if searched == 0 {
        return Err(SearchError::Failed(NONE_SEARCHABLE.to_string()));
    }
    notes.extend(errors.iter().map(|(workspace, reason)| {
        format!(
            "store {workspace} not searched: {}.",
            reason.trim_end_matches('.')
        )
    }));
    if backend.is_some() && env.backend == EffectiveBackend::Hash {
        notes.push(HASH_NOTE.to_string());
    }

    let mut fused = fuse(&gathered.lists);
    if query_vec.is_some() {
        fused = code::rerank(&request.query, fused, &gathered.items, request.limit, env);
    }
    fused.truncate(request.limit);
    let mut hits = Vec::with_capacity(fused.len());
    let mut workspaces = Vec::with_capacity(fused.len());
    for entry in fused {
        let (Some(Item::Symbol(symbol)), Some(&owner)) =
            (gathered.items.remove(&entry.key), owners.get(&entry.key))
        else {
            continue;
        };
        let store = &stores[owner];
        let id = code::hit_id(&symbol.id);
        let (title, location, hit) = code::finish(&store.conn, symbol);
        let hit = SearchHit {
            layer: Layer::Code,
            id,
            title,
            location,
            score: entry.score,
            via: entry.via,
            boosted_by: Vec::new(),
            excerpt: None,
            detail: HitDetail::Code(hit),
        };
        hits.push(with_neighbors(&store.conn, request, hit));
        workspaces.push(store.workspace.clone());
    }

    Ok(SearchResponse {
        query: request.query.clone(),
        scope: request.scope,
        mode: request.mode,
        backend,
        cached: None,
        hits,
        notes,
        term_hint: None,
        stores: Some(StoresReport { workspaces, errors }),
    })
}

/// Distinct per store; sorting by it orders equal shown ids by workspace path.
fn fusion_key(shown_id: &str, workspace: &str) -> String {
    format!("{shown_id}\u{0}{workspace}")
}

fn open(store: &RegisteredStore, env: &SemanticEnv) -> Result<OpenStore, String> {
    match store.state() {
        "missing" => return Err(format!("no store at {}", store.home.display())),
        "unindexed" => return Err(format!("no graph DB at {}", store.db.display())),
        _ => {}
    }
    let conn = cairn_store::conn::open_read_only(&store.db).map_err(|e| e.to_string())?;
    if let Some(reason) = table_error(&conn, "symbols") {
        return Err(reason);
    }
    let has_vectors = code::vectors_exist(&conn, env);
    Ok(OpenStore {
        workspace: store.workspace.clone(),
        conn,
        has_vectors,
    })
}
