//! Downward callee traversal from an entry symbol — the flow it executes.

use std::collections::{HashMap, HashSet};

use rusqlite::Connection;

use super::{
    CalleeRow, STRUCTURAL_EDGE_KINDS, find_definition, find_definition_by_id, get_callees_kinds,
};

/// Maximum nodes visited before truncation.
const VISIT_LIMIT: usize = 500;
/// Structural callees fetched per node; a node that fills it marks the trace truncated.
pub const CALLEES_LIMIT: usize = 50;

#[derive(Clone, Debug)]
pub struct FlowNode {
    pub id: String,
    pub symbol: String,
    pub kind: String,
    pub file: String,
    pub repo: String,
    pub depth: i64,
    pub parent: Option<String>,
    /// Discovery order: callees are walked in call-site line order, so this is execution order.
    pub seq: usize,
}

#[derive(Debug, Default)]
pub struct Flow {
    pub entry: String,
    pub chain: Vec<FlowNode>,
    pub branches: Vec<(String, Vec<String>)>,
    pub leaves: Vec<String>,
    pub modules: Vec<String>,
    pub cycles: Vec<(String, i64)>,
    pub total: usize,
    pub truncated: bool,
    /// Same-name definitions found for the entry: (repo, path, kind).
    pub ambiguous_entry: Vec<(String, String, String)>,
}

struct TraceState<'a> {
    conn: &'a Connection,
    entry_row_id: String,
    visited: HashMap<String, FlowNode>,
    on_path: HashSet<String>,
    branches: Vec<(String, Vec<String>)>,
    leaves: Vec<String>,
    cycles: Vec<(String, i64)>,
    /// Index into `cycles` per id, kept at the shallowest re-entry.
    cycle_at: HashMap<String, usize>,
    branched: HashSet<String>,
    truncated: bool,
    callees_memo: HashMap<String, Vec<CalleeRow>>,
    defn_memo: HashMap<String, Option<super::SymbolRow>>,
}

impl<'a> TraceState<'a> {
    fn callees(&mut self, cid: &str, cname: &str) -> Vec<CalleeRow> {
        if let Some(rows) = self.callees_memo.get(cid) {
            return rows.clone();
        }
        let sym_id = if cid.starts_with("name:") {
            None
        } else {
            Some(cid)
        };
        let mut rows = get_callees_kinds(
            self.conn,
            cname,
            false,
            (CALLEES_LIMIT + 1) as i64,
            sym_id,
            &STRUCTURAL_EDGE_KINDS,
        )
        .unwrap_or_default();
        if rows.len() > CALLEES_LIMIT {
            self.truncated = true;
            rows.truncate(CALLEES_LIMIT);
        }
        self.callees_memo.insert(cid.to_string(), rows.clone());
        rows
    }

    fn defn(&mut self, cid: &str, cname: &str) -> Option<super::SymbolRow> {
        if cid.starts_with("name:") {
            return find_definition(self.conn, cname, 1)
                .ok()
                .and_then(|rows| rows.into_iter().next());
        }
        if !self.defn_memo.contains_key(cid) {
            let row = find_definition_by_id(self.conn, cid);
            self.defn_memo.insert(cid.to_string(), row);
        }
        self.defn_memo.get(cid).cloned().flatten()
    }

    fn walk(&mut self, sym_id: &str, sym_name: &str, depth: i64, max_depth: i64) {
        if self.truncated || depth >= max_depth {
            return;
        }
        if self.on_path.contains(sym_id) {
            match self.cycle_at.get(sym_id) {
                Some(&i) => self.cycles[i].1 = self.cycles[i].1.min(depth),
                None => {
                    self.cycle_at.insert(sym_id.to_string(), self.cycles.len());
                    self.cycles.push((sym_name.to_string(), depth));
                }
            }
            return;
        }
        self.on_path.insert(sym_id.to_string());
        let callees = self.callees(sym_id, sym_name);
        if callees.is_empty() {
            if sym_id != self.entry_row_id {
                self.leaves.push(sym_name.to_string());
            }
            self.on_path.remove(sym_id);
            return;
        }
        // Dedup callees by identity (id when resolved, else name) within
        // this hop so one node is walked once even if reached via multiple edges.
        let mut seen_callees: HashSet<String> = HashSet::new();
        let mut outgoing: Vec<String> = Vec::new();
        for c in &callees {
            let Some(cname) = c.callee_name.clone() else {
                continue;
            };
            if cname.is_empty() {
                continue;
            }
            let cid = c
                .resolved
                .clone()
                .unwrap_or_else(|| format!("name:{cname}"));
            if !seen_callees.insert(cid.clone()) {
                continue;
            }
            outgoing.push(cname.clone());
            if self.visited.len() >= VISIT_LIMIT {
                self.truncated = true;
                break;
            }
            if !self.visited.contains_key(&cid) {
                // Resolve the callee's DEFINITION location (not the call
                // site): where the symbol is actually declared.
                let (cfile, crepo, ckind) = match self.defn(&cid, &cname) {
                    Some(d) => (d.file_path, d.repo, d.kind),
                    None => (c.file_path.clone(), c.repo.clone(), c.callee_kind.clone()),
                };
                let seq = self.visited.len();
                self.visited.insert(
                    cid.clone(),
                    FlowNode {
                        id: cid.clone(),
                        symbol: cname.clone(),
                        kind: ckind,
                        file: cfile,
                        repo: crepo,
                        depth: depth + 1,
                        parent: Some(sym_name.to_string()),
                        seq,
                    },
                );
                self.walk(&cid, &cname, depth + 1, max_depth);
            } else if self.on_path.contains(&cid) {
                // Back-edge into the active DFS path: re-entering walk()
                // records the cycle.
                self.walk(&cid, &cname, depth + 1, max_depth);
            } else if let Some(node) = self.visited.get_mut(&cid)
                && depth + 1 < node.depth
            {
                // Shorter route to an explored id: re-walk so its subtree
                // gets the full max_depth budget from its shortest depth.
                node.depth = depth + 1;
                node.parent = Some(sym_name.to_string());
                self.walk(&cid, &cname, depth + 1, max_depth);
            }
        }
        if outgoing.len() > 1 && self.branched.insert(sym_id.to_string()) {
            self.branches.push((sym_name.to_string(), outgoing));
        }
        self.on_path.remove(sym_id);
    }
}

