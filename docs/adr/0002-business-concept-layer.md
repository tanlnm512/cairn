# ADR 0002: Business concept layer

← [Architecture](../architecture.md)

Status: first version accepted and built; the rest is proposed

Code references name files under `rust/crates/cairn-query/src/` unless they start
with `rust/` or `docs/`. "Term" means a business word. "Stem" means the
normalized word Cairn's matcher compares today. The code calls stems "concepts",
and it also calls every file in the knowledge bundle a "concept"; this document
avoids both uses.

## 1. Summary

**Problem.** Cairn checks a user story against the code by matching words. When the
business says "bulletin" and the code says `Article`, the match weakens or fails.
Cairn's own list of equivalent words is fixed in the source and holds only general
web terms, so it cannot learn a workspace's language.

**Proposal.** Add a small, local set of confirmed business terms. Each one links the
words people say to the words the code uses, the symbols that implement it and the
confirmed flows that involve it. Accepted flows and search answers suggest new
terms; only a person confirms them. Story checking uses the terms first. Looking up
a term ("what is a Bulletin here, and where are its rules?") comes second, from the
same data.

**Evidence so far.** In a small test (section 2), business wording broke 3 of 25
criterion verdicts and 5 of 6 affected saved flows. It did not change which entry
point was picked, although two of the eight stories came close. The problem is real,
but its size on real stories is unknown.

**Decision.** Build a small first version, use it, and let real stories decide what
comes next (section 8). Sections 4 and 5 describe the full design; the table at the
start of section 5 shows which parts exist.

## 2. Current state

### What exists

- **Fixed word lists.** `PHRASES` and `SYNONYMS` map words to stems
  (`tools_flow/story_text.rs:208`, `tools_flow/story_text.rs:232`). Stories and code
  go through the same function (`tools_flow/story_text.rs:449`).
- **Entry ranking.** Routes and functions are scored by the stems they share with
  the story, weighted by rarity (`tools_flow/story_entry.rs:426`).
- **Criterion verdicts.** Each acceptance criterion is found, not found or unclear,
  from stems in the traced source lines (`tools_flow/story_gaps.rs:129`).
- **Saved paths.** Confirmed flows and accepted answers are stored with their
  weighted stems, original query and steps (`tools_flow/path_cache.rs:602`). A flow
  also keeps the full story text (`tools_flow/path_cache.rs:677`). A new query reuses
  a path at a similarity of 0.8 or more (`tools_flow/path_cache.rs:21`).
- **Drafts and review.** Automatically captured memories wait as pending drafts
  (`tools_km/memory_capture.rs:216`) until a review keeps or drops them
  (`tools_km/memory_lifecycle.rs:445`).
- **Staleness.** A saved path expires when a step no longer resolves
  (`tools_flow/path_cache.rs:408`), and a likely successor can be suggested
  (`tools_km/validate.rs:236`).

All of these are reusable. What is missing is a workspace vocabulary.

### Where vocabulary mismatch hurts

1. **A story word that no symbol name or traced line contains is dropped.** The
   verdict uses only words the code knows (`tools_flow/story_gaps.rs:132`,
   `tools_flow/story_gaps.rs:162`). A criterion can become unclear, or be marked
   found on its remaining words.
2. **A story word used elsewhere in the code can cause a false "not found".** It
   counts as known but is absent from the traced flow
   (`tools_flow/story_gaps.rs:202`).
3. **Saved flows are missed.** Unknown words get the highest rarity weight
   (`tools_flow/story_text.rs:652`), so one unfamiliar title word lowers the
   similarity sharply.
4. **Built-in synonyms can hide business terms.** "Order" becomes the stem `sort`
   (`tools_flow/story_text.rs:279`), so in a shop, orders and sorting look alike.

### A small test

The eight stories of the story benchmark (`rust/golden/bench/README.md`) were
reworded with nine consistent substitutions, such as article → bulletin, comment →
remark, follow → subscribe to and username → handle. Both versions ran through
Cairn 0.27.0 on a scratch copy of the benchmark app.

| Measure | Original wording | Business wording |
|---|---|---|
| Correct entry point | 8 of 8 | 8 of 8 |
| Criteria found / unclear / not found | 23 / 2 / 0 | 20 / 3 / 2 |
| Saved flow reused | 8 of 8 | 3 of 8 |
| Top score vs runner-up, "Favorite an article" | 61.11 vs 38.37 | 9.33 vs 8.80 |
| Top score vs runner-up, "Follow another writer" | 57.72 vs 22.83 | 4.20 vs 3.92 |

