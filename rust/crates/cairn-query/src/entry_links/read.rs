//! Read the stored links for symbols and for entries.

use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::{SystemTime, UNIX_EPOCH};

use cairn_store::schema::link_state;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use yaml_rust2::Yaml;

use super::resolve::place;
use super::{CodeLink, EntryLink};
use crate::tools_km::{
    Bundle, Concept, instant_key, is_current_entry, kind_label, mirror_relation, normalize_doc_id,
    normalize_relationships, parse_iso_ts, strip_private_data,
};

/// How many entries the part "Knowledge" lists.
pub const SHOWN_ENTRIES: usize = 5;
const TITLE_CHARS: usize = 80;
/// Raw memories show among the neighbours of an entry only.
const RAW_PREFIX: &str = "memory/raw/";
const ACCEPTED_KIND: &str = "inferred";

/// An entry linked to one of the asked symbols or to its file.
#[derive(Debug, Clone)]
pub struct CodeEntry {
    pub id: String,
    pub title: String,
    pub kind: String,
    /// The qualified name of the symbol, or the path of the file.
    pub target: String,
    pub target_kind: &'static str,
    pub origin: String,
    pub concept: Concept,
}

/// What stands at the other end of a link of an entry.
#[derive(Debug, Clone)]
pub enum Linked {
    Entry { id: String, concept: Box<Concept> },
    Code(CodeLink),
}

#[derive(Debug, Clone)]
pub struct Neighbour {
    pub linked: Linked,
    pub relation: String,
    /// "outgoing" when the entry names the other, "incoming" or "both".
    pub direction: &'static str,
    pub origin: String,
    pub kind: String,
    pub created_at: Option<f64>,
    /// Why an accepted link was accepted, as its file says it.
    pub reason: Option<String>,
}

/// A stored text as the link commands print it: one line, no control characters, no secrets.
pub fn shown(text: &str) -> String {
    let line: String = text
        .chars()
        .filter_map(|c| match c {
            c if c.is_whitespace() => Some(' '),
            c => (!c.is_control()).then_some(c),
        })
        .collect();
    strip_private_data(&line)
}

/// An id stays usable as an argument: only control characters are removed.
pub fn plain(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).collect()
}

struct Definition {
    name: String,
    place: String,
    /// Every qualified name its line carries, also under a second repository.
    qualified: HashSet<String>,
}

fn definition(conn: &Connection, symbol_id: &str) -> rusqlite::Result<Option<Definition>> {
    let found = conn
        .prepare_cached(
            "SELECT s.name, s.line_start, COALESCE(r.path, '.'), f.path \
             FROM symbols s JOIN files f ON f.id = s.file_id \
             LEFT JOIN repos r ON r.id = f.repo_id WHERE s.id = ?1",
        )?
        .query_row([symbol_id], |row| {
            let name: String = row.get(0)?;
            let line: Option<i64> = row.get(1)?;
            Ok((
                name,
                line,
                place(&row.get::<_, String>(2)?, &row.get::<_, String>(3)?),
            ))
        })
        .optional()?;
    let Some((name, line, own_place)) = found else {
        return Ok(None);
    };
    let mut statement = conn.prepare_cached(
        "SELECT COALESCE(r.path, '.'), f.path, COALESCE(NULLIF(s.qualified_name, ''), s.name) \
         FROM symbols s JOIN files f ON f.id = s.file_id \
         LEFT JOIN repos r ON r.id = f.repo_id WHERE s.name = ?1 AND s.line_start IS ?2",
    )?;
    let mut rows = statement.query(params![name, line])?;
    let mut qualified = HashSet::new();
    while let Some(row) = rows.next()? {
        if place(&row.get::<_, String>(0)?, &row.get::<_, String>(1)?) == own_place {
            qualified.insert(row.get(2)?);
        }
    }
    Ok(Some(Definition {
        name,
        place: own_place,
        qualified,
    }))
}

/// The link of one entry that decides where it is listed.
struct Reach {
    of_file: bool,
    symbol_rank: usize,
    target: String,
    origin: String,
}

