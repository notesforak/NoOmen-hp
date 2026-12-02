# Ohman (Rust port)

Fan, power, graphics and keyboard-lighting control for HP OMEN and Victus laptops, plus a game benchmark, in one executable.
No ads, no services, no accounts. This is the Rust port of Ohman 1.3.5 (originally C#/WPF): the same firmware commands, board profiles,
safety rules and state file (`ohman.state`).

## Use it

Run `ohman.exe`. It asks for administrator rights once, because the HP firmware interface needs them, and starts with Windows
(turn that off in Settings). Settings live in `ohman.state`, the log in `ohman.log`, benchmark runs in `bench\runs`, all beside the exe.

- `ohman.exe --hidden`  start in the tray
- `ohman.exe --demo`  simulated hardware (nothing reaches the laptop)
- `ohman.exe --support`  write `support-info.txt` (read-only) for a support request
- `ohman.exe --driver [--fantest]`, `--lamps`  read-only driver and keyboard-lighting reports
- `ohman.exe --exit`  stop the running instance

To remove it: **Uninstall** in Settings undoes everything Ohman changed, hands the fans and the keyboard back and deletes its own files.

## Build it

See `BUILD_FOR_FRIENDS.md`.

## Risk

This sends commands to your laptop's firmware. It was checked byte for byte against OMEN Gaming Hub, but use it at your own risk.
OMEN is a trademark of HP Inc.; this project is not affiliated with HP.

## Licence

GPL-3.0-or-later for the code (`LICENSE`). OFL 1.1 for the IBM Plex fonts (`fonts\OFL.txt`). LGPL-2.1 for the PawnIO modules embedded in
the exe (`third_party\PawnIO.Modules`, unmodified signed binaries). MIT for the CapFrameX game-name list (`third_party\CapFrameX`).
