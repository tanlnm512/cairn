//! Find likely pairs of unlinked entries and decide on suggested links.

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::{SystemTime, UNIX_EPOCH};

use cairn_store::schema::SPLIT_VER;
use rusqlite::Connection;

use super::read::{all_entry_links, shown};
use super::update::entry_files;
use crate::tools_km::{
    Added, Bundle, BundleLockGuard, Concept, LinkReview, Suggestion, accept_link, entry_kind,
    instant_key, is_current_entry, kind_label, simple_tokenize,
};

pub const RELATIONS: [&str; 4] = ["relates-to", "supersedes", "superseded-by", "references"];
/// The largest answer [`take_answer`] takes.
pub const MAX_ANSWER_BYTES: usize = 1 << 20;
const REASON_CHARS: usize = 200;
const TEXT_CHARS: usize = 300;
const TITLE_CHARS: usize = 80;
/// Above this many stored vectors each entry gives only a few, so that the pairs stay fast.
const ALL_VECTORS_UP_TO: usize = 4_000;
const VECTORS_PER_ENTRY: usize = 8;
const MAX_THREADS: usize = 8;
/// Raw memories are near-equal notes that would fill every list.
const RAW_PREFIX: &str = "memory/raw/";
/// A name under one of these folders is meant as an entry, never as code.
const KNOWLEDGE_FOLDERS: [&str; 6] = [
    "compass/",
    "knowledge/",
    "memory/",
    "tasks/",
    "terms/",
    "wiki/",
];

/// How the two entries of a pair were compared.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Basis {
    Meaning,
    Words,
}

/// One side of a pair; its texts are one line each, redacted, and cannot close a marked block.
#[derive(Debug, Clone)]
pub struct Member {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub text: String,
}

#[derive(Debug, Clone)]
pub struct Pair {
    pub basis: Basis,
    pub a: Member,
    pub b: Member,
}

#[derive(Debug, Clone, Default)]
pub struct Pairs {
    pub pairs: Vec<Pair>,
    /// Entries that could be compared by words only.
    pub without_vectors: usize,
}