/// The stored links to one file and to its symbols, each as (entry, origin).
#[derive(Default)]
struct PlaceLinks {
    of_file: Vec<(String, String)>,
    of_symbols: HashMap<String, Vec<(String, String)>>,
    /// The rank under which `of_file` was last offered; a higher one changes nothing.
    file_rank: Option<usize>,
}

fn place_links(conn: &Connection, place: &str) -> rusqlite::Result<PlaceLinks> {
    let mut statement = conn.prepare_cached(
        "SELECT doc_id, target_kind, name, origin FROM knowledge_code_links WHERE path = ?1",
    )?;
    let mut rows = statement.query([place])?;
    let mut links = PlaceLinks::default();
    while let Some(row) = rows.next()? {
        let link = (row.get(0)?, row.get(3)?);
        match row.get::<_, String>(1)?.as_str() {
            "symbol" => links.of_symbols.entry(row.get(2)?).or_default().push(link),
            "file" => links.of_file.push(link),
            _ => {}
        }
    }
    Ok(links)
}

fn keep_first(
    first: &mut BTreeMap<String, Reach>,
    (doc_id, origin): &(String, String),
    (of_file, symbol_rank): (bool, usize),
    target: &str,
) {
    let comes_first = first
        .get(doc_id)
        .is_none_or(|held| (of_file, symbol_rank) < (held.of_file, held.symbol_rank));
    if comes_first {
        let reach = Reach {
            of_file,
            symbol_rank,
            target: target.to_string(),
            origin: origin.clone(),
        };
        first.insert(doc_id.clone(), reach);
    }
}

/// The first link of each entry to the symbols or their files.
fn reached(conn: &Connection, symbol_ids: &[String]) -> rusqlite::Result<BTreeMap<String, Reach>> {
    let mut first: BTreeMap<String, Reach> = BTreeMap::new();
    // Definitions of one name count as one symbol in the order.
    let mut ranks: HashMap<String, usize> = HashMap::new();
    let mut places: HashMap<String, PlaceLinks> = HashMap::new();
    for symbol_id in symbol_ids {
        let Some(definition) = definition(conn, symbol_id)? else {
            continue;
        };
        let next_rank = ranks.len();
        let symbol_rank = *ranks.entry(definition.name).or_insert(next_rank);
        let place = definition.place;
        if !places.contains_key(&place) {
            places.insert(place.clone(), place_links(conn, &place)?);
        }
        let links = places.get_mut(&place).expect("read above");
        let mut names: Vec<&String> = definition.qualified.iter().collect();
        names.sort();
        for name in names {
            for link in links.of_symbols.get(name).into_iter().flatten() {
                keep_first(&mut first, link, (false, symbol_rank), name);
            }
        }
        if links.file_rank.is_none_or(|rank| symbol_rank < rank) {
            links.file_rank = Some(symbol_rank);
            for link in &links.of_file {
                keep_first(&mut first, link, (true, symbol_rank), &place);
            }
        }
    }
    Ok(first)
}

/// Current entries linked to the symbols or their files: links to a symbol first, then in the
/// order of the symbols, the newest entry and the id. Empty in a store without built links.
pub fn entries_for_symbols(
    conn: &Connection,
    bundle: &Bundle,
    symbol_ids: &[String],
) -> rusqlite::Result<Vec<CodeEntry>> {
    if link_state(conn)?.is_none() {
        return Ok(Vec::new());
    }
    Ok(current_entries(bundle, reached(conn, symbol_ids)?))
}

/// `entries_for_symbols` over the symbols of an indexed file, then the entries linked to a file
/// of that path that has none.
pub fn entries_for_file(
    conn: &Connection,
    bundle: &Bundle,
    path: &str,
) -> rusqlite::Result<Vec<CodeEntry>> {
    if link_state(conn)?.is_none() {
        return Ok(Vec::new());
    }
    let symbol_ids = conn
        .prepare(
            "SELECT s.id FROM symbols s JOIN files f ON f.id = s.file_id \
             WHERE f.path = ?1 ORDER BY s.line_start, f.repo_id, s.id",
        )?
        .query_map([path], |row| row.get(0))?
        .collect::<rusqlite::Result<Vec<String>>>()?;
    let mut first = reached(conn, &symbol_ids)?;
    for place in places_of(conn, path)? {
        for link in place_links(conn, &place)?.of_file {
            keep_first(&mut first, &link, (true, usize::MAX), &place);
        }
    }
    Ok(current_entries(bundle, first))
}

