@echo off
:: Ohman-rs: build with the window (feature gui) and open it.
::   GUI.bat        = window on SIMULATED hardware (nothing reaches the laptop, no state file)
::   GUI.bat real   = window on the REAL firmware (run as administrator; no state file, OGH and keyboard untouched, fans handed back on close)
cd /d "%~dp0"
call COPY_ASSETS.bat
if errorlevel 1 (
    pause
    exit /b 1
)
rustup default stable
echo Building with --features gui ...
cargo build --release --features gui > build_log_gui.txt 2>&1
set BUILDERR=%errorlevel%
type build_log_gui.txt
if not "%BUILDERR%"=="0" (
    echo.
    echo BUILD FAILED. The errors are saved in build_log_gui.txt. Tell Claude: "continue the job".
    pause
    exit /b 1
)
if /i "%1"=="real" (
    target\release\ohman-cli.exe gui
) else (
    target\release\ohman-cli.exe gui demo
)
pause
