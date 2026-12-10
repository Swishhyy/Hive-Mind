@echo off
setlocal
cd /d "%~dp0"
if not exist .hive mkdir .hive
where cargo >nul 2>&1
if errorlevel 1 (
    set "HIVE_ERROR=HM-1001: Rust/Cargo not found. Install from https://rustup.rs/."
    goto fail
)
if not "%~1"=="" (
    cargo run --release --no-default-features --bin hive-mind -- %*
    exit /b
)
cargo build --release --bin hive-mind-gui --bin hive-mind-server >.hive\build.log 2>&1
if errorlevel 1 (
    set "HIVE_ERROR=HM-1001: Build failed. See .hive/build.log."
    goto fail
)
start "" /wait "target\release\hive-mind-gui.exe"
if errorlevel 1 (
    set "HIVE_ERROR=HM-1001: Application exited unexpectedly. See .hive/errors.log."
    goto fail
)
exit /b 0
:fail
echo %HIVE_ERROR%>>.hive\errors.log
echo %HIVE_ERROR%
powershell -NoProfile -Command "Add-Type -AssemblyName System.Windows.Forms; [System.Windows.Forms.MessageBox]::Show($env:HIVE_ERROR,'Hive-Mind error',0,16)" >nul
if errorlevel 1 pause
exit /b 1