/// What became of the lines of an answer.
#[derive(Debug, Clone, Default)]
pub struct Taken {
    /// Pairs this answer put on the list.
    pub stored: usize,
    /// Suggestions that wait now.
    pub waiting: usize,
    pub skipped: Vec<String>,
    pub errors: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct Decided {
    pub accepted: Vec<Suggestion>,
    pub dropped: Vec<Suggestion>,
    /// Ids that no waiting suggestion has.
    pub unknown: Vec<String>,
    /// Why an accepted suggestion still waits.
    pub failed: Vec<String>,
}

/// The closest pairs of current entries that are not linked, waiting or dropped, by meaning
/// and by words in turn. Reads stored vectors of `model` and creates none.
pub fn pairs(
    conn: &Connection,
    bundle: &Bundle,
    model: &str,
    limit: usize,
) -> Result<Pairs, String> {
    let review = LinkReview::load(bundle).map_err(|e| e.0)?;
    let linked = linked_pairs(conn)?;
    let entries = candidates(bundle);
    let ids: Vec<&str> = entries.iter().map(|entry| entry.id.as_str()).collect();
    let vectors = stored_vectors(conn, model, &ids).map_err(|e| e.to_string())?;
    let vectored: Vec<bool> = vectors.of.iter().map(|own| !own.is_empty()).collect();
    let words = words_of(&entries);
    let open = |a: usize, b: usize| {
        !linked.contains(&pair_key(ids[a], ids[b]))
            && !review.is_waiting(ids[a], ids[b])
            && !review.is_dropped(ids[a], ids[b])
    };
    let meant = by_meaning(&vectors, limit, &open);
    let worded = by_words(&words, &vectored, limit, &open);
    let pairs = (0..limit)
        .flat_map(|rank| {
            [
                meant.get(rank).map(|found| (Basis::Meaning, found)),
                worded.get(rank).map(|found| (Basis::Words, found)),
            ]
        })
        .flatten()
        .take(limit)
        .map(|(basis, &(a, b))| Pair {
            basis,
            a: member(&entries[a]),
            b: member(&entries[b]),
        })
        .collect();
    Ok(Pairs {
        pairs,
        without_vectors: vectored.iter().filter(|has| !**has).count(),
    })
}

/// Put the good lines `ENTRY RELATION ENTRY REASON` of an answer on the review list.
pub fn take_answer(conn: &Connection, bundle: &Bundle, answer: &str) -> Result<Taken, String> {
    if answer.len() > MAX_ANSWER_BYTES {
        return Err("the answer is larger than 1 MiB".to_string());
    }
    let _lock = lock_folder(bundle)?;
    let mut review = LinkReview::load(bundle).map_err(|e| e.0)?;
    let linked = linked_pairs(conn)?;
    let entries = entry_ids(bundle);
    let mut taken = Taken::default();
    let mut stored = HashSet::new();
    for (number, raw) in (1..).zip(answer.lines()) {
        let Some(line) = answer_line(raw) else {
            continue;
        };
        let proposal = match proposal(conn, &entries, line) {
            Ok(proposal) => proposal,
            Err(why) => {
                taken.errors.push(format!("line {number}: {why}"));
                continue;
            }
        };
        let Proposal {
            from,
            relation,
            to,
            reason,
        } = proposal;
        let key = pair_key(&from, &to);
        let skipped = if linked.contains(&key) {
            Some("already linked")
        } else if review.suggest(&from, &to, &relation, &reason) == Added::DroppedBefore {
            Some("dropped before")
        } else {
            stored.insert(key);
            None
        };
        if let Some(why) = skipped {
            taken.skipped.push(format!("line {number}: skipped, {why}"));
        }
    }
    review.save(bundle).map_err(|e| e.0)?;
    taken.stored = stored.len();
    taken.waiting = review.waiting.len();
    Ok(taken)
}

/// Accept or drop waiting suggestions by id. An accepted one is written into the file of its
/// first entry; updating the links afterwards is up to the caller.
pub fn decide(bundle: &Bundle, accept: &[String], drop: &[String]) -> Result<Decided, String> {
    if let Some(id) = accept.iter().find(|id| drop.contains(id)) {
        return Err(format!(
            "suggestion '{}' is both accepted and dropped",
            shown(id)
        ));
    }
    let _lock = lock_folder(bundle)?;
    let mut review = LinkReview::load(bundle).map_err(|e| e.0)?;
    let entries = entry_ids(bundle);
    let mut decided = Decided::default();
    for id in distinct(accept) {
        let Some(suggestion) = review.waiting.iter().find(|s| s.id == id).cloned() else {
            decided.unknown.push(shown(id));
            continue;
        };
        match write_accepted(bundle, &entries, &suggestion) {
            Ok(()) => {
                review.waiting.retain(|s| s.id != suggestion.id);
                decided.accepted.push(suggestion);
            }
            Err(why) => decided.failed.push(format!(
                "suggestion '{}' still waits: {}",
                shown(id),
                shown(&why)
            )),
        }
    }
    for id in distinct(drop) {
        match review.drop_pair(id) {
            Some(suggestion) => decided.dropped.push(suggestion),
            None => decided.unknown.push(shown(id)),
        }
    }
    review.save(bundle).map_err(|e| e.0)?;
    Ok(decided)
}

fn distinct(ids: &[String]) -> impl Iterator<Item = &str> {
    let mut seen = HashSet::new();
    ids.iter()
        .map(String::as_str)
        .filter(move |id| seen.insert(*id))
}

/// None without a knowledge folder, because locking would create it.
fn lock_folder(bundle: &Bundle) -> Result<Option<BundleLockGuard<'_>>, String> {
    bundle
        .root
        .is_dir()
        .then(|| bundle.lock())
        .transpose()
        .map_err(|e| e.0)
}

fn entry_ids(bundle: &Bundle) -> HashSet<String> {
    bundle
        .list_concepts(None)
        .into_iter()
        .filter(|id| entry_kind(id).is_some())
        .collect()
}

/// The same for both directions.
fn pair_key(a: &str, b: &str) -> (String, String) {
    let (first, second) = if a <= b { (a, b) } else { (b, a) };
    (first.to_string(), second.to_string())
}

fn linked_pairs(conn: &Connection) -> Result<HashSet<(String, String)>, String> {
    let links = all_entry_links(conn).map_err(|e| e.to_string())?;
    Ok(links
        .iter()
        .map(|link| pair_key(&link.doc_id, &link.related_id))
        .collect())
}