/// The stored places of a path, one per repository that has it.
fn places_of(conn: &Connection, path: &str) -> rusqlite::Result<Vec<String>> {
    conn.prepare(
        "SELECT COALESCE(r.path, '.'), f.path FROM files f \
         LEFT JOIN repos r ON r.id = f.repo_id WHERE f.path = ?1 ORDER BY 1",
    )?
    .query_map([path], |row| {
        Ok(place(&row.get::<_, String>(0)?, &row.get::<_, String>(1)?))
    })?
    .collect()
}

fn current_entries(bundle: &Bundle, first: BTreeMap<String, Reach>) -> Vec<CodeEntry> {
    let since_epoch = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs() as i64);
    let now = instant_key(since_epoch);
    let mut entries = Vec::new();
    for (id, reach) in first {
        if id.starts_with(RAW_PREFIX) {
            continue;
        }
        let Ok(concept) = bundle.read_concept(&id) else {
            continue;
        };
        if !is_current_entry(&id, &concept, &now) {
            continue;
        }
        let written = concept
            .timestamp
            .as_deref()
            .and_then(|time| parse_iso_ts(time, true));
        let order = (
            reach.of_file,
            reach.symbol_rank,
            Reverse(written),
            id.clone(),
        );
        let entry = CodeEntry {
            title: concept.title.clone().unwrap_or_else(|| id.clone()),
            kind: kind_label(&id, &concept),
            id,
            target: reach.target,
            target_kind: if reach.of_file { "file" } else { "symbol" },
            origin: reach.origin,
            concept,
        };
        entries.push((order, entry));
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    entries.into_iter().map(|(_, entry)| entry).collect()
}

fn cut_title(title: &str) -> String {
    match title.char_indices().nth(TITLE_CHARS) {
        Some((end, _)) => format!("{}...", &title[..end]),
        None => title.to_string(),
    }
}

/// The lines of the listed entries, then the line about the rest. `notes` gives what stands
/// behind the title of an entry and on a line below it.
pub fn entry_lines(
    entries: &[CodeEntry],
    names_json: bool,
    notes: impl Fn(&CodeEntry) -> (String, Option<String>),
) -> Vec<String> {
    let mut lines = Vec::new();
    for entry in entries.iter().take(SHOWN_ENTRIES) {
        let (behind_title, below) = notes(entry);
        let link = match entry.target_kind {
            "file" => "about",
            _ => "names",
        };
        lines.push(format!(
            "  {}{}  [{}]",
            cut_title(&shown(&entry.title)),
            shown(&behind_title),
            shown(&entry.kind)
        ));
        lines.push(format!(
            "      {}  {link} {} ({})",
            plain(&entry.id),
            shown(&entry.target),
            entry.origin
        ));
        lines.extend(below.map(|line| format!("      {}", shown(&line))));
    }
    let total = entries.len();
    if total > SHOWN_ENTRIES {
        let json_hint = if names_json { "; --json lists all" } else { "" };
        lines.push(format!(
            "  ... and {} more ({total} in total){json_hint}",
            total - SHOWN_ENTRIES
        ));
    }
    lines
}

/// The part "Knowledge" of an impact answer; empty without an entry.
pub fn knowledge_section(entries: &[CodeEntry], names_json: bool) -> String {
    if entries.is_empty() {
        return String::new();
    }
    let mut lines = vec![format!("Knowledge ({}):", entries.len())];
    lines.extend(entry_lines(entries, names_json, |_| (String::new(), None)));
    lines.join("\n")
}

