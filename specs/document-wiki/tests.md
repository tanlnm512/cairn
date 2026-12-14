# Tests: document-wiki

**Spec**: [spec.md](spec.md)
<!-- Black-box contract authored from spec.md and ux.md alone, blind to
     tech.md and tasks.md. Every automated Proof runs, from the repo
     root, one named integration test or one existing gate; the filter is
     exact, so each test must exist under exactly the name its Proof
     gives (a filter that matches no test exits 0 and proves nothing).
     New test files, each with its flow tag on the first line:
     cairn-cli holds wiki_documents_import, wiki_documents_pages,
     wiki_documents_reimport, wiki_documents_search,
     wiki_documents_dashboard and wiki_documents_compat; cairn-daemon
     holds wiki_documents_mcp; cairn-query holds wiki_documents_ranking.
     The CLI harness pins the hash embedding backend; a proof that runs
     in-process pins it on its own command line. Where a case needs
     controlled vectors or a recording backend, the test starts a
     loopback stand-in for the embedding server as the build tests do:
     never a live server, a real home directory or the network. -->

## Test cases

### TC-001 — A folder is imported through its subfolders in any letter case of the extension
- **Proves**: FR-001
- **Given** a folder holding a markdown note at its top, a second note two subfolders below, a PDF and a Word document whose file extensions are written in upper and mixed case, and two files of other types **When** the user runs `cairn wiki import` on the folder **Then** every markdown, PDF and Word document becomes one document page — the status report counts four — and each file of another type is skipped as an unsupported file type naming its extension
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_import -- --exact import_walks_subfolders_in_any_extension_case`

### TC-002 — Hidden entries and symbolic links are skipped; a single file is accepted
- **Proves**: FR-001
- **Given** a folder holding a hidden note, a hidden subfolder with a note in it and, where the operating system lets one be made, a symbolic link to a document outside the folder, and beside the folder a single note **When** the user imports the folder and then the single note on its own **Then** no page is made for a hidden entry or for the link — the link is reported skipped as not followed — and the single note on its own becomes one document page
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_import -- --exact import_skips_hidden_entries_and_symbolic_links_and_accepts_one_file`

### TC-003 — Three hundred documents across nested subfolders are imported whole
- **Proves**: FR-001
- **Given** a folder holding three hundred notes spread over nested subfolders **When** the user runs `cairn wiki import` on the folder **Then** every note becomes one document page — the closing line counts 300 created and the status report counts 300 document pages — and the import exits 0
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_import -- --exact import_imports_three_hundred_documents_whole`

### TC-004 — The store and bundle overrides are honoured by every document command
- **Proves**: FR-001
- **Given** a store and a knowledge bundle at locations the user names, other than the workspace's own **When** the user imports a folder, then searches, shows and removes a page, each time naming those locations with `--db` and `--knowledge` **Then** the page is written to and read from the named locations alone: the search finds it, showing it prints it, removing it deletes it, and the workspace's own store and bundle hold no document page
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_import -- --exact import_honours_the_store_and_bundle_overrides`

### TC-005 — Each document becomes one page holding its whole text, with no indexed code
- **Proves**: FR-002
- **Given** a workspace that was never indexed and holds no store yet, and a folder of three documents: a note with headings, a PDF and a Word document **When** the user runs `cairn wiki import` on the folder **Then** the import creates the store it needs and exits 0; each document becomes exactly one document page in the workspace's knowledge bundle, three in the status report; and showing the Word document's page prints its title, the table of contents of its headings and the whole document as markdown
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_import -- --exact import_creates_one_page_per_document_without_indexed_code`

### TC-006 — The report gives one line per file and the five counts
- **Proves**: FR-003
- **Given** a folder imported once with two documents, then one document edited, a new document added and a file of an unsupported type added **When** the user imports the folder again **Then** one line per file prints in path order, each opening with its outcome word and naming the file and its page id or the reason it was skipped, and the closing line gives the five counts: 1 created, 1 updated, 1 unchanged, 1 skipped, 0 failed
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_reimport -- --exact import_reports_each_file_and_the_five_counts`

### TC-007 — The report counts redactions per file and in total
- **Proves**: FR-003
- **Given** two notes, one holding one private block and two credential-shaped strings and the other nothing to redact **When** the user imports them, and then imports the second alone **Then** the first import ends the first note's line with `3 redacted`, leaves the second's without a count, and prints after the count line a redaction line stating that 3 private blocks and credential-shaped strings were redacted in 1 document; the second import prints no redaction line
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_import -- --exact import_reports_redactions_per_file_and_in_total`

### TC-008 — A dry run previews the import and writes nothing
- **Proves**: FR-004
- **Given** a workspace that holds no store yet and a folder of new documents, one holding a private block **When** the user runs the import with `--dry-run` **Then** the command exits 0 and prints the same lines worded as what would happen — each document `would create` with its page id and the redactions it would get, a would-redact line, and a closing line saying nothing was written — and afterwards the workspace still holds no store: no page can be shown, searched or counted
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_reimport -- --exact dry_run_previews_without_writing_a_store`

### TC-009 — A dry run previews update, unchanged and skip against an earlier import
- **Proves**: FR-004
- **Given** a folder imported once, then one document edited, one left as it is and a file that cannot be converted added, and a second folder holding only files that cannot be imported **When** the user runs the import with `--dry-run` on each folder **Then** the first prints `would update`, `would leave unchanged` and `would skip` with the reason and changes nothing — the edited document's page still holds the old text and no page is added — and the second exits 1 with the error that no document could be imported
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_reimport -- --exact dry_run_previews_update_unchanged_and_skip`

### TC-010 — A dry run follows the as-written setting of its own command line
- **Proves**: FR-004
- **Given** a folder of new documents holding private blocks and credential-shaped strings **When** the user runs the import with `--dry-run --no-redact` **Then** each line reads `as written`, nothing is counted as a redaction, no would-redact line prints, and nothing is written
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_reimport -- --exact dry_run_follows_the_as_written_setting`

### TC-011 — An unchanged document is left as it is
- **Proves**: FR-005
- **Given** a folder of documents, several holding private blocks and credential-shaped strings, imported once, and a second such folder imported once as written **When** the user imports each folder again under the same setting without touching a file **Then** each document is reported `unchanged` with the same page id and no other detail, and no page is rewritten: its title, text and passages read as before and its modification time has not moved
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_reimport -- --exact import_again_leaves_an_unchanged_document_as_it_is`

### TC-012 — An unchanged page keeps its record under another setting
- **Proves**: FR-005
- **Given** a document with nothing to redact imported once redacted, and a second such document imported once as written **When** the user imports the first again with `--no-redact` and the second again without it **Then** both are reported `unchanged` and each page keeps its record: the first still prints no as-written line, the second still prints one, and the status report counts one page imported as written
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_reimport -- --exact import_again_keeps_an_unchanged_page_record_under_another_setting`