fn write_accepted(
    bundle: &Bundle,
    entries: &HashSet<String>,
    suggestion: &Suggestion,
) -> Result<(), String> {
    // The list is a file that anyone can edit, so its ids are checked before a file is touched.
    if let Some(id) = [&suggestion.from, &suggestion.to]
        .into_iter()
        .find(|id| !entries.contains(*id))
    {
        return Err(format!("unknown entry '{id}'"));
    }
    let file = bundle.concept_file(&suggestion.from).map_err(|e| e.0)?;
    // The atomic write would replace a protected file.
    if file
        .metadata()
        .is_ok_and(|meta| meta.permissions().readonly())
    {
        return Err(format!("'{}' is read-only", suggestion.from));
    }
    let mut concept = bundle.read_concept(&suggestion.from).map_err(|e| e.0)?;
    // Writing such a file would move its broken frontmatter into the body.
    let text_start = concept
        .body
        .trim_start_matches(|c: char| c == '\u{feff}' || c.is_whitespace());
    let unparsed = concept.type_.is_empty()
        && concept.title.is_none()
        && concept.extensions.is_empty()
        && text_start.starts_with("---");
    if unparsed {
        return Err(format!(
            "the frontmatter of '{}' cannot be read",
            suggestion.from
        ));
    }
    let reason = stored_reason(&suggestion.reason);
    accept_link(&mut concept, &suggestion.to, &suggestion.relation, &reason);
    concept.concept_id.clone_from(&suggestion.from);
    bundle.write_concept(&mut concept).map_err(|e| e.0)
}

fn stored_reason(text: &str) -> String {
    let cut: String = shown(text).trim().chars().take(REASON_CHARS).collect();
    cut.trim_end().to_string()
}

/// The line without its list mark; None for an empty line, a remark or a code fence.
fn answer_line(raw: &str) -> Option<&str> {
    let line = raw.trim();
    if line.is_empty() || line.starts_with('#') || line.starts_with("```") {
        return None;
    }
    let unmarked = line.strip_prefix("- ").or_else(|| line.strip_prefix("* "));
    Some(unmarked.map_or(line, str::trim))
}

struct Proposal {
    from: String,
    relation: String,
    to: String,
    reason: String,
}

fn next_word(text: &str) -> (&str, &str) {
    let text = text.trim_start();
    let end = text.find(char::is_whitespace).unwrap_or(text.len());
    (text[..end].trim_matches('`'), &text[end..])
}

fn proposal(conn: &Connection, entries: &HashSet<String>, line: &str) -> Result<Proposal, String> {
    let (from, rest) = next_word(line);
    let (relation, rest) = next_word(rest);
    let (to, rest) = next_word(rest);
    if relation.is_empty() || to.is_empty() {
        return Err("expected ENTRY RELATION ENTRY REASON".to_string());
    }
    let from = named_entry(conn, entries, from)?;
    if !RELATIONS.contains(&relation) {
        return Err(format!(
            "unknown relation '{}' (use relates-to, supersedes, superseded-by or references)",
            shown(relation)
        ));
    }
    let to = named_entry(conn, entries, to)?;
    if from == to {
        return Err("both entries are the same".to_string());
    }
    let reason = stored_reason(rest);
    if reason.is_empty() {
        return Err("the reason is missing".to_string());
    }
    Ok(Proposal {
        from,
        relation: relation.to_string(),
        to,
        reason,
    })
}

fn named_entry(conn: &Connection, entries: &HashSet<String>, name: &str) -> Result<String, String> {
    let id = name.strip_suffix(".md").unwrap_or(name);
    if entries.contains(id) {
        return Ok(id.to_string());
    }
    let meant_as_entry = KNOWLEDGE_FOLDERS
        .iter()
        .any(|folder| name.starts_with(folder));
    if !meant_as_entry && names_code(conn, name).unwrap_or(false) {
        return Err(format!(
            "suggestions link entries, not code: '{}'",
            shown(name)
        ));
    }
    Err(format!("unknown entry '{}'", shown(name)))
}

