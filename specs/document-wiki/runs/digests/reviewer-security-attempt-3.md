tools: Read, Grep, Glob, RespondToCoordinator
digest: lens security · BLOCK 0 · WARN 1 · NIT 0
F-security-01 · WARN · rust/crates/cairn-cli/src/cmds_knowledge/wiki_documents.rs:179 · SEC-01 · Imported document text reaches the terminal with its control sequences intact, because redaction strips only credential shapes and `normalize_text` only opening blanks, so a document can drive terminal cursor, colour, title and clipboard (OSC 52) sequences when the user runs `cairn wiki show` or reads a `cairn wiki search` excerpt — the one presentation surface of the untrusted-document boundary with no neutralization.

## Evidence

### F-security-01

Reachable path: entry → transformation → sink.

1. Entry — a markdown file's bytes become the page text verbatim; any UTF-8 control character passes the only input checks (`rust/crates/cairn-query/src/tools_documents/import.rs:357-361`):
```rust
    if suffix == ".md" {
        match String::from_utf8(bytes) {
            Ok(text) => raw = text,
            Err(_) => return skip_outcome(outcome, "not valid UTF-8", report),
        }
```
2. Transformation — the two passes the text goes through before storage touch neither escape sequences nor other C0/C1 controls. `normalize_text` drops only a BOM and opening blank lines (`rust/crates/cairn-query/src/tools_documents/import.rs:606-618`):
```rust
fn normalize_text(text: &str) -> String {
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    ...
        if !started && line.trim().is_empty() {
            continue;
        }
```
and the default redaction replaces only private blocks and credential-shaped strings (`rust/crates/cairn-query/src/tools_km/util.rs:246-264` — the `private_tag`, `uri_cred` and `secrets` pattern set); ESC, CSI and OSC sequences match none of it, so the page body holds them as stored (`read.rs:87` `text: concept.body`).
3. Sink — `cairn wiki show` prints the stored text unfiltered (`rust/crates/cairn-cli/src/cmds_knowledge/wiki_documents.rs:178-182`):
```rust
    if page.text.ends_with('\n') {
        print!("{}", page.text);
    } else {
        println!("{}", page.text);
    }
```
and the `cairn wiki search` excerpt line prints the passage's first 200 characters raw (`rust/crates/cairn-cli/src/cmds_knowledge/wiki_documents.rs:259` `println!("      {}", excerpt(&hit.text));`), where `excerpt` replaces only `\n` and `\r` (`rust/crates/cairn-query/src/tools_documents.rs:24` `let flat = text.replace(['\n', '\r'], " ");`). The terminal, not the program, interprets what is printed.

For contrast, the other surfaces of the same text are neutralized: the reading view renders through the escape-first renderer with an allowlisted link set (`rust/crates/cairn-cli/src/dashboard/markdown.rs:529-530` `let line = html_escape(raw, false);`, `:83-94` the http/https/site-path/fragment/doc-link branch), the templates auto-escape (`rust/crates/cairn-cli/dashboard-assets/templates/document_page.html:34` carries the single `| safe` on renderer output), and the MCP answer is tool-result data — a risk the contract's threat table explicitly accepts. The contract names the reading view in NFR-001 ("The system shall treat every imported document as untrusted content") but fixes no guard for the terminal surfaces `cairn wiki show`/`search`, which ux.md pins to print the stored text, so this is a real exposure rather than a violated NFR — hence WARN, not BLOCK.