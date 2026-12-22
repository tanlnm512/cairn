//! `--include-callers`: a code hit's own one-hop callers and callees.

use rusqlite::Connection;

use crate::graph::{SymbolSet, callee_edges, caller_edges};

/// Callers and callees attached to one code hit, each capped.
pub const NEIGHBOR_CAP: usize = 5;

const CALL_EDGE_KINDS: [&str; 2] = ["call", "calls"];

/// One caller or callee of a code hit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Neighbor {
    pub kind: String,
    pub name: String,
    pub file_path: String,
}

/// A code hit's precise one-hop neighborhood.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Neighbors {
    pub callers: Vec<Neighbor>,
    pub callees: Vec<Neighbor>,
}

/// Call edges pinned to `symbol_id` only, so a call resolved by name alone never appears.
pub(super) fn neighbors_of(conn: &Connection, symbol_id: &str) -> Neighbors {
    let cap = NEIGHBOR_CAP as i64;
    let target = SymbolSet::Id(symbol_id);
    let callers = caller_edges(conn, target, None, &CALL_EDGE_KINDS, cap, false, false)
        .unwrap_or_default()
        .into_iter()
        .take(NEIGHBOR_CAP)
        .map(|(row, _)| Neighbor {
            kind: row.caller_kind,
            name: row.caller_name,
            file_path: row.file_path,
        })
        .collect();
    let source = SymbolSet::Id(symbol_id);
    let callees = callee_edges(conn, source, false, &CALL_EDGE_KINDS, cap, false)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(row, _)| {
            Some(Neighbor {
                name: row.callee_name?,
                kind: row.callee_kind,
                file_path: row.file_path,
            })
        })
        .take(NEIGHBOR_CAP)
        .collect();
    Neighbors { callers, callees }
}
