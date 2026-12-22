//! Labelled query files and the resolution of their labels to search hit ids.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use cairn_query::tools_km::Bundle;
use rusqlite::{Connection, params};
use serde::Deserialize;

use super::metrics::Class;

#[derive(Deserialize)]
struct QueryFile {
    fixture: String,
    queries: Vec<RawQuery>,
}

#[derive(Deserialize)]
struct RawQuery {
    id: String,
    query: String,
    relevant: Vec<String>,
    class: Option<String>,
    voter: Option<String>,
}

pub(super) struct QuerySet {
    pub fixture: String,
    pub queries: Vec<Query>,
}

pub(super) struct Query {
    pub id: String,
    pub text: String,
    pub labels: Vec<String>,
    pub class: Option<Class>,
    pub voter: Option<String>,
}

pub(super) fn load(path: &Path) -> Result<QuerySet, String> {
    let text = fs::read_to_string(path).map_err(|err| format!("read {}: {err}", path.display()))?;
    let file: QueryFile =
        serde_json::from_str(&text).map_err(|err| format!("parse {}: {err}", path.display()))?;
    let mut seen = BTreeSet::new();
    let mut queries = Vec::with_capacity(file.queries.len());
    for raw in file.queries {
        let at = |what: &str| format!("{}: query {} {what}", path.display(), raw.id);
        if !seen.insert(raw.id.clone()) {
            return Err(at("is listed twice"));
        }
        if raw.query.trim().is_empty() || raw.relevant.is_empty() {
            return Err(at("needs query text and at least one relevant label"));
        }
        let class = match raw.class.as_deref() {
            None => None,
            Some(name) => {
                Some(Class::parse(name).ok_or_else(|| at(&format!("has unknown class {name}")))?)
            }
        };
        queries.push(Query {
            id: raw.id,
            text: raw.query,
            labels: raw.relevant,
            class,
            voter: raw.voter,
        });
    }
    Ok(QuerySet {
        fixture: file.fixture,
        queries,
    })
}

/// How labels that name nothing in the store are treated.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Strictness {
    /// The committed fixture: every label must name exactly one indexed thing.
    Exact,
    /// A repository report: an unresolved label stays relevant but can never be found.
    Lenient,
}

pub(super) struct Resolved {
    pub relevant: BTreeSet<String>,
    pub unresolved: Vec<String>,
}

/// Map each label to the hit id search shows for it; `code:FILE#NAME` becomes the `sym:` id of
/// the one symbol NAME defined in FILE.
pub(super) fn resolve(
    conn: &Connection,
    bundle: &Bundle,
    query: &Query,
    strictness: Strictness,
) -> Result<Resolved, String> {
    let mut relevant = BTreeSet::new();
    let mut unresolved = Vec::new();
    for label in &query.labels {
        match resolve_label(conn, bundle, label)? {
            Ok(id) => {
                relevant.insert(id);
            }
            Err(why) if strictness == Strictness::Exact => {
                return Err(format!("query {}: label {label} {why}", query.id));
            }
            Err(_) => {
                relevant.insert(label.clone());
                unresolved.push(label.clone());
            }
        }
    }
    Ok(Resolved {
        relevant,
        unresolved,
    })
}

fn resolve_label(
    conn: &Connection,
    bundle: &Bundle,
    label: &str,
) -> Result<Result<String, String>, String> {
    let Some((prefix, rest)) = label.split_once(':') else {
        return Err(format!("label {label} has no layer prefix"));
    };
    let concept_exists = |cid: &str| bundle.root.join(format!("{cid}.md")).is_file();
    let found = |exists: bool, id: String| {
        if exists {
            Ok(id)
        } else {
            Err("names nothing in the fixture bundle".to_string())
        }
    };
    match prefix {
        "code" => {
            let Some((file, name)) = rest.rsplit_once('#') else {
                return Err(format!("code label {label} is not code:FILE#NAME"));
            };
            code_symbol(conn, file, name)
        }
        "doc" => {
            let page = rest.rsplit_once('#').map_or(rest, |(page, _)| page);
            Ok(found(concept_exists(page), label.to_string()))
        }
        "know" | "wiki" | "mem" => Ok(found(concept_exists(rest), label.to_string())),
        other => Err(format!("label {label} has unknown layer prefix {other}")),
    }
}

fn code_symbol(
    conn: &Connection,
    file: &str,
    name: &str,
) -> Result<Result<String, String>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT s.id FROM symbols s JOIN files f ON f.id = s.file_id \
             WHERE f.path = ?1 AND s.name = ?2 ORDER BY s.id",
        )
        .map_err(|err| format!("query symbols: {err}"))?;
    let ids: Vec<String> = stmt
        .query_map(params![file, name], |row| row.get(0))
        .and_then(|rows| rows.collect())
        .map_err(|err| format!("query symbols: {err}"))?;
    Ok(match ids.as_slice() {
        [id] => Ok(format!("sym:{id}")),
        [] => Err("names no indexed symbol".to_string()),
        many => Err(format!("names {} symbols, not exactly one", many.len())),
    })
}
