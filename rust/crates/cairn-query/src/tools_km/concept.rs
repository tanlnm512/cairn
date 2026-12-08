//! OKF concept model: frontmatter parse, serialize and atomic writes.

use std::io::Write;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use yaml_rust2::Yaml;
use yaml_rust2::yaml::Hash;

use crate::textfmt::title_bool;

use super::util::{iso_utc_now, ys};
use super::yaml::emit_yaml;

/// An OKF concept: frontmatter fields + producer extensions + markdown body.
#[derive(Debug, Clone, Default)]
pub struct Concept {
    pub type_: String,
    pub title: Option<String>,
    pub description: Option<String>,
    pub resource: Option<String>,
    pub tags: Vec<String>,
    pub timestamp: Option<String>,
    pub generated_by: Option<String>,
    pub status: Option<String>,
    pub stale_after: Option<String>,
    pub concept_id: String,
    pub body: String,
    pub extensions: Vec<(String, Yaml)>,
}

impl Concept {
    /// Read a concept from `path`; `concept_id` is the absolute path sans .md, `/`-separated.
    pub fn from_file(path: &Path) -> std::io::Result<Concept> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| std::io::Error::new(e.kind(), format!("{}: {e}", path.display())))?;
        let concept_id = path.with_extension("").to_string_lossy().replace('\\', "/");
        Ok(Self::from_text(&text, concept_id))
    }

    /// Parse concept text; unparsable/absent frontmatter leaves the whole text as body.
    pub fn from_text(text: &str, concept_id: String) -> Concept {
        let Some((fm, body)) = split_frontmatter(text) else {
            return Concept {
                concept_id,
                body: text.to_string(),
                ..Default::default()
            };
        };
        let mut ext_map = fm;
        let take = |m: &mut Vec<(String, Yaml)>, k: &str| {
            m.iter()
                .position(|(key, _)| key == k)
                .map(|i| m.remove(i).1)
        };
        let type_ = str_of(take(&mut ext_map, "type").as_ref()).unwrap_or_default();
        let title = str_of(take(&mut ext_map, "title").as_ref());
        let description = str_of(take(&mut ext_map, "description").as_ref());
        let resource = str_of(take(&mut ext_map, "resource").as_ref());
        let tags = take(&mut ext_map, "tags")
            .map(|v| str_vec(&v))
            .unwrap_or_default();
        let mut generated_by = None;
        let mut timestamp = None;
        if let Some(Yaml::Hash(generated)) = take(&mut ext_map, "generated") {
            generated_by = str_of(generated.get(&ys("by")));
            timestamp = str_of(generated.get(&ys("at")));
        }
        if timestamp.is_none() {
            timestamp = str_of(take(&mut ext_map, "timestamp").as_ref());
        }
        if let Some(v) = take(&mut ext_map, "okf_version")
            && str_of(Some(&v)).as_deref() != Some("0.2")
        {
            ext_map.push(("okf_version".to_string(), v));
        }
        let status = str_of(take(&mut ext_map, "status").as_ref());
        let stale_after = str_of(take(&mut ext_map, "stale_after").as_ref());
        Concept {
            type_,
            title,
            description,
            resource,
            tags,
            timestamp,
            generated_by,
            status,
            stale_after,
            concept_id,
            body,
            extensions: ext_map,
        }
    }

    pub fn ext(&self, key: &str) -> Option<&Yaml> {
        self.extensions
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v)
    }

    /// Extension value as a string exactly as stored.
    pub fn ext_str(&self, key: &str) -> Option<&str> {
        match self.ext(key) {
            Some(Yaml::String(s)) | Some(Yaml::Real(s)) => Some(s.as_str()),
            _ => None,
        }
    }

    pub fn ext_f64(&self, key: &str) -> Option<f64> {
        match self.ext(key) {
            Some(Yaml::Real(s)) => s.parse().ok(),
            Some(Yaml::Integer(i)) => Some(*i as f64),
            _ => None,
        }
    }

    pub fn ext_bool(&self, key: &str) -> Option<bool> {
        match self.ext(key) {
            Some(Yaml::Boolean(b)) => Some(*b),
            _ => None,
        }
    }

    /// Render the concept as markdown with YAML frontmatter (`to_markdown`).
    pub fn to_markdown(&self) -> String {
        let mut fm = Hash::new();
        fm.insert(ys("type"), ys(&self.type_));
        if let Some(t) = &self.title {
            fm.insert(ys("title"), ys(t));
        }
        if let Some(d) = &self.description {
            fm.insert(ys("description"), ys(d));
        }
        if let Some(r) = &self.resource {
            fm.insert(ys("resource"), ys(r));
        }
        if !self.tags.is_empty() {
            fm.insert(ys("tags"), str_list_yaml(&self.tags));
        }
        let ts = self.timestamp.clone().unwrap_or_else(iso_utc_now);
        let mut generated = Hash::new();
        generated.insert(
            ys("by"),
            ys(self
                .generated_by
                .clone()
                .unwrap_or_else(|| format!("cairn/{}", env!("CARGO_PKG_VERSION")))),
        );
        generated.insert(ys("at"), ys(&ts));
        fm.insert(ys("generated"), Yaml::Hash(generated));
        if let Some(s) = &self.status {
            fm.insert(ys("status"), ys(s));
        }
        if let Some(s) = &self.stale_after {
            fm.insert(ys("stale_after"), ys(s));
        }
        let okf_ver = self
            .ext("okf_version")
            .and_then(|v| str_of(Some(v)))
            .unwrap_or_else(|| "0.2".to_string());
        fm.insert(ys("okf_version"), ys(&okf_ver));
        for (k, v) in &self.extensions {
            if k == "okf_version" {
                continue;
            }
            fm.insert(ys(k), v.clone());
        }
        format!("---\n{}\n---\n\n{}", emit_yaml(&Yaml::Hash(fm)), self.body)
    }

    /// Write the concept atomically (temp file + rename).
    pub fn to_file(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        write_file_atomic(path, self.to_markdown().as_bytes())
    }
}

