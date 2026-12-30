//! Skill generation: selector resolution, centrality ranking, assembly,
//! the SKILL.md emitter, and the pre-write critic gate.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use rusqlite::Connection;
use yaml_rust2::Yaml;
use yaml_rust2::yaml::Hash;

use crate::tools_km::{
    self, Bundle, Concept, ToolError, emit_yaml, extract_file_refs, extract_symbol_refs,
    file_exists, graph_verification, symbol_exists, ys,
};

pub const REFERENCE_SPLIT_CHARS: usize = 4000;

// --- selector ----------------------------------------

/// Resolved selector: qualified symbol names plus tokens that matched nothing.
#[derive(Debug, Clone, Default)]
pub struct SelectorResolution {
    pub candidates: Vec<String>,
    pub unmatched: Vec<String>,
}

/// Resolve each whitespace-separated selector token against the graph.
pub fn resolve_selector(conn: &Connection, selector: &str) -> SelectorResolution {
    resolve_selector_in_repo(conn, selector, None)
}

/// Resolve each token against the graph, scoping exact-symbol and module
/// matches to `repo` when one is given.
pub fn resolve_selector_in_repo(
    conn: &Connection,
    selector: &str,
    repo: Option<&str>,
) -> SelectorResolution {
    let mut candidates: Vec<String> = Vec::new();
    let mut unmatched: Vec<String> = Vec::new();
    for token in selector.split_whitespace() {
        match resolve_token(conn, token, repo) {
            Ok(Some(resolved)) => candidates.extend(resolved),
            Ok(None) => unmatched.push(token.to_string()),
            Err(reason) => unmatched.push(format!("{token}: {reason}")),
        }
    }
    let mut unique = candidates;
    unique.sort();
    unique.dedup();
    let mut unmatched_unique: Vec<String> = Vec::new();
    for token in unmatched {
        if !unmatched_unique.contains(&token) {
            unmatched_unique.push(token);
        }
    }
    SelectorResolution {
        candidates: unique,
        unmatched: unmatched_unique,
    }
}

fn resolve_token(
    conn: &Connection,
    token: &str,
    repo: Option<&str>,
) -> Result<Option<Vec<String>>, String> {
    let exact = exact_symbol_names(conn, token, repo);
    if !exact.is_empty() {
        return Ok(Some(exact));
    }
    let under = symbols_under_path(conn, token, repo)?;
    Ok((!under.is_empty()).then_some(under))
}

fn exact_symbol_names(conn: &Connection, token: &str, repo: Option<&str>) -> Vec<String> {
    // Module-kind rows are packaging artifacts; a module-named token falls
    // through to module-path resolution.
    let mut sql = String::from(
        "SELECT s.qualified_name, s.name FROM symbols s \
         WHERE (s.name = ?1 OR s.qualified_name = ?2) AND s.kind != 'module'",
    );
    let mut bind: Vec<String> = vec![token.to_string(), token.to_string()];
    if let Some(repo) = repo {
        sql.push_str(
            " AND EXISTS (SELECT 1 FROM files f WHERE f.id = s.file_id \
                      AND f.repo_id = ?3)",
        );
        bind.push(repo.to_string());
    }
    let Ok(mut stmt) = conn.prepare(&sql).map_err(|_| ()) else {
        return Vec::new();
    };
    let refs: Vec<&dyn rusqlite::ToSql> = bind.iter().map(|p| p as &dyn rusqlite::ToSql).collect();
    let Ok(mapped) = stmt
        .query_map(refs.as_slice(), |r| {
            Ok((
                r.get::<_, Option<String>>(0)?,
                r.get::<_, Option<String>>(1)?,
            ))
        })
        .map_err(|_| ())
    else {
        return Vec::new();
    };
    let mut names: Vec<String> = mapped
        .flatten()
        .map(|(qualified, name)| qualified.or(name).unwrap_or_default())
        .filter(|n| !n.is_empty())
        .collect();
    names.sort();
    names.dedup();
    names
}