### TC-013 — A moved folder is recognised and its new location recorded
- **Proves**: FR-005
- **Given** a folder of documents imported once and then moved whole to another location **When** the user imports it at the new location **Then** each document is recognised as the same document — reported `unchanged` with its page id and `now at` the new location — no second page is made, and showing a page names the new location as its source
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_reimport -- --exact import_again_recognises_a_moved_folder`

### TC-014 — A changed document is updated in place
- **Proves**: FR-006
- **Given** a document imported once **When** the user changes its first heading, adds a section and removes another, then imports it again **Then** the document is reported `updated` under the same page id with the new title, text, table of contents and passages; a search returns the new passages and none of the removed text; and no second page exists
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_reimport -- --exact import_again_updates_a_changed_document_in_place`

### TC-015 — A changed page takes the text and record of the new setting
- **Proves**: FR-006
- **Given** a document holding a private block imported once redacted, and a second such document imported once as written **When** the user imports the first again with `--no-redact` and the second again without it **Then** both are reported `updated` under their page ids: the first now holds the text as written, its line saying `as written` and its page printing the as-written line; the second now holds redacted text, its line ending with a redaction count and its page printing no as-written line
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_reimport -- --exact import_again_gives_a_changed_page_the_text_and_record_of_the_new_setting`

### TC-016 — Removing a page deletes it and its passage vectors alone
- **Proves**: FR-007
- **Given** three imported documents, each with its own passages **When** the user runs `cairn wiki remove` on the page of the middle one **Then** the command confirms on one line that the page and its passages were removed; the page can no longer be shown or found by a search, and the store holds no vector of any of its passages — the status report's passage count drops by exactly that number and its document page count by one; the other two pages, their passages and their vectors are untouched
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_pages -- --exact remove_deletes_a_page_and_its_passage_vectors_alone`

### TC-017 — Removing an unknown page deletes nothing
- **Proves**: FR-007
- **Given** imported documents **When** the user runs `cairn wiki remove` on a page id that no document page has **Then** the command exits 1, says on stderr that no document page has that id, and every page, passage and vector is still in place
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_pages -- --exact remove_an_unknown_id_deletes_nothing`

### TC-018 — A file gone from the folder leaves its page untouched
- **Proves**: FR-021
- **Given** a folder imported once, then two of its documents deleted from the folder **When** the user imports the folder again **Then** the two pages are untouched — they still show and are still found by a search, and the status report still counts them — and no outcome other than created, updated, unchanged, skipped or failed is reported
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_reimport -- --exact import_never_deletes_the_page_of_a_file_that_is_gone`

### TC-019 — A file colliding with a page from another location is skipped
- **Proves**: FR-021
- **Given** a folder imported at one location, then moved whole to another with one of its documents edited on the way **When** the user imports it at the new location **Then** the edited document is skipped with a reason that names its page id, the location recorded for that page and the command to remove the page first; that page keeps its old text, the unedited documents are reported `unchanged`, and the import exits 0; once the user removes that page and imports again, the document is created from the new location
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_reimport -- --exact import_skips_a_file_colliding_with_a_page_from_another_location`

### TC-020 — Under another setting a file is skipped only where the text differs
- **Proves**: FR-021
- **Given** a folder of documents with nothing to redact, imported once at one location and then moved whole to another **When** the user imports it at the new location with `--no-redact` **Then** no file is skipped: the texts being identical under both settings, each document is recognised as the same one and reported `unchanged` with its new location
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_reimport -- --exact import_under_another_setting_skips_only_where_the_text_differs`

### TC-021 — A page id derives from the file's path under the folder and stays stable
- **Proves**: FR-022
- **Given** a folder holding at its top a note named with capitals and spaces, and inside a subfolder named the same way a second note so named **When** the user imports the folder, imports the first note again on its own, and imports the folder once more **Then** the first page's id ends with the note's name in lowercase id-safe form and the second's with the subfolder's name and then the note's, both likewise; the note imported on its own gets the same id as through its folder; and every import prints the same ids
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_import -- --exact import_derives_stable_page_ids_from_the_path_under_the_folder`

### TC-022 — Empty and reserved id segments get a stable suffix so every page is listed
- **Proves**: FR-022
- **Given** a folder holding documents named index and log, and one inside a folder whose name holds no character an id can take **When** the user imports the folder twice **Then** each of those pages carries a distinguishing suffix on the segment that would be empty or reserved, the suffix is the same on the second import, and every page stays listed: the status report counts them all, and each page can be shown and found by a search
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_import -- --exact import_suffixes_empty_and_reserved_id_segments_so_every_page_is_listed`

### TC-023 — The title falls back from the first heading to the format's own title to the file name
- **Proves**: FR-022
- **Given** four documents: a note opening with a heading, a note with no heading, a Word document with no heading whose file properties record a title, and a PDF with no heading and no recorded title **When** the user imports them **Then** the pages are titled by that order of preference: with the first heading's text, with the file name without its extension, with the recorded title, and with the file name without its extension
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_import -- --exact import_titles_from_first_heading_then_format_title_then_file_name`

### TC-024 — Exit code 0 with skips, 1 when nothing is imported or the store cannot be written
- **Proves**: FR-023
- **Given** a folder holding one note and two files that cannot be imported, a folder holding only files that cannot be imported, an empty folder, a path that does not exist, and a store location that cannot be written because a regular file sits where a folder is needed **When** the user runs the import on each **Then** the first exits 0 with the note created and the other two files skipped; the folder of unimportable files exits 1 with the error that no document could be imported from the path, its skip lines still printed; the empty folder exits 1 with the same error; the missing path exits 1 with the error that the path does not exist; and the unwritable store exits 1 with the error that the store cannot be written, naming the reason
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_import -- --exact import_exits_zero_with_skips_and_one_when_nothing_is_imported`

### TC-025 — A usage error exits 2
- **Proves**: FR-023
- **Given** imported documents **When** the user runs the import with no path and with an unknown option, the search with a limit below 1 and with a threshold outside 0.0 to 1.0, and show or remove with no page id **Then** each prints its usage line and an error on stderr, exits 2, and writes nothing
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_import -- --exact import_usage_errors_exit_two`

### TC-026 — Files that are not valid UTF-8, of an unsupported type or without text are skipped
- **Proves**: FR-030
- **Given** a folder holding a markdown file that is not valid UTF-8, a file of an unsupported type, a PDF that holds no text, an empty note and one good note **When** the user imports the folder **Then** the first four are skipped, each with its reason — not valid UTF-8; unsupported file type naming the extension; no extractable text; no extractable text — the good note becomes a page, and the import exits 0
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_import -- --exact import_skips_invalid_utf8_unsupported_types_and_textless_documents`

### TC-027 — Files that cannot be converted are skipped with the converter's reason
- **Proves**: FR-030
- **Given** a folder holding a PDF and a Word document that are both damaged, beside a good note **When** the user imports the folder **Then** both are skipped with a reason that says they cannot be converted and gives the converter's detail, the note becomes a page, and the import exits 0
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_import -- --exact import_skips_documents_that_cannot_be_converted`

### TC-028 — A file over 10 MiB is refused; one of exactly 10 MiB is imported
- **Proves**: FR-030
- **Given** a folder holding a note of exactly 10 MiB and a second note one byte larger **When** the user imports the folder **Then** the first is imported like any note and the second is skipped with the reason that the file is larger than 10 MiB, naming its size in bytes
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_import -- --exact import_refuses_files_over_ten_mib_and_imports_exactly_ten`

