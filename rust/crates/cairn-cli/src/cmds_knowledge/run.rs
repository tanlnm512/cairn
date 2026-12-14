//! Knowledge-layer command dispatch.

use super::args::{
    CompassGroup, KnowledgeCommand, KnowledgeGroup, MemoryGroup, SkillGroup, TaskGroup, WikiGroup,
    WorkflowGroup,
};
use super::compass::{
    compass_flow, compass_flow_gaps, compass_gaps, compass_generate, compass_list, compass_validate,
};
use super::docs::{
    knowledge_add, knowledge_chain, knowledge_embed, knowledge_export, knowledge_impact,
    knowledge_import, knowledge_ingest, knowledge_islands, knowledge_list, knowledge_rebuild,
    knowledge_related, knowledge_remove, knowledge_search, knowledge_status, validate_cmd,
    validate_paths_cmd, verify_cmd,
};
use super::helpers::{MEMORY_TYPES, usage_error};
use super::memory::{
    memory_batch_critic, memory_capture, memory_consolidate, memory_decay, memory_demote,
    memory_digest, memory_embed, memory_evolve, memory_forget, memory_list, memory_promote,
    memory_purge, memory_record, memory_reflect, memory_review, memory_search, memory_stats,
    memory_timeline,
};
use super::skill::skill_generate;
use super::task_queue::{task_claim, task_complete, task_drop, task_list, task_show};
use super::wiki::{wiki_enrich, wiki_export, wiki_generate, wiki_retry, wiki_search, wiki_status};
use super::wiki_documents::{wiki_import, wiki_remove, wiki_show};
use super::workflow::{workflow_add, workflow_sync, workflow_trace};
use std::process::ExitCode;

/// Run a knowledge-layer command.
pub fn run(command: KnowledgeCommand) -> ExitCode {
    match command {
        KnowledgeCommand::Knowledge { command } => run_knowledge(command),
        KnowledgeCommand::Memory { command } => run_memory(command),
        KnowledgeCommand::Wiki { command } => run_wiki(command),
        KnowledgeCommand::Compass { command } => run_compass(command),
        KnowledgeCommand::Skill { command } => match command {
            SkillGroup::Generate {
                selectors,
                output,
                top_k,
                top_n,
                repo,
                db,
                polish,
                knowledge,
            } => skill_generate(
                &selectors,
                output.as_deref(),
                top_k,
                top_n,
                repo.as_deref(),
                db.as_deref(),
                polish,
                knowledge.as_deref(),
            ),
        },
        KnowledgeCommand::Task { command } => run_task(command),
        KnowledgeCommand::Validate { knowledge } => validate_cmd(knowledge.as_deref()),
        KnowledgeCommand::ValidatePaths {
            db,
            knowledge,
            mark,
        } => validate_paths_cmd(db.as_deref(), knowledge.as_deref(), mark),
        KnowledgeCommand::Verify {
            doc_path,
            db,
            knowledge,
        } => verify_cmd(&doc_path, db.as_deref(), knowledge.as_deref()),
    }
}

fn run_knowledge(group: KnowledgeGroup) -> ExitCode {
    match group {
        KnowledgeGroup::Add {
            file,
            body,
            title,
            doc_type,
            tags,
            affects,
            affects_modules,
            epic,
            resource,
            description,
        } => knowledge_add(
            file.as_deref(),
            body.as_deref(),
            &title,
            &doc_type,
            &tags,
            &affects,
            &affects_modules,
            &epic,
            &resource,
            description.as_deref(),
        ),
        KnowledgeGroup::Import {
            dir_path,
            doc_type,
            tags,
            affects,
        } => knowledge_import(&dir_path, &doc_type, &tags, &affects),
        KnowledgeGroup::Ingest {
            files,
            dirs,
            repos,
            do_ingest,
            include_drafts,
            outbox,
        } => knowledge_ingest(
            &files,
            &dirs,
            &repos,
            do_ingest,
            include_drafts,
            outbox.as_deref(),
        ),
        KnowledgeGroup::Rebuild { db } => knowledge_rebuild(db.as_deref()),
        KnowledgeGroup::Embed { db, batch_size } => knowledge_embed(db.as_deref(), batch_size),
        KnowledgeGroup::Islands { as_json, db } => knowledge_islands(as_json, db.as_deref()),
        KnowledgeGroup::Related {
            doc_id,
            as_json,
            db,
        } => knowledge_related(&doc_id, as_json, db.as_deref()),
        KnowledgeGroup::Chain {
            doc_id,
            as_json,
            db,
        } => knowledge_chain(&doc_id, as_json, db.as_deref()),
        KnowledgeGroup::Search {
            query,
            limit,
            threshold,
            as_json,
            db,
        } => knowledge_search(&query, limit, threshold, as_json, db.as_deref()),
        KnowledgeGroup::List {
            doc_type,
            status,
            tag,
            as_json,
        } => knowledge_list(
            doc_type.as_deref(),
            status.as_deref(),
            tag.as_deref(),
            as_json,
        ),
        KnowledgeGroup::Impact { query, db, limit } => {
            knowledge_impact(&query, db.as_deref(), limit)
        }
        KnowledgeGroup::Remove { doc_id, db } => knowledge_remove(&doc_id, db.as_deref()),
        KnowledgeGroup::Status { doc_id, new_status } => knowledge_status(&doc_id, &new_status),
        KnowledgeGroup::Export { out } => knowledge_export(&out),
        KnowledgeGroup::Workflow { command } => run_workflow(command),
    }
}

