//! Document identity, stable ids, and collision slugs.

use std::collections::HashSet;
use std::path::Path;

use crate::tools_km::{self, slugify};

use super::parse::{ParsedDoc, marker_value, parser_regexes};

pub(super) const SLUG_MAX: usize = 60;

/// Derived identity of one source document.
#[derive(Debug, Clone)]
pub struct DocIdentity {
    pub stable_id: String,
    pub title: String,
    pub slug: String,
    pub tags: Vec<String>,
    pub affects_repos: Vec<String>,
    pub affects_modules: Vec<String>,
    pub description: String,
}

/// Derive one document's display identity and optional collision slug.
pub fn build_identity(
    repo: &str,
    relpath: &str,
    parsed: &ParsedDoc,
    seen_slugs: Option<&mut HashSet<String>>,
) -> DocIdentity {
    let stable_id = stable_id(repo, relpath);
    let title = display_title(&stable_id, parsed.title.as_deref());
    let mut slug = slugify(&title);
    if slug.is_empty() || matches!(slug.as_str(), "index" | "log") {
        slug = tools_km::doc_concept_id(&title, "spec", None)
            .rsplit('/')
            .next()
            .unwrap_or("doc")
            .to_string();
    }
    if let Some(seen) = seen_slugs {
        if seen.contains(&slug) {
            slug = unique_slug(&slug, repo, seen);
        }
        seen.insert(slug.clone());
    }
    let mut tags = parsed.tags.clone();
    for extra in [stable_id.clone(), repo.to_string()] {
        if !extra.is_empty() && !tags.contains(&extra) {
            tags.push(extra);
        }
    }
    let parent = Path::new(relpath)
        .parent()
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .unwrap_or_default();
    let affects_modules = if parent.is_empty() || parent == "." {
        Vec::new()
    } else {
        vec![parent]
    };
    DocIdentity {
        stable_id,
        title,
        slug,
        tags,
        affects_repos: vec![repo.to_string()],
        affects_modules,
        description: identity_description(repo, relpath, parsed),
    }
}

/// A path slug, digest-anchored when needed to fit the cap.
pub(super) fn stable_id(repo: &str, relpath: &str) -> String {
    let full = non_alnum_slug(&format!("{repo}/{relpath}"));
    if full.chars().count() <= SLUG_MAX {
        return full;
    }
    let hash = sha1_hex8(full.as_bytes());
    let room = SLUG_MAX.saturating_sub(hash.chars().count() + 1);
    let trimmed: String = full.chars().take(room).collect();
    let trimmed = trimmed.trim_end_matches('-');
    if trimmed.is_empty() {
        hash
    } else {
        format!("{trimmed}-{hash}")
    }
}

/// Minimal SHA-1 (the identity digest anchor; no sha1 crate in the tree).
pub(super) fn sha1_hex8(data: &[u8]) -> String {
    let mut h: [u32; 5] = [
        0x6745_2301,
        0xEFCD_AB89,
        0x98BA_DCFE,
        0x1032_5476,
        0xC3D2_E1F0,
    ];
    let ml = (data.len() as u64) * 8;
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&ml.to_be_bytes());
    for block in msg.chunks(64) {
        let mut w = [0u32; 80];
        for (i, word) in block.chunks(4).enumerate() {
            w[i] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let (mut a, mut b, mut c, mut d, mut e) = (h[0], h[1], h[2], h[3], h[4]);
        for (i, wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A82_7999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
                _ => (b ^ c ^ d, 0xCA62_C1D6),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(*wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
    }
    h.iter()
        .flat_map(|x| x.to_be_bytes())
        .map(|b| format!("{b:02x}"))
        .collect::<String>()[..8]
        .to_string()
}

fn non_alnum_slug(text: &str) -> String {
    let lower = text.to_lowercase();
    let mut out = String::new();
    let mut prev_dash = true;
    for c in lower.chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            out.push(c);
            prev_dash = false;
        } else if !prev_dash {
            out.push('-');
            prev_dash = true;
        }
    }
    out.trim_matches('-').to_string()
}

fn display_title(stable_id: &str, doc_title: Option<&str>) -> String {
    let Some(doc_title) = doc_title.filter(|t| !t.is_empty()) else {
        return stable_id.to_string();
    };
    let budget = SLUG_MAX as i64 - stable_id.chars().count() as i64 - 1;
    if budget <= 0 {
        return stable_id.to_string();
    }
    format!(
        "{stable_id} — {}",
        doc_title.chars().take(budget as usize).collect::<String>()
    )
}

fn unique_slug(base: &str, repo: &str, seen: &HashSet<String>) -> String {
    let collision = |counter: usize| -> String {
        let mut parts = vec![slugify(repo)];
        if counter > 1 {
            parts.push(counter.to_string());
        }
        let suffix = parts
            .into_iter()
            .filter(|p| !p.is_empty())
            .collect::<Vec<_>>()
            .join("-");
        let room = SLUG_MAX.saturating_sub(suffix.chars().count() + 1);
        if room == 0 {
            return suffix;
        }
        let trimmed: String = base.chars().take(room).collect();
        let trimmed = trimmed.trim_end_matches('-');
        if trimmed.is_empty() {
            suffix
        } else {
            format!("{trimmed}-{suffix}")
        }
    };
    let mut counter = 1;
    let mut candidate = collision(counter);
    while seen.contains(&candidate) {
        counter += 1;
        candidate = collision(counter);
    }
    candidate
}

fn identity_description(repo: &str, relpath: &str, parsed: &ParsedDoc) -> String {
    if let Some(desc) = parsed.description.as_deref().filter(|d| !d.is_empty()) {
        return desc.to_string();
    }
    if let Some(paragraph) = first_meaningful_paragraph(&parsed.body) {
        return paragraph;
    }
    format!("Imported from {repo}/{relpath}")
}

fn first_meaningful_paragraph(body: &str) -> Option<String> {
    let re = parser_regexes();
    let mut lines: Vec<String> = Vec::new();
    let mut fence = "";
    for raw in body.lines() {
        let stripped = raw.trim();
        if !fence.is_empty() {
            if stripped.starts_with(fence) {
                fence = "";
            }
            continue;
        }
        if stripped.starts_with("```") || stripped.starts_with("~~~") {
            fence = &stripped[..3];
            continue;
        }
        if stripped.is_empty() {
            if !lines.is_empty() {
                break;
            }
            continue;
        }
        if lines.is_empty()
            && (re.heading.is_match(stripped) || marker_value(re, stripped).is_some())
        {
            continue;
        }
        lines.push(stripped.to_string());
    }
    (!lines.is_empty()).then(|| lines.join(" "))
}
