# Identity

Identity is the home of the `.me` protocol: a decentralized, local-first context-state standard for the agentic web.

The core idea is simple: instead of platforms owning a user's identity, preferences, memory, network graph, and operational context, the user keeps that state in an encrypted local `.me` file. AI agents can request narrowly scoped, ephemeral context from that local state bank, complete a task, and retain nothing afterward.

## Problem

The web is moving away from human-operated graphical interfaces and toward abstract AI agents that fetch data, execute tasks, and communicate with services directly. If the same large platforms control both the agent interface and the user's context data, user sovereignty collapses into another walled garden.

The `.me` protocol creates a user-owned identity and context layer for that future. Instead of trusting a platform with identity, preferences, memory, network graph, and operational context, the user keeps that state in an encrypted local `.me` file. AI agents request narrowly scoped, ephemeral context, complete a task, and retain nothing afterward.

A representative target interaction:

```text
Analyze my industry network, find three relevant founders,
and draft personalized outreach matching my writing tone from last week.
```

The `.me` client retrieves only the relevant network graph, writing-tone profile, and task constraints, packages them into a token-optimized payload, passes that payload to an agent, and then persists the final memory locally after execution.

## Architecture

The protocol is built from five core components:

- Local `.me` state bank: an encrypted, locally hosted vector knowledge graph and state ledger.
- Ambient interface: a universal hotkey, OS sidebar, terminal, or lightweight agent window for user intent.
- Context handshake: a zero-knowledge, narrowly scoped exchange that streams only task-relevant context.
- Stateless execution: external agents and APIs receive the minimum authorization and context required, then drop all session state.
- Local memory update: task results, preferences, and new facts are written back into the user's local state bank.

The local workspace is created at:

```text
~/.identity/
  identity.me/
    state.db
    vectors/
  transit.db
  capture.token
  logs/
```

The first implementation lives in [crates/identityd](crates/identityd), the local daemon core. It creates the Identity workspace, writes captured text into the SQLite transit buffer, captures bounded foreground-window context on Windows (including focused-control text, a message-based control-text fallback, and a narrow accessibility fallback), cleans and promotes local captures, and stores prototype `.me` memory vectors locally.

Captured content moves through a layered pipeline:

- Capture: loopback `/capture` endpoint, `capture-page` helpers, browser bookmarklets, foreground-window capture, and filesystem watching all feed the same SQLite transit buffer.
- Transit safety gate: every capture path shares one deterministic gate before persistence. Content is capped at 1MB, source labels at 2048 bytes, and secret, credential, payment-card, routing, and precise-location markers are rejected.
- At-rest protection: captured content, source labels, cleaned staging rows, and prototype `.me` semantic text fields are protected before SQLite persistence using the local user's Windows DPAPI boundary.
- Clean and promote: an idle-gated pipeline cleans captures and promotes them into prototype `.me` memory nodes with local embedding vectors.
- Memory graph: prototype `.me` memory nodes carry a stable UUIDv4-style `node_uid` and UTC ISO8601 `created_at_utc`/`last_accessed_utc` timestamps alongside compact internal SQLite row ids. Nodes are linked with weighted, decaying graph edges.
- Context handshake: on `Ctrl+Shift+I`, the context builder searches active project-profile memory plus the current window title, applies a deterministic freshness/source-diversity ranking pass, and copies a compact sanitized context block to the clipboard.

The context builder collapses repeated foreground-window title memories to one useful fact while letting distinct project/profile hits and eligible recent selected-page captures share the bounded context budget. Selected-page fallback is capped so it cannot monopolize fact slots, and one source domain cannot consume every slot on the first pass when another eligible domain is present. Ranking uses only local normalized text, source domain, and timestamps; it never calls a model or expands capture scope.

The Phase 3 feedback loop adds an explicit local delta write-back primitive (`agent-delta-*`) rather than an ambient watcher. Outcome text or reviewed candidate JSON passes the same safety gate plus an outbound security blacklist, is validated against a bounded local schema, and is written into `.me` memory through the existing embedding, vector-mirror, and at-rest protection path. After commit, a bounded deterministic reconciliation pass links outcomes to recent same-entity memories with `OUTCOME_FOR`/`UPDATED_BY` edges, links newer outcomes to older ones with `SUPERSEDES`/`SUPERSEDED_BY`, and records `ATTRIBUTE_CONFLICTS_WITH`/`ATTRIBUTE_REPLACED_BY` edges when same-entity outcomes change an attribute value.

For deeper architecture and product documents, see:

- [Coding Agent Specification](AGENTS.md)
- [Agent Constraints and Performance Budget](docs/agent-constraints-and-performance-budget.md)
- [System Map](docs/system-map.md)
- [Architecture and Product Manifesto](docs/manifesto.md)
- [Technical Challenges and Moats](docs/technical-challenges-and-moats.md)
- [Strategic Threat Vector Analysis](docs/strategic-threat-vector-analysis.md)
- [Local Vector Synthesis Architecture](docs/local-vector-synthesis-architecture.md)
- [Ephemeral Handshake Architecture](docs/ephemeral-handshake-architecture.md)
- [Bi-Directional State Synchronization Architecture](docs/bidirectional-state-synchronization-architecture.md)
- [Engineering Roadmap](docs/engineering-roadmap.md)
- [Go-To-Market Plan](docs/go-to-market-plan.md)

## Decisions

The implementation follows a set of explicit design principles and the engineering trade-offs that flow from them:

- Local sovereignty by default. State lives in the user's local `.me` workspace, not a platform.
- Zero-trust cloud assumptions. External agents and APIs receive the minimum authorization and context, then drop session state.
- Client-side synthesis using local models or WebGPU where possible.
- Protocol interoperability over platform lock-in. `node_uid` and ISO timestamps are the protocol-facing fields for future schema/interoperability work, while the compact SQLite row id remains the local graph join key for now.
- Headless, machine-to-machine operation rather than brittle UI automation.

Concrete decisions that follow from these principles:

- Lean default build. The default daemon uses a filesystem-backed vector blob store with SQLite fallback. The experimental LanceDB backend is feature-gated because the current Rust LanceDB stack requires a heavier native build toolchain (including `protoc`).
- Feature-gated ONNX Runtime. The real ONNX Runtime dependency is feature-gated so the default daemon stays lean and never downloads or copies native binaries. The default daemon uses a prototype hash embedding runtime until the local ONNX path is validated with a real model and runtime library.
- Explicit, dependency-free tokenizer boundary. The local WordPiece tokenizer validates a local `vocab.txt` and emits padded `input_ids`, `attention_mask`, and `token_type_ids` tensors without external dependencies.
- Vector-family safety. An existing non-empty hash-backed `.me` store stays hash-backed until an explicit local re-embedding migration exists; only empty stores may adopt a healthy ONNX manifest model id.
- Narrow capture surfaces. `/capture` requires the workspace-local token, accepts headers up to 16KB and bodies up to 1MB, and only accepts textual media types. Page URLs are stored only for `http://`/`https://` pages without query strings or fragments. Filesystem capture refuses broad or sensitive roots unless `--allow-unsafe-watch-root` is passed.
- Safer browser bridge. `browser-capture-clipboard-bookmarklet` never sends a network request and never handles the capture token inside page JavaScript; it copies only selected text, title, and URL into an `IDENTITY-PAGE-CAPTURE` clipboard envelope.
- Idle-gated, non-ambient write-back. The feedback loop is an explicit delta primitive, not a session watcher. Finance, health, legal-identity, and private-communication outcome markers fail closed before ledger setup unless `--allow-sensitive` is passed after review.
- Protocol-facing output discipline. Inspection commands report protocol-facing `node_id` values and bounded fields, never raw session logs, hashes, vector blobs, scores, or internal SQLite row ids.

## Results

The local daemon `identityd` is implemented and exercises the full local-first pipeline end to end. Implemented capabilities include:

- Workspace lifecycle: `init`, `doctor`, `repair-transit`, and `stats`, with read-only `--help`/`-h`/`help` before any workspace is opened or created.
- Local capture: loopback `/capture` server, `capture-page` (text/stdin/clipboard), browser bookmarklets, bounded foreground-window capture, and shutdown-aware filesystem watching on the native Windows event path.
- Clean/promote pipeline: `process-once`, `process-idle-once`, `promote-once`, `pipeline-once`, `pipeline-loop`, and a combined `daemon`/`start` orchestration with idle gating.
- Prototype `.me` memory: local embedding, vector mirror, `memory-list`, `memory-stats`, `memory-search`, `memory-export`, and protocol-shape validation/repair (`memory-protocol-health`, `repair-protocol-schema`, `repair-memory-vectors`).
- Memory graph: weighted edges with decay (`memory-graph-health`, `memory-edges-list`, `memory-edge-add`, `memory-edge-decay`).
- Agent feedback loop: `agent-delta-preview`, `agent-delta-schema`, `agent-delta-validate`, `agent-delta-commit`, plus rich bounded inspection (`agent-delta-list`, `agent-delta-show`, `agent-delta-stats`, `agent-delta-summary`, `agent-delta-edges`) with duplicate detection that reuses a stable local cleaned-event id.
- Hotkey context injection: `start`, `context-now`, project-profile selection, and a global `Ctrl+Shift+I` hotkey that copies a sanitized context block to the clipboard.
- Embedding readiness probes: `embedding-runtime-health`, `onnx-runtime-health`, `embedding-active-health`, `embedding-tokenizer-health`, `embedding-tokenize`, `embedding-onnx-run` (feature-gated), and `embedding-manifest-write`.
- At-rest protection: DPAPI protection for new rows plus `protect-at-rest` to migrate legacy plaintext development rows.

