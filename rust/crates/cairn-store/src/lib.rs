//! Store layer: `.kg` connection factory, canonical dump, atomic swap.

pub mod conn;
pub mod dump;
pub mod exec;
pub mod home;
pub mod paths;
pub mod schema;
pub mod swap;

/// Env-mutating tests serialize here; values restore after the body.
#[cfg(test)]
pub(crate) static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