The substitutions did not touch two of the three stories that still reused a flow
("Log in" and "Show the current user"), so 5 of the 6 affected stories missed theirs.

This is a deliberately harsh, artificial rewording of a tiny app, and one person
chose the words. It shows how mismatch fails, not how often it happens. In a larger
repository the narrow margins could become wrong entry points; that is a hypothesis
to check in real use.

## 3. Research

| Approach | What it does | Borrow | Avoid |
|---|---|---|---|
| Ubiquitous language and bounded contexts (domain-driven design) [1][2] | A rigorous vocabulary shared by developers and users. The same word can mean different things in different parts of a large organization. | One agreed meaning per term, and explicit handling of words with several meanings | One vocabulary forced across every domain |
| Contextive [3][4] | Keeps a glossary file in the repository, with aliases, and shows definitions in the editor. It recognizes terms inside names such as `CargoId`. | Readable files near the code, aliases, matching inside compound names | Relying only on hand-written entries |
| DataHub business glossary [5] | Terms have documentation and owners, can contain or inherit from other terms, and list everything tagged with them. | A term page that lists its linked items | Hierarchies and permissions, which a local tool with one main user does not need |
| Microsoft Purview glossary terms [6] | Terms start as drafts visible only to stewards and domain owners, then are published. Terms can have synonyms and links to data assets. | Draft first, then an explicit publish step | Unpublishing a term just to edit its links |
| NVIDIA Auto Ontology [9][10] | Drafts business terms, synonyms and relationships from database schemas and query history with an LLM. People then edit and certify them, and agents use them to write SQL. | A first draft from existing material, flagging reviewed items when their source changes, and measuring against the same agent without the ontology | Its scope and weight: databases, model endpoints and Postgres |
| The concept assignment problem [7] | Research that names this task: finding human concepts and assigning them to their implementation in a program. | Treating term-to-code links as proposals that need evidence | Assuming parsing alone can find business meaning |
| Elasticsearch synonyms [8] | Synonyms can apply when indexing or when searching. Search-time rules can change without reindexing. | Apply terms when a query runs, never bake them into stored data | Rebuilding stored data on every change |

None of the pages read describes learning terms from accepted story-to-code flows.
The closest is NVIDIA's use of past database queries. Learning from accepted flows
would be Cairn's distinctive part, but this was a short review, not proof that
nobody does it.

### Closer look: NVIDIA Auto Ontology

It is the nearest match in purpose, so it was read in more depth: the README, the
architecture page and selected source files at one commit.

| Topic | NVIDIA Auto Ontology | This design |
|---|---|---|
| Input | Schemas, keys, sampled values, query history | Stories, code graph, accepted flows |
| First draft | An LLM names terms and synonyms for every table | Suggestions from accepted flows, plus an optional agent draft |
| Effect of confirming | A "reviewed" mark; it does not change what the agent retrieves [10] | Only confirmed terms are used |
| When the source changes | A certified column that is retyped or renamed is flagged as incompatible [11] | Missing code makes a term stale; changed code flags its rules |
| Runs on | Postgres, several services and model endpoints | Files and the local store, no LLM |

**It is not a component Cairn can reuse.** Its documented inputs are databases [10];
nothing read there takes source code as input. Its ideas transfer better than its
code.

**Confirming must do more here than it does there.** NVIDIA's agent is an LLM that can
weigh a weak definition. Cairn's matcher applies a term mechanically, so an
unreviewed term must have no effect.

**Human review is worth its cost.** An independent benchmark reports that agent-built
ontologies added 6.1 points of task success but scored 13.0 points below an
expert-derived one [12]. Only its abstract was read, and its tasks are not
story-to-code checks.