fn symbols_under_path(
    conn: &Connection,
    token: &str,
    repo: Option<&str>,
) -> Result<Vec<String>, String> {
    let (repo, module_path) =
        crate::tools_km::resolve_module(conn, token, repo).map_err(|e| e.0)?;
    let mut sql = String::from(
        "SELECT s.qualified_name, s.name FROM symbols s \
         JOIN files f ON s.file_id = f.id \
         WHERE (f.path = ?1 OR f.path LIKE ?2 ESCAPE '\\' OR f.path LIKE ?3 ESCAPE '\\')",
    );
    let (p0, p1, p2) = crate::tools_km::module_match_params(&module_path);
    let mut params: Vec<String> = vec![p0, p1, p2];
    if let Some(repo) = repo {
        sql.push_str(" AND f.repo_id = ?4");
        params.push(repo);
    }
    let Ok(mut stmt) = conn.prepare(&sql).map_err(|_| ()) else {
        return Ok(Vec::new());
    };
    let refs: Vec<&dyn rusqlite::ToSql> =
        params.iter().map(|p| p as &dyn rusqlite::ToSql).collect();
    let Ok(mapped) = stmt
        .query_map(refs.as_slice(), |r| {
            Ok((
                r.get::<_, Option<String>>(0)?,
                r.get::<_, Option<String>>(1)?,
            ))
        })
        .map_err(|_| ())
    else {
        return Ok(Vec::new());
    };
    let mut names: Vec<String> = mapped
        .flatten()
        .map(|(qualified, name)| qualified.or(name).unwrap_or_default())
        .filter(|n| !n.is_empty())
        .collect();
    names.sort();
    names.dedup();
    Ok(names)
}

// --- ranking ------------------------------------------

/// Candidates ranked by structural centrality, plus the tier that scored them.
#[derive(Debug, Clone)]
pub struct RankedSymbols {
    pub symbols: Vec<String>,
    pub tier: &'static str,
}

/// Rank candidate qualified names by centrality; drop unresolvable ones. The
/// transitive counts come from a fresh closure, else from direct in-degree.
pub fn rank_candidates(conn: &Connection, candidates: &[String]) -> RankedSymbols {
    let mut unique = candidates.to_vec();
    unique.sort();
    unique.dedup();
    if crate::graph::closure_ready_for(conn, 0) {
        RankedSymbols {
            symbols: rank_from_closure(conn, &unique),
            tier: "closure",
        }
    } else {
        RankedSymbols {
            symbols: rank_from_degrees(conn, &unique),
            tier: "degree",
        }
    }
}

/// Order candidates by their distinct transitive-ancestor count.
fn rank_from_closure(conn: &Connection, candidates: &[String]) -> Vec<String> {
    // Per-query cap on seed ids in an IN () clause, under SQLite's 999 limit.
    const SEED_ID_CHUNK: usize = 400;
    let mut scored: Vec<(String, i64)> = Vec::new();
    for candidate in candidates {
        let seed_ids = candidate_symbol_ids(conn, candidate);
        if seed_ids.is_empty() {
            continue;
        }
        let mut ancestors: HashSet<String> = HashSet::new();
        for chunk in seed_ids.chunks(SEED_ID_CHUNK) {
            let placeholders = vec!["?"; chunk.len()].join(",");
            let sql = format!(
                "SELECT DISTINCT t.source_id FROM transitive_edges t \
                 WHERE t.target_id IN ({placeholders})"
            );
            let Ok(mut stmt) = conn.prepare(&sql) else {
                continue;
            };
            let refs: Vec<&dyn rusqlite::ToSql> =
                chunk.iter().map(|id| id as &dyn rusqlite::ToSql).collect();
            if let Ok(mapped) = stmt.query_map(refs.as_slice(), |r| r.get::<_, String>(0)) {
                ancestors.extend(mapped.flatten());
            }
        }
        for id in &seed_ids {
            ancestors.remove(id);
        }
        scored.push((candidate.clone(), ancestors.len() as i64));
    }
    ordered(scored)
}

/// Order candidates by direct in/out degree from the build_repo_map rows.
fn rank_from_degrees(conn: &Connection, candidates: &[String]) -> Vec<String> {
    let wanted: HashSet<&String> = candidates.iter().collect();
    let mut degrees: std::collections::HashMap<String, i64> = Default::default();
    if let Ok(projection) = crate::tools_repo::projection(conn) {
        for row in projection.symbols {
            if wanted.contains(&row.qualified_name) {
                *degrees.entry(row.qualified_name).or_insert(0) += row.incoming + row.outgoing;
            }
        }
    }
    ordered(
        candidates
            .iter()
            .filter_map(|c| degrees.get(c).map(|d| (c.clone(), *d)))
            .collect(),
    )
}

