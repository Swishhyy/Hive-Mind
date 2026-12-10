@echo off
setlocal EnableExtensions
cd /d "%~dp0"
if not exist .hive mkdir .hive
if exist "%USERPROFILE%\.cargo\bin\cargo.exe" set "PATH=%USERPROFILE%\.cargo\bin;%PATH%"
where cargo >nul 2>&1
if errorlevel 1 (
    choice /C YN /N /M "Rust/Cargo is required. Install via Windows Package Manager? [Y/N] "
    if errorlevel 2 goto rust_declined
    where winget >nul 2>&1
    if errorlevel 1 goto no_winget
    winget install --id Rustlang.Rustup -e --accept-package-agreements --accept-source-agreements
    if errorlevel 1 goto rust_failed
)
if exist "%USERPROFILE%\.cargo\bin\cargo.exe" set "PATH=%USERPROFILE%\.cargo\bin;%PATH%"
where cargo >nul 2>&1
if errorlevel 1 goto rust_failed
where rustc >nul 2>&1
if errorlevel 1 goto rust_failed
if not "%~1"=="" (
    cargo run --release --no-default-features --bin hive-mind -- %*
    exit /b
)
rem Rust MSVC requires the Visual C++ linker. vswhere detects installed build tools.
set "VSWHERE=%ProgramFiles(x86)%\Microsoft Visual Studio\Installer\vswhere.exe"
if not exist "%VSWHERE%" goto missing_msvc
"%VSWHERE%" -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath >.hive\vswhere.log
for %%A in (.hive\vswhere.log) do if %%~zA EQU 0 goto missing_msvc
goto optional
:missing_msvc
choice /C YN /N /M "Visual C++ Build Tools are required for Rust MSVC. Install them? [Y/N] "
if errorlevel 2 (
    set "HIVE_ERROR=HM-1001: Visual C++ build tools installation declined."
    goto fail
)
where winget >nul 2>&1
if errorlevel 1 goto no_winget
winget install --id Microsoft.VisualStudio.2022.BuildTools -e --accept-package-agreements --accept-source-agreements --override "--wait --passive --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"
if errorlevel 1 (
    set "HIVE_ERROR=HM-1001: Visual C++ build tools installation failed."
    goto fail
)
:optional
where ollama >nul 2>&1
if not errorlevel 1 goto git_check
choice /C YN /N /M "Optional: Install Ollama for local AI? [Y/N] "
if errorlevel 2 goto git_check
where winget >nul 2>&1
if errorlevel 1 (
    echo Windows Package Manager unavailable. Install Ollama manually if needed.
    goto git_check
)
winget install --id Ollama.Ollama -e --accept-package-agreements --accept-source-agreements
if errorlevel 1 echo Ollama installation failed; continuing without it.
:git_check
where git >nul 2>&1
if not errorlevel 1 goto build
choice /C YN /N /M "Optional: Install Git for isolated development worktrees? [Y/N] "
if errorlevel 2 goto build
where winget >nul 2>&1
if errorlevel 1 goto build
winget install --id Git.Git -e --accept-package-agreements --accept-source-agreements
if errorlevel 1 echo Git installation failed; continuing without it.
:build
rem Refresh PATH after installers; most Rust/MSVC tooling does its own linker discovery.
if exist "%ProgramFiles%\Git\cmd\git.exe" set "PATH=%ProgramFiles%\Git\cmd;%PATH%"
if exist "%LOCALAPPDATA%\Programs\Ollama\ollama.exe" set "PATH=%LOCALAPPDATA%\Programs\Ollama;%PATH%"
echo Building Hive-Mind; the first build may take several minutes.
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
:rust_declined
set "HIVE_ERROR=HM-1001: Rust installation declined."
goto fail
:rust_failed
set "HIVE_ERROR=HM-1001: Rust installation failed or PATH has not refreshed. Restart the launcher."
goto fail
:no_winget
set "HIVE_ERROR=HM-1001: Windows Package Manager unavailable. Install required dependencies manually."
:fail
echo %HIVE_ERROR%>>.hive\errors.log
echo %HIVE_ERROR%
powershell -NoProfile -Command "Add-Type -AssemblyName System.Windows.Forms; [System.Windows.Forms.MessageBox]::Show($env:HIVE_ERROR,'Hive-Mind error',0,16)" >nul
if errorlevel 1 pause
exit /b 1