It adds two ideas to the full design: an agent-written first draft (section 5, "Cold
start") and a review flag for changed rules (section 5, "Staleness").

## 4. Business design

### Who it is for

- **Developers** want a pasted story to lead to the right code and an honest gap
  report.
- **Product owners** want to use their own words, and to see what a term means in
  the product today.
- **Coding agents** do the lookups for both, and should need fewer calls and tokens.

### The two jobs

1. **Check a story against the code.** The story keeps its business words, and Cairn
   understands the confirmed ones.
2. **Find a term.** One question returns the meaning, the rules, the code and the
   flows.

### What a term holds

- a name and a one- or two-sentence meaning;
- other words people use for it;
- the words the code uses for it;
- the main places in the code that implement it;
- its business rules, each with a link to the code;
- the confirmed flows that involve it;
- words that look similar but mean something else.

The first version has no hierarchy and no typed relations between terms.

### Life of a term

| State | Meaning | Used in story checks? |
|---|---|---|
| Proposed | Suggested by Cairn, an agent or a person | No |
| Confirmed | A person accepted it | Yes |
| Stale | Confirmed, but none of its code can be found any more | No, and Cairn says so |
| Retired | No longer used, or rejected as a suggestion | No, and it is not suggested again |

**Who confirms.** The person using the workspace, ideally the code owner. An agent
may propose a term and show it, but confirms only when the person has said yes.
Cairn runs locally and cannot verify who typed a command, so this is a working rule
supported by a separate review step, not a security control.

### Example: checking a story

> As a columnist, I want to delete one of my bulletins.
> 3. Deleting a bulletin also removes all of its remarks.

Without terms, Cairn finds the right entry point but reports criterion 3 as unclear.
With "Bulletin = Article" and "Remark = Comment" confirmed, it should find the line
that deletes the comments, and the report would say which terms it used:

```text
Terms used: bulletin = Article, remark = Comment
AC3 found: removeArticle, deleteCommentsForArticle(article.id)
```

### Example: finding a term

> What is a Bulletin?

```text
Bulletin (confirmed) - a published piece written by a columnist
Also called: article, post          In code: Article
Rules:  only the author can delete it         removeArticle
        deleting it removes its remarks       removeArticle
Flows:  Publish an article, Delete an article, Favorite an article
Not the same as: Newsletter
```

### Example: an unknown term

A story mentions "syndication", which is neither a confirmed term nor a word in the
code. Cairn checks the rest of the story and says so plainly, instead of silently
ignoring the word:

```text
Unknown words: syndication (no term, not in the code)
```

This is useful even with no terms confirmed: it may be a vocabulary gap or a feature
that does not exist yet.

### Example: an ambiguous term

"Account" may mean a login or a billing account. If two confirmed terms claim the
same word, Cairn does not guess. It treats the word as it does today, names both
meanings and lets the person choose for this check:

```text
Ambiguous: account = Login account or Billing account
```

## 5. System architecture

### First version and full design

| Part | First version | Full design |
|---|---|---|
| Matching | A spoken word is replaced by the stems of its code word, in story and query text only | Reserved term ids on both sides, able to override built-in synonyms |
| Term file | Name, meaning, aliases, one code word | Also rules, anchors, flows and evidence |
| Confirming | `cairn term add` is the confirmation | Stored proposals with a review step |
| Ambiguous words | A taken alias is refused | Both meanings shown, the person picks |
| Saved paths | Recomputed from their original text | The same, plus a vocabulary hash for recheck |
| Learning, term card, staleness | Not built; unknown words are listed | As described below |

Known limits of the first version:

- A term cannot separate a word the built-in list already merges, such as "Order" and
  sorting.
- Adding a term can change a criterion's verdict in `cairn story --recheck` with no
  code change.
- `search` and `explore` use terms for symbol names only. Documents, memories, semantic
  mode and `--all-stores` use the words as typed.

The rest of this section describes the full design.

### Overview

```mermaid
flowchart LR
  Story[Story text] --> Match[Story pipeline]
  Query[Term lookup] --> Card[Term card]
  Terms[(Term files in .knowledge)] --> Lexicon[Workspace lexicon]
  Lexicon --> Match
  Lexicon --> Card
  Graph[(Code graph)] --> Match
  Graph --> Card
  Match --> Report[Report with terms used]
  Report -->|person accepts| Paths[(Saved paths)]
  Paths --> Suggest[Suggester]
  Suggest -->|proposed only| Terms
  Person[Person] -->|confirm or retire| Terms
```

The **lexicon** is an in-memory view of the confirmed terms, built for each query.
With no confirmed terms, matching must behave exactly as it does today.

### Data model and storage

One markdown file per term, in a new `terms/` folder of the existing bundle, with
proposals in `terms/pending/`:

```yaml
---
type: Business Term
title: Bulletin
description: A published piece written by a columnist.
term_status: confirmed
term_aliases: [bulletin, post]
term_code_words: [article]
term_not: [newsletter]
term_anchors:
  - {symbol: removeArticle, file: src/services/article.service.ts}
term_rules:
  - {text: Only the author can delete it, symbol: removeArticle}
term_flows: [cairn-flow-delete-an-article]
term_evidence: [memory/tribal/path-delete-an-article]
---
Implemented by `removeArticle` in `src/services/article.service.ts`.
```

This fits what the bundle already requires:

- A non-empty `type` is the field its check requires
  (`tools_km/validate.rs:53`).
- Backticked symbols in the body are already checked for staleness
  (`tools_km/validate.rs:72`).
- Proposals need the same exclusion from general bundle search that pending memories
  have (`tools_km/bundle.rs:157`).

**No new table.** The path cache already reads its memory files on each lookup
(`tools_flow/path_cache.rs:191`), and a confirmed vocabulary should be smaller than
that. An index can come later if use shows a latency cost. Files stay the source
of truth, readable and easy to compare in version control.

### Matching

**Aliases apply to stories; code words apply to both.** This asymmetry is the most
important matching rule.

| Text | Words that map to the term |
|---|---|
| Story or query | title, aliases and code words |
| Code (names and source lines) | code words only |

The small test shows why. "Handle" was the business word for username, but the app
also has a `handleErrors` function. If aliases applied to code, error handling would
start to look like usernames.

The rest of the rules:

1. A matched word becomes a reserved id such as `term:bulletin`, which cannot collide
   with an ordinary stem.
2. The longest phrase wins, compared after stemming, so plurals match.
3. Confirmed terms are applied before the built-in lists. A shop can then separate
   its "Order" from sorting.
4. A word claimed by two terms is not mapped. It is reported as ambiguous.
5. Code word counts use the same lexicon, because rarity and the "too common" cut-off
   (20% of symbol names, `tools_flow/story_text.rs:14`) depend on them.
6. A confirmed term counts as recognized (`tools_flow/story_gaps.rs:174`). If the
   code has no trace of it, the verdict can be "not found" instead of "unclear".

```mermaid
flowchart TD
  A[Story text] --> B[Load confirmed terms]
  B --> C[Map story words, aliases included]
  C --> D{Word claimed by two terms?}
  D -->|yes| E[Leave as is, report ambiguous]
  D -->|no| F[Use the term id]
  E --> G{Saved flow matches?}
  F --> G
  G -->|yes| H[Replay its steps]
  G -->|no| I[Rank entries and trace]
  H --> J[Judge each criterion]
  I --> J
  J --> K[Report verdicts, terms used, unknown words]
```

### Learning terms

```mermaid
sequenceDiagram
  actor P as Person
  participant A as Agent
  participant C as Cairn
  P->>A: Story text
  A->>C: Check story
  C-->>A: Steps, verdicts, unknown words
  P->>A: Yes, that is the right flow
  A->>C: Confirm flow
  C->>C: Compare unmatched story words with unmatched code words
  C-->>A: Proposed: bulletin = Article (seen in 2 flows)
  A->>P: Is a bulletin an Article here?
  P->>A: Yes
  A->>C: Confirm term
```

When a flow or answer is accepted, the suggester:

1. takes the story words that nothing in the flow matched;
2. takes the code words from the flow's symbols that nothing in the story matched,
   leaving out words that are too common in the repository;
3. counts the pairs across all accepted paths;
4. proposes a pair only when it appears in at least two different accepted paths, or
   when a person states it directly;
5. shows at most three proposals at a time.

A flow the person had to correct by naming the entry point is the strongest signal,
because it records a real mismatch. The two-path minimum and the limit of three are
starting values to tune.

**Cold start.** A new workspace has no accepted flows, so the suggester has nothing to
learn from. The person's own agent can write a first draft from the README, the
documentation, type and route names, and past stories. It submits each term as a
proposal, with the text and symbols it came from. Cairn checks that the symbols
exist and that no confirmed term already claims the words. The LLM stays in the
agent, outside Cairn, and nothing applies until a person confirms it. A draft should
stay small, about 20 terms, so that someone will really review it.

### Saved paths when terms change

The first version already works this way, apart from the mapping in step 2 and the
recheck hash below. Saved paths store stems computed when they were accepted
(`tools_flow/path_cache.rs:657`). If only new queries used a new alias, old paths
would stop matching. So stored stems must not be the source of truth:

1. **Recompute on lookup.** Derive each path's stems from its saved original text with
   the current lexicon: the full story for flows, and the query for `explore` and
   `search` answers.
2. **Fall back for older flows.** A flow saved without its story keeps its stored
   stems, with single words mapped through the lexicon where possible.
3. **Use the same rule when saving.** Replacing an earlier path compares recomputed
   stems too (`tools_flow/path_cache.rs:619`).
4. **Rewrite nothing.** Retiring a term restores the earlier matching.

**Recheck needs one more field.** `cairn story --recheck` reports drift when a
criterion becomes "not found" (`tools_flow/confirmed.rs:396`). Confirming a term
could cause that with no code change. Each saved flow should therefore record a hash
of the lexicon it was judged with, and a recheck under a different lexicon should
report "vocabulary changed" separately from code drift.

### Staleness

Staleness is worked out when a term is read, not stored:

- every anchor resolves: healthy;
- some anchors are missing: still used, and the card lists what is missing;
- no anchor resolves: stale, and no longer used in matching.

Rules need a stricter check, because a rule can become wrong while its symbol still
exists. Each rule keeps a hash of the code it was confirmed against, as flow steps
already do (`tools_flow/story.rs:628`). When that code changes, the card marks the
rule "check again". The term's aliases keep working, since an edit to a function
rarely changes what people call it.

`cairn doctor` could list stale terms and any successor found by the existing lookup
(`tools_km/validate.rs:236`). A successor is suggested, never applied automatically.

### Commands and MCP

| Need | CLI | MCP |
|---|---|---|
| Check a story | `cairn story` (unchanged) | `trace_flow` with `story` (unchanged) |
| Find a term | `cairn term show <name>` | `search` with a new `scope=terms` |
| Propose | `cairn term add` | `record_memory` with a new `type=term`, always a proposal |
| Confirm, reject, retire | `cairn term review`, `cairn term retire` | none |

The MCP tool list is pinned at 19 tools
(`rust/crates/cairn-daemon/tests/daemon_tools.rs:13`), and
[ADR 0001](0001-ai-platform-architecture.md) decided not to widen it. This design
adds no tool. It does add one value to each of two parameters, which changes the tool
schemas, the documentation and any goldens that cover them. Confirming stays
CLI-only so that it is a separate, visible step.

### Failure behavior

| Situation | Behavior |
|---|---|
| No bundle or no terms | Same results as today |
| A term file cannot be read | Skip it, name it in a warning, continue |
| Two terms claim one word | Do not map it; report it as ambiguous |
| Read-only server | Terms are used; proposals are refused, like other writes |
| A term makes a result worse | `--no-terms` runs the check without them, for comparison |

No step calls an LLM, which keeps Cairn's rule that none sits in the query path
(`docs/adr/0001-ai-platform-architecture.md:9`).

## 6. Alternatives

| Option | Verdict | Reason |
|---|---|---|
| **A. Let the agent reword the story first** | Worth comparing in use | It needs no new storage. The agent is already an LLM and can read the code's names. It costs tokens each time, may vary between runs, and nothing is remembered. If it works as well as terms, prefer it. |
| **B. Improve only the route cache** | Not enough alone | It helps only stories similar to one already accepted. A lower threshold would also raise the risk of reusing the wrong flow. |
| **C. Rely on semantic search** | Not enough alone | The story pipeline compares stems and uses no embeddings. Similarity can suggest links, but it cannot know a company's private terms or explain a verdict. It remains a possible source of proposals. |
| **D. Extend the built-in synonym list** | Reject for business terms | Every workspace would share the same list, and one team's synonym is another team's mistake. |
| **E. Formal ontology with typed relations and inference** | Reject | It needs modelling and upkeep, and neither of the two jobs needs inference. |
| **F. Business term layer** | Preferred, starting small | Explainable, local, remembered, and built on existing parts. |

## 7. Risks and mitigations

| Risk | Mitigation |
|---|---|
| A wrong alias damages many story checks | Confirmation by a person, aliases never applied to code, "terms used" in every report, `--no-terms` |
| A term makes a missing rule look present, the worst error for this feature | "Terms used" in every report; the agent guidance says why it matters |
| Broader matching reuses the wrong saved flow | The benchmark checks that each reworded story reuses its own flow |
| Nobody has accepted flows yet, so nothing is learned | An agent-written first draft of about 20 terms, reviewed by a person |
| Too many poor suggestions | At least two accepted paths per suggestion, at most three shown, rejections remembered |
| Terms go stale and nobody maintains them | Learned from normal work, staleness computed on read, unused terms can be listed |
| A code word becomes too common to count as evidence | Warn at confirmation when a term covers more than 20% of symbol names |
| Private business language is exposed | Term files stay in the local knowledge bundle |
| The feature is not worth its cost | The first version is small, and section 8 says when to drop it |

## 8. Plan: build small, then improve from use

The first version of this document proposed measuring 20 real stories before writing
any code. That suits the full design. It is too heavy for a small version that has one
main user, runs locally and changes no result until a term is added.

### First version

- Term files, with `cairn term add`, `list` and `remove`.
- Story and query text reads a term's name and aliases as the code word.
- Saved paths are compared by their original text, so new terms apply to them.
- Every report lists the terms it used and the words the code does not contain.
- `--no-terms` runs a story without them, for comparison.
- An agent proposes a term and adds it only after the person agrees.
- `search`, `explore` and the Grep hook apply terms without being asked, and a short query
  that matches nothing says how to add one. The behavior lives in the tools, so an agent
  needs only a few lines of instructions.

The story benchmark now has a pass with the reworded stories
(`cargo xtask flow-bench`). It covers the six stories the rewording changes:

| Measure | Without terms | With 8 terms | Original wording |
|---|---|---|---|
| Criteria located | 14 | 16 | 16 |
| Saved flows reused | 1 of 6 | 6 of 6 | 6 of 6 |

The terms were written for these stories, so this proves that the mechanism works. It
does not show how much real stories gain.

### What use should tell us

| Signal | Next step |
|---|---|
| The same unknown words keep appearing | Suggest terms from accepted flows |
| Adding the first terms is tedious | An agent-written first draft (section 5, "Cold start") |
| People ask what a term means | A term card in the CLI and `search` |
| A word needs two meanings | Terms scoped to part of the code |
| Rules on a term go out of date | Rule hashes and "check again" |
| Product owners want an overview | A browsable map of terms and flows |

> **Drop the feature** if hardly any terms have been added after a few weeks of normal
> use, or if `--no-terms` gives equally good reports on real stories.

## 9. Open questions

1. **Name.** This document uses "business term" and `cairn term`, because "concept"
   already has two meanings in the code. "Ontology" promises more than this does.
   Is "term" right?
2. **Sharing.** Should term files be committed with the code by default, or stay
   local? Team sharing is out of scope, but the default affects privacy.
3. **Several repositories.** Terms are per workspace here. If two repositories in one
   workspace use a word differently, it is reported as ambiguous. Is that enough?
4. **Rules.** Should people write a term's rules, or should Cairn copy them from
   confirmed acceptance criteria?

## Sources

1. https://martinfowler.com/bliki/UbiquitousLanguage.html
2. https://martinfowler.com/bliki/BoundedContext.html
3. https://github.com/dev-cycles/contextive
4. https://docs.contextive.tech/community/guides/defining-terminology/
5. https://docs.datahub.com/docs/glossary/business-glossary
6. https://learn.microsoft.com/en-us/purview/unified-catalog-glossary-terms-create-manage
7. https://www.microsoft.com/en-us/research/publication/the-concept-assignment-problem-in-program-understanding/
8. https://www.elastic.co/docs/solutions/search/full-text/search-with-synonyms
9. https://github.com/NVIDIA/auto-ontology/blob/129d256cb66752eac755c3f27e671d3f87dc13d1/README.md
10. https://github.com/NVIDIA/auto-ontology/blob/129d256cb66752eac755c3f27e671d3f87dc13d1/docs/architecture.md
11. https://github.com/NVIDIA/auto-ontology/blob/129d256cb66752eac755c3f27e671d3f87dc13d1/auto_ontology/catalog/tests/test_reviewed_column_drift.py
12. https://arxiv.org/abs/2611.27734
