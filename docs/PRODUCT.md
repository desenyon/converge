# Converge · development environment and work history for agents

Converge should answer four questions in one checkout. What matters for this task? What can I do safely? What proves it worked? What should the next agent do?

The human or agent provides intent. A deterministic local engine selects evidence, dependencies, required capabilities and executable checks. A model can write code or interpret failures outside that engine. A green result always names what actually ran and which inputs it covered.

## Jobs

- Research a new repository. Map manifests, package declarations, services, configuration keys, task entry points and verification gaps. Never execute setup to answer a question.
- Fix a bug. Establish a test baseline, record a failure, let the coding agent edit, replan against changed inputs and retain the old evidence.
- Update a dependency. Identify direct consumers, resolve in a disposable checkout, compare locks and test before a separately approved reversible patch.
- Build a new project. Choose a stack, generate a reviewable scaffold, provision services and prove the first request works.
- Operate local infrastructure. Allocate per-session resources, check readiness, provide bounded logs and reclaim only owned resources.
- Prepare a release. Rehearse migrations and deployment against explicit targets, attach evidence and require a distinct release authorization.

## Decisions informed by research

| Source | Design decision |
|---|---|
| [Anthropic on long-running agents](https://www.anthropic.com/research/effective-harnesses-for-long-running-agents) | Give the next session a short progress record and one concrete next task. Separate an initial inventory from incremental work. |
| [LangGraph persistence](https://docs.langchain.com/oss/python/langgraph/persistence) | Store durable checkpoints at task boundaries. An interrupted effect is unknown until reconciled. |
| [Turborepo cache inputs](https://turborepo.dev/docs/crafting-your-repository/caching) and [Nx affected tasks](https://nx.dev/docs/features/ci-features/affected) | Bind results to inputs and use dependency edges for impact. Start with conservative full invalidation. Never cache a service or deployment side effect as a successful build. |
| [MCP tools](https://modelcontextprotocol.io/specification/2025-11-25/server/tools) and [stdio](https://modelcontextprotocol.io/specification/2025-11-25/basic/transports) | Root-bound tools with schemas and structured results. Separate review and execution privileges. |
| [uv locking and syncing](https://docs.astral.sh/uv/concepts/projects/sync/) | Check existing locks and install from them. Report generated locks separately. |
| [Docker readiness](https://docs.docker.com/compose/how-tos/startup-order/) | A running container alone does not establish readiness. Require a health probe and an application smoke test. |
| [Kubernetes dry runs](https://kubernetes.io/docs/reference/using-api/api-concepts/#dry-run) | Server validation needs real authority. Explicit cluster scope, policy and separate credentials must precede any request. |

## Constraints and measurement

Rust 2024, native binary, no daemon or SaaS. JSON on stdout for agents. Read-only by default. No automatic network grants or mutation consent from a repository. Treat project code, generated plans and stored state as untrusted. A copy separates files but cannot confine a hostile process. Use disposable external isolation for untrusted execution.

Measure completed tasks with repeatable evidence per attempted task. Track false success, stale reuse, cold context latency, output bytes, handoff time and recovery under interruption. Initial engineering targets are under 500 ms on 10,000 small files and under 4 KiB for ordinary compact context. These are targets until measured.
