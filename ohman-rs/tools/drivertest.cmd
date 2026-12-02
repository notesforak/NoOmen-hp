@echo off
:: Why is the driver not working? Asks PawnIO, the CPU registers and the EC what they say on this machine and
:: writes driver-check.txt next to the exe. Read-only except for the optional fan test, which asks first. Asks for admin once.
:: The fan test raises the fans for about fifteen seconds to find which EC register drives them. It never slows them down,
:: hands them back afterwards, and is the most useful thing to send for a new board. Say no to skip it.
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
echo.
echo The fan test raises your fans for about fifteen seconds to find which register controls them.
echo It never slows them down, and it hands them back afterwards. Skip it if the machine is busy.
set /p YN=Run the fan test as well? [y/N] 
set FT=
if /i "%YN%"=="y" set FT=--fantest
if /i "%YN%"=="yes" set FT=--fantest
"%EXE%" --driver %FT%
echo.
echo Paste driver-check.txt into the issue. (Defender detections are not in it: Windows Security > Protection history.)
echo.
pause
