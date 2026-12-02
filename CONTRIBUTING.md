# Contributing

## Reporting a laptop (the most useful thing)

NoOmen was developed and tested on one machine, a Victus 16 with an RTX 3050. Reports from other models are what make it
better for everyone.

1. Open a **My laptop** issue and tick only what you actually saw happen.
2. Attach the file made by **Omen > Settings > Report Issue**. Read it first and remove anything personal.
3. If the problem is a CPU temperature or a fan, say whether the optional PawnIO driver is installed.

A board that works is added to [docs/laptops.md](docs/laptops.md). A board that needs different bytes becomes one
profile entry in a pull request, and the evidence goes in the pull request body.

## Reporting a bug

Use the **Bug report** template and attach `noomen.log` (and `tray.log` if the tray is involved). Say when it happened. If fans
or temperatures did something surprising, the log shows whether the thermal guard engaged.

## Code

- Rust, edition 2024. Three crates: `gui` (the window), `desktop` (tray and client for the service), `ohman-rs` (the Omen engine),
  plus the charge-limit service in `src` and `protocol`.

```
cargo build --release --manifest-path gui/Cargo.toml
cargo build --release --manifest-path desktop/Cargo.toml --features tray
```

- Everything model-specific lives in `ohman-rs/src/platform.rs` and `ohman-rs/src/platforms.rs`. Please do not special-case a
  model anywhere else.
- Every firmware write must be backed by a primary source (OMEN Gaming Hub's own log or code, or the Linux `hp-wmi` source) and,
  for anything that touches fans or charging, a measurement on the device. Nothing is guessed.
- Keep user-facing text short and plain.
- Do not add features that run behind the user's back. Omen starts read-only, and every change has a way back (kill switch,
  Reset all).

## Licences

NoOmen as a whole is GPL-3.0-or-later (see [LICENSE](LICENSE)). The charge-limit parts that came from hp-charge-limit-rs keep
MIT OR Apache-2.0. By sending a pull request you agree that your change may be distributed under those licences.
The credits are in [THIRD_PARTY_NOTICES.txt](THIRD_PARTY_NOTICES.txt). If you add a third-party file, add its licence there too.
