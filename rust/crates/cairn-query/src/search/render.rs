//! The text and JSON shapes of a search answer, shared by `cairn search` and
//! the MCP `search` tool.

use serde_json::{Map, Value, json};

use super::{CODE_NOT_SEARCHED, HitDetail, Neighbor, SearchHit, SearchResponse, Surface};
use crate::tools_flow::Provenance;
use crate::tools_km::round3;

/// The text answer: header, `Cached:` line, one block per hit in rank order,
/// then the notes. With no hits it is the empty-result line, which the CLI
/// prints on stderr.
pub fn render_text(response: &SearchResponse, surface: Surface) -> String {
    if response.hits.is_empty() {
        return empty_text(response, surface);
    }
    let mut lines = vec![format!(
        "=== search: \"{}\" (scope {}, mode {}, {} hit(s)) ===",
        response.query,
        response.scope.as_str(),
        response.mode.as_str(),
        response.hits.len()
    )];
    if let Some(cached) = &response.cached {
        lines.push(cached.line(rerun_flag(surface)));
    }
    for (index, hit) in response.hits.iter().enumerate() {
        push_hit_block(&mut lines, index + 1, hit, workspace_of(response, index));
    }
    let mut notes = all_notes(response).peekable();
    if notes.peek().is_some() {
        lines.push(String::new());
        lines.extend(notes.map(|note| format!("Note: {note}")));
    }
    lines.join("\n")
}

/// The no-hit reply: the CLI's stderr line, or the MCP result suggesting a
/// wider search. Of the notes only the one about unsearched code is shown.
pub fn empty_text(response: &SearchResponse, surface: Surface) -> String {
    let empty = match surface {
        Surface::Cli => format!("No results for '{}'.", response.query),
        Surface::Mcp => format!(
            "No results for '{}' (scope {}, mode {}). Try scope all or mode keyword.",
            response.query,
            response.scope.as_str(),
            response.mode.as_str()
        ),
    };
    let code_note = response
        .notes
        .iter()
        .filter(|note| note.starts_with(CODE_NOT_SEARCHED))
        .map(|note| format!("Note: {note}"));
    std::iter::once(empty)
        .chain(response.term_hint.clone())
        .chain(code_note)
        .collect::<Vec<_>>()
        .join("\n")
}

fn all_notes(response: &SearchResponse) -> impl Iterator<Item = &String> {
    response.notes.iter().chain(&response.term_hint)
}

/// The `--json` document; `errors` is present only with `--all-stores`.
pub fn render_json(response: &SearchResponse) -> Value {
    let hits: Vec<Value> = response
        .hits
        .iter()
        .enumerate()
        .map(|(index, hit)| hit_json(index + 1, hit, workspace_of(response, index)))
        .collect();
    let mut doc = Map::new();
    doc.insert("query".into(), json!(response.query));
    doc.insert("scope".into(), json!(response.scope.as_str()));
    doc.insert("mode".into(), json!(response.mode.as_str()));
    doc.insert("backend".into(), json!(response.backend));
    doc.insert(
        "cached".into(),
        response.cached.as_ref().map_or(Value::Null, cached_json),
    );
    doc.insert("hits".into(), Value::Array(hits));
    doc.insert(
        "notes".into(),
        json!(all_notes(response).collect::<Vec<_>>()),
    );
    if let Some(stores) = &response.stores {
        doc.insert("errors".into(), json!(stores.errors));
    }
    Value::Object(doc)
}

fn rerun_flag(surface: Surface) -> &'static str {
    match surface {
        Surface::Cli => "--no-cache",
        Surface::Mcp => "cache=false",
    }
}

fn workspace_of(response: &SearchResponse, index: usize) -> Option<&str> {
    response
        .stores
        .as_ref()
        .and_then(|stores| stores.workspaces.get(index))
        .map(String::as_str)
}

