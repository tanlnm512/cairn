//! What an entry of the knowledge graph is, and the accepted links its file holds.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use yaml_rust2::yaml::Hash;
use yaml_rust2::{Yaml, YamlLoader};

use super::bundle::{Bundle, DOCUMENT_PAGES_PREFIX};
use super::concept::Concept;
use super::link_review::LinkReview;
use super::memory::{rel_cid, set_ext};
use super::memory_search::memory_is_current;
use super::util::{ToolError, format_iso_utc, ys};

const ARCHIVED_PREFIX: &str = "memory/archived/";
const MEMORY_PREFIXES: &[&str] = &["memory/raw/", "memory/tribal/", ARCHIVED_PREFIX];
/// Concept-id prefixes of promoted memories, which live beside the guides
/// they are not.
const PROMOTED_MEMORY_PREFIXES: &[&str] = &["compass/promoted-", "wiki/features/promoted-"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    Document,
    Knowledge,
    Memory,
    Promoted,
}

/// True for a promoted memory's concept id, relative or absolute.
pub fn is_promoted_memory(concept_id: &str) -> bool {
    // Callers ask this for every word of a text.
    if !concept_id.contains("promoted-") {
        return false;
    }
    let id = concept_id.strip_suffix(".md").unwrap_or(concept_id);
    PROMOTED_MEMORY_PREFIXES.iter().any(|prefix| {
        id.strip_prefix(prefix).is_some_and(|rest| !rest.is_empty())
            || id
                .split_once(&format!("/{prefix}"))
                .is_some_and(|(_, rest)| !rest.is_empty())
    })
}

/// The kind of the entry an id names; None for every other concept.
pub fn entry_kind(id: &str) -> Option<EntryKind> {
    if id.starts_with(DOCUMENT_PAGES_PREFIX) {
        Some(EntryKind::Document)
    } else if id.starts_with("knowledge/") {
        Some(EntryKind::Knowledge)
    } else if MEMORY_PREFIXES.iter().any(|prefix| id.starts_with(prefix)) {
        Some(EntryKind::Memory)
    } else if is_promoted_memory(id) {
        Some(EntryKind::Promoted)
    } else {
        None
    }
}

/// True for an entry that is not archived, not replaced and not expired at `now_key`.
pub fn is_current_entry(id: &str, concept: &Concept, now_key: &str) -> bool {
    entry_kind(id).is_some()
        && !id.starts_with(ARCHIVED_PREFIX)
        && !matches!(
            concept.ext_str("doc_status"),
            Some("superseded" | "archived")
        )
        && memory_is_current(concept, now_key)
}

/// "document", the document type, or "memory, TYPE".
pub fn kind_label(id: &str, concept: &Concept) -> String {
    match entry_kind(id) {
        Some(EntryKind::Document) => "document".to_string(),
        Some(EntryKind::Memory | EntryKind::Promoted) => format!(
            "memory, {}",
            concept.ext_str("memory_type").unwrap_or("decision")
        ),
        Some(EntryKind::Knowledge) | None => concept
            .type_
            .strip_prefix("Knowledge-")
            .unwrap_or(&concept.type_)
            .to_string(),
    }
}

pub fn mirror_relation(relation: &str) -> &'static str {
    match relation {
        "supersedes" => "superseded-by",
        "superseded-by" => "supersedes",
        "references" => "references",
        _ => "relates-to",
    }
}

/// Normalized relationship entries, deduped first-wins.
pub fn normalize_relationships(entries: Option<&Yaml>) -> Vec<Yaml> {
    let items: Vec<Yaml> = match entries {
        Some(Yaml::Array(items)) => items.clone(),
        Some(Yaml::Hash(_)) | None => Vec::new(),
        Some(single) => vec![single.clone()],
    };
    let mut out: Vec<Yaml> = Vec::new();
    for item in items {
        normalize_entry(&item, &mut out);
    }
    let mut seen = HashSet::new();
    out.into_iter()
        .filter(|entry| seen.insert(link_key(entry)))
        .collect()
}

