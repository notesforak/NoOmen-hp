@echo off
setlocal
cd /d "%~dp0"
echo.
echo ===== NoOmen: reset to last push =====
echo.

if not exist ".git" (
  echo No git repo in this folder yet. Push once first.
  pause
  exit /b 1
)

git fetch origin
if errorlevel 1 (
  echo Cannot reach GitHub. Check your internet and try again.
  pause
  exit /b 1
)

echo This throws away ALL changes in this Github folder since the last push.
echo New files that were never pushed will be deleted too.
echo Your project folder is NOT touched.
echo.
set "OK="
set /p OK=Type YES to continue: 
if /i not "%OK%"=="YES" (
  echo Cancelled. Nothing changed.
  pause
  exit /b 0
)

git reset --hard origin/main
if errorlevel 1 (
  echo Reset failed. Has anything been pushed yet?
  pause
  exit /b 1
)
git clean -fd

echo.
echo Done. This folder now matches GitHub.
pause