`doctor` is the Phase 1 readiness check. It reports raw queue/vector health, primary vector-mirror health, explicit Phase 1 markers, and a `phase1_foundation_completion_percent` score for the local-first foundation already implemented, along with the remaining blockers before Phase 1 can be considered complete. On Windows it reports process memory usage, idle-memory budget status, binary size and budget status (without a heavy measurement dependency), probes the current embedding path against the 200ms map-stage target, reports the configured ONNX artifact readiness marker, reports filesystem watch-root policy enforcement, reports each capture adapter status plus protected source-family counts, and reports whether any legacy plaintext fields still need `protect-at-rest`.

## Limitations

- Prototype embedding runtime. The default daemon uses a hash embedding runtime. The final ONNX/`ort` embedding path is the main Phase 1 runtime blocker and is not yet validated with a real local model and runtime library. Setting `IDENTITY_EMBEDDING_RUNTIME=onnx` lets the live engine attempt the local ONNX path during promotion and search, but it falls back to the hash runtime if ONNX is unavailable or misconfigured.
- Feature-gated heavy backends. The LanceDB backend and the real ONNX Runtime dependency are feature-gated; the lean default build does not exercise them.
- Windows-first. At-rest protection (DPAPI), foreground-window capture, the native filesystem watch path, and hotkey injection target Windows.
- Not an ambient watcher. The agent feedback loop is the smallest explicit write-back primitive for tested agent outcomes; it does not observe browser/API activity automatically. Automatic selected-page context fallback is limited to captures from the last 24 hours.
- Prototype protocol surface. `node_uid` and ISO timestamps are protocol-facing, but the compact SQLite row id is still the local graph join key, and the `.me` schema is pre-interoperability.

## Setup

Build and explore the daemon. `--help`, `-h`, and `help` print command help before opening or creating a workspace, so help inspection is read-only:

```powershell
cargo run -p identityd -- --help
cargo run -p identityd -- init
cargo run -p identityd -- --root C:\Temp\identity-dev doctor
```

Capture and inspect local context:

```powershell
cargo run -p identityd -- ingest --source manual --content "User prefers local-first systems."
cargo run -p identityd -- capture-active-window
cargo run -p identityd -- capture-page --title "Identity notes" --url "https://example.test/notes" --text "Selected page text to remember."
cargo run -p identityd -- capture-page --title "Identity notes" --url "https://example.test/notes" --stdin
cargo run -p identityd -- capture-page --from-clipboard
cargo run -p identityd -- capture-page --from-clipboard --promote-now
cargo run -p identityd -- browser-capture-bookmarklet
cargo run -p identityd -- browser-capture-clipboard-bookmarklet
cargo run -p identityd -- watch-active-window --interval-ms 1000
cargo run -p identityd -- list
cargo run -p identityd -- stats
cargo run -p identityd -- capture-sources
cargo run -p identityd -- doctor
cargo run -p identityd -- repair-transit
cargo run -p identityd -- protect-at-rest --limit 100
```

Run the clean/promote pipeline and daemon:

```powershell
cargo run -p identityd -- process-once --limit 10
cargo run -p identityd -- process-idle-once --limit 10 --idle-ms 5000
cargo run -p identityd -- pipeline-once --process-limit 10 --promote-limit 10 --idle-ms 5000
cargo run -p identityd -- pipeline-loop --process-limit 10 --promote-limit 10 --idle-ms 5000 --interval-ms 2000
cargo run -p identityd -- daemon --process-limit 10 --promote-limit 10 --idle-ms 5000 --interval-ms 2000
cargo run -p identityd -- daemon --watch-active-window --activity-interval-ms 1000
cargo run -p identityd -- daemon --watch-path C:\Users\finph\Documents --process-limit 10 --promote-limit 10
cargo run -p identityd -- cleaned-list --limit 10
cargo run -p identityd -- promote-once --limit 10
cargo run -p identityd -- redact-transit-content --limit 100
```