/// True for the name of an indexed symbol, file or folder.
fn names_code(conn: &Connection, name: &str) -> rusqlite::Result<bool> {
    let bare = name.trim_end_matches("()");
    let symbol = bare.rsplit(['.', ':']).next().unwrap_or(bare);
    let path = bare
        .trim_end_matches(|c: char| c.is_ascii_digit() || c == '-')
        .strip_suffix(':')
        .unwrap_or(bare)
        .trim_end_matches('/');
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM symbols WHERE name = ?1) \
         OR EXISTS (SELECT 1 FROM files WHERE path = ?2 \
             OR substr(path, -length(?2) - 1) = '/' || ?2 \
             OR substr(path, 1, length(?2) + 1) = ?2 || '/')",
        [symbol, path],
        |row| row.get(0),
    )
}

struct Candidate {
    id: String,
    concept: Concept,
}

/// The current entries that may be proposed, sorted by id.
fn candidates(bundle: &Bundle) -> Vec<Candidate> {
    let since_epoch = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs() as i64);
    let now = instant_key(since_epoch);
    entry_files(&bundle.root)
        .into_iter()
        // an answer separates its ids by spaces
        .filter(|file| {
            !file.id.starts_with(RAW_PREFIX)
                && !file
                    .id
                    .contains(|c: char| c.is_whitespace() || c.is_control())
        })
        .filter_map(|file| {
            let text = file.text().ok()?;
            let id = file.id;
            let concept = Concept::from_text(&text, id.clone());
            is_current_entry(&id, &concept, &now).then_some(Candidate { id, concept })
        })
        .collect()
}

/// Redacted, on one line, and unable to close the block it is printed in.
fn guarded(text: &str) -> String {
    let line = shown(text).split_whitespace().collect::<Vec<_>>().join(" ");
    let mut guarded = String::with_capacity(line.len());
    let mut run = 0;
    for c in line.chars() {
        run = if c == '=' { run + 1 } else { 0 };
        if run == 3 {
            guarded.push(' ');
            run = 1;
        }
        guarded.push(c);
    }
    guarded
}

fn member(entry: &Candidate) -> Member {
    let title = guarded(entry.concept.title.as_deref().unwrap_or(&entry.id));
    let title = match title.char_indices().nth(TITLE_CHARS) {
        Some((end, _)) => format!("{}...", &title[..end]),
        None => title,
    };
    Member {
        id: entry.id.clone(),
        kind: guarded(&kind_label(&entry.id, &entry.concept)),
        title,
        text: guarded(&entry.concept.body)
            .chars()
            .take(TEXT_CHARS)
            .collect(),
    }
}

/// Per candidate its passage vectors of length 1, each `dim` long, one after the other.
struct Vectors {
    dim: usize,
    of: Vec<Vec<f32>>,
}

fn unit_vector(blob: &[u8]) -> Option<Vec<f32>> {
    let (words, rest) = blob.as_chunks::<4>();
    let mut vector: Vec<f32> = words.iter().map(|word| f32::from_le_bytes(*word)).collect();
    let norm = vector
        .iter()
        .map(|x| f64::from(*x) * f64::from(*x))
        .sum::<f64>()
        .sqrt();
    if !rest.is_empty() || !norm.is_finite() || norm == 0.0 {
        return None;
    }
    for x in &mut vector {
        *x = (f64::from(*x) / norm) as f32;
    }
    Some(vector)
}

/// A few passages spread evenly over a text, its first and last among them.
fn spread(mut passages: Vec<Vec<f32>>) -> Vec<Vec<f32>> {
    let count = passages.len();
    if count <= VECTORS_PER_ENTRY {
        return passages;
    }
    (0..VECTORS_PER_ENTRY)
        .map(|i| std::mem::take(&mut passages[i * (count - 1) / (VECTORS_PER_ENTRY - 1)]))
        .collect()
}