fn candidate_symbol_ids(conn: &Connection, candidate: &str) -> Vec<String> {
    let Ok(mut stmt) = conn
        .prepare("SELECT id FROM symbols WHERE name = ?1 OR qualified_name = ?2")
        .map_err(|_| ())
    else {
        return Vec::new();
    };
    let Ok(mapped) = stmt
        .query_map(rusqlite::params![candidate, candidate], |r| {
            r.get::<_, String>(0)
        })
        .map_err(|_| ())
    else {
        return Vec::new();
    };
    mapped.flatten().collect()
}

/// Names sorted by score desc then name asc.
fn ordered(scored: Vec<(String, i64)>) -> Vec<String> {
    let mut scored = scored;
    scored.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    scored.into_iter().map(|(name, _)| name).collect()
}

// --- assembly ----------------------------------------

/// Assembled skill draft: module, ranked symbols, and memories.
#[derive(Debug, Clone, Default)]
pub struct SkillDraft {
    pub module: String,
    pub symbols: Vec<String>,
    pub memories: Vec<String>,
    pub ranking_tier: String,
}

/// Assemble the ranked top-K symbols and top-N memories.
pub fn assemble_draft(
    conn: &Connection,
    bundle: &Bundle,
    resolution: &SelectorResolution,
    top_k: usize,
    top_n: usize,
) -> Result<SkillDraft, ToolError> {
    if top_k == 0 || top_n == 0 {
        return Err(ToolError("top_k and top_n must be positive".into()));
    }
    let (symbols, tier) = if resolution.candidates.is_empty() {
        (Vec::new(), "unranked".to_string())
    } else {
        let ranked = rank_candidates(conn, &resolution.candidates);
        (ranked.symbols, ranked.tier.to_string())
    };
    let symbols = symbols.into_iter().take(top_k).collect::<Vec<_>>();
    let module = module_of(conn, &resolution.candidates);
    Ok(SkillDraft {
        memories: memories(conn, bundle, &module, &symbols, top_n)?,
        module,
        symbols,
        ranking_tier: tier,
    })
}

