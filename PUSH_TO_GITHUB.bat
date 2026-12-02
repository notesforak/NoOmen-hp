@echo off
setlocal enabledelayedexpansion
cd /d "%~dp0"
echo.
echo ===== NoOmen: push to GitHub =====
echo.

where git >nul 2>nul
if errorlevel 1 (
  echo Git is not installed. Install it from https://git-scm.com then run this again.
  pause
  exit /b 1
)

if not exist ".git" (
  echo First run: setting up the repo here.
  git init
  git branch -M main
  git remote add origin https://github.com/notesforak/NoOmen-hp.git
)

set "EM="
for /f "delims=" %%a in ('git config user.email') do set "EM=%%a"
if not defined EM (
  echo.
  echo Git needs a name and your GitHub private email, one time only.
  echo Find the email at GitHub - Settings - Emails - the one ending in users.noreply.github.com
  set /p GN=Name: 
  set /p GE=Private email: 
  git config user.name "!GN!"
  git config user.email "!GE!"
)

git add -A

echo.
echo Checking for files that must not be uploaded...
git ls-files | findstr /i /r "\.state$ reset-backup \.mp4$ ^target/ \.log$"
if not errorlevel 1 (
  echo.
  echo STOP: the files listed above should not be uploaded.
  echo Remove them from this folder, then run this again.
  git reset >nul 2>nul
  pause
  exit /b 1
)
echo OK, none found.

echo.
set "MSG="
set /p MSG=Commit message (just press Enter for "Update"): 
if not defined MSG set "MSG=Update"

git diff --cached --quiet
if errorlevel 1 (
  git commit -m "!MSG!"
) else (
  echo No new changes to commit.
)

echo.
echo Pushing... a browser sign-in window may open the first time.
git push -u origin main
if errorlevel 1 (
  echo.
  echo PUSH FAILED. Read the message above. Nothing was forced or deleted.
  pause
  exit /b 1
)

echo.
echo Done. See it at https://github.com/notesforak/NoOmen-hp
pause
