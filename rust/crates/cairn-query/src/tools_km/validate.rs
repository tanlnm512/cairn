//! OKF conformance and stale-reference validation with successor lookup.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use rusqlite::Connection;
use yaml_rust2::Yaml;

use super::bundle::Bundle;
use super::concept::{Concept, split_frontmatter};
use super::entries::is_promoted_memory;
use super::memory::sql_values;
use super::refs::{
    escape_like, extract_file_refs, extract_symbol_refs, file_exists, path_match_params,
    symbol_exists,
};

/// Check every .md file under the bundle root for OKF conformance.
pub fn check_bundle(root: &Path) -> Vec<String> {
    if !root.is_dir() {
        return vec![format!("Bundle root does not exist: {}", root.display())];
    }
    let bundle = Bundle::new(root);
    let mut errors = Vec::new();
    for cid in bundle.list_concepts(None) {
        let path = root.join(format!("{cid}.md"));
        let rel = format!("{cid}.md");
        match std::fs::read_to_string(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                errors.push(format!("{rel}: File not found: {}", path.display()));
            }
            Err(e) => errors.push(format!("{rel}: Parse error in {}: {e}", path.display())),
            Ok(text) => {
                // A scalar tags value raises inside from_file,
                // so the whole concept reports as a parse error.
                let scalar_tags_error = split_frontmatter(&text).and_then(|(fm, _)| {
                    let tags = fm.iter().find(|(k, _)| k == "tags").map(|(_, v)| v)?;
                    // Falsy scalars count as no tags.
                    match tags {
                        Yaml::Integer(0) | Yaml::Boolean(false) => None,
                        Yaml::Integer(_) => Some("'int' object is not iterable"),
                        Yaml::Real(text) => {
                            let truthy = text.parse::<f64>().is_ok_and(|v| v != 0.0);
                            truthy.then_some("'float' object is not iterable")
                        }
                        Yaml::Boolean(true) => Some("'bool' object is not iterable"),
                        _ => None,
                    }
                });
                if let Some(err) = scalar_tags_error {
                    errors.push(format!("{rel}: Parse error in {}: {err}", path.display()));
                } else {
                    let concept = Concept::from_text(&text, cid.clone());
                    if concept.type_.is_empty() {
                        errors.push(format!("{rel}: Missing required field: type"));
                    }
                }
            }
        }
    }
    errors
}

/// One stale concept report entry.
#[derive(Debug, Clone)]
pub struct StaleConcept {
    pub concept_id: String,
    pub verified: f64,
}

/// Files that no command reads or writes any more.
pub fn is_leftover(concept_id: &str) -> bool {
    let generated_guide = concept_id.starts_with("compass/") && !is_promoted_memory(concept_id);
    generated_guide
        || ["wiki/pages/", "reports/architecture/", "_wiki/", "_tasks/"]
            .iter()
            .any(|folder| concept_id.starts_with(folder))
}

/// Stale-entry report for backtick file/symbol refs: a concept is stale only
/// when it cites at least one ref and some ref is unresolved.
pub fn validate_paths_stale(conn: &Connection, bundle: &Bundle) -> Vec<StaleConcept> {
    let mut stale = Vec::new();
    let mut file_memo: HashMap<String, bool> = HashMap::new();
    let mut sym_memo: HashMap<String, bool> = HashMap::new();
    for cid in bundle.list_concepts(None) {
        if is_leftover(&cid) || bundle.is_document_page(&cid) {
            continue;
        }
        let concept = match bundle.read_concept(&cid) {
            Ok(concept) => concept,
            // Unreadable concepts cannot be verified: report, never drop.
            Err(_) => {
                stale.push(StaleConcept {
                    concept_id: cid,
                    verified: 0.0,
                });
                continue;
            }
        };
        let file_refs = extract_file_refs(&concept.body);
        let symbol_refs = extract_symbol_refs(&concept.body);
        let total = file_refs.len() + symbol_refs.len();
        if total == 0 {
            continue;
        }
        let mut verified = 0usize;
        let mut failed = false;
        for r in &file_refs {
            let ok = match file_memo.get(r) {
                Some(&v) => v,
                None => match file_exists(conn, r) {
                    Ok(v) => {
                        file_memo.insert(r.clone(), v);
                        v
                    }
                    Err(_) => {
                        failed = true;
                        break;
                    }
                },
            };
            if ok {
                verified += 1;
            }
        }
        if !failed {
            for r in &symbol_refs {
                let ok = match sym_memo.get(r) {
                    Some(&v) => v,
                    None => match symbol_exists(conn, r) {
                        Ok(v) => {
                            sym_memo.insert(r.clone(), v);
                            v
                        }
                        Err(_) => {
                            failed = true;
                            break;
                        }
                    },
                };
                if ok {
                    verified += 1;
                }
            }
        }
        let score = if failed {
            0.0
        } else {
            verified as f64 / total as f64
        };
        if score < 1.0 {
            stale.push(StaleConcept {
                concept_id: cid,
                verified: score,
            });
        }
    }
    stale
}

