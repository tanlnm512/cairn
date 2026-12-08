//! LLM task queue: agent-decoupled synthesis via OKF Task concepts.

mod complete;
mod index_rebuild;
mod queue;
mod record;
mod specs_doclink;
#[cfg(test)]
mod tests;

pub use complete::{
    CompleteOutcome, DropOutcome, MAX_REVISE_CYCLES, complete_task, drop_task, repo_head,
};
pub use index_rebuild::{
    DanglingPointer, KnowledgeIndexReport, StagedPointerRow, dangling_manifest_pointers,
    extract_relationships, rebuild_knowledge_index,
};
pub(crate) use queue::update_task;
pub use queue::{
    CLAIM_STALE_SECONDS, claim_task, create_task, latest_task, list_tasks, result_critic_status,
};
pub use record::{TASK_DIR, Task, get_task, read_result, yaml_display};
pub use specs_doclink::{
    apply_doc_link_edges, normalize_relationships, output_spec, parse_doc_link_result,
    queue_doc_link_tasks, validate_doc_link_edges,
};
