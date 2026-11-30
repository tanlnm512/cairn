//! Parsing layer: per-language symbol/edge extraction over tree-sitter grammars.

pub mod generic;
pub mod model;
pub mod parser_apple;
pub mod parser_jvm;
pub mod parser_script;
pub mod parser_sys;
pub mod parser_web;
pub mod rationale;
pub mod registry;

pub use model::ParsedFile;