/// Longest common repo-relative directory of the candidates' files.
fn module_of(conn: &Connection, candidates: &[String]) -> String {
    let mut repo_id: Option<String> = None;
    let mut prefix: Option<Vec<String>> = None;
    for qualified in candidates {
        let Ok(mut stmt) = conn
            .prepare(
                "SELECT DISTINCT f.repo_id, f.path FROM symbols s \
                 JOIN files f ON s.file_id = f.id \
                 WHERE s.qualified_name = ?1 OR s.name = ?2 \
                 ORDER BY f.repo_id, f.path",
            )
            .map_err(|_| ())
        else {
            continue;
        };
        let Ok(mapped) = stmt
            .query_map(rusqlite::params![qualified, qualified], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(|_| ())
        else {
            continue;
        };
        for row in mapped.flatten() {
            let (row_repo, path) = row;
            match &repo_id {
                None => repo_id = Some(row_repo),
                Some(current) if current != &row_repo => return String::new(),
                _ => {}
            }
            let dirs: Vec<String> = path
                .split('/')
                .map(str::to_string)
                .collect::<Vec<_>>()
                .split_last()
                .map(|(_, dirs)| dirs.to_vec())
                .unwrap_or_default();
            prefix = Some(match prefix {
                None => dirs,
                Some(prev) => common_prefix(&prev, &dirs),
            });
        }
    }
    prefix.unwrap_or_default().join("/")
}

fn common_prefix(a: &[String], b: &[String]) -> Vec<String> {
    a.iter()
        .zip(b)
        .take_while(|(x, y)| x == y)
        .map(|(x, _)| x.clone())
        .collect()
}

/// Top-N memory entries (title + body) relevant to the module and symbols.
fn memories(
    conn: &Connection,
    bundle: &Bundle,
    module: &str,
    symbols: &[String],
    top_n: usize,
) -> Result<Vec<String>, ToolError> {
    let mut parts: Vec<String> = vec![module.to_string()];
    parts.extend(
        symbols
            .iter()
            .map(|s| s.rsplit('.').next().unwrap_or(s).to_string()),
    );
    let query = parts.join(" ").trim().to_string();
    if query.is_empty() {
        return Ok(Vec::new());
    }
    let any = tools_km::MemoryFilter::default();
    let hits = tools_km::recall_for_code(conn, bundle, &query, None, any)?;
    Ok(hits
        .iter()
        .take(top_n)
        .map(|c| {
            format!("{}\n\n{}", c.title.as_deref().unwrap_or(""), c.body)
                .trim()
                .to_string()
        })
        .collect())
}

// --- emitter ------------------------------------------

/// Normalize text to a filesystem slug.
pub fn slugify(text: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for c in text.to_lowercase().chars() {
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

/// Default landing directory `<workspace>/.agents/skills/cairn-<slug>/`.
pub fn landing_dir(workspace: &Path, slug: &str) -> Result<PathBuf, String> {
    if slug.is_empty() || slug.trim() != slug || slug == "." || slug == ".." {
        return Err(format!("slug must be a non-empty path segment: '{slug}'"));
    }
    if slug.contains('/') || slug.contains('\\') {
        return Err(format!("slug must be a single path segment: '{slug}'"));
    }
    Ok(workspace
        .join(".agents")
        .join("skills")
        .join(format!("cairn-{slug}")))
}

/// Render the exact SKILL.md bytes.
pub fn render_skill(
    name: &str,
    description: &str,
    sections: &[(&str, &str)],
) -> Result<String, String> {
    render_skill_fields(name, description, &[], sections)
}

/// `render_skill` with extra frontmatter fields after `name` and `description`.
pub fn render_skill_fields(
    name: &str,
    description: &str,
    fields: &[(&str, Yaml)],
    sections: &[(&str, &str)],
) -> Result<String, String> {
    if name.trim().is_empty() {
        return Err("skill name must be non-empty".into());
    }
    if description.trim().is_empty() {
        return Err("skill description must be non-empty".into());
    }
    if sections
        .iter()
        .any(|(heading, _)| heading.trim().is_empty())
    {
        return Err("section headings must be non-empty".into());
    }
    let mut fm = Hash::new();
    fm.insert(ys("name"), ys(name));
    fm.insert(ys("description"), ys(description));
    for (key, value) in fields {
        fm.insert(ys(*key), value.clone());
    }
    let frontmatter = emit_yaml(&Yaml::Hash(fm)).trim().to_string();
    let mut lines: Vec<String> = vec![format!("# {name}"), String::new()];
    for (heading, markdown) in sections {
        lines.push(format!("## {heading}"));
        lines.push(String::new());
        lines.push(markdown.trim_end().to_string());
        lines.push(String::new());
    }
    let body = lines.join("\n").trim_end_matches('\n').to_string() + "\n";
    Ok(format!("---\n{frontmatter}\n---\n\n{body}"))
}

// --- flow skills ----------------------------------------

/// One numbered step of a confirmed flow.
#[derive(Debug, Clone)]
pub struct FlowDocStep {
    pub n: usize,
    pub depth: usize,
    pub symbol: String,
    /// `file:line`.
    pub location: String,
    /// The location relative to the skill directory, when it sits in the workspace.
    pub link: Option<String>,
    pub role: String,
}

/// One business rule: a story criterion and where the traced code enforces it.
#[derive(Debug, Clone)]
pub struct FlowDocRule {
    pub id: String,
    pub text: String,
    pub status: String,
    pub evidence: Option<String>,
}

/// A confirmed flow ready to render as a skill.
#[derive(Debug, Clone)]
pub struct FlowDoc {
    pub name: String,
    pub slug: String,
    pub title: String,
    pub entry: String,
    pub memory: String,
    pub fingerprint: Option<String>,
    /// Why the flow can no longer be re-derived; None while it can.
    pub stale: Option<String>,
    /// Implementations were not part of the flow when it was confirmed.
    pub implementations_missing: bool,
    pub mermaid: Option<String>,
    pub steps: Vec<FlowDocStep>,
    pub rules: Vec<FlowDocRule>,
    pub story: Option<String>,
}

/// The frontmatter a flow skill carries besides `name` and `description`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FlowSkillMeta {
    pub memory: Option<String>,
    pub fingerprint: Option<String>,
    pub stale: bool,
    pub version: Option<String>,
}

/// The SKILL.md text for a confirmed flow.
pub fn render_flow_skill(doc: &FlowDoc) -> String {
    let recheck = format!("cairn story --recheck {}", doc.slug);
    let summary = format!(
        "Business flow \"{}\" (entry {}, {} steps). Use for questions about it: how it \
         works, where its business rules are enforced, what breaks if its code changes, or \
         whether a story or requirement matches it.",
        doc.title,
        doc.entry,
        doc.steps.len()
    );
    let description = match &doc.stale {
        Some(_) => format!("STALE (the code changed; run `{recheck}`). {summary}"),
        None => summary,
    };
    let mut fields = vec![("cairn-flow-memory", ys(&doc.memory))];
    if let Some(fingerprint) = &doc.fingerprint {
        fields.push(("cairn-flow-fingerprint", ys(fingerprint)));
    }
    if doc.stale.is_some() {
        fields.push(("cairn-flow-stale", Yaml::Boolean(true)));
    }
    let mut sections: Vec<(&str, String)> = Vec::new();
    if let Some(reason) = &doc.stale {
        sections.push((
            "Stale",
            format!(
                "{reason}. The steps below are as last confirmed and may be wrong. Run \
                 `{recheck}`, review the new flow with the user, and confirm the story again."
            ),
        ));
    }
    if doc.implementations_missing {
        sections.push((
            "Incomplete",
            "Implementations of an interface or abstract class that this flow calls were not \
             part of it when it was confirmed: a depth or size limit kept them out, or only \
             middleware the story is not about calls them. The steps below may lack code that \
             runs behind such a call, and a rule marked NOT FOUND may be enforced there. Run the \
             story below with `cairn story --no-cache` to see the current flow: it marks each \
             call whose implementations are still left out `implementations not shown`. Against \
             a depth limit, add `--max-depth 20`; such middleware stays closed. When the flow \
             starts at the entry below and the user agrees with it, add `--confirm` to replace \
             this one."
                .to_string(),
        ));
    }
    let mut flow = format!("Entry: {}", doc.entry);
    if let Some(mermaid) = &doc.mermaid {
        flow.push_str(&format!("\n\n```mermaid\n{mermaid}\n```"));
    }
    sections.push(("Flow", flow));
    sections.push((
        "Steps",
        doc.steps
            .iter()
            .map(|step| {
                let at = match &step.link {
                    Some(link) => format!("[{}]({link})", step.location),
                    None => step.location.clone(),
                };
                let role = if step.role.is_empty() {
                    String::new()
                } else {
                    format!(" — {}", step.role)
                };
                format!(
                    "{}{}. `{}` {at}{role}",
                    "   ".repeat(step.depth),
                    step.n,
                    step.symbol
                )
            })
            .collect::<Vec<_>>()
            .join("\n"),
    ));
    if !doc.rules.is_empty() {
        sections.push((
            "Business rules",
            doc.rules
                .iter()
                .map(|rule| {
                    let evidence = rule
                        .evidence
                        .as_ref()
                        .map(|e| format!(" — {e}"))
                        .unwrap_or_default();
                    format!("- {} ({}): {}{evidence}", rule.id, rule.status, rule.text)
                })
                .collect::<Vec<_>>()
                .join("\n"),
        ));
    }
    if let Some(story) = &doc.story {
        let fence = if story.contains("```") { "~~~" } else { "```" };
        sections.push(("Story", format!("{fence}text\n{}\n{fence}", story.trim())));
    }
    sections.push((
        "Keeping it current",
        format!(
            "Rendered by cairn from the confirmed flow {}. `cairn update` re-renders it when \
             the code changes; `{recheck}` reports drift and new gaps against the story.",
            doc.memory
        ),
    ));
    let refs: Vec<(&str, &str)> = sections.iter().map(|(h, m)| (*h, m.as_str())).collect();
    render_skill_fields(&doc.name, &description, &fields, &refs)
        .expect("a flow skill has a name, a description and named sections")
}

/// The flow fields of a SKILL.md's frontmatter; None when it has none.
pub fn flow_skill_meta(text: &str) -> Option<FlowSkillMeta> {
    let rest = text.strip_prefix("---\n")?;
    let (meta, _body) = rest.split_once("\n---\n")?;
    let docs = yaml_rust2::YamlLoader::load_from_str(meta).ok()?;
    let Yaml::Hash(hash) = docs.into_iter().next()? else {
        return None;
    };
    let text_of = |key: &str| match hash.get(&ys(key)) {
        Some(Yaml::String(s)) => Some(s.clone()),
        Some(Yaml::Real(s)) => Some(s.clone()),
        _ => None,
    };
    let memory = text_of("cairn-flow-memory")?;
    Some(FlowSkillMeta {
        memory: Some(memory),
        fingerprint: text_of("cairn-flow-fingerprint"),
        stale: hash.get(&ys("cairn-flow-stale")) == Some(&Yaml::Boolean(true)),
        version: text_of("cairn-version"),
    })
}

/// Inline (heading, markdown) sections.
type InlineSections = Vec<(String, String)>;
/// Reference files as (path, content) pairs.
type ReferenceFiles = Vec<(String, String)>;

/// Split sections into (inline sections, reference files).
pub fn split_references(
    sections: &[(&str, &str)],
    max_chars: usize,
) -> (InlineSections, ReferenceFiles) {
    let mut inline: InlineSections = Vec::new();
    let mut refs: ReferenceFiles = Vec::new();
    let mut used: HashSet<String> = HashSet::new();
    for (heading, markdown) in sections {
        if markdown.chars().count() <= max_chars {
            inline.push((heading.to_string(), markdown.to_string()));
            continue;
        }
        let base = {
            let slug = slugify(heading);
            if slug.is_empty() {
                "section".to_string()
            } else {
                slug
            }
        };
        let mut filename = format!("references/{base}.md");
        let mut counter = 2;
        while used.contains(&filename) {
            filename = format!("references/{base}-{counter}.md");
            counter += 1;
        }
        used.insert(filename.clone());
        // The pointer names the path without backticks: the critic rejects
        // backtick-quoted paths it cannot verify against the graph.
        refs.push((
            filename.clone(),
            format!("# {heading}\n\n{}\n", markdown.trim_end()),
        ));
        inline.push((heading.to_string(), format!("Full section: {filename}.")));
    }
    (inline, refs)
}

// --- gate -------------------------------------------------

/// Gate outcome: ok, or rejected with failing refs.
#[derive(Debug, Clone)]
pub struct GateResult {
    pub ok: bool,
    pub failing_refs: Vec<String>,
}

/// Verify the exact `render_skill` bytes against the graph.
pub fn verify_draft(conn: &Connection, rendered: &str) -> GateResult {
    // A draft with no references passes vacuously.
    if extract_file_refs(rendered).is_empty() && extract_symbol_refs(rendered).is_empty() {
        return GateResult {
            ok: true,
            failing_refs: Vec::new(),
        };
    }
    let concept = Concept {
        type_: "skill-draft".to_string(),
        concept_id: "skillgen:draft".to_string(),
        body: rendered.to_string(),
        ..Default::default()
    };
    if graph_verification(&concept, conn).unwrap_or(0.0) >= 1.0 {
        return GateResult {
            ok: true,
            failing_refs: Vec::new(),
        };
    }
    GateResult {
        ok: false,
        failing_refs: failing_refs(conn, rendered),
    }
}

fn failing_refs(conn: &Connection, rendered: &str) -> Vec<String> {
    let mut out: Vec<String> = extract_file_refs(rendered)
        .into_iter()
        .filter(|r| !file_exists(conn, r).unwrap_or(false))
        .collect();
    out.extend(
        extract_symbol_refs(rendered)
            .into_iter()
            .filter(|r| !symbol_exists(conn, r).unwrap_or(false)),
    );
    let mut seen: Vec<String> = Vec::new();
    out.retain(|r| {
        if seen.contains(r) {
            false
        } else {
            seen.push(r.clone());
            true
        }
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugify_collapses_and_strips() {
        assert_eq!(slugify("src/cairn/graph"), "src-cairn-graph");
        assert_eq!(slugify("  --Mixed__Case--  "), "mixed-case");
        // non-ascii collapses to a hyphen run, then strips
        assert_eq!(slugify("café bar"), "caf-bar");
    }

    #[test]
    fn render_skill_emits_frontmatter_and_sections() {
        let rendered = render_skill(
            "cairn-demo",
            "Module context for demo.",
            &[("Key Symbols", "- `Demo.run`\n"), ("Notes", "plain\n")],
        )
        .expect("render");
        assert_eq!(
            rendered,
            "---\nname: cairn-demo\ndescription: Module context for demo.\n---\n\n\
             # cairn-demo\n\n## Key Symbols\n\n- `Demo.run`\n\n## Notes\n\nplain\n"
        );
    }

    #[test]
    fn split_references_moves_long_sections_to_files() {
        let long = "x".repeat(REFERENCE_SPLIT_CHARS + 1);
        let (inline, refs) = split_references(
            &[("Short", "ok"), ("Module Memory", long.as_str())],
            REFERENCE_SPLIT_CHARS,
        );
        assert_eq!(inline[0], ("Short".to_string(), "ok".to_string()));
        assert_eq!(
            inline[1].1,
            "Full section: references/module-memory.md.".to_string()
        );
        assert_eq!(refs[0].0, "references/module-memory.md");
        assert!(refs[0].1.starts_with("# Module Memory\n\n"));
        assert!(refs[0].1.ends_with(&format!("{}\n", long.trim_end())));
    }

    #[test]
    fn landing_dir_rejects_bad_slugs() {
        let ws = Path::new("/tmp/ws");
        assert!(landing_dir(ws, "graph").is_ok());
        assert!(landing_dir(ws, "").is_err());
        assert!(landing_dir(ws, "a/b").is_err());
        assert!(landing_dir(ws, "..").is_err());
    }

    fn seeded_skill_conn() -> Connection {
        let conn = Connection::open_in_memory().expect("mem db");
        cairn_store::schema::apply_schema(&conn).expect("schema");
        conn.execute_batch(
            "INSERT INTO repos (id, name, path) VALUES ('repo-a', 'repo-a', '/w/repo-a');
             INSERT INTO repos (id, name, path) VALUES ('repo-b', 'repo-b', '/w/repo-b');
             INSERT INTO files (id, repo_id, path, language) VALUES (1, 'repo-a', 'src/lib.rs', 'rust');
             INSERT INTO files (id, repo_id, path, language) VALUES (2, 'repo-b', 'src/lib.rs', 'rust');
             INSERT INTO symbols (id, file_id, name, kind, qualified_name, line_start, line_end)
             VALUES (1, 1, 'alpha', 'function', 'repo_a.alpha', 1, 10);
             INSERT INTO symbols (id, file_id, name, kind, qualified_name, line_start, line_end)
             VALUES (2, 2, 'beta', 'function', 'repo_b.beta', 1, 10);",
        )
        .expect("seed");
        conn
    }

    #[test]
    fn resolve_selector_surfaces_ambiguous_module_error() {
        let conn = seeded_skill_conn();
        let res = resolve_selector(&conn, "src");
        assert!(res.candidates.is_empty());
        assert!(
            res.unmatched.iter().any(|u| u.contains("multiple repos")),
            "expected multi-repo ambiguity message in unmatched: {:?}",
            res.unmatched
        );
    }

    #[test]
    fn resolve_selector_in_repo_scopes_exact_symbols() {
        let conn = seeded_skill_conn();
        conn.execute_batch(
            "INSERT INTO symbols (id, file_id, name, kind, qualified_name, line_start, line_end)
             VALUES (3, 1, 'shared', 'function', 'repo_a.shared', 1, 5),
                    (4, 2, 'shared', 'function', 'repo_b.shared', 1, 5);",
        )
        .expect("seed shared symbols");
        let unscoped = resolve_selector(&conn, "shared");
        assert_eq!(
            unscoped.candidates,
            vec!["repo_a.shared".to_string(), "repo_b.shared".to_string()]
        );
        let scoped = resolve_selector_in_repo(&conn, "shared", Some("repo-b"));
        assert_eq!(scoped.candidates, vec!["repo_b.shared".to_string()]);
        assert!(scoped.unmatched.is_empty(), "{:?}", scoped.unmatched);
        // A repo without the symbol leaves the token unmatched.
        let other = resolve_selector_in_repo(&conn, "alpha", Some("repo-b"));
        assert!(other.candidates.is_empty());
    }
}
