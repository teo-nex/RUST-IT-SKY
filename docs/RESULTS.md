# How much does a Rust port cost?

**December 28, 2026.** One prepared TodoMVC application core, three configurations, three runs each. All nine candidates passed. We used Sky 0.1.0-beta.5.0.10 and Terra 6.1 High on one Mac. The comparison measures the 0.6.0 migration pipeline before packaging this preview.

[![Price and delivery time for four workers](../site/assets/control.svg)](../research/stock/runs.csv)

| Setup | USD per accepted port | Mean delivery | With external checks | Excluding collector pauses | Clean Clippy |
| --- | ---: | ---: | ---: | ---: | ---: |
| Sky × 1 | $0.01047 | 53.16 s | 59.00 s | 53.99 s | 0/3 |
| Sky × 4 | $0.01224 | 20.21 s | 20.82 s | 20.82 s | 0/3 |
| RUST IT SKY × 4 | $0.01001 | 29.89 s | 47.28 s | 30.40 s | 3/3 |

## The comparison

All three groups received the same 19 JavaScript fragments and four Rust interfaces. The jobs handle edits, bulk actions, routing and counters. One direct Sky session produced four files. Four direct sessions produced one file each. The engine ran four slots and included its own formatting, lint corrections and integration checks. Each group had 65,536 bytes per delegation. Each run started with a fresh project. Provider prompt caching remained enabled.

We rotated the order across blocks ABC, BCA and CAB. The two parallel setups reached four overlapping client requests in each block. Delivery runs from process launch through process exit. It includes waiting for the slowest worker. An independent grader compiled the library and checked eight module tests plus the same sequence of 1,547 actions against [the original JavaScript](../apps/todomvc/original). The original sends state after each action, including item order, visible IDs, footer and route. The benchmark excludes UI, storage, manual decomposition and adapter authoring.

Two post-delivery collector errors required reading existing receipts again. A1 includes 15.031 seconds to correct a receipt path. C1 includes 50.612 seconds to find the engine's state directory. The full totals include these delays. The adjacent column deducts only those pauses. No model requests were dropped or resubmitted.

## Requests and cost

| Three ports | Calls | Input | Cached input | Output | Estimated USD | At zero cache discount |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Sky × 1 | 11 | 52,760 | ≥42,124 | 3,736 | $0.03142 | $0.07144 |
| Sky × 4 | 27 | 76,771 | ≥64,839 | 4,307 | $0.03671 | $0.09831 |
| RUST IT SKY × 4 | 24 | 66,501 | 59,799 | 4,070 | $0.03004 | $0.08685 |

[Terra Standard](https://developers.openai.com/api/docs/models/gpt-6.1-terra) list prices used in this run were $1 per million uncached input tokens, $0.05 per million cached reads and $5 per million output tokens. Cached reads are included in input. Reasoning is included in output. We observed no reported chargeable cache writes. The total estimate was $0.09817 for all 62 worker requests. No orchestration model ran inside the trials. The estimate excludes study development and does not establish actual charges.

We priced missing cache counters as zero hits in the table. One single-worker call and two parallel-control calls lacked this field. Giving the parallel control the maximum possible cache discount on both unknowns reduces the observed advantage from 18.2% to 6.8%. This range only describes missing counters. With every call repriced at zero discount, savings against four Sky sessions are 11.7%. Against one Sky session, the cost advantage can reverse.

## Where the time went

The parallel control had a model request in flight for 19.38 seconds per port on average. The engine had one in flight for 27.47 seconds. Overlap counts once. After excluding collector pauses, the rest of the process took 1.44 and 2.94 seconds respectively. This test cannot separate provider load from the other causes of variation.

The engine fixed six `unnecessary_map_or` warnings and formatted one module. All three pre-fix candidates already passed the behavior checks. This shows a code quality benefit on this sample. It gives no evidence of fewer behavioral bugs or a speed advantage over four direct sessions. The result does not predict performance on a different project or at 128 slots.

## Check the evidence

[Per-run timings](../research/stock/runs.csv) · [Per-call usage](../research/stock/calls.csv) · [Summary](../research/stock/summary.json) · [Timeline](../research/stock/comparison.svg) · [Candidate code](../research/stock/candidates)

From the project root, run `python3 scripts/verify.py` to recalculate totals and concurrency. Add `--replay` on a supported Mac with Node 22.22.3 and stable Rust to rebuild the saved candidates and compare them with the JavaScript oracle. Neither command delegates work. These checks verify the exported artifacts. Original private gateway logs stay on the test machine.
