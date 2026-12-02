@echo off
:: Ohman-rs: build, then the READ-ONLY support report of THIS laptop (board, BIOS answers, driver, OGH logs, current state).
:: Nothing is applied or written to the laptop. Takes about 20 seconds.
:: Compiler output goes to build_log.txt, the report to support_report.txt (also printed here).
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
echo Build OK. Creating the support report (read-only, about 20 seconds)...
echo.
target\release\ohman-cli.exe report > report_out.txt 2>&1
type report_out.txt
echo.
echo Saved to support_report.txt and report_out.txt. Tell Claude: "check report".
pause