pub(crate) fn hash_str<'a>(entry: &'a Yaml, key: &str) -> Option<&'a str> {
    match entry {
        Yaml::Hash(h) => match h.get(&ys(key)) {
            Some(Yaml::String(s)) => Some(s),
            _ => None,
        },
        _ => None,
    }
}

fn link_key(entry: &Yaml) -> (String, String, String) {
    let field = |key| hash_str(entry, key).unwrap_or_default().to_string();
    (field("concept_id"), field("relation"), field("kind"))
}

/// A flow value stored as text ("['a','b']"); a bare concept id is none.
fn parse_flow(text: &str) -> Option<Yaml> {
    if !text.trim_start().starts_with(['[', '{', '"', '\'']) {
        return None;
    }
    let docs = YamlLoader::load_from_str(text).ok()?;
    Some(docs.into_iter().next().unwrap_or(Yaml::Null))
}

fn id_text(value: &Yaml) -> String {
    match value {
        Yaml::String(s) | Yaml::Real(s) => s.clone(),
        Yaml::Integer(i) => i.to_string(),
        Yaml::Boolean(b) => crate::textfmt::title_bool(*b).into(),
        _ => String::new(),
    }
}

fn normalize_entry(item: &Yaml, out: &mut Vec<Yaml>) {
    let unwrapped = match item {
        Yaml::String(s) => parse_flow(s),
        _ => None,
    };
    match unwrapped.as_ref().unwrap_or(item) {
        Yaml::Hash(h) => {
            let Some(concept_id) = h.get(&ys("concept_id")) else {
                return;
            };
            if id_text(concept_id).is_empty() {
                return;
            }
            let mut entry = h.clone();
            if !entry.contains_key(&ys("relation")) {
                entry.insert(ys("relation"), ys("relates-to"));
            }
            let default_kind = match entry.get(&ys("kind")) {
                None => true,
                Some(Yaml::String(s)) => s.is_empty(),
                Some(Yaml::Null) => true,
                Some(Yaml::Boolean(false)) => true,
                _ => false,
            };
            if default_kind {
                entry.insert(ys("kind"), ys("extracted"));
            }
            out.push(Yaml::Hash(entry));
        }
        Yaml::Array(items) => {
            for sub in items {
                normalize_entry(sub, out);
            }
        }
        Yaml::Null => {}
        other => {
            let concept_id = id_text(other).trim().to_string();
            if concept_id.is_empty() {
                return;
            }
            let mut entry = Hash::new();
            entry.insert(ys("concept_id"), ys(concept_id));
            entry.insert(ys("relation"), ys("relates-to"));
            entry.insert(ys("kind"), ys("extracted"));
            out.push(Yaml::Hash(entry));
        }
    }
}

/// The `relates_to` items as the file writes them.
fn written_links(concept: &Concept) -> Vec<Yaml> {
    match concept.ext("relates_to") {
        None | Some(Yaml::Null) => Vec::new(),
        Some(Yaml::Array(items)) => items.clone(),
        Some(single) => vec![single.clone()],
    }
}

fn accepted_links(concept: &Concept) -> Vec<Yaml> {
    normalize_relationships(Some(&Yaml::Array(written_links(concept))))
        .into_iter()
        .filter(|link| hash_str(link, "kind") == Some("inferred"))
        .collect()
}

fn accepted_link(target: &str, relation: &str, reason: &str) -> Yaml {
    let mut link = Hash::new();
    link.insert(ys("concept_id"), ys(target));
    link.insert(ys("relation"), ys(relation));
    link.insert(ys("kind"), ys("inferred"));
    if !reason.is_empty() {
        link.insert(ys("reason"), ys(reason));
    }
    Yaml::Hash(link)
}

