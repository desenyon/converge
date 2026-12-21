# Converge guide

A local Rust CLI and MCP server for agents working across repositories. Trace a change across projects, test an update in a copy, install approved packages and hand the next agent a verified checkpoint.

[Design and research](PRODUCT.md) · [Milestones](superpowers/plans/2026-12-20-converge.md) · [Tested scope](CURRENT_STATE.md)

Converge 0.5.0 is source-available under the [MIT + NO CLAUDE License (MITNC-1.0)](../LICENSE). Section 2 excludes Anthropic and other defined parties. Independent users may choose their own tools for their own non-Anthropic purposes. Redistributors must preserve the notices and exclusions. Third-party dependencies retain their own licenses.

The [upstream template](https://github.com/the-shop/mitnc/blob/c60939f0d38bcd3368c16680de33d2cf96adb87a/LICENSE) uses the custom identifier `LicenseRef-MITNC-1.0`.

## Start with a question

Build with Rust 1.96 and native build tools. A release build produces one executable. Install the native tools for the tasks you want to run.

```bash
cargo build --release --locked -j 2
export PATH="$PWD/target/release:$PATH"
converge
converge context . --json
converge inspect . --json
converge impact . redis --json
converge check . --json
```

These commands scan files without contacting registries, running package managers or creating project state. Context limits the number of projects, services and resources returned. Inspect includes the full inventory. Impact accepts scanned source paths, dependency names, locks, manifests, Kubernetes names and images. It reports immediate matches in `manifests`, reachable projects in `affected` and one explanation per indirect hit in `via`. Directory ownership and package names are heuristics. Check shared inputs and ambiguous dependencies before narrowing tests. Check diagnoses malformed recognized evidence and unsupported file types. It does not verify runtime health.

The default terminal view uses a compact summary and respects `NO_COLOR`. Use `--json` for agents. A saved plan, resumable step or valid proposal may include `data.suggestedCommand` as an argument array. Review the operation, path, ID and network policy before granting consent.

## Manage a standalone Python or Node project

Use a trusted project. The following example creates an empty Python project. Replace PROPOSAL_ID with the ID printed by the first command.

```bash
mkdir demo
converge package demo init --manager uv --yes
converge review demo PROPOSAL_ID
converge apply demo PROPOSAL_ID --yes
converge history demo
converge undo demo PROPOSAL_ID --yes
```

Each package command below creates a separate proposal in local state. None installs into the checkout until you approve that ID with `apply`. Pick the command that fits the project.

```bash
converge package . sync --yes
converge package . add 'httpx==0.28.1' --manager uv --online --test --yes
converge package . remove httpx --manager uv --yes
converge package . add zod@4 --manager npm --online --yes
converge package . update --manager npm --test --online --yes
```

- `init` creates an app manifest and lock in the rehearsal. Choose uv for Python 3.11+ or npm for a private package. Existing manifests and locks are protected. `sync` respects an existing lock and generates one if absent. `update` resolves the whole project within the manager's constraints. `add` and `remove` take registry names. Use `--manager` when both manifests exist.
- `--yes` on preparation permits tool execution in a temporary copy. `--test` also runs project tests there. Review shows version deltas, changed file digests in JSON, and whether a previous environment will be replaced. It checks for drift without invoking the package manager. A version delta omits formatting and other non-version changes.
- Repeat `--online` on apply if used during preparation. Apply reruns the rehearsal and checks the candidate, source, tool version and environment. It backs up changed files and moves the existing environment under `.converge/` before installation. It checks the installed environment with uv or npm. npm lifecycle scripts are disabled during install.
- Undo requires the latest active proposal ID and refuses subsequent file or environment changes. If interrupted, read `history` and use `undo` with the pending ID. Keep `.converge/` private and intact. Backups and displaced environments remain there and can use substantial disk space. Concurrent edits outside Converge, package caches and side effects of project code are outside rollback coverage.

## Rehearse a change and hand it off

```bash
converge plan . --goal update --then test --json
converge plan . --goal update --then test --save --json
converge plans . --json
```

Choose one manifest with `--project api/pyproject.toml` if other projects need a different workflow. The JSON field `data.id` identifies the reviewed plan. Substitute its value for PLAN_ID below.

```bash
converge run . PLAN_ID --yes --one --json
converge resume . PLAN_ID --json
converge run . PLAN_ID --yes --json
```

The first milestone checks inventory. Each following milestone uses its own temporary copy. Chain tasks inside one milestone with repeated `--then` to test the exact candidate lock. Separate milestones do not share generated files. The runner never applies the candidate back to the source tree.

| Goal | Behavior |
|---|---|
| research | Record an inventory checkpoint only. Use inspect and impact to investigate. |
| verify | Validate a Python lock and environment, run npm ci, or perform a locked Cargo check. |
| update | Ask uv, npm or Cargo to resolve updates in a copy. Report lock digest and package version changes. |
| test | Use pytest if declared, otherwise unittest discovery, an npm test script, or Cargo tests. |
| build | Run uv build, the npm build script, or a locked Cargo build. The disposable output is discarded. |

If no uv or npm lock exists, Converge can create one in the copy. Cargo checks require a lock. Python uses installed interpreters. Package managers receive offline flags by default. To allow registry access, provide `--online` to both plan and run. Use `--timeout 300` when planning to change the 120 second per-command limit.

An interrupted or failed milestone requires explicit `--retry` alongside `--yes`. Resume shows the most recent 30 events and the next step. On drift it reports paths added, removed and modified, up to 50 per category. Replan to evaluate new sources. A previously passed plan represents recorded evidence. Passing receipts expire after 24 hours. A repeat run rechecks expired steps. Open a specific receipt with `converge artifact . event:12 --json` using a reference from resume.

Independent saved plans can run concurrently. They share a checkout read lock and claim their manifests for the duration of each run. Package changes require exclusive access. Add `--port 4100` when planning to claim a checkout-local port, check loopback availability at startup and set `PORT` for the project. Other programs and checkouts may still bind the port. A killed runner releases OS claims. Inspect `resume` before retrying an interrupted step.

## Multi-project recipes

Copy [the example](../examples/rehearsal.json) into your target, adjust the manifests, then run:

```bash
converge plan . --recipe rehearsal.json --save --json
```

A [recipe](../schemas/recipe.json) is a JSON array of at most 100 named milestones. Each specifies a project manifest and goal. Optional `after` references prerequisite names. Optional `then` chains verify, test or build. Resolution is deterministic and serial. The parser refuses unknown operations, cycles, shell fields and paths outside the target. An agent can write a recipe, preview it and save it with the CLI. Converge does not synthesize a software design from an English prompt.

Additional templates cover [onboarding](../examples/onboarding.json), [regression reproduction](../examples/regression.json), [dependency migration](../examples/migration.json) and [release review](../examples/release-review.json). The research goal records manifest evidence without executing tools. Give execution tasks their own milestones.

## Rehearse local infrastructure

With Docker and Compose available, the following example uses a local Python image to run a SQLite health check and a dependent HTTP service. Pull the image first if needed. Converge passes `--pull never` and `--no-build`.

```bash
docker pull python:3.13-slim
converge compose examples/compose.yaml --service api --port 8050 --yes
```

The command accepts a restricted Compose file. Every service needs a health check and a prebuilt image. Use explicit environment values and empty named volume declarations. Host mounts, fixed published ports, external resources, custom networks, privileged settings, includes, environment files and variable substitution are refused. Each invocation ignores the declared project name, renders config in a private directory, waits for health, probes a dynamic loopback port and calls down with volumes. The probe tests TCP connectivity. It does not validate HTTP responses. Abrupt termination may require manual cleanup of the generated project.

## Review a Kubernetes image rollout

Use an explicit kubectl context, namespace and existing Deployment. Status is observational. Preview sends a server dry-run and reports the proposed container image change. Applying is restricted to loopback k3d or kind contexts outside default and system namespaces.

```bash
converge cluster status --context k3d-example --namespace staging --deployment api
converge cluster preview --context k3d-example --namespace staging --deployment api \
  --container api --image example/api:v2 --json
```

The preview's `suggestedCommand` includes the exact scope, timeout, approval ID, five-minute expiration and `--yes`. Review it before executing. Apply repeats the server dry-run and checks the Deployment UID and resource version. Rollout failure triggers a guarded attempt to restore the previous image. If another writer changed the spec or recovery could not be confirmed, inspect the cluster before retrying. Labels, Secrets, arbitrary resource patches and production deployments are outside the apply operation.

## Agent integration

Configure an MCP client to launch the absolute executable with arguments `mcp`, `serve`, and the absolute checkout path. JSON-RPC uses newline-delimited stdio with a 1 MiB request limit including the newline. Initialize with a supported protocol version before using an execution grant. The server is rooted at startup. Default access is read-only. No tool accepts a different target.

| Tool | Input |
|---|---|
| get_context, discover_repository, list_diagnostics, list_plans, get_package_history | Empty object |
| get_change_impact | subject |
| create_repair_plan | Optional goal, project, then, timeout and online. Preview only. |
| get_verification_report, review_package_change, get_artifact | id |
| run_approved_plan | id, visible only on a grant-enabled server |

An operator can authorize one trusted offline plan from outside the server. Start the client with the command returned by `converge authorize . PLAN_ID --yes --ttl 300`. Keep the grant private. The server consumes it before the run, including when the run fails. The grant binds the canonical root and plan ID, expires in at most 900 seconds and is stored under the operator's home directory. It never authorizes retries, package installation, Compose or Kubernetes operations. Projects still run with host privileges.

All tools return [the same response envelope](../schemas/output/response.json) as the CLI with `--json`. Exit codes are 0 for success, 1 for findings or an unresolved handoff, 2 for bad input or missing consent, 3 for file access failure, 4 for blocked execution, 5 for stale, busy or failed checks, 6 for a confirmed rollback, 7 for required recovery, 8 for missing tools and 10 for storage failures.

## Trust and boundaries

Only run trusted projects. Copying protects ordinary working files from incidental build writes. Build scripts, tests and imports can still access host files, credentials and the network. Offline flags constrain package managers. They cannot confine child processes. Use external isolation for untrusted inputs. Timeouts terminate the immediate child. Output is bounded and common secret patterns are filtered, but review diagnostics before sharing them.

State lives in `.converge/work.db` using SQLite WAL and local backup directories. Local state includes plan details, relative paths, hashes and receipts. It is neither signed nor a trusted source of executable commands. Ignore this directory in version control. The server never uses dotenv values as authorization. A plan fingerprint covers scanned files, not external tool versions, installed caches or remote systems. The scanner skips .git, .converge, .venv, node_modules, target and common caches. Oversized evidence, special files and symlinks block execution. The copy limit is 2 GiB. Check [current limitations](CURRENT_STATE.md) before relying on results.


## Local release checks

Run `cargo test --workspace --locked`, then `cargo build --release --locked`. The live integration fixtures are opt-in. Use a disposable local Docker engine. The cluster script creates and removes its own k3d cluster and kubeconfig.

```bash
cargo test --locked --test compose -- --include-ignored
scripts/test-cluster.sh
python3 scripts/bench-context.py target/release/converge --max-ms 500
python3 scripts/package.py target/release/converge /tmp/converge-candidate
```

Packaging requires Python 3.11 or later and a new output directory. It extracts the binary, verifies the bytes and runs version and context smoke checks. It writes a ZIP, build metadata and SHA-256 checksums. To sign the checksums, pass an explicit OpenSSH key with `--signing-key`. Verify independently against your trusted allowed-signers file using the namespace `converge-release`. The script never uploads a build or grants permission to publish it.
