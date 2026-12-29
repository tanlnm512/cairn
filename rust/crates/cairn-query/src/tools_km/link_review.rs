//! Suggested links that wait for the user, and the pairs the user dropped.

use std::collections::HashSet;
use std::path::PathBuf;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::bundle::Bundle;
use super::concept::write_file_atomic;
use super::entries::entry_kind;
use super::util::{ToolError, err, iso_utc_now};

// Below the top level: an older uninstaller refuses names it does not know there.
const REVIEW_FILE: &str = "knowledge/link-review.json";
const VERSION: u64 = 1;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion {
    pub id: String,
    pub from: String,
    pub to: String,
    pub relation: String,
    pub reason: String,
    pub suggested_at: String,
}

#[derive(Debug, PartialEq, Eq)]
struct DroppedPair {
    entries: [String; 2],
    dropped_at: String,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Added {
    Waiting,
    DroppedBefore,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct LinkReview {
    pub waiting: Vec<Suggestion>,
    dropped: Vec<DroppedPair>,
}

fn pair(a: &str, b: &str) -> [String; 2] {
    let mut entries = [a.to_string(), b.to_string()];
    entries.sort();
    entries
}

fn text(value: &Value, key: &str) -> Option<String> {
    value[key].as_str().map(str::to_string)
}

fn list<T>(value: &Value, key: &str, item: fn(&Value) -> Option<T>) -> Result<Vec<T>, String> {
    value[key]
        .as_array()
        .and_then(|items| items.iter().map(item).collect())
        .ok_or_else(|| format!("\"{key}\" is not a list of pairs"))
}

fn suggestion(value: &Value) -> Option<Suggestion> {
    Some(Suggestion {
        id: text(value, "id")?,
        from: text(value, "from")?,
        to: text(value, "to")?,
        relation: text(value, "relation")?,
        reason: text(value, "reason")?,
        suggested_at: text(value, "suggested_at")?,
    })
}

fn dropped_pair(value: &Value) -> Option<DroppedPair> {
    let [a, b] = value["entries"].as_array()?.as_slice() else {
        return None;
    };
    Some(DroppedPair {
        entries: pair(a.as_str()?, b.as_str()?),
        dropped_at: text(value, "dropped_at")?,
    })
}

impl LinkReview {
    /// Read the list; a missing file is an empty one.
    pub fn load(bundle: &Bundle) -> Result<LinkReview, ToolError> {
        let path = Self::path(bundle);
        let raw = match std::fs::read_to_string(&path) {
            Ok(raw) => raw,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return err(format!("{}: {e}", path.display())),
        };
        Self::parse(&raw).map_err(|why| ToolError(format!("{}: {why}", path.display())))
    }

    /// Write the list if it differs from the file; a file that cannot be read is never replaced.
    pub fn save(&self, bundle: &Bundle) -> Result<(), ToolError> {
        // Compared before locking, because the lock creates a missing knowledge folder.
        if Self::load(bundle)? == *self {
            return Ok(());
        }
        let _lock = bundle.lock()?;
        let path = Self::path(bundle);
        let failed = |e: std::io::Error| ToolError(format!("{}: {e}", path.display()));
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder).map_err(failed)?;
        }
        let body = format!("{:#}\n", self.to_json());
        write_file_atomic(&path, body.as_bytes()).map_err(failed)
    }

    pub fn is_waiting(&self, a: &str, b: &str) -> bool {
        let wanted = pair(a, b);
        self.waiting.iter().any(|s| pair(&s.from, &s.to) == wanted)
    }

    pub fn is_dropped(&self, a: &str, b: &str) -> bool {
        let wanted = pair(a, b);
        self.dropped.iter().any(|d| d.entries == wanted)
    }

