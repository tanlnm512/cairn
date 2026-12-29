//! The links of the knowledge graph, from what an entry names to what the store holds.

pub mod mentions;
pub mod read;
mod resolve;
pub mod suggest;
pub mod update;

/// A link between two entries, one row of `knowledge_edges`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryLink {
    pub doc_id: String,
    pub related_id: String,
    pub relation: String,
    pub kind: String,
    pub origin: String,
}

/// A link from an entry to code, one row of `knowledge_code_links`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeLink {
    pub doc_id: String,
    pub target_kind: String,
    pub path: String,
    pub name: String,
    pub line: Option<i64>,
    pub origin: String,
}
