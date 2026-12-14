# Tech: document-wiki

**Spec**: [spec.md](spec.md)
**Baseline**: 0.25.8 @ d424ec0e
<!-- Full-tier design contract. Every existing path and symbol below was read
     or grepped in the authoring session at the baseline; a symbol marked
     (new) does not exist yet and is proposed here. -->

## Code state
<!-- Grounding per requirement: where the codebase stands at Baseline.
     Status values: DONE | PARTIAL | NOT_STARTED. Every verify command was
     run from the repository root. -->

```text
item 1: "FR-001 — import one file or a folder of markdown, PDF and DOCX documents"
  evidence:   rust/crates/cairn-query/src/ingest/adapters.rs:8 `pub const INGEST_MAX_FILE_SIZE: u64 = 10 * 1024 * 1024;`
  evidence:   rust/crates/cairn-query/src/ingest/adapters.rs:12 `pub const CONVERT_SUFFIXES: [&str; 2] = [".pdf", ".docx"];`
  evidence:   rust/crates/cairn-query/src/ingest/adapters.rs:171 `fn walk_dir_files(root: &Path) -> (Vec<PathBuf>, Vec<PathBuf>) {`
  evidence:   rust/crates/cairn-query/src/ingest/adapters.rs:184 `if entry.file_name().to_string_lossy().starts_with('.') {`
  evidence:   rust/crates/cairn-query/src/ingest/adapters.rs:190 `if ft.is_symlink() {`
  evidence:   rust/crates/cairn-query/src/ingest/adapters.rs:209 `md_files.sort();`
  evidence:   rust/crates/cairn-cli/src/cmds_knowledge/args.rs:520 `pub enum WikiGroup {`
  evidence:   rust/crates/cairn-cli/src/cmds_knowledge/args.rs:526 `#[arg(long, default_value = None)]`
  evidence:   rust/crates/cairn-cli/src/cmds_knowledge/args.rs:558 `knowledge: Option<String>,`
  evidence:   rust/crates/cairn-cli/src/cmds_knowledge/run.rs:343 `fn run_wiki(group: WikiGroup) -> ExitCode {`
  evidence:   rust/crates/cairn-cli/src/cmds_knowledge/run.rs:368 `WikiGroup::Search { query, knowledge } => wiki_search(&query, knowledge.as_deref()),`
  status:     PARTIAL
  verify:     grep -n -F 'INGEST_MAX_FILE_SIZE' rust/crates/cairn-query/src/ingest/adapters.rs
  gap:        `WikiGroup` has no `Import`, `Show` or `Remove` variant and its `Search` takes only `query` and `knowledge`; the walker belongs to knowledge ingest, collects `.md` only and drops symlinks without a report.

item 2: "FR-002 — one document page per file in the workspace bundle, with no indexed code"
  evidence:   rust/crates/cairn-cli/src/store_paths.rs:53 `pub fn ensure(&self) -> std::io::Result<&Self> {`
  evidence:   rust/crates/cairn-cli/src/store_paths.rs:158 `pub fn resolve_store(explicit: Option<&Path>) -> StorePaths {`
  evidence:   rust/crates/cairn-cli/src/cli_paths.rs:8 `pub fn db_path(db: Option<&str>) -> PathBuf {`
  evidence:   rust/crates/cairn-cli/src/cmds_knowledge/helpers.rs:97 `pub(super) fn open_db_writable(path: &Path) -> Result<Connection, rusqlite::Error> {`
  evidence:   rust/crates/cairn-store/src/schema.rs:483 `pub fn open_initialized(path: &Path) -> Result<Connection, rusqlite::Error> {`
  evidence:   rust/crates/cairn-query/src/tools_km/bundle.rs:68 `pub fn write_concept(&self, concept: &mut Concept) -> Result<(), ToolError> {`
  evidence:   rust/crates/cairn-query/src/tools_km/bundle.rs:46 `pub(super) fn validate_concept_path(&self, concept_id: &str) -> Result<PathBuf, ToolError> {`
  evidence:   rust/crates/cairn-query/src/tools_km/bundle.rs:51 `return err(format!("concept_id escapes bundle root: {concept_id:?}"));`
  evidence:   rust/crates/cairn-query/src/tools_km/concept.rs:29 `pub extensions: Vec<(String, Yaml)>,`
  evidence:   rust/crates/cairn-query/src/tools_km/concept.rs:126 `pub fn to_markdown(&self) -> String {`
  evidence:   rust/crates/cairn-query/src/tools_km/concept.rs:169 `format!("---\n{}\n---\n\n{}", emit_yaml(&Yaml::Hash(fm)), self.body)`
  evidence:   rust/crates/cairn-query/src/tools_km/concept.rs:183 `pub(crate) fn write_file_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {`
  evidence:   rust/crates/cairn-query/src/tools_km/concept.rs:262 `let body = text[body_start..].trim_start_matches('\n').to_string();`
  evidence:   rust/crates/cairn-query/src/tools_wiki.rs:1013 `let cid = format!("wiki/pages/{repo}/{page_id}");`
  evidence:   rust/crates/cairn-query/src/tools_wiki.rs:1020 `.filter(|c| c.type_ == "Wiki-Article")`
  status:     PARTIAL
  verify:     grep -n -F 'open_initialized' rust/crates/cairn-cli/src/cmds_knowledge/helpers.rs
  gap:        the bundle, the atomic write and the store factory exist; no page type, no prefix and no writer for document pages exist.

item 3: "FR-003 — one outcome line per file and closing counts"
  evidence:   rust/crates/cairn-cli/src/cmds_knowledge/helpers.rs:16 `pub(super) fn cli_err(msg: &str) -> ExitCode {`
  evidence:   rust/crates/cairn-query/src/convert.rs:7 `pub const EMPTY_EXTRACTION: &str = "empty extraction";`
  status:     NOT_STARTED
  verify:     grep -n -F 'pub(super) fn cli_err' rust/crates/cairn-cli/src/cmds_knowledge/helpers.rs
  gap:        no command reports an import; the report structure and its counts are new.

item 4: "FR-004 — dry run writes nothing"
  evidence:   rust/crates/cairn-cli/src/cmds_knowledge/args.rs:531 `#[arg(long = "dry-run")]`
  status:     NOT_STARTED
  verify:     grep -n -F 'dry-run' rust/crates/cairn-cli/src/cmds_knowledge/args.rs
  gap:        `--dry-run` exists on `cairn wiki generate` only; the document import has no plan-without-write path.

item 5: "FR-005 — an unchanged document leaves its page as it is"
  evidence:   rust/crates/cairn-query/src/tools_km/concept.rs:141 `let ts = self.timestamp.clone().unwrap_or_else(iso_utc_now);`
  evidence:   rust/crates/cairn-query/src/tools_km/bundle.rs:76 `self.update_log("write", &concept.concept_id);`
  status:     NOT_STARTED
  verify:     grep -n -F 'unwrap_or_else(iso_utc_now)' rust/crates/cairn-query/src/tools_km/concept.rs
  gap:        no comparison of a file with a page, no recorded source location, no "unchanged" path.

item 6: "FR-006 — a changed document updates its page in place"
  evidence:   rust/crates/cairn-build/src/embeddings.rs:968 `pub fn embed_knowledge(`
  evidence:   rust/crates/cairn-build/src/embeddings.rs:1033 `ON CONFLICT(doc_id, chunk_index, model) DO UPDATE SET \`
  status:     NOT_STARTED
  verify:     grep -n -F 'pub fn embed_knowledge(' rust/crates/cairn-build/src/embeddings.rs
  gap:        the re-embed-what-changed rule exists for knowledge documents only; nothing replaces a page's passages and vectors together.

item 7: "FR-007 — remove one page with its passage vectors"
  evidence:   rust/crates/cairn-query/src/tools_km/knowledge_docs.rs:302 `pub fn delete_document(`
  evidence:   rust/crates/cairn-query/src/tools_km/knowledge_docs.rs:324 `"DELETE FROM knowledge_embeddings WHERE doc_id = ?",`
  evidence:   rust/crates/cairn-cli/src/cmds_knowledge/docs.rs:576 `pub(super) fn knowledge_remove(doc_id: &str, db: Option<&str>) -> ExitCode {`
  evidence:   rust/crates/cairn-query/src/tools_km/knowledge_docs.rs:92 `"Refused: '{doc_id}' resolves to '{resolved}', outside the knowledge/ namespace. \`
  status:     NOT_STARTED
  verify:     grep -n -F 'pub fn delete_document(' rust/crates/cairn-query/src/tools_km/knowledge_docs.rs
  gap:        removal exists for `knowledge/` documents and refuses every other namespace; nothing removes a document page.

item 8: "FR-008 — passages at headings, bounded"
  evidence:   rust/crates/cairn-build/src/embeddings.rs:19 `pub const DEFAULT_MAX_TOKENS: usize = 512;`
  evidence:   rust/crates/cairn-build/src/embeddings.rs:235 `fn cap_chars(text: String, max_chars: usize) -> String {`
  evidence:   rust/crates/cairn-query/src/convert.rs:518 `"#".repeat(level as usize)`
  evidence:   rust/crates/cairn-query/src/convert.rs:22 `let text = text_paragraphs(&raw).join("\n\n");`
  status:     NOT_STARTED
  verify:     grep -n -F 'DEFAULT_MAX_TOKENS' rust/crates/cairn-build/src/embeddings.rs
  gap:        no passage splitter exists; chunkers cover symbols, whole knowledge documents and memories.

item 9: "FR-009 — embed every passage and store each vector with it"
  evidence:   rust/crates/cairn-query/src/tools_search.rs:449 `pub fn resolve_backend(name: &str) -> (EffectiveBackend, Option<String>) {`
  evidence:   rust/crates/cairn-query/src/tools_search.rs:839 `pub fn embed_query(env: &SemanticEnv, text: &str) -> Result<(Vec<u8>, usize), String> {`
  evidence:   rust/crates/cairn-query/src/tools_search.rs:721 `pub fn server_embed(`
  evidence:   rust/crates/cairn-query/src/tools_search.rs:545 `pub fn hash_vec(text: &str) -> Vec<f64> {`
  evidence:   rust/crates/cairn-query/src/tools_search.rs:895 `pub fn native_embed_texts(`
  evidence:   rust/crates/cairn-store/src/schema.rs:175 `PRIMARY KEY (doc_id, chunk_index, model)`
  status:     PARTIAL
  verify:     grep -n -F 'pub fn embed_query' rust/crates/cairn-query/src/tools_search.rs
  gap:        every embedding primitive is public in cairn-query, but only for one query text at a time; no table holds document passage vectors.

item 10: "FR-010 — store without vectors when no backend answers"
  evidence:   rust/crates/cairn-query/src/tools_search.rs:864 `EffectiveBackend::Unavailable => Err("embedding backend unavailable".to_string()),`
  evidence:   rust/crates/cairn-cli/src/cmds_knowledge/docs.rs:1098 `tools_search::semantic_env(None).backend != EffectiveBackend::Unavailable;`
  status:     PARTIAL
  verify:     grep -n -F 'embedding backend unavailable' rust/crates/cairn-query/src/tools_search.rs
  gap:        the degrade rule exists for knowledge ingest only.

item 11: "FR-011 — rank passages by meaning above a threshold"
  evidence:   rust/crates/cairn-query/src/tools_search.rs:970 `pub fn cosine_scan(`
  evidence:   rust/crates/cairn-build/tests/review_incremental_embed.rs:104 `fn spawn_embed_server(`
  status:     PARTIAL
  verify:     grep -n -F 'pub fn cosine_scan(' rust/crates/cairn-query/src/tools_search.rs
  gap:        the scan ranks whole knowledge documents by their single chunk; nothing ranks passages.

item 12: "FR-012 — keyword matches and the reason they are keyword matches"
  evidence:   rust/crates/cairn-query/src/tools_km/memory_search.rs:113 `fn lexical_memory_match(concepts: Vec<Concept>, query: &str) -> Vec<Concept> {`
  evidence:   rust/crates/cairn-query/src/tools_km/memory_search.rs:344 `"({} of {total} memories not yet embedded -- run `cairn memory embed` for semantic recall)",`
  evidence:   rust/crates/cairn-query/src/tools_km/util.rs:204 `pub fn simple_tokenize(text: &str, extra_stop: Option<&HashSet<String>>) -> Vec<String> {`
  evidence:   rust/crates/cairn-query/src/tools_km/util.rs:208 `for tok in text.split(|c: char| !c.is_ascii_alphanumeric()) {`
  evidence:   rust/crates/cairn-query/src/tools_km/util.rs:210 `if tok.len() >= 3 && !stop.contains(tok.as_str()) && !seen.contains(&tok) {`
  evidence:   rust/crates/cairn-query/src/tools_km/memory_search.rs:131 `let hits = tokens.iter().filter(|t| hay.contains(t.as_str())).count();`
  evidence:   rust/crates/cairn-query/src/tools_search.rs:557 `for ch in text.to_lowercase().chars() {`
  evidence:   rust/crates/cairn-query/src/tools_search.rs:558 `if ch.is_alphanumeric() {`
  status:     PARTIAL
  verify:     grep -n -F 'fn lexical_memory_match' rust/crates/cairn-query/src/tools_km/memory_search.rs
  gap:        a keyword matcher and an awaiting-embedding hint exist for memories; neither covers document passages. The memory tokenizer is not reused (D-014): it splits on every character that is not ASCII-alphanumeric, keeps a word only when it is three characters or more, drops `BASE_STOP_WORDS`, and memory recall matches by substring. The standard library's Unicode classification and lowercasing, which `hash_vec` already uses, build the document tokenizer.

item 13: "FR-013 — `cairn wiki search` prints document passages after the page lines"
  evidence:   rust/crates/cairn-cli/src/cmds_knowledge/wiki.rs:52 `pub(super) fn wiki_search(query: &str, knowledge: Option<&str>) -> ExitCode {`
  evidence:   rust/crates/cairn-cli/src/cmds_knowledge/wiki.rs:60 `println!("No wiki matching '{query}'.");`
  evidence:   rust/crates/cairn-cli/src/cmds_knowledge/wiki.rs:63 `for c in results.iter().take(20) {`
  evidence:   rust/crates/cairn-cli/src/cmds_knowledge/args.rs:185 `#[arg(long, default_value_t = 20, value_parser = clap::value_parser!(i64).range(1..))]`
  evidence:   rust/crates/cairn-cli/src/cmds_knowledge/args.rs:188 `#[arg(long, default_value_t = 0.3, value_parser = parse_unit_interval)]`
  evidence:   rust/crates/cairn-cli/src/cmds_knowledge/args.rs:6 `fn parse_unit_interval(text: &str) -> Result<f64, String> {`
  status:     PARTIAL
  verify:     grep -n -F 'pub(super) fn wiki_search' rust/crates/cairn-cli/src/cmds_knowledge/wiki.rs
  gap:        the command takes no `--limit`, `--threshold` or `--db` and prints generated pages only.

item 14: "FR-014 — read-only MCP tool `wiki_search`"
  evidence:   rust/crates/cairn-daemon/src/tools.rs:633 `"search_knowledge",`
  evidence:   rust/crates/cairn-daemon/src/tools.rs:638 `"limit": prop_default("limit", "integer", "Maximum results.", serde_json::json!(10)),`
  evidence:   rust/crates/cairn-daemon/src/tools.rs:301 `fn text_tool(`
  evidence:   rust/crates/cairn-daemon/src/tools.rs:330 `annotations.read_only_hint = Some(read_only);`
  status:     NOT_STARTED
  verify:     grep -n -F '"search_knowledge",' rust/crates/cairn-daemon/src/tools.rs
  gap:        the catalog has no document tool.

item 15: "FR-015 — document pages and passage search in the dashboard catalog"
  evidence:   rust/crates/cairn-cli/src/dashboard/mod.rs:1369 `async fn wiki(State(state): State<AppState>, uri: Uri, headers: HeaderMap) -> Response {`
  evidence:   rust/crates/cairn-cli/src/dashboard/mod.rs:1414 `if !query.is_empty() {`
  evidence:   rust/crates/cairn-cli/dashboard-assets/templates/wiki.html:18 `input changed delay:300ms`
  evidence:   rust/crates/cairn-cli/dashboard-assets/templates/wiki.html:19 `{{ forms.field('text', 'q', 'Search', filters.q, placeholder='title, page id, or description') }}`
  evidence:   rust/crates/cairn-cli/dashboard-assets/templates/wiki_results.html:18 `<div id="wiki-results" aria-live="polite">`
  status:     PARTIAL
  verify:     grep -n -F 'async fn wiki(' rust/crates/cairn-cli/src/dashboard/mod.rs
  gap:        the catalog knows generated pages only; its filter is a substring match over title, page id and description.

item 16: "FR-016 — read-only MCP tool `wiki_read`"
  evidence:   rust/crates/cairn-query/src/tools_km/tools.rs:375 `pub fn get_compass(bundle: &Bundle, module: &str) -> Result<String, ToolError> {`
  evidence:   rust/crates/cairn-build/src/embeddings.rs:908 `const KNOWLEDGE_MAX_CHARS: usize = 16_000;`
  evidence:   rust/crates/cairn-daemon/src/server.rs:215 `/// CAIRN_MAX_RESULT_CHARS override of the 60k-per-result cap.`
  status:     NOT_STARTED
  verify:     grep -n -F 'pub fn get_compass' rust/crates/cairn-query/src/tools_km/tools.rs
  gap:        no tool prints a page or one of its sections.

item 17: "FR-017 — the dashboard reading view with a table of contents"
  evidence:   rust/crates/cairn-cli/src/dashboard/markdown.rs:267 `pub fn render_markdown_with_toc(`
  evidence:   rust/crates/cairn-cli/dashboard-assets/templates/wiki_page.html:48 `<nav class="wiki-toc" aria-label="On this page">`
  evidence:   rust/crates/cairn-cli/src/dashboard/mod.rs:1892 `.route("/wiki/{repo}/{page_id}", get(wiki_page_repo))`
  evidence:   rust/crates/cairn-cli/src/dashboard/kb.rs:313 `pub fn get_wiki_pages(knowledge_dir: &str, repo: Option<&str>) -> Result<Vec<Value>, String> {`
  status:     PARTIAL
  verify:     grep -n -F 'pub fn render_markdown_with_toc(' rust/crates/cairn-cli/src/dashboard/markdown.rs
  gap:        the renderer, the outline and the layout serve generated pages; no route reads a document page.

item 18: "FR-018 — open the reading view at the matched passage"
  evidence:   rust/crates/cairn-cli/src/dashboard/markdown.rs:372 `let anchor = next_slug(&mut slug_counts, raw_title);`
  evidence:   rust/crates/cairn-cli/src/dashboard/markdown.rs:377 `if level == 2 || level == 3 {`
  status:     NOT_STARTED
  verify:     grep -n -F 'let anchor = next_slug' rust/crates/cairn-cli/src/dashboard/markdown.rs
  gap:        anchors exist for headings only; nothing marks a run of blocks inside a page.

item 19: "FR-019 — links between imported documents"
  evidence:   rust/crates/cairn-cli/src/dashboard/markdown.rs:74 `if target.starts_with("http://")`
  evidence:   rust/crates/cairn-cli/src/dashboard/markdown.rs:84 `out.push_str(&rest[start..end]);`
  evidence:   rust/crates/cairn-cli/src/dashboard/markdown.rs:96 `fn site_path(target: &str) -> bool {`
  status:     NOT_STARTED
  verify:     grep -n -F 'if target.starts_with("http://")' rust/crates/cairn-cli/src/dashboard/markdown.rs
  gap:        the renderer allows http, https, same-origin paths and fragments; a relative file link stays escaped literal text.

item 20: "FR-020 — report passages, awaiting embedding and pages imported as written"
  evidence:   rust/crates/cairn-cli/src/cmds_knowledge/wiki.rs:343 `pub(super) fn wiki_status(repo: Option<&str>, knowledge: Option<&str>) -> ExitCode {`
  evidence:   rust/crates/cairn-cli/src/cmds_knowledge/wiki.rs:354 `println!("No wiki pages planned; run 'cairn wiki generate --llm' first.");`
  evidence:   rust/crates/cairn-cli/src/cmds_knowledge/wiki.rs:414 `println!("Wiki pages: {shown}  {totals}  {freshness}");`
  evidence:   rust/crates/cairn-query/src/tools_km/memory_search.rs:335 `pub fn unembedded_memory_hint(conn: &Connection, bundle: &Bundle) -> Result<String, ToolError> {`
  evidence:   rust/crates/cairn-query/src/tools_km/memory_search.rs:323 `fn configured_embed_model() -> String {`
  status:     PARTIAL
  verify:     grep -n -F 'pub(super) fn wiki_status' rust/crates/cairn-cli/src/cmds_knowledge/wiki.rs
  gap:        the status report returns before its last line when no page is planned; nothing counts documents.

item 21: "FR-021 — an import never deletes a page; a colliding id is skipped"
  evidence:   rust/crates/cairn-query/src/tools_km/knowledge_docs.rs:302 `pub fn delete_document(`
  evidence:   rust/crates/cairn-query/src/tools_km/knowledge_docs.rs:92 `"Refused: '{doc_id}' resolves to '{resolved}', outside the knowledge/ namespace. \`
  status:     NOT_STARTED
  verify:     grep -n -F 'pub fn delete_document(' rust/crates/cairn-query/src/tools_km/knowledge_docs.rs
  gap:        no page id is derived from a source path and no import exists to skip or preserve anything.

item 22: "FR-022 — page id from the file path; title from first heading, format or file name"
  evidence:   rust/crates/cairn-query/src/tools_km/util.rs:317 `pub fn slugify(text: &str) -> String {`
  evidence:   rust/crates/cairn-query/src/tools_km/util.rs:334 `const RESERVED_FILE_NAMES: &[&str] = &["index", "log"];`
  evidence:   rust/crates/cairn-query/src/tools_km/util.rs:348 `pub(super) fn slug_segment(text: &str) -> String {`
  evidence:   rust/crates/cairn-query/src/tools_km/bundle.rs:100 `if name == "index.md" || name == "log.md" {`
  evidence:   rust/crates/cairn-query/src/tools_km.rs:87 `BASE_STOP_WORDS, ToolError, failure_signature, format_iso_utc, iso_utc_date_now,`
  evidence:   rust/crates/cairn-query/src/convert.rs:96 `fn docx_to_markdown(bytes: &[u8]) -> Result<String, String> {`
  evidence:   rust/crates/cairn-query/src/convert.rs:19 `fn pdf_to_markdown(bytes: &[u8]) -> Result<String, String> {`
  status:     PARTIAL
  verify:     grep -n -F 'pub(super) fn slug_segment' rust/crates/cairn-query/src/tools_km/util.rs
  gap:        `slug_segment` gives exactly the segment rule but is visible inside `tools_km` only and not re-exported; neither converter reads the format's own title.

item 23: "FR-023 — exit 0, 1 and 2"
  evidence:   rust/crates/cairn-cli/src/cmds_knowledge/helpers.rs:16 `pub(super) fn cli_err(msg: &str) -> ExitCode {`
  evidence:   rust/crates/cairn-cli/src/cmds_knowledge/helpers.rs:27 `ExitCode::from(2)`
  evidence:   rust/crates/cairn-cli/src/cli.rs:48 `pub fn run(args: &[String]) -> ExitCode {`
  status:     PARTIAL
  verify:     grep -n -F 'ExitCode::from(2)' rust/crates/cairn-cli/src/cmds_knowledge/helpers.rs
  gap:        the exit helpers exist; clap owns usage errors; the import has no exit rule yet.

item 24: "FR-024 — fuse meaning and keyword rankings by reciprocal rank"
  evidence:   rust/crates/cairn-query/src/tools_km/memory_search.rs:230 `for (cid, _score) in rrf_fuse(&[lexical_ids, semantic_ids], 60) {`
  evidence:   rust/crates/cairn-query/src/tools_search.rs:1057 `pub fn rrf_fuse(rankings: &[Vec<String>], k: i64) -> Vec<(String, f64)> {`
  evidence:   rust/crates/cairn-query/src/tools_search.rs:1068 `fused.sort_by(|(id_a, score_a), (id_b, score_b)| {`
  evidence:   rust/crates/cairn-query/src/tools_km/knowledge_search.rs:68 `let mut results = lexical_search(conn, bundle, query, limit, false)?;`
  status:     NOT_STARTED
  verify:     grep -n -F 'rrf_fuse(&[lexical_ids, semantic_ids], 60)' rust/crates/cairn-query/src/tools_km/memory_search.rs
  gap:        memory recall fuses two rankings of concept ids; knowledge search appends semantic hits after lexical ones; nothing fuses two rankings of passages or breaks their ties by passage order.

item 25: "FR-025 — importing again embeds the passages that still lack a vector"
  evidence:   rust/crates/cairn-build/src/embeddings.rs:968 `pub fn embed_knowledge(`
  evidence:   rust/crates/cairn-build/src/embeddings.rs:978 `let cids = bundle.list_concepts(Some("knowledge/"));`
  status:     NOT_STARTED
  verify:     grep -n -F 'pub fn embed_knowledge(' rust/crates/cairn-build/src/embeddings.rs
  gap:        the backfill rule embeds whole knowledge documents that lack a vector or changed; nothing backfills the passages of a page whose text did not change.

item 26: "FR-026 — `cairn wiki show PAGE-ID`"
  evidence:   rust/crates/cairn-cli/src/cmds_knowledge/wiki.rs:464 `pub(super) fn wiki_export(out_dir: &str, force: bool, knowledge: Option<&str>) -> ExitCode {`
  status:     NOT_STARTED
  verify:     grep -n -F 'pub(super) fn wiki_export' rust/crates/cairn-cli/src/cmds_knowledge/wiki.rs
  gap:        `cairn wiki export` is the only command that writes page content out; none prints one page.

item 27: "FR-030 — a file that cannot be imported is skipped with its reason"
  evidence:   rust/crates/cairn-query/src/convert.rs:10 `pub fn convert_document(suffix: &str, bytes: &[u8]) -> Result<String, String> {`
  evidence:   rust/crates/cairn-query/src/convert.rs:86 `"conversion failed: {name} exceeds decompressed size limit ({limit} bytes)"`
  evidence:   rust/crates/cairn-query/src/convert.rs:65 `const MAX_DOCX_PART_BYTES: u64 = 16 * 1024 * 1024;`
  status:     PARTIAL
  verify:     grep -n -F 'pub fn convert_document' rust/crates/cairn-query/src/convert.rs
  gap:        the converter reports per file; the skip vocabulary of ux.md (`no extractable text`, `cannot be converted`, `not valid UTF-8`, `symbolic link (not followed)`) is not produced anywhere.

item 28: "FR-031 — redact before store or embed, and count the redactions"
  evidence:   rust/crates/cairn-query/src/tools_km/util.rs:224 `pub fn strip_private_data(text: &str) -> String {`
  evidence:   rust/crates/cairn-query/src/tools_km/util.rs:227 `let out = p.private_tag.replace_all(text, "[REDACTED]");`
  evidence:   rust/crates/cairn-query/src/tools_km/util.rs:228 `let out = p.uri_cred.replace_all(&out, "${1}://[REDACTED_SECRET]@");`
  evidence:   rust/crates/cairn-query/src/tools_km/util.rs:231 `out = re.replace_all(&out, "[REDACTED_SECRET]").to_string();`
  evidence:   rust/crates/cairn-query/src/tools_km/util.rs:236 `struct Privacy {`
  evidence:   rust/crates/cairn-query/src/tools_km/util.rs:265 (the private-tag pattern; not pasted because check.py reads an angle-bracketed word as a placeholder)
  evidence:   rust/crates/cairn-query/src/tools_km/knowledge_docs.rs:155 `let title = strip_private_data(title);`
  evidence:   rust/crates/cairn-query/src/tools_km/knowledge_docs.rs:156 `let body = strip_private_data(body);`
  evidence:   rust/crates/cairn-query/src/tools_km/memory_capture.rs:146 `let body = strip_private_data(body);`
  status:     PARTIAL
  verify:     grep -n -F 'pub fn strip_private_data' rust/crates/cairn-query/src/tools_km/util.rs
  gap:        the stripping is one compiled regex set that returns a string and no count; the count is new and must come from that same set.

item 29: "FR-032 — `--no-redact` imports a document as written"
  evidence:   rust/crates/cairn-cli/src/cmds_core/args.rs:414 `#[arg(long = "no-reap")]`
  evidence:   rust/crates/cairn-cli/src/cmds_core/args.rs:94 `#[arg(long = "no-build", default_value_t = false)]`
  evidence:   rust/crates/cairn-cli/src/cmds_knowledge/args.rs:531 `#[arg(long = "dry-run")]`
  status:     NOT_STARTED
  verify:     grep -n -F 'no-reap' rust/crates/cairn-cli/src/cmds_core/args.rs
  gap:        the flag and the page's record of its redaction setting do not exist.

item 30: "FR-027 — existing commands and tools keep their behavior and never serve a document page"
  evidence:   rust/crates/cairn-query/src/tools_km/tools.rs:32 `let mut results = bundle.search(query, None)?;`
  evidence:   rust/crates/cairn-query/src/tools_km/tools.rs:34 `results.retain(|c| c.type_.starts_with(type_filter));`
  evidence:   rust/crates/cairn-query/src/tools_km/bundle.rs:132 `pub fn search(&self, query: &str, limit: Option<usize>) -> Result<Vec<Concept>, ToolError> {`
  evidence:   rust/crates/cairn-query/src/tools_km/bundle.rs:151 `if !drafts_asked && cid.starts_with(PENDING_PREFIX) {`
  evidence:   rust/crates/cairn-query/src/tools_km/router.rs:583 `if c.type_ != "Wiki-Article" && c.type_ != "Wiki-Feature" {`
  evidence:   rust/crates/cairn-query/src/tools_km/critic.rs:133 `kind.starts_with("Wiki-")`
  evidence:   rust/crates/cairn-query/src/review.rs:493 `c.type_.starts_with("Wiki") && !tools_km::is_promoted_memory(&c.concept_id)`
  evidence:   rust/crates/cairn-cli/src/cmds_knowledge/wiki.rs:32 `.list_concepts(Some("wiki/pages/"))`
  evidence:   rust/crates/cairn-query/src/tools_km/knowledge_search.rs:125 `let knowledge_cids = bundle.list_concepts(Some("knowledge/"));`
  status:     PARTIAL
  verify:     grep -n -F 'let mut results = bundle.search(query, None)?;' rust/crates/cairn-query/src/tools_km/tools.rs
  gap:        `search_knowledge` searches the whole bundle, so a document page would be returned by an existing MCP tool; two type checks match any type that starts with `Wiki`.

item 31: "FR-028 — a document page passes `cairn validate` and is never judged by the code graph"
  evidence:   rust/crates/cairn-query/src/tools_km/validate.rs:54 `errors.push(format!("{rel}: Missing required field: type"));`
  evidence:   rust/crates/cairn-query/src/tools_km/validate.rs:72 `pub fn validate_paths_stale(conn: &Connection, bundle: &Bundle) -> Vec<StaleConcept> {`
  evidence:   rust/crates/cairn-query/src/tools_km/validate.rs:77 `if cid.starts_with("_tasks/") {`
  evidence:   rust/crates/cairn-cli/src/cmds_lifecycle/status.rs:53 `let wiki_n = bundle.list_concepts(Some("wiki/")).len();`
  status:     PARTIAL
  verify:     grep -n -F 'pub fn validate_paths_stale' rust/crates/cairn-query/src/tools_km/validate.rs
  gap:        `validate_paths_stale` judges every concept except tasks by the backtick references in its body; only `_tasks/` is exempt.

item 32: "FR-029 — the CLI reference, the MCP reference and the change log describe the surface"
  evidence:   docs/cli-reference.md:328 `every whitespace-separated token must match the page's title/description/body, ranked by hit count |`
  evidence:   docs/mcp-tools.md:36 `## The 24 tools by layer`
  evidence:   CHANGELOG.md:14 `## [Unreleased]`
  evidence:   rust/crates/cairn-cli/templates/agent_integration/skill/references/tools.md:25 `- `search_knowledge(query, type_filter="", limit=10, full_body=false)` -- Search wiki, compass, patterns, memory.`
  status:     NOT_STARTED
  verify:     grep -n -F 'token search over the promoted wiki pages' docs/cli-reference.md
  gap:        no document mentions the four commands or the two tools; the tool count is stated as 24 in the references.

item 33: "NFR-001 — untrusted document text never runs in the reading view"
  evidence:   rust/crates/cairn-cli/src/dashboard/markdown.rs:326 `let line = html_escape(raw, false);`
  evidence:   rust/crates/cairn-cli/src/dashboard/markdown.rs:58 `fn inline(escaped_text: &str, link_map: &HashMap<String, String>) -> String {`
  evidence:   rust/crates/cairn-cli/src/dashboard/markdown.rs:335 `if lang == "mermaid" {`
  evidence:   rust/crates/cairn-cli/dashboard-assets/templates/wiki_page.html:72 `mermaid.initialize({ startOnLoad: false, securityLevel: "strict" });`
  status:     PARTIAL
  verify:     grep -n -F 'let line = html_escape(raw, false);' rust/crates/cairn-cli/src/dashboard/markdown.rs
  gap:        the renderer is escape-first and emits no image, style, script or font; generated pages opt in to a client-side mermaid run that document pages must not get.

item 34: "NFR-002 — bounded reads, no symlink, no page outside the bundle, no new dependency"
  evidence:   rust/crates/cairn-query/src/ingest/adapters.rs:8 `pub const INGEST_MAX_FILE_SIZE: u64 = 10 * 1024 * 1024;`
  evidence:   rust/crates/cairn-query/src/ingest/adapters.rs:190 `if ft.is_symlink() {`
  evidence:   rust/crates/cairn-query/src/convert.rs:66 `const MAX_DOCX_TOTAL_BYTES: u64 = 32 * 1024 * 1024;`
  evidence:   rust/crates/cairn-query/src/tools_km/bundle.rs:51 `return err(format!("concept_id escapes bundle root: {concept_id:?}"));`
  evidence:   scripts/deps-baseline.json:58 `"pdf-extract",`
  status:     PARTIAL
  verify:     grep -n -F 'MAX_DOCX_TOTAL_BYTES' rust/crates/cairn-query/src/convert.rs
  gap:        every bound exists for knowledge ingest; the document import must apply the same ones, and the title readers are new.

item 35: "NFR-003 — exactly two read-only MCP tools and read-only dashboard routes"
  evidence:   rust/crates/cairn-daemon/tests/daemon_tools.rs:13 `const EXPECTED_TOOLS: [&str; 24] = [`
  evidence:   rust/crates/cairn-daemon/tests/daemon_tools.rs:44 `assert_eq!(names, EXPECTED_TOOLS);`
  evidence:   rust/crates/cairn-cli/src/dashboard/mod.rs:1896 `.route("/settings/save", post(settings_save))`
  evidence:   rust/crates/cairn-cli/src/dashboard/mod.rs:1897 `.route("/settings/parity-check", post(settings_parity_check))`
  status:     PARTIAL
  verify:     grep -n -F 'const EXPECTED_TOOLS' rust/crates/cairn-daemon/tests/daemon_tools.rs
  gap:        the catalog is pinned at 24 names in catalog order; the dashboard has two POST routes and must keep exactly those.

item 36: "NFR-004 — document text leaves the machine only in embedding requests, redacted first"
  evidence:   rust/crates/cairn-query/src/tools_search.rs:721 `pub fn server_embed(`
  evidence:   rust/crates/cairn-build/src/embeddings.rs:919 `fn knowledge_chunk(concept: &cairn_query::tools_km::Concept) -> String {`
  evidence:   docs/mcp-tools.md:118 `top modules) and queues the writing work — cairn never calls an LLM itself,`
  status:     PARTIAL
  verify:     grep -n -F 'pub fn server_embed(' rust/crates/cairn-query/src/tools_search.rs
  gap:        for knowledge the stored, redacted text is what is embedded; document passages need the same rule.

item 37: "NFR-005 — 10,000 passage vectors ranked under 200 ms"
  evidence:   rust/crates/cairn-query/src/tools_search.rs:970 `pub fn cosine_scan(`
  evidence:   rust/crates/cairn-query/src/tools_km/knowledge_search.rs:330 `const SCAN_LIMIT: i64 = 50_000;`
  evidence:   rust/crates/cairn-query/src/tools_km/knowledge_search.rs:369 `conn.prepare("SELECT doc_id, vec, dim FROM knowledge_embeddings WHERE model = ? LIMIT ?")`
  status:     PARTIAL
  verify:     grep -n -F 'const SCAN_LIMIT' rust/crates/cairn-query/src/tools_km/knowledge_search.rs
  gap:        the direct scan exists; nothing measures or bounds a document passage search.

item 38: "NFR-006 — import completes without a backend; no duplicate page or vector"
  evidence:   rust/crates/cairn-cli/src/cmds_knowledge/docs.rs:1098 `tools_search::semantic_env(None).backend != EffectiveBackend::Unavailable;`
  evidence:   rust/crates/cairn-store/src/schema.rs:175 `PRIMARY KEY (doc_id, chunk_index, model)`
  status:     PARTIAL
  verify:     grep -n -F 'PRIMARY KEY (doc_id, chunk_index, model)' rust/crates/cairn-store/src/schema.rs
  gap:        the key shape that makes a vector unique per passage is reusable; the import that must honor it is new.

item 39: "NFR-007 — a bad file never stops an import or a search"
  evidence:   rust/crates/cairn-query/src/convert.rs:10 `pub fn convert_document(suffix: &str, bytes: &[u8]) -> Result<String, String> {`
  status:     PARTIAL
  verify:     grep -n -F 'pub fn convert_document' rust/crates/cairn-query/src/convert.rs
  gap:        conversion reports per file; the import loop that continues past a failure is new.

item 40: "NFR-008 — results on stdout, warnings and errors on stderr"
  evidence:   rust/crates/cairn-cli/src/cmds_knowledge/helpers.rs:16 `pub(super) fn cli_err(msg: &str) -> ExitCode {`
  status:     PARTIAL
  verify:     grep -n -F 'pub(super) fn cli_err' rust/crates/cairn-cli/src/cmds_knowledge/helpers.rs
  gap:        the convention holds for existing commands; the new commands must follow it.

item 41: "NFR-009 — the reading view follows the dashboard's page patterns"
  evidence:   rust/crates/cairn-cli/dashboard-assets/templates/base.html:215 `<main class="site-main">{% include "_embed_banner.html" %}`
  evidence:   rust/crates/cairn-cli/dashboard-assets/templates/base.html:158 `<nav class="side-nav">`
  evidence:   rust/crates/cairn-cli/dashboard-assets/static/app.css:193 `:focus-visible {`
  evidence:   rust/crates/cairn-cli/dashboard-assets/static/app.css:1567 `@media (min-width: 1100px) {`
  evidence:   rust/crates/cairn-cli/dashboard-assets/templates/wiki_page.html:48 `<nav class="wiki-toc" aria-label="On this page">`
  status:     PARTIAL
  verify:     grep -n -F ':focus-visible {' rust/crates/cairn-cli/dashboard-assets/static/app.css
  gap:        the shell landmarks, the focus ring and the 1100px layout exist; no view marks and focuses a passage or collapses its contents below 1100px.

item 42: "NFR-010 — a workspace without documents reads as before, except the help this contract changes by design"
  evidence:   rust/crates/xtask/src/cli_golden.rs:73 `const COMMANDS: &[&[&str]] = &[`
  evidence:   rust/crates/xtask/src/cli_golden.rs:105 `&["wiki", "search", "golden capture"],`
  evidence:   rust/crates/xtask/src/cli_golden.rs:1012 `fn help_commands() -> Vec<Vec<String>> {`
  evidence:   rust/crates/xtask/src/cli_golden.rs:1024 `.map(|sub| vec![sub.to_string(), "--help".to_string()]),`
  evidence:   rust/crates/xtask/src/cli_golden.rs:140 `&["metrics"],`
  evidence:   rust/crates/xtask/src/cli_golden.rs:145 `&["metrics", "--tasks"],`
  evidence:   rust/crates/cairn-cli/src/cmds_lifecycle/metrics.rs:85 `if args.unused {`
  evidence:   rust/crates/cairn-cli/src/cmds_lifecycle/metrics.rs:86 `sections.push(("never_called", json!(gather_never_called(&conn))));`
  evidence:   rust/crates/cairn-cli/src/cmds_knowledge/args.rs:552 `/// Search promoted wiki pages.`
  evidence:   rust/golden/cli/cases.json:1019 `"label": "wiki --help",`
  evidence:   rust/crates/cairn-cli/tests/dashboard_parity.rs:589 `async fn wiki_routes_parity() {`
  status:     PARTIAL
  verify:     grep -n -F 'fn help_commands()' rust/crates/xtask/src/cli_golden.rs
  gap:        185 frozen cases include `wiki search golden capture`, `wiki status`, `status`, six `metrics` cases and one help case per top-level command. Only `wiki --help` changes by design — its command list gains the new subcommands and the description of `cairn wiki search` — and is re-recorded (D-012). The help of `cairn wiki search` changes too but is not frozen. The `metrics` cases keep their bytes: the never-called list is printed only under `--unused`, which none of them passes.

item 43: "G-01 — the module ratchet, the line budget and the single-writer rule"
  evidence:   docs/modules/modules.json:3 `"max_prod_lines_per_file": 1500`
  evidence:   docs/modules/baseline.json:292 `"lines": 1810,`
  evidence:   docs/modules/baseline.json:293 `"path": "rust/crates/cairn-cli/src/dashboard/mod.rs"`
  evidence:   rust/crates/xtask/src/rust_extract.rs:15 `pub prod_lines: usize,`
  evidence:   rust/crates/xtask/src/rust_extract.rs:94 `fn prod_lines(source: &str, test_rows: &[(usize, usize)]) -> usize {`
  evidence:   rust/crates/xtask/src/module_map.rs:543 `errors.push(format!("orphan file (no owning module): {rel}"));`
  evidence:   rust/crates/xtask/src/module_map.rs:601 `if file_facts.prod_lines > registry.max_prod_lines {`
  evidence:   rust/crates/xtask/src/module_map.rs:615 `if registry.writer_of(table) != Some(module.id.as_str()) {`
  evidence:   docs/modules/modules.json:848 `"title": "The 24 MCP tools and the connection pool",`
  status:     DONE
  verify:     grep -n -F 'max_prod_lines_per_file' docs/modules/modules.json
  gap:        none in the gate; `dashboard/mod.rs` sits at its baselined 1810 production lines, so every line added there must be paid for, and a new table needs exactly one writing module.

item 44: "G-02 — a full build swaps the store file and carries listed tables only"
  evidence:   rust/crates/cairn-store/src/swap.rs:30 `const STATE_TABLE_COLUMNS: &[(&str, &str)] = &[`
  evidence:   rust/crates/cairn-store/src/swap.rs:49 `"knowledge_embeddings",`
  evidence:   rust/crates/cairn-store/src/swap.rs:497 `const MEMORY_EMBEDDINGS_CARRY: &str = "INSERT INTO main.memory_embeddings \`
  evidence:   rust/crates/cairn-store/src/swap.rs:863 `assert_eq!(rows(&dest, table), 1, "{table} must carry");`
  status:     DONE
  verify:     grep -n -F 'const STATE_TABLE_COLUMNS' rust/crates/cairn-store/src/swap.rs
  gap:        none in the gate; a table absent from the carry list loses its rows on the next `cairn build`.

item 45: "G-03 — the schema factory, comment style, doc links and flow coverage"
  evidence:   rust/crates/cairn-store/src/schema.rs:9 `pub const SCHEMA_SQL: &str = r#"`
  evidence:   rust/crates/cairn-store/src/schema.rs:449 `pub fn apply_schema(conn: &Connection) -> rusqlite::Result<()> {`
  evidence:   rust/crates/cairn-store/src/conn.rs:35 `pub fn open_read_only(path: &Path) -> Result<Connection, rusqlite::Error> {`
  evidence:   rust/crates/xtask/src/comment_style.rs:17 `const MAX_BLOCK_LINES: usize = 3;`
  evidence:   rust/crates/xtask/src/check_doc_links.rs:142 `"{knob}: read in code but absent from README.md and docs/\n"`
  evidence:   docs/flows/flows.json:47 `"wiki_status"`
  status:     DONE
  verify:     grep -n -F 'const MAX_BLOCK_LINES' rust/crates/xtask/src/comment_style.rs
  gap:        none in the gates; the design adds no `CAIRN_*` knob, so every comment block must stay within three lines and every new test file needs a flow tag.

item 46: "G-04 — the test harnesses pin the hash backend and the skill gate parses the catalog"
  evidence:   rust/crates/cairn-cli/tests/common/mod.rs:50 `.env("CAIRN_EMBED_BACKEND", "hash")`
  evidence:   rust/crates/cairn-query/tests/common/mod.rs:94 `("CAIRN_EMBED_BACKEND", Some("hash")),`
  evidence:   rust/crates/xtask/src/skill_evals.rs:34 `re!(TOOL_ENTRY,`
  status:     DONE
  verify:     grep -n -F 'CAIRN_EMBED_BACKEND' rust/crates/cairn-cli/tests/common/mod.rs
  gap:        none in the harnesses; a catalog entry must keep the shape `text_tool(` followed by a new line and the quoted name, which the skill gate regex reads.

item 47: "FR-022b — the format's own title is reachable with the recorded libraries"
  evidence:   /Users/tanle/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/pdf-extract-0.12.1/src/lib.rs:6 `pub use lopdf::*;`
  evidence:   /Users/tanle/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/pdf-extract-0.12.1/src/lib.rs:79 `fn get_info(doc: &Document) -> Option<&Dictionary> {`
  evidence:   /Users/tanle/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/pdf-extract-0.12.1/src/lib.rs:152 `fn pdf_to_utf8(s: &[u8]) -> String {`
  evidence:   /Users/tanle/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/lopdf-0.42.0/src/reader.rs:93 `pub fn load_mem(buffer: &[u8]) -> Result<Document> {`
  evidence:   /Users/tanle/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/lopdf-0.42.0/src/lib.rs:22 `mod encodings;`
  status:     PARTIAL
  verify:     grep -n -F 'pub use lopdf::*;' /Users/tanle/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/pdf-extract-0.12.1/src/lib.rs
  gap:        the document and its Info dictionary are public through pdf-extract; pdf-extract's own string decoders and lopdf's encoding tables are private, so a title string needs a local decoder.
```

## Architecture

Five layers, each owning one concern; every arrow points down, so no layer
learns about the one above it.

```text
 user files (.md .pdf .docx)
   │  cairn wiki import (CLI, the only writer)
   ▼
 cairn-query  tools_documents (new module: split, import, keywords, search, read)
   │            │ redaction counter      tools_km/util.rs (one regex set)
   │            │ namespace guards       tools_km/bundle.rs, validate.rs
   │            └ format titles          convert.rs
   ├── writes ──▶ bundle  .knowledge/wiki/documents/**.md   (the page: text + frontmatter)
   ├── writes ──▶ store   document_embeddings               (passage vectors, per model)
   └── reads  ──▶ passages are derived from the page text on every call (never rows)
                         ▲                 ▲                      ▲
              cairn wiki search/show   MCP wiki_search/wiki_read   dashboard /wiki, /documents/*
              (cairn-cli)              (cairn-daemon, read-only)   (cairn-cli, read-only)
```

- **Store** (cairn-store) gains one additive table, `document_embeddings`, and
  one entry in the swap carry list. It is the only place passage vectors live.
- **Document library** (cairn-query, new module `tools_documents`) holds every
  rule as a pure function over a page text or a store connection: how a
  document is split, imported, searched and read. cairn-daemon depends on
  cairn-query and on cairn-store only (`rust/crates/cairn-daemon/Cargo.toml`
  lists no cairn-build), so the MCP tools call this library directly.
- **CLI** (cairn-cli) adds four subcommands to `cairn wiki`; their handlers are
  thin and live in one new file.
- **MCP** (cairn-daemon) adds exactly two read-only tools that render the
  library's results.
- **Dashboard** (cairn-cli) adds a Documents section to the `/wiki` catalog and
  a reading view on its own top-level route; the markdown renderer gains a
  document mode.

The generated code wiki is untouched: it plans from the graph
(`rust/crates/cairn-query/src/tools_wiki.rs:250`), reads `wiki/pages/` only
(`rust/crates/cairn-query/src/tools_wiki.rs:1013`) and keeps its own
manifest. Document pages sit beside it under `wiki/documents/` and share
nothing with it but the `wiki/` prefix that `cairn status` counts.

## Solution

### Chosen approach

#### What is stored (FR-002, FR-022, FR-031, FR-032)

**A document page is one OKF concept file** in the knowledge bundle of the
workspace the import runs in:

```text
.knowledge/wiki/documents/{segment}[/{segment}…].md
```

- The **page id** is the file's path without `.md`: `wiki/documents/` plus one
  segment per path component of the source file under the imported folder (for
  a single file, its name without extension). Each component goes through the
  existing `slug_segment` rule (`rust/crates/cairn-query/src/tools_km/util.rs:348`),
  so a component that slugs to nothing or to `index` or `log` gets the stable
  hash suffix and `list_concepts` keeps listing it
  (`rust/crates/cairn-query/src/tools_km/bundle.rs:100`).
- **Frontmatter**: `type: Document`, `title`, the `generated{by,at}` and
  `okf_version` fields `to_markdown` always writes
  (`rust/crates/cairn-query/src/tools_km/concept.rs:126`), and six extensions
  in this order:

| Key | Value |
|---|---|
| `doc_source` | the source file's absolute path |
| `doc_rel` | the file's path under the imported folder (`/`-separated); a single file's name |
| `doc_format` | `markdown`, `pdf` or `docx` |
| `doc_redacted` | `true`, or `false` for a page imported with `--no-redact` |
| `doc_passages` | the number of passages the page keeps (at most 2,000) |
| `doc_toc` | the table of contents: a list of `{level, text}` in document order |

- **Body**: the document's whole text after redaction, nothing added. The
  import never writes a table of contents, a provenance note or a title line
  into the body.

Unknown frontmatter keys round-trip through `extensions`
(`rust/crates/cairn-query/src/tools_km/concept.rs:29`), so a page written by
this feature is read back unchanged by `Bundle::read_concept`.

**Passages are not rows.** A passage is a deterministic piece of the page's
stored text, produced by `split_passages` (new) on every call that needs it.
The only per-passage rows are vectors, in one new store table:

```sql
CREATE TABLE IF NOT EXISTS document_embeddings (
    doc_id TEXT NOT NULL,
    passage_index INTEGER NOT NULL,
    model TEXT NOT NULL,
    dim INTEGER NOT NULL,
    vec BLOB NOT NULL,
    split_ver INTEGER NOT NULL DEFAULT 1,
    embedded_at TIMESTAMP,
    PRIMARY KEY (doc_id, passage_index, model)
);
CREATE INDEX IF NOT EXISTS idx_document_embeddings_model ON document_embeddings(model);
```

It goes into `SCHEMA_SQL` beside `knowledge_embeddings`
(`rust/crates/cairn-store/src/schema.rs:167`), so `apply_schema` creates it on
the next writable open and no migration marker is needed. The primary key is
the shape that already makes a vector unique per document chunk and model
(`rust/crates/cairn-store/src/schema.rs:175`); `passage_index` replaces
`chunk_index`. There is no `chunk` column: the passage text is the page's.

#### How a document becomes passages (FR-008, FR-022)

`split_passages(text) -> Split` (new, `tools_documents/split.rs`) is a pure
function; import, search, status and read all call it, so they can never
disagree. `Split` carries the headings and the passages in document order.

- **Heading rule** (the dashboard renderer's, so the two agree): a line that
  starts at column 0 with one to six `#` followed by whitespace
  (`rust/crates/cairn-cli/src/dashboard/markdown.rs:364`); a line that starts
  with three backticks opens or closes a fence and headings inside a fence are
  not headings (`rust/crates/cairn-cli/src/dashboard/markdown.rs:335`).
  Underlined (setext) headings are not headings.
- **Heading text**: the line without its hashes, trimmed, without inline
  markup — paired backticks dropped, a link reduced to its label, runs of `*`
  dropped, and `_` dropped unless it joins two word characters.
- **Title**: the first heading's text; else the format's own title
  (`document_title` (new) in `rust/crates/cairn-query/src/convert.rs`) when it
  is not blank; else the file name without extension. The title is read from
  the redacted text.
- **Heading path**: the heading's text preceded by each enclosing heading's
  text, outermost first, joined with ` > `; the first heading is left out when
  it became the title; text before the first heading and text directly under
  the title heading has the empty path.
- **Passages**: the lines under one heading up to the next heading, leading and
  trailing blank lines dropped; the lines before the first heading are a
  passage of their own; a heading with nothing beneath it forms none.
- **Long passages**: a passage over 2,048 characters is cut into consecutive
  pieces at line boundaries, or at the 2,048th character when one line is
  longer; concatenating the pieces gives back the passage exactly.
- **Cap**: the first 2,000 passages are kept; the rest are counted as
  `not indexed`.
- **Table of contents**: every heading in order as `{level, text}`, except the
  heading that became the title.

Each passage records its `index`, `heading_path`, text and its line span in
the page text; the line span is what the reading view marks.

#### The import (FR-001, FR-003 to FR-006, FR-010, FR-021 to FR-023, FR-025, FR-030 to FR-032)

`import_documents(request, progress) -> Result<ImportReport, ImportError>`
(new, `tools_documents/import.rs`) runs these steps; the CLI handler prints
each outcome as `progress` reports it.

1. **Resolve the path.** A path that does not exist fails the whole run with
   `Error: {path} does not exist.` and exit 1.
2. **List the files in path order.** A directory is walked recursively: hidden
   entries are ignored and not reported, a symlink is never followed, and
   every other entry, a symlink included, gets a line. A single file is the
   whole list.
3. **Open the store** (skipped by `--dry-run`): `StorePaths::ensure`, then
   `open_db_writable` (`rust/crates/cairn-cli/src/cmds_knowledge/helpers.rs:97`),
   which creates the store and applies the schema without a build. A failure
   ends the run with `Error: cannot write the store: {reason}.` and exit 1.
   Then take the bundle lock (`rust/crates/cairn-query/src/tools_km/bundle.rs:196`)
   for the rest of the run.
4. **Resolve the embedding backend once**: `semantic_env(None)`
   (`rust/crates/cairn-query/src/tools_search.rs:488`).
5. **For each file, decide one outcome.** The first rule that applies wins:

| Check | Outcome |
|---|---|
| the entry is a symbolic link | `skipped … symbolic link (not followed)` |
| not a regular file, or cannot be read | `skipped … cannot be read: {detail}` |
| extension is not `.md`, `.pdf` or `.docx`, any letter case | `skipped … unsupported file type ({extension})` |
| larger than 10 MiB | `skipped … file is larger than 10 MiB ({size} bytes)` |
| markdown that is not valid UTF-8 | `skipped … not valid UTF-8` |
| PDF or DOCX whose conversion fails | `skipped … cannot be converted: {detail}` |
| PDF, DOCX or markdown with no text | `skipped … no extractable text` |
| derives the id of a page recorded at another location, with other text | `skipped … page id {id} is already imported from {path}; …` |
| no page at this location and no page with this id | `created` |
| a page at this location, or with this id and the same text | `unchanged` |
| a page at this location with other text | `updated` |
| a page write fails | `failed … store write failed: {reason}` |

   `{detail}` is the converter's message without its `conversion failed: `
   prefix; `{extension}` is the lowercase extension with its dot, or `none`.
   Before a text is stored or compared, one leading byte-order-mark character
   is removed from a markdown text, then the blank lines that open the text:
   every line before its first content line, whatever the line ending. The
   page therefore begins at the document's first content line (ux.md,
   conventions; D-010).
6. **Redact, unless `--no-redact`.** `strip_private_data_counted` (new, beside
   `strip_private_data` at `rust/crates/cairn-query/src/tools_km/util.rs:224`)
   runs the same three replacement passes over the whole text — title included,
   since the title is read from the text — and returns the text plus two
   counts. `{r} redacted` is the sum of the counts.
7. **Compare** the redacted text with the page's body, byte for byte. The page
   looked up is the one whose `doc_source` is this file's absolute path, else
   the one whose id the file derives.
8. **Write.** For a created or updated page the order is fixed: delete every
   vector of the page (all models), write the page file atomically
   (`rust/crates/cairn-query/src/tools_km/concept.rs:183`), then embed. The
   delete comes first so that no vector of an older text can ever be attributed
   to the new one, whatever fails in between. An unchanged page is not
   rewritten; its text, title, passages and vectors stay as they are and only
   passages without a vector under the current model are embedded (FR-025).
   An unchanged page found by its id alone records this file's location — and
   its line reads `now at {path}` — only when its recorded location no longer
   exists, which is what a moved file looks like.
9. **Embed** each kept passage whose vector is missing: the embedded text is
   the heading path, a newline, and the passage text (the heading path cut at
   512 characters), in batches of 32 through `embed_passages` (new), which
   dispatches exactly as `embed_query` does
   (`rust/crates/cairn-query/src/tools_search.rs:839`) — `hash_vec` with
   `DEFAULT_DIM`, `server_embed` with `server_model()`, `native_embed_texts` —
   and writes `split_ver = 1` with every row.
10. **Reap**: delete vectors whose `doc_id` has no page file, the way
    `reap_orphaned_memory_embeddings` does
    (`rust/crates/cairn-build/src/embeddings.rs:1212`).
11. **Close**: the count line, the redaction line when any were made, the
    embedding line. Exit 0 when at least one document was created, updated or
    left unchanged and none failed; exit 1 with
    `Error: no document could be imported from {path}.` when none was, and
    with `Error: cannot write the store: {reason}.` when one failed.

`--dry-run` runs steps 1, 2, 4 to 7 and prints the same lines with the
`would …` words. It opens an existing store read-only, never creates one,
takes no lock and writes nothing. `--no-redact` changes step 6 only: the text
is stored as written, the page records `doc_redacted: false`, no redaction is
counted, and every outcome word, comparison and exit code is the same.

`remove_document(conn, bundle, page_id)` (new, same file) is the only other
writer: it deletes the page's vectors, then its file, and reports a page that
does not exist without touching anything. `document_status(conn, bundle)`
(new) returns the page count, the passage count, the passages awaiting a
vector under `configured_embed_model()` — read without probing any backend —
and the pages recorded as written.

#### Search (FR-011, FR-012, FR-024, FR-025)

`search_passages(conn, bundle, query, limit, threshold) -> SearchOutcome`
(new, `tools_documents/search.rs`):

1. List the document pages, read each one and split it: the passages and
   their total `n`.
2. Read the embedded passages: `SELECT doc_id, passage_index, vec, dim FROM
   document_embeddings WHERE model = ? AND split_ver = ?`. A row whose page is
   gone is ignored, so a result can never name a page that no longer exists.
3. **Keyword ranking** (D-014): the query's words are `query_words(query)`
   (`rust/crates/cairn-query/src/tools_documents/keywords.rs`, new) — the
   distinct words of the query that are two characters or more, lowercased,
   with no stop-word list; a word is a run of alphanumeric characters in the
   Unicode sense. A query word occurs in a passage when it equals a whole word
   of that passage's heading path or text, compared after Unicode lowercasing —
   never by substring (`occurrences`, same file). Passages with at least one
   occurring word are ranked by how many of the query's words occur, ties by
   page id and passage order. A query left with no word has an empty keyword
   ranking.
4. **Meaning ranking**: when the backend is available and at least one passage
   has a vector, `embed_query` the query and rank with `cosine_scan` at the
   threshold, in batches the way `semantic_knowledge_search` scans
   (`rust/crates/cairn-query/src/tools_km/knowledge_search.rs:322`), keeping
   every passage at or above the threshold. A query that cannot be embedded
   is treated as an unavailable backend.
5. **Fusion**: `rrf_fuse(&[keyword, meaning], 60)`
   (`rust/crates/cairn-query/src/tools_search.rs:1057`) over both complete
   rankings, with the key `{page id}#{index zero-padded to six digits}`. `#`
   sorts below every character an id can hold, so `rrf_fuse`'s own tie-break
   (`rust/crates/cairn-query/src/tools_search.rs:1068`) is exactly page id,
   then passage order, and the order is the same for the same store and query.
   The first `limit` keys are the answer.
6. **Label**: a passage the meaning ranking holds carries
   `semantic_provenance(&env)` (`rust/crates/cairn-query/src/tools_search.rs:1227`),
   `semantic` or `semantic (hash backend)`; any other carries `lexical`.
7. **Notes**: `awaiting` is `n` minus the embedded passages. The backend
   unavailable, or `awaiting` above zero, is reported in the wording of ux.md.

The keyword pass is one streaming pass over the passages and reads no store
row, so it answers when no vector exists; the meaning pass streams the vector
rows in batches and never materializes them all; that streaming, and fusing
before the cut, is how the design meets the 200 ms bound (NFR-005). The
keyword pass costs one classification per character of the passage text and
one comparison per word, in one pass whatever the number of query words — at
10,000 passages of at most 2,048 characters at most about 20.5 million
characters (D-014).

#### Reading (FR-016, FR-026)

`read_document(bundle, page_id)` (new, `tools_documents/read.rs`) returns the
page: title, source, format, redaction record, passage count, table of
contents and text. `contents_block` renders the stored `doc_toc` as the
nested `Contents:` list, and nothing when `doc_toc` is empty; `section_of`
returns the text of one section, from
its heading line to the next heading of the same or a higher level, choosing
the first section when two share a heading path; `cap_read` cuts a text at
16,000 characters and names the sections that begin after the cut.

#### The CLI (FR-001, FR-003, FR-004, FR-013, FR-020, FR-023, FR-026, FR-032)

Four new variants in `WikiGroup` (`rust/crates/cairn-cli/src/cmds_knowledge/args.rs:520`),
two new options on `Search`, and the exhaustive match in
`run_wiki` (`rust/crates/cairn-cli/src/cmds_knowledge/run.rs:343`) grows an
arm per variant. Handlers go in one new file,
`rust/crates/cairn-cli/src/cmds_knowledge/wiki_documents.rs` (new). Help texts are
the ones ux.md fixes. `wiki_search` and `wiki_status` in
`rust/crates/cairn-cli/src/cmds_knowledge/wiki.rs` keep their page lines and
append the document part.

#### The MCP tools (FR-014, FR-016, FR-032)

Two `text_tool` entries appended to the catalog, both `read_only = true,
destructive = false, idempotent = true`, and two dispatch arms that call the
library and render the result texts of ux.md. A missing or unreadable store is
a note in the result, never an error. `ROUTING_INSTRUCTIONS` gains one line
routing document questions to the two tools.

#### The dashboard (FR-015, FR-017 to FR-019)

- **Catalog** (`/wiki`): the `wiki` handler adds a `documents` context value
  built by `catalog_context` (new) in
  `rust/crates/cairn-cli/src/dashboard/documents.rs` (new);
  a new partial renders the Documents section after the pages section.
- **Reading view** (`/documents/{*page}`): `document_page` (new, same file)
  reads the page and renders `document_page.html` (new). The route is
  top-level, so it can never shadow `/wiki/{repo}/{page_id}`
  (`rust/crates/cairn-cli/src/dashboard/mod.rs:1892`).
- **Renderer, document mode**: `render_document` (new, in
  `rust/crates/cairn-cli/src/dashboard/markdown.rs`) is the existing renderer
  with three additions spelled out in the code guide: block line spans, an
  outline of every heading level, and the marked range.

#### Namespace isolation (FR-027, FR-028, NFR-010)

Three guards keep document pages out of everything that exists today:

1. `Bundle::search_scored` skips a concept under `wiki/documents/` unless the
   prefix asks for it, next to the pending-drafts skip at
   `rust/crates/cairn-query/src/tools_km/bundle.rs:151`. This closes every
   whole-bundle search at once: `search_knowledge`
   (`rust/crates/cairn-query/src/tools_km/tools.rs:32`), the review pack
   (`rust/crates/cairn-query/src/review.rs:493`) and the file context.
2. `validate_paths_stale` skips the same prefix beside `_tasks/`
   (`rust/crates/cairn-query/src/tools_km/validate.rs:77`), so the code graph
   never judges a document.
3. The type is `Document`, which no `starts_with("Wiki")` check can collect
   (`rust/crates/cairn-query/src/tools_km/critic.rs:133`,
   `rust/crates/cairn-query/src/tools_km/router.rs:583`).

Nothing else changes for the existing surfaces: the generated-page commands
read `wiki/pages/` and the manifest, `cairn knowledge remove` refuses outside
`knowledge/` (`rust/crates/cairn-query/src/tools_km/knowledge_docs.rs:92`),
`check_bundle` requires only `type`, and `cairn status` already counts `wiki/`.

#### Requirement coverage

| Requirement | Design element |
|---|---|
| FR-001 | import steps 1–2; `--db`/`--knowledge` on the four commands |
| FR-002 | page file under `wiki/documents/`; import step 3 |
| FR-003 | outcome table; count, redaction and embedding lines |
| FR-004 | `--dry-run` = the same plan with every write skipped |
| FR-005 | import step 7; unchanged page never rewritten; `doc_source` |
| FR-006 | import step 8 (delete vectors, rewrite, re-embed) |
| FR-007 | `remove_document`: vectors deleted, file removed, in that order |
| FR-008 | `split_passages` |
| FR-009 | import step 9; `document_embeddings` |
| FR-010 | backend `Unavailable` stores without vectors, warns, exits 0 |
| FR-011 | search step 4 |
| FR-012 | search steps 3 and 7; `query_words` and `occurrences` in `tools_documents/keywords.rs` (D-014) |
| FR-013 | `cairn wiki search` with `--limit`, `--threshold` |
| FR-014 | MCP `wiki_search` |
| FR-015 | catalog Documents section |
| FR-016 | MCP `wiki_read`, `cap_read` |
| FR-017 | reading view, `render_document` |
| FR-018 | `?passage=N`, marked block range |
| FR-019 | link rewriting between imported documents |
| FR-020 | `document_status`; the import's embedding line |
| FR-021 | outcome row for a colliding id; no step of the import deletes a page |
| FR-022 | page id from `slug_segment`; the title rule |
| FR-023 | import step 11 |
| FR-024 | search step 5 |
| FR-025 | import step 8 (an unchanged page embeds what is missing) |
| FR-026 | `cairn wiki show` |
| FR-027 | namespace isolation |
| FR-028 | namespace isolation guard 2; `check_bundle` unchanged |
| FR-029 | code guide, area 8 |
| FR-030 | outcome table rows 1–7 |
| FR-031 | `strip_private_data_counted`; import step 6 |
| FR-032 | `--no-redact`; `doc_redacted`; the mark on every surface |
| NFR-001 to NFR-010 | the table under Quality, threats, and rollback |

### Alternatives rejected

| Alternative | Why rejected |
|---|---|
| Store passages as rows in a `wiki_passages` table | A second copy of the document text that can drift from the page file; the page is the only source of truth, and deriving passages needs one pure function and no reconciliation. |
| Keep document vectors in `knowledge_embeddings` | `semantic_knowledge_search` scans that table and reads back any concept it finds (`rust/crates/cairn-query/src/tools_km/knowledge_search.rs:369`), so passages would leak into `search_knowledge`. |
| Write the table of contents into the page body | Every surface would render it twice: once from the body and once as its own navigation. |
| A `Wiki-Document` type | Two existing checks collect any type that starts with `Wiki`. |
| A route under `/wiki/…` for the reading view | `/wiki/{repo}/{page_id}` serves every two-segment address under `/wiki`; a repo named `documents` would be shadowed. |
| FTS5 over passages | bm25 does not order by how many of the query's words occur, which is the rule FR-012 fixes; the in-process scan is what knowledge and memory search do today. |
| sqlite-vec for passage vectors | The spec's assumption is a direct scan at the stated corpus size; sqlite-vec is wired for symbols only. |
| A new cairn-build pass for passage vectors | cairn-daemon does not depend on cairn-build, and a second module writing the table would be new debt the module gate cannot baseline. |
| A new external crate for DOCX or PDF titles | `pdf-extract`, `quick-xml` and `zip` already reach both; a dependency would move the frozen baseline. |
| Run mermaid on document fences | Document text is untrusted; a client-side diagram engine over it is code the document controls. |

## Interfaces & data

- **Interfaces**
  - CLI, all additive:
    - `cairn wiki import PATH [--dry-run] [--no-redact] [--db PATH] [--knowledge PATH]`
    - `cairn wiki search QUERY [--limit N] [--threshold F] [--db PATH] [--knowledge PATH]`
    - `cairn wiki show PAGE-ID [--db PATH] [--knowledge PATH]`
    - `cairn wiki remove PAGE-ID [--db PATH] [--knowledge PATH]`
    - `cairn wiki status` prints one more line when a document page exists.
    - `--limit` uses the range parser of `cairn knowledge search`
      (`rust/crates/cairn-cli/src/cmds_knowledge/args.rs:185`) and
      `--threshold` its `parse_unit_interval`
      (`rust/crates/cairn-cli/src/cmds_knowledge/args.rs:188`); clap owns the
      usage error and exit 2 (`rust/crates/cairn-cli/src/cli.rs:48`).
  - MCP, appended in catalog order after `federated_search`:
    - `wiki_search`: `query` (string, required), `limit` (integer, 10),
      `threshold` (number, 0.3).
    - `wiki_read`: `page` (string, required), `section` (string, optional).
    - Both read-only; both answer with text only; both fit under the daemon's
      60k-per-result cap (`rust/crates/cairn-daemon/src/server.rs:215`).
  - Dashboard, GET only:
    - `/wiki?q=…` gains the Documents section and the passage list.
    - `/documents/{*page}` (new): the reading view; `?passage=N` marks one
      passage; the fragment `#passage-N` scrolls to and focuses it.
  - No event, file format or environment variable changes. The design adds no
    `CAIRN_*` knob.
- **Data and migrations**
  - Bundle: new prefix `wiki/documents/` and new type `Document`; a page is
    written only by `cairn wiki import` and removed only by
    `cairn wiki remove`.
  - Store: the additive `document_embeddings` table above, created by
    `SCHEMA_SQL` on the next writable open or by the first import. Readers
    treat a missing table as holding no rows, so a store last written before
    this feature still searches by keyword.
  - Swap: `("document_embeddings", "doc_id, passage_index, model, dim, vec,
    split_ver, embedded_at")` joins `STATE_TABLE_COLUMNS`
    (`rust/crates/cairn-store/src/swap.rs:30`), or the next `cairn build`
    would drop every passage vector.
  - Idempotency: the primary key makes a second vector per passage, model and
    splitter version impossible; the import compares text before it writes, so
    a repeated import rewrites nothing; `remove_document` deletes vectors and
    file in that order and reports an absent page without touching anything.
  - A changed splitter bumps `SPLIT_VER`; older rows stay stored but count as
    awaiting embedding until the next import re-embeds them, instead of
    pointing at the wrong passage.
- **Compatibility**
  - A workspace without a document page prints and serves what it does today,
    apart from the help below: the document part of `wiki search` and
    `wiki status` runs only when a page exists under `wiki/documents/`.
  - The help of `cairn wiki` and of `cairn wiki search` changes by design. One
    frozen case holds it, `wiki --help`, which is re-recorded and its
    recorded diff reviewed (D-012); `wiki search --help` is not a frozen
    case. Every other case keeps its bytes, the six `metrics` cases among
    them.
  - The catalog grows from 24 to 26 tools; a client that pins the count must
    follow. No existing tool changes its schema or answer.
  - An older binary ignores the new table and reads a document page as an
    ordinary `wiki/` concept. Rolling back therefore also removes the
    `wiki/documents/` tree, because an older `search_knowledge` has no guard
    against it.

## Quality, threats, and rollback

| Requirement | Design consequence / mitigation | Rollback or verification |
|---|---|---|
| NFR-001 | The reading view renders only through the escape-first renderer; a link is emitted only for http, https, a same-origin path, a fragment, or a target the handler rewrote itself; the renderer emits no image, style, script or font; the document template never loads mermaid. | Unit checks over a page holding markup, a script tag and an image; the reading view carries no `class="mermaid"` loader. |
| NFR-002 | 10 MiB bound before a read; DOCX parts read through `zip_part` and its 16 MiB / 32 MiB budget (`rust/crates/cairn-query/src/convert.rs:66`); symlinks never followed; a page id is validated segment by segment (no empty, `.` or `..` segment), must resolve under `wiki/documents/`, and is refused by `validate_concept_path` otherwise; no dependency is added. | A symlinked file, an oversized file and a `..` id are each refused; `cargo xtask deps-baseline --check` stays green. |
| NFR-003 | Exactly two `text_tool` entries with `read_only = true`; exactly one new GET route; no POST. | `EXPECTED_TOOLS` grows to 26; `host_allowlist_covers_every_route` lists the new GET path; the POST pair stays two. |
| NFR-004 | The embedded text is derived from the stored, redacted page, so a private block or a credential-shaped string never leaves the machine; `--no-redact` is the only way unredacted text is embedded and its page says so wherever it is presented. No language model is called. | A document with a private block embeds its marker, not the block; grep the embedding request of the test server. |
| NFR-005 | One streaming pass for vectors and one for passage text; no row is materialized twice; the result list is cut after an exact fusion. The keyword pass classifies each character of the passage text once, in one pass whatever the number of query words, and compares a word without allocating when all its characters are ASCII (D-014). | A timing check over 10,000 vectors, best of five runs, without the backend's answer time, asserted only in the optimized profile (D-015); in the unoptimized run the same test asserts completeness and order and nothing about time. The keyword pass runs inside `search_passages`, so the check measures it with the vector scan. |
| NFR-006 | The import completes with `EffectiveBackend::Unavailable`; the primary key and the text comparison make a second page or vector impossible. | Import twice with no backend, then with one; counts and vectors stay single. |
| NFR-007 | Every file is converted and written on its own inside the loop; a failure becomes that file's `skipped` or `failed` line and the loop continues. | A corrupt PDF beside a good one imports the good one. |
| NFR-008 | Outcome lines and closing lines go to stdout; warnings and `Error:` lines go to stderr through `cli_err`. | Capture both streams separately in every CLI check. |
| NFR-009 | One level-1 heading; breadcrumb and contents are navigation landmarks; the contents precede the article in reading order; the marked passage is one focusable element carrying the words `Matched passage`; the shared `:focus-visible` ring (`rust/crates/cairn-cli/dashboard-assets/static/app.css:193`) is the only outline. | Landmark and heading count over the rendered view; a 320 CSS pixel pass shows no page scroll. |
| NFR-010 | The document part of every existing output is gated on the presence of a `wiki/documents/` page; new work goes to new files; the one frozen case the contract changes by design is `wiki --help`. | `cargo xtask cli-golden` after re-recording `wiki --help` and reviewing the recorded diff (D-012); `wiki_routes_parity` and every other frozen case keep their bytes. |
| Threat: markup or script in a document | Escaped before any markup is emitted (`rust/crates/cairn-cli/src/dashboard/markdown.rs:326`); only handler-built link targets reach the allowlist. | The rollback is the revert; the page files stay inert markdown. |
| Threat: a page id that escapes the document area | Segment validation, the prefix and the type check run before any read; `validate_concept_path` refuses the rest. | A `..` id and a generated-page id both answer "not found". |
| Threat: a stale vector after a failed update | Vectors are deleted before a changed page is written. | Kill an import between the two writes; the next import reports the passages awaiting embedding. |
| Threat: an orphan row or a missing page | Search takes its candidates from the page files and ignores rows without a page; the next import reaps them. | Remove a page file by hand; search and status ignore it. |
| Threat: document text used to steer an agent | `wiki_read` and `wiki_search` return document text as tool-result data under a title and a source line; no tool output is executed. | Accepted: a tool result is untrusted input to an agent by the MCP convention. |
| Rollback | The change is additive: one table, one bundle sub-tree, two tools, one route. | Revert the commit and delete `.knowledge/wiki/documents/`; the table may stay, an older binary ignores it. |

## Code guide

### 1. Store schema and swap carry
- **Touches**: `rust/crates/cairn-store/src/schema.rs`, `rust/crates/cairn-store/src/swap.rs`, `docs/modules/module-map.md`
- **Approach**: add the `document_embeddings` table and its index to `SCHEMA_SQL`
  after `memory_embeddings`; add the carry entry to `STATE_TABLE_COLUMNS` and
  one seed row to `seed_store_state`
  (`rust/crates/cairn-store/src/swap.rs:831`).
- **Verify**: `cargo test -p cairn-store`
- **Pitfalls**: the carry tests assert one carried row per listed table
  (`rust/crates/cairn-store/src/swap.rs:863`); the index test compares the
  index set with the one derived from `SCHEMA_SQL`; a read-only open applies
  no schema (`rust/crates/cairn-store/src/conn.rs:35`), so readers must
  tolerate a missing table.

### 2. Redaction counter
- **Touches**: `rust/crates/cairn-query/src/tools_km/util.rs`, `rust/crates/cairn-query/src/tools_km.rs`
- **Approach**: add `RedactionCounts` and `strip_private_data_counted` (new)
  beside `strip_private_data`; both run the same three passes over the one
  `Privacy` regex set, the counted one with a replacement closure that counts.
  `strip_private_data` becomes a call that drops the count, so no caller sees
  a different text. Raise `slug_segment` to `pub` and add it to the `util`
  re-export (`rust/crates/cairn-query/src/tools_km.rs:87`).
- **Verify**: `cargo test -p cairn-query tools_km`
- **Pitfalls**: the private tag must never be pasted into a spec file — check.py
  reads an angle-bracketed word as a placeholder; the count is the number of
  replacements in pass order, so text consumed by an earlier pass is not
  counted twice.

### 3. Namespace guards and format titles
- **Touches**: `rust/crates/cairn-query/src/tools_km/bundle.rs`, `rust/crates/cairn-query/src/tools_km/validate.rs`, `rust/crates/cairn-query/src/convert.rs`, `rust/crates/cairn-query/src/tools_km/memory_search.rs`
- **Approach**: add `DOCUMENT_PAGES_PREFIX` and `Bundle::is_document_page` (new)
  to `bundle.rs` and re-export both; make `search_scored` skip the prefix
  unless it is the one asked for; make `validate_paths_stale` skip it beside
  `_tasks/`; add `document_title(suffix, bytes)` (new) to `convert.rs`; make
  `configured_embed_model` (`rust/crates/cairn-query/src/tools_km/memory_search.rs:323`)
  `pub(crate)` and re-export it.
- **Verify**: `cargo test -p cairn-query`
- **Pitfalls**: `tools_km` must not import `tools_documents` — the module gate
  forbids the cycle — so the prefix constant lives on the `tools_km` side. For
  a PDF, `pdf_extract::Document::load_mem`, `doc.trailer`, `get_object` and
  `Object::String` are public, but `get_info` and `pdf_to_utf8` are private
  (`/Users/tanle/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/pdf-extract-0.12.1/src/lib.rs:79`)
  and lopdf's encoding tables are too: decode a UTF-16BE byte-order-mark
  string with `std`, and any other bytes as Latin-1, which equals
  PDFDocEncoding for every printable Latin-1 character. For a DOCX, read
  `docProps/core.xml` through `zip_part` and take the `title` element by local
  name. Any failure yields `None` and the file name is used.

### 4. Document library (cairn-query)
- **Touches**: `rust/crates/cairn-query/src/lib.rs`, `rust/crates/cairn-query/src/tools_documents.rs` (new), `rust/crates/cairn-query/src/tools_documents/split.rs` (new), `rust/crates/cairn-query/src/tools_documents/import.rs` (new), `rust/crates/cairn-query/src/tools_documents/keywords.rs` (new), `rust/crates/cairn-query/src/tools_documents/search.rs` (new), `rust/crates/cairn-query/src/tools_documents/read.rs` (new), `rust/crates/cairn-query/tests/documents_search_perf.rs` (new)
- **Approach**: the five files hold the rules above. `split` and `keywords`
  depend on nothing, `read` on `split`, `search` on `split`, `keywords` and
  `tools_search`, and `import` on `split`, `search` and `read`. Constants live
  in the module root: `PASSAGE_MAX_CHARS = 2_048`, `PASSAGES_MAX = 2_000`,
  `EXCERPT_CHARS = 200`, `READ_MAX_CHARS = 16_000`, `SPLIT_VER = 1`. The
  excerpt is the first 200 characters of a passage with newlines replaced by
  spaces; when the passage is longer, the piece is cut back to its last space
  if the cut falls inside a word, and `…` is appended.
  `keywords.rs` is the document keyword leg's own tokenizer (D-014) and the
  only place its rule is written: `words(text)` yields each word of a text in
  order; `query_words(query)` yields the distinct lowercased words of a query
  that are two characters or more, in order of first appearance;
  `occurrences(heading_path, text, query_words)` returns how many of the
  query words equal a whole word of the heading path or of the text.
  The NFR-005 check (D-015) is one integration test,
  `rust/crates/cairn-query/tests/documents_search_perf.rs` (new): it builds a
  store of 10,000 passage vectors and runs the same query five times, and it
  asserts the 200 ms budget — best of the five runs, without the embedding
  backend's answering time — only when its own test binary was built
  optimized, which `cfg!(debug_assertions)` reads (the test profile keeps
  debug assertions on, the optimized profile off). In the unoptimized profile
  the same test runs the same query over the same store, asserts that the
  ranking is complete and correctly ordered, and asserts nothing about time,
  so `cargo test --workspace` and CI carry no tight timing assertion
  (`.github/workflows/rust.yml:63` runs the workspace test unoptimized).
- **Verify**: `cargo test -p cairn-query tools_documents`; the NFR-005 test
  alone runs optimized, `cargo test -p cairn-query --test documents_search_perf --release`
  (D-015) — the first optimized run builds the test's dependencies.
- **Pitfalls**: every SQL literal that writes `document_embeddings` must stay
  in these files and use the bare table name — the module gate reads bare
  names after `INSERT INTO` and `DELETE FROM` and skips schema-qualified ones
  (`rust/crates/xtask/src/rust_extract.rs:274`). `tools_search.rs` has 34
  production lines of headroom, so nothing is added there. The tokenizer
  takes nothing from `tools_km` and changes nothing there: `simple_tokenize`,
  `BASE_STOP_WORDS` and their callers stay as they are
  (`rust/crates/cairn-query/src/tools_km/router.rs:146`,
  `rust/crates/cairn-query/src/tools_km/knowledge_search.rs:118`). It uses
  the standard library only — `char::is_alphanumeric`, `str::to_lowercase`
  and `str::eq_ignore_ascii_case` — so
  `rust/crates/cairn-query/Cargo.toml` is not touched. Count a word's
  length in characters, not bytes. Compare a word whose characters are all
  ASCII in place, with `eq_ignore_ascii_case` against the lowercased query
  words — exact, because Unicode lowercasing maps ASCII to ASCII — and
  lowercase into a short string only a word that holds a non-ASCII character;
  the passage pass skips a word of one character, which is never a query word.
  The OKF reader drops only the line feeds that open a body
  (`rust/crates/cairn-query/src/tools_km/concept.rs:262`), so the import
  removes the opening blank lines itself, line by line and before any
  comparison, and the reader's trim then finds nothing to drop. A unit test
  that sets `CAIRN_EMBED_BACKEND` holds `crate::EMBED_ENV_LOCK`
  (`rust/crates/cairn-query/src/lib.rs:27`).

### 5. CLI commands
- **Touches**: `rust/crates/cairn-cli/src/cmds_knowledge.rs`, `rust/crates/cairn-cli/src/cmds_knowledge/args.rs`, `rust/crates/cairn-cli/src/cmds_knowledge/run.rs`, `rust/crates/cairn-cli/src/cmds_knowledge/wiki.rs`, `rust/crates/cairn-cli/src/cmds_knowledge/wiki_documents.rs` (new)
- **Approach**: add `Import`, `Show` and `Remove` variants and the `Search`
  options; add `mod wiki_documents;`; extend `run_wiki`. `wiki_search` keeps
  its page lines, then prints the document part when a document page exists.
  `wiki_status` prints the document line in both success paths, including the
  early return at `rust/crates/cairn-cli/src/cmds_knowledge/wiki.rs:354`; its
  error path is unchanged. `wiki show` and `wiki remove` need no store to
  answer "not found".
- **Verify**: `cargo test -p cairn-cli --test review_knowledge_cli`
- **Pitfalls**: `run_wiki` is an exhaustive match — the crate does not compile
  until every variant has an arm. Variant names must use the `Variant {`
  shape, which the skill gate parses. `cairn wiki search` with no document
  page must print today's `No wiki matching '{query}'.`; only a workspace with
  document pages prints `No wiki page matching '{query}'.`.

### 6. MCP tools
- **Touches**: `rust/crates/cairn-daemon/src/tools.rs`, `rust/crates/cairn-daemon/src/server.rs`, `rust/crates/cairn-daemon/tests/daemon_tools.rs`
- **Approach**: two `text_tool` entries at the end of `catalog_entries`, two
  arms in `dispatch`, one line in `ROUTING_INSTRUCTIONS`
  (`rust/crates/cairn-daemon/src/server.rs:67`), `EXPECTED_TOOLS` to 26 names.
  The store comes from `ctx.read_conn()` (`rust/crates/cairn-daemon/src/tools.rs:97`);
  a missing file is told from an unreadable one by `ctx.db_path.exists()`.
- **Verify**: `cargo test -p cairn-daemon --test daemon_tools`
- **Pitfalls**: the catalog test asserts the exact list in catalog order
  (`rust/crates/cairn-daemon/tests/daemon_tools.rs:44`), so the new names go
  last. `text_tool(` followed by a new line and the quoted name is the shape
  `TOOL_ENTRY` reads (`rust/crates/xtask/src/skill_evals.rs:34`). The
  instructions test accepts only cataloged tool names
  (`rust/crates/cairn-daemon/src/server.rs:446`).

### 7. Dashboard catalog and reading view
- **Touches**: `rust/crates/cairn-cli/src/dashboard/mod.rs`, `rust/crates/cairn-cli/src/dashboard/documents.rs` (new), `rust/crates/cairn-cli/src/dashboard/markdown.rs`, `rust/crates/cairn-cli/src/dashboard/assets.rs`, `rust/crates/cairn-cli/dashboard-assets/templates/wiki.html`, `rust/crates/cairn-cli/dashboard-assets/templates/wiki_results.html`, `rust/crates/cairn-cli/dashboard-assets/templates/wiki_documents.html` (new), `rust/crates/cairn-cli/dashboard-assets/templates/document_page.html` (new), `rust/crates/cairn-cli/dashboard-assets/templates/_filters.html`, `rust/crates/cairn-cli/dashboard-assets/static/app.css`, `rust/crates/cairn-cli/dashboard-assets/static/app.js`, `rust/crates/cairn-cli/tests/dashboard_parity.rs`
- **Approach**:
  - `mod.rs` is at its 1810-line baseline, so every line added there is paid
    for: move `wiki_unreadable` (`rust/crates/cairn-cli/src/dashboard/mod.rs:1359`)
    into `documents.rs`, and add only `mod documents;`, the route and the
    `documents` context key.
  - `catalog_context` lists the pages by title then id, each with its excerpt
    and source, and with a query of at least two characters adds up to ten
    passages. The store opens through `open_selected`
    (`rust/crates/cairn-cli/src/dashboard/mod.rs:213`), whose
    `StoreOpenError::Missing` and `Unreadable` give the two unavailable
    sentences (`rust/crates/cairn-cli/src/dashboard/data.rs:1180`). The
    section is hidden when a repo or state filter narrows the pages and no
    query is entered, and absent in the manifest-error state.
  - The search form keeps its trigger
    (`rust/crates/cairn-cli/dashboard-assets/templates/wiki.html:18`); its
    `hx` dict gains `indicator`, which `form_open` emits as `hx-indicator`
    (`rust/crates/cairn-cli/dashboard-assets/templates/_filters.html:19`). A
    `Searching…` status line inside `#wiki-results`
    (`rust/crates/cairn-cli/dashboard-assets/templates/wiki_results.html:18`)
    shows while the region carries the request class, and a listener next to
    the existing htmx listeners (`rust/crates/cairn-cli/dashboard-assets/static/app.js:1127`)
    sets `aria-busy` on the region for the same interval.
  - `render_document(text, link_map, mark)` is `render_markdown_with_toc`
    with a block collector that records each block's first and last source
    line, an outline entry for every heading level, and one wrapper
    `<div class="doc-passage is-matched" id="passage-N" tabindex="-1">` holding
    a `<p class="doc-passage-label">Matched passage</p>` and every block whose
    line span meets the marked range. `render_markdown_with_toc` keeps its
    signature and its output byte for byte.
  - `document_page` prepares the text before rendering: it drops the heading
    that became the title, adds one `#` to every other heading line (six at
    most) using the heading positions the splitter reports, and rewrites a
    relative link whose target resolves, against the page's `doc_source`
    directory, to the recorded location of another document page — into
    `/documents/` plus that page's id tail, with `#anchor` when the fragment
    names one of its headings. Every other relative link is left for the
    renderer to print as literal text.
  - `document_page.html`: breadcrumb, one `<h1>`, the provenance line, a
    `<nav aria-label="On this page">` holding one `<details>` whose summary
    reads `Contents`, then the article. From 1100 CSS pixels
    (`rust/crates/cairn-cli/dashboard-assets/static/app.css:1567`) the
    stylesheet hides the summary and docks the nav beside the article, and
    `app.js` holds the details open through a `matchMedia` listener; below
    that width the details is collapsed, as it stays at every width without
    scripting. The nav comes first in the document order and sits in the
    second grid column when the layout docks it.
  - Not found answers 404 and unreadable 500 through `not_found_page`
    (`rust/crates/cairn-cli/src/dashboard/mod.rs:301`), with the reason
    passed through `html_escape` (`rust/crates/cairn-cli/src/dashboard/markdown.rs:106`).
- **Verify**: `cargo test -p cairn-cli --test dashboard_parity`
- **Pitfalls**: the template pin counts 37 (`rust/crates/cairn-cli/src/dashboard/assets.rs:68`)
  and becomes 39; the route test lists every GET path
  (`rust/crates/cairn-cli/src/dashboard/mod.rs:1936`). A link target with a
  space, an angle-bracket destination and a reference-style link are not
  inline tokens for the renderer (`rust/crates/cairn-cli/src/dashboard/markdown.rs:58`)
  and stay text. New assets embed automatically
  (`rust/crates/cairn-cli/build.rs:31`). The nav sections stay five
  (`rust/crates/cairn-cli/src/dashboard/shell.rs:9`).

### 8. References, goldens and registries
- **Touches**: `docs/cli-reference.md`, `docs/mcp-tools.md`, `CHANGELOG.md`, `README.md`, `rust/README.md`, `docs/architecture.md`, `docs/modules/modules.json`, `docs/modules/module-map.md`, `docs/flows/coverage.md`, `rust/crates/cairn-cli/templates/agent_integration/skill/references/tools.md`, `rust/crates/cairn-cli/templates/agent_integration/skill/SKILL.md`, `rust/golden/cli/cases.json`
- **Approach**:
  - `modules.json` gains the module `query.documents` (title "Imported
    document pages: split, import, passage search, read", flows `F3` and
    `F4`, `writes` `["document_embeddings"]`, `may_import` `query.km`,
    `query.search`, `query.ingest`, `query.util`, `store.*`); its paths and
    the new CLI and dashboard files join their modules; the `daemon.tools`
    title (`docs/modules/modules.json:848`) says 26 tools. Then
    `cargo xtask module-map` regenerates the map.
  - `docs/cli-reference.md` documents the four commands beside the wiki table
    row at `docs/cli-reference.md:328`; `docs/mcp-tools.md` renames its
    heading (`docs/mcp-tools.md:36`) to 26 tools and lists both;
    `CHANGELOG.md` gains an `Added` entry under `[Unreleased]`
    (`CHANGELOG.md:14`); the skill references name the two tools;
    `docs/architecture.md` names the new table beside the other embedding
    tables (`docs/architecture.md:107`).
  - `cargo xtask cli-golden --record --only "wiki --help"`, then review the
    recorded diff; no other case is re-recorded (D-012).
  - `cargo xtask flow-coverage` regenerates the coverage page once the new
    test files carry their flow tags.
- **Verify**: `make gates && cargo xtask parity --store self && cargo xtask cli-golden`
- **Pitfalls**: `README.md` states the tool count in three places
  (`README.md:22`, `README.md:296`, `README.md:409`) and `rust/README.md:9`
  once. Historical changelog entries keep their "24". A relative link added to
  any document under `docs/` must resolve or `check-doc-links` fails.

## Decisions

### D-001: A document page is an OKF concept of type `Document` under `wiki/documents/`
- **Context**: FR-002 stores each document as one page in the knowledge bundle; the bundle lists by prefix and filters by type in several places.
- **Decision**: the prefix is `wiki/documents/` and the type is `Document`. The page id is the full concept id, `wiki/documents/` plus the slugged path segments, and is what every surface prints and accepts.
- **Consequences**: `cairn status` counts the page as wiki content with no change; `cairn validate` passes it; no type check that starts with `Wiki` can collect it; `cairn knowledge remove` refuses it, so only `cairn wiki remove` deletes it.

### D-002: Passages are derived from the page; only vectors are stored
- **Context**: the session asked where passages are stored and for proof that they never leak and that removing a page removes them.
- **Decision**: no passage rows. `split_passages` derives passages from the stored text on every call; the per-passage rows are vectors in `document_embeddings`, a table no knowledge or memory code reads.
- **Consequences**: nothing can leak — knowledge search scans `knowledge_embeddings` and `knowledge/` concepts, memory search `memory_embeddings` and `memory/`, and neither names the new table. Removing a page deletes its file and its vectors; its passages cease to exist with the file. A changed splitter is a new `SPLIT_VER`, never a silent misattribution.

### D-003: The table of contents lives in the frontmatter, never in the body
- **Context**: FR-002 says the page stores the document "with the table of contents of its headings"; the session asked where it lives and for proof that no surface shows it twice.
- **Decision**: the import writes the table of contents once, as `doc_toc` in the page's frontmatter, and never into the body. `cairn wiki show` and `wiki_read` print that stored list as their one `Contents:` block. The reading view renders its `On this page` landmark once, from the renderer's outline of the same headings, so its anchors match; it drops the heading that became the title, which is shown once as the page title.
- **Consequences**: the wording of FR-002 stands unchanged. No surface shows it twice:
  - `cairn wiki show` prints the stored list once as `Contents:`, then the stored text; a page whose `doc_toc` is empty prints no block.
  - `wiki_read` does the same, for a page answer and for a section answer.
  - The reading view prints one landmark, built from the renderer's outline; the body it renders holds no table of contents, and the title heading is dropped from it because it is the page title.

  On the text surfaces the document's own heading lines still appear in the printed document — that is the document's text, not a second table of contents. A document that carries a hand-written table of contents keeps it as text. The stored list must equal the headings the splitter finds in the body, which is an invariant of the import.

### D-004: The page records an absolute source path and a relative display path
- **Context**: FR-005 needs to recognise a moved file and FR-021 to name a recorded location; ux.md prints `{file}` relative to the imported folder.
- **Decision**: `doc_source` holds the absolute path and is what `now at {path}`, `is already imported from {path}`, `Source: {path}` and `Imported from {path}` print; `doc_rel` holds the relative display path that the outcome lines and the catalog's Source column print.
- **Consequences**: the bundle records a local path; a page found by id alone with the same text records the new location only when the recorded one no longer exists, so two copies of one file do not rewrite each other's location on every import.

### D-005: A changed page loses its vectors before it is rewritten
- **Context**: a vector is tied to a passage index; an interrupted update could leave old vectors beside new text.
- **Decision**: the order is delete the page's vectors, write the page, embed.
- **Consequences**: an interrupted update leaves a page with no vectors — reported as awaiting embedding and repaired by the next import — never a page whose vectors point at the wrong passages. The same order makes `remove_document` safe: vectors first, file second.

### D-006: The keyword ranking counts whole words; fusion keys carry page id and passage order
- **Context**: FR-012 fixes "more of the query's words occur ranks first" and FR-024 fixes reciprocal-rank fusion with ties by page id and passage order.
- **Decision**: a passage's keyword rank is how many of the query's words occur in it, and the fusion key is `{page id}#{index padded to six digits}`; both full rankings are fused before the cut. Which words a query has and when one occurs is D-014 — the document keyword leg has its own tokenizer and matches whole words.
- **Consequences**: the ranking and the fusion do not depend on the tokenizer, so D-014 changed the rule without touching search step 5. The first form of this decision took the query's words from memory recall's `simple_tokenize` and matched by substring; the session ruled otherwise, and D-014 holds the rule.

### D-007: The reading view lives at `/documents/{*page}`
- **Context**: `/wiki/{repo}/{page_id}` serves every two-segment address under `/wiki`.
- **Decision**: the reading view is a top-level route; the catalog and the search results link to it.
- **Consequences**: no generated-page address can be shadowed, whatever a repository is called. The navigation keeps its five sections; the view is reached from the wiki catalog.

### D-008: Document text never runs mermaid, and headings sit one level under the title
- **Context**: generated pages opt in to a client-side mermaid run; a document is untrusted text.
- **Decision**: the document template carries no script block; a mermaid fence in a document renders as a code block. Every heading but the title heading is shifted one level down.
- **Consequences**: NFR-001 holds without relying on the diagram engine's own sandbox; a document's diagram is readable but not drawn.

### D-009: A missing or unreadable store makes document search unavailable on every surface
- **Context**: keyword matching needs no vector, but ux.md fixes an "unavailable" sentence for a missing or unreadable store on the CLI, in MCP and in the catalog.
- **Decision**: when the store cannot be opened read-only, no passage is returned on any surface; the fixed sentence is printed instead.
- **Consequences**: the three surfaces agree, and the awaiting-embedding note a user sees is always exact. Importing again recreates the store and the vectors.

### D-010: The redaction count is the number of replacements of the one regex set
- **Context**: FR-031 and FR-003 count redactions per file and in total; `strip_private_data` returns a string only.
- **Decision**: `strip_private_data_counted` runs the same compiled patterns with a counting replacement; `{r}` is the number of replacements, and the title read from the format is redacted with the text.
- **Consequences**: no second pattern list can exist; what is redacted for documents is exactly what knowledge notes and memories strip, with the same blind spots. The blank lines that open a document, and a markdown file's leading byte-order mark, are not held by the page: the import removes both before a text is stored or compared, so the text a page holds begins at the document's first content line, as ux.md's conventions say. They are the only bytes of a document a page does not store.

### D-011: Beyond the cut, a document with no later section points to the terminal
- **Context**: FR-016 bounds a `wiki_read` answer at 16,000 characters and says where to continue; the cut notice ux.md first carried named sections only.
- **Decision**: when the cut leaves no section that begins after it, the notice ends with `No further section begins after the cut — read the whole page with: cairn wiki show {page id}`.
- **Consequences**: ux.md carries the sentence word for word, as the second cut notice in the copy of the MCP read: `[Cut at 16000 characters. No further section begins after the cut — read the whole page with: cairn wiki show {page id}.]`. `cairn wiki show` prints the whole page (FR-026). A document with no heading at all is one passage region under the empty heading path.

### D-012: Frozen cases change by design in one help only, `wiki --help`, which is re-recorded and reviewed
- **Context**: NFR-010 freezes the replays of a workspace without documents, except the help this contract changes by design; the catalog grows by two tools.
- **Decision**: the help of `cairn wiki` changes — its command list gains `import`, `show` and `remove`, and the `search` line takes the description ux.md fixes — and so does the help of `cairn wiki search`, which gains `--limit`, `--threshold`, `--db` and `--knowledge`. One frozen case holds the first: `wiki --help` (`rust/golden/cli/cases.json:1019`), re-recorded with `cargo xtask cli-golden --record --only "wiki --help"` and the recorded diff reviewed. `wiki search --help` is not a frozen case, because `help_commands` freezes one help case per top-level command (`rust/crates/xtask/src/cli_golden.rs:1024`). No other case changes.
- **Consequences**: the tool count becomes 26 in `docs/mcp-tools.md`, both READMEs and the `daemon.tools` title. The six frozen `metrics` cases keep their bytes and are not re-recorded: `cairn metrics` lists the tools never called only under `--unused` (`rust/crates/cairn-cli/src/cmds_lifecycle/metrics.rs:85`), which none of them passes. `cairn metrics --unused` itself, which is not frozen, names the two new tools among those never called. This decision's first form counted the `metrics` cases as a second changing group.

### D-013: Every entry of an imported folder gets a line, and a symlinked PATH is skipped
- **Context**: FR-003 prints one line per file looked at and FR-030 lists an unsupported type among the skip reasons.
- **Decision**: the import reports every non-hidden entry: a document is created, updated or left unchanged; any other file, and every symlink, is `skipped` with its reason. Hidden entries are not looked at and are not reported.
- **Consequences**: a folder of documents with images reports the images as skipped and still exits 0.

### D-014: The document keyword leg has its own Unicode tokenizer and matches whole words
- **Context**: D-006 first took the query's words from memory recall's tokenizer, `simple_tokenize` (`rust/crates/cairn-query/src/tools_km/util.rs:204`). It splits on every character that is not ASCII-alphanumeric, keeps a word only when it is three characters or more and not in `BASE_STOP_WORDS`, and memory recall then matches by substring (`rust/crates/cairn-query/src/tools_km/memory_search.rs:131`). FR-012 ranks a passage by how many of the query's words occur in it and is the whole answer when no embedding backend is available, so under that rule a two-letter term such as "AI", "ML" or "S3" and any word holding a non-ASCII letter could not be found at all, and a substring rule let a two-letter word match inside a longer one. The session ruled otherwise.
- **Decision**: the document keyword leg has its own tokenizer, `rust/crates/cairn-query/src/tools_documents/keywords.rs` (new). D-006 points here.
  - A word is a maximal run of alphanumeric characters in the Unicode sense (`char::is_alphanumeric`); words are compared after Unicode lowercasing (`str::to_lowercase`).
  - `query_words(query)` keeps every word of the query that is two characters or more, lowercased, each distinct word once. The repository's base stop-word list, `BASE_STOP_WORDS`, is not applied.
  - A query word occurs in a passage when it equals a whole word of that passage's heading path or of its text. Matching is never by substring.
  - Memory recall keeps `simple_tokenize`, `BASE_STOP_WORDS` and its behavior; nothing outside the document keyword leg changes.
  - No new dependency: the standard library's character classification and lowercasing suffice. `hash_vec` already reads a text this way (`rust/crates/cairn-query/src/tools_search.rs:557`).
- **Consequences**:
  - "AI", "ML", "S3" and a word with an accented letter are keywords, and a query word no longer matches inside a longer word: `cat` does not occur in a passage holding only `concatenate`.
  - A query left without a word of two characters or more — a single letter, or punctuation alone — has an empty keyword ranking: its answer is the meaning ranking alone, or no match when no backend answers.
  - Every word of a question now counts, "what" and "the" included. A passage sharing only such a word with the query is a keyword match: it ranks below the passages holding more of the query's words, and in the fusion it stands against a passage found by meaning alone on reciprocal rank and, at an equal rank, on page id (D-006). A query made of its content words ranks best.
  - Cost per query: the query is tokenized once; each passage is read once more and each of its characters classified once. The work is one pass over the document text, whatever the number of query words — the substring rule scanned the text once per word — so at 10,000 passages of at most 2,048 characters it is at most about 20.5 million characters. The pass reads no store row, stores nothing and allocates nothing per passage: a word whose characters are all ASCII is compared in place, and only a word holding a non-ASCII character is lowercased into a short string.
  - NFR-005 still holds. The pass runs inside `search_passages`, before the fusion, so the 200 ms bound covers it and its timing check measures it together with the vector scan; the meaning pass, the streaming and the fusion are unchanged.
  - Nothing is stored for the keyword leg, so the tokenizer changes no page, row or vector and leaves `SPLIT_VER` alone.
  - There is no Unicode normalization and no word segmentation, since both would take a dependency: a word written with a combining accent ends at the mark, and a script that sets no spaces gives one word per run. Such text is found by an equal run or by meaning.

### D-015: The 200 ms bound is asserted in the optimized profile only
- **Context**: NFR-005 fixes a 200 ms bound on ranking 10,000 passage vectors. The repository's test command is `cargo test --workspace`, and CI runs it the same way (`.github/workflows/rust.yml:63` and `:86`), so the test profile there is unoptimized. The suite's existing time assertions are loose guards against hangs, measured in seconds; none is a tight budget. A 200 ms assertion inside the unoptimized run would be the first tight budget in the suite, and it would fail on a slow or loaded runner for reasons that have nothing to do with the design. The bound is a property of the build users run, so it is measured there.
- **Decision**: one integration test, `rust/crates/cairn-query/tests/documents_search_perf.rs` (new), builds a store of 10,000 passage vectors and runs the same query five times. It asserts the 200 ms budget — best of the five runs, without the embedding backend's answering time — only when its own test binary was built optimized, which the standard library's `debug_assertions` cfg reads: `cfg!(debug_assertions)` is true in the unoptimized test profile and false in the optimized one. In the unoptimized profile the same test runs the same query over the same store, asserts that the ranking is complete and correctly ordered, and asserts nothing about time. So `cargo test --workspace` and CI carry no tight timing assertion, and the proof of NFR-005 is the test's optimized-profile run; its proof command belongs to the test contract.
- **Consequences**: the optimized run measures the keyword pass (D-014), the vector scan, the streaming and the fusion together, as the quality table's NFR-005 row says. Every ordinary workspace and CI run still proves the ranking's correctness — complete and correctly ordered — with no timing assertion a loaded runner could flake. The optimized run is not one of the gates, so the timing proof is run deliberately, not on every push.
