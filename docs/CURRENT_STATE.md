# Converge 0.5.0 verification

The [CI workflow](https://github.com/desenyon/converge/actions/workflows/ci.yml) checks Linux, macOS and Windows before preparing attested packages. The CLI response schema is versioned independently at `2.0.0`.

## Local verification

- On Apple Silicon macOS, 45 default tests passed with Rust 1.96. Strict Clippy, rustfmt and rustdoc passed. LLVM coverage reported 74.4% line coverage. Docker Compose and Kubernetes each have an additional opt-in live test.
- All five JSON recipes passed on a two-project fixture. Each receipt was reopened by event reference. Tests cover unsupported client versions, invalid event data, replay across processes, competing claims, owner termination, expiration and affected versus full checks.
- Package tests restored existing files and empty projects across ten simulated process interruption points each. A separate process test killed the parent during actual uv sync and resumed with undo. These tests address interrupted processes, not filesystem power loss.
- Live Compose checks used two concurrent Python stacks with the same declared name, a SQLite health check, a dependent HTTP service, dynamic loopback endpoints and isolated volumes. A broken health check failed and an unrelated volume survived cleanup.
- On disposable k3d, a revision change invalidated an approval. A valid Deployment image rollout passed, a deliberately unavailable image triggered verified rollback, and an unprivileged service account was denied. Only existing Deployment image changes are implemented.
- With 10,001 files and warm caches, median context latency dropped from 61.51 to 58.14 ms with identical 514-byte JSON. Listing a saved plan dropped from 59.45 to 3.96 ms by reading local state directly. Each measurement used 17 fresh release processes on Apple Silicon, alternating the previous and current build. The fixture has one Python manifest and 10,000 small modules.
- Cargo Audit, Cargo Deny and Cargo Machete checked the dependency graph. Cargo Deny accepts the [MIT License](../LICENSE) without a project-specific exception.

## Operational limits

- A copy isolates ordinary build outputs. Project commands can still access external files and the network. Package rollback covers the manifest, lock and managed environment. It cannot restore external side effects. Keep private backups and the original checkout path and executable until undo is no longer needed.
- Plans are serial internally. Separate plans can overlap with different project claims. Port claims coordinate local Converge runs in a checkout. Other programs can race to use the same port. A forced kill releases process locks but may leave temporary files or Docker resources.
- Impact is advisory. It follows directory ownership, declared package names, explicit Cargo membership, runtime and environment declarations and Compose references. Shared code and dynamic dependencies can be missed. All plan IDs still bind the full scanned tree. External runtime versions and remote systems can change within the 24-hour receipt lifetime.
- MCP execution requires a local, single-use offline grant. The server cannot mutate host package state or operate infrastructure. Live Compose and cluster commands require trusted input. The CLI cannot apply changes to production clusters.
