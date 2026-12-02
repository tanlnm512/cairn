# Deployment: HTTP serving

← [README](../README.md)

Read this when you want to serve one cairn store to MCP clients over HTTP —
locally, across a network, or from a container.

![The daemon lifecycle: not running, starting, serving, unhealthy and restarting, and the transitions cairn connect takes between them](diagrams/daemon-lifecycle.svg)

`cairn serve` runs the MCP daemon: the full tool registry over Streamable
HTTP with bearer-key auth, read-write by default. The stdio and SSE
transports are gone — stdio/SSE-specific options (including any
`--transport` value) exit non-zero with a message naming the HTTP
replacement. `cairn connect` ensures the daemon is running and prints its
URL, and `cairn doctor`'s `daemon` check reports what is serving.

## Serve surface

All flags below work on both `cairn serve` and `cairn serve run`:

| Flag | Contract |
|---|---|
| `--host` | bind address, default `127.0.0.1` (loopback) |
| `--port` | listen port, default `9876` |
| `--db` | store path, default the central store |
| `--api-key` | bearer key; takes precedence over the `CAIRN_MCP_API_KEY` environment variable |
| `--read-only` | the daemon is read-write by default; `--read-only` opens the store read-only so the write tools cannot land |
| `--read-write` | open the store read-write (the default) |
| `--allow-writes` | allow the write tools on a keyless daemon |
| `--compact` | omit `outputSchema` and `structuredContent` duplication to save wire tokens |

`cairn serve start\|stop\|status\|restart` manage the daemon — the macOS
launchd LaunchAgent (the plist execs the `cairn` binary), or a daemonized
background process elsewhere. `serve start` and `serve restart` take
`--db`, `--read-only`, `--read-write` and `--compact`; `serve stop` and
`serve status` take `--host` and `--port`. `cairn connect` is the lighter entrypoint: it
starts the daemon on first dial and reuses a healthy one (its reuse-guard
reads `/healthz`, and reuses only a daemon that serves the same store —
one serving another store is reported with its `store_id`). `--host` and
`--port` are optional on `connect`: without them it dials the default bind.
A start that loads but never turns healthy unloads the
launchd job before failing, so a broken daemon is not respawned by KeepAlive;
a wedged job from an older crash loop clears with `cairn serve stop` (or
`launchctl unload ~/Library/LaunchAgents/dev.cairn.mcp.plist`) before the
next start. `launchctl unload` sends SIGTERM: the daemon drains in-flight
calls and bundle writes for up to 5s before exiting (SIGINT behaves the
same). `serve status` and `connect` exit 1 when `/healthz` does not answer
200 with `{"status": "ok"}`; `serve stop` is durable — it removes the
LaunchAgent plist once the job is unloaded, and a stop that cannot unload
the job leaves the plist in place.

A daemon on a non-default bind is managed separately: its launchd label,
plist, pidfile and locks carry the bind (`dev.cairn.mcp.<suffix>.plist`,
`mcp-daemon-<suffix>.pid`), so daemons on several ports coexist, and
`cairn uninstall --full` stops each one this `CAIRN_HOME` manages. The
plist and the pidfile are written with owner-only permissions; under
launchd, launchd creates the daemon log with the user's default
permissions.

## Key policy

- The key resolves from the `--api-key` flag, else the `CAIRN_MCP_API_KEY`
  environment variable, else the key `cairn init` persisted under
  `CAIRN_HOME`; the flag wins. An empty `--api-key ""` counts as no key.
- `cairn init` generates and persists a key once under `CAIRN_HOME`;
  generated client configs embed it, and it stays dormant while the loopback
  daemon runs keyless.
- `--read-only` / `--read-write` set the store mode; without either,
  `CAIRN_READ_ONLY` does, and an unset variable leaves the daemon
  read-write. A read-only daemon refuses `record_memory` and
  `wiki_generate` before touching the store or the bundle.
- Keyless operation is allowed only on loopback binds. A non-loopback
  `--host` without a key refuses to start with a clear error (exit code 1,
  before binding). `cairn connect` and `cairn serve restart` resolve the key
  the same way (explicit > env > the init-persisted key) and refuse a keyless
  non-loopback start before writing any launchd plist, so a misconfigured
  remote bind fails once with a message instead of crash-looping under
  KeepAlive.
- Keyless loopback serves without the auth middleware and behind the
  Host-header gate.
- A keyless daemon refuses the six write tools (`record_memory`,
  `knowledge_add`, `knowledge_delete`, `knowledge_status`, `generate_flow`,
  `wiki_generate`) unless it was started with `--allow-writes`;
  `cairn connect` and `cairn serve restart` start it with writes allowed.
- Prefer `CAIRN_MCP_API_KEY` over `--api-key`: the flag is visible in
  process listings (`ps`). The key never appears in cairn's logs or boot
  errors.

## Bind classes and transport security

| Bind | Host-header (DNS-rebinding) gate | Key required |
|---|---|---|
| `127.0.0.1` (default) | on: a loopback allowlist — the bound address, `localhost`, and loopback IP literals, each on the bound port | no |
| specific non-loopback host | off — the bearer key is the gate | yes |
| wildcard (`0.0.0.0`, `::`) | off — the bearer key is the gate | yes |