    /// Put a suggestion on the list, in place of the one that waits for the same pair.
    pub fn suggest(&mut self, from: &str, to: &str, relation: &str, reason: &str) -> Added {
        if self.is_dropped(from, to) {
            return Added::DroppedBefore;
        }
        let unchanged = self
            .waiting
            .iter()
            .any(|s| s.from == from && s.to == to && s.relation == relation && s.reason == reason);
        if !unchanged {
            let replaced = pair(from, to);
            self.waiting.retain(|s| pair(&s.from, &s.to) != replaced);
            self.waiting.push(Suggestion {
                id: self.free_id(&[from, relation, to, reason]),
                from: from.to_string(),
                to: to.to_string(),
                relation: relation.to_string(),
                reason: reason.to_string(),
                suggested_at: iso_utc_now(),
            });
            self.tidy();
        }
        Added::Waiting
    }

    /// Move a waiting suggestion to the dropped pairs.
    pub fn drop_pair(&mut self, id: &str) -> Option<Suggestion> {
        let at = self.waiting.iter().position(|s| s.id == id)?;
        let suggestion = self.waiting.remove(at);
        self.dropped.push(DroppedPair {
            entries: pair(&suggestion.from, &suggestion.to),
            dropped_at: iso_utc_now(),
        });
        self.tidy();
        Some(suggestion)
    }

    pub(crate) fn rename(&mut self, old_id: &str, new_id: &str) {
        let follow = |id: &mut String| {
            if id == old_id {
                *id = new_id.to_string();
            }
        };
        for suggestion in &mut self.waiting {
            follow(&mut suggestion.from);
            follow(&mut suggestion.to);
        }
        for dropped in &mut self.dropped {
            dropped.entries.iter_mut().for_each(follow);
            dropped.entries.sort();
        }
        self.tidy();
    }

    /// Forget waiting pairs that are linked or lost an entry, and dropped pairs that lost a file.
    pub fn prune(&mut self, bundle: &Bundle, linked: &dyn Fn(&str, &str) -> bool) {
        // A file that exists but cannot be read is not gone.
        let gone = |id: &str| {
            bundle
                .concept_file(id)
                .map_or(true, |file| matches!(file.try_exists(), Ok(false)))
        };
        self.waiting.retain(|s| {
            [&s.from, &s.to]
                .iter()
                .all(|id| entry_kind(id).is_some() && !gone(id))
                && !linked(&s.from, &s.to)
                && !linked(&s.to, &s.from)
        });
        self.dropped
            .retain(|d| !d.entries.iter().any(|id| gone(id)));
    }

    fn path(bundle: &Bundle) -> PathBuf {
        bundle.root.join(REVIEW_FILE)
    }

    fn parse(raw: &str) -> Result<LinkReview, String> {
        let value: Value = serde_json::from_str(raw).map_err(|e| e.to_string())?;
        if value["version"].as_u64() != Some(VERSION) {
            return Err(format!("not version {VERSION} of the review list"));
        }
        let mut review = LinkReview {
            waiting: list(&value, "waiting", suggestion)?,
            dropped: list(&value, "dropped", dropped_pair)?,
        };
        review.tidy();
        Ok(review)
    }

    fn to_json(&self) -> Value {
        let waiting: Vec<Value> = self
            .waiting
            .iter()
            .map(|s| {
                json!({
                    "id": s.id, "from": s.from, "to": s.to, "relation": s.relation,
                    "reason": s.reason, "suggested_at": s.suggested_at,
                })
            })
            .collect();
        let dropped: Vec<Value> = self
            .dropped
            .iter()
            .map(|d| json!({"entries": d.entries, "dropped_at": d.dropped_at}))
            .collect();
        json!({"version": VERSION, "waiting": waiting, "dropped": dropped})
    }

    fn free_id(&self, content: &[&str]) -> String {
        let hex: String = Sha256::digest(content.join("\n").as_bytes())
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let mut length = 8;
        while length < hex.len() && self.waiting.iter().any(|s| s.id == hex[..length]) {
            length += 1;
        }
        hex[..length].to_string()
    }

