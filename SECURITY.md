# Security policy

## Scope

This project is a hobby bridge that runs on your PC and on an ESP32 board. It has no network
service. The serial link is a local USB cable. The firmware pairs with a console over Bluetooth
Classic using Just Works pairing (no PIN), like a real Pro Controller, so anyone in Bluetooth range
could try to pair while it is in pairing mode. Use pairing mode only when you need it.

## Supported versions

Only the latest release and the `main` branch get fixes.

## Reporting a vulnerability

Please do **not** open a public issue for a vulnerability. Use GitHub's private reporting:
**Security -> Report a vulnerability** on this repository
(<https://github.com/NoxLoveYa/esp32-procon-bridge/security/advisories/new>). If that is not
available, open an issue that says only that you have a security report and ask for a private
channel, without details.

Include what you found, how to reproduce it, and the version or commit. You can expect a first
answer within about a week; this is a volunteer project and there is no bug bounty.

Bugs that are not security issues (pairing fails, dropped frames) belong in a normal
[bug report](https://github.com/NoxLoveYa/esp32-procon-bridge/issues/new?template=bug_report.yml).
