# Building Ohman for friends

You need a Windows 10/11 x64 PC with internet for the first build.

1. Install **Rust** from https://rustup.rs (choose the default, `x86_64-pc-windows-msvc`).
2. Install the **Visual Studio Build Tools** (https://visualstudio.microsoft.com/downloads/, "Build Tools for Visual Studio") with the
   workload **Desktop development with C++**. It brings the linker and the Windows SDK (`rc.exe`), which put the icon and the
   administrator manifest into the exe.
3. Keep `ohman-1.3.5.zip` (the original source) next to the `ohman-rs` folder. The first build copies the signed PawnIO modules,
   the fonts and the licence text out of it.
4. Double-click `BUILD.bat` in `ohman-rs`. The first build downloads and compiles the window libraries and takes several minutes
   (it uses two compiler jobs on purpose: more can run a low-memory PC out of virtual memory).
5. Send `dist\ohman.exe` to your friend. It is one file: fonts and driver modules are inside. Send `dist\LICENSE` and the
   `dist\third_party` / `dist\fonts` licence files with it (they are part of the GPL / LGPL / OFL terms).

Your friend runs `ohman.exe`, accepts the administrator prompt once, and that is all. The settings, log and benchmark runs appear
beside the exe, so put it in its own folder.

If the build fails, the compiler output is in `build_log_gui.txt`.
