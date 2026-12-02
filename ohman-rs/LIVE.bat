@echo off
:: Ohman-rs: build, then run the engine on the REAL firmware of THIS laptop, briefly (item 4 `live`).
::   A) quick:  Balanced mode + Auto fans for about 12 seconds, then the fans go back to the firmware's own curve.
::   B) fan:    the same, plus Max fan for 15 seconds (the fans should get loud), then back to Auto.
:: No state file is written, the Windows power slider and OMEN Gaming Hub are left alone, the keyboard is not touched.
:: To undo anything at any time: close this window (or reboot): the firmware returns to its own fan curve by itself.
:: Compiler output goes to build_log.txt, the run output to live.txt.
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
echo Build OK.
echo   A = quick (mode + auto fans, about 12 s)
echo   B = quick + Max fan test (about 40 s)
choice /c AB /n /m "Press A or B: "
if errorlevel 2 (
    target\release\ohman-cli.exe live fan > live.txt 2>&1
) else (
    target\release\ohman-cli.exe live > live.txt 2>&1
)
type live.txt
echo.
echo Saved to live.txt. Tell Claude: "check live" and say whether the fans behaved.
pause
