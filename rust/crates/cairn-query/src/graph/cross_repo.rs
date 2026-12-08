//! Import-namespace cross-repo dependency analysis.

use std::path::Path;

use rusqlite::Connection;

/// Built-in fallback mapping be-workspace import namespaces to repo names.
fn default_namespaces() -> Vec<(String, String)> {
    crate::tools_nav::DEFAULT_REPO_NAMESPACES
        .iter()
        .map(|(ns, owner)| ((*ns).to_string(), (*owner).to_string()))
        .collect()
}

/// The validated `CAIRN_REPO_NAMESPACES` override, None when unset or
/// not a JSON object of non-empty string pairs.
pub fn repo_namespaces_env_raw() -> Option<String> {
    let raw = std::env::var("CAIRN_REPO_NAMESPACES").ok()?;
    let parsed = serde_json::from_str::<serde_json::Value>(&raw).ok()?;
    let usable = parsed.as_object().is_some_and(|o| {
        o.iter()
            .any(|(k, v)| !k.trim().is_empty() && v.as_str().is_some_and(|s| !s.trim().is_empty()))
    });
    if usable { Some(raw) } else { None }
}

/// Resolved namespace map: env override, then cairn.json, then defaults.
pub fn resolve_namespaces(workspace: &Path, env_raw: Option<&str>) -> Vec<(String, String)> {
    let from_json = |value: &serde_json::Value| -> Option<Vec<(String, String)>> {
        let map = value.as_object()?;
        let clean: Vec<(String, String)> = map
            .iter()
            .filter_map(|(k, v)| {
                let vs = v.as_str()?;
                if k.trim().is_empty() || vs.trim().is_empty() {
                    None
                } else {
                    Some((k.clone(), vs.to_string()))
                }
            })
            .collect();
        if clean.is_empty() { None } else { Some(clean) }
    };
    if let Some(raw) = env_raw
        && let Ok(parsed) = serde_json::from_str::<serde_json::Value>(raw)
        && let Some(clean) = from_json(&parsed)
    {
        return clean;
    }
    if let Ok(text) = std::fs::read_to_string(workspace.join("cairn.json"))
        && let Ok(parsed) = serde_json::from_str::<serde_json::Value>(&text)
        && let Some(clean) = parsed.get("repo_namespaces").and_then(from_json)
    {
        return clean;
    }
    default_namespaces()
}

#[derive(Clone, Debug)]
pub struct RepoDep {
    pub repo: String,
    pub evidence: String,
    pub count: i64,
}

#[derive(Clone, Debug, Default)]
pub struct CrossRepoDeps {
    pub dependencies: Vec<RepoDep>,
    pub dependents: Vec<RepoDep>,
    /// Sorted repo ids named but absent from `repos`: the queried repo
    /// and every namespace owner matched as a dependency.
    pub unknown_repos: Vec<String>,
}

