@echo off
:: Ohman-rs: build, then run the whole engine on SIMULATED hardware for about 20 seconds.
:: Nothing is written to the laptop's firmware, the state file or Windows' power settings.
:: Compiler output goes to build_log.txt, the demo output to demo.txt.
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
echo Building...
cargo build --release > build_log.txt 2>&1
set BUILDERR=%errorlevel%
type build_log.txt
if not "%BUILDERR%"=="0" (
    echo.
    echo BUILD FAILED. The errors are saved in build_log.txt. Tell Claude: "check build log".
    pause
    exit /b 1
)
echo.
echo Build OK. Running the engine demo (about 20 seconds)...
echo.
target\release\ohman-cli.exe demo > demo.txt 2>&1
type demo.txt
echo.
echo Saved to demo.txt. Tell Claude: "check demo".
pause
