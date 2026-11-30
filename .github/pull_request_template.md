## What and why

<!-- What does this change, and why? Link the issue if there is one. -->

## Checklist

- [ ] `python -m pytest pc` passes
- [ ] `cd firmware && pio test -e native` passes (and `pio run -e esp32dev` builds if firmware code changed)
- [ ] Tests added or updated for new logic
- [ ] Docs updated (READMEs, `docs/`, `CHANGELOG.md`)
- [ ] If `docs/PROTOCOL.md` changed: **both** `pc/` and `firmware/` are updated in this PR, with tests on both sides

## Hardware tested?

<!-- Be honest: "host tests only" is fine. Otherwise say what you ran on which console, ESP32 board and controller. -->

- [ ] Host tests only
- [ ] Tested on hardware (details above or in a linked hardware test report)