### TC-029 — A symbolic link and an unreadable file are skipped with their reasons
- **Proves**: FR-030
- **Given** a folder holding a good note, a symbolic link to a document outside the folder and, where file permissions are enforced, a document the user has no permission to read **When** the user imports the folder **Then** the link is skipped as a symbolic link that is not followed and the unreadable document as one that cannot be read, each with its reason; the good note becomes a page; and the import exits 0
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_import -- --exact import_skips_a_symbolic_link_and_an_unreadable_file_with_their_reasons`

### TC-030 — A document is redacted before anything of it is stored or embedded
- **Proves**: FR-031
- **Given** a note holding a private block, a private block that is never closed, a key given as a value, a database address with a user name and password, a bearer value, a private key block, a token in the shape of a known provider, and a heading whose text holds a credential-shaped string **When** the user imports it **Then** the page's title, text, table of contents and passages all come from the redacted text: showing the page and listing its contents print the markers `[REDACTED]` and `[REDACTED_SECRET]` and none of the original strings, and a search for a fragment of any of them returns nothing
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_pages -- --exact import_redacts_before_storing_title_text_contents_and_passages`

### TC-031 — A title read from the format's own properties is redacted
- **Proves**: FR-031
- **Given** a Word document with no heading whose recorded title holds a credential-shaped string **When** the user imports it **Then** the page's title carries the secret's marker in place of the string — showing the page prints the marker and not the string — and a search for a fragment of the string returns nothing
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_pages -- --exact import_redacts_a_title_read_from_the_format_properties`

### TC-032 — `--no-redact` imports a document as written and records it
- **Proves**: FR-032
- **Given** a note holding a private block and a credential-shaped string **When** the user imports it with `--no-redact` **Then** the page holds the document exactly as written — showing it prints the original text and, in a line of its own after the source line, that it was imported as written — the outcome line carries `as written` after the page id, nothing is counted as a redaction, and the status report counts one page imported as written
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_pages -- --exact import_as_written_holds_the_text_and_records_it`

### TC-033 — A page imported as written is treated like any other by a later import
- **Proves**: FR-032
- **Given** a note holding a private block imported once as written **When** the user imports it again without the flag **Then** the document is reported `updated` with a redaction count, the page now holds redacted text with the marker in place of the block, showing it prints no as-written line, and the status report counts no page imported as written
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_reimport -- --exact import_as_written_page_is_redacted_by_a_later_plain_import`

### TC-034 — A search result carries no as-written mark and no redaction count
- **Proves**: FR-032
- **Given** documents imported as written that hold private blocks, and documents imported with redactions **When** the user searches for their passages **Then** each result names the title, heading path, page id and excerpt alone: none says that its page was imported as written, and a redaction count appears nowhere but the import report
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_search -- --exact search_results_carry_no_as_written_mark_or_redaction_count`

### TC-035 — MCP `wiki_read` marks a page imported as written, with and without a section
- **Proves**: FR-032
- **Given** a note holding a private block imported with `--no-redact`, and a second note imported without it **When** an agent calls `wiki_read` for each page and for one section of each **Then** both answers for the first note add one line after the source line saying the page was imported as written and that private blocks and credential-shaped strings are not redacted, and neither answer for the second carries such a line
- **Proof**: `CAIRN_EMBED_BACKEND=hash cargo test -p cairn-daemon --test wiki_documents_mcp -- --exact wiki_read_marks_a_page_imported_as_written_with_and_without_a_section`

### TC-036 — The reading view marks a page imported as written; the catalog list does not
- **Proves**: FR-032
- **Given** a note holding a private block imported with `--no-redact`, and a note imported with redactions **When** the user opens the reading view of the first and the catalog's document list **Then** the reading view's provenance line ends with "Imported as written (--no-redact): not redacted", while the catalog's entries for both notes carry no such mark and no redaction count
- **Proof**: `CAIRN_EMBED_BACKEND=hash cargo test -p cairn-cli --test wiki_documents_dashboard -- --exact reading_view_marks_a_page_imported_as_written_and_the_catalog_does_not`

### TC-037 — Passages are split at headings only
- **Proves**: FR-008
- **Given** a note, imported while no embedding backend was available, that opens with a line of text, goes on to a title heading with a line of text under it, then a section with text, a section heading with no text beneath it, a second section whose text holds a fenced code block with a hash-prefixed line in it, and under that a sub-section with text — every text carrying the same marker word **When** the user searches for the marker word **Then** five passages come back and no more: the opening line and the line under the title, both at the start of the document; the first section's text; the second section's text with its fenced block; and the sub-section's text — the empty heading and the hash-prefixed line inside the fenced block head no passage
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_import -- --exact import_splits_passages_at_headings_only`

### TC-038 — A long passage is cut into consecutive passages without loss or repetition
- **Proves**: FR-008
- **Given** a note with three sections: the first a single paragraph of 4,500 characters carrying a distinct marker at its start, its middle and its end; the second exactly 2,048 characters of text; the third 2,049 **When** the user imports the note **Then** the first section becomes three consecutive passages, the fewest that keep each within 2,048 characters, and the third two, all under their own headings, while the second stays one passage; a search finds each marker under the first section's heading and the middle marker in exactly one passage, so no text is lost or repeated
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_import -- --exact import_cuts_a_long_passage_into_consecutive_passages`

### TC-039 — Only the first 2,000 passages of a document are kept
- **Proves**: FR-008
- **Given** two notes made of a title heading and short numbered sections, each section carrying its own marker word: one with exactly 2,000 sections and one with 2,050 **When** the user imports them **Then** the first is indexed whole, its line reporting 2,000 passages embedded and nothing left out; the second keeps its first 2,000 passages, its line reporting 50 not indexed and 2,000 embedded; and a search finds a section among the first 2,000 but none after them
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_import -- --exact import_keeps_the_first_two_thousand_passages_and_reports_the_rest`

### TC-040 — Every passage is embedded and its vector stored with it
- **Proves**: FR-009
- **Given** an embedding backend is available and a note with four passages, each holding a word no other passage holds **When** the user imports it **Then** the report counts 4 passages and 4 embedded, the closing line reports 4 passages embedded, the status report shows none awaiting embedding, and a search for each passage's word returns that passage by meaning under its own heading path
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_import -- --exact import_embeds_every_passage_with_its_vector`

### TC-041 — Without an embedding backend the import completes and says so
- **Proves**: FR-010
- **Given** no embedding backend is available and a folder of two notes with five passages between them **When** the user imports it **Then** the import completes with exit code 0 and both pages are stored with their passages; a warning on stderr says that no embedding backend is available and that passages are stored without embeddings; the closing line says 0 passages embedded and 5 awaiting embedding; the pages can be shown; and a search still finds their passages by keyword
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_import -- --exact import_without_a_backend_stores_passages_unembedded_and_says_so`

### TC-042 — Importing again embeds passages that lack vectors
- **Proves**: FR-025
- **Given** documents imported while no embedding backend was available **When** an embedding backend is available and the user imports the same folder again **Then** each document is reported `unchanged` with a detail saying how many of its passages are now embedded, the closing line reports them embedded with none awaiting, and the status report's awaiting count reads zero
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_reimport -- --exact import_again_embeds_passages_that_lack_vectors`