/// Downward structural callee walk with cycles, leaves, and depth cutoffs.
pub fn trace_flow(conn: &Connection, entry: &str, max_depth: i64) -> Flow {
    trace_flow_opts(conn, entry, max_depth, None)
}

/// `trace_flow` with an optional symbol id for collision-safe entry resolution;
/// an id no symbol has yields an empty flow.
pub fn trace_flow_opts(
    conn: &Connection,
    entry: &str,
    max_depth: i64,
    entry_id: Option<&str>,
) -> Flow {
    let candidates = find_definition(conn, entry, 50).unwrap_or_default();
    let ambiguous_entry: Vec<(String, String, String)> =
        if entry_id.is_none() && candidates.len() > 1 {
            candidates
                .iter()
                .map(|r| (r.repo.clone(), r.file_path.clone(), r.kind.clone()))
                .collect()
        } else {
            Vec::new()
        };
    let entry_row: Vec<_> = match entry_id {
        Some(id) => find_definition_by_id(conn, id).into_iter().collect(),
        None => candidates.into_iter().take(1).collect(),
    };
    if entry_row.is_empty() && entry_id.is_some() {
        return Flow {
            entry: entry.to_string(),
            ..Default::default()
        };
    }
    let entry_file = entry_row
        .first()
        .map(|r| r.file_path.clone())
        .unwrap_or_default();
    let entry_repo = entry_row
        .first()
        .map(|r| r.repo.clone())
        .unwrap_or_default();
    let entry_kind = entry_row
        .first()
        .map(|r| r.kind.clone())
        .unwrap_or_else(|| "function".to_string());
    let entry_row_id = entry_row
        .first()
        .map(|r| r.id.clone())
        .unwrap_or_else(|| format!("name:{entry}"));

    let mut state = TraceState {
        conn,
        entry_row_id: entry_row_id.clone(),
        visited: HashMap::new(),
        on_path: HashSet::new(),
        branches: Vec::new(),
        leaves: Vec::new(),
        cycles: Vec::new(),
        cycle_at: HashMap::new(),
        branched: HashSet::new(),
        truncated: false,
        callees_memo: HashMap::new(),
        defn_memo: HashMap::new(),
    };
    state.visited.insert(
        entry_row_id.clone(),
        FlowNode {
            id: entry_row_id,
            symbol: entry.to_string(),
            kind: entry_kind,
            file: entry_file,
            repo: entry_repo,
            depth: 0,
            parent: None,
            seq: 0,
        },
    );
    let entry_id = state.entry_row_id.clone();
    state.walk(&entry_id, entry, 0, max_depth);

    let mut chain: Vec<FlowNode> = state.visited.into_values().collect();
    chain.sort_by(|x, y| {
        (x.depth, &x.symbol, &x.repo, &x.file, &x.id)
            .cmp(&(y.depth, &y.symbol, &y.repo, &y.file, &y.id))
    });

    let mut dirs: HashSet<String> = HashSet::new();
    for node in &chain {
        let f = node.file.as_str();
        if f.is_empty() {
            continue;
        }
        let parts: Vec<&str> = f.split('/').collect();
        let m = if parts.len() >= 3 {
            parts[parts.len() - 3..parts.len() - 1].join("/")
        } else if parts.len() >= 2 {
            parts[parts.len() - 2].to_string()
        } else {
            f.to_string()
        };
        dirs.insert(if node.repo.is_empty() {
            m
        } else {
            format!("{}/{}", node.repo, m)
        });
    }
    let mut leaves = state.leaves;
    leaves.sort();
    leaves.dedup();
    let mut modules: Vec<String> = dirs.into_iter().collect();
    modules.sort();
    Flow {
        entry: entry.to_string(),
        total: chain.len(),
        chain,
        branches: state.branches,
        leaves,
        modules,
        cycles: state.cycles,
        truncated: state.truncated,
        ambiguous_entry,
    }
}