fn push_hit_block(lines: &mut Vec<String>, rank: usize, hit: &SearchHit, workspace: Option<&str>) {
    lines.push(format!(
        "{rank}. [{}] {}  {}",
        hit.layer.as_str(),
        hit.title,
        hit.location
    ));
    lines.push(format!(
        "   id {} · score {:.4} · via {}",
        hit.id,
        hit.score,
        via_names(hit).join("+")
    ));
    for booster in &hit.boosted_by {
        lines.push(format!(
            "   boosted by {} \"{}\" (stance {})",
            booster.id,
            booster.title,
            booster.stance.as_deref().unwrap_or("none")
        ));
    }
    if let Some(excerpt) = &hit.excerpt {
        lines.push(format!("   > {excerpt}"));
    }
    if let Some(workspace) = workspace {
        lines.push(format!("   workspace {workspace}"));
    }
    if let HitDetail::Code(code) = &hit.detail
        && let Some(neighbors) = &code.neighbors
    {
        for (label, list) in [
            ("callers", &neighbors.callers),
            ("callees", &neighbors.callees),
        ] {
            if list.is_empty() {
                continue;
            }
            let shown: Vec<String> = list
                .iter()
                .map(|n| format!("{} {} ({})", n.kind, n.name, n.file_path))
                .collect();
            lines.push(format!("   {label}: {}", shown.join(", ")));
        }
    }
}

fn via_names(hit: &SearchHit) -> Vec<&'static str> {
    hit.via.iter().map(|list| list.as_str()).collect()
}

/// A number as the text shows it to 4 decimals, so JSON and text agree.
fn four_decimals(value: f64) -> Value {
    json!(format!("{value:.4}").parse::<f64>().unwrap_or(value))
}

fn cached_json(provenance: &Provenance) -> Value {
    json!({
        "tool": provenance.tool,
        "intent": provenance.intent,
        "match": four_decimals(provenance.similarity),
        "confirmed": provenance.confirmations,
        "reused": provenance.reuses,
        "since": provenance.since,
    })
}

fn neighbors_json(list: &[Neighbor]) -> Value {
    list.iter()
        .map(|n| json!({"kind": n.kind, "name": n.name, "file_path": n.file_path}))
        .collect()
}

