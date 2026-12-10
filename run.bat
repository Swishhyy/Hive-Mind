@echo off
setlocal
cd /d "%~dp0"
where cargo >nul 2>&1
if errorlevel 1 (
    echo Rust/Cargo is required. Install Rust from https://rustup.rs/ and retry.
    exit /b 1
)
if "%~1"=="" (
    if not exist hive.json (
        cargo run --release -- init
        if errorlevel 1 exit /b 1
    )
    cargo run --release -- --help
    exit /b
)
cargo run --release -- %*
exit /b %errorlevel%
