# Cairn: Query Decision Tree

A top-down "what's your question → which tool" map. Come here when the
condensed workflow in SKILL.md isn't enough to pick the right tool on the
first try. For the rationale behind each rule, see
`references/golden-rules.md`; for per-tool gotchas, see
`references/tool-behaviors.md`.

## The default path

For most questions — "how does X work", surveying an area, anything vague —
one call is enough:

```
explore(query)  →  done
```

`explore` aggregates word-search seeds, 1-hop
callers/callees, verbatim source spans, depth-2 blast radius, and ambiguous
dispatch hops into a single answer. See Rule 2 in `golden-rules.md`.

## When explore isn't enough (escalation triggers)

`explore` makes three trade-offs by design. Each one has a specific
escalation tool:

| explore's limit | You need... | Escalate to |
|-----------------|-------------|-------------|
| Blast radius is **depth-2 only** | Recursive callers (breaking change) | `impact_analysis(name)` (+ `cross_repo_deps(repo)` across repos, Rule 9) |
| Neighborhood is **unordered** | Execution order (what runs when) | `trace_flow(entry)` |
| Knowledge is **linked or word-matched** entries only | Why/decisions/tribal knowledge | `search(query, scope="memory")` or `search(query, scope="docs")` |
| Seeds are symbols, not a **feature** | The flow a story or requirement describes, checked against its criteria | `trace_flow(story=...)` |
| Code is matched **by words**, not by meaning | A synonym or paraphrase of what the code says | `search(query)`: documents and memories also match by meaning and may name the code's words |

These are additive — call them *after* `explore` to go deeper, not instead
of it. `explore` already gave you the seed names and file locations the
escalation tools need.

## Full decision tree

```
What's your question?
│
├─ "How does X work" / surveying / vague
│    │
│    ▼
│  explore(query)                         ← THE DEFAULT (one call)
│    │
│    ├─ Enough? → done (most common)
│    │
│    ├─ Need recursive blast radius?
│    │    └→ impact_analysis(seed)       (+ cross_repo_deps if several repos, Rule 9)
│    │
│    ├─ Need ordered execution chain?
│    │    └→ trace_flow(entry)                               [downward]
│    │
│    ├─ Need WHY / decisions?
│    │    └→ search(query, scope="memory")  or  search(query, scope="docs")
│    │
│    └─ explore returned thin?
│         ├→ search(pattern, scope="code")                  [more code hits]    [Rule 3]
│         └→ search(query)                  [every layer; docs and memory by meaning too]
│
├─ "Where is X defined" (exact or partial name)
│    └→ find_definition(name)
│         └→ nothing? search("*X*", scope="code", mode="keyword")   [Rule 1]
│
├─ "Who calls X" / "what breaks if I change X"
│    ├─ Default:    explore("X")    ← callers with source, depth-2 blast radius
│    ├─ One hop:    get_callers(name)                        [precise]
│    └─ Recursive:  impact_analysis(name)                    [Rule 6]
│         └─ Several repos indexed? + cross_repo_deps(repo)   [Rule 9]
│         └─ Name might be common? qualified name, strict=true [Rule 6]
│
├─ "Does the code match this story / requirement?" (pasted, or a file the user names)
│    └→ trace_flow(story="<story text with acceptance criteria>")
│         ├─ Wrong entry? re-run with entry_id from "Other candidates"
│         ├─ NOT FOUND criterion → read the evidence-free steps, it is a likely gap
│         ├─ unclear criterion → open the cited step before deciding
│         └─ User agrees with the flow → record_memory(type="flow", body=<story>)
│              (a "Cached:" line on a later run names the confirmed flow it reused)
│
├─ "What does X do when it runs"
│    ├─ One hop:    get_callees(name)                        [precise]
│    └─ Full chain:  trace_flow(entry)                       [ordered]
│
├─ "Why did we choose..." / past decisions
│    └→ search(query, scope="memory")    [symbol/title-keyed]
│
├─ "What do the docs / specs say about X"
│    └→ search(query, scope="docs")
│         └→ wiki_read(page, section) on a passage hit       [page id + heading path]
│
├─ "Which documents or decisions belong to X?"
│    └→ explore("X")                       ← Knowledge part (also in impact_analysis)
│         └─ every neighbour of one entry: cairn knowledge related ENTRY
│
├─ "Link these documents and decisions"
│    └→ cairn knowledge suggest → cairn knowledge suggest --from FILE
│         └─ cairn knowledge review: the user decides what is accepted or dropped
│
├─ "Where is the business rule for X?"
│    └→ explore("<code words from the rule>")      (words, not the whole question)
│         └─ no hit holds the check? search(other words, scope="code"), then read the cited line
│
└─ Business change, PO view ("what does story Y touch", "impact of changing X")
     ├─ Story text in hand → trace_flow(story=...)
     └─ A symbol named     → impact_analysis(name)
```

## Precise rows and name matches

`get_callers`, `get_callees` and `impact_analysis` answer with **precise**
rows: edges the resolver pinned to exactly one definition.

```
nothing precise found?
   │
   ├─ get_callers / get_callees  → name matches show by themselves; verify each  [Rule 8]
   └─ impact_analysis            → never adds them: run get_callers              [Rule 8]
```

| Precise rows | Name matches |
|--------------|--------------|
| Refactoring / signature changes | Dead-code checks |
| Blast radius (ground truth) | Call sites the resolver could not pin |

**Empty precise ≠ "no callers"** — it means "no *resolvable* callers."

## Before an edit

```
explore(symbol)                       ← source, callers/callees, depth-2 blast radius
  └ public signature or contract changes, blast radius wider than explore named?
       get_callers(names=[...])        ← the next hop, by name           [Rule 1]
       impact_analysis(symbol)         ← count per depth + tests         [Rule 6]
         └ several repos indexed? cross_repo_deps(repo)                  [Rule 9]
```

`search("<symbol>", scope="memory")` adds the memories about it; reach for them
when `explore` left the "why" open.
