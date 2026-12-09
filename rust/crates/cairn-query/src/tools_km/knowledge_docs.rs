//! Knowledge document store: ids, add, list, status transitions, delete.

use rusqlite::Connection;
use yaml_rust2::Yaml;
use yaml_rust2::yaml::Hash;

use super::bundle::{Bundle, resolve_lenient};
use super::concept::{Concept, str_list_yaml, str_of};
use super::memory::set_ext;
use super::util::{
    ToolError, err, short_hash, slug_segment, slugify, strip_private_data, unique_suffix, ys,
};
use super::workflow::{WorkflowStep, steps_yaml};

/// The path-safe doc_type for knowledge ids: slugified, "general" fallback.
pub fn doc_type_slug(doc_type: &str) -> String {
    let s = slugify(doc_type);
    if s.is_empty() {
        "general".to_string()
    } else {
        s
    }
}

/// The concept id add_document assigns a title/doc_type (or explicit slug).
pub fn doc_concept_id(title: &str, doc_type: &str, slug: Option<&str>) -> String {
    format!(
        "knowledge/{}/{}",
        doc_type_slug(doc_type),
        slug_segment(&strip_private_data(slug.unwrap_or(title)))
    )
}

/// The concept id `add_document_with_slug` stores a title under: the derived id,
/// or that id plus the title hash when a different title already owns it (the
/// case for titles whose truncated slugs coincide).
pub fn resolve_doc_concept_id(
    bundle: &Bundle,
    title: &str,
    doc_type: &str,
    slug: Option<&str>,
) -> Result<String, ToolError> {
    let base = doc_concept_id(title, doc_type, slug);
    let owned_by_other = |id: &str| matches!(get_document(bundle, id), Ok(Some(c)) if c.title.as_deref() != Some(title));
    if !owned_by_other(&base) {
        return Ok(base);
    }
    let hashed = format!(
        "{}-{}",
        base.trim_end_matches('-'),
        short_hash(&strip_private_data(slug.unwrap_or(title)))
    );
    if !owned_by_other(&hashed) {
        return Ok(hashed);
    }
    Ok(format!("{hashed}-{}", unique_suffix()))
}

/// Normalize a doc id to its bare bundle-relative concept id.
pub fn normalize_doc_id(bundle: &Bundle, concept_id: &str) -> String {
    let cid = concept_id.strip_suffix(".md").unwrap_or(concept_id);
    let resolved = resolve_lenient(&bundle.root.join(format!("{cid}.md")));
    match resolved.strip_prefix(resolve_lenient(&bundle.root)) {
        Ok(rel) => {
            let rel = rel.to_string_lossy().replace('\\', "/");
            rel.strip_suffix(".md").unwrap_or(&rel).to_string()
        }
        Err(_) => cid.to_string(),
    }
}

pub(super) fn refuse_out_of_namespace(
    bundle: &Bundle,
    doc_id: &str,
    concept: Option<&Concept>,
) -> Result<(), ToolError> {
    let resolved = match concept {
        Some(c) => normalize_doc_id(bundle, &c.concept_id),
        None => {
            let resolved = normalize_doc_id(bundle, doc_id);
            match bundle.validate_concept_path(&resolved) {
                Err(_) => return Ok(()),
                Ok(p) if !p.exists() => return Ok(()),
                Ok(_) => resolved,
            }
        }
    };
    if resolved == "knowledge" || resolved.starts_with("knowledge/") {
        return Ok(());
    }
    err(format!(
        "Refused: '{doc_id}' resolves to '{resolved}', outside the knowledge/ namespace. \
         The knowledge store only manages knowledge/ concepts (compass/wiki/memory documents \
         cannot be modified or deleted through it)."
    ))
}

/// Redact, normalize, and store one document; return its concept id.
#[allow(clippy::too_many_arguments)]
pub fn add_document(
    bundle: &Bundle,
    title: &str,
    body: &str,
    doc_type: &str,
    tags: Vec<String>,
    affects_modules: Vec<String>,
    affects_repos: Vec<String>,
    resource: Option<&str>,
    owner: Option<&str>,
    epic_link: Option<&str>,
    steps: Option<Vec<WorkflowStep>>,
    description: Option<&str>,
    doc_source: &str,
) -> Result<String, ToolError> {
    add_document_with_slug(
        bundle,
        title,
        body,
        doc_type,
        tags,
        affects_modules,
        affects_repos,
        resource,
        owner,
        epic_link,
        steps,
        description,
        doc_source,
        None,
        None,
        None,
    )
}

