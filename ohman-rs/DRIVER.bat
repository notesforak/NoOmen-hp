@echo off
:: Ohman-rs: build, then a READ-ONLY check of the PawnIO driver on THIS laptop (CPU registers, EC map check).
:: Nothing is written: no MSR write, no EC write, no fan command. Takes about 10 seconds.
:: Compiler output goes to build_log.txt, the driver output to driver.txt.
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
echo Build OK. Reading the driver (read-only, about 10 seconds)...
echo.
target\release\ohman-cli.exe driver > driver.txt 2>&1
type driver.txt
echo.
echo Saved to driver.txt. Tell Claude: "check driver".
pause
