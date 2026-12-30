//! Knowledge/memory-family tools: record, memory lifecycle, knowledge docs; responses are byte-parity frozen in `rust/golden/mcp/*.json`.

mod bundle;
mod concept;
mod critic;
mod entries;
mod flow_workflow;
mod knowledge_docs;
mod knowledge_index;
mod knowledge_rank;
mod link_review;
mod memory;
mod memory_capture;
mod memory_lifecycle;
mod memory_search;
mod modules;
mod refs;
mod scoring;
#[cfg(test)]
mod tests;
mod tools;
mod util;
mod validate;
mod workflow;
mod yaml;

pub(crate) use bundle::resolve_lenient;
pub use bundle::{Bundle, BundleLockGuard, DOCUMENT_PAGES_PREFIX};
pub use concept::Concept;
pub(crate) use concept::write_file_atomic;
pub use critic::{CriticResult, critic_concept};
pub use entries::{
    EntryKind, accept_link, entry_kind, is_current_entry, is_promoted_memory, keep_accepted_links,
    kind_label, mirror_relation, normalize_relationships,
};
pub(crate) use entries::{hash_str, inherit_accepted_links};
pub use flow_workflow::{
    DEFAULT_FLOW_STEP_LIMIT, FlowFacts, flow_to_workflow, gather_flow_facts, generate_flow_tool,
};
pub use knowledge_docs::{
    DOC_STATUSES, add_document, add_document_with_slug, delete_doc_vectors, delete_document,
    doc_concept_id, doc_type_slug, get_document, list_documents, normalize_doc_id,
    resolve_doc_concept_id, update_status,
};
pub use knowledge_index::{ChainMember, doc_islands, resolve_knowledge_doc, supersede_chain};
pub use knowledge_rank::{
    KnowledgeHit, keyword_knowledge_docs, knowledge_vectors_exist, search_knowledge_docs,
    vector_knowledge_docs,
};
pub use link_review::{Added, LinkReview, Suggestion};
pub use memory::{
    DEFAULT_CRITIC_SCORE, DRAFT_TTL_DAYS, STANCES, TIER_ORDER, TIERS, create_memory, decay,
    delete_memory, demote_memory, fmt_score, get_memory, is_pending, list_memories,
    parse_memory_timestamp, promote_memory, rel_cid, round3, store_memory, tier_for_score,
    write_validity,
};
pub(crate) use memory_capture::mark_superseded;
pub use memory_capture::{CaptureResult, capture_draft, capture_memory};
pub use memory_lifecycle::{
    BatchCriticResult, DraftReview, EvolveResult, ReflectSummary, archived_secs, batch_critic,
    consolidate_memories, draft_id, evolve_memory, expire_drafts, pending_drafts, purge_archived,
    reflect_store, review_drafts,
};
pub use memory_search::{
    MemoryFilter, MemoryRankings, configured_embed_model, memory_is_current, memory_vectors_exist,
    rank_memories, record_references_batch, unembedded_memory_hint,
};
pub(crate) use memory_search::{recall_for_code, record_internal_reference};
pub use modules::{ModuleResolutionError, module_match_params, resolve_module};
pub use refs::{
    FILE_EXTENSIONS, extract_file_refs, extract_symbol_refs, file_exists, path_match_params,
    symbol_exists,
};
pub use scoring::{compute_score, graph_verification, score_memory};
pub use tools::{knowledge_add, knowledge_status, record_memory, split_csv, trace_workflow_tool};
pub(crate) use util::instant_key;
pub use util::{
    BASE_STOP_WORDS, RedactionCounts, ToolError, failure_signature, format_iso_utc,
    iso_utc_date_now, iso_utc_micros, iso_utc_now, parse_iso_ts, simple_tokenize, slug_segment,
    slugify, strip_private_data, strip_private_data_counted, title_case, ys,
};
pub use validate::{
    StaleConcept, check_bundle, is_leftover, resolve_successor, validate_paths_stale,
};
pub use workflow::{
    StaleStep, WorkflowStalenessReport, WorkflowStep, WorkflowSyncResult, WorkflowTrace,
    add_workflow, check_all_workflows, check_workflow_staleness, render_steps_body,
    resolve_workflow, sync_workflow, sync_workflow_opts, trace_workflow,
};
pub use yaml::emit_yaml;
