//! The embedding loop over documents, knowledge and memories, and the vectors it stores.

use std::collections::HashMap;

use cairn_store::swap::StorePin;
use rusqlite::Connection;

use crate::embeddings::{
    ConceptSource, ConceptText, EmbedEnv, chunk_memory_body, embed_texts, knowledge_chunk,
    resolve_embed_env,
};
use crate::timefmt::now_iso;

// Any working backend takes this text, which tells a rejected text from a dead backend.
const PROBE_TEXT: &str = "cairn";

/// The embedding backend, resolved once for a whole run.
pub struct Embedder(EmbedEnv);

impl Embedder {
    pub fn resolve() -> Result<Self, String> {
        resolve_embed_env().map(Self)
    }

    /// The model name stored with every vector.
    pub fn model(&self) -> &str {
        &self.0.model
    }

    fn embed(&self, texts: &[String]) -> Result<Vec<Vec<u8>>, String> {
        embed_texts(&self.0, texts).map(|(vectors, _dim)| vectors)
    }
}

/// One document, memory or passage; its texts are embedded and stored together.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unit {
    pub key: String,
    pub texts: Vec<String>,
}

/// The units to embed and the count of those whose vectors are current.
#[derive(Debug, Default)]
pub struct Backlog {
    pub pending: Vec<Unit>,
    pub up_to_date: usize,
}

/// Units stored, keys of the units the backend rejected, and units whose text changed
/// before they could be stored.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct PassCounts {
    pub embedded: usize,
    pub rejected: Vec<String>,
    pub changed: usize,
}

/// Why a pass ended early; `left` counts its units without a vector.
#[derive(Debug)]
pub struct Stopped {
    pub reason: String,
    pub left: usize,
}

/// The knowledge documents without a vector of their current text under `model`.
pub fn knowledge_backlog(
    conn: &Connection,
    concepts: &dyn ConceptSource,
    model: &str,
) -> Result<Backlog, String> {
    let stored = stored_chunks(
        conn,
        "SELECT doc_id, chunk FROM knowledge_embeddings WHERE model = ?1 AND chunk_index = 0",
        model,
    )?;
    Ok(backlog(concepts, "knowledge/", &stored, |concept| {
        let chunk = knowledge_chunk(concept);
        if chunk.trim().is_empty() {
            Vec::new()
        } else {
            vec![chunk]
        }
    }))
}

/// The memories whose stored chunks under `model` differ from their current ones.
pub fn memory_backlog(
    conn: &Connection,
    concepts: &dyn ConceptSource,
    model: &str,
) -> Result<Backlog, String> {
    let stored = stored_chunks(
        conn,
        "SELECT doc_id, chunk FROM memory_embeddings WHERE model = ?1 ORDER BY doc_id, chunk_index",
        model,
    )?;
    Ok(backlog(concepts, "memory/", &stored, chunk_memory_body))
}

fn stored_chunks(
    conn: &Connection,
    sql: &str,
    model: &str,
) -> Result<HashMap<String, Vec<String>>, String> {
    let mut stmt = conn.prepare(sql).map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([model], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })
        .map_err(|e| e.to_string())?;
    let mut stored: HashMap<String, Vec<String>> = HashMap::new();
    for row in rows {
        let (doc_id, chunk) = row.map_err(|e| e.to_string())?;
        stored.entry(doc_id).or_default().push(chunk);
    }
    Ok(stored)
}

fn backlog(
    concepts: &dyn ConceptSource,
    prefix: &str,
    stored: &HashMap<String, Vec<String>>,
    texts_of: impl Fn(&ConceptText) -> Vec<String>,
) -> Backlog {
    let mut backlog = Backlog::default();
    for key in concepts.list(prefix) {
        let Some(concept) = concepts.read(&key) else {
            continue;
        };
        let texts = texts_of(&concept);
        if texts.is_empty() {
            continue;
        }
        if stored.get(&key) == Some(&texts) {
            backlog.up_to_date += 1;
        } else {
            backlog.pending.push(Unit { key, texts });
        }
    }
    backlog
}

