## What and why

<!-- What does this change, and why? Link the issue if there is one. -->

## Checklist

- [ ] `cd app && cargo fmt --all --check && cargo clippy --locked -p procon-protocol -p procon-fw-core -p bridge-core -p firmware-flash --all-targets -- -D warnings && cargo test --locked -p procon-protocol -p procon-fw-core -p bridge-core -p firmware-flash` passes
- [ ] If `firmware/` itself changed: `cd firmware && cargo build --release` and `cargo clippy --release -- -D warnings` pass (esp toolchain, see `firmware/README.md`)
- [ ] Tests added or updated for new logic; the golden fixtures are not edited (new behaviour gets a new fixture)
- [ ] Docs updated (READMEs, `docs/`, `CHANGELOG.md`)
- [ ] If `docs/PROTOCOL.md` changed: **both** `firmware/` and `app/` are updated in this PR, with tests on both sides

## Hardware tested?

<!-- Be honest: "host tests only" is fine. Otherwise say what you ran on which console, ESP32 board and controller. -->

- [ ] Host tests only
- [ ] Tested on hardware (details above or in a linked hardware test report)
