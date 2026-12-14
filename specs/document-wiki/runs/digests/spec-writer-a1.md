tools: AskUserQuestion, Bash, Edit, Read, Skill, TodoWrite, LocalToolSearch, DeferredToolCall, WebFetch, WebSearch, Write, mcp__web_reader__webReader, RespondToCoordinator
digest: tier full · FRs 32 · tasks 0 · TCs 0 · surfaces ui, cli, api, data · risk medium · ungrounded none

- Repair: redaction by default with `--no-redact` (Q12 and the two new constraint bullets); every existing id kept, none renumbered.
- spec.md added FR-031 (redact before store or embed, count per file and in total) and FR-032 (the flag, the page's record, where an as-written page is marked), both in the Import group with grounding from my own reads.
- spec.md reworded the comparison in FR-005, FR-006 and FR-021: the file's text under the import's own setting; a differing setting with identical text leaves the page unchanged with its record, with different text it updates the page (or is a conflict from another location).
- spec.md also changed: What; Terms (Redacted, Redaction marker, As written, Redaction setting); FR-003, FR-004, FR-016, FR-017, FR-020, FR-026; NFR-004; Scope In and Out; the credentials risk row; the new example-key risk row.
- ux.md changed: conventions; the flows first import, preview, import again (new step 4), show, MCP read, reading view, status; the import, show, status, wiki_read and reading-view surfaces; four States cells; accessibility; copy (flag help, outcome-line items, redaction closing line, the mark line, status line, provenance line).
- Choices inside the ruling for the session to check: the redaction count appears in the import report alone; search results and the catalog list carry no mark; an unchanged line carries neither.
- The private tag is named in words and its pattern cited by line number only, because check.py reads an angle-bracketed word as a template placeholder.
- Validator: only the expected tech.md, tasks.md and tests.md FAILs remain; 119 cited snippets re-verified against the baseline d424ec0e.