/// `add_document` with an explicit slug override (import dedupe path).
#[allow(clippy::too_many_arguments)]
pub fn add_document_with_slug(
    bundle: &Bundle,
    title: &str,
    body: &str,
    doc_type: &str,
    tags: Vec<String>,
    affects_modules: Vec<String>,
    affects_repos: Vec<String>,
    resource: Option<&str>,
    owner: Option<&str>,
    epic_link: Option<&str>,
    steps: Option<Vec<WorkflowStep>>,
    description: Option<&str>,
    doc_source: &str,
    slug: Option<&str>,
    relationships: Option<&[Yaml]>,
    verified_refs: Option<&[(String, String)]>,
) -> Result<String, ToolError> {
    let title = strip_private_data(title);
    let body = strip_private_data(body);
    let description = description.map(strip_private_data);
    let resource = resource.map(strip_private_data);
    let owner = owner.map(strip_private_data);
    let epic_link = epic_link.map(strip_private_data);
    let scrub = |items: Vec<String>| -> Vec<String> {
        items.iter().map(|item| strip_private_data(item)).collect()
    };
    let tags = scrub(tags);
    let affects_modules = scrub(affects_modules);
    let affects_repos = scrub(affects_repos);
    let steps = steps.map(|steps| -> Vec<WorkflowStep> {
        steps
            .into_iter()
            .map(|step| WorkflowStep {
                name: step.name.map(|s| strip_private_data(&s)),
                description: step.description.map(|d| strip_private_data(&d)),
                symbol: step.symbol.map(|s| strip_private_data(&s)),
                file: step.file.map(|f| strip_private_data(&f)),
            })
            .collect()
    });
    let _lock = bundle.lock()?;
    let concept_id = resolve_doc_concept_id(bundle, &title, doc_type, slug)?;

    let mut extensions: Vec<(String, Yaml)> = vec![
        ("tier".into(), ys("asserted")),
        ("doc_status".into(), ys("active")),
        ("doc_owner".into(), ys(owner.as_deref().unwrap_or(""))),
        ("doc_source".into(), ys(doc_source)),
        ("epic_link".into(), ys(epic_link.as_deref().unwrap_or(""))),
        ("affects_modules".into(), str_list_yaml(&affects_modules)),
        ("affects_repos".into(), str_list_yaml(&affects_repos)),
    ];
    if let Some(steps) = &steps {
        extensions.push(("steps".into(), steps_yaml(steps)));
    }
    if let Some(relationships) = relationships
        && !relationships.is_empty()
    {
        extensions.push((
            "relates_to".into(),
            Yaml::Array(crate::tasks::normalize_relationships(Some(&Yaml::Array(
                relationships.to_vec(),
            )))),
        ));
    }
    if let Some(verified) = verified_refs.filter(|refs| !refs.is_empty()) {
        extensions.push(("verified".into(), verified_yaml(verified)));
    }

    let mut concept = Concept {
        type_: format!("Knowledge-{doc_type}"),
        title: Some(title.clone()),
        description: Some(description.unwrap_or_else(|| title.clone())),
        resource,
        tags,
        concept_id: concept_id.clone(),
        body,
        extensions,
        ..Default::default()
    };
    // Re-adding a document replaces the same-title document in place.
    bundle.write_concept(&mut concept)?;
    Ok(concept_id)
}

/// The OKF `verified` family rows for doc->code refs.
fn verified_yaml(refs: &[(String, String)]) -> Yaml {
    Yaml::Array(
        refs.iter()
            .map(|(ref_, kind)| {
                let mut h = Hash::new();
                h.insert(ys("ref"), ys(ref_.clone()));
                h.insert(ys("kind"), ys(kind.clone()));
                h.insert(ys("verified"), Yaml::Boolean(true));
                Yaml::Hash(h)
            })
            .collect(),
    )
}

/// List knowledge documents, optionally filtered by type/status/tag.
pub fn list_documents(
    bundle: &Bundle,
    doc_type: Option<&str>,
    status: Option<&str>,
    tag: Option<&str>,
) -> Vec<Concept> {
    let prefix = doc_type.map_or_else(|| "knowledge/".to_string(), |t| format!("knowledge/{t}/"));
    let mut out = Vec::new();
    for cid in bundle.list_concepts(Some(&prefix)) {
        let Ok(concept) = bundle.read_concept(&cid) else {
            continue;
        };
        if status.is_some_and(|status| concept.ext_str("doc_status") != Some(status)) {
            continue;
        }
        if tag.is_some_and(|tag| !concept.tags.iter().any(|t| t == tag)) {
            continue;
        }
        out.push(concept);
    }
    out
}

/// Read a knowledge document by concept_id.
pub fn get_document(bundle: &Bundle, doc_id: &str) -> Result<Option<Concept>, ToolError> {
    Ok(bundle.read_concept(doc_id).ok())
}

pub const DOC_STATUSES: &[&str] = &["active", "superseded", "archived"];

/// Apply a forward-only status transition and return success.
pub fn update_status(bundle: &Bundle, doc_id: &str, new_status: &str) -> Result<bool, ToolError> {
    if !DOC_STATUSES.contains(&new_status) {
        return Ok(false);
    }
    if !bundle.root.exists() {
        return Ok(false);
    }
    let _lock = bundle.lock()?;
    let concept = get_document(bundle, doc_id)?;
    refuse_out_of_namespace(bundle, doc_id, concept.as_ref())?;
    let Some(mut concept) = concept else {
        return Ok(false);
    };
    let current = concept
        .ext_str("doc_status")
        .unwrap_or("active")
        .to_string();
    let (Some(ni), Some(ci)) = (
        DOC_STATUSES.iter().position(|s| *s == new_status),
        DOC_STATUSES.iter().position(|s| *s == current),
    ) else {
        return Ok(false);
    };
    if ni < ci {
        return Ok(false);
    }
    set_ext(&mut concept.extensions, "doc_status", ys(new_status));
    bundle.write_concept(&mut concept)?;
    Ok(true)
}

/// Delete a document's DB rows, file, and orphaned doc-link tasks without committing.
pub fn delete_document(
    bundle: &Bundle,
    doc_id: &str,
    conn: Option<&Connection>,
    unlink: bool,
) -> Result<bool, ToolError> {
    let _lock = bundle.lock()?;
    let concept = get_document(bundle, doc_id)?;
    refuse_out_of_namespace(bundle, doc_id, concept.as_ref())?;
    let effective = concept
        .map(|c| c.concept_id)
        .unwrap_or_else(|| doc_id.to_string());
    let file_path = match bundle.validate_concept_path(&effective) {
        Ok(p) => p,
        Err(_) => return Ok(false),
    };
    if !file_path.exists() {
        return Ok(false);
    }
    let rel_id = normalize_doc_id(bundle, &effective);
    if let Some(conn) = conn {
        conn.execute(
            "DELETE FROM knowledge_embeddings WHERE doc_id = ?",
            rusqlite::params![rel_id],
        )
        .map_err(|e| ToolError(e.to_string()))?;
        for (sql, params) in [
            (
                "DELETE FROM knowledge_edges WHERE doc_id = ? OR related_id = ?",
                vec![rel_id.as_str(), rel_id.as_str()],
            ),
            (
                "DELETE FROM knowledge_doc_refs WHERE doc_id = ?",
                vec![rel_id.as_str()],
            ),
        ] {
            if let Err(e) = conn.execute(sql, rusqlite::params_from_iter(params))
                && !e.to_string().contains("no such table")
            {
                return Err(ToolError(e.to_string()));
            }
        }
    }
    if unlink {
        std::fs::remove_file(&file_path).map_err(|e| ToolError(e.to_string()))?;
        drop_doc_link_tasks_for_member(bundle, &rel_id)?;
    }
    Ok(true)
}

/// Mark pending doc-link tasks naming `member_id` dropped and remove their claim markers, under the bundle lock.
pub(super) fn drop_doc_link_tasks_for_member(
    bundle: &Bundle,
    member_id: &str,
) -> Result<(), ToolError> {
    let _guard = bundle.lock()?;
    for cid in bundle.list_concepts(Some("_tasks/")) {
        if cid.ends_with(".result") {
            continue;
        }
        let Ok(mut concept) = bundle.read_concept(&cid) else {
            continue;
        };
        if concept.type_ != "Task"
            || !concept
                .ext_str("task_kind")
                .unwrap_or("")
                .starts_with("doc-link")
        {
            continue;
        }
        let status = concept
            .status
            .clone()
            .unwrap_or_else(|| concept.ext_str("status").unwrap_or("pending").to_string());
        if status != "pending" && status != "in-progress" {
            continue;
        }
        let has_member = match concept.ext("facts") {
            Some(Yaml::Hash(facts)) => match facts.get(&ys("members")) {
                Some(Yaml::Array(items)) => items.iter().any(|item| {
                    str_of(Some(item)).is_some_and(|m| normalize_doc_id(bundle, &m) == member_id)
                }),
                _ => false,
            },
            _ => false,
        };
        if !has_member {
            continue;
        }
        concept.status = Some("dropped".to_string());
        concept.extensions.retain(|(k, _)| k != "status");
        concept.concept_id = cid.clone();
        let _ = bundle.write_concept(&mut concept);
        if let Some(task_id) = cid.rsplit('/').next() {
            let marker = bundle.root.join(format!("_tasks/{task_id}.claim"));
            let _ = std::fs::remove_file(marker);
        }
    }
    Ok(())
}