fn run_workflow(group: WorkflowGroup) -> ExitCode {
    match group {
        WorkflowGroup::Add {
            title,
            steps_raw,
            steps_file,
            tags,
            affects,
            affects_modules,
            resource,
        } => workflow_add(
            &title,
            &steps_raw,
            steps_file.as_deref(),
            &tags,
            &affects,
            &affects_modules,
            &resource,
        ),
        WorkflowGroup::Trace { reference, as_json } => workflow_trace(&reference, as_json),
        WorkflowGroup::Sync {
            reference,
            all,
            dry_run,
            max_steps,
            db,
            knowledge,
        } => workflow_sync(
            reference.as_deref(),
            all,
            dry_run,
            max_steps,
            db.as_deref(),
            knowledge.as_deref(),
        ),
    }
}

fn run_memory(group: MemoryGroup) -> ExitCode {
    match group {
        MemoryGroup::Record {
            mtype,
            title,
            body,
            resource,
            confidence,
            recurrence_key,
            stance,
            db,
            knowledge,
        } => {
            if !MEMORY_TYPES.contains(&mtype.as_str()) {
                return usage_error(
                    "memory record [OPTIONS] MTYPE TITLE",
                    &format!(
                        "Invalid value for 'MTYPE': '{mtype}' is not one of {}.",
                        MEMORY_TYPES
                            .iter()
                            .map(|t| format!("'{t}'"))
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                );
            }
            memory_record(
                &mtype,
                &title,
                &body,
                resource.as_deref(),
                confidence,
                recurrence_key.as_deref(),
                stance.as_deref(),
                db.as_deref(),
                knowledge.as_deref(),
            )
        }
        MemoryGroup::Search {
            query,
            tier,
            as_of,
            limit,
            db,
            knowledge,
        } => memory_search(
            &query,
            tier.as_deref(),
            as_of.as_deref(),
            limit,
            db.as_deref(),
            knowledge.as_deref(),
        ),
        MemoryGroup::Timeline { symbol, knowledge } => {
            memory_timeline(&symbol, knowledge.as_deref())
        }
        MemoryGroup::List {
            tier,
            tag,
            db,
            knowledge,
        } => memory_list(
            tier.as_deref(),
            tag.as_deref(),
            db.as_deref(),
            knowledge.as_deref(),
        ),
        MemoryGroup::Review {
            keep,
            drop,
            db,
            knowledge,
        } => memory_review(&keep, &drop, db.as_deref(), knowledge.as_deref()),
        MemoryGroup::Stats { knowledge } => memory_stats(knowledge.as_deref()),
        MemoryGroup::Digest {
            limit,
            db,
            knowledge,
        } => memory_digest(limit, db.as_deref(), knowledge.as_deref()),
        MemoryGroup::Promote {
            path,
            db,
            knowledge,
        } => memory_promote(&path, db.as_deref(), knowledge.as_deref()),
        MemoryGroup::Decay { db, knowledge } => memory_decay(db.as_deref(), knowledge.as_deref()),
        MemoryGroup::Forget {
            memory_path,
            db,
            knowledge,
        } => memory_forget(&memory_path, db.as_deref(), knowledge.as_deref()),
        MemoryGroup::Demote {
            memory_path,
            tier,
            db,
            knowledge,
        } => memory_demote(&memory_path, &tier, db.as_deref(), knowledge.as_deref()),
        MemoryGroup::Purge {
            max_days,
            dry_run,
            db,
            knowledge,
        } => memory_purge(max_days, dry_run, db.as_deref(), knowledge.as_deref()),
        MemoryGroup::Reflect { db, knowledge } => {
            memory_reflect(db.as_deref(), knowledge.as_deref())
        }
        MemoryGroup::Evolve {
            memory_path,
            title,
            body,
            db,
            knowledge,
        } => memory_evolve(
            &memory_path,
            title.as_deref(),
            body.as_deref(),
            db.as_deref(),
            knowledge.as_deref(),
        ),
        MemoryGroup::Capture {
            session_transcript,
            session_transcript_stdin,
            session_id,
            db,
            knowledge,
        } => memory_capture(
            session_transcript.as_deref(),
            session_transcript_stdin,
            &session_id,
            db.as_deref(),
            knowledge.as_deref(),
        ),
        MemoryGroup::Embed {
            db,
            knowledge,
            batch_size,
            no_reap,
        } => memory_embed(db.as_deref(), knowledge.as_deref(), batch_size, !no_reap),
        MemoryGroup::BatchCritic { db, knowledge } => {
            memory_batch_critic(db.as_deref(), knowledge.as_deref())
        }
        MemoryGroup::Consolidate { db, knowledge } => {
            memory_consolidate(db.as_deref(), knowledge.as_deref())
        }
    }
}

fn run_wiki(group: WikiGroup) -> ExitCode {
    match group {
        WikiGroup::Generate {
            repo,
            db,
            knowledge,
            dry_run,
            show_rejections,
            llm,
            pages,
            diagrams,
            refine_catalog,
            force,
        } => wiki_generate(
            repo.as_deref(),
            db.as_deref(),
            knowledge.as_deref(),
            dry_run,
            show_rejections,
            llm,
            pages,
            diagrams,
            refine_catalog,
            force,
        ),
        WikiGroup::Search {
            query,
            limit,
            threshold,
            db,
            knowledge,
        } => wiki_search(
            &query,
            limit,
            threshold,
            db.as_deref(),
            knowledge.as_deref(),
        ),
        WikiGroup::Import {
            path,
            dry_run,
            no_redact,
            db,
            knowledge,
        } => wiki_import(
            &path,
            dry_run,
            no_redact,
            db.as_deref(),
            knowledge.as_deref(),
        ),
        WikiGroup::Show {
            page_id,
            db: _,
            knowledge,
        } => wiki_show(&page_id, knowledge.as_deref()),
        WikiGroup::Remove {
            page_id,
            db,
            knowledge,
        } => wiki_remove(&page_id, db.as_deref(), knowledge.as_deref()),
        WikiGroup::Status { repo, knowledge } => wiki_status(repo.as_deref(), knowledge.as_deref()),
        WikiGroup::Retry { repo, knowledge } => wiki_retry(repo.as_deref(), knowledge.as_deref()),
        WikiGroup::Export {
            out_dir,
            force,
            knowledge,
        } => wiki_export(&out_dir, force, knowledge.as_deref()),
        WikiGroup::Enrich {
            page_id,
            repo,
            all,
            knowledge,
        } => wiki_enrich(
            page_id.as_deref(),
            repo.as_deref(),
            all,
            knowledge.as_deref(),
        ),
    }
}

fn run_compass(group: CompassGroup) -> ExitCode {
    match group {
        CompassGroup::List { knowledge } => compass_list(knowledge.as_deref()),
        CompassGroup::Validate { db, knowledge } => {
            compass_validate(db.as_deref(), knowledge.as_deref())
        }
        CompassGroup::Generate {
            module,
            repo,
            use_llm,
            db,
            knowledge,
            dry_run,
            show_rejections,
        } => compass_generate(
            &module,
            repo.as_deref(),
            db.as_deref(),
            knowledge.as_deref(),
            use_llm,
            dry_run,
            show_rejections,
        ),
        CompassGroup::Gaps { db, knowledge } => compass_gaps(db.as_deref(), knowledge.as_deref()),
        CompassGroup::Flow {
            entry,
            db,
            knowledge,
            dry_run,
            as_workflow,
            max_steps,
            use_llm,
            entry_id,
        } => compass_flow(
            &entry,
            db.as_deref(),
            knowledge.as_deref(),
            dry_run,
            as_workflow,
            max_steps,
            use_llm,
            entry_id.as_deref(),
        ),
        CompassGroup::FlowGaps {
            min_edges,
            generate,
            limit,
            dry_run,
            db,
            knowledge,
        } => compass_flow_gaps(
            min_edges,
            generate,
            limit,
            dry_run,
            db.as_deref(),
            knowledge.as_deref(),
        ),
    }
}

fn run_task(group: TaskGroup) -> ExitCode {
    match group {
        TaskGroup::List {
            status,
            kind,
            kind_prefix,
            knowledge,
        } => task_list(
            status.as_deref(),
            kind.as_deref(),
            kind_prefix.as_deref(),
            knowledge.as_deref(),
        ),
        TaskGroup::Show { task_id, knowledge } => task_show(&task_id, knowledge.as_deref()),
        TaskGroup::Claim {
            task_id,
            assigned_to,
            knowledge,
        } => task_claim(&task_id, &assigned_to, knowledge.as_deref()),
        TaskGroup::Complete {
            task_id,
            result,
            result_file,
            claimer,
            db,
            knowledge,
        } => task_complete(
            &task_id,
            result.as_deref(),
            result_file.as_deref(),
            &claimer,
            db.as_deref(),
            knowledge.as_deref(),
        ),
        TaskGroup::Drop {
            task_id,
            by,
            force,
            knowledge,
        } => task_drop(&task_id, &by, force, knowledge.as_deref()),
    }
}