    /// One entry per pair, never waiting and dropped at once, in a fixed order.
    fn tidy(&mut self) {
        self.dropped.retain(|d| d.entries[0] != d.entries[1]);
        self.dropped
            .sort_by(|a, b| (&a.entries, &a.dropped_at).cmp(&(&b.entries, &b.dropped_at)));
        self.dropped.dedup_by(|a, b| a.entries == b.entries);
        let mut taken: HashSet<[String; 2]> =
            self.dropped.iter().map(|d| d.entries.clone()).collect();
        self.waiting
            .sort_by(|a, b| (&b.suggested_at, &b.id).cmp(&(&a.suggested_at, &a.id)));
        // newest first here, so the newest of two suggestions for one pair stays
        self.waiting
            .retain(|s| s.from != s.to && taken.insert(pair(&s.from, &s.to)));
        self.waiting.reverse();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bundle() -> (tempfile::TempDir, Bundle) {
        let dir = tempfile::tempdir().expect("tempdir");
        let bundle = Bundle::new(dir.path().join("folder"));
        (dir, bundle)
    }

    fn write_entry(bundle: &Bundle, id: &str) {
        let path = bundle.root.join(format!("{id}.md"));
        std::fs::create_dir_all(path.parent().expect("parent")).expect("folder");
        std::fs::write(path, "body\n").expect("write");
    }

    #[test]
    fn one_suggestion_waits_per_pair_and_a_dropped_pair_stays_dropped() {
        let (_dir, bundle) = bundle();
        let mut review = LinkReview::load(&bundle).expect("no list");
        review.save(&bundle).expect("nothing to write");
        assert!(!bundle.root.exists());

        review.suggest("knowledge/a", "knowledge/b", "relates-to", "first");
        let first = review.waiting[0].id.clone();
        review.suggest("knowledge/b", "knowledge/a", "references", "second");
        assert_eq!(review.waiting.len(), 1);
        let second = review.waiting[0].id.clone();
        assert_ne!(first, second);
        assert!(review.drop_pair(&first).is_none());
        assert!(review.drop_pair(&second).is_some());
        review.save(&bundle).expect("save");

        let mut review = LinkReview::load(&bundle).expect("load");
        assert!(review.is_dropped("knowledge/a", "knowledge/b"));
        assert_eq!(
            review.suggest("knowledge/a", "knowledge/b", "supersedes", "again"),
            Added::DroppedBefore
        );
        assert!(review.waiting.is_empty());
    }

    #[test]
    fn prune_forgets_pairs_that_are_linked_or_lost_an_entry() {
        let (_dir, bundle) = bundle();
        for id in [
            "knowledge/a",
            "knowledge/b",
            "knowledge/c",
            "memory/drafts/d",
        ] {
            write_entry(&bundle, id);
        }
        let mut review = LinkReview::default();
        for (from, to) in [
            ("knowledge/a", "knowledge/b"),
            ("knowledge/a", "knowledge/c"),
            ("knowledge/a", "memory/drafts/d"),
            ("knowledge/a", "knowledge/gone"),
        ] {
            review.suggest(from, to, "relates-to", "r");
        }
        for to in ["memory/drafts/d", "knowledge/gone"] {
            review.suggest("knowledge/b", to, "relates-to", "r");
            let id = review
                .waiting
                .iter()
                .find(|s| s.from == "knowledge/b" && s.to == to)
                .map(|s| s.id.clone())
                .expect("waiting");
            review.drop_pair(&id);
        }

        review.prune(&bundle, &|a, b| (a, b) == ("knowledge/c", "knowledge/a"));

        let waiting: Vec<&str> = review.waiting.iter().map(|s| s.to.as_str()).collect();
        assert_eq!(waiting, ["knowledge/b"]);
        assert!(review.is_dropped("knowledge/b", "memory/drafts/d"));
        assert!(!review.is_dropped("knowledge/b", "knowledge/gone"));
    }

    #[test]
    fn a_list_that_cannot_be_read_is_never_replaced() {
        let (_dir, bundle) = bundle();
        let path = bundle.root.join(REVIEW_FILE);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("folder");
        for text in ["{broken", r#"{"version":2,"waiting":[],"dropped":[]}"#] {
            std::fs::write(&path, text).expect("write");
            let why = LinkReview::load(&bundle).expect_err("unreadable").0;
            assert!(why.contains("link-review.json"), "{why}");
            let mut review = LinkReview::default();
            review.suggest("knowledge/a", "knowledge/b", "relates-to", "r");
            assert!(review.save(&bundle).is_err());
            assert_eq!(std::fs::read_to_string(&path).expect("read"), text);
        }
    }
}
