//! Downward callee traversal from an entry symbol — the flow it executes.

use std::collections::{HashMap, HashSet};

use rusqlite::Connection;

use super::inferred::{InferredCall, inferred_callees};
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
    pub parent_id: Option<String>,
    /// Discovery order: callees are walked in call-site line order, so this is execution order.
    pub seq: usize,
    /// No precise path reaches the node: it stands at or below an inferred link.
    pub inferred: bool,
    /// Why the inferred link that leads straight to the node exists; None below it.
    pub reason: Option<String>,
    /// An implementation in a test file; its callees are not followed.
    pub test: bool,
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

/// The first [`CALLEES_LIMIT`] structural callees, and whether there are more.
fn structural_callees(
    conn: &Connection,
    cid: &str,
    cname: &str,
) -> rusqlite::Result<(Vec<CalleeRow>, bool)> {
    let sym_id = (!cid.starts_with("name:")).then_some(cid);
    let mut rows = get_callees_kinds(
        conn,
        cname,
        false,
        (CALLEES_LIMIT + 1) as i64,
        sym_id,
        &STRUCTURAL_EDGE_KINDS,
    )?;
    let cut = rows.len() > CALLEES_LIMIT;
    rows.truncate(CALLEES_LIMIT);
    Ok((rows, cut))
}

impl<'a> TraceState<'a> {
    fn callees(&mut self, cid: &str, cname: &str) -> Vec<CalleeRow> {
        if let Some(rows) = self.callees_memo.get(cid) {
            return rows.clone();
        }
        let (rows, cut) = structural_callees(self.conn, cid, cname).unwrap_or_default();
        self.truncated |= cut;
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
                        parent_id: Some(sym_id.to_string()),
                        seq,
                        inferred: false,
                        reason: None,
                        test: false,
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
                node.parent_id = Some(sym_id.to_string());
                self.walk(&cid, &cname, depth + 1, max_depth);
            }
        }
        if outgoing.len() > 1 && self.branched.insert(sym_id.to_string()) {
            self.branches.push((sym_name.to_string(), outgoing));
        }
        self.on_path.remove(sym_id);
    }
}

impl Flow {
    /// Adds to `chain` the steps that only an inferred link reaches, each under the step that
    /// calls it, and orders `chain` by `seq`. Precise steps keep their order, and every other
    /// field except `truncated` keeps describing the precise trace.
    pub fn with_inferred(mut self, conn: &Connection, max_depth: i64) -> rusqlite::Result<Self> {
        self.chain.sort_by_key(|node| node.seq);
        // A cut trace cannot tell which steps a precise path reaches.
        if self.truncated {
            return Ok(self);
        }
        let mut growth = InferredGrowth {
            conn,
            seen: self.chain.iter().map(|node| node.id.clone()).collect(),
            added: Vec::new(),
            truncated: false,
        };
        growth.grow(&self.chain, max_depth)?;
        self.truncated = growth.truncated;
        for node in growth.added {
            insert_under_parent(&mut self.chain, node);
        }
        for (seq, node) in self.chain.iter_mut().enumerate() {
            node.seq = seq;
        }
        Ok(self)
    }
}

fn insert_under_parent(steps: &mut Vec<FlowNode>, node: FlowNode) {
    let below_parent = steps
        .iter()
        .position(|step| Some(&step.id) == node.parent_id.as_ref())
        .map_or(steps.len(), |parent| parent + 1);
    let subtree_len = steps[below_parent..]
        .iter()
        .take_while(|step| step.depth >= node.depth)
        .count();
    steps.insert(below_parent + subtree_len, node);
}

struct InferredGrowth<'a> {
    conn: &'a Connection,
    seen: HashSet<String>,
    added: Vec<FlowNode>,
    truncated: bool,
}