/// The stored vectors of `model` for the entries `ids`, which are sorted.
fn stored_vectors(conn: &Connection, model: &str, ids: &[&str]) -> rusqlite::Result<Vectors> {
    let mut passages: Vec<Vec<Vec<f32>>> = vec![Vec::new(); ids.len()];
    let tables = [
        ("knowledge_embeddings", "", "chunk_index"),
        ("memory_embeddings", "", "chunk_index"),
        (
            "document_embeddings",
            &*format!("AND split_ver = {SPLIT_VER} AND passage_index >= 0"),
            "passage_index",
        ),
    ];
    let mut known =
        conn.prepare("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1")?;
    for (table, filter, order) in tables {
        // a store of an older Cairn may lack one
        if !known.exists([table])? {
            continue;
        }
        let mut statement = conn.prepare(&format!(
            "SELECT doc_id, vec FROM {table} WHERE model = ?1 {filter} ORDER BY doc_id, {order}"
        ))?;
        let mut rows = statement.query([model])?;
        while let Some(row) = rows.next()? {
            let doc_id: String = row.get(0)?;
            let Ok(at) = ids.binary_search(&doc_id.as_str()) else {
                continue;
            };
            passages[at].extend(unit_vector(&row.get::<_, Vec<u8>>(1)?));
        }
    }

    // Vectors of another length under one model cannot be compared.
    let mut lengths: BTreeMap<usize, usize> = BTreeMap::new();
    for vector in passages.iter().flatten() {
        *lengths.entry(vector.len()).or_default() += 1;
    }
    let dim = lengths
        .into_iter()
        .max_by_key(|&(_, count)| count)
        .map_or(0, |(length, _)| length);
    for own in &mut passages {
        own.retain(|vector| vector.len() == dim);
    }
    let total: usize = passages.iter().map(Vec::len).sum();
    let of = passages
        .into_iter()
        .map(|own| {
            if total > ALL_VECTORS_UP_TO {
                spread(own).concat()
            } else {
                own.concat()
            }
        })
        .collect();
    Ok(Vectors { dim, of })
}

/// Summed in lanes, which the compiler turns into vector instructions.
fn dot(a: &[f32], b: &[f32]) -> f32 {
    let (a_blocks, a_rest) = a.as_chunks::<16>();
    let (b_blocks, b_rest) = b.as_chunks::<16>();
    let mut lanes = [0f32; 16];
    for (x, y) in a_blocks.iter().zip(b_blocks) {
        for i in 0..16 {
            lanes[i] += x[i] * y[i];
        }
    }
    let rest: f32 = a_rest.iter().zip(b_rest).map(|(x, y)| x * y).sum();
    lanes.iter().sum::<f32>() + rest
}

fn closest_passages(a: &[f32], b: &[f32], dim: usize) -> f64 {
    let best = a
        .chunks_exact(dim)
        .flat_map(|x| b.chunks_exact(dim).map(move |y| dot(x, y)))
        .fold(0f32, f32::max);
    f64::from(best)
}

/// The words of title and text of each candidate.
struct Words {
    /// Word numbers per candidate, sorted, so that sums are the same in every run.
    of: Vec<Vec<usize>>,
    /// The candidates that hold each word.
    holders: Vec<Vec<usize>>,
    /// The squared weight of each word; rare words weigh more.
    weight: Vec<f64>,
    norm: Vec<f64>,
}

fn words_of(entries: &[Candidate]) -> Words {
    let mut numbers: HashMap<String, usize> = HashMap::new();
    let mut holders: Vec<Vec<usize>> = Vec::new();
    let mut of = Vec::with_capacity(entries.len());
    for (at, entry) in entries.iter().enumerate() {
        let title = entry.concept.title.as_deref().unwrap_or_default();
        let text = format!("{title}\n{}", entry.concept.body);
        let mut own: Vec<usize> = simple_tokenize(&text, None)
            .into_iter()
            .map(|word| {
                let next = numbers.len();
                *numbers.entry(word).or_insert(next)
            })
            .collect();
        own.sort_unstable();
        holders.resize(numbers.len(), Vec::new());
        for &word in &own {
            holders[word].push(at);
        }
        of.push(own);
    }
    let weight: Vec<f64> = holders
        .iter()
        .map(|held| {
            (1.0 + entries.len() as f64 / held.len() as f64)
                .ln()
                .powi(2)
        })
        .collect();
    let norm = of
        .iter()
        .map(|own| own.iter().map(|&word| weight[word]).sum::<f64>().sqrt())
        .collect();
    Words {
        of,
        holders,
        weight,
        norm,
    }
}

/// A score and the two candidates, the one with the smaller id first.
type Scored = (f64, usize, usize);

/// Closest first, then by both ids.
fn rank(a: &Scored, b: &Scored) -> Ordering {
    b.0.total_cmp(&a.0).then((a.1, a.2).cmp(&(b.1, b.2)))
}

struct Closest<'a> {
    keep: usize,
    open: &'a (dyn Fn(usize, usize) -> bool + Sync),
    best: Vec<Scored>,
}