A keyed daemon does not check `Host`: networked deployments reach it through
hostnames it cannot enumerate, and the browser a rebinding page runs in has
no key — the bearer credential is the gate.

Operators who need Host-header filtering in front of a keyed bind can
put a reverse proxy there.

## Version handshake and single store

`/healthz` carries the serving binary's `version` and a `store_id` identity
hash of the store file. `cairn connect` reuses a healthy daemon only when the
store identity matches its own and the version is current — a daemon running
an old binary is stopped and replaced on the next connect. One daemon serves
exactly one store: a daemon bound to a foreign workspace's store is refused,
never adopted.

## Health probe

`GET /healthz` requires no auth and returns HTTP 200 with a bounded JSON
payload:

```json
{"status": "ok", "store_reachable": true, "read_only": false,
 "degradations": 0, "db": "store.kg", "store_id": "…",
 "uptime_seconds": 41.5, "impl": "rust", "version": "…"}
```

`status` is `unhealthy` when the store is unreachable (still HTTP 200);
`degradations` counts degraded subsystem probes. `db` is the full store path
only for a request that presents the bearer key; every other caller sees the
file name (`store_id` is the identity hash those callers compare instead).

## Local serving (loopback, keyless)

```
cairn connect   # or: cairn serve
```

MCP clients connect to `http://127.0.0.1:9876/mcp` with no auth header.

## Networked serving (key required)

```
CAIRN_MCP_API_KEY=<key> cairn serve --host 0.0.0.0
```

Clients connect to `http://<host>:9876/mcp` and send
`Authorization: Bearer <key>` on every request except `GET /healthz`.

cairn does not terminate TLS — front it with a reverse proxy for HTTPS and
proxy to the plain-HTTP listener.

## Container serving

Two image shapes serve the same store contract.

**Static binary image** — the Linux release tarballs are musl-static, so a
minimal base image suffices:

```
FROM alpine:3.20
ARG CAIRN_VERSION
ADD "https://github.com/tanlnm512/cairn/releases/download/v${CAIRN_VERSION}/cairn-cli-${CAIRN_VERSION}-x86_64-unknown-linux-musl.tar.gz" /tmp/
RUN tar -xzf /tmp/cairn-cli-*.tar.gz -C /usr/local/bin && rm -rf /tmp/cairn-cli-*
ENV CAIRN_HOME=/data
RUN adduser -D -u 1000 cairn && mkdir -p /data && chown cairn /data
VOLUME /data
USER cairn
EXPOSE 9876
HEALTHCHECK --interval=30s --timeout=5s --start-period=5s --retries=3 \
    CMD ["wget", "-qO-", "http://127.0.0.1:9876/healthz"]
ENTRYPOINT ["cairn", "serve", "--host", "0.0.0.0"]
```

**The checked-in Dockerfile** builds the binary from the `rust/` workspace
in a `rust` build stage and ships it alone on `debian:bookworm-slim`:

```
docker build -t cairn .
docker run -d --name cairn -p 9876:9876 \
  -e CAIRN_MCP_API_KEY=<key> \
  -v cairn-data:/data \
  cairn
```

The image runs as a dedicated non-root user, its entrypoint is
`cairn serve --host 0.0.0.0` with `CAIRN_HOME=/data` and `EXPOSE 9876`, and
its `HEALTHCHECK` curls `/healthz`. The key comes from the environment: a
keyless container on the wildcard entrypoint exits nonzero at boot instead
of serving unprotected.

- The store lives under `CAIRN_HOME=/data`; mount a **local** volume, or
  point `CAIRN_DB` / `CAIRN_KNOWLEDGE` at existing store files. Never mount
  the store over NFS or another network filesystem — SQLite corrupts under
  multi-host access.
- The container serves plain HTTP on 9876; terminate TLS at a reverse proxy
  in front of it.
- Check readiness with `curl -f http://localhost:9876/healthz`.

## Pen-test checklist

- [ ] Default bind: `cairn serve` with no `--host` listens on `127.0.0.1` only.
- [ ] Refuse-to-start: a non-loopback `--host` without a key exits nonzero before binding.
- [ ] Auth gate: a missing or wrong `Authorization: Bearer` credential is rejected (401) on every endpoint except `GET /healthz`, before any store access.
- [ ] Exempt set: `/healthz` is the only unauthenticated path.
- [ ] Host header: on the default loopback bind a keyless daemon rejects a forged, missing, or portless `Host` with 403; on non-loopback and wildcard binds there is no Host check and the key is the gate — confirm every unauthenticated request is rejected.
- [ ] Secret hygiene: no key material in logs, boot errors, or process listings.
- [ ] Health payload: `/healthz` exposes nothing beyond `status`, `store_reachable`, `read_only`, `degradations`, `db`, `store_id`, `uptime_seconds`, `impl`, `version` — and `db` is the full store path only for bearer-authenticated requests (the file name otherwise).
- [ ] Storage: the store sits on a local volume, never a network filesystem.
- [ ] TLS: plaintext HTTP never leaves the host unproxied.
