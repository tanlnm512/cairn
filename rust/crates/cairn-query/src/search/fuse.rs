//! Weighted reciprocal rank fusion over every ranked list of a search.

use std::collections::{HashMap, HashSet};

/// Reciprocal rank fusion constant.
pub const RRF_K: f64 = 60.0;
/// Weight of each keyword and vector list.
pub const LIST_WEIGHT: f64 = 1.0;

/// The kind of ranked list that found a hit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ListName {
    Keyword,
    Vector,
    Memory,
    Cache,
}

impl ListName {
    pub fn as_str(self) -> &'static str {
        match self {
            ListName::Keyword => "keyword",
            ListName::Vector => "vector",
            ListName::Memory => "memory",
            ListName::Cache => "cache",
        }
    }
}

/// One ranked list: fusion keys best first, with the list's weight.
pub(crate) struct RankedList {
    pub name: ListName,
    pub weight: f64,
    pub keys: Vec<String>,
}

/// One fused entry: its key, summed score and the lists that held it.
#[derive(Debug, Clone)]
pub(crate) struct Fused {
    pub key: String,
    pub score: f64,
    pub via: Vec<ListName>,
}

/// score(key) = Σ weight / (60 + rank), rank from 1; ordered by score
/// descending, then key ascending in byte order. A key repeated within one
/// list counts once, at its best rank.
pub(crate) fn fuse(lists: &[RankedList]) -> Vec<Fused> {
    let mut entries: HashMap<&str, Fused> = HashMap::new();
    for list in lists {
        let mut seen: HashSet<&str> = HashSet::new();
        for (position, key) in list.keys.iter().enumerate() {
            if key.is_empty() || !seen.insert(key.as_str()) {
                continue;
            }
            let entry = entries.entry(key.as_str()).or_insert_with(|| Fused {
                key: key.clone(),
                score: 0.0,
                via: Vec::new(),
            });
            entry.score += list.weight / (RRF_K + position as f64 + 1.0);
            if !entry.via.contains(&list.name) {
                entry.via.push(list.name);
            }
        }
    }
    let mut fused: Vec<Fused> = entries.into_values().collect();
    for entry in &mut fused {
        entry.via.sort();
    }
    fused.sort_by(|a, b| b.score.total_cmp(&a.score).then_with(|| a.key.cmp(&b.key)));
    fused
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(name: ListName, keys: &[&str]) -> RankedList {
        RankedList {
            name,
            weight: LIST_WEIGHT,
            keys: keys.iter().map(|k| k.to_string()).collect(),
        }
    }

    #[test]
    fn fusion_matches_the_k_sixty_worked_example_and_breaks_ties_by_key() {
        let fused = fuse(&[
            list(ListName::Keyword, &["sym:x", "sym:z", "mem:a", "doc:p#0"]),
            list(ListName::Vector, &["sym:y", "sym:x"]),
            list(ListName::Keyword, &["doc:p#0"]),
        ]);
        let shown: Vec<(&str, String, Vec<&str>)> = fused
            .iter()
            .map(|f| {
                (
                    f.key.as_str(),
                    format!("{:.4}", f.score),
                    f.via.iter().map(|v| v.as_str()).collect(),
                )
            })
            .collect();
        assert_eq!(
            shown,
            vec![
                ("sym:x", "0.0325".to_string(), vec!["keyword", "vector"]),
                ("doc:p#0", "0.0320".to_string(), vec!["keyword"]),
                ("sym:y", "0.0164".to_string(), vec!["vector"]),
                ("sym:z", "0.0161".to_string(), vec!["keyword"]),
                ("mem:a", "0.0159".to_string(), vec!["keyword"]),
            ]
        );
        let tied = fuse(&[
            list(ListName::Keyword, &["sym:f"]),
            list(ListName::Keyword, &["mem:m"]),
            list(ListName::Keyword, &["doc:d#0"]),
        ]);
        let order: Vec<&str> = tied.iter().map(|f| f.key.as_str()).collect();
        assert_eq!(order, ["doc:d#0", "mem:m", "sym:f"]);
    }
}