fn hit_json(rank: usize, hit: &SearchHit, workspace: Option<&str>) -> Value {
    let boosted_by: Vec<Value> = hit
        .boosted_by
        .iter()
        .map(|b| json!({"id": b.id, "title": b.title, "stance": b.stance}))
        .collect();
    let mut entry = Map::new();
    entry.insert("rank".into(), json!(rank));
    entry.insert("layer".into(), json!(hit.layer.as_str()));
    entry.insert("id".into(), json!(hit.id));
    entry.insert("title".into(), json!(hit.title));
    entry.insert("location".into(), json!(hit.location));
    entry.insert("score".into(), four_decimals(hit.score));
    entry.insert("via".into(), json!(via_names(hit)));
    entry.insert("boosted_by".into(), Value::Array(boosted_by));
    entry.insert("excerpt".into(), json!(hit.excerpt));
    match &hit.detail {
        HitDetail::Code(code) => {
            entry.insert("kind".into(), json!(code.kind));
            entry.insert("name".into(), json!(code.name));
            entry.insert("qualified_name".into(), json!(code.qualified_name));
            entry.insert("file_path".into(), json!(code.file_path));
            entry.insert("line".into(), json!(code.line));
            entry.insert("repo".into(), json!(code.repo));
            if let Some(neighbors) = &code.neighbors {
                entry.insert("callers".into(), neighbors_json(&neighbors.callers));
                entry.insert("callees".into(), neighbors_json(&neighbors.callees));
            }
        }
        HitDetail::Docs(docs) => {
            entry.insert("source".into(), json!(docs.source.as_str()));
            if let Some(page_id) = &docs.page_id {
                entry.insert("page_id".into(), json!(page_id));
            }
            if let Some(heading_path) = &docs.heading_path {
                entry.insert("heading_path".into(), json!(heading_path));
            }
        }
        HitDetail::Memory(memory) => {
            entry.insert("tier".into(), json!(memory.tier));
            entry.insert("stance".into(), json!(memory.stance));
            entry.insert(
                "refs_verified".into(),
                json!(memory.refs_verified.map(round3)),
            );
            entry.insert("superseded".into(), json!(memory.superseded));
        }
    }
    if let Some(workspace) = workspace {
        entry.insert("workspace".into(), json!(workspace));
    }
    Value::Object(entry)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::search::{
        Booster, CodeHit, DocSource, DocsHit, Layer, ListName, MemoryHit, Mode, Neighbors, Scope,
        StoresReport,
    };

    fn code_hit(neighbors: Option<Neighbors>) -> SearchHit {
        SearchHit {
            layer: Layer::Code,
            id: "sym:s1".into(),
            title: "function ledger::post_ledger".into(),
            location: "src/ledger.rs:12  [app]".into(),
            score: 0.040_487_804,
            via: vec![ListName::Keyword, ListName::Vector],
            boosted_by: vec![
                Booster {
                    id: "mem:memory/tribal/ledger-rule".into(),
                    title: "Ledger rule".into(),
                    stance: Some("preferred".into()),
                },
                Booster {
                    id: "mem:memory/tribal/old-rule".into(),
                    title: "Old rule".into(),
                    stance: None,
                },
            ],
            excerpt: None,
            detail: HitDetail::Code(CodeHit {
                symbol_id: "s1".into(),
                kind: "function".into(),
                name: "post_ledger".into(),
                qualified_name: Some("ledger::post_ledger".into()),
                file_path: "src/ledger.rs".into(),
                line: Some(12),
                repo: "app".into(),
                neighbors,
            }),
        }
    }

    fn response(hits: Vec<SearchHit>) -> SearchResponse {
        SearchResponse {
            query: "ledger".into(),
            scope: Scope::All,
            mode: Mode::Hybrid,
            backend: Some("hash".into()),
            ranked_by_vectors: true,
            cached: Some(Provenance {
                memory: "memory/paths/post".into(),
                tool: "search".into(),
                intent: "post a ledger entry".into(),
                similarity: 0.91234,
                confirmations: 2,
                reuses: 3,
                since: "2026-06-01".into(),
            }),
            hits,
            notes: vec![
                "generated pages have no vectors and were not searched in semantic mode.".into(),
            ],
            term_hint: None,
            stores: None,
        }
    }

    fn every_layer() -> SearchResponse {
        let passage = SearchHit {
            layer: Layer::Docs,
            id: "doc:wiki/documents/ledger-guide#0".into(),
            title: "Ledger guide \u{203a} Posting".into(),
            location: "page wiki/documents/ledger-guide".into(),
            score: 0.016_393_442,
            via: vec![ListName::Keyword],
            boosted_by: Vec::new(),
            excerpt: Some("Every ledger entry balances.".into()),
            detail: HitDetail::Docs(DocsHit {
                source: DocSource::Passage,
                page_id: Some("wiki/documents/ledger-guide".into()),
                heading_path: Some("Posting".into()),
            }),
        };
        let memory = SearchHit {
            layer: Layer::Memory,
            id: "mem:memory/tribal/ledger-rule".into(),
            title: "decision \"Ledger rule\"".into(),
            location: "(tribal, refs-verified=0.667, stance=preferred) [STALE]".into(),
            score: 0.015_873_015,
            via: vec![ListName::Vector],
            boosted_by: Vec::new(),
            excerpt: Some("Post through post_ledger.".into()),
            detail: HitDetail::Memory(MemoryHit {
                memory_type: "decision".into(),
                tier: "tribal".into(),
                stance: Some("preferred".into()),
                refs_verified: Some(2.0 / 3.0),
                superseded: false,
                stale: true,
            }),
        };
        response(vec![code_hit(None), passage, memory])
    }

    fn keys(value: &Value) -> Vec<&str> {
        value
            .as_object()
            .expect("object")
            .keys()
            .map(String::as_str)
            .collect()
    }

    #[test]
    fn text_follows_the_ux_layout_and_differs_by_surface_only_in_the_cached_line() {
        let answer = every_layer();
        let cli = render_text(&answer, Surface::Cli);
        assert_eq!(
            cli,
            "=== search: \"ledger\" (scope all, mode hybrid, 3 hit(s)) ===\n\
             Cached: accepted search path memory/paths/post (match 0.91, confirmed 2x, reused 3x, since 2026-06-01); --no-cache searches afresh\n\
             1. [code] function ledger::post_ledger  src/ledger.rs:12  [app]\n   \
             id sym:s1 · score 0.0405 · via keyword+vector\n   \
             boosted by mem:memory/tribal/ledger-rule \"Ledger rule\" (stance preferred)\n   \
             boosted by mem:memory/tribal/old-rule \"Old rule\" (stance none)\n\
             2. [docs] Ledger guide \u{203a} Posting  page wiki/documents/ledger-guide\n   \
             id doc:wiki/documents/ledger-guide#0 · score 0.0164 · via keyword\n   \
             > Every ledger entry balances.\n\
             3. [memory] decision \"Ledger rule\"  (tribal, refs-verified=0.667, stance=preferred) [STALE]\n   \
             id mem:memory/tribal/ledger-rule · score 0.0159 · via vector\n   \
             > Post through post_ledger.\n\
             \n\
             Note: generated pages have no vectors and were not searched in semantic mode."
        );
        assert_eq!(
            render_text(&answer, Surface::Mcp),
            cli.replace(
                "; --no-cache searches afresh",
                "; cache=false searches afresh"
            )
        );

        let neighbors = Neighbors {
            callers: vec![
                Neighbor {
                    kind: "function".into(),
                    name: "close_books".into(),
                    file_path: "src/books.rs".into(),
                },
                Neighbor {
                    kind: "method".into(),
                    name: "Ledger.sync".into(),
                    file_path: "src/sync.rs".into(),
                },
            ],
            callees: Vec::new(),
        };
        let mut stores = response(vec![code_hit(Some(neighbors))]);
        stores.cached = None;
        stores.notes.clear();
        stores.stores = Some(StoresReport {
            workspaces: vec!["/work/alpha".into()],
            errors: BTreeMap::from([("/work/gamma".into(), "no store".into())]),
        });
        let text = render_text(&stores, Surface::Cli);
        let tail: Vec<&str> = text.lines().skip(5).collect();
        assert_eq!(
            tail,
            [
                "   workspace /work/alpha",
                "   callers: function close_books (src/books.rs), method Ledger.sync (src/sync.rs)",
            ]
        );
    }

    #[test]
    fn json_keys_follow_the_ux_order_per_layer() {
        let doc = render_json(&every_layer());
        assert_eq!(
            keys(&doc),
            [
                "query", "scope", "mode", "backend", "cached", "hits", "notes"
            ]
        );
        assert_eq!(
            doc["cached"],
            json!({"tool": "search", "intent": "post a ledger entry", "match": 0.9123,
                   "confirmed": 2, "reused": 3, "since": "2026-06-01"})
        );
        let common = [
            "rank",
            "layer",
            "id",
            "title",
            "location",
            "score",
            "via",
            "boosted_by",
            "excerpt",
        ];
        let hit_keys: Vec<Vec<&str>> = doc["hits"]
            .as_array()
            .expect("hits")
            .iter()
            .map(|hit| keys(hit)[common.len()..].to_vec())
            .collect();
        assert_eq!(
            hit_keys,
            [
                vec![
                    "kind",
                    "name",
                    "qualified_name",
                    "file_path",
                    "line",
                    "repo"
                ],
                vec!["source", "page_id", "heading_path"],
                vec!["tier", "stance", "refs_verified", "superseded"],
            ]
        );
        let code = &doc["hits"][0];
        assert_eq!(keys(code)[..common.len()], common);
        assert_eq!(
            (code["rank"].clone(), code["score"].clone()),
            (json!(1), json!(0.0405))
        );
        assert_eq!(code["via"], json!(["keyword", "vector"]));
        assert_eq!(code["boosted_by"][1]["stance"], Value::Null);
        assert_eq!(doc["hits"][2]["refs_verified"], json!(0.667));

        let mut stores = response(vec![code_hit(Some(Neighbors::default()))]);
        stores.stores = Some(StoresReport {
            workspaces: vec!["/work/alpha".into()],
            errors: BTreeMap::from([("/work/gamma".into(), "no store".into())]),
        });
        let doc = render_json(&stores);
        assert_eq!(keys(&doc).last(), Some(&"errors"));
        assert_eq!(doc["errors"], json!({"/work/gamma": "no store"}));
        assert_eq!(
            keys(&doc["hits"][0])[common.len() + 6..],
            ["callers", "callees", "workspace"]
        );
    }

    #[test]
    fn no_hits_give_the_empty_copy_of_each_surface() {
        let mut empty = response(Vec::new());
        empty.scope = Scope::Code;
        empty.mode = Mode::Semantic;
        assert_eq!(
            render_text(&empty, Surface::Cli),
            "No results for 'ledger'."
        );
        assert_eq!(
            render_text(&empty, Surface::Mcp),
            "No results for 'ledger' (scope code, mode semantic). Try scope all or mode keyword."
        );
        assert_eq!(render_json(&empty)["hits"], json!([]));
    }
}
