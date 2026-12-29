---
name: sky-swarm
description: Port selected source modules to Rust using the sky_swarm MCP server. Plan dependencies, check behavior locally, delegate approved work to Sky, and report usage.
---

# Rust migration with Sky

Keep the user's chosen model as orchestrator. Use absolute project paths and one queue. Do not launch nested swarms.

1. Select only approved files and contracts. Exclude secrets and personal data. Give each Rust module an owner, a public API, a visible test and independent reference cases under holdout/. Model workers can see selected inputs, public tests and dependencies. Keep the original project untouched.
2. For optional JavaScript analysis use swarm_reverse with kind=app or kind=js. Inspect unresolved imports and dynamic calls. With a recipe, use swarm_prepare with kind=js, an entry and a fresh output directory. Binary extraction is outside this build.
3. Run swarm_plan with pack=1. Start with swarm_run, budget=0, python=auto and 2–3 slots. If integrated is true, finish verification. Otherwise explain the remaining work and check that the provider and delegation budget are authorized. Do not change the user's primary model or substitute a provider.
4. For approved live work check Sky 6.0.0 (`0.1.0-beta.6.0.0`) and the Terra 6.1 grant with swarm_probe (jobs=1). Sky 5 cache entries remain separate. A delegation can make several model calls. Cap jobs at the provider capacity and 128. Use deps=parallel only with parallel_ready and stable dependency signatures. Use deps=full when in doubt. Stop increasing load on provider_pause. Never resubmit blindly.
5. With background=true save the run path. Use swarm_status and match summary.run to that path before reading a completed result. Retry recovery with the same inputs and budget=0. Check the failure before changing attempt.
6. Require integrated=true, inspect candidate hashes, the diff, Clippy and independent tests. Apply changes only within the requested scope. For an explicit application adapter swarm_assemble stages files in a new directory. Run the target project's own checks before accepting.
7. Report elapsed time, delivered modules, failures, local translations and fixes, cache hits, new delegations, model requests, peak concurrency and missing counters. Distinguish model usage from orchestration cost and estimated list price from actual billing.