### TC-043 — Importing again embeds passages left awaiting by a new model
- **Proves**: FR-025
- **Given** documents embedded under one embedding model through a stand-in for the configured backend **When** the configured model changes and the user searches, then imports the documents again under the new model **Then** the search answers with keyword matches and says that every passage awaits embedding; the import reports the documents `unchanged` with their passages embedded; and nothing awaits embedding afterwards
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_reimport -- --exact import_again_embeds_passages_left_awaiting_by_a_new_model`

### TC-044 — A passage matches by meaning though it shares no word with the query
- **Proves**: FR-011
- **Given** an embedding service standing in for the configured backend, which gives the query `heating noise` a vector next to the one it gives a passage that reads only of a radiator hissing at night, and a vector far from both to every other passage **When** the user runs `cairn wiki search "heating noise"` **Then** that passage is returned, labelled a match by meaning, with its title, heading path, page id and excerpt, though no word of the query occurs in it; and with `--threshold` set above their similarity it is not returned
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_search -- --exact search_finds_a_passage_by_meaning_with_no_shared_word`

### TC-045 — Keyword matches rank by the query's words in heading or text
- **Proves**: FR-012
- **Given** documents imported while no embedding backend was available, with four passages laid out in this order in one document: one holding both words of a query, one holding a query word in its heading alone, one holding a query word in its text alone, and one holding neither word **When** the user searches for the two words **Then** the three matching passages come back labelled keyword matches, best first in that order — both words, the heading word, the text word — and the passage holding neither word is not returned
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_search -- --exact search_ranks_keyword_matches_by_query_words_in_heading_or_text`

### TC-046 — Passages awaiting embedding give keyword matches and say so
- **Proves**: FR-012
- **Given** documents with five passages between them, imported while no embedding backend was available **When** an embedding backend is available and the user searches for words their passages hold **Then** the passages come back as keyword matches and a line after them says that 5 of 5 passages are not embedded and match by keyword only, naming the command to run
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_search -- --exact search_says_when_passages_await_embedding`

### TC-047 — An unavailable backend gives keyword matches and says so
- **Proves**: FR-012
- **Given** imported documents and an embedding server address that nothing listens on **When** the user searches for words their passages hold **Then** the search exits 0, returns the passages as keyword matches and prints after them that the embedding backend is unavailable and these are keyword matches only
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_search -- --exact search_says_when_the_backend_is_unavailable`

### TC-048 — A store that cannot be read is named and the rest is still answered
- **Proves**: FR-012
- **Given** a workspace whose knowledge bundle holds generated pages and whose store database is missing, and the same bundle beside a store database that cannot be read **When** the user runs `cairn wiki search` on each for a query that matches a generated page **Then** the generated-page matches print as before; a line after them says that document search is unavailable and why — that the workspace has no store database yet, or that the store database could not be read, with the reason; and each command still exits 0
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_search -- --exact search_says_when_the_store_is_missing_or_unreadable_and_still_prints_pages`

### TC-049 — In the dashboard, keyword-only matches and an unavailable store are named
- **Proves**: FR-012
- **Given** a workspace with generated pages and imported documents: passages imported while no embedding backend was available, documents whose embedding server address nothing listens on, and a store database that cannot be read **When** the user searches the wiki catalog for words the passages hold in each case **Then** the generated pages that match still show; the passages come back as keyword matches with a line saying why — how many of the passages are not embedded, or that the embedding backend is unavailable; and with the store unreadable the results say that document search is unavailable and why
- **Proof**: `CAIRN_EMBED_BACKEND=hash cargo test -p cairn-cli --test wiki_documents_dashboard -- --exact catalog_search_says_why_matches_are_keyword_only_or_the_store_is_unavailable`

### TC-050 — Meaning and keyword rankings are fused into one list
- **Proves**: FR-024
- **Given** an embedding stand-in for the configured backend and three passages holding a query's words between them: one first by meaning and second by keyword, one first by keyword and beyond the threshold by meaning, and one second by meaning holding no query word **When** the user searches for the query **Then** one list comes back best first with all three: the passage placed by both rankings first, then the one first by keyword alone, then the one second by meaning alone
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_search -- --exact search_fuses_meaning_and_keyword_rankings`

### TC-051 — Ties break by page id and passage order, the same on every run
- **Proves**: FR-024
- **Given** two imported documents whose passages hold the same word in passages of identical text, two of those passages in the page whose id sorts first **When** the user runs the same search three times **Then** every run lists the passages in one order: the two of the page with the smaller id first, in document order, then the one of the other page
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_search -- --exact search_breaks_ties_by_page_id_and_passage_order`

### TC-052 — A result never names a page that no longer exists
- **Proves**: FR-024
- **Given** two imported documents holding the same distinctive word **When** the user removes one page and searches for that word **Then** every result names the remaining page and none names the removed one
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_search -- --exact search_never_names_a_page_that_no_longer_exists`

### TC-053 — Document passages print after the generated-page lines
- **Proves**: FR-013
- **Given** a generated page and an imported document, both matching a query, with one matching passage longer than 200 characters and another sitting before the document's first heading; and a second query that matches a passage of the document but no generated page **When** the user runs `cairn wiki search` for each query **Then** the generated-page matches print as they always did and below them a heading line gives the number of passages, then each passage as three lines — its provenance label with the title and heading path, the passage before the first heading reading as the start of the document; its page id; and an excerpt of at most 200 characters, cut at a word boundary and followed by an ellipsis when the passage is longer; for the second query the page section says that no wiki page matches, and the passages still print
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_search -- --exact search_prints_document_passages_after_the_page_lines`

### TC-054 — At most `--limit` passages print, twenty by default
- **Proves**: FR-013
- **Given** an imported document with 25 passages holding the same word **When** the user searches for that word with no limit, with `--limit 5` and with `--limit 1` **Then** 20, 5 and 1 passages print, the heading line each time giving the number printed
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_search -- --exact search_honours_the_limit_and_defaults_to_twenty`

### TC-055 — `--threshold` filters matches by meaning, 0.3 by default
- **Proves**: FR-013
- **Given** an imported document and a one-word query that occurs in no passage and is chosen so that its similarity to each passage is exactly zero **When** the user searches for it with no threshold, with `--threshold 0.3`, with `--threshold 0` and with `--threshold 1` **Then** no threshold and 0.3 alike return no passage, as does 1, while 0 returns the passages as matches by meaning
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_search -- --exact search_applies_the_threshold_and_defaults_to_zero_point_three`

### TC-056 — Showing a page prints title, source, contents and text
- **Proves**: FR-026
- **Given** an imported note whose first heading is its title and which has two sections, one nested in the other; a note with no heading; and a note imported with redactions **When** the user runs `cairn wiki show` on each **Then** the first prints the title, a source line naming its file, the contents as a nested list, a blank line and the document text; the second prints its title and source and no contents block; and the redacted page prints no as-written line
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_pages -- --exact show_prints_title_source_contents_and_text`

### TC-057 — Showing an unknown page fails
- **Proves**: FR-026
- **Given** imported documents **When** the user runs `cairn wiki show` on a page id that no document page has **Then** the command exits 1, says on stderr that no document page has that id, and prints nothing on stdout
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_pages -- --exact show_an_unknown_id_fails`

