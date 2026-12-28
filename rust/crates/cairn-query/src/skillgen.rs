//! Skill generation: selector resolution, centrality ranking, assembly,
//! the SKILL.md emitter, the pre-write critic gate, and the polish stage.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use rusqlite::Connection;
use yaml_rust2::Yaml;
use yaml_rust2::yaml::Hash;

use crate::tasks::{
    create_task, drop_task, latest_task, list_tasks, read_result, result_critic_status, update_task,
};
use crate::tools_km::{
    self, Bundle, Concept, ToolError, emit_yaml, extract_file_refs, extract_symbol_refs,
    file_exists, find_compass_concept, graph_verification, symbol_exists, ys,
};

pub const REFERENCE_SPLIT_CHARS: usize = 4000;
pub const POLISH_KIND: &str = "skill-polish";

pub const POLISH_INSTRUCTIONS: &str = concat!(
    "Polish the SKILL.md named in facts.skill_path: improve its wording; keep ",
    "the YAML frontmatter and the section structure, and reuse only its ",
    "existing backtick-quoted references. Return the full polished document text."
);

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

/// Assembled skill draft: module, compass, ranked symbols, and memories.
#[derive(Debug, Clone, Default)]
pub struct SkillDraft {
    pub module: String,
    pub compass_body: String,
    pub symbols: Vec<String>,
    pub memories: Vec<String>,
    pub ranking_tier: String,
}

/// The knowledge bundle for a graph connection: env override > db adjacency.
pub fn knowledge_path_for(conn: &Connection, fallback: &Path) -> PathBuf {
    if let Ok(env) = std::env::var("CAIRN_KNOWLEDGE")
        && !env.is_empty()
    {
        return PathBuf::from(env);
    }
    let db_file: Option<String> = conn
        .query_row("PRAGMA database_list", [], |r| {
            r.get::<_, Option<String>>(2)
        })
        .ok()
        .flatten();
    if let Some(db_file) = db_file.filter(|f| !f.is_empty()) {
        return Path::new(&db_file)
            .parent()
            .map_or_else(|| fallback.to_path_buf(), |p| p.join(".knowledge"));
    }
    fallback.to_path_buf()
}

/// Assemble compass body, ranked top-K symbols, and top-N memories.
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
        compass_body: compass_body(bundle, &module),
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

