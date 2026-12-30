//! Module paths: which indexed repo one belongs to, and how it matches file rows.

use rusqlite::Connection;

use super::refs::escape_like;

/// Module argument is ambiguous across repos or empty.
#[derive(Debug, Clone)]
pub struct ModuleResolutionError(pub String);

/// Segment-anchored module-match params: exact, root-anchored, mid-path.
pub fn module_match_params(module_path: &str) -> (String, String, String) {
    let e = escape_like(module_path);
    (
        module_path.to_string(),
        format!("{e}/%"),
        format!("%/{e}/%"),
    )
}

pub fn resolve_module(
    conn: &Connection,
    module_path: &str,
    repo: Option<&str>,
) -> Result<(Option<String>, String), ModuleResolutionError> {
    let module_path = module_path
        .trim_matches('/')
        .trim_start_matches("./")
        .trim_matches('/')
        .to_string();
    if module_path.is_empty() {
        return Err(ModuleResolutionError("module path is empty".into()));
    }
    let repo = match repo {
        Some(r) => Some(r.to_string()),
        None => infer_repo(conn, &module_path)?,
    };
    let normalized = repo
        .as_ref()
        .and_then(|r| module_path.strip_prefix(&format!("{r}/")))
        .unwrap_or(&module_path)
        .to_string();
    Ok((repo, normalized))
}

fn infer_repo(
    conn: &Connection,
    module_path: &str,
) -> Result<Option<String>, ModuleResolutionError> {
    let rows: Vec<(String, Option<String>)> = conn
        .prepare("SELECT id, path FROM repos")
        .and_then(|mut stmt| {
            stmt.query_map([], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
            })?
            .collect::<Result<_, _>>()
        })
        .map_err(|e| ModuleResolutionError(e.to_string()))?;
    let repos: Vec<(String, String)> = rows
        .into_iter()
        .map(|(rid, path)| (rid, path.unwrap_or_default()))
        .collect();
    for (rid, _) in &repos {
        if module_path == rid || module_path.starts_with(&format!("{rid}/")) {
            return Ok(Some(rid.clone()));
        }
    }
    let rooted: Vec<String> = {
        let mut v: Vec<String> = repos
            .iter()
            .filter(|(_, path)| {
                let root = path.trim_end_matches('/');
                !root.is_empty() && root != "." && module_path.starts_with(&format!("{root}/"))
            })
            .map(|(rid, _)| rid.clone())
            .collect();
        v.sort();
        v
    };
    if rooted.len() > 1 {
        return Err(ModuleResolutionError(format!(
            "module '{}' matches multiple repos ({}); pass --repo to pick one",
            module_path,
            rooted.join(", ")
        )));
    }
    if let Some(first) = rooted.first() {
        return Ok(Some(first.clone()));
    }
    let (m0, m1, m2) = module_match_params(module_path);
    let rows: Vec<String> = conn
        .prepare(
            "SELECT DISTINCT repo_id FROM files \
             WHERE (path = ? OR path LIKE ? ESCAPE '\\' OR path LIKE ? ESCAPE '\\')",
        )
        .and_then(|mut stmt| {
            stmt.query_map(rusqlite::params![m0, m1, m2], |r| r.get::<_, String>(0))?
                .collect::<Result<_, _>>()
        })
        .map_err(|e| ModuleResolutionError(e.to_string()))?;
    if rows.len() > 1 {
        let mut candidates = rows;
        candidates.sort();
        return Err(ModuleResolutionError(format!(
            "module '{}' exists in multiple repos ({}); pass --repo to pick one",
            module_path,
            candidates.join(", ")
        )));
    }
    if let Some(only) = rows.first() {
        return Ok(Some(only.clone()));
    }
    let segment: Vec<String> = {
        let mut v: Vec<String> = repos
            .iter()
            .map(|(rid, _)| rid.clone())
            .filter(|rid| {
                rid != module_path && format!("/{module_path}/").contains(&format!("/{rid}/"))
            })
            .collect();
        v.sort();
        v
    };
    if segment.len() > 1 {
        return Err(ModuleResolutionError(format!(
            "module '{}' matches multiple repos ({}); pass --repo to pick one",
            module_path,
            segment.join(", ")
        )));
    }
    if let Some(first) = segment.first() {
        return Ok(Some(first.clone()));
    }
    if repos.len() == 1 {
        return Ok(Some(repos[0].0.clone()));
    }
    Ok(None)
}
