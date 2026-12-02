## What this changes

<!-- One or two sentences. -->

## Evidence

<!-- For anything that writes to the firmware: the OMEN Gaming Hub log line, the hp-wmi source, or the measurement that
     proves the bytes. A new laptop profile needs one line per field it overrides. -->

## Checks

- [ ] `cargo build --release --manifest-path gui/Cargo.toml` succeeds
- [ ] `cargo build --release --manifest-path desktop/Cargo.toml --features tray` succeeds
- [ ] Ran the real build on a real HP laptop, or this cannot affect the running app
- [ ] Fan or charge behaviour unchanged, or the change was measured on a device
- [ ] No model-specific code outside `ohman-rs/src/platform.rs` and `platforms.rs`
- [ ] New files carry their licence (GPL-3.0-or-later, or MIT OR Apache-2.0 for the charge-limit parts)