/// The value of the JSON key `knowledge`, with every entry; None without one.
pub fn knowledge_json(entries: &[CodeEntry]) -> Option<Value> {
    if entries.is_empty() {
        return None;
    }
    let rows: Vec<Value> = entries
        .iter()
        .map(|entry| {
            json!({
                "id": plain(&entry.id),
                "title": shown(&entry.title),
                "type": shown(&entry.kind),
                "target": shown(&entry.target),
                "target_kind": entry.target_kind,
                "origin": entry.origin,
            })
        })
        .collect();
    Some(json!({"total": entries.len(), "rows": rows}))
}

/// False in a store of an older Cairn that was never opened for writing.
fn has_table(conn: &Connection, name: &str) -> rusqlite::Result<bool> {
    conn.prepare("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1")?
        .exists([name])
}

/// Every stored link between entries.
pub fn all_entry_links(conn: &Connection) -> rusqlite::Result<Vec<EntryLink>> {
    if !has_table(conn, "knowledge_edges")? {
        return Ok(Vec::new());
    }
    // `derived` rows of an older Cairn are no links.
    let mut statement = conn.prepare(
        "SELECT doc_id, related_id, relation, kind, COALESCE(provenance, '') \
         FROM knowledge_edges WHERE kind != 'derived' \
         ORDER BY doc_id, related_id, relation, kind",
    )?;
    let links = statement.query_map([], |row| {
        Ok(EntryLink {
            doc_id: row.get(0)?,
            related_id: row.get(1)?,
            relation: row.get(2)?,
            kind: row.get(3)?,
            origin: row.get(4)?,
        })
    })?;
    links.collect()
}

/// The code links of one entry: symbols, then files, then folders.
pub fn code_links_of(conn: &Connection, entry: &str) -> rusqlite::Result<Vec<CodeLink>> {
    if !has_table(conn, "knowledge_code_links")? {
        return Ok(Vec::new());
    }
    let mut statement = conn.prepare(
        "SELECT doc_id, target_kind, path, name, line, origin FROM knowledge_code_links \
         WHERE doc_id = ?1 \
         ORDER BY CASE target_kind WHEN 'symbol' THEN 0 WHEN 'file' THEN 1 ELSE 2 END, path, name",
    )?;
    let links = statement.query_map([entry], |row| {
        Ok(CodeLink {
            doc_id: row.get(0)?,
            target_kind: row.get(1)?,
            path: row.get(2)?,
            name: row.get(3)?,
            line: row.get(4)?,
            origin: row.get(5)?,
        })
    })?;
    links.collect()
}

struct Side {
    origin: String,
    kind: String,
    created_at: Option<f64>,
}

/// A link and its mirrored one, each as one of the two entries names it.
#[derive(Default)]
struct Sides {
    outgoing: Option<Side>,
    incoming: Option<Side>,
}

/// The relation the other entry uses for the same link.
fn seen_from_other(relation: &str) -> &str {
    match relation {
        "supersedes" | "superseded-by" => mirror_relation(relation),
        _ => relation,
    }
}

/// By neighbour, then by the relation as `id` would name it.
fn sides_of(
    conn: &Connection,
    id: &str,
) -> rusqlite::Result<BTreeMap<String, BTreeMap<String, Sides>>> {
    let mut neighbours: BTreeMap<String, BTreeMap<String, Sides>> = BTreeMap::new();
    if !has_table(conn, "knowledge_edges")? {
        return Ok(neighbours);
    }
    let mut statement = conn.prepare(
        "SELECT doc_id, related_id, relation, kind, COALESCE(provenance, ''), created_at \
         FROM knowledge_edges WHERE (doc_id = ?1 OR related_id = ?1) \
         AND doc_id != related_id AND kind != 'derived' \
         ORDER BY doc_id, related_id, relation, kind",
    )?;
    let mut rows = statement.query([id])?;
    while let Some(row) = rows.next()? {
        let doc_id: String = row.get(0)?;
        let related_id: String = row.get(1)?;
        let relation: String = row.get(2)?;
        let side = Side {
            kind: row.get(3)?,
            origin: row.get(4)?,
            created_at: row.get(5)?,
        };
        let outgoing = doc_id == id;
        let (other, relation) = if outgoing {
            (related_id, relation)
        } else {
            (doc_id, seen_from_other(&relation).to_string())
        };
        let sides = neighbours.entry(other).or_default().entry(relation);
        let sides = sides.or_default();
        if outgoing {
            sides.outgoing = Some(side);
        } else {
            sides.incoming = Some(side);
        }
    }
    Ok(neighbours)
}