impl Closest<'_> {
    fn offer(&mut self, score: f64, a: usize, b: usize) {
        if score <= 0.0 {
            return;
        }
        let found = (score, a, b);
        let at = self.best.partition_point(|held| rank(held, &found).is_lt());
        if at < self.keep && (self.open)(a, b) {
            self.best.insert(at, found);
            self.best.truncate(self.keep);
        }
    }
}

/// The closest open pairs that `compare` offers for the rows, worked on by several threads.
fn closest(
    rows: &[usize],
    keep: usize,
    open: &(dyn Fn(usize, usize) -> bool + Sync),
    compare: impl Fn(usize, &mut Closest) + Sync,
) -> Vec<(usize, usize)> {
    let threads = std::thread::available_parallelism()
        .map_or(1, |count| count.get())
        .min(MAX_THREADS);
    let compare = &compare;
    let mut best: Vec<Scored> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads)
            .map(|first| {
                scope.spawn(move || {
                    let mut found = Closest {
                        keep,
                        open,
                        best: Vec::new(),
                    };
                    for &row in rows.iter().skip(first).step_by(threads) {
                        compare(row, &mut found);
                    }
                    found.best
                })
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|worker| {
                worker
                    .join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
            })
            .collect()
    });
    best.sort_by(rank);
    best.truncate(keep);
    best.into_iter().map(|(_, a, b)| (a, b)).collect()
}

/// Pairs of which both entries have vectors.
fn by_meaning(
    vectors: &Vectors,
    keep: usize,
    open: &(dyn Fn(usize, usize) -> bool + Sync),
) -> Vec<(usize, usize)> {
    let rows: Vec<usize> = (0..vectors.of.len())
        .filter(|&i| !vectors.of[i].is_empty())
        .collect();
    closest(&rows, keep, open, |a, found| {
        for &b in rows.iter().filter(|&&b| b > a) {
            let score = closest_passages(&vectors.of[a], &vectors.of[b], vectors.dim);
            found.offer(score, a, b);
        }
    })
}

