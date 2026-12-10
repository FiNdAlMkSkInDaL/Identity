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

## Where development stands

The Windows prototype now demonstrates the full local loop. It retrieves project memory, copies a context block on demand and picks up a correction after you review and commit it. The earlier record stays readable by ID. [Original roadmap](https://github.com/FiNdAlMkSkInDaL/Identity/blob/18e114a4f2093dfd93c9ea3bd5b78e77ac93d800/docs/engineering-roadmap.md) · [Correction and recall check](docs/bidirectional-state-synchronization-architecture.md#recall-the-latest-reviewed-update)

We replayed Identity's own MiniLM pooling change across two agent sessions in a temporary workspace. The first recorded the old pooling rule and its 384-dimensional output, then updated only the pooling rule. A fresh session used `prompt-package` to answer how MiniLM pools tokens and what width it returns. It got the attention-mask mean and the original width from one fact, without opening the source. A Windows clipboard limit in the same workspace appeared only when queried separately. [Pooling change](https://github.com/FiNdAlMkSkInDaL/Identity/commit/674c7d75ec245283a5e631e8403dca1b1ce45f96)

We tried the Windows hotkey with 22 notes from this repository’s commits and docs, using the default hash embeddings. In the same editor window, the first question asked how to build the older ONNX daemon. The next asked what the verifier compares. Searching by profile and window title returned the same three facts twice. Including the focused question put the relevant note first both times. A fresh agent could give the exact revision and build command, then explain the 384-float comparison, from the copied blocks alone. [ONNX verification guide](docs/local-vector-synthesis-architecture.md#real-model-onnx-check)

Remote attestation stays on the research list until a specific endpoint requires it.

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

On Windows, leave this running in a terminal to enable the hotkey.

```powershell
cargo run --locked -p identityd -- daemon --hotkey
```

For project-specific facts and guardrails, edit the example profile in `~/.identity/projects.json` to match your window title and search terms. Focus that window and press `Ctrl+Shift+I` to copy its context. This command reads the foreground window on demand. Press `Ctrl+C` in the daemon terminal to stop it.

The Windows launchers also capture foreground-window activity periodically. To use them, first run `cargo build --locked --release -p identityd --target-dir target`, then run `.\start-identity.cmd` for visible logs or `.\start-identity-hidden.cmd` to start it hidden.

To turn a local task's multiline output into a reviewed memory update in a temporary workspace, run the [write-back example](docs/bidirectional-state-synchronization-architecture.md#run-the-write-back-example).

### Check project context on the Windows clipboard

Phase 2 calls for a hotkey that picks a project from the active window and copies that project's guardrails and relevant memories. [Original MVP success criteria](https://github.com/FiNdAlMkSkInDaL/Identity/blob/18e114a4f2093dfd93c9ea3bd5b78e77ac93d800/docs/engineering-roadmap.md#6-mvp-success-criteria)

Run these commands from the repository root on an interactive Windows desktop with an empty or plain-text clipboard and `Ctrl+Shift+I` available.

```powershell
cargo build --locked --release -p identityd --target-dir target
.\scripts\test-identity-hotkey.ps1
```

The [hotkey check](scripts/test-identity-hotkey.ps1) seeds two profiles and two notes in a temporary workspace. It activates a test editor and presses the real hotkey under three window titles. Orchard Annex and Orchard North must each copy their own guardrail and note. Orchard South must match neither profile and return no facts from the fixture. The check restores the original clipboard text if the test's copy is still current.

With Microsoft Edge installed, this command checks the roadmap's editor, terminal, and browser cases together.

```powershell
.\scripts\test-identity-hotkey.ps1 -CheckApplications
```

This run checks ordinary and password text boxes in the editor, then opens a dedicated Command Prompt and a local HTML page in a temporary Edge profile. Leave the test windows in the foreground as they appear. For each application the script verifies the active window title and owning process in the copied block. The terminal must return the Annex guardrail and note, and Edge must return North's.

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