### TC-058 — MCP `wiki_search` returns passages, ten by default at a threshold of 0.3
- **Proves**: FR-014
- **Given** an agent connected to the workspace's MCP server, an imported document of twelve passages holding the same word, and a second document whose passages a one-word query misses at a similarity of exactly zero **When** the agent calls `wiki_search` for the word with no options and then with a limit of 3; for the one-word query with no threshold and with a threshold of 0; and once with no query **Then** the first answer opens with the number of passages and lists them numbered, each with its title and heading path, page id, match kind and excerpt — ten with no options, three with the limit; the one-word query returns nothing by default and its passages at a threshold of 0; and the call without a query is refused as an error result, the query being required
- **Proof**: `CAIRN_EMBED_BACKEND=hash cargo test -p cairn-daemon --test wiki_documents_mcp -- --exact wiki_search_returns_ten_passages_by_default_at_a_zero_point_three_threshold`

### TC-059 — MCP `wiki_search` says when nothing is imported
- **Proves**: FR-014
- **Given** a workspace where no document is imported **When** an agent calls `wiki_search` with any query **Then** the answer is not an error and says that no document pages are imported in the workspace and how to import them from the terminal
- **Proof**: `CAIRN_EMBED_BACKEND=hash cargo test -p cairn-daemon --test wiki_documents_mcp -- --exact wiki_search_says_when_nothing_is_imported`

### TC-060 — MCP `wiki_search` says when matches are keyword-only or the store cannot be read
- **Proves**: FR-014
- **Given** documents imported without an embedding backend, the same documents with an embedding server address nothing listens on, and a workspace whose store database cannot be read **When** an agent calls `wiki_search` for words their passages hold in each case **Then** the answer is never an error: the passages come back as keyword matches with a note saying how many passages are not embedded, or that the embedding backend is unavailable; and where the store cannot be read a note says that document search is unavailable and why
- **Proof**: `CAIRN_EMBED_BACKEND=hash cargo test -p cairn-daemon --test wiki_documents_mcp -- --exact wiki_search_says_when_matches_are_keyword_only_or_the_store_cannot_be_read`

### TC-061 — MCP `wiki_read` returns a page or one section
- **Proves**: FR-016
- **Given** an agent connected to the workspace's MCP server and an imported document with nested sections, two of which share a heading path **When** the agent calls `wiki_read` for its page, then with a section **Then** the page answer gives the title, a source line with the format and the passage count, the contents and the text; the section answer gives the title with the heading path, the source line with the format, and the section's text from its heading to the next heading of the same or a higher level, its sub-headings included; and for the shared heading path the first section in document order is returned
- **Proof**: `CAIRN_EMBED_BACKEND=hash cargo test -p cairn-daemon --test wiki_documents_mcp -- --exact wiki_read_returns_a_page_or_one_section`

### TC-062 — MCP `wiki_read` names what exists for an unknown page or section
- **Proves**: FR-016
- **Given** an agent connected to the workspace's MCP server, an imported document with sixty sections, and a workspace where no document is imported **When** the agent calls `wiki_read` for a page that does not exist, for a section that does not exist, and in the workspace where nothing is imported **Then** each answer says so without failing: that no document page is found, naming the tool that finds pages; that there is no such section, listing the first fifty heading paths in document order and saying that 10 more exist; and that no document pages are imported, with how to import them
- **Proof**: `CAIRN_EMBED_BACKEND=hash cargo test -p cairn-daemon --test wiki_documents_mcp -- --exact wiki_read_names_what_exists_for_an_unknown_page_or_section`

### TC-063 — MCP `wiki_read` cuts at 16,000 characters and names the continuation
- **Proves**: FR-016
- **Given** an agent connected to the workspace's MCP server, an imported document whose text runs to 16,001 characters and a second whose text is exactly 16,000 **When** the agent calls `wiki_read` for each page **Then** the second comes back whole with no cut notice; the first carries at most 16,000 characters of document text and ends with the notice that it was cut at 16000 characters, naming the sections to continue with; and reading one of those sections returns its text
- **Proof**: `CAIRN_EMBED_BACKEND=hash cargo test -p cairn-daemon --test wiki_documents_mcp -- --exact wiki_read_cuts_at_sixteen_thousand_characters_and_names_the_continuation`

### TC-064 — The catalog lists imported documents beside the generated pages
- **Proves**: FR-015
- **Given** a workspace with generated pages and four imported documents titled Zebra, Mango and twice Apple — the two Apple pages with ids that sort in that order — one of the four a PDF; and a second workspace with generated pages and no document **When** the user opens each wiki catalog without a query **Then** in the first, below the unchanged "Wiki pages" section, a "Documents" section headed with its count lists every document as a table of "Document" and "Source": each title links to its reading view and is followed by a one-line excerpt of its first text, and its source gives the file's path under the imported folder with a format label; the order is by title and then page id — Apple, Apple, Mango, Zebra; and in the second the section says that no documents are imported yet and how to import some
- **Proof**: `CAIRN_EMBED_BACKEND=hash cargo test -p cairn-cli --test wiki_documents_dashboard -- --exact catalog_lists_documents_beside_the_generated_pages`

### TC-065 — A catalog search lists up to ten passages, each linked at its passage
- **Proves**: FR-015
- **Given** a generated page and an imported document whose twelve passages hold a word the page holds too **When** the user enters a query of two or more characters, then a query of one character, then a query no passage holds **Then** the results region lists the matching generated page and then up to ten passages, each a link named by the document title and heading path that opens the reading view at that passage, with the excerpt below it and the page id with its provenance label last; the one-character query lists the documents and searches no passage; and the last query says that no document passages match and suggests other words or an exact term
- **Proof**: `CAIRN_EMBED_BACKEND=hash cargo test -p cairn-cli --test wiki_documents_dashboard -- --exact catalog_search_lists_up_to_ten_passages_linked_at_their_passage`

### TC-066 — The catalog search works as a form submit and as an in-place refresh
- **Proves**: FR-015
- **Given** imported documents **When** the catalog is requested with a query as an ordinary form submit, and then as the in-place refresh its search field sends while the user types **Then** the first returns the whole page with the matching passages in the results region; the second returns that region alone with the same passages; and the served page wires the search field to refresh only that region as the user types
- **Proof**: `CAIRN_EMBED_BACKEND=hash cargo test -p cairn-cli --test wiki_documents_dashboard -- --exact catalog_search_works_as_a_form_submit_and_as_an_in_place_refresh`

### TC-067 — The results follow each query as the user types, and a submit of the same query gives the same results
- **Proves**: FR-015
- **Given** imported documents and generated pages, where a first query of two or more characters matches one generated page and one passage and a second query, typed in place of the first, matches two others **When** for each query the live-update request the catalog's search field sends while the user types is made, and then the catalog is asked for the same query as an ordinary form submit, as it is when scripting is unavailable **Then** each live-update request is answered with the results region alone and nothing of the page around it: the generated pages that match the query then in the field and up to ten passages that match it, each a link that opens its page at that passage — so the answer follows the change from the first query to the second; each ordinary submit returns the whole page, whose results region holds the same generated pages and the same passages in the same order with the same links; and with the field emptied the live-update answer is again the results region alone, listing the generated pages and the documents as the catalog does without a query
- **Proof**: `CAIRN_EMBED_BACKEND=hash cargo test -p cairn-cli --test wiki_documents_dashboard -- --exact catalog_follows_each_typed_query_and_a_submit_gives_the_same_results`