fn add_link(concept: &mut Concept, link: Yaml) {
    let mut links = written_links(concept);
    let known = normalize_relationships(Some(&Yaml::Array(links.clone())));
    if known.iter().any(|other| link_key(other) == link_key(&link)) {
        return;
    }
    links.push(link);
    set_ext(&mut concept.extensions, "relates_to", Yaml::Array(links));
}

/// A file without a time of its own would be stamped "now" by the next write.
fn keep_file_time(concept: &mut Concept, file: &Path) {
    if concept.timestamp.is_none()
        && let Ok(modified) = file.metadata().and_then(|meta| meta.modified())
        && let Ok(since_epoch) = modified.duration_since(UNIX_EPOCH)
    {
        concept.timestamp = Some(format_iso_utc(since_epoch.as_secs() as i64));
    }
}

/// Add an accepted link to a concept that is about to be written.
pub fn accept_link(concept: &mut Concept, target: &str, relation: &str, reason: &str) {
    // A concept as read still has its file path as id.
    let file = PathBuf::from(format!("{}.md", concept.concept_id));
    if file.is_absolute() {
        keep_file_time(concept, &file);
    }
    add_link(concept, accepted_link(target, relation, reason));
}

/// Carry the accepted links of `old` over to the version that replaces its file.
pub fn keep_accepted_links(new: &mut Concept, old: &Concept) {
    for link in accepted_links(old) {
        add_link(new, link);
    }
}

fn linked_id(bundle: &Bundle, id: &str) -> String {
    rel_cid(bundle, id.strip_suffix(".md").unwrap_or(id))
}

/// Parse an entry only when its text holds one of `ids`, so a pass over all entries stays cheap.
fn read_if_naming(bundle: &Bundle, id: &str, ids: &[String]) -> Option<(Concept, PathBuf)> {
    let file = bundle.concept_file(id).ok()?;
    let text = std::fs::read_to_string(&file).ok()?;
    ids.iter()
        .any(|named| text.contains(named.as_str()))
        .then(|| (Concept::from_text(&text, id.to_string()), file))
}

/// Give a new revision or a merged memory the accepted links of the entries it replaces.
pub(crate) fn inherit_accepted_links(
    bundle: &Bundle,
    new: &mut Concept,
    replaced: &[String],
) -> Result<(), ToolError> {
    let replaced: Vec<String> = replaced.iter().map(|id| linked_id(bundle, id)).collect();
    let own = rel_cid(bundle, &new.concept_id);
    for id in &replaced {
        if !bundle.concept_file(id)?.is_file() {
            continue;
        }
        for link in accepted_links(&bundle.read_concept(id)?) {
            let target = linked_id(bundle, hash_str(&link, "concept_id").unwrap_or_default());
            if target != own && !replaced.contains(&target) {
                add_link(new, link);
            }
        }
    }
    // An accepted link stands in one file only, which may be the other entry's.
    for other in bundle.list_concepts(None) {
        if other == own || replaced.contains(&other) || entry_kind(&other).is_none() {
            continue;
        }
        let Some((concept, _)) = read_if_naming(bundle, &other, &replaced) else {
            continue;
        };
        for link in accepted_links(&concept) {
            let target = linked_id(bundle, hash_str(&link, "concept_id").unwrap_or_default());
            if replaced.contains(&target) {
                let relation = mirror_relation(hash_str(&link, "relation").unwrap_or_default());
                let reason = hash_str(&link, "reason").unwrap_or_default();
                add_link(new, accepted_link(&other, relation, reason));
            }
        }
    }
    Ok(())
}

