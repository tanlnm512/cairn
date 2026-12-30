//! Staged knowledge ingestion: source adapters, classification, identity, outbox staging, and the approved-run executor.

mod adapters;
mod adr;
mod classify;
mod config;
mod executor;
mod identity;
mod parse;
mod pointers;
mod staging;
#[cfg(test)]
mod tests;

pub use adapters::{
    CONVERT_SUFFIXES, CONVERTED_ORIGIN, FED_ORIGIN, FED_REPO, INGEST_MAX_FILE_SIZE,
};
pub use classify::{Classification, classify_doc};
pub use config::{IngestConfig, ingest_config_with_warnings, load_ingest_config};
pub use executor::{
    EmbedPass, ExecutorReport, execute_manifest, predict_dangling, resolve_doc_refs,
};
pub use identity::{DocIdentity, build_identity};
pub use parse::{ParsedDoc, parse_source_doc};
pub use pointers::{DanglingPointer, StagedPointerRow, dangling_manifest_pointers};
pub use staging::{
    IngestManifest, MANIFEST_NAME, ManifestRow, SkippedRow, StagedEntry, StagedRow, run_ingest,
    run_ingest_with_bundle,
};