impl InferredGrowth<'_> {
    /// Level by level, so that each step is added at its smallest depth.
    fn grow(&mut self, precise: &[FlowNode], max_depth: i64) -> rusqlite::Result<()> {
        let mut test_calls: Vec<(FlowNode, InferredCall)> = Vec::new();
        for depth in 0..max_depth {
            let level: Vec<FlowNode> = precise
                .iter()
                .chain(&self.added)
                .filter(|node| node.depth == depth)
                .cloned()
                .collect();
            if level.is_empty() {
                break;
            }
            for caller in level {
                if caller.inferred {
                    self.add_precise_callees(&caller)?;
                }
                for call in inferred_callees(self.conn, &caller.id)? {
                    if call.test {
                        test_calls.push((caller.clone(), call));
                    } else {
                        self.add(&caller, &call.target_id, Some(&call));
                    }
                }
            }
        }
        for (caller, call) in &test_calls {
            self.add(caller, &call.target_id, Some(call));
        }
        Ok(())
    }

    fn add_precise_callees(&mut self, caller: &FlowNode) -> rusqlite::Result<()> {
        let (callees, cut) = structural_callees(self.conn, &caller.id, &caller.symbol)?;
        self.truncated |= cut;
        for id in callees.into_iter().filter_map(|callee| callee.resolved) {
            self.add(caller, &id, None);
        }
        Ok(())
    }

    fn add(&mut self, caller: &FlowNode, id: &str, link: Option<&InferredCall>) {
        if self.seen.contains(id) {
            return;
        }
        if self.seen.len() >= VISIT_LIMIT {
            self.truncated = true;
            return;
        }
        let Some(row) = find_definition_by_id(self.conn, id) else {
            return;
        };
        self.seen.insert(row.id.clone());
        self.added.push(FlowNode {
            id: row.id,
            symbol: row.name,
            kind: row.kind,
            file: row.file_path,
            repo: row.repo,
            depth: caller.depth + 1,
            parent: Some(caller.symbol.clone()),
            parent_id: Some(caller.id.clone()),
            seq: self.seen.len(),
            inferred: true,
            reason: link.map(InferredCall::reason),
            test: link.is_some_and(|call| call.test),
        });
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
            parent_id: None,
            seq: 0,
            inferred: false,
            reason: None,
            test: false,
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

#[cfg(test)]
mod tests {
    use super::*;

    /// `create` in the controller calls `create` in the service, which saves through `OrderRepo`.
    fn shop(extra: &str) -> Connection {
        let conn = cairn_store::schema::open_initialized(std::path::Path::new(":memory:"))
            .expect("open store");
        cairn_store::schema::create_type_links(&conn).expect("type links");
        conn.execute_batch(
            "INSERT INTO repos (id, name, path) VALUES ('shop', 'shop', '.');
             INSERT INTO files (id, repo_id, path, language) VALUES
                 ('src', 'shop', 'src/orders.ts', 'typescript'),
                 ('spec', 'shop', 'src/orders.spec.ts', 'typescript');
             INSERT INTO symbols (id, file_id, name, kind, line_start) VALUES
                 ('Controller.create', 'src', 'create', 'method', 1),
                 ('Service.create', 'src', 'create', 'method', 2),
                 ('audit', 'src', 'audit', 'function', 3),
                 ('respond', 'src', 'respond', 'function', 4),
                 ('OrderRepo', 'src', 'OrderRepo', 'interface', 5),
                 ('Memory', 'src', 'MemoryRepo', 'class', 6),
                 ('Memory.save', 'src', 'save', 'method', 7),
                 ('Sql', 'src', 'SqlRepo', 'class', 8),
                 ('Sql.save', 'src', 'save', 'method', 9),
                 ('write', 'src', 'write', 'function', 10),
                 ('Fake', 'spec', 'FakeRepo', 'class', 1),
                 ('Fake.save', 'spec', 'save', 'method', 2),
                 ('record', 'spec', 'record', 'function', 3);
             INSERT INTO edges (id, source_id, target_id, kind, line) VALUES
                 ('c1', 'Memory', 'Memory.save', 'contains', 7),
                 ('c2', 'Sql', 'Sql.save', 'contains', 9),
                 ('c3', 'Fake', 'Fake.save', 'contains', 2),
                 ('e1', 'Controller.create', 'Service.create', 'calls', 1),
                 ('e2', 'Controller.create', 'respond', 'calls', 2),
                 ('e3', 'Service.create', 'audit', 'calls', 3),
                 ('e4', 'Memory.save', 'write', 'calls', 7),
                 ('e5', 'Fake.save', 'record', 'calls', 2);
             INSERT INTO inferred_links VALUES
                 ('Service.create', 2, 10, 'save', 'Fake.save', 'OrderRepo', 'Fake'),
                 ('Service.create', 2, 10, 'save', 'Memory.save', 'OrderRepo', 'Memory'),
                 ('Service.create', 2, 10, 'save', 'Sql.save', 'OrderRepo', 'Sql');",
        )
        .expect("shop rows");
        conn.execute_batch(extra).expect("extra rows");
        conn
    }

    fn precise(conn: &Connection, max_depth: i64) -> Flow {
        trace_flow_opts(conn, "create", max_depth, Some("Controller.create"))
    }

    /// Each step as "indent id < parent id" plus its marks.
    fn outline(flow: &Flow) -> Vec<String> {
        flow.chain
            .iter()
            .map(|node| {
                let indent = "  ".repeat(usize::try_from(node.depth).expect("depth"));
                let parent = node.parent_id.as_deref().unwrap_or("-");
                let inferred = if node.inferred { " inferred" } else { "" };
                let reason = node.reason.as_deref().unwrap_or("");
                let test = if node.test { " [test]" } else { "" };
                format!("{indent}{} < {parent}{inferred} {reason}{test}", node.id)
                    .trim_end()
                    .to_string()
            })
            .collect()
    }

    #[test]
    fn inferred_steps_stand_marked_under_their_caller_and_tests_come_last() {
        let conn = shop("");
        let flow = precise(&conn, 8).with_inferred(&conn, 8).expect("grow");
        assert_eq!(
            outline(&flow),
            [
                "Controller.create < -",
                "  Service.create < Controller.create",
                "    audit < Service.create",
                "    Memory.save < Service.create inferred via OrderRepo, implemented by MemoryRepo",
                "      write < Memory.save inferred",
                "    Sql.save < Service.create inferred via OrderRepo, implemented by SqlRepo",
                "    Fake.save < Service.create inferred via OrderRepo, implemented by FakeRepo [test]",
                "  respond < Controller.create",
            ]
        );
        let numbers: Vec<usize> = flow.chain.iter().map(|node| node.seq).collect();
        assert_eq!(numbers, [0, 1, 2, 3, 4, 5, 6, 7]);

        let shallow = precise(&conn, 2).with_inferred(&conn, 2).expect("grow");
        assert!(shallow.chain.iter().all(|node| node.id != "write"));
        assert!(shallow.chain.iter().any(|node| node.id == "Memory.save"));
    }

    #[test]
    fn precise_trace_ignores_inferred_links() {
        let flow = precise(&shop(""), 8);
        let mut ids: Vec<&str> = flow.chain.iter().map(|node| node.id.as_str()).collect();
        ids.sort_unstable();
        assert_eq!(
            ids,
            ["Controller.create", "Service.create", "audit", "respond"]
        );
    }

    #[test]
    fn a_step_a_precise_path_reaches_is_never_marked() {
        // The precise path to `Memory.save` is longer than the inferred one.
        let conn = shop(
            "INSERT INTO symbols (id, file_id, name, kind, line_start) VALUES
                 ('flush', 'src', 'flush', 'function', 20);
             INSERT INTO edges (id, source_id, target_id, kind, line) VALUES
                 ('p1', 'respond', 'flush', 'calls', 4),
                 ('p2', 'flush', 'Memory.save', 'calls', 20),
                 ('p3', 'Sql.save', 'audit', 'calls', 9);",
        );
        let flow = precise(&conn, 8).with_inferred(&conn, 8).expect("grow");
        assert_eq!(
            outline(&flow),
            [
                "Controller.create < -",
                "  Service.create < Controller.create",
                "    audit < Service.create",
                "    Sql.save < Service.create inferred via OrderRepo, implemented by SqlRepo",
                "    Fake.save < Service.create inferred via OrderRepo, implemented by FakeRepo [test]",
                "  respond < Controller.create",
                "    flush < respond",
                "      Memory.save < flush",
                "        write < Memory.save",
            ]
        );
    }

    #[test]
    fn a_cut_precise_trace_gets_no_marks() {
        let conn = shop(
            "WITH RECURSIVE seq(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM seq WHERE i < 60)
             INSERT INTO symbols (id, file_id, name, kind)
                 SELECT 'n' || i, 'src', 'n' || i, 'function' FROM seq;
             WITH RECURSIVE seq(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM seq WHERE i < 60)
             INSERT INTO edges (id, source_id, target_id, kind, line)
                 SELECT 'n' || i, 'respond', 'n' || i, 'calls', 4 FROM seq;
             INSERT INTO edges (id, source_id, target_id, kind, line) VALUES
                 ('p1', 'respond', 'Memory.save', 'calls', 5);",
        );
        let flow = precise(&conn, 8).with_inferred(&conn, 8).expect("grow");
        assert!(flow.truncated);
        assert!(flow.chain.iter().all(|node| !node.inferred));
    }
}
