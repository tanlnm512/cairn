//! Knowledge/memory-family tools: recall/record, memory lifecycle, knowledge docs, compass router; responses are byte-parity frozen in `rust/golden/mcp/*.json`.

mod bundle;
mod compass_flow;
mod compass_module;
mod concept;
mod critic;
mod knowledge_docs;
mod knowledge_index;
mod knowledge_search;
mod memory;
mod memory_capture;
mod memory_lifecycle;
mod memory_search;
mod refs;
mod router;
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
pub use compass_flow::{
    DEFAULT_FLOW_STEP_LIMIT, FlowFacts, flow_coverage_key, flow_facts_yaml, flow_to_workflow,
    gather_flow_facts, generate_flow_compass, generate_flow_tool, generate_flow_workflow,
};
pub use compass_module::{
    CompassFacts, FlowGapEntry, FlowGaps, KeyFile, ModuleResolutionError,
    compass_concept_from_body, compass_facts_yaml, detect_flow_gaps, detect_gaps,
    find_compass_concept, gather_module_facts, generate_compass, is_promoted_memory,
    module_match_params, resolve_module,
};
pub use concept::Concept;
pub(crate) use concept::write_file_atomic;
pub use critic::{
    CriticResult, critic_concept, critic_concept_opts, preserved_concept_notes, splice_notes,
    split_notes,
};
pub use knowledge_docs::{
    DOC_STATUSES, add_document, add_document_with_slug, delete_document, doc_concept_id,
    doc_type_slug, get_document, list_documents, normalize_doc_id, resolve_doc_concept_id,
    update_status,
};
pub(crate) use knowledge_index::knowledge_doc_ids;
pub use knowledge_index::{
    ChainMember, RelatedDoc, doc_islands, doc_link_tasks, related_docs, resolve_knowledge_doc,
    supersede_chain,
};
pub use knowledge_search::{
    KnowledgeHit, search_knowledge_docs, search_knowledge_docs_with_threshold,
};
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
pub(crate) use memory_search::record_internal_reference;
pub use memory_search::{
    configured_embed_model, memory_is_current, record_references_batch, search_memory,
    unembedded_memory_hint,
};
pub use refs::{
    FILE_EXTENSIONS, extract_file_refs, extract_symbol_refs, file_exists, path_match_params,
    symbol_exists,
};
pub use router::classify_intent;
pub use scoring::{compute_score, graph_verification, score_memory};
pub use tools::{
    RouteOutcome, ask_compass, get_compass, knowledge_add, knowledge_search, knowledge_status,
    recall_memory, record_memory, route_query, router_display, search_knowledge, split_csv,
    trace_workflow_tool,
};
pub(crate) use util::instant_key;
pub use util::{
    BASE_STOP_WORDS, RedactionCounts, ToolError, failure_signature, format_iso_utc,
    iso_utc_date_now, iso_utc_micros, iso_utc_now, parse_iso_ts, simple_tokenize, slug_segment,
    slugify, strip_private_data, strip_private_data_counted, title_case, ys,
};
pub use validate::{StaleConcept, check_bundle, resolve_successor, validate_paths_stale};
pub use workflow::{
    StaleStep, WorkflowStalenessReport, WorkflowStep, WorkflowSyncResult, WorkflowTrace,
    add_workflow, check_all_workflows, check_workflow_staleness, render_steps_body,
    resolve_workflow, sync_workflow, sync_workflow_opts, trace_workflow,
};
pub use yaml::emit_yaml;
