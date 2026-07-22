# Notes for coding agents in this repo

Identity is a **local** context daemon (`crates/identityd`). User data stays on the machine; do not add “send full memory to the cloud” features by default.

## Keep

- Transit safety gate before persist (size caps, secret-ish markers fail closed).
- Narrow capture surfaces (token on `/capture`, text-ish media only).
- Explicit write-back (`agent-delta-*`), not ambient session spying.
- Default build lean: hash embeddings OK; ONNX/LanceDB stay feature-gated until real.

## Avoid

- Expanding capture to whole disks or browser passwords.
- Logging raw secrets, vector blobs, or full transit dumps in “help” output.
- Pretending the prototype hash embedding is production semantic search.

## Dev loop

```powershell
cargo run -p identityd -- --help
cargo run -p identityd -- doctor
cargo test -p identityd
```

Prefer small, testable changes over architecture rewrites.
