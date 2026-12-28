# Contributing

Start with the [offline demo](README.md#quick-start) on macOS. For a bug, include the smallest shareable input, the expected Rust behavior and the test that fails. Please keep private code, local run directories, API keys and provider logs out of issues.

## Before a pull request

Run these checks on a Mac with Command Line Tools and a stable rustup installation. No model budget is required.

```sh
cargo +stable fmt --package sky-swarm --check
cargo +stable clippy --locked --all-targets -- -D warnings
cargo +stable test --locked
python3 scripts/verify.py
```

With REA installed, run `cargo +stable test --locked --test cli -- --ignored` to check JavaScript extraction. With Node 22.22.3 and Python 3.11+ run `python3 scripts/verify.py --replay` to regrade the TodoMVC ports. Clippy diagnostics can change between Rust versions. Include `rustc +stable -V` with a discrepancy.

## What to include

- For a translation change, add both an accepted example and a case the translator should decline. Include domain edges, overflow or Unicode where relevant.
- For a scheduling change, show which work can overlap and what happens if a dependency fails. Keep delegation budgets explicit.
- For a benchmark, include errors and missing usage. Report actual elapsed time separately from the sum of model durations.
- Keep both landing pages in sync. New code is contributed under [MPL-2.0](LICENSE). Retain license notices for third-party material.
