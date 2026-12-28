<h1 align="center"><img src="site/assets/rust-it-sky.svg" width="300" alt="RUST IT SKY"></h1>

<p align="center"><strong>Port modules to Rust in parallel. Test them together before you apply a change.</strong></p>
<p align="center"><a href="#quick-start">Try it offline</a> · <a href="docs/SETUP.md">Connect an agent</a> · <a href="docs/RESULTS.md">Benchmarks</a> · <a href="README.ru.md">Русский</a></p>

<p align="center"><img src="site/assets/parallel.jpg" width="940" alt="Four golden paths meet at a mechanical crab and converge on a star."></p>

**RUST IT SKY is a command-line tool and MCP server for Rust migrations.** Your agent chooses the source files, Rust interfaces and tests. The engine translates supported functions locally and can send the rest to [Sky](https://github.com/teo-nex/Sky) within your budget. You get a separate Cargo project, test results and an estimate of API cost. Your source tree stays untouched.

## What four workers cost

We ported the core of TodoMVC from JavaScript to Rust. We gave four ordinary Sky sessions the same tasks, tests and Terra 6.1 model. All nine ports, including a single-worker control, matched the original across 1,547 events each.

[![Four Sky sessions cost about $0.01224 per port and took 20.21 seconds. RUST IT SKY cost about $0.01001 and took 29.89 seconds.](site/assets/control.svg)](docs/RESULTS.md)

**Four ordinary Sky sessions delivered faster.** RUST IT SKY used 24 model requests instead of 27 across three ports. Its local checks resolved six Clippy warnings without calling the model again. Estimated savings were **6.8–18.2%** depending on two missing cache counters. These figures cover one prepared application core.

[See all nine runs](research/stock/runs.csv) · [Inspect 62 requests](research/stock/calls.csv) · [Read the method](docs/RESULTS.md)

## Quick start

**macOS on Apple silicon** · Command Line Tools · stable Rust via rustup with rustfmt and Clippy. From a checkout, run this example without Sky, API keys or model requests. Cargo may download dependencies on the first build.

```sh
rustup component add --toolchain stable rustfmt clippy
cargo +stable build --release --locked
cd examples/offline
../../target/release/sky-swarm plan
../../target/release/sky-swarm run --python auto --jobs 2 --budget 0
```

The example ports two Python functions and checks Unicode length and integer boundaries. Look for `"integrated":true`, `"local_python":2` and `"new_delegations":0`. The first output line gives the run directory. Inspect `candidate/` and `report.json` there.

## Give your agent a task

After [connecting the MCP server](docs/SETUP.md), try this in a new Codex thread.

> Use $sky-swarm on examples/offline. Plan the port, use Python auto with two slots and zero new delegations, then show me the generated Rust, the independent tests and their results. Leave the original files alone.

For a larger port, start with the [three-module example](examples/tiny/swarm.json). Give each module one owner and keep reference cases under `holdout/`. Start small. A slot is a concurrency limit. A delegation can make several API calls.

| Task | Tool |
| --- | --- |
| Inspect selected JavaScript with REA and stage a port | `swarm_reverse` · `swarm_prepare` |
| Check dependencies and the upper bound on delegations | `swarm_plan` |
| Run checks, review progress and inspect cost | `swarm_run` · `swarm_status` |
| Stage verified modules with an application adapter | `swarm_assemble` |
| Check local Sky session capacity without generation | `swarm_probe` |

**0.6.0 preview.** Up to 128 local slots. Live workers need Sky configured for `codex/gpt-6.1-terra` through OmniRoute. Only send approved files and tests. The local Python translator supports a small subset of single-return functions. See [requirements and limits](docs/SETUP.md).

[Contribute](CONTRIBUTING.md) · [Report a security issue](SECURITY.md) · [MPL-2.0](LICENSE) · [Credits and artwork](NOTICE.md)

**Private development tree.** [Full CLI and native integration notes in Russian](REFERENCE.ru.md) · [Original benchmark notebook](research/stock/README.md). Use the isolated source preview for distribution review.

[OSS preview checklist](docs/OSS-PREVIEW.md) · [View the isolated preview](https://github.com/teo-nex/RUST-IT-SKY/tree/oss-preview)