Inspect prototype `.me` memory and the memory graph:

```powershell
cargo run -p identityd -- memory-list --limit 10
cargo run -p identityd -- memory-stats
cargo run -p identityd -- memory-export --limit 3
cargo run -p identityd -- memory-protocol-health
cargo run -p identityd -- repair-protocol-schema --limit 100
cargo run -p identityd -- repair-memory-vectors --limit 100
cargo run -p identityd -- memory-search --query "local-first systems"
cargo run -p identityd -- memory-graph-health
cargo run -p identityd -- memory-edges-list --limit 10
cargo run -p identityd -- memory-edge-add --source-id 1 --target-id 2 --relationship RELATED_TO --weight 0.8
cargo run -p identityd -- memory-edge-decay --limit 100
cargo run -p identityd -- slice-preview --intent "draft outreach using local context"
cargo run -p identityd -- prompt-package --intent "draft outreach using local context" --prompt "Write the message."
```

Embedding runtime preflight. Set `IDENTITY_EMBEDDING_MODEL_PATH` to preflight a local `.onnx` artifact without loading it. The preflight expects a small adjacent manifest named `<model>.onnx.identity.json` with at least the current persisted vector shape:

```json
{
  "model_id": "minilm-l6-v2-local",
  "embedding_dim": 384
}
```

Use `embedding-manifest-write --model-path <file.onnx> --model-id <id>` to generate that sidecar locally (existing sidecars are left untouched unless `--force` is passed):

```powershell
cargo run -p identityd -- embedding-runtime-health
cargo run -p identityd -- onnx-runtime-health
cargo run -p identityd -- embedding-tokenizer-health --vocab-path C:\Models\vocab.txt
cargo run -p identityd -- embedding-tokenize --vocab-path C:\Models\vocab.txt --text "local private context"
cargo run -p identityd --features onnx-runtime -- embedding-onnx-run --model-path C:\Models\minilm.onnx --vocab-path C:\Models\vocab.txt --text "local private context"
cargo run -p identityd -- embedding-manifest-write --model-path C:\Models\minilm.onnx --model-id minilm-l6-v2-local
```

Optional heavy backends are feature-gated:

```powershell
cargo build --release -p identityd --features lancedb-backend
```

Use the agent feedback loop (`agent-delta-*`). Schema, validation, and preview run before workspace setup because they only inspect the candidate contract or user-provided text/JSON:

```powershell
cargo run -p identityd -- agent-delta-schema
cargo run -p identityd -- agent-delta-validate --candidate-json-stdin
cargo run -p identityd -- agent-delta-preview --source follow-up --text "Sent follow-up to Acme Capital. Confirmation reference: MSG-42"
cargo run -p identityd -- agent-delta-preview --candidate-json-stdin
cargo run -p identityd -- agent-delta-commit --source follow-up --text "Sent follow-up to Acme Capital. Confirmation reference: MSG-42"
cargo run -p identityd -- agent-delta-commit --candidate-json-stdin
cargo run -p identityd -- agent-delta-commit --json --source follow-up --text "Sent follow-up to Acme Capital. Confirmation reference: MSG-42"
cargo run -p identityd -- agent-delta-commit --source follow-up --allow-sensitive --text "Paid invoice for Acme Capital. Receipt reference: INV-42"
```

Finance, health, legal-identity, and private-communication outcome markers fail closed before ledger setup unless `--allow-sensitive` is passed after review. A reviewed candidate JSON round trip stays explicit and bounded:

```powershell
$candidate = @'
{
  "schema_version": 1,
  "source": "agent-delta:follow-up",
  "outcome_state": "SENT",
  "summary": "Sent the reviewed follow-up to Acme Capital.",
  "entities": ["Acme Capital"],
  "attributes": [
    { "key": "confirmation_reference", "value": "MSG-42" }
  ],
  "requires_review": false,
  "review_required_categories": []
}
'@
$candidate | cargo run -p identityd -- agent-delta-validate --candidate-json-stdin
$candidate | cargo run -p identityd -- agent-delta-commit --candidate-json-stdin --json
```

Inspect committed deltas with bounded, protocol-facing JSON. Limits are hard-capped at 100 rows, and node-id filters require a UUIDv4-shaped protocol node id:

```powershell
cargo run -p identityd -- agent-delta-list --limit 10
cargo run -p identityd -- agent-delta-list --review-only --limit 10
cargo run -p identityd -- agent-delta-list --review-category finance --limit 10
cargo run -p identityd -- agent-delta-list --source follow-up --limit 10
cargo run -p identityd -- agent-delta-list --entity "Acme Capital" --limit 10
cargo run -p identityd -- agent-delta-list --state paid --limit 10
cargo run -p identityd -- agent-delta-show --node-id <uuid>
cargo run -p identityd -- agent-delta-stats --limit 100
cargo run -p identityd -- agent-delta-summary --review-only --limit 100
cargo run -p identityd -- agent-delta-edges --limit 50
cargo run -p identityd -- agent-delta-edges --relationship OUTCOME_FOR --limit 50
cargo run -p identityd -- agent-delta-edges --review-category finance --source billing --state paid --relationship OUTCOME_FOR --limit 50
```

Phase 2 hotkey context injection. `start` is the simplest local context entrypoint: it runs the loopback capture server, idle-gated clean/promote pipeline, bounded foreground-window capture, and a global `Ctrl+Shift+I` hotkey that copies a compact sanitized context block to the clipboard:

```powershell
.\start-identity.cmd
.\start-identity-hidden.cmd
.\scripts\test-identity-hotkey.ps1
.\scripts\test-identity-page-capture.ps1
.\target\release\identityd.exe start
cargo run -p identityd -- context-now --preview
cargo run -p identityd -- context-now --copy
cargo run -p identityd -- context-now --preview --project tfl-central
cargo run -p identityd -- project-profile-list
cargo run -p identityd -- daemon --watch-active-window --hotkey --hotkey-combo "Ctrl+Shift+I"
cargo run -p identityd -- daemon --watch-active-window --hotkey --hotkey-combo "Ctrl+Shift+I" --paste-on-hotkey
```

`start-identity.cmd` runs the daemon visibly in the current terminal (closing the terminal stops the daemon); `start-identity-hidden.cmd` starts the same default daemon in a hidden background process. `daemon` is the lower-level Phase 1/2 orchestration entrypoint and can optionally add a shutdown-aware filesystem watcher (`--watch-path`), bounded foreground-window capture (`--watch-active-window`), and hotkey capture (`--hotkey`). On Windows, set `IDENTITYD_ENABLE_DEEP_ACTIVE_WINDOW_TEXT=1` only for local debugging of deeper UI Automation/MSAA text extraction.

Use the loopback capture endpoint directly. It listens on `127.0.0.1:8080`, requires the workspace-local token, accepts headers up to 16KB and bodies up to 1MB, and only accepts textual media types (`text/plain`, `text/html`, `text/markdown`, `application/json`, `application/x-ndjson`, `application/xml`, `application/xhtml+xml`):

```powershell
Invoke-RestMethod -Method Get -Uri http://127.0.0.1:8080/health
$token = Get-Content "$env:USERPROFILE\.identity\capture.token"
Invoke-RestMethod -Method Post -Uri http://127.0.0.1:8080/capture -Headers @{"X-Identity-Capture-Token"=$token} -ContentType "text/html" -Body "<html><body><h1>Hello Identity</h1><script>ignore()</script></body></html>"
```

For explicit browser/page context, prefer the safer clipboard bridge: `browser-capture-clipboard-bookmarklet` prints a tiny bookmarklet that copies only selected page text, title, and URL into an `IDENTITY-PAGE-CAPTURE` clipboard envelope without any network request or in-page token handling. Then run:

```powershell
$selection = Get-Clipboard
cargo run -p identityd -- capture-page --title "Identity notes" --url "https://example.test/notes" --text $selection
Get-Clipboard | cargo run -p identityd -- capture-page --title "Identity notes" --url "https://example.test/notes" --stdin
cargo run -p identityd -- capture-page --from-clipboard
cargo run -p identityd -- capture-page --from-clipboard --promote-now
```

`--from-clipboard` accepts only the `IDENTITY-PAGE-CAPTURE` envelope; for plain clipboard text, pipe through `--stdin` or pass `--text`. Add `--promote-now` to make the selected page available to the next hotkey context immediately without draining unrelated transit backlog.

`watch` uses Windows filesystem events by default; use `--poll` only as the conservative fallback. Filesystem capture refuses broad or sensitive roots such as the home directory, drive root, Identity workspace, `.ssh`, `.aws`, `.azure`, `.gnupg`, AppData, Windows, and Program Files unless `--allow-unsafe-watch-root` is passed for explicit local development:

```powershell
cargo run -p identityd -- serve
cargo run -p identityd -- watch --path C:\Users\finph\Documents
cargo run -p identityd -- watch --path C:\Users\finph\Documents --poll
```