/// Live symbols sharing a dead symbol ref's identity anchors.
fn successor_candidates(conn: &Connection, ref_: &str, file_scope_refs: &[String]) -> Vec<String> {
    let bare = ref_.strip_suffix("()").unwrap_or(ref_);
    let prefix = bare.rsplit_once('.').map(|(p, _)| p).unwrap_or("");
    let mut clauses: Vec<String> = Vec::new();
    let mut params: Vec<String> = Vec::new();
    if !prefix.is_empty() {
        let esc = escape_like(prefix);
        clauses.push(
            "(s.qualified_name LIKE ?1 ESCAPE '\\' OR s.qualified_name LIKE ?2 ESCAPE '\\')".into(),
        );
        params.push(format!("{esc}.%"));
        params.push(format!("%.{esc}.%"));
    }
    let mut scope_clauses: Vec<String> = Vec::new();
    for file_ref in file_scope_refs {
        if !file_exists(conn, file_ref).unwrap_or(false) {
            continue;
        }
        let (p0, p1, p2, p3) = path_match_params(file_ref);
        let base = params.len();
        scope_clauses.push(format!(
            "(f.path = ?{a} OR f.path LIKE ?{b} ESCAPE '\\' \
             OR f.path LIKE ?{c} ESCAPE '\\' OR f.path LIKE ?{d} ESCAPE '\\')",
            a = base + 1,
            b = base + 2,
            c = base + 3,
            d = base + 4
        ));
        params.extend([p0, p1, p2, p3]);
        // Repo-qualified ref (`repo/src/x.py`): validate the remainder within
        // that repo, matching file_exists' bridge arm.
        if let Some((rid, rest)) = file_ref.split_once('/') {
            let (p0, p1, p2, p3) = path_match_params(rest);
            let base = params.len();
            scope_clauses.push(format!(
                "(f.repo_id = ?{a} AND (f.path = ?{b} OR f.path LIKE ?{c} ESCAPE '\\' \
                 OR f.path LIKE ?{d} ESCAPE '\\' OR f.path LIKE ?{e} ESCAPE '\\'))",
                a = base + 1,
                b = base + 2,
                c = base + 3,
                d = base + 4,
                e = base + 5
            ));
            params.push(rid.to_string());
            params.extend([p0, p1, p2, p3]);
        }
    }
    if !scope_clauses.is_empty() {
        clauses.push(format!("({})", scope_clauses.join(" OR ")));
    }
    if clauses.is_empty() {
        return Vec::new();
    }
    let sql = format!(
        "SELECT s.id, s.name, s.qualified_name FROM symbols s \
         JOIN files f ON f.id = s.file_id WHERE {}",
        clauses.join(" AND ")
    );
    let Ok(mut stmt) = conn.prepare(&sql) else {
        return Vec::new();
    };
    let refs = sql_values(&params);
    let Ok(mapped) = stmt.query_map(refs.as_slice(), |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, Option<String>>(2)?,
        ))
    }) else {
        return Vec::new();
    };
    let mut seen_ids: HashSet<String> = HashSet::new();
    let mut identities: Vec<String> = Vec::new();
    for row in mapped.flatten() {
        let (id, name, qualified) = row;
        if seen_ids.insert(id) {
            identities.push(qualified.unwrap_or(name));
        }
    }
    identities
}

/// Successor symbol for a memory body's dead symbol refs, or None.
pub fn resolve_successor(conn: &Connection, body: &str) -> Option<String> {
    let dead: Vec<String> = extract_symbol_refs(body)
        .into_iter()
        .filter(|r| !symbol_exists(conn, r).unwrap_or(false))
        .collect();
    if dead.is_empty() {
        return None;
    }
    let file_refs = extract_file_refs(body);
    let mut links: Vec<String> = Vec::new();
    for ref_ in &dead {
        let candidates = successor_candidates(conn, ref_, &file_refs);
        if candidates.len() == 1 {
            links.push(candidates[0].clone());
        }
    }
    let mut distinct: Vec<String> = Vec::new();
    for l in links {
        if !distinct.contains(&l) {
            distinct.push(l);
        }
    }
    if distinct.len() == 1 {
        distinct.into_iter().next()
    } else {
        None
    }
}