### TC-068 — The reading view shows title, source, contents and the whole document
- **Proves**: FR-017
- **Given** an imported note with sections three levels deep, a list, a table and a code block; and a second note whose title comes from its file name and whose top headings are of the first level **When** the user opens each in the dashboard **Then** the view shows the breadcrumb "Wiki / Documents / {title}", the title, a provenance line with the source file, the format and the passage count, the table of contents of all its headings as navigation whose every entry is a link, and the whole document rendered with its headings, list, table and code; the first note's title heading appears once, as the page title; the second note's first-level headings are rendered one level beneath the page title; and no state badge, staleness badge or previous-and-next pager appears
- **Proof**: `CAIRN_EMBED_BACKEND=hash cargo test -p cairn-cli --test wiki_documents_dashboard -- --exact reading_view_shows_title_source_contents_and_the_whole_document`

### TC-069 — The reading view shows not-found and unreadable pages
- **Proves**: FR-017
- **Given** imported documents, one of them whose stored page has since been damaged **When** the user opens the address of a page that does not exist, and of the damaged one **Then** the first shows the title "Document not found", the text that no imported document exists at this id, and a link back to the wiki; the second shows the title "This document page cannot be read" and the text that the page file could not be read, giving the reason
- **Proof**: `CAIRN_EMBED_BACKEND=hash cargo test -p cairn-cli --test wiki_documents_dashboard -- --exact reading_view_shows_not_found_and_unreadable_pages`

### TC-070 — A passage result opens the reading view at that passage, marked
- **Proves**: FR-018
- **Given** an imported document with several sections **When** the address that a passage result links to is requested **Then** the reading view comes back with that passage, and it alone, marked and labelled "Matched passage" and made able to take focus, so that the view opens at it
- **Proof**: `CAIRN_EMBED_BACKEND=hash cargo test -p cairn-cli --test wiki_documents_dashboard -- --exact reading_view_opens_at_the_passage_a_result_links_to`

### TC-071 — A link between imported documents opens the other page
- **Proves**: FR-019
- **Given** two imported notes, the first linking to the second by a relative path, once plain and once naming one of its headings, and also linking to a file that is not an imported document **When** the user opens the first note's reading view **Then** the first two render as links that open the second note's reading view, the second of them at the linked heading, while the link to the file that is not an imported document shows as plain text
- **Proof**: `CAIRN_EMBED_BACKEND=hash cargo test -p cairn-cli --test wiki_documents_dashboard -- --exact reading_view_links_imported_documents_to_each_other`

### TC-072 — The status report counts pages, passages, awaiting and as-written
- **Proves**: FR-020
- **Given** three documents with five passages between them imported while no embedding backend was available, and a fourth with two passages imported as written with a backend available **When** the user runs `cairn wiki status`, then imports a fifth document of three passages without a backend and runs the status command again **Then** the first report ends with a line giving 4 document pages, 7 passages, 5 awaiting embedding and 1 imported as written; the fifth import's closing line states 3 awaiting embedding, the count for the documents of that run alone; and the second report gives 8 awaiting embedding
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_pages -- --exact status_reports_pages_passages_awaiting_and_as_written`

### TC-073 — The generated-wiki commands neither list nor change document pages
- **Proves**: FR-027
- **Given** a workspace with one generated page and two imported documents **When** the user runs `cairn wiki status`, `export`, `retry`, `enrich --all` and a `generate` dry run **Then** the status report's page totals count the generated page alone; export writes that page alone; retry and enrich report and queue nothing for a document page; the generation plan holds code pages alone; and both document pages are unchanged, with the same ids, text and passages
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_compat -- --exact wiki_commands_neither_list_nor_change_document_pages`

### TC-074 — The knowledge commands neither list nor change document pages
- **Proves**: FR-027
- **Given** a workspace with a knowledge note and two imported documents, one holding a word that nothing else in the workspace holds **When** the user runs `cairn knowledge list`, `cairn knowledge search` for that word, and `cairn knowledge remove` on a document page's id **Then** the listing names the knowledge note alone; the search returns no document page; and the remove neither deletes nor changes the document page, which still shows with its passages and vectors
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_compat -- --exact knowledge_commands_neither_list_nor_change_document_pages`

### TC-075 — The MCP tools that exist today return no document page
- **Proves**: FR-027
- **Given** a workspace with knowledge notes and an imported document holding a word that nothing else holds, connected to its MCP server **When** an agent calls `search_knowledge`, `ask_compass` and `recall_memory` for that word, the first also asking for whole bodies and for wiki pages alone **Then** no answer names the document page, its id or its text, and every answer is served without error
- **Proof**: `CAIRN_EMBED_BACKEND=hash cargo test -p cairn-daemon --test wiki_documents_mcp -- --exact existing_mcp_tools_return_no_document_page`

### TC-076 — The frozen MCP replays answer as before
- **Proves**: FR-027
- **Given** the frozen MCP oracle replays of the repository **When** they are replayed against the changed server **Then** every existing tool answers as recorded: the replay passes
- **Proof**: `cargo xtask parity --store self` [regression-suite]

### TC-077 — A document page passes validation, is never stale and counts as wiki content
- **Proves**: FR-028
- **Given** a workspace with indexed code and two imported documents whose text cites, in backticks, file paths and symbol names that exist nowhere in the code **When** the user runs `cairn validate`, `cairn validate-paths`, `cairn validate-paths --mark` and `cairn status` **Then** validation passes with no error naming a document page; neither run of the path check reports or marks a document page stale, both pages keeping their text without a stale mark; and the status report counts both as wiki content, two articles
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_compat -- --exact document_pages_pass_validate_are_never_stale_and_count_as_wiki`

### TC-078 — The references and the change log document the feature
- **Proves**: FR-029
- **Given** the change is built **When** the CLI reference, the MCP tools reference and the change log are read **Then** the CLI reference documents `cairn wiki import`, `search`, `show` and `remove`, the MCP tools reference documents `wiki_search` and `wiki_read`, and the change log records the feature of importing documents into the wiki
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_compat -- --exact references_document_the_commands_tools_and_change_log`

### TC-079 — Document markup is shown as text and never runs
- **Proves**: NFR-001
- **Given** an imported note whose text, one heading and first line hold raw markup — a script element with code, an image element pointing at an outside address, a style element, an inline event handler and a font reference — and whose links point at a script scheme, a data scheme and a protocol-relative address, beside one ordinary https address **When** the user opens the note's reading view and the wiki catalog **Then** nothing of it runs or loads: neither page holds a script, style, image or font that the document named, nor an event-handler attribute; no link points at a script or data scheme or a protocol-relative address, each of those showing as text; the https link alone renders as a link to its address; and the title, the heading and the first line show as text in the catalog too
- **Proof**: `CAIRN_EMBED_BACKEND=hash cargo test -p cairn-cli --test wiki_documents_dashboard -- --exact reading_view_shows_document_markup_as_text_and_never_runs_it`

### TC-080 — A Word document past the decompression bound is refused
- **Proves**: NFR-002
- **Given** a Word document far below 10 MiB whose packed content inflates past the converter's decompression bound, beside a good note **When** the user imports the folder holding them **Then** the Word document is skipped with the reason that it cannot be converted, nothing of it is stored, the note becomes a page, and the import exits 0
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_import -- --exact import_refuses_a_word_document_past_the_decompression_bound`

