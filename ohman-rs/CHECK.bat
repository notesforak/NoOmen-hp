@echo off
:: Ohman-rs: build, then run the READ-ONLY check. Nothing is written to the laptop.
:: Compiler output is saved to build_log.txt (the next Claude reads it). Check output goes to check.txt.
net session >nul 2>&1
if errorlevel 1 (
    powershell -NoProfile -Command "Start-Process -Verb RunAs -FilePath '%~f0'"
    exit /b
)
cd /d "%~dp0"
call COPY_ASSETS.bat
if errorlevel 1 (
    pause
    exit /b 1
)
:: First run on a new PC: rustup has no default toolchain yet. This installs/selects stable (does nothing if already set).
rustup default stable
echo Building...
cargo build --release > build_log.txt 2>&1
set BUILDERR=%errorlevel%
type build_log.txt
if not "%BUILDERR%"=="0" (
    echo.
    echo BUILD FAILED. The errors are saved in build_log.txt. Tell Claude: "continue the job".
    pause
    exit /b 1
)
echo.
echo Build OK. Running the read-only check...
echo.
target\release\ohman-cli.exe read > check.txt 2>&1
type check.txt
echo.
echo Saved to check.txt. Paste this output to Claude.
pause
