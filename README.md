![Converge — local-first CLI and MCP server](docs/assets/converge.svg)

<div align="center">

**A local repository manager for coding agents.**

[Download 0.5.0](https://github.com/desenyon/converge/releases/tag/v0.5.0) · [Guide](docs/guide.md) · [Recipes](examples) · [MCP tools](docs/guide.md#agent-integration) · [CI](https://github.com/desenyon/converge/actions/workflows/ci.yml)

</div>

Converge gives an agent a compact map of a checkout, a plan it can save, and evidence of what actually ran. A second agent can pick up the same plan, see what changed and continue from the next valid step.

```sh
converge context . --json                  # Find projects, locks and services
converge impact . redis                    # Trace a dependency across projects
converge plan . --goal update --then test  # Preview a lock update and its tests
```

All three commands work offline without running project code or writing to the checkout.

## Install

| Platform | Portable archive |
| --- | --- |
| macOS · Apple Silicon | [converge-0.5.0-darwin-arm64.zip](https://github.com/desenyon/converge/releases/download/v0.5.0/converge-0.5.0-darwin-arm64.zip) |
| Linux · x86-64 | [converge-0.5.0-linux-x86_64.zip](https://github.com/desenyon/converge/releases/download/v0.5.0/converge-0.5.0-linux-x86_64.zip) |
| Windows · x64 | [converge-0.5.0-windows-amd64.zip](https://github.com/desenyon/converge/releases/download/v0.5.0/converge-0.5.0-windows-amd64.zip) |

Verify the archive with GitHub CLI or compare its SHA-256 digest with [SHA256SUMS](https://github.com/desenyon/converge/releases/download/v0.5.0/SHA256SUMS). Extract it and put the executable on your `PATH`.

```sh
gh attestation verify converge-0.5.0-darwin-arm64.zip -R desenyon/converge
converge --version
```

<details>
<summary>Build from source with Rust 1.96</summary>

```sh
git clone --branch v0.5.0 https://github.com/desenyon/converge.git
cd converge
cargo build --release --locked
./target/release/converge context .
```

The binary includes SQLite. Install uv, npm, Cargo, Docker Compose or kubectl for the workflows that use them.

</details>

## Hand off a test run

In a trusted checkout, save a plan and inspect it before approving execution.

```sh
converge plan . --goal test --save --json
```

Replace `PLAN_ID` with the returned `data.id`. The first step records inventory. The next session can inspect that checkpoint and finish the run.

```sh
converge run . PLAN_ID --one --yes
converge resume . PLAN_ID --json
converge run . PLAN_ID --yes
```

Converge runs checks in temporary copies. Source changes invalidate the plan. Successful receipts expire after 24 hours, and rerunning a prerequisite invalidates older dependent results. Add `.converge/` to your ignore file to keep local history and backups private.

> **Trust boundary** · A temporary copy is not a sandbox. Tests and build scripts run with your permissions and can access files and the network. Use an isolated environment for untrusted code.

## Choose a workflow

| Task | Where to start |
| --- | --- |
| Map a monorepo | [Inspect manifests, services and affected projects](docs/guide.md#start-with-a-question) |
| Change Python or Node dependencies | [Propose, review, apply and undo](docs/guide.md#manage-a-standalone-python-or-node-project) |
| Coordinate several projects | [Order milestones in a JSON recipe](docs/guide.md#multi-project-recipes) |
| Test local services | [Start a Compose stack, check readiness and tear it down](docs/guide.md#rehearse-local-infrastructure) |
| Rehearse a Kubernetes change | [Preview an image update and verify a local rollout](docs/guide.md#review-a-kubernetes-image-rollout) |

## Connect an agent

Point an MCP client at the binary and one checkout. Use absolute paths for both.

```json
{
  "mcpServers": {
    "converge": {
      "command": "/absolute/path/to/converge",
      "args": ["mcp", "serve", "/absolute/path/to/repo"]
    }
  }
}
```

The server starts read-only. An operator can issue a [single-use grant](docs/guide.md#agent-integration) for one offline plan. Package installation, Compose and cluster operations stay outside MCP.

[Response schema](schemas/output/response.json) · [Recipe schema](schemas/recipe.json) · [Verification and limits](docs/CURRENT_STATE.md) · [Development](docs/HANDOFF.md)

## License

Converge is source-available under [MIT + NO CLAUDE (MITNC-1.0)](LICENSE). Section 2 excludes Anthropic and other defined parties. Read the terms before redistributing.