/// Write `bytes` to `path` atomically: create a temp sibling, write, rename
/// over the target, and remove the temp file on any error.
pub(crate) fn write_file_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "out".to_string());
    let tmp = path.with_file_name(format!(".{file_name}.{}.{}.tmp", std::process::id(), nanos));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)?;
    file.write_all(bytes)?;
    match std::fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

pub(super) fn str_of(v: Option<&Yaml>) -> Option<String> {
    match v {
        Some(Yaml::String(s)) => Some(s.clone()),
        Some(Yaml::Null) | None => None,
        Some(other) => Some(scalar_repr(other)),
    }
}

pub(super) fn str_vec(v: &Yaml) -> Vec<String> {
    match v {
        Yaml::Array(items) => items
            .iter()
            .map(|i| str_of(Some(i)).unwrap_or_default())
            .collect(),
        Yaml::String(s) if s.is_empty() => Vec::new(),
        other => vec![str_of(Some(other)).unwrap_or_default()],
    }
}

pub(super) fn str_list_yaml(items: &[String]) -> Yaml {
    Yaml::Array(items.iter().map(ys).collect())
}

/// `str()`-style rendering of a non-string YAML scalar.
pub(super) fn scalar_repr(v: &Yaml) -> String {
    match v {
        Yaml::Boolean(b) => title_bool(*b).into(),
        Yaml::Integer(i) => i.to_string(),
        Yaml::Real(s) => s.clone(),
        Yaml::Null => "None".into(),
        Yaml::Array(items) => {
            let inner: Vec<String> = items.iter().map(scalar_repr).collect();
            format!("[{}]", inner.join(", "))
        }
        Yaml::Hash(h) => {
            let inner: Vec<String> = h
                .iter()
                .map(|(k, v)| format!("{}: {}", scalar_repr(k), scalar_repr(v)))
                .collect();
            format!("{{{}}}", inner.join(", "))
        }
        Yaml::String(s) => s.clone(),
        other => format!("{other:?}"),
    }
}

/// Split `---` frontmatter from the body.
pub(super) fn split_frontmatter(text: &str) -> Option<(Vec<(String, Yaml)>, String)> {
    if !text.starts_with("---") {
        return None;
    }
    let close = frontmatter_close(text)?;
    let line_end = text[close..].find('\n').map(|i| close + i);
    let body_start = line_end.map_or(text.len(), |i| i + 1);
    let yaml_text = &text[3..close];
    let body = text[body_start..].trim_start_matches('\n').to_string();
    match yaml_rust2::YamlLoader::load_from_str(yaml_text) {
        Ok(docs) => match docs.into_iter().next() {
            Some(Yaml::Hash(h)) => Some((
                h.into_iter().map(|(k, v)| (scalar_repr(&k), v)).collect(),
                body,
            )),
            _ => None,
        },
        Err(_) => None,
    }
}

/// Offset of the first line exactly `---` past the delimiter, else None.
fn frontmatter_close(text: &str) -> Option<usize> {
    let mut offset = 3;
    while offset < text.len() {
        let found = text[offset..].find('\n').map(|i| offset + i);
        let line_end = found.unwrap_or(text.len());
        if text[offset..line_end].trim_end_matches([' ', '\t', '\r']) == "---" {
            return Some(offset);
        }
        offset = found? + 1;
    }
    None
}