### TC-081 — A link loop is not followed and pages are written only inside the bundle
- **Proves**: NFR-002
- **Given** a folder holding documents, a file and a folder whose names are made only of characters an id cannot take, and, where the operating system lets one be made, a symbolic link pointing back at an ancestor of the folder; and a record of every file outside the workspace's knowledge bundle **When** the user imports the folder **Then** the import finishes, the link is skipped as not followed, every page it makes lies inside the knowledge bundle, and no file outside that bundle is created or changed
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_import -- --exact import_follows_no_link_loop_and_writes_only_inside_the_bundle`

### TC-082 — A reading request is answered only for a page in the document area
- **Proves**: NFR-002
- **Given** a workspace whose knowledge bundle holds pages of other kinds — a note, a compass entry, a task — beside imported documents **When** a reading request names, as a document page, one of those other pages, a path that climbs out of the document area, or an absolute path, through MCP `wiki_read`, `cairn wiki show` and the dashboard's reading view **Then** each answers that no document page exists with that id, and none discloses a line of the other pages' text
- **Proof**: `CAIRN_EMBED_BACKEND=hash cargo test -p cairn-cli --test wiki_documents_compat -- --exact reading_requests_answer_only_pages_inside_the_document_area`

### TC-083 — No external runtime dependency is added
- **Proves**: NFR-002
- **Given** the runtime dependencies recorded for the repository's crates before the change **When** the dependency baseline is checked after it **Then** the check passes: every crate's external runtime dependencies are exactly the recorded ones, conversion and title reading included
- **Proof**: `cargo xtask deps-baseline --check`

### TC-084 — The MCP catalog gains exactly two tools, both read-only
- **Proves**: NFR-003
- **Given** the MCP server of a workspace **When** a client lists its tools **Then** the catalog holds exactly the tools it held before plus `wiki_search` and `wiki_read`, each declared read-only, and no tool that imports or removes documents
- **Proof**: `CAIRN_EMBED_BACKEND=hash cargo test -p cairn-daemon --test wiki_documents_mcp -- --exact mcp_catalog_gains_exactly_wiki_search_and_wiki_read_as_read_only`

### TC-085 — The dashboard gains only read routes
- **Proves**: NFR-003
- **Given** the dashboard of a workspace with imported documents **When** its route table is read, and a write request is sent to the wiki catalog, to its search, to a reading view and to the address of a page that does not exist **Then** every route the dashboard gained answers reading requests only; the only routes that accept a write request are the two settings routes that accept one today; and each write request to a document route is refused and changes nothing
- **Proof**: `CAIRN_EMBED_BACKEND=hash cargo test -p cairn-cli --test wiki_documents_dashboard -- --exact dashboard_gains_only_read_routes`

### TC-086 — No MCP call changes a document page
- **Proves**: NFR-003
- **Given** imported documents and a record of their pages, passages and vectors **When** `wiki_search` and `wiki_read` are called with hostile arguments — ids shaped to escape the document area, arguments missing or of the wrong kind, a very long query — on a server that refuses writes and on one that allows them **Then** the record is identical afterwards: no page, passage or vector was created, changed or removed
- **Proof**: `CAIRN_EMBED_BACKEND=hash cargo test -p cairn-daemon --test wiki_documents_mcp -- --exact mcp_calls_never_change_a_document_page`

### TC-087 — No dashboard request changes a document page
- **Proves**: NFR-003
- **Given** imported documents and a record of their pages, passages and vectors **When** reading and write requests of every kind are sent to the wiki catalog, its search, a reading view and the address of a page that does not exist **Then** the record is identical afterwards: no page, passage or vector was created, changed or removed
- **Proof**: `CAIRN_EMBED_BACKEND=hash cargo test -p cairn-cli --test wiki_documents_dashboard -- --exact dashboard_requests_never_change_a_document_page`

### TC-088 — Only redacted text reaches the embedding backend
- **Proves**: NFR-004
- **Given** a stand-in for the configured embedding backend that records every text it is asked to embed, and a note holding a private block and credential-shaped strings **When** the user imports the note, then searches for one of its passages **Then** every text the stand-in receives for the note holds the redaction markers and none of the private block's text or the credential-shaped strings, and nothing it receives at search time holds any of them either
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_pages -- --exact import_sends_only_redacted_text_to_the_embedding_backend`

### TC-089 — A page imported as written is sent to the embedding backend as written
- **Proves**: NFR-004
- **Given** the recording stand-in for the embedding backend and a note holding a private block and a credential-shaped string **When** the user imports the note with `--no-redact` **Then** the texts the stand-in receives hold the document's text as written, the private block and the credential-shaped string included
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_pages -- --exact import_as_written_is_sent_to_the_embedding_backend_as_written`

### TC-090 — Import and search call no language model
- **Proves**: NFR-004
- **Given** a language-model agent that records every call is configured for the workspace, the recording stand-in is the embedding backend, and every other service the workspace names is a local stand-in **When** the user imports a folder of documents and searches them **Then** both commands succeed, the agent is never called, and the documents' text appears in none of the requests recorded beyond those to the embedding stand-in
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_pages -- --exact import_and_search_call_no_language_model`

### TC-091 — 10,000 passage vectors are ranked within 200 ms
- **Proves**: NFR-005
- **Given** a store holding 10,000 passage vectors and the system built the way it is shipped to users **When** the same query is run five times against that store, each ranking timed without the embedding backend's answering time **Then** the best of the five runs returns its ranked passages in under 200 ms
- **Proof**: `CAIRN_EMBED_BACKEND=hash cargo test --release -p cairn-query --test wiki_documents_ranking -- --exact search_ranks_ten_thousand_passages_within_the_budget`

### TC-092 — An import completes with an unreachable embedding server
- **Proves**: NFR-006
- **Given** an embedding server address that nothing listens on and a folder of notes **When** the user imports the folder **Then** the import completes with exit code 0, the pages and their passages are stored without vectors, and the command says that the backend is unavailable
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_import -- --exact import_completes_with_an_unreachable_embedding_server`

### TC-093 — Importing the same documents again never duplicates a page or a vector
- **Proves**: NFR-006
- **Given** a folder of documents **When** the user imports it three times — once with an embedding backend, once without, once with one again **Then** after each run the workspace holds exactly one page per document and one vector per passage: the document page count and the passage count never grow, a search returns each matching passage once, and nothing awaits embedding after the last run
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_reimport -- --exact import_repeated_never_duplicates_a_page_or_a_vector`

