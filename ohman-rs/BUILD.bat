@echo off
:: Ohman-rs: build the real app (ohman.exe) for you or your friends.
:: Result: dist\ohman.exe plus the licence files. Send the whole dist folder (or just ohman.exe: it carries its fonts and driver modules inside).
:: The compiler output is saved to build_log_gui.txt.
cd /d "%~dp0"
call COPY_ASSETS.bat
if errorlevel 1 (
    pause
    exit /b 1
)
rustup default stable
echo Building ohman.exe (the first build downloads and compiles the window libraries: several minutes) ...
:: -j 2: a low-memory PC runs out of virtual memory with many compilers at once ("paging file is too small").
set CARGO_BUILD_JOBS=2
cargo build --release --features gui -j 2 > build_log_gui.txt 2>&1
set BUILDERR=%errorlevel%
type build_log_gui.txt
if not "%BUILDERR%"=="0" (
    echo.
    echo BUILD FAILED. The errors are saved in build_log_gui.txt.
    pause
    exit /b 1
)
if not exist "target\release\ohman.exe" (
    echo ohman.exe was not produced. Look at build_log_gui.txt.
    pause
    exit /b 1
)
if not exist dist mkdir dist
copy /Y "target\release\ohman.exe" "dist\ohman.exe" >nul
copy /Y "LICENSE" "dist\LICENSE" >nul
copy /Y "README.md" "dist\README.md" >nul
xcopy /E /I /Y "third_party" "dist\third_party" >nul
if not exist "dist\fonts" mkdir "dist\fonts"
copy /Y "fonts\OFL.txt" "dist\fonts\OFL.txt" >nul
echo.
echo Done: dist\ohman.exe
pause
