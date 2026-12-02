@echo off
:: Ohman-rs: build the library WITH the window code (feature "gui": eframe/egui). The first run downloads and builds egui: a few minutes.
:: Compiler output goes to build_log_gui.txt (the next Claude reads it). Nothing is run, nothing is written to the laptop.
cd /d "%~dp0"
call COPY_ASSETS.bat
if errorlevel 1 (
    pause
    exit /b 1
)
rustup default stable
echo Building with --features gui ...
:: -j 2: the last run died with "paging file is too small" (os error 1455) = out of memory with many rustc in parallel. Not a code error.
set CARGO_BUILD_JOBS=2
cargo build --release --features gui -j 2 > build_log_gui.txt 2>&1
set BUILDERR=%errorlevel%
type build_log_gui.txt
if not "%BUILDERR%"=="0" (
    echo.
    echo BUILD FAILED. The errors are saved in build_log_gui.txt. Tell Claude: "continue the job".
    pause
    exit /b 1
)
echo.
echo GUI build OK. Tell Claude: "continue the job".
pause
