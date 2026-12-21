# Handoff

See [current evidence](CURRENT_STATE.md), [research](PRODUCT.md) and the [milestone checklist](superpowers/plans/2026-12-20-converge.md).

The Rust CLI shares discovery, planning and receipts with MCP. Read scan.rs, graph.rs, plan.rs, sessions.rs, runner.rs and store.rs in that order. Packages and transaction recovery have separate modules. SQLite migrations 001 and 002 cover plans and package operations. The operator grant store is deliberately outside the repository. The Compose and Kubernetes adapters invoke explicit native tools.

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features --locked -j 2 -- -D warnings
cargo test --locked --workspace --all-features -j 2
cargo build --release --locked -j 2
python3 scripts/bench-context.py target/release/converge --max-ms 500
```

Follow the [guide](guide.md#local-release-checks) for opt-in Docker and k3d checks. Keep credentials and test kubeconfigs outside this checkout. Review the platform checks and verify release attestations against the intended commit before publishing.
