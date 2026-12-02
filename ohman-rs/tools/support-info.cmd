@echo off
:: Collects the information needed to add your laptop model to Ohman (no personal data). Asks for admin once.
:: Runs "ohman --support": read-only BIOS queries, the driver, HID lighting, OMEN Gaming Hub's own answers, the log digest.
:: The result is printed here and saved as support-info.txt next to the exe: paste it into a "New laptop support" issue.
setlocal
cd /d "%~dp0"
net session >nul 2>&1
if %errorlevel% neq 0 (
  powershell -NoProfile -Command "Start-Process -FilePath '%~f0' -Verb RunAs"
  exit /b
)
set EXE=
for %%F in ("%~dp0..\ohman.exe" "%~dp0ohman.exe" "%~dp0..\ohman-cli.exe" "%~dp0ohman-cli.exe" "%~dp0..\target\release\ohman-cli.exe") do (
  if not defined EXE if exist %%F set EXE=%%~F
)
if not defined EXE (
  echo ohman.exe was not found next to the tools folder. Run this from the folder you unzipped.
  echo.
  pause
  exit /b 1
)
"%EXE%" --support
echo.
echo (The list of the keyboard's lighting is separate:  "%EXE%" --lamps)
echo.
pause