/// The reason of the accepted link to `target` that the file of `holder` holds.
fn reason_in(bundle: &Bundle, holder: &Concept, target: &str, relation: &str) -> Option<String> {
    // Wrapped, because a single mapping is a list of one.
    let written = holder
        .ext("relates_to")
        .map(|value| Yaml::Array(vec![value.clone()]));
    normalize_relationships(written.as_ref())
        .iter()
        .filter(|link| {
            link["kind"].as_str() == Some(ACCEPTED_KIND)
                && link["relation"].as_str() == Some(relation)
                && link["concept_id"]
                    .as_str()
                    .is_some_and(|named| normalize_doc_id(bundle, named) == target)
        })
        .find_map(|link| link["reason"].as_str().map(str::to_string))
}

fn entry_neighbours(
    conn: &Connection,
    bundle: &Bundle,
    id: &str,
) -> rusqlite::Result<Vec<Neighbour>> {
    let own = bundle.read_concept(id).ok();
    let mut found = Vec::new();
    for (other, relations) in sides_of(conn, id)? {
        // A file deleted since the last update is no neighbour.
        let Ok(concept) = bundle.read_concept(&other) else {
            continue;
        };
        for (relation, sides) in relations {
            let accepted =
                |side: &Option<Side>| side.as_ref().is_some_and(|side| side.kind == ACCEPTED_KIND);
            let (accepted_out, accepted_in) =
                (accepted(&sides.outgoing), accepted(&sides.incoming));
            let own_reason = own
                .as_ref()
                .filter(|_| accepted_out)
                .and_then(|own| reason_in(bundle, own, &other, &relation));
            let reason = own_reason.or_else(|| {
                accepted_in
                    .then(|| reason_in(bundle, &concept, id, seen_from_other(&relation)))
                    .flatten()
            });
            let (direction, relation) = match (&sides.outgoing, &sides.incoming) {
                (Some(_), Some(_)) => ("both", relation),
                (Some(_), None) => ("outgoing", relation),
                _ => ("incoming", seen_from_other(&relation).to_string()),
            };
            let side = if accepted_in && !accepted_out {
                sides.incoming
            } else {
                sides.outgoing.or(sides.incoming)
            };
            let Some(side) = side else { continue };
            found.push(Neighbour {
                linked: Linked::Entry {
                    id: other.clone(),
                    concept: Box::new(concept.clone()),
                },
                relation,
                direction,
                origin: side.origin,
                kind: side.kind,
                created_at: side.created_at,
                reason,
            });
        }
    }
    found.sort_by_key(|neighbour| neighbour.direction == "incoming");
    Ok(found)
}

