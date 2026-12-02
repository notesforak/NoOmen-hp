# Laptops

NoOmen is built for HP **OMEN** and **Victus** laptops. It reads the laptop's board id (for example `8C58`) and picks the
settings for that board. Controls that the firmware does not offer are hidden or read-only. Desktop PCs (for example the
Victus 15L) are detected as desktops and are not the target. Non-HP laptops are not supported.

## Tested

| Model | Board id | CPU / GPU | Battery limit | Omen | Notes |
|---|---|---|---|---|---|
| HP Victus 16-s0xxx ("Victus by HP Gaming Laptop 16-s0xxx") | `8BD5` | AMD Ryzen 7 7840HS (Radeon 780M) / RTX 3050 6 GB Laptop GPU | yes (limit 70-80% tested) | yes | The development machine. |

This is the only machine NoOmen has been tested on. Everything else is untested. It may work, partly work or fail.

**Finding your board id:** the board id (for example `8BD5`) identifies a laptop exactly, because HP reuses one board across several
models. In PowerShell run:

```
(Get-CimInstance Win32_BaseBoard).Product
```

## Omen: boards confirmed by Ohman owners

The Omen page is a Rust port of [Ohman](https://github.com/P4R1H/Ohman) by P4R1H. These boards were run and confirmed by their owners
**with Ohman, not with NoOmen**. NoOmen uses the same firmware commands, so they should behave the same, but that is not tested
here. A board that is not listed still runs: NoOmen asks the firmware which generation it is and uses that generation's bytes.
Controls the firmware does not answer for stay hidden or read-only.

| Family | Board ids confirmed by owners |
|---|---|
| OMEN Transcend 14 and 16 | `8C58` (2024), `8E41` (2025), `8BB3` |
| OMEN 16 (2021-2022) | `8A4C` |
| OMEN 16 (2023-2025) | `8BA9`, `8BAB`, `8BCA`, `8BCD`, `8C76`, `8D2F`, `8E35` |
| OMEN MAX 16 (2025) | `8D87` |
| OMEN 15 and 17 | `8600`, `8603`, `8BAD`, `8E10`, `8EEC` |
| OMEN 15 and 17, older generations | `8748`, `8787`, `88D1`, `88D2`, `88FE`, `8912` |
| Victus 16 (2021-2023) and 16-r0xxx | `8A25`, `8BC2` |
| Victus 16 S and R (2023-2024) | `8BBE`, `8BD4`, `8BD5`, `8C99`, `8C9C` |
| Other Victus 15 and 16 | `88EB`, `88EE`, `8A26`, `8A3F`, `8BB1`, `8DCD`, `8DCF`, `8DD0`, `8DD2`, `8E5C` |

On Victus S boards Eco and Balanced send the same mode byte (see the README).

## Battery limiter: reports from the upstream project

The charge limiter comes from [hp-charge-limit-rs](https://github.com/kralonur/hp-charge-limit-rs) by kralonur, and these are
the models its users have reported (copied from that project's README, MIT OR Apache-2.0, with thanks). They were tested with the
upstream CLI, not with NoOmen, but they use the same firmware charge switch. "Slow charge" means the battery still gained energy
in hold mode instead of being fully blocked. Check the upstream README for the current list and the details of each test.

| model | board | BIOS | OS | inhibit (running) | hold (off) |
|---|---|---|---|---|---|
| OmniBook 3 14-ha0xxx | 8E2D | F.06 | NixOS | works | works (blocks charging) |
| Victus 16-r1xxx | 8C99 | F.16 | Linux | works | works (blocks charging) |
| Victus 16-r0xxx | 8BC2 | F.30 | Arch Linux | works | off behavior unverified; hold adds +240 mWh in 5 min while running (about 2.88 W) |
| Victus 16-e0xxx | 88ED | F.27 | Windows 10 | works | works (blocks charging) |
| Victus 16-e0xxx | 88EB | F.21 | Windows 11 | works | +0 mWh in 5 min while running; historical off report: 78% to 76% in 269 min (not a controlled shutdown test) |
| Victus 16-e1xxx | 8A22 | F.28 | Windows | works | slow charge: about 3.5 W, 80% to 87% in 50 min off |
| Victus 15-fb0xxx | 8A3D | F.26 | Windows 11 | works | slow charge: about 1.7 W, 80% to 81% in 30 min off, 80% to 100% overnight |
| Victus 15-fb0xxx (15-fb0051ax) | 8A3C | F.26 | Windows | works | slow charge; `--off-mode inhibit` reportedly blocks charging until AC unplug/replug |
| Victus 15-fa1xxx | 8C2D | F.18 | Windows 11 | works | slow charge: about 2.34 W while running; no charge overnight in hibernate reported |
| Victus 15-fa1xxx | 8BB1 | F.23 | Linux (direct ACPI test) | works | not tested |
| Victus 15-fa0xxx | 8A4F | F.34 | Windows 11 | works | slow charge: about 2.4 W while running |
| Victus 15-fa2xxx | 8DCD | F.07 | Windows 11 | works | not tested |
| Victus 15-fb2xxx (15-fb2111AX) | 8C2F | F.05 | Windows | works | not tested |
| Victus 15-fb2xxx (15-fb2082wm) | 8C2F | F.10 | Windows | works | inhibit kept (`--off-mode keep`) blocks charging: +0 mWh in 30 min off |
| Victus 15-fb3xxx | 8DD0 | F.15 | Windows 11 | works | use `--off-mode inhibit` |
| Victus 15-fb3xxx | 8E5F | F.15 | Windows 11 | works | slow charge: about 2.36 W off, 80% to 81% |
| OMEN 16-xd0xxx | 8BCD | F.32 | Windows 11 | works | slow charge; use `--off-mode inhibit` (blocks charging) |
| HP Laptop 15s-du4xxx | 89A1 | F.69 | Windows 11 | works | +230 mWh in 4 min off; longer test pending |

Note: the limiter can only act while Windows is running. While the laptop is off, behaviour depends on the board (see the hold
column), and on some boards plugging and unplugging the charger resets charging to normal.

## What depends on your laptop

- **Battery limiter:** the firmware must allow charge control. Some HP models do not, or only slow the charging instead of
  stopping it. The **Diagnostics** button on the Battery page is read-only and tells you which case you have. Run it first.
- **Omen (modes, fans, lighting, refresh rate):** works on the boards it knows about. On other boards some controls may be
  missing or read-only.
- **CPU temperature and fan levels:** some boards need or use the optional PawnIO driver (Omen > Settings > Driver).
  Without it NoOmen works as before, with less accurate CPU temperature.

## Checking your laptop (five minutes)

1. On the Battery page, press **Diagnostics** and note what it says about charge control.
2. In Omen, press **Take control**. Switch Eco, Balanced and Performance, and watch the fans change.
3. Try fan Max, Manual and Curve, GPU power, keyboard lighting and refresh rate if your laptop has them.
4. Press **Omen > Settings > Report Issue** and open a **My laptop** issue with the file it made.

Report what happened, including what failed. A failure is as useful as a success.
