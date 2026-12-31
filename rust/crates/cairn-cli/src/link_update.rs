//! Keeps the links of entries current after a command, and before one that reads them.

use std::path::Path;
use std::sync::OnceLock;

use cairn_query::entry_links::update::{Built, Mode, ensure_built, update_store};
use cairn_query::tools_km::Bundle;

use crate::env_vars::env_flag;

static SHOW_WARNING: OnceLock<fn(&str)> = OnceLock::new();

/// The command line sets how a warning looks; this module sits below the layout.
pub(crate) fn show_warnings_with(show: fn(&str)) {
    let _ = SHOW_WARNING.set(show);
}

fn warn(text: &str) {
    match SHOW_WARNING.get() {
        Some(show) => show(text),
        None => eprintln!("warning: {text}"),
    }
}

pub(crate) enum Event {
    EntrySaved,
    /// A command that failed and may have saved some of its entries.
    CommandFailed,
    CodeChanged,
}

/// Update the links after `event`; a failure warns and never changes the command's result.
pub(crate) fn after(event: Event, db: &Path, knowledge: &Path, workspace: &Path) {
    if env_flag("CAIRN_READ_ONLY") {
        return;
    }
    let bundle = Bundle::new(knowledge);
    match update_store(db, &bundle, workspace, Mode::IfChanged) {
        Ok(computed) => {
            if let Some(computed) = computed {
                computed.warn_unreadable();
            }
        }
        Err(why) => warn(&match event {
            Event::EntrySaved => format!(
                "the entry is saved, but its links could not be updated: {why}. \
                 `cairn sync` repairs them."
            ),
            Event::CommandFailed => format!(
                "the links of entries could not be updated: {why}. `cairn sync` repairs them."
            ),
            Event::CodeChanged => format!(
                "the index is updated, but the links of entries could not be updated: {why}. \
                 The next `cairn sync` tries again."
            ),
        }),
    }
}

/// Build the links of a store that has none yet, unless the store is read-only.
pub(crate) fn ready(db: &Path, knowledge: &Path, workspace: &Path) -> Built {
    let may_write = !env_flag("CAIRN_READ_ONLY");
    ensure_built(db, &Bundle::new(knowledge), workspace, may_write)
}
