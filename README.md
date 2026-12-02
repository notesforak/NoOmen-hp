# NoOmen

**Battery limiter, fan and performance controller for HP Victus and OMEN laptops. Free. No ads, no paid version, no login.**

One small Windows app for HP **Victus** and **OMEN** laptops. It keeps the battery from sitting at 100%, and it
controls the laptop's performance modes, fans, keyboard lighting and refresh rate, without OMEN Gaming Hub.

> **Unofficial.** NoOmen is an independent community project. It is **not affiliated with, made by, supported by or endorsed by HP Inc.**
> HP, OMEN, Victus and OMEN Gaming Hub are trademarks of HP Inc., used here only to say which laptops it works with.

<p align="center"><a href="https://github.com/notesforak/NoOmen-hp/releases/latest"><img src="https://img.shields.io/badge/Download%20for%20Windows-NoOmen-ff5722?style=for-the-badge&logo=windows&logoColor=white" alt="Download NoOmen for Windows"></a></p>

<p align="center">Click the button, then download <b>NoOmen-...-win-x64.zip</b> under <b>Assets</b>. Do not use "Source code".</p>

<p align="center"><img src="docs/screenshots/app-demo.gif" width="800" alt="NoOmen demo: the Battery page with its graphs"></p>

## Battery limiter

Holds charging between a stop level and a start level that you choose (for example stop at 80%, start again at 70%), so the battery spends less time at 100%. Also shows charge, health, cycles, power and history graphs.

<p align="center"><img src="docs/screenshots/screen-1.png" width="720" alt="Battery page: charge band, battery health, power, voltage and graphs"></p>

## Screen time

A quiet look at how long you use the laptop each day, with your top apps, the last 7 days and an optional daily goal. It saves only program names and seconds on your own PC. Nothing is sent anywhere.

<p align="center"><img src="docs/screenshots/screen-2.png" width="720" alt="Screen time page: today's total, top apps, last 7 days and a daily goal"></p>

## Performance control (OMEN and Victus)

Eco, Balanced and Performance modes, fans, power gain, keyboard lighting and live CPU and GPU temperature, without OMEN Gaming Hub. **Alt + +** changes the mode from anywhere.

<p align="center"><img src="docs/screenshots/screen-3.png" width="720" alt="Performance control page: Eco, Balanced and Performance modes, fans, power gain, CPU and GPU temperature"></p>

## Memory use

NoOmen is light. These are Windows Task Manager readings from the author's Victus 16 (Ryzen 7 7840HS). Yours will differ.

- **Window closed:** about **27 MB** in total: the tray 1.4 MB, the battery service 1.5 MB and the dashboard's background process 23.8 MB. CPU use shows 0%.
- **Window open:** the dashboard uses about **84 MB** (plus the roughly 3 MB of tray and service).

**In the background** (window closed):

<p><img src="docs/screenshots/ram-background.png" width="560" alt="Task Manager: NoOmen memory use with the window closed"></p>

**With the window open:**

<p><img src="docs/screenshots/ram-window-open.png" width="560" alt="Task Manager: NoOmen memory use with the window open"></p>

The dashboard only uses memory while you have it open. Closing the window does not stop the battery limiter.

## Where this came from

I did not build all of this from nothing. NoOmen puts two free open-source projects together and adds new parts:

