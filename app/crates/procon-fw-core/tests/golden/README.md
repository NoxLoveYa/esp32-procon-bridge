# Golden fixtures: procon-fw-core

| File | Replayed by | C module |
|---|---|---|
| `c_parity_defaults.json` | `cargo test -p procon-fw-core --test c_frozen` | `config.h` defaults |
| `c_parity_frame_parser.json` | same | `frame_parser.c` (against `procon_protocol::EspParser`), `crc8.c` |
| `c_parity_rtcfg.json` | same | `rt_config.c` |
| `c_parity_report.json` | same | `pro_report.c` (`pro_build_full`, `pro_elapsed_us`, `pro_handle_output` sessions) |
| `c_parity_spi_image.json` | same | `spi_image.c` |
| `c_parity_stats.json` | same | `bridge_stats.c` (`stats_pack`, the send-call queue) |
| `c_parity_watch.json` | same | `link_watch.c` |
| `c_parity_info.json` | same | `info.c` (against `procon_protocol::info_payload`) |
| `c_parity_pace.json` | same | `pace.c`: the stateless functions, the back-off walks, the alignment walks (times on the edges of every comparison and around the 32-bit wrap) |
| `sniff_auto_rtcfg.json` | `cargo test -p procon-fw-core --test sniff_auto_fixture` | **not from C**: hand-checked, 0.5.1. Key 0x04 got a third value (2 = auto, the new default); the `c_parity_rtcfg.json` cases that changed are out of the `c_frozen` replay (`common::changed_in_0_5_1`) and these cases hold their answers |

## Provenance

Each `c_parity_*` file holds seeded inputs and the **output of the C firmware's own code**, compiled from `firmware/src`
at commit `8950b84` (plus the INFO packing of firmware 0.3.0) and run through C wrappers (`probe.c`). They
were written by the `freeze-c` example, with inputs drawn by proptest's deterministic runner; a case where
Rust and C disagreed would have stopped the tool. `docs/V2-DESIGN.md` 3.12.2 describes the harness.

The C firmware, the C wrappers (`tests/c_parity/`), the `freeze-c` example and the `c-parity` feature were
removed with the C firmware (V2 work package 14). They are in git history: `d7ca66d` is the last commit that
has them (`git show d7ca66d:app/crates/procon-fw-core/tests/c_parity/probe.c`). These files are now the record
of what the C modules did; `tests/c_frozen.rs` replays them with no C compiler. The `c_sources` paths inside
the files name the C sources at that commit.

## Format

One top-level key per line, one case per line: `["kind", [inputs], [outputs]]`. An observation is an
integer or a lower-case hex string (a byte string). The layout of every kind's input and output list is
documented in `tests/common/mod.rs` (`rust_eval`), the only place that knows it besides the C wrappers.

## The rule: frozen

**Never edit these files, never regenerate them.** `tests/golden_frozen.rs` pins each one by SHA-256 of its
LF-normalised content and fails with "golden fixtures are frozen: never edit them; add a new fixture with a
hand-checked expectation instead". `*.json` is pinned to LF in `.gitattributes`.

When the behaviour changes on purpose (a firmware rule is improved after parity, say):

1. Change the Rust code. `tests/c_frozen.rs` then fails for the cases that changed.
2. Keep the frozen file. Take the changed cases out of the replay with a comment that names the design
   change, and say so in the PR.
3. Add a **new** fixture with the new expected values, worked out by hand (not copied from the code's
   output), and a test that replays it.
4. Pin the new file in `golden_frozen.rs` (a test fails for a file without a row).