fn rename_in(bundle: &Bundle, value: &mut Yaml, old_id: &str, new_id: &str) -> bool {
    match value {
        Yaml::String(text) => {
            if let Some(mut parsed) = parse_flow(text) {
                let changed = rename_in(bundle, &mut parsed, old_id, new_id);
                if changed {
                    *value = parsed;
                }
                changed
            } else if linked_id(bundle, text) == old_id {
                *text = new_id.to_string();
                true
            } else {
                false
            }
        }
        Yaml::Array(items) => items.iter_mut().fold(false, |changed, item| {
            rename_in(bundle, item, old_id, new_id) | changed
        }),
        Yaml::Hash(link) => link
            .get_mut(&ys("concept_id"))
            .is_some_and(|id| rename_in(bundle, id, old_id, new_id)),
        _ => false,
    }
}

/// A file written during a run may name one moved memory by both of its ids.
fn drop_repeated_links(value: &mut Yaml) {
    if let Yaml::Array(items) = value {
        let mut seen = HashSet::new();
        items.retain(|item| seen.insert(item.clone()));
    }
}

/// Point the entry files and the review list at the new ids of moved entries, given as (old, new).
pub(crate) fn relink_moved_entries(
    bundle: &Bundle,
    moves: &[(String, String)],
) -> Result<(), ToolError> {
    let _lock = bundle.lock()?;
    let old: Vec<String> = moves.iter().map(|(old_id, _)| old_id.clone()).collect();
    for id in bundle.list_concepts(None) {
        // unreviewed memories are no entries but may name a moved one
        if entry_kind(&id).is_none() && !id.starts_with("memory/") {
            continue;
        }
        let Some((mut concept, file)) = read_if_naming(bundle, &id, &old) else {
            continue;
        };
        let mut changed = false;
        for (key, value) in &mut concept.extensions {
            if matches!(
                key.as_str(),
                "relates_to" | "memory_supersedes" | "memory_superseded_by"
            ) {
                for (old_id, new_id) in moves {
                    changed |= rename_in(bundle, value, old_id, new_id);
                }
                if changed && key == "relates_to" {
                    drop_repeated_links(value);
                }
            }
        }
        if changed {
            keep_file_time(&mut concept, &file);
            bundle.write_concept(&mut concept)?;
        }
    }
    // The entry has moved already, so a list that cannot be read must not fail the move.
    match LinkReview::load(bundle) {
        Ok(mut review) => {
            for (old_id, new_id) in moves {
                review.rename(old_id, new_id);
            }
            review.save(bundle)?;
        }
        Err(e) => eprintln!("Warning: {e}"),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bundle() -> (tempfile::TempDir, Bundle) {
        let dir = tempfile::tempdir().expect("tempdir");
        let bundle = Bundle::new(dir.path());
        (dir, bundle)
    }

    fn write(bundle: &Bundle, id: &str, frontmatter: &str) {
        let path = bundle.root.join(format!("{id}.md"));
        std::fs::create_dir_all(path.parent().expect("parent")).expect("folder");
        std::fs::write(path, format!("---\ntype: T\n{frontmatter}---\n\nbody\n")).expect("write");
    }

    fn links(concept: &Concept) -> Vec<[String; 4]> {
        normalize_relationships(concept.ext("relates_to"))
            .iter()
            .map(|link| {
                ["concept_id", "relation", "kind", "reason"]
                    .map(|key| hash_str(link, key).unwrap_or_default().to_string())
            })
            .collect()
    }

    fn row(values: [&str; 4]) -> [String; 4] {
        values.map(str::to_string)
    }

    #[test]
    fn only_the_listed_places_hold_entries() {
        let kinds = [
            ("wiki/documents/a", Some(EntryKind::Document)),
            ("knowledge/spec/a", Some(EntryKind::Knowledge)),
            ("memory/raw/a", Some(EntryKind::Memory)),
            ("memory/tribal/a", Some(EntryKind::Memory)),
            ("memory/archived/a", Some(EntryKind::Memory)),
            ("compass/promoted-a", Some(EntryKind::Promoted)),
            ("wiki/features/promoted-a", Some(EntryKind::Promoted)),
            ("memory/drafts/a", None),
            ("memory/pending/a", None),
            ("compass/a", None),
            ("wiki/features/a", None),
            ("tasks/a", None),
        ];
        for (id, kind) in kinds {
            assert_eq!(entry_kind(id), kind, "{id}");
        }
    }

    #[test]
    fn a_rewrite_keeps_accepted_links_and_the_file_time() {
        let (_dir, bundle) = bundle();
        write(
            &bundle,
            "knowledge/spec/a",
            "relates_to: knowledge/spec/b\n",
        );
        let mut old = bundle.read_concept("knowledge/spec/a").expect("read");
        accept_link(&mut old, "knowledge/spec/c", "references", "same rule");
        accept_link(&mut old, "knowledge/spec/c", "references", "said twice");
        assert!(old.timestamp.is_some());

        let mut new = Concept::default();
        keep_accepted_links(&mut new, &old);
        keep_accepted_links(&mut new, &old);

        let accepted = row(["knowledge/spec/c", "references", "inferred", "same rule"]);
        assert_eq!(
            links(&old),
            [
                row(["knowledge/spec/b", "relates-to", "extracted", ""]),
                accepted.clone(),
            ]
        );
        assert_eq!(links(&new), [accepted]);
    }

    #[test]
    fn a_replacing_memory_takes_the_links_of_both_sides_but_none_among_the_replaced() {
        let (_dir, bundle) = bundle();
        write(
            &bundle,
            "memory/tribal/one",
            "relates_to:\n- {concept_id: memory/tribal/two, kind: inferred}\n\
             - {concept_id: knowledge/spec/a, kind: inferred, reason: r}\n",
        );
        write(&bundle, "memory/tribal/two", "");
        write(
            &bundle,
            "knowledge/spec/b",
            "relates_to:\n- {concept_id: memory/tribal/two, relation: supersedes, kind: inferred}\n",
        );

        let mut new = Concept::default();
        let replaced = ["memory/tribal/one", "memory/tribal/two"].map(str::to_string);
        inherit_accepted_links(&bundle, &mut new, &replaced).expect("inherit");

        assert_eq!(
            links(&new),
            [
                row(["knowledge/spec/a", "relates-to", "inferred", "r"]),
                row(["knowledge/spec/b", "superseded-by", "inferred", ""]),
            ]
        );
    }

    #[test]
    fn a_moved_entry_is_renamed_where_files_and_the_review_list_name_it() {
        let (_dir, bundle) = bundle();
        write(
            &bundle,
            "knowledge/spec/a",
            "relates_to:\n- memory/tribal/old\n- {concept_id: memory/tribal/old-2, kind: inferred}\n",
        );
        write(
            &bundle,
            "memory/drafts/d",
            "memory_supersedes: [memory/tribal/old]\nmemory_superseded_by: memory/tribal/old\n",
        );
        let mut review = LinkReview::default();
        review.suggest("memory/tribal/old", "knowledge/spec/a", "relates-to", "r");
        review.save(&bundle).expect("save");

        let moves = [("memory/tribal/old", "memory/raw/new")]
            .map(|(old, new)| (old.to_string(), new.to_string()));
        relink_moved_entries(&bundle, &moves).expect("relink");

        let a = bundle.read_concept("knowledge/spec/a").expect("a");
        let ids: Vec<String> = links(&a).into_iter().map(|[id, ..]| id).collect();
        assert_eq!(ids, ["memory/raw/new", "memory/tribal/old-2"]);
        let d = bundle.read_concept("memory/drafts/d").expect("d");
        assert_eq!(d.ext_str("memory_superseded_by"), Some("memory/raw/new"));
        assert_eq!(
            d.ext("memory_supersedes"),
            Some(&Yaml::Array(vec![ys("memory/raw/new")]))
        );
        assert_eq!(d.body, "body\n");
        let review = LinkReview::load(&bundle).expect("load");
        assert!(review.is_waiting("knowledge/spec/a", "memory/raw/new"));
    }
}
