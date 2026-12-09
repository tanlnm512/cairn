# ADR 0001: AI-platform architecture around cairn

← [Architecture](../architecture.md)

Status: proposed

## Context

Cairn is local, verifiable code memory for AI coding agents. No LLM sits in the
query path: retrieval is FTS5/BM25 plus dense vectors over a SQLite `.kg`
store, durable knowledge lives in an OKF bundle, and LLM-quality synthesis runs
off-path through a task queue that writes only through a deterministic critic
gate. It is reached through an MCP daemon (Streamable HTTP, bearer-key auth
required on non-loopback binds), a CLI and a loopback dashboard. Two contracts
constrain any extension:

- The module registry (`docs/modules/modules.json`) is gated by
  `cargo xtask module-map --check`.
- The MCP tool surface is pinned: the daemon tests assert the exact list of 24
  tools (`rust/crates/cairn-daemon/tests/daemon_tools.rs`) and goldens under
  `rust/golden/` pin tool and CLI output.

The question is how cairn fits a wider AI platform: more agents, more roles,
possibly more MCP servers and more users.

## Options

### A. Cairn stays the context substrate, with thin extensions

Add composite tools only where evidence shows agents chain the same calls,
add role-scoped allowlists, and add no new tools otherwise. Agent roles and
orchestration stay in the client harness.

- Pro: preserves the pinned surface, the verification contract and the
  single-writer runtime model.
- Con: no central auth, routing or audit beyond the existing bearer key and
  `tool_metrics` telemetry.

### B. Cairn behind an MCP gateway

A gateway (for example https://github.com/docker/mcp-gateway, which routes AI
clients to MCP servers and offers per-profile tool allowlists, logging and
call tracing, and OAuth flows for upstream services) fronts cairn and other
servers. Client authentication and per-role scoping are not described there
(unverified for other gateways).

- Pro: routing, tracing and allowlists live outside cairn; cairn stays unchanged.
- Con: another moving part and another trust boundary. Not worth it with one
  MCP server and one developer.

### C. Shared context service with a supervisor/advisor tier

An orchestrator-workers design (see
https://www.anthropic.com/engineering/building-effective-agents) where a
supervisor or advisor tier reads and writes shared context.

- Anthropic's multi-agent research write-up states that multi-agent systems
  use about 15x more tokens than chats (single agents about 4x), so they suit
  only high-value tasks
  (https://www.anthropic.com/engineering/built-multi-agent-research-system).
- The same write-up says most coding tasks have fewer parallelizable parts than
  research, and that domains where all agents must share the same context are
  not a good fit today. That makes coding work a weak fit for parallel workers.
- Needs multi-writer memory semantics cairn does not have: one writer at a
  time under `build_lock`, and memory with bi-temporal validity but no
  concurrent-merge rules.

## Decision

1. Adopt A now.
2. Adopt B only on a trigger: a second MCP server enters the same client
   configuration, or more than one user needs the same daemon.
3. Treat C as an experiment layered on B, not a cairn feature.
4. Do not widen the tool surface. Apply the principles of
   https://www.anthropic.com/engineering/writing-tools-for-agents:
   - few high-impact tools rather than one per endpoint;
   - consistent namespacing;
   - concise and detailed response modes;
   - prune on evidence: `cairn metrics --unused` reports tools that agents do
     not call, and is the input to any removal or merge.
5. Supervisor and advisor roles live in the client harness. Cairn exposes
   verified facts; it does not host agents.

## Consequences

- No code change is required by this ADR.
- Any tool addition or removal is a deliberate change to the pinned list, its
  goldens and `docs/mcp-tools.md`, backed by metrics evidence or a recorded
  safety or redundancy rationale.
- Auth stays the existing bearer key until trigger B fires.

## Open questions

- Single developer or team: are loopback bearer keys enough, or does an HTTP
  MCP deployment need OAuth 2.1 (an IETF draft in that spec revision) with protected-resource
  metadata (RFC 9728)? The MCP authorization spec
  (https://modelcontextprotocol.io/specification/2025-06-18/basic/authorization)
  makes authorization optional, says HTTP transports SHOULD follow it, and
  says STDIO implementations should instead take credentials from the
  environment.
- Which roles need write access to memory and knowledge, and where does the
  allowlist live: client config, gateway, or cairn?
- How does a goldens-pinned tool contract version when a composite tool or an
  allowlist changes the surface?
- Does an advisor tier need an LLM inside cairn? That conflicts with the
  verification contract and would have to stay behind the task queue and
  critic gate.

## Sources

- https://www.anthropic.com/engineering/writing-tools-for-agents
- https://www.anthropic.com/engineering/built-multi-agent-research-system
- https://www.anthropic.com/engineering/building-effective-agents
- https://modelcontextprotocol.io/specification/2025-06-18/basic/authorization
- https://github.com/docker/mcp-gateway
