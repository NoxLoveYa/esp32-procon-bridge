## What and why

<!-- What does this change, and why? Link the issue if there is one. -->

## Checklist

- [ ] `cd app && cargo fmt --all --check && cargo clippy --locked -p procon-protocol -p bridge-core -p firmware-flash --all-targets -- -D warnings && cargo test --locked -p procon-protocol -p bridge-core -p firmware-flash` passes
- [ ] `cd firmware && pio test -e native` passes (and `pio run -e esp32dev` builds if firmware code changed)
- [ ] Tests added or updated for new logic; the golden fixtures are not edited (new behaviour gets a new fixture)
- [ ] Docs updated (READMEs, `docs/`, `CHANGELOG.md`)
- [ ] If `docs/PROTOCOL.md` changed: **both** `firmware/` and `app/` are updated in this PR, with tests on both sides

## Hardware tested?

<!-- Be honest: "host tests only" is fine. Otherwise say what you ran on which console, ESP32 board and controller. -->

- [ ] Host tests only
- [ ] Tested on hardware (details above or in a linked hardware test report)