/// Everything `entry` is linked to: entries, those it names first, then symbols, files and folders.
pub fn neighbours(
    conn: &Connection,
    bundle: &Bundle,
    entry: &str,
) -> rusqlite::Result<Vec<Neighbour>> {
    let id = normalize_doc_id(bundle, entry);
    let mut found = entry_neighbours(conn, bundle, &id)?;
    found.extend(code_links_of(conn, &id)?.into_iter().map(|link| Neighbour {
        relation: "references".to_string(),
        direction: "outgoing",
        origin: link.origin.clone(),
        kind: "extracted".to_string(),
        created_at: None,
        reason: None,
        linked: Linked::Code(link),
    }));
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entry_links::update::{Mode, update_store};

    fn store(entries: &[(&str, &str, &str)]) -> (tempfile::TempDir, Bundle, Connection) {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = dir.path().join("store.kg");
        let conn = cairn_store::schema::open_initialized(&db).expect("store");
        conn.execute_batch(
            "INSERT INTO repos (id, name, path) VALUES ('', 'w', '.'), ('shop', 'shop', '.');
             INSERT INTO files (id, repo_id, path, language, hash) VALUES
                 ('p1', '', 'src/pay.py', 'python', 'h'), ('p2', 'shop', 'src/pay.py', 'python', 'h'),
                 ('p3', '', 'src/bare.py', 'python', 'h');
             INSERT INTO symbols (id, file_id, name, qualified_name, kind, line_start) VALUES
                 ('1', 'p1', 'refund', 'refund', 'function', 1),
                 ('2', 'p2', 'refund', 'Pay.refund', 'function', 1);",
        )
        .expect("rows");
        let bundle = Bundle::new(dir.path().join(".knowledge"));
        for (id, frontmatter, body) in entries {
            let path = bundle.root.join(format!("{id}.md"));
            std::fs::create_dir_all(path.parent().expect("parent")).expect("folder");
            let text = format!("---\ntype: Knowledge-spec\n{frontmatter}---\n\n{body}\n");
            std::fs::write(path, text).expect("write");
        }
        update_store(&db, &bundle, dir.path(), Mode::Always).expect("update");
        (dir, bundle, conn)
    }

    #[test]
    fn the_part_lists_current_entries_symbol_links_first_and_hides_secrets() {
        let dated = |day: u8| format!("timestamp: 2025-01-0{day}T00:00:00Z\n");
        let loud = format!(
            "{}title: \"Pay \\e[31m password = hunter2horse\"\n",
            dated(6)
        );
        let long = format!("{}title: {}\n", dated(1), "x".repeat(90));
        let (file, two, three, four, five) = (
            dated(9) + "resource: src/pay.py\n",
            dated(5),
            dated(3),
            dated(2),
            dated(2),
        );
        let (_dir, bundle, conn) = store(&[
            ("knowledge/spec/loud", &loud, "`refund()`"),
            ("knowledge/spec/two", &two, "`refund()` `src/pay.py`"),
            ("knowledge/spec/three", &three, "`refund()`"),
            ("knowledge/spec/five", &five, "`refund()`"),
            ("knowledge/spec/four", &four, "`refund()`"),
            ("knowledge/spec/long", &long, "`refund()`"),
            ("memory/tribal/file", &file, ""),
            ("memory/raw/noise", "", "`refund()`"),
            ("memory/archived/gone", "", "`refund()`"),
        ]);

        let entries = entries_for_symbols(&conn, &bundle, &["1".to_string()]).expect("entries");

        let ids: Vec<&str> = entries.iter().map(|entry| entry.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "knowledge/spec/loud",
                "knowledge/spec/two",
                "knowledge/spec/three",
                "knowledge/spec/five",
                "knowledge/spec/four",
                "knowledge/spec/long",
                "memory/tribal/file",
            ]
        );
        let text = knowledge_section(&entries, true);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(
            lines[..3],
            [
                "Knowledge (7):",
                "  Pay [31m [REDACTED_SECRET]  [spec]",
                "      knowledge/spec/loud  names refund (code name)",
            ]
        );
        assert_eq!(
            lines[11..],
            ["  ... and 2 more (7 in total); --json lists all"]
        );
        assert_eq!(
            entry_lines(&entries[5..], false, |_| (String::new(), None))[..1],
            [format!("  {}...  [spec]", "x".repeat(80))]
        );
        let json = knowledge_json(&entries).expect("json");
        assert_eq!(json["total"], 7);
        assert_eq!(
            json["rows"][6],
            json!({"id": "memory/tribal/file", "title": "memory/tribal/file", "type": "memory, decision",
                   "target": "src/pay.py", "target_kind": "file", "origin": "resource"})
        );
    }

    #[test]
    fn a_file_without_symbols_lists_the_entries_linked_to_it() {
        let (_dir, bundle, conn) = store(&[("knowledge/spec/bare", "", "`src/bare.py`")]);

        let entries = entries_for_file(&conn, &bundle, "src/bare.py").expect("entries");

        let listed: Vec<_> = entries
            .iter()
            .map(|entry| (entry.id.as_str(), entry.target.as_str(), entry.target_kind))
            .collect();
        assert_eq!(listed, [("knowledge/spec/bare", "src/bare.py", "file")]);
    }

    #[test]
    fn a_copy_without_symbols_in_another_repository_keeps_its_entries() {
        let (dir, bundle, conn) = store(&[
            ("knowledge/spec/symbol", "", "`refund()`"),
            ("knowledge/spec/copy", "", "`lib/src/pay.py`"),
        ]);
        conn.execute_batch(
            "INSERT INTO repos (id, name, path) VALUES ('lib', 'lib', 'lib');
             INSERT INTO files (id, repo_id, path, language, hash) VALUES
                 ('p4', 'lib', 'src/pay.py', 'python', 'h');",
        )
        .expect("rows");
        update_store(
            &dir.path().join("store.kg"),
            &bundle,
            dir.path(),
            Mode::Always,
        )
        .expect("update");

        let entries = entries_for_file(&conn, &bundle, "src/pay.py").expect("entries");

        let listed: Vec<_> = entries
            .iter()
            .map(|entry| (entry.id.as_str(), entry.target.as_str()))
            .collect();
        assert_eq!(
            listed,
            [
                ("knowledge/spec/symbol", "refund"),
                ("knowledge/spec/copy", "lib/src/pay.py"),
            ]
        );
    }

    #[test]
    fn an_entry_id_is_printed_without_control_characters() {
        let entry = |id: &str| CodeEntry {
            id: id.to_string(),
            title: "T".to_string(),
            kind: "spec".to_string(),
            target: "refund".to_string(),
            target_kind: "symbol",
            origin: "code name".to_string(),
            concept: Concept::from_text("---\ntype: T\n---\n", id.to_string()),
        };
        // The second id looks like a key to the redaction and must stay usable.
        let entries = [
            entry("knowledge/spec/a\u{1b}[2J\nb"),
            entry("memory/tribal/task-scheduler-with-a-long-name"),
        ];

        let text = knowledge_section(&entries, false);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(
            [lines[2], lines[4]],
            [
                "      knowledge/spec/a[2Jb  names refund (code name)",
                "      memory/tribal/task-scheduler-with-a-long-name  names refund (code name)",
            ]
        );
        let json = knowledge_json(&entries).expect("json");
        assert_eq!(json["rows"][0]["id"], "knowledge/spec/a[2Jb");
        assert_eq!(
            json["rows"][1]["id"],
            "memory/tribal/task-scheduler-with-a-long-name"
        );
    }

    #[test]
    fn neighbours_join_mirrored_links_and_leave_out_derived_rows() {
        let accepted = |other: &str, reason: &str| {
            format!("relates_to: {{concept_id: {other}, kind: inferred{reason}}}\n")
        };
        let to_b = accepted("knowledge/spec/b", "");
        let to_a = accepted("knowledge/spec/a", ", reason: same rule");
        let (_dir, bundle, conn) = store(&[
            ("knowledge/spec/a", &to_b, "`refund()`"),
            ("knowledge/spec/b", &to_a, ""),
            ("knowledge/spec/c", "", "knowledge/spec/a"),
            ("knowledge/spec/d", "", ""),
        ]);
        conn.execute(
            "INSERT INTO knowledge_edges VALUES
                 ('knowledge/spec/a', 'knowledge/spec/d', 'relates-to', 'derived', 'tag-overlap', 1)",
            [],
        )
        .expect("older row");

        let found: Vec<String> = neighbours(&conn, &bundle, "knowledge/spec/a")
            .expect("neighbours")
            .into_iter()
            .map(|n| {
                let other = match n.linked {
                    Linked::Entry { id, .. } => id,
                    Linked::Code(link) => link.name,
                };
                let reason = n.reason.unwrap_or_default();
                format!(
                    "{other} {} {} {} {reason}",
                    n.relation, n.direction, n.origin
                )
            })
            .collect();

        assert_eq!(
            found,
            [
                "knowledge/spec/b relates-to both accepted same rule",
                "knowledge/spec/c references incoming entry id ",
                "refund references outgoing code name ",
            ]
        );
        assert_eq!(all_entry_links(&conn).expect("links").len(), 3);
    }
}