/// Store the vector of one knowledge document.
pub fn store_knowledge(
    conn: &Connection,
    model: &str,
    unit: &Unit,
    vectors: &[Vec<u8>],
) -> Result<(), String> {
    for (chunk, vector) in unit.texts.iter().zip(vectors) {
        conn.execute(
            "INSERT INTO knowledge_embeddings \
             (doc_id, chunk_index, model, dim, vec, chunk, embedded_at) \
             VALUES (?1, 0, ?2, ?3, ?4, ?5, ?6) \
             ON CONFLICT(doc_id, chunk_index, model) DO UPDATE SET \
             dim=excluded.dim, vec=excluded.vec, chunk=excluded.chunk, \
             embedded_at=excluded.embedded_at",
            rusqlite::params![unit.key, model, dim_of(vector), vector, chunk, now_iso()],
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Replace the chunks of one memory under `model`; the caller holds the transaction.
pub fn store_memory(
    conn: &Connection,
    model: &str,
    unit: &Unit,
    vectors: &[Vec<u8>],
) -> Result<(), String> {
    conn.execute(
        "DELETE FROM memory_embeddings WHERE doc_id = ?1 AND model = ?2",
        rusqlite::params![unit.key, model],
    )
    .map_err(|e| e.to_string())?;
    for (index, (chunk, vector)) in unit.texts.iter().zip(vectors).enumerate() {
        conn.execute(
            "INSERT INTO memory_embeddings \
             (doc_id, chunk_index, model, dim, vec, chunk, embedded_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            rusqlite::params![
                unit.key,
                index as i64,
                model,
                dim_of(vector),
                vector,
                chunk,
                now_iso()
            ],
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn dim_of(vector: &[u8]) -> i64 {
    (vector.len() / size_of::<f32>()) as i64
}

/// Remove the vectors of knowledge documents whose file is gone.
pub fn reap_knowledge(conn: &Connection, concepts: &dyn ConceptSource) -> Result<usize, String> {
    reap_gone(
        conn,
        concepts,
        "SELECT DISTINCT doc_id FROM knowledge_embeddings",
        "DELETE FROM knowledge_embeddings WHERE doc_id = ?1",
    )
}

pub(crate) fn reap_gone(
    conn: &Connection,
    concepts: &dyn ConceptSource,
    stored_ids_sql: &str,
    delete_sql: &str,
) -> Result<usize, String> {
    let doc_ids: Vec<String> = {
        let mut stmt = conn.prepare(stored_ids_sql).map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<_, _>>().map_err(|e| e.to_string())?
    };
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    let mut removed = 0;
    // Only a missing file reads as gone; unreadable concepts are kept.
    for doc_id in doc_ids
        .iter()
        .filter(|id| concepts.exists(id) == Some(false))
    {
        removed += tx
            .execute(delete_sql, [doc_id])
            .map_err(|e| e.to_string())?;
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(removed)
}

/// A unit with the vectors of its texts.
pub type Embedded<'a> = (&'a Unit, Vec<Vec<u8>>);

/// Writes one embedded batch and returns how many of its units it stored.
pub type WriteBatch<'a> = dyn FnMut(&[Embedded]) -> Result<usize, String> + 'a;

/// Writes the vectors of one unit, in the order of its texts; false leaves the unit out.
pub type StoreUnit<'a> = dyn FnMut(&Connection, &Unit, &[Vec<u8>]) -> Result<bool, String> + 'a;

/// Embed `units` in requests of at most `batch_size` texts and hand each batch to
/// `write`, with no lock held; `progress` takes units done and total.
pub fn run(
    embedder: &Embedder,
    units: &[Unit],
    batch_size: usize,
    write: &mut WriteBatch,
    progress: &mut dyn FnMut(usize, usize),
) -> Result<PassCounts, Stopped> {
    let mut counts = PassCounts::default();
    let stopped = |reason: String, embedded: usize| Stopped {
        reason,
        left: units.len() - embedded,
    };
    if batch_size == 0 {
        return Err(stopped("batch_size must be >= 1".to_string(), 0));
    }
    let mut rest = units;
    while !rest.is_empty() {
        let (batch, tail) = rest.split_at(batch_len(rest, batch_size));
        rest = tail;
        let answered = embed_batch(embedder, batch);
        if !answered.vectors.is_empty() {
            let stored =
                write(&answered.vectors).map_err(|reason| stopped(reason, counts.embedded))?;
            counts.embedded += stored;
            counts.changed += answered.vectors.len() - stored;
        }
        counts.rejected.extend(answered.rejected);
        if let Some(reason) = answered.backend_error {
            return Err(stopped(reason, counts.embedded));
        }
        let done = counts.embedded + counts.changed + counts.rejected.len();
        progress(done, units.len());
    }
    Ok(counts)
}

// A unit larger than `batch_size` still goes, alone.
fn batch_len(units: &[Unit], batch_size: usize) -> usize {
    let mut texts = 0;
    let fitting = units.iter().take_while(|unit| {
        texts += unit.texts.len();
        texts <= batch_size
    });
    fitting.count().max(1)
}

#[derive(Default)]
struct Answered<'a> {
    vectors: Vec<Embedded<'a>>,
    rejected: Vec<String>,
    backend_error: Option<String>,
}

fn embed_batch<'a>(embedder: &Embedder, batch: &'a [Unit]) -> Answered<'a> {
    let mut answered = Answered::default();
    let texts: Vec<String> = batch.iter().flat_map(|unit| unit.texts.clone()).collect();
    if let Ok(vectors) = embedder.embed(&texts) {
        let mut vectors = vectors.into_iter();
        answered.vectors = batch
            .iter()
            .map(|unit| (unit, vectors.by_ref().take(unit.texts.len()).collect()))
            .collect();
        return answered;
    }
    for unit in batch {
        match embedder.embed(&unit.texts) {
            Ok(vectors) => answered.vectors.push((unit, vectors)),
            Err(_) if embedder.embed(&[PROBE_TEXT.to_string()]).is_ok() => {
                answered.rejected.push(unit.key.clone())
            }
            Err(reason) => {
                answered.backend_error = Some(reason);
                break;
            }
        }
    }
    answered
}

/// Store a batch in one transaction under the build lock; returns the units `store` wrote.
pub fn commit(
    conn: &Connection,
    pin: &StorePin,
    batch: &[Embedded],
    store: &mut StoreUnit,
) -> Result<usize, String> {
    let _guard = pin.write_lock()?;
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    let mut stored = 0;
    for (unit, vectors) in batch {
        stored += usize::from(store(&tx, unit, vectors)?);
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(stored)
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};

    use cairn_embed::{floats_to_blob, hash_vec};

    use super::*;
    use crate::embeddings::{Transport, reap_orphaned_memory_embeddings};

    const MODEL: &str = "hash-256-v1";

    /// Concepts by id; an id in `unreadable` has a file that cannot be read.
    #[derive(Default)]
    struct Docs {
        concepts: BTreeMap<String, ConceptText>,
        unreadable: BTreeSet<String>,
    }

    impl Docs {
        fn put(&mut self, id: &str, title: &str, body: &str) {
            let concept = ConceptText {
                title: Some(title.to_string()),
                body: body.to_string(),
                ..Default::default()
            };
            self.concepts.insert(id.to_string(), concept);
        }
    }

    impl ConceptSource for Docs {
        fn list(&self, prefix: &str) -> Vec<String> {
            let ids = self.concepts.keys().filter(|id| id.starts_with(prefix));
            ids.cloned().collect()
        }

        fn read(&self, concept_id: &str) -> Option<ConceptText> {
            self.concepts.get(concept_id).cloned()
        }

        fn exists(&self, concept_id: &str) -> Option<bool> {
            Some(self.concepts.contains_key(concept_id) || self.unreadable.contains(concept_id))
        }
    }

    struct Store {
        _dir: tempfile::TempDir,
        db: PathBuf,
        conn: Connection,
        pin: StorePin,
    }

    fn store() -> Store {
        let dir = tempfile::tempdir().expect("temp dir");
        let db = dir.path().join("store.kg");
        let (conn, pin) = StorePin::open(&db).expect("open");
        Store {
            _dir: dir,
            db,
            conn,
            pin,
        }
    }

    type Row = (String, i64, i64, Vec<u8>, String);

    /// `(doc_id, chunk_index, dim, vec, chunk)` of every row under `MODEL`.
    fn rows(conn: &Connection, table: &str) -> Vec<Row> {
        let sql = format!(
            "SELECT doc_id, chunk_index, dim, vec, chunk FROM {table} \
             WHERE model = ?1 AND embedded_at IS NOT NULL ORDER BY doc_id, chunk_index"
        );
        let mut stmt = conn.prepare(&sql).expect("prepare");
        let mapped = stmt
            .query_map([MODEL], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })
            .expect("query");
        mapped.map(|row| row.expect("row")).collect()
    }

    fn hashed(doc_id: &str, chunk_index: i64, chunk: &str) -> Row {
        let floats: Vec<f32> = hash_vec(chunk).iter().map(|&v| v as f32).collect();
        let vector = floats_to_blob(&floats);
        (doc_id.into(), chunk_index, 256, vector, chunk.into())
    }

    fn unit(key: &str, texts: &[&str]) -> Unit {
        Unit {
            key: key.to_string(),
            texts: texts.iter().map(|t| t.to_string()).collect(),
        }
    }

    type StoreFn = fn(&Connection, &str, &Unit, &[Vec<u8>]) -> Result<(), String>;

    fn pass(
        embedder: &Embedder,
        store: &Store,
        units: &[Unit],
        batch_size: usize,
        write: StoreFn,
    ) -> Result<PassCounts, Stopped> {
        run(
            embedder,
            units,
            batch_size,
            &mut |batch| {
                commit(
                    &store.conn,
                    &store.pin,
                    batch,
                    &mut |conn, unit, vectors| {
                        write(conn, embedder.model(), unit, vectors).map(|()| true)
                    },
                )
            },
            &mut |_, _| {},
        )
    }

    fn hash_embedder() -> Embedder {
        Embedder(EmbedEnv {
            transport: Transport::Hash,
            model: MODEL.to_string(),
        })
    }

    #[test]
    fn a_pass_stores_missing_and_outdated_texts_once() {
        let store = store();
        let embedder = hash_embedder();
        let mut docs = Docs::default();
        docs.put("knowledge/spec/rule", "Rule", "topic alpha");
        docs.put("knowledge/spec/empty", "", "");
        docs.put("memory/tribal/why", "Retry", "Intro\nWhy: reason\n");

        let knowledge = knowledge_backlog(&store.conn, &docs, MODEL).expect("knowledge");
        let memory = memory_backlog(&store.conn, &docs, MODEL).expect("memory");
        assert_eq!(
            knowledge.pending,
            [unit("knowledge/spec/rule", &["Rule topic alpha"])]
        );
        assert_eq!(
            memory.pending,
            [unit("memory/tribal/why", &["Retry Intro", "Why: reason"])]
        );
        pass(&embedder, &store, &knowledge.pending, 32, store_knowledge).expect("knowledge pass");
        pass(&embedder, &store, &memory.pending, 32, store_memory).expect("memory pass");
        assert_eq!(
            rows(&store.conn, "knowledge_embeddings"),
            [hashed("knowledge/spec/rule", 0, "Rule topic alpha")]
        );
        assert_eq!(
            rows(&store.conn, "memory_embeddings"),
            [
                hashed("memory/tribal/why", 0, "Retry Intro"),
                hashed("memory/tribal/why", 1, "Why: reason"),
            ]
        );

        for backlog in [
            knowledge_backlog(&store.conn, &docs, MODEL).expect("knowledge"),
            memory_backlog(&store.conn, &docs, MODEL).expect("memory"),
        ] {
            assert_eq!((backlog.pending.len(), backlog.up_to_date), (0, 1));
        }
        let other_model = memory_backlog(&store.conn, &docs, "other").expect("other model");
        assert_eq!(other_model.pending.len(), 1);

        docs.put("knowledge/spec/rule", "Rule", "topic beta");
        docs.put("memory/tribal/why", "Retry", "Intro");
        let knowledge = knowledge_backlog(&store.conn, &docs, MODEL).expect("knowledge");
        let memory = memory_backlog(&store.conn, &docs, MODEL).expect("memory");
        pass(&embedder, &store, &knowledge.pending, 32, store_knowledge).expect("knowledge pass");
        pass(&embedder, &store, &memory.pending, 32, store_memory).expect("memory pass");
        assert_eq!(
            rows(&store.conn, "knowledge_embeddings"),
            [hashed("knowledge/spec/rule", 0, "Rule topic beta")]
        );
        assert_eq!(
            rows(&store.conn, "memory_embeddings"),
            [hashed("memory/tribal/why", 0, "Retry Intro")]
        );
    }

    #[test]
    fn reaping_removes_only_the_vectors_of_gone_files() {
        let store = store();
        let mut docs = Docs::default();
        for area in ["knowledge", "memory"] {
            docs.put(&format!("{area}/live"), "Live", "text");
            docs.unreadable.insert(format!("{area}/locked"));
        }
        for id in ["live", "locked", "gone"] {
            let knowledge = unit(&format!("knowledge/{id}"), &["a"]);
            store_knowledge(&store.conn, MODEL, &knowledge, &[vec![0; 4]]).expect("knowledge");
            let memory = unit(&format!("memory/{id}"), &["a", "b"]);
            store_memory(&store.conn, MODEL, &memory, &[vec![0; 4], vec![0; 4]]).expect("memory");
        }

        assert_eq!(reap_knowledge(&store.conn, &docs), Ok(1));
        assert_eq!(reap_orphaned_memory_embeddings(&store.conn, &docs), Ok(2));

        let ids = |table| -> Vec<String> {
            let rows = rows(&store.conn, table).into_iter();
            rows.map(|row| row.0).collect()
        };
        assert_eq!(
            ids("knowledge_embeddings"),
            ["knowledge/live", "knowledge/locked"]
        );
        assert_eq!(
            ids("memory_embeddings"),
            [
                "memory/live",
                "memory/live",
                "memory/locked",
                "memory/locked"
            ]
        );
    }

    /// The texts of each request a loopback embeddings server took.
    type Requests = Arc<Mutex<Vec<Vec<String>>>>;

    /// An embedder on a loopback server: `answer` picks the status of request `n`,
    /// and a 200 answers each text with the vector `[length, 0]`.
    fn server_embedder(
        answer: impl Fn(usize, &[String]) -> u16 + Send + 'static,
    ) -> (Embedder, Requests) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let base = format!("http://{}", listener.local_addr().expect("addr"));
        let requests = Requests::default();
        let taken = Arc::clone(&requests);
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let texts = request_texts(&stream);
                let n = taken.lock().expect("lock").len();
                taken.lock().expect("lock").push(texts.clone());
                let status = answer(n, &texts);
                let data: Vec<_> = texts
                    .iter()
                    .enumerate()
                    .map(|(i, t)| serde_json::json!({"index": i, "embedding": [t.len(), 0]}))
                    .collect();
                let body = serde_json::json!({ "data": data }).to_string();
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        let transport = Transport::Server {
            base,
            model: "m".to_string(),
            api_key: None,
        };
        let model = MODEL.to_string();
        (Embedder(EmbedEnv { transport, model }), requests)
    }

    fn request_texts(mut stream: &TcpStream) -> Vec<String> {
        let mut raw = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            let n = stream.read(&mut buf).expect("read");
            assert!(n > 0, "request ended early");
            raw.extend_from_slice(&buf[..n]);
            let text = String::from_utf8_lossy(&raw);
            let Some((_, body)) = text.split_once("\r\n\r\n") else {
                continue;
            };
            if let Ok(json) = serde_json::from_str::<serde_json::Value>(body) {
                return serde_json::from_value(json["input"].clone()).expect("input");
            }
        }
    }

    /// `(doc_id, chunk_index, length the server answered)` of every memory row.
    fn lengths(conn: &Connection) -> Vec<(String, i64, f32)> {
        let first = |vector: &[u8]| f32::from_le_bytes(vector[..4].try_into().expect("f32"));
        let rows = rows(conn, "memory_embeddings").into_iter();
        rows.map(|row| (row.0, row.1, first(&row.3))).collect()
    }

    fn build_lock_free(db: &Path) -> bool {
        cairn_store::swap::build_lock(db).is_ok()
    }

    #[test]
    fn requests_hold_whole_units_and_leave_the_build_lock_free() {
        let store = store();
        let db = store.db.clone();
        let (embedder, requests) =
            server_embedder(move |_, _| if build_lock_free(&db) { 200 } else { 400 });
        let units = [
            unit("memory/a", &["a", "aa"]),
            unit("memory/b", &["b", "bb", "bbb"]),
            unit("memory/c", &["cccc"]),
            unit("memory/d", &["d", "dd", "ddd", "dddd", "ddddd"]),
            unit("memory/e", &["e"]),
        ];
        let mut seen = Vec::new();
        let counts = run(
            &embedder,
            &units,
            4,
            &mut |batch| {
                commit(
                    &store.conn,
                    &store.pin,
                    batch,
                    &mut |conn, unit, vectors| {
                        store_memory(conn, MODEL, unit, vectors).map(|()| true)
                    },
                )
            },
            &mut |done, total| seen.push((done, total)),
        )
        .expect("pass");

        assert_eq!((counts.embedded, counts.rejected.len()), (5, 0));
        let sizes: Vec<usize> = requests
            .lock()
            .expect("lock")
            .iter()
            .map(Vec::len)
            .collect();
        assert_eq!(sizes, [2, 4, 5, 1]);
        assert_eq!(seen, [(1, 5), (3, 5), (4, 5), (5, 5)]);
        let stored = lengths(&store.conn);
        assert_eq!(stored.len(), 12);
        assert_eq!(stored[3], ("memory/b".to_string(), 1, 2.0));
        assert_eq!(stored[5], ("memory/c".to_string(), 0, 4.0));
    }

    #[test]
    fn a_rejected_text_fails_alone() {
        let store = store();
        let (embedder, _) = server_embedder(|_, texts| {
            if texts.iter().any(|t| t == "REJECT") {
                400
            } else {
                200
            }
        });
        let units = [
            unit("memory/a", &["a"]),
            unit("memory/b", &["fine", "REJECT"]),
            unit("memory/c", &["c"]),
        ];
        let counts = pass(&embedder, &store, &units, 8, store_memory).expect("pass");

        assert_eq!((counts.embedded, counts.changed), (2, 0));
        assert_eq!(counts.rejected, ["memory/b"]);
        assert_eq!(
            lengths(&store.conn),
            [("memory/a".into(), 0, 1.0), ("memory/c".into(), 0, 1.0)]
        );
    }

    #[test]
    fn a_dead_backend_stops_the_pass_and_keeps_finished_vectors() {
        let store = store();
        // Takes the first batch and, of the second, only its first unit alone.
        let (embedder, requests) = server_embedder(|n, _| if n == 0 || n == 2 { 200 } else { 401 });
        let units = ["a", "b", "c", "d", "e"].map(|k| unit(&format!("memory/{k}"), &[k]));
        let stopped = pass(&embedder, &store, &units, 2, store_memory).expect_err("stops");

        assert_eq!(stopped.left, 2);
        assert!(stopped.reason.contains("HTTP 401"), "{}", stopped.reason);
        assert_eq!(requests.lock().expect("lock").len(), 5);
        let ids: Vec<String> = lengths(&store.conn).into_iter().map(|r| r.0).collect();
        assert_eq!(ids, ["memory/a", "memory/b", "memory/c"]);
    }

    #[test]
    fn a_held_build_lock_stops_the_pass_without_a_vector() {
        let store = store();
        let embedder = hash_embedder();
        let units = [unit("memory/a", &["a"]), unit("memory/b", &["b"])];
        let held = cairn_store::swap::build_lock(&store.db).expect("lock");
        let stopped = pass(&embedder, &store, &units, 1, store_memory).expect_err("locked");
        drop(held);

        assert_eq!(stopped.left, 2);
        assert!(stopped.reason.contains("build lock"), "{}", stopped.reason);
        assert!(lengths(&store.conn).is_empty());
        let none = pass(&embedder, &store, &units, 0, store_memory).expect_err("batch size");
        assert_eq!(none.reason, "batch_size must be >= 1");
    }
}