- **Battery limit:** taken from [hp-charge-limit-rs](https://github.com/kralonur/hp-charge-limit-rs) by kralonur, which is already written in Rust. I started from it and changed it.
- **Omen page (modes, fans, lighting):** a Rust port of [Ohman](https://github.com/P4R1H/Ohman) by P4R1H, which is written in C#. The ideas and the firmware commands are theirs.
- **One window, Screen time and the look:** added for NoOmen, built with help from Claude (AI). The battery limiter and Omen now live in one Rust app with one new interface, built with [GPUI](https://www.gpui.rs) (the framework behind the Zed editor) through the gpui-kit library.
- **Small extras:** the optional PawnIO driver (namazso), a game-name list (CapFrameX) and the fonts. They are not mine and are listed with their licences in Credits below.

Thank you to everyone above. Without their work this app would not exist.

## What it does

- **Battery:** holds charging between a start and a stop level that you choose (for example stop at 80%, resume at 70%).
  Less time at a full charge means less battery wear. Shows charge, health, cycles, power and history graphs.
- **Omen:** Eco, Balanced and Performance modes (each remembers its own fans and power), fan Auto / Max / Manual / curve with a
  thermal guard, GPU power level, graphics mode, keyboard lighting, live CPU and GPU temperature, and a game benchmark.
  **Alt + +** changes the mode from anywhere.
- **Screen time:** a quiet look at how long you use the laptop each day. It saves only program file names and seconds, in a
  folder on your own PC (no window titles, nothing sent anywhere). It is on by default and can be turned off or cleared in the app.
- **Reset all:** puts everything NoOmen did back as it was, then closes the app (a backup of your settings is saved first).
- No account, no ads, no sign-in.

## Is it safe?

NoOmen sends commands to the laptop's firmware, the same way OMEN Gaming Hub does. It is free software with **no warranty**.
Omen starts read-only and changes nothing until you press **Take control**. A kill switch hands everything back to the
laptop. See the *Use at your own risk* box in the app's About page.

**Good to know:** when you open or close the window, the fans may speed up briefly while Omen hands control between the window
and the background host. This is normal.

### Battery limiter: what it cannot do

The limiter is software that runs inside Windows, so it has limits:

- **It only controls charging while Windows is running.** When you shut down, NoOmen asks the laptop's firmware to keep
  blocking charging while it is off (called "hold"). How well that works depends on your laptop. On some boards it blocks charging,
  on others it only slows it, so a long shutdown can still end near 100%.
- **Plugging the charger in again while the laptop is off can reset it.** If you shut down above your stop level (for example
  above 80%) and then unplug and plug in the charger, some laptops go back to normal charging and continue to 100%. This was
  reported on some boards, and it has not been tested on every model.
- **Low battery at shutdown:** if the battery is at or below the "off" threshold when you shut down, charging is allowed on purpose.
- **When Windows starts again,** NoOmen sets the limit again. It cannot enforce a limit while the laptop is off.
- **If the limiter service is stopped or removed,** charging goes back to normal.

If your laptop keeps charging while it is off, the limit cannot hold there. Please report your model in a **My laptop** issue.

### Fans: what to know before you use Manual or Curve

These points come from Ohman's documentation and from how the code works:

- **The laptop forgets a custom fan setting after about 120 seconds.** NoOmen keeps sending it, so a Manual or Curve setting only holds
  while NoOmen is running. If NoOmen is closed or crashes, the firmware takes the fans back.
- **A fan level of 0 turns the fan off.** It is allowed on purpose (HP's own tables use it), so do not set 0 and then run a game.
  Check temperatures the first time you try any level.
- **Levels between 1 and the lowest speed (about 1800 rpm) are raised to that lowest speed,** because no fan holds a speed that low.
  Only 0 stays off.
- **The thermal guard forces max fan** if the CPU or the chassis gets too hot, or the fans stop while it is warm. By default it
  starts at 95 °C on the CPU (62 on the chassis sensor) and lets go after 60 seconds below its safe limits. It can be switched
  off. Keep it on unless you know why you are turning it off.
- **Max fan stays on until you turn it off.** It does not switch itself off by default. You can set it to stop after a time, or when
  the chips have stayed below 60 °C for two minutes.
- **PawnIO fan control (only some boards).** On a few boards the firmware refuses fan levels, and the optional driver sets them
  through the embedded controller instead. Nothing is written until the controller has proved that it matches the known register map,
  and the 2025 OMEN MAX is never written to. See the PawnIO section below.

### Modes: Eco and Balanced can send the same byte

On some laptops the firmware has no separate low-power mode, so **Eco and Balanced send the same mode byte** and only Performance
changes how the fans and power behave. This is how the firmware is documented (Linux `hp-wmi` does the same), not a bug in NoOmen.
Victus S boards such as `8BD5` work this way. Where GPU power follows the mode, Eco and Balanced still differ in the GPU power
level. Some laptops have a quieter Eco option that sends a different byte, and only where the firmware has one.

### Benchmark and the PresentMon download

The optional game benchmark measures frame times with Intel's [PresentMon](https://github.com/GameTechDev/PresentMon) (MIT).
PresentMon is not part of the NoOmen zip.

- **The first time you press Start, NoOmen downloads `PresentMon-2.6.0-x64.exe` from Intel's GitHub release** into a `bench` folder
  next to the exe.
- Before every run NoOmen checks the file's size and SHA-256, and that it is signed by Intel Corporation. A file that fails is
  deleted and downloaded again.
- PresentMon reads frame times from Windows' own event tracing. Nothing is injected into the game.
- Runs are saved as small text files in `bench\runs` next to the exe (the last 200 are kept). Nothing is uploaded.
- Frame numbers work on NVIDIA, AMD and Intel GPUs. GPU temperature, power and load come from NVIDIA's driver, so on an AMD GPU
  those stay empty.
- A run ends early if you change mode, or plug the charger in or out, because the result would mix two setups. It is marked as ended
  early.

### OMEN Gaming Hub and Ohman

NoOmen does the same job as OMEN Gaming Hub (HP's own app) and as Ohman, so they should **not run at the same time**. They
send the same kind of commands for fans, power mode and lighting, and they would keep undoing each other's settings.

- **OMEN Gaming Hub:** when you press **Take control** (Omen > Settings), NoOmen stops Hub's OMEN-key handler and its launcher task,
  and keeps them stopped, so the OMEN key and the modes belong to NoOmen. Switch the control off and the launcher is restored at the
  next logon. If Hub is not installed, there is nothing to stop and NoOmen works the same.
- **Ohman:** close it fully (tray icon too) before starting NoOmen. Only one of them can run at a time. NoOmen keeps
  Ohman's single-instance lock on purpose, so the second one to start exits straight away.
- Using NoOmen does not change or remove OMEN Gaming Hub's files. Settings you made earlier in Hub may stay in the laptop's
  firmware until NoOmen changes them.

### Safety details

The battery part is inherited from hp-charge-limit-rs, and these points come from its documentation:

- **Charging only:** it uses the laptop firmware's own charge switch. It never changes BIOS settings, and it cannot drain or
  disconnect the battery.
- **Refused, not guessed:** if your firmware has no such switch, the call is refused and nothing changes. The Diagnostics button
  only reads.
- **Undo is one click:** *Charge to full* pauses limiting, stopping the service returns charging to normal, and **Reset all**
  removes the service and sets charging back to normal first.
- **Omen is different:** it sends the same kind of commands as OMEN Gaming Hub (fans, power, lighting). It starts read-only, a
  thermal guard can force max fans, and the kill switch hands everything back to the laptop. It cannot be proven safe on every
  model, which is why the testing note below matters.
- **Optional driver:** PawnIO is installed only if you press Install, is checked for a valid signature, and can be removed.

## Which laptops?

Built for HP OMEN and Victus laptops **only**. On other brands the battery limiter will not work, because it needs HP's firmware
interface, and the Omen page has nothing to control. It was developed and tested on a **Victus 16 (RTX 3050)**. Controls that a laptop's
firmware does not offer are hidden or read-only, and other models are not tested. The battery limit needs firmware that allows
charge control, and not every HP model does: run the read-only diagnostics on the Battery page first.
The tested models, and the boards that upstream users confirmed for the battery limit, are listed in [docs/laptops.md](docs/laptops.md).
If your model works or fails, please open a **My laptop** issue and attach the file made by **Omen > Settings > Report Issue**.

## Install

1. Open [Releases](../../releases/latest) and download `NoOmen-v<version>-win-x64.zip` (not **Source code**).
2. Right-click the zip, choose **Extract All**, and open the folder. Keep the files together: `hp-charge-limit-gui.exe` (the
   dashboard) and `hp-charge-limit-tray.exe` (the tray) must stay in the same folder.
3. Run `hp-charge-limit-gui.exe`. It asks for administrator rights, which Omen needs. It also starts the tray (`hp-charge-limit-tray.exe`)
   by itself. If **Alt + +** (the `=` key, or the `+` on the number pad) does nothing, check that the NoOmen icon is in the taskbar tray,
   and if it is not, run `hp-charge-limit-tray.exe` once from the same folder.
4. **Windows may warn you and say "Windows protected your PC" or "Don't run".** This is because the app is not code-signed (a
   certificate costs money), not because it is known to be harmful. Only download it from this page. Click **More info**, then
   **Run anyway**, if you trust it. Some antivirus programs may also flag it for the same reason, and because programs that talk to
   laptop hardware often trigger such warnings. You can read all of the code in this repository, and the zip is built here by GitHub Actions.
5. On the Battery page, run **Diagnostics** first. Omen starts read-only: nothing changes until you press **Take control**.

To remove it: use **About > Reset all** in the app, then delete the folder.

## Build

Windows 10/11, the Rust toolchain, and the Windows SDK (for `rc.exe`).

```
cargo build --release --manifest-path gui/Cargo.toml
cargo build --release --manifest-path desktop/Cargo.toml --features tray
```

The dashboard is `hp-charge-limit-gui.exe` and the tray is `hp-charge-limit-tray.exe`. Keep them in the same folder.
The dashboard asks for administrator rights (needed for Omen). The repository also has a GitHub Actions workflow
(`Build Windows dashboard`) that builds both.

## Contributing

Reports from other laptops are the most useful thing you can send. How to report, and how to add a laptop or a fix in code, is in
[CONTRIBUTING.md](CONTRIBUTING.md). Releases are built by a GitHub Actions workflow when a `v*` tag is pushed.

## Credits

NoOmen stands on other people's work. Thank you to:

- **[Ohman](https://github.com/P4R1H/Ohman)** by P4R1H and the Ohman authors (GPL-3.0-or-later). The whole Omen tab is
  `ohman-rs`, a Rust port of Ohman.
- **[hp-charge-limit-rs](https://github.com/kralonur/hp-charge-limit-rs)** by kralonur and contributors (MIT or Apache-2.0).
  The charge limit service, the CLI, the tray and the firmware interface started from this project.
  The original README is kept as [docs/UPSTREAM-README.md](docs/UPSTREAM-README.md).
- **[PawnIO](https://pawnio.eu)** by namazso, the optional signed driver (LGPL-2.1-or-later modules).
- **[CapFrameX](https://github.com/CapFrameX/CapFrameX)** (MIT), the game-name list used by the benchmark.
- Fonts: IBM Plex, Anton, Barlow Semi Condensed, Big Shoulders Stencil Display and Space Mono (SIL Open Font License 1.1).

The full list with licences is in [THIRD_PARTY_NOTICES.txt](THIRD_PARTY_NOTICES.txt).

NoOmen is an independent project. It is not affiliated with, made by or endorsed by HP Inc. HP, OMEN and Victus are trademarks of HP Inc.

## Optional driver (PawnIO)

Omen works without any driver. If you want a more accurate CPU temperature, you can install **PawnIO** from
**Omen > Settings > Driver**. It is off until you press **Install**, and the button stays greyed out until you press **Take control**.

- **What it is:** a signed Windows driver by namazso ([pawnio.eu](https://pawnio.eu)), also used by FanControl and
  LibreHardwareMonitor. It lets the app read hardware registers, such as the CPU's own die temperature, power limits and throttle
  reasons. On some boards whose firmware refuses fan levels, it lets the app set them through the laptop's embedded controller.
  Without it, NoOmen works as before, with less detail.
- **What happens when you press Install:** NoOmen downloads PawnIO's official installer from `github.com/namazso/PawnIO.Setup`,
  checks that its signature is valid and from "namazso.eu", installs it silently, and deletes the installer. It gives up after
  3 minutes. If the download or check fails, nothing is installed. You may be asked to restart Windows to finish.
- **Extra safety for fans:** nothing is written to the embedded controller until it has recognised its own registers on your
  machine. The 2025 OMEN MAX is never written to (its registers are elsewhere).
- **Removing it:** use **Remove** in the same place (shown only if NoOmen installed it). **Reset all** can remove it too if you tick
  its box, which is off by default. Do not remove it if FanControl or LibreHardwareMonitor uses it.
- **The catch:** it is a kernel-mode driver with low-level hardware access. It is signed and widely used, but it is third-party
  code, and NoOmen is not responsible for it. Only install it if you want what it gives you. The signed module files are in
  `ohman-rs/third_party/PawnIO.Modules` (LGPL-2.1-or-later, unmodified). The driver installer is not part of this repository.

## Risk and disclaimer

NoOmen sends commands to your laptop's firmware (charging and, in Omen, fans, power, lighting and display). It was developed and
tested on **one laptop only** (a Victus 16 with an RTX 3050). On other models it may do nothing, do something different, or
misbehave. Possible effects include charging that does not stop, fans that run too fast or too slow, higher temperatures, or a
settings change you did not expect.

- **Use it at your own risk.** It is free software provided "as is", **without any warranty** of any kind. The author and
  contributors are **not responsible or liable** for any damage, data loss, hardware wear or failure, voided warranty, or any
  other harm that comes from using it. This is the same disclaimer as sections 15 and 16 of the GPL-3.0 licence in
  [LICENSE](LICENSE).
- If you install the optional **PawnIO** driver, you are installing third-party, kernel-level software. Read the section above first.
- It is **not affiliated with, made by, supported by or endorsed by HP**. Using it may affect your HP warranty. Check with HP if that matters to you.
- Run the read-only diagnostics first, leave Omen on read-only until you decide to press **Take control**, and watch your
  temperatures the first time. If anything looks wrong, use the kill switch or **Reset all**, or close the app and restart the laptop.
- Do not rely on it for anything where a failure would be costly or unsafe.

## Declaration (how it was made)

This project was built with a lot of help from AI. The code was written and edited with **Claude** (by Anthropic) working from
the author's instructions, on top of the existing open-source projects listed under Credits. It has **not** been independently
reviewed or security-audited, and it has **not** been tested on a range of laptops. Please read the code yourself before you trust
it, and report anything that looks wrong.

The author is a user of these laptops and not a professional firmware engineer, and cannot promise support or fixes. Bug reports and
laptop reports are welcome, but replies and fixes may be slow or may not come.

This is a hobby project, not a product. **New releases may be rare, or may not come at all.** Do not count on updates, new
features or support for new laptop models.

Tools used: Claude (Anthropic) for writing and reviewing code and documents; the Rust language and its libraries (see
[THIRD_PARTY_NOTICES.txt](THIRD_PARTY_NOTICES.txt)); GitHub and GitHub Actions for hosting and builds. The firmware commands come
mostly from the upstream projects credited above (Ohman and hp-charge-limit-rs).

## License

Because it includes Ohman, NoOmen as a whole is free software under the **GNU General Public License, version 3 or later**
([LICENSE](LICENSE)). The parts that came from hp-charge-limit-rs keep their own licence, MIT or Apache-2.0
([LICENSE-MIT](LICENSE-MIT), [LICENSE-APACHE](LICENSE-APACHE)). Ohman's own licence file is
[LICENSE-Ohman-GPL-3.0.txt](LICENSE-Ohman-GPL-3.0.txt).
