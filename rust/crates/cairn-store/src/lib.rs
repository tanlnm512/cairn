//! Store layer: `.kg` connection factory, vec0 helpers, canonical dump, atomic swap.

pub mod conn;
pub mod dump;
pub mod exec;
pub mod home;
pub mod paths;
pub mod schema;
pub mod swap;
pub mod vec0;

/// Env-mutating tests serialize here; values restore after the body.
#[cfg(test)]
pub(crate) static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