### TC-094 — Two imports at once never duplicate a page or a vector
- **Proves**: NFR-006
- **Given** two terminals in the same workspace **When** both import the same folder at the same moment **Then** whichever way each ends, the workspace afterwards holds exactly one page per document and one vector per passage, and every page shows whole and is found by a search
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_reimport -- --exact import_twice_at_once_never_duplicates_a_page_or_a_vector`

### TC-095 — A file that cannot be read or converted stops neither an import nor a search
- **Proves**: NFR-007
- **Given** a folder mixing notes with a document that cannot be converted and one that is not valid UTF-8; and a workspace with an imported document whose stored page has since become unreadable **When** the user imports the folder, then searches the workspace that holds the damaged page **Then** the import runs to the end, each bad file reported with its reason, the notes made into pages, and exits 0; and the search answers with every other document's passages instead of failing
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_import -- --exact import_and_search_continue_past_unreadable_and_unconvertable_files`

### TC-096 — Results go to stdout, warnings and errors to stderr, with the stated exit codes
- **Proves**: NFR-008
- **Given** an import with a skipped file and no embedding backend; a search with a passage match, one with none and one whose store database is missing; and a show and a remove of an unknown page id **When** the user runs each of them, and the status command **Then** results appear on stdout alone — outcome lines, closing lines, passages with the lines that follow them, page text, confirmations and the status report — and the no-backend warnings and every error on stderr alone, in the fixed wording of the user-facing contract; and the exit codes are 0 for a completed import, search or status, 1 for a failed import, show or remove, and 2 for a usage error, so that the exit code alone tells a completed import from a failed one
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_pages -- --exact document_commands_keep_results_on_stdout_and_errors_on_stderr`

### TC-097 — The reading view keeps the dashboard's landmarks, one level-1 heading and text marks
- **Proves**: NFR-009
- **Given** two imported documents, one imported as written, and a passage result for one of them **When** the wiki catalog, a reading view and the reading view reached through the passage result are read as served **Then** the catalog and the reading view sit in the shell's main landmark; the breadcrumb is a navigation landmark named "Breadcrumb" and the table of contents one named "On this page", coming before the document in reading order with its entries as ordinary links; each page has exactly one level-1 heading, the page title; the matched passage is marked, carries the words "Matched passage" and is made able to take focus; and provenance, format and the as-written mark are written as text, so no state is shown by colour alone
- **Proof**: `CAIRN_EMBED_BACKEND=hash cargo test -p cairn-cli --test wiki_documents_dashboard -- --exact reading_view_keeps_landmarks_one_level_one_heading_and_text_marks`

### TC-098 — The served reading view offers real keyboard-operable controls and no state by colour alone
- **Proves**: NFR-009
- **Given** imported documents, one imported as written, and a passage result for one of them **When** the reading view of each document, and the reading view reached through the passage result, are read as served **Then** the breadcrumb is a navigation landmark named "Breadcrumb" and the table of contents one named "On this page", placed before the document; each page has exactly one level-1 heading, the page title, with the document's headings beneath it; every control the page offers is a real control — a link with a destination, a button or a field — that the keyboard reaches and operates by itself, and nothing that answers a click is a piece of text the keyboard passes over; the matched passage is marked, carries the words "Matched passage" and is able to take focus when the result is opened; and provenance, format and the as-written mark are written as text, so no state is shown by colour alone
- **Proof**: `CAIRN_EMBED_BACKEND=hash cargo test -p cairn-cli --test wiki_documents_dashboard -- --exact reading_view_offers_real_keyboard_operable_controls_and_no_colour_only_state`

### TC-099 — Existing commands read as before in a workspace without documents
- **Proves**: NFR-010
- **Given** a workspace with a generated page, a knowledge note and no imported document **When** the user runs `cairn wiki search` for a query matching the generated page and for one matching nothing, `cairn wiki status`, and `cairn knowledge search` and `list` **Then** everything reads as before the change: the page match prints as it always did and the miss prints exactly `No wiki matching` with the query; the status report carries no document line and its page totals count the generated page alone; and the knowledge commands list and find the knowledge note alone
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_compat -- --exact commands_in_a_workspace_without_documents_read_as_before`

### TC-100 — The frozen command-line replays read as before
- **Proves**: NFR-010
- **Given** the frozen command-line replays of the repository **When** they are replayed against the changed command line **Then** every case answers as recorded: the replay passes
- **Proof**: `cargo xtask cli-golden` [regression-suite]

### TC-101 — Every existing dashboard address keeps serving its view
- **Proves**: NFR-010
- **Given** the dashboard's existing route-parity suite over a workspace with generated pages, knowledge notes and memories **When** it runs against the changed dashboard **Then** every existing dashboard address keeps serving the view it serves today: the suite passes
- **Proof**: `cargo test -p cairn-cli --test dashboard_parity` [regression-suite]

### TC-102 — The catalog differs only by its documents section and search wording
- **Proves**: NFR-010
- **Given** a workspace with generated pages in two states and no imported document **When** the user opens the wiki catalog, narrows it by repo and by state, and opens one of the other dashboard views **Then** the "Wiki pages" section reads as before — grouped by repo, a table of Page and State, the state links in their row, with its existing copy when a filter matches nothing; the differences are the "Documents" section and the search field's wording — the label "Search", the placeholder "Search pages and documents by title or meaning" and the button "Search"; the Documents section hides while a repo or state filter narrows the pages; and the other view reads as before
- **Proof**: `CAIRN_EMBED_BACKEND=hash cargo test -p cairn-cli --test wiki_documents_dashboard -- --exact catalog_without_documents_differs_only_by_documents_and_search_wording`

### TC-103 — In a browser the reading view shows its focus ring and focus order and reflows at 320 CSS pixels
- **Proves**: NFR-009
- **Given** imported documents — one with a long title, long heading paths, a long page id and source path, a wide table and a code block — and the dashboard open in a browser, one window 320 CSS pixels wide **When** a keyboard user tabs through the wiki catalog and a reading view, types into the catalog's search field until its results update, opens a passage result, and reads the document at that width **Then** the dashboard's visible focus ring marks each stop, and the stops come in the order the page reads — on the catalog the search field, the Search button, the state links, then the result links; on the reading view the table of contents before the document; focus stays in the search field while its results update; opening a passage result moves focus to the matched passage, which comes into view marked; nothing traps focus and no dialog opens; and at 320 CSS pixels the page has no horizontal scroll: the long title, heading paths, id and path wrap, and the wide table and code scroll inside the document
- **Proof**: MANUAL — the focus ring, the focus order and the reflow are rendered by a browser, and a repository command can only read the served page; this needs a person at the dashboard

### TC-104 — With no vectors available, a two-letter word and an accented word each find their passage
- **Proves**: FR-012
- **Given** documents imported while no embedding backend was available, so that none of their passages has a vector: three passages that each hold one word alone — one whose text holds the two-letter word `AI`, one under a heading that holds the accented word `café`, one whose text holds `naïve` — and three others that hold none of these words, not inside a longer word and not spelled without the accent **When** the user searches for `AI`, for `café` and for `naïve`, each on its own **Then** each search returns the passage holding that word and no other, as a keyword match with its title, heading path, page id and excerpt, the accented word showing as written; and a line after the passages says that they are not embedded and match by keyword only
- **Proof**: `cargo test -p cairn-cli --test wiki_documents_search -- --exact search_finds_a_passage_by_a_two_letter_word_and_accented_words`