fn compass_body(bundle: &Bundle, module: &str) -> String {
    let target = module.trim_matches('/');
    if target.is_empty() {
        return String::new();
    }
    let target_cid = format!("compass/{}", target.replace('/', "-"));
    for cid in bundle.list_concepts(Some("compass/")) {
        if tools_km::is_promoted_memory(&cid) {
            continue;
        }
        let Ok(concept) = bundle.read_concept(&cid) else {
            continue;
        };
        let exact_resource = concept
            .resource
            .as_deref()
            .is_some_and(|r| r.trim_matches('/') == target);
        if exact_resource || bundle.relativize_id(&cid) == target_cid {
            return concept.body;
        }
    }
    find_compass_concept(bundle, module)
        .ok()
        .flatten()
        .map(|c| c.body)
        .unwrap_or_default()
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

// --- polish stage ---------------------------------------

/// Outcome of a skill polishing step.
#[derive(Debug, Clone, Default)]
pub struct PolishOutcome {
    pub state: String,
    pub task_id: String,
    pub rendered: String,
    pub failing_refs: Vec<String>,
    pub reason: String,
}

fn draft_sha256(rendered: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(rendered.as_bytes());
    format!("{:x}", hasher.finalize())
}

/// Advance the polish stage for the skill `slug`.
pub fn run_polish_stage(
    bundle: &Bundle,
    conn: &Connection,
    slug: &str,
    rendered: &str,
    skill_path: &str,
) -> Result<PolishOutcome, ToolError> {
    let _lock = bundle.lock()?;
    let draft_hash = draft_sha256(rendered);
    let tasks: Vec<_> = list_tasks(bundle, None, None, Some(POLISH_KIND))?
        .into_iter()
        .filter(|t| t.resource == slug)
        .collect();
    let mut matching_live = Vec::new();
    for task in tasks
        .iter()
        .filter(|t| matches!(t.status.as_str(), "pending" | "in-progress"))
    {
        let task_hash = task.fact_str("draft_hash");
        if !task_hash.is_empty() && task_hash != draft_hash {
            if task.status == "pending" {
                let _ = drop_task(bundle, &task.id, None, true);
            }
            continue;
        }
        matching_live.push(task.clone());
    }
    if let Some(head) = latest_task(&matching_live) {
        return Ok(PolishOutcome {
            state: "pending".into(),
            task_id: head.id.clone(),
            ..Default::default()
        });
    }
    let done: Vec<_> = tasks
        .iter()
        .filter(|t| {
            if t.status != "done" {
                return false;
            }
            let task_hash = t.fact_str("draft_hash");
            task_hash.is_empty() || task_hash == draft_hash
        })
        .cloned()
        .collect();
    if let Some(latest) = latest_task(&done) {
        // The concept wrapper pads the stored body; strip back to the document.
        let polished = read_result(bundle, &latest.id)
            .map(|body| body.trim_start_matches('\n').to_string())
            .filter(|body| !body.is_empty());
        let Some(polished) = polished else {
            let _ = update_task(bundle, &latest.id, |t| t.status = "failed".into());
            return Ok(PolishOutcome {
                state: "unavailable".into(),
                task_id: latest.id.clone(),
                reason: "the last polish task completed without a readable result".into(),
                ..Default::default()
            });
        };
        if result_critic_status(bundle, &latest.id, Some("failed")).as_deref() == Some("failed") {
            let _ = update_task(bundle, &latest.id, |t| t.status = "failed".into());
            return Ok(PolishOutcome {
                state: "unavailable".into(),
                task_id: latest.id.clone(),
                reason: "the last polish result failed the queue critic".into(),
                ..Default::default()
            });
        }
        let outcome = gate(conn, &latest.id, rendered, &polished)?;
        if outcome.state == "applied" {
            if latest.fact_str("draft_hash").is_empty() {
                let hash_copy = draft_hash.clone();
                let _ = update_task(bundle, &latest.id, |t| {
                    t.facts.insert(ys("draft_hash"), ys(hash_copy));
                });
            }
        } else {
            let _ = update_task(bundle, &latest.id, |t| t.status = "failed".into());
        }
        return Ok(outcome);
    }
    let mut facts = Hash::new();
    facts.insert(ys("skill_path"), ys(skill_path));
    facts.insert(ys("instructions"), ys(POLISH_INSTRUCTIONS));
    facts.insert(ys("draft_hash"), ys(draft_hash));
    let task = create_task(bundle, POLISH_KIND, slug, facts, 0)?;
    Ok(PolishOutcome {
        state: "queued".into(),
        task_id: task.id,
        ..Default::default()
    })
}

/// Gate the polished document; only accepted bytes may replace the draft.
fn gate(
    conn: &Connection,
    task_id: &str,
    deterministic: &str,
    polished: &str,
) -> Result<PolishOutcome, ToolError> {
    let name = frontmatter_name(deterministic);
    if frontmatter_name(polished) != name {
        let shown = name
            .map(|n| format!("'{n}'"))
            .unwrap_or_else(|| "None".to_string());
        return Ok(PolishOutcome {
            state: "rejected".into(),
            task_id: task_id.to_string(),
            reason: format!("polished frontmatter must keep name {shown}"),
            ..Default::default()
        });
    }
    let result = verify_draft(conn, polished);
    if result.ok {
        return Ok(PolishOutcome {
            state: "applied".into(),
            task_id: task_id.to_string(),
            rendered: polished.to_string(),
            ..Default::default()
        });
    }
    Ok(PolishOutcome {
        state: "rejected".into(),
        task_id: task_id.to_string(),
        failing_refs: result.failing_refs,
        reason: "the polished document failed the critic gate".into(),
        ..Default::default()
    })
}

/// The frontmatter `name`; None when the document is not the emitter's shape.
fn frontmatter_name(rendered: &str) -> Option<String> {
    let rest = rendered.strip_prefix("---\n")?;
    let (meta, _body) = rest.split_once("\n---\n")?;
    let docs = yaml_rust2::YamlLoader::load_from_str(meta).ok()?;
    let Yaml::Hash(hash) = docs.into_iter().next()? else {
        return None;
    };
    match hash.get(&ys("name")) {
        Some(Yaml::String(s)) => Some(s.clone()),
        _ => None,
    }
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

    fn scratch_bundle(tag: &str) -> (tempfile::TempDir, Bundle) {
        let dir = tempfile::Builder::new()
            .prefix(&format!("cairn-skillgen-{tag}-"))
            .tempdir()
            .expect("bundle dir");
        let bundle = Bundle::new(dir.path().to_path_buf());
        (dir, bundle)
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
    fn polish_stage_queues_fresh_task_when_draft_changes() {
        let (_bundle_dir, bundle) = scratch_bundle("polish-hash");
        let conn = seeded_skill_conn();
        let draft_v1 =
            render_skill("cairn-demo", "v1", &[("Key Symbols", "- `alpha`\n")]).expect("v1");
        let polished_v1 = render_skill(
            "cairn-demo",
            "v1 polished",
            &[("Key Symbols", "- `alpha`\n")],
        )
        .expect("pv1");

        let o1 = run_polish_stage(&bundle, &conn, "demo", &draft_v1, "/tmp/SKILL.md").expect("o1");
        assert_eq!(o1.state, "queued");
        crate::tasks::claim_task(&bundle, &o1.task_id, "agent")
            .expect("claim")
            .expect("ok");
        crate::tasks::complete_task(
            &bundle,
            &o1.task_id,
            &polished_v1,
            Some(&conn),
            Some("agent"),
            None,
        )
        .expect("complete");

        let o2 = run_polish_stage(&bundle, &conn, "demo", &draft_v1, "/tmp/SKILL.md").expect("o2");
        assert_eq!(o2.state, "applied");
        assert_eq!(o2.rendered, polished_v1);

        let draft_v2 = render_skill(
            "cairn-demo",
            "v2 changed",
            &[("Key Symbols", "- `alpha`\n- `beta`\n")],
        )
        .expect("v2");
        let o3 = run_polish_stage(&bundle, &conn, "demo", &draft_v2, "/tmp/SKILL.md").expect("o3");
        assert_eq!(
            o3.state, "queued",
            "changed draft must queue a fresh polish task instead of re-applying old polish: {o3:?}"
        );
        assert_ne!(o3.task_id, o1.task_id);
    }

    #[test]
    fn polish_stage_unblocks_after_rejected_or_unavailable_result() {
        let (_bundle_dir, bundle) = scratch_bundle("polish-reject");
        let conn = seeded_skill_conn();
        let draft =
            render_skill("cairn-demo", "v1", &[("Key Symbols", "- `alpha`\n")]).expect("v1");
        let bad_polish =
            render_skill("wrong-name", "v1", &[("Key Symbols", "- `alpha`\n")]).expect("bad");

        let o1 = run_polish_stage(&bundle, &conn, "demo", &draft, "/tmp/SKILL.md").expect("o1");
        assert_eq!(o1.state, "queued");
        crate::tasks::claim_task(&bundle, &o1.task_id, "agent")
            .expect("claim")
            .expect("ok");
        crate::tasks::complete_task(
            &bundle,
            &o1.task_id,
            &bad_polish,
            Some(&conn),
            Some("agent"),
            None,
        )
        .expect("complete");

        let o2 = run_polish_stage(&bundle, &conn, "demo", &draft, "/tmp/SKILL.md").expect("o2");
        assert_eq!(o2.state, "rejected");

        let o3 = run_polish_stage(&bundle, &conn, "demo", &draft, "/tmp/SKILL.md").expect("o3");
        assert_eq!(
            o3.state, "queued",
            "rejected polish task must not permanently block re-polish: {o3:?}"
        );
        assert_ne!(o3.task_id, o1.task_id);

        // An unreadable result on a completed polish task must also unblock re-polish.
        crate::tasks::claim_task(&bundle, &o3.task_id, "agent")
            .expect("claim3")
            .expect("ok");
        crate::tasks::complete_task(
            &bundle,
            &o3.task_id,
            &draft,
            Some(&conn),
            Some("agent"),
            None,
        )
        .expect("complete3");
        let _ = std::fs::remove_file(bundle.root.join(format!("_tasks/{}.result.md", o3.task_id)));
        let o4 = run_polish_stage(&bundle, &conn, "demo", &draft, "/tmp/SKILL.md").expect("o4");
        assert_eq!(o4.state, "unavailable");
        let o5 = run_polish_stage(&bundle, &conn, "demo", &draft, "/tmp/SKILL.md").expect("o5");
        assert_eq!(o5.state, "queued");
        assert_ne!(o5.task_id, o3.task_id);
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

    #[test]
    fn compass_body_prefers_exact_module_match() {
        let (_bundle_dir, bundle) = scratch_bundle("compass-exact");
        let mut sibling = Concept {
            type_: "Compass".into(),
            title: Some("Alpha Core".into()),
            resource: Some("alpha/core".into()),
            concept_id: "compass/alpha-core".into(),
            body: "wrong sibling compass\n".into(),
            ..Default::default()
        };
        bundle.write_concept(&mut sibling).expect("sibling");
        let mut exact = Concept {
            type_: "Compass".into(),
            title: Some("Core".into()),
            resource: Some("core".into()),
            concept_id: "compass/core".into(),
            body: "exact core compass\n".into(),
            ..Default::default()
        };
        bundle.write_concept(&mut exact).expect("exact");

        assert_eq!(compass_body(&bundle, "core"), "exact core compass\n");
    }
}
