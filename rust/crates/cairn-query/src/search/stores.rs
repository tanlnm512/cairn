//! `--all-stores`: the code layer of every registered workspace store, fused
//! as one list in which each hit names its workspace.

use std::collections::{BTreeMap, HashMap};

use rusqlite::Connection;

use super::fuse::{RankedList, fuse};
use super::{
    Gathered, HitDetail, Item, Layer, SearchError, SearchHit, SearchRequest, SearchResponse,
    StoresReport, code, table_error, with_neighbors,
};
use crate::tools_federation::RegisteredStore;

const NONE_REGISTERED: &str = "No stores are registered.";
const NONE_SEARCHABLE: &str = "No store could be searched.";

/// A registered store that opened and answers symbol queries.
struct OpenStore {
    workspace: String,
    conn: Connection,
}

/// Search each registered store's code layer; a store that cannot be searched
/// becomes a note and an `errors` entry.
pub(super) fn search(
    request: &SearchRequest,
    registered: Vec<RegisteredStore>,
) -> Result<SearchResponse, SearchError> {
    if registered.is_empty() {
        return Err(SearchError::Failed(NONE_REGISTERED.to_string()));
    }
    let mut errors: BTreeMap<String, String> = BTreeMap::new();
    let mut stores: Vec<OpenStore> = Vec::new();
    for store in registered {
        match open(&store) {
            Ok(open) => stores.push(open),
            Err(reason) => {
                errors.insert(store.workspace, reason);
            }
        }
    }
    if stores.is_empty() {
        return Err(SearchError::Failed(NONE_SEARCHABLE.to_string()));
    }

    let mut gathered = Gathered::default();
    let mut owners: HashMap<String, usize> = HashMap::new();
    let mut searched = 0;
    for (index, store) in stores.iter().enumerate() {
        let mut found = Gathered::default();
        code::gather(&store.conn, request, None, &mut found);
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
    let notes = errors
        .iter()
        .map(|(workspace, reason)| {
            format!(
                "store {workspace} not searched: {}.",
                reason.trim_end_matches('.')
            )
        })
        .collect();

    let mut fused = fuse(&gathered.lists);
    code::exact_names_first(&request.query, &mut fused, &gathered.items);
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
        let (title, location, hit) = code::finish(symbol);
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
        backend: None,
        ranked_by_vectors: false,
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

fn open(store: &RegisteredStore) -> Result<OpenStore, String> {
    match store.state() {
        "missing" => return Err(format!("no store at {}", store.home.display())),
        "unindexed" => return Err(format!("no graph DB at {}", store.db.display())),
        _ => {}
    }
    let conn = cairn_store::conn::open_read_only(&store.db).map_err(|e| e.to_string())?;
    if let Some(reason) = table_error(&conn, "symbols") {
        return Err(reason);
    }
    Ok(OpenStore {
        workspace: store.workspace.clone(),
        conn,
    })
}
