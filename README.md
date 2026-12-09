# Identity

I got annoyed at the idea that every AI tool needs my whole life in their cloud, so I started building a **local** context daemon.

Identity stores notes and window/page captures on your machine (encrypted at rest on Windows), turns them into a small local memory graph, and can copy a **narrow** context block to the clipboard when you hit a hotkey — instead of dumping everything into a chat.

This is a Windows-first **prototype**. Not a finished protocol product. Not a startup pitch deck.

## What works today

Rust daemon `identityd` in `crates/identityd`:

- Workspace under `~/.identity/` (SQLite transit buffer + local vectors)  
- Capture: loopback `/capture`, page helpers, bookmarklets, foreground window, optional folder watch  
- Safety gate before save (size caps, secret/card-ish markers rejected)  
- Clean → promote into local memory nodes + simple graph edges  
- Search / export / `doctor` health checks  
- `Ctrl+Shift+I` style context injection (sanitized clipboard block)  
- Explicit agent “delta” write-back commands (not an ambient spy)

The default embedding is a **prototype hash embedding**. The opt-in ONNX path uses MiniLM's attention mask when averaging token vectors for promotion and search. Existing ONNX workspaces rebuild their vectors on first open with the matching model. [Verification and upgrade instructions](docs/local-vector-synthesis-architecture.md#real-model-onnx-check)

## Quick start

```powershell
cargo run -p identityd -- --help
cargo run -p identityd -- init
cargo run -p identityd -- doctor
```

Ingest something and look around:

```powershell
cargo run -p identityd -- ingest --source manual --content "I care about local-first systems."
cargo run -p identityd -- process-once --limit 10
cargo run -p identityd -- promote-once --limit 10
cargo run -p identityd -- memory-list --limit 10
cargo run -p identityd -- memory-search --query "local-first"
```

Start the loop (when you want it running):

```powershell
cargo run -p identityd -- daemon --process-limit 10 --promote-limit 10 --idle-ms 5000 --interval-ms 2000
```

Or use `start-identity.cmd` / `start-identity-hidden.cmd` on Windows.

To try explicit agent write-back in a temporary workspace, run the [reviewed outcome example](docs/bidirectional-state-synchronization-architecture.md#run-the-write-back-example).

## Layout

| Path | What |
|------|------|
| `crates/identityd` | daemon CLI + pipeline |
| `docs/system-map.md` | how the pieces fit |
| `docs/*-architecture.md` | design notes for subsystems |
| `AGENTS.md` | notes for coding agents working in this repo |

## Honest limits

- Prototype embeddings (hash) by default — not production semantic quality.  
- Windows-first (DPAPI, window capture, hotkeys).  
- Not a zero-knowledge crypto paper; “narrow context” means best-effort scoping + gates.  
- Schema is still pre-interoperability.

Useful deep dives if you want them: [system map](docs/system-map.md), [local vector notes](docs/local-vector-synthesis-architecture.md), [handshake notes](docs/ephemeral-handshake-architecture.md).

If you think the design is wrong, tell me. That’s the point of putting it in public.