/// Pairs of which at least one entry has no vector: the cosine of their weighted words.
fn by_words(
    words: &Words,
    vectored: &[bool],
    keep: usize,
    open: &(dyn Fn(usize, usize) -> bool + Sync),
) -> Vec<(usize, usize)> {
    let rows: Vec<usize> = (0..vectored.len()).filter(|&i| !vectored[i]).collect();
    closest(&rows, keep, open, |one, found| {
        let mut shared = vec![0.0; vectored.len()];
        for &word in &words.of[one] {
            for &other in &words.holders[word] {
                // two entries without vectors meet once, from the first of them
                if other != one && (vectored[other] || other > one) {
                    shared[other] += words.weight[word];
                }
            }
        }
        for (other, &common) in shared.iter().enumerate() {
            if common > 0.0 {
                let score = common / (words.norm[one] * words.norm[other]);
                found.offer(score, one.min(other), one.max(other));
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const MODEL: &str = "m";

    struct Project {
        _dir: tempfile::TempDir,
        bundle: Bundle,
        conn: Connection,
    }

    impl Project {
        fn new() -> Self {
            let dir = tempfile::tempdir().expect("tempdir");
            let db = dir.path().join("store.kg");
            let conn = cairn_store::schema::open_initialized(&db).expect("store");
            conn.execute_batch(
                "INSERT INTO repos (id, name, path) VALUES ('', 'w', '.');
                 INSERT INTO files (id, repo_id, path, language, hash)
                     VALUES ('f', '', 'src/pay.py', 'python', 'h');",
            )
            .expect("rows");
            let bundle = Bundle::new(dir.path().join(".knowledge"));
            Self {
                _dir: dir,
                bundle,
                conn,
            }
        }

        fn write(&self, id: &str, frontmatter: &str, body: &str) {
            let path = self.bundle.root.join(format!("{id}.md"));
            std::fs::create_dir_all(path.parent().expect("parent")).expect("folder");
            let text = format!("---\ntype: T\n{frontmatter}---\n\n{body}\n");
            std::fs::write(path, text).expect("write");
        }

        fn embed(&self, id: &str, vector: [f32; 2]) {
            let blob: Vec<u8> = vector.iter().flat_map(|x| x.to_le_bytes()).collect();
            self.conn
                .execute(
                    "INSERT INTO knowledge_embeddings (doc_id, model, dim, vec, chunk) \
                     VALUES (?1, ?2, 2, ?3, '')",
                    rusqlite::params![id, MODEL, blob],
                )
                .expect("vector");
        }

        fn proposed(&self) -> Vec<(Basis, String, String)> {
            pairs(&self.conn, &self.bundle, MODEL, 20)
                .expect("pairs")
                .pairs
                .into_iter()
                .map(|pair| (pair.basis, pair.a.id, pair.b.id))
                .collect()
        }
    }

    #[test]
    fn only_open_current_pairs_are_proposed_by_meaning_and_words_in_turn() {
        let project = Project::new();
        for (id, vector) in [
            ("knowledge/a", [1.0, 0.0]),
            ("knowledge/b", [1.0, 0.1]),
            ("knowledge/c", [1.0, 1.0]),
        ] {
            project.write(id, "", "");
            project.embed(id, vector);
        }
        project.write(
            "knowledge/d",
            "",
            "shipment === token=abcdef1234567890abcdef",
        );
        project.write("knowledge/e", "", "shipment");
        project.write("memory/raw/f", "", "shipment");
        project.write("memory/archived/g", "", "shipment");

        let pair = |basis, a: &str, b: &str| (basis, a.to_string(), b.to_string());
        assert_eq!(
            project.proposed(),
            [
                pair(Basis::Meaning, "knowledge/a", "knowledge/b"),
                pair(Basis::Words, "knowledge/d", "knowledge/e"),
                pair(Basis::Meaning, "knowledge/b", "knowledge/c"),
                pair(Basis::Meaning, "knowledge/a", "knowledge/c"),
            ]
        );
        let found = pairs(&project.conn, &project.bundle, MODEL, 2).expect("pairs");
        assert_eq!(found.without_vectors, 2);
        assert_eq!(found.pairs.len(), 2);
        let text = &found.pairs[1].a.text;
        assert!(
            !text.contains("===") && !text.contains("abcdef1234567890abcdef"),
            "{text}"
        );

        project
            .conn
            .execute(
                "INSERT INTO knowledge_edges (doc_id, related_id, relation, kind) \
                 VALUES ('knowledge/b', 'knowledge/a', 'references', 'extracted')",
                [],
            )
            .expect("link");
        let answer = "knowledge/b relates-to knowledge/c same rule\n\
                      knowledge/c relates-to knowledge/a same money\n";
        take_answer(&project.conn, &project.bundle, answer).expect("answer");
        let waiting = LinkReview::load(&project.bundle).expect("list").waiting;
        let first = waiting
            .iter()
            .find(|s| s.from == "knowledge/b")
            .expect("waiting");
        decide(&project.bundle, &[], std::slice::from_ref(&first.id)).expect("drop");

        assert_eq!(
            project.proposed(),
            [pair(Basis::Words, "knowledge/d", "knowledge/e")]
        );
    }

    #[cfg(unix)]
    #[test]
    fn an_entry_file_leading_out_of_the_folder_is_never_read() {
        use std::os::unix::fs::symlink;

        let project = Project::new();
        project.write("knowledge/a", "", "parcel");
        let root = &project.bundle.root;
        let outside = root.with_file_name("outside");
        std::fs::create_dir_all(outside.join("tribal")).expect("folder");
        std::fs::write(outside.join("note.md"), "parcel").expect("note");
        std::fs::write(outside.join("tribal/m.md"), "parcel").expect("memory");
        let link = |target: &std::path::Path, name: &str| {
            symlink(target, root.join(name)).expect("link");
        };
        link(&outside.join("note.md"), "knowledge/file.md");
        link(&outside, "knowledge/folder");
        link(&outside, "memory");
        link(&root.join("knowledge/a.md"), "knowledge/inside.md");
        let pipe = root.join("knowledge/pipe");
        let made = std::process::Command::new("mkfifo").arg(&pipe).status();
        assert!(made.expect("mkfifo").success());
        link(&pipe, "knowledge/piped.md");

        assert_eq!(
            project.proposed(),
            [(
                Basis::Words,
                "knowledge/a".to_string(),
                "knowledge/inside".to_string()
            )]
        );
        let computed = crate::entry_links::update::compute(
            &project.conn,
            &project.bundle,
            std::path::Path::new("."),
        )
        .expect("links");
        let left_out: Vec<(&str, &str)> = computed
            .unreadable
            .iter()
            .map(|(id, why)| (id.as_str(), why.as_str()))
            .collect();
        let out = "leads out of the knowledge folder";
        assert_eq!(
            left_out,
            [
                ("knowledge/file", out),
                ("knowledge/folder/note", out),
                ("knowledge/folder/tribal/m", out),
                ("knowledge/piped", "not a regular file"),
                ("memory/tribal/m", out),
            ]
        );
    }

    #[test]
    fn accepting_leaves_a_file_whose_frontmatter_does_not_start_it() {
        let project = Project::new();
        project.write("knowledge/a", "", "");
        project.write("knowledge/b", "", "");
        let file = project.bundle.root.join("knowledge/a.md");
        take_answer(
            &project.conn,
            &project.bundle,
            "knowledge/a relates-to knowledge/b why\n",
        )
        .expect("answer");
        let id = LinkReview::load(&project.bundle).expect("list").waiting[0]
            .id
            .clone();
        for lead in ["\u{feff}", "\n", "\u{feff}\r\n"] {
            let text = format!("{lead}---\ntype: T\ntitle: A\n---\n\nbody\n");
            std::fs::write(&file, &text).expect("write");

            let decided = decide(&project.bundle, std::slice::from_ref(&id), &[]).expect("decide");

            assert_eq!(decided.failed.len(), 1, "{lead:?}: {decided:?}");
            assert_eq!(std::fs::read_to_string(&file).expect("read"), text);
            let review = LinkReview::load(&project.bundle).expect("list");
            assert!(review.is_waiting("knowledge/a", "knowledge/b"), "{lead:?}");
        }
    }

    #[test]
    fn an_answer_is_taken_line_by_line_and_only_accepted_links_reach_a_file() {
        let project = Project::new();
        project.write("knowledge/a", "owner: me\n", "The body.");
        project.write("knowledge/b", "", "");
        project.write("knowledge/c", "", "");
        let long = "x".repeat(300);
        let answer = format!(
            "# remark\n```\n\n- `knowledge/a` supersedes knowledge/b.md {long}\n\
             knowledge/a relates-to knowledge/none why\n\
             src/pay.py relates-to knowledge/a why\n\
             knowledge/a likes knowledge/b why\n\
             knowledge/a relates-to knowledge/a why\n\
             knowledge/a relates-to knowledge/c\n"
        );

        let taken = take_answer(&project.conn, &project.bundle, &answer).expect("answer");

        assert_eq!((taken.stored, taken.waiting), (1, 1));
        assert_eq!(
            taken.errors,
            [
                "line 5: unknown entry 'knowledge/none'",
                "line 6: suggestions link entries, not code: 'src/pay.py'",
                "line 7: unknown relation 'likes' (use relates-to, supersedes, superseded-by or \
                 references)",
                "line 8: both entries are the same",
                "line 9: the reason is missing",
            ]
        );
        let id = LinkReview::load(&project.bundle).expect("list").waiting[0]
            .id
            .clone();
        let ids = std::slice::from_ref(&id);
        assert!(decide(&project.bundle, ids, ids).is_err());
        let file = project.bundle.root.join("knowledge/a.md");
        let before = std::fs::read_to_string(&file).expect("read");
        assert!(!before.contains("relates_to"));

        let accept = [id.clone(), "nothing".to_string()];
        let decided = decide(&project.bundle, &accept, &[]).expect("accept");

        assert_eq!(decided.accepted.len(), 1);
        assert_eq!(decided.unknown, ["nothing"]);
        let concept = project.bundle.read_concept("knowledge/a").expect("a");
        assert_eq!(concept.body, "The body.\n");
        assert_eq!(concept.ext_str("owner"), Some("me"));
        let link = &concept.ext("relates_to").expect("links")[0];
        assert_eq!(link["concept_id"].as_str(), Some("knowledge/b"));
        assert_eq!(link["relation"].as_str(), Some("supersedes"));
        assert_eq!(link["kind"].as_str(), Some("inferred"));
        assert_eq!(link["reason"].as_str(), Some(&long[..200]));
        assert!(
            LinkReview::load(&project.bundle)
                .expect("list")
                .waiting
                .is_empty()
        );
    }
}
