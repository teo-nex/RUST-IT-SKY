# Connect an agent

[English](../README.md) · [Русский](../README.ru.md) · [Example queue](../examples/tiny/swarm.json)

## What you need

| Operation | Prerequisites |
| --- | --- |
| Build, plan and run the offline example | macOS on Apple silicon, Command Line Tools at `/Library/Developer/CommandLineTools`, rustup stable with Clippy and rustfmt. Tested with Rust 1.101.0. |
| Codex installer | Python 3.11+, Cargo, Codex with stdio MCP. Start with a checkout and the default Cargo target directory. |
| New model delegations | [Sky 6.0.0](https://github.com/teo-nex/Sky/releases/tag/v0.1.0-beta.6.0.0) (`0.1.0-beta.6.0.0`) with session projects, a local OmniRoute launcher and a `codex/gpt-6.1-terra` grant. |
| JavaScript inventory and slicing | An optional REA installation at `~/.local/bin/rea` providing `analyze-javascript-application`. Tested with 6.7.0. |
| Replay the published outputs | Python 3.11+, macOS with rustup stable and Node 22.22.3 or compatible. |

The build uses macOS Seatbelt and the stable toolchain under `~/.rustup/toolchains`. Linux, Windows and nonstandard toolchain layouts have not been tested. The offline example uses the Command Line Tools Python interpreter to parse two small functions as data. It does not import the input files.

## Release archives

Download the macOS 13+ archive matching your CPU and `SHA256SUMS` from the [v0.6.2 release](https://github.com/teo-nex/RUST-IT-SKY/releases/tag/v0.6.2). Choose `arm64` for Apple silicon or `x86_64` for Intel. The Intel build is experimental. Checks use the native stable Rust toolchain of the host, including when the Intel CLI runs under Rosetta on Apple silicon. These binaries have no Developer ID signature or notarization. Build from the tagged source if your Mac requires it.

For Apple silicon, run the following in the download directory. For Intel, replace `arm64` with `x86_64`. Stop if verification fails.

```sh
name=rust-it-sky-0.6.2-macos-arm64
grep "  $name.tar.gz$" SHA256SUMS | shasum -a 256 -c - &&
  tar -xzf "$name.tar.gz" && cd "$name" &&
  (cd examples/offline && ../../bin/sky-swarm plan)
```

From inside the unpacked folder, use `python3 scripts/connect.py --prebuilt` to install for Codex. The same profile changes described below apply.

## Install for Codex

From the checkout root, review and run [the installer](../scripts/connect.py).

```sh
python3 scripts/connect.py
```

It builds the locked release, replaces the user-local `~/.local/bin/sky-swarm` executable and the two files in `skills/sky-swarm`, and adds the `sky_swarm` stdio server to `$CODEX_HOME/config.toml`. The default profile is `~/.codex`. It stops on a conflicting command. A custom CODEX_HOME selects the client profile, while Sky itself still uses `~/.codex/sky`. Open a new thread to load the [skill](../skill/sky-swarm/SKILL.md).

To disconnect, remove only the `mcp_servers.sky_swarm` entry you added, then restart the client. Keep the executable and skill if another profile uses them.

## Other MCP clients

Build with `cargo +stable build --release --locked`. Use the absolute path to the resulting binary. Replace the example path and adapt the surrounding JSON to your client.

```json
{
  "mcpServers": {
    "sky_swarm": {
      "command": "/absolute/path/to/target/release/sky-swarm",
      "args": ["mcp"]
    }
  }
}
```

Call `swarm_plan` with `{"project":"/absolute/path/to/examples/offline","pack":1}`. Expect two modules. For the local port, pass the same project to `swarm_run` with `{"jobs":2,"pack":1,"budget":0,"python":"auto"}` in the same object.

## Cache and usage

New non-inline jobs request one ordered batch of reads when it fits the Sky task limit. A stable prefix can improve provider reuse across similar requests. Provider retention and hit rates vary. Existing Sky 6 receipts still take precedence, including pending requests. Replaying a project revalidates the candidate and tests. Changing the inputs, attempt or Sky version changes the key.

`cache_hits` counts locally reused batches that passed. The two `meter.provider_cached_input_fraction_min` and `_max` values bound the share of **new** provider input tokens served from cache. Missing cache counters contribute zero to the lower bound and their full input to the upper bound. See `cache_counter_missing_calls` and `cache_counter_missing_input_tokens`. Without usable totals the fractions are null. The cost estimate assumes zero hits on missing counters.

## Your first model-backed port

The Sky launcher owns gateway authentication. Install Sky separately. The engine uses Sky 6.0.0 session projects and checks `~/.codex/sky/current` against `~/.codex/sky/selected.json`. It starts `~/.local/bin/sky` with an existing explicit Terra 6.1 grant (`codex/gpt-6.1-terra`) via OmniRoute. It does not set up OmniRoute, create that grant, install Sky or change your primary model. If your provider does not grant that route, use the local example. Do not paste tokens into a task, manifest or MCP configuration.

From the checkout root, check connectivity without generating code. The probe reports the detected `sky` and `model` after checking the MCP version, delegation and recovery tools. It does not test provider availability.

```sh
./target/release/sky-swarm probe --jobs 1
cd examples/tiny
../../target/release/sky-swarm plan
```

This queue has two independent functions and one consumer. An empty cache and a zero budget cannot finish this mixed example. The old Sky 5 cache is separate and is not reused by Sky 6.0.0. Start with a zero budget to prevent new delegations. Expect a nonzero exit on a cold cache.

```sh
../../target/release/sky-swarm run --jobs 2 --budget 0 --deps full
../../target/release/sky-swarm status
```

The following command allows up to three **new delegations**, chargeable under your provider's terms. Only run it if the selected inputs and the budget are approved.

```sh
../../target/release/sky-swarm run --jobs 2 --budget 3 --deps full
../../target/release/sky-swarm status
```

## Write a contract

Keep a separate queue directory. Copy only the selected UTF-8 files. Add `swarm.json`, visible tests in `tests/ID.rs` and local reference cases in `holdout/ID.rs`. The [offline example](../examples/offline/swarm.json) includes both. Match the source on empty inputs, Unicode, rounding, error paths and overflow within a stated domain.

- One job owns one file `ID.rs`. Refer to another module as `crate::other::function` and list its ID in `deps`. Group cycles into one job. Start with `pack=1`.
- Each job takes 1–32 relative inputs. The default context limit is 24,000 bytes per delegation, including dependent code and visible test inputs. A job may override it within 1,024–192,000 bytes.
- `--python auto` requires one small .py file, one supported single-return function, no dependencies, local reference tests and `pack=1`. Unsupported jobs stay unresolved at zero budget. With a positive budget they may reach Sky.
- `--deps full` waits for accepted dependencies. Use `--deps parallel` when the plan reports `parallel_ready=true` and every dependency has a precise Rust signature. A consumer can spend budget before its dependency passes. The final build checks actual implementations.
- Set `jobs` explicitly. Try 2–3 slots first. The maximum is 128. The defaults are 3 for parallel dependencies and 64 otherwise. The provider can serve fewer requests. On rate limits inspect `provider_pause` and reduce concurrency.
- For long runs, use `background=true` in `swarm_run`. Save the returned run path. Compare it with `summary.run` from `swarm_status`. While a run is active, the last completed summary can belong to an earlier run.

## Accept a result

Require `integrated=true` and inspect the diff, `clippy`, `final_fixes`, the original program's reference tests and your target project's tests. Under the run directory, `candidate/` contains Cargo sources and public tests. `report.json` contains module checks, output hashes and usage. A successful build does not establish complete behavioral equivalence.

A zero budget prevents new delegations. With Sky installed the engine may consult existing receipts or recover an interrupted request. Leave the project, attempt and batch settings unchanged for recovery. Inspect failures before authorizing a fresh attempt. Avoid committing reports from real projects. They can contain paths and private diagnostics.

For JavaScript, the optional REA tools identify static imports and selected functions. Give `swarm_reverse` a JavaScript root with `kind=app` and `entry=app.js`, or `kind=js` with a relative `source` and `symbol`. Use `swarm_prepare` with a [recipe](../apps/todomvc/contracts/recipe.json), entry and a fresh output directory. Review the inferred dependencies, especially dynamic imports. The source-only preview omits binary extraction.