/// Dependencies of `repo` via import namespaces, and repos importing its
/// namespaces. Ties keep first-encounter order, then sort by count desc;
/// a dependency's evidence lists every matched namespace of its owner.
pub fn cross_repo_deps(
    conn: &Connection,
    repo: &str,
    namespaces: &[(String, String)],
) -> Result<CrossRepoDeps, rusqlite::Error> {
    // Dependencies: imports in `repo` that resolve to another repo's namespace.
    let mut deps: Vec<(String, Vec<String>, i64)> = Vec::new(); // (owner, evidence, count)
    let mut deps_index: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    let mut stmt = conn.prepare(
        "SELECT imported_path FROM imports WHERE file_id IN \
         (SELECT id FROM files WHERE repo_id = ?)",
    )?;
    let paths: Vec<String> = stmt
        .query_map(rusqlite::params![repo], |r| r.get::<_, String>(0))?
        .collect::<Result<_, _>>()?;
    for path in paths {
        for (ns, owner) in namespaces {
            // Dot boundary: only the exact namespace or a segment extension
            // counts, so "xyz.be.common_extra" never matches "xyz.be.common".
            let ns_dot = format!("{ns}.");
            if (path.as_str() == ns.as_str() || path.starts_with(&ns_dot)) && owner.as_str() != repo
            {
                match deps_index.get(owner) {
                    Some(&i) => {
                        deps[i].2 += 1;
                        let evidence = &mut deps[i].1;
                        if !evidence.contains(ns) {
                            evidence.push(ns.clone());
                        }
                    }
                    None => {
                        deps_index.insert(owner.clone(), deps.len());
                        deps.push((owner.clone(), vec![ns.clone()], 1));
                    }
                }
            }
        }
    }

    // Dependent matching stays in SQL; substr keeps it case-sensitive like
    // the dependencies loop: exact ns or ns-prefix at a dot boundary.
    let my_namespaces: Vec<&String> = namespaces
        .iter()
        .filter(|(_, owner)| owner == repo)
        .map(|(ns, _)| ns)
        .collect();
    let mut dependents: Vec<(String, i64)> = Vec::new();
    let mut dependents_index: std::collections::HashMap<String, usize> =
        std::collections::HashMap::new();
    if !my_namespaces.is_empty() {
        let where_clause: String = my_namespaces
            .iter()
            .map(|_| "(imported_path = ? OR substr(imported_path, 1, ?) = ?)")
            .collect::<Vec<_>>()
            .join(" OR ");
        let sql = format!(
            "SELECT imported_path, repo_id \
             FROM imports JOIN files ON imports.file_id = files.id \
             WHERE files.repo_id != ? AND ({where_clause})"
        );
        let mut params: Vec<Box<dyn rusqlite::ToSql>> = vec![Box::new(repo.to_string())];
        for ns in &my_namespaces {
            params.push(Box::new(ns.to_string()));
            params.push(Box::new((ns.len() + 1) as i64));
            params.push(Box::new(format!("{ns}.")));
        }
        let refs: Vec<&dyn rusqlite::ToSql> = params
            .iter()
            .map(|p| p.as_ref() as &dyn rusqlite::ToSql)
            .collect();
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(refs.as_slice(), |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (_, repo_id) = row?;
            match dependents_index.get(&repo_id) {
                Some(&i) => dependents[i].1 += 1,
                None => {
                    dependents_index.insert(repo_id.clone(), dependents.len());
                    dependents.push((repo_id, 1));
                }
            }
        }
    }

    for (_, evidence, _) in &mut deps {
        evidence.sort();
    }
    let mut dependencies: Vec<RepoDep> = deps
        .into_iter()
        .map(|(repo, evidence, count)| RepoDep {
            repo,
            evidence: evidence.join(", "),
            count,
        })
        .collect();
    dependencies.sort_by_key(|d| std::cmp::Reverse(d.count));
    let mut dependents: Vec<RepoDep> = dependents
        .into_iter()
        .map(|(repo, count)| RepoDep {
            repo,
            evidence: String::new(),
            count,
        })
        .collect();
    dependents.sort_by_key(|d| std::cmp::Reverse(d.count));
    let mut unknown_repos: Vec<String> = Vec::new();
    for id in dependencies
        .iter()
        .map(|d| d.repo.clone())
        .chain(std::iter::once(repo.to_string()))
    {
        if !known_repos(conn, &id)? && !unknown_repos.contains(&id) {
            unknown_repos.push(id);
        }
    }
    unknown_repos.sort();
    Ok(CrossRepoDeps {
        dependencies,
        dependents,
        unknown_repos,
    })
}

fn known_repos(conn: &Connection, repo: &str) -> Result<bool, rusqlite::Error> {
    conn.query_row("SELECT 1 FROM repos WHERE id = ?", [repo], |_| Ok(()))
        .map(|()| true)
        .or_else(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => Ok(false),
            other => Err(other),
        })
}
