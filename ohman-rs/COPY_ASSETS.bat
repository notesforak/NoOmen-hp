@echo off
:: Ohman-rs: copies the signed PawnIO modules (third_party), the fonts and the GPL-3.0 licence text out of the original source zip, once.
:: Called by CHECK.bat, CHECK_GUI.bat and DEMO.bat. Safe to run again.
cd /d "%~dp0"
if exist "third_party\PawnIO.Modules\IntelMSR.bin" if exist "fonts\OFL.txt" if exist "LICENSE" exit /b 0
if not exist "..\ohman-1.3.5.zip" (
    echo ohman-1.3.5.zip not found next to the ohman-rs folder.
    exit /b 1
)
set TMPX=%TEMP%\ohman-assets-%RANDOM%
powershell -NoProfile -Command "Expand-Archive -LiteralPath '..\ohman-1.3.5.zip' -DestinationPath '%TMPX%' -Force"
xcopy /E /I /Y "%TMPX%\ohman-1.3.5\third_party" "third_party" >nul
xcopy /E /I /Y "%TMPX%\ohman-1.3.5\fonts" "fonts" >nul
copy /Y "%TMPX%\ohman-1.3.5\LICENSE" "LICENSE" >nul
rmdir /S /Q "%TMPX%"
if not exist "third_party\PawnIO.Modules\IntelMSR.bin" (echo COPY FAILED: third_party not found in the zip. & exit /b 1)
if not exist "fonts\OFL.txt" (echo COPY FAILED: fonts not found in the zip. & exit /b 1)
if not exist "LICENSE" (echo COPY FAILED: LICENSE not found in the zip. & exit /b 1)
echo third_party, fonts and LICENSE copied.
exit /b 0
