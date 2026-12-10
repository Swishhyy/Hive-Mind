@echo off
setlocal EnableExtensions
cd /d "%~dp0"
if not exist .hive mkdir .hive
set "HIVE_MODE=local"
if "%~1"=="" goto mode_ready
if /I "%~1"=="--help" goto help
if /I "%~1"=="-h" goto help
if /I "%~1"=="--server" set "HIVE_MODE=server"
if /I "%~1"=="--client" set "HIVE_MODE=client"
if "%HIVE_MODE%"=="local" goto invalid_mode
if not "%~2"=="" goto invalid_mode
:mode_ready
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
if "%HIVE_MODE%"=="client" goto build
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
if "%HIVE_MODE%"=="server" goto server_build
if "%HIVE_MODE%"=="client" (
    cargo build --release --bin hive-mind-gui >.hive\build.log 2>&1
) else (
    cargo build --release --bin hive-mind-gui --bin hive-mind-server >.hive\build.log 2>&1
)
if errorlevel 1 (
    set "HIVE_ERROR=HM-1001: Build failed. See .hive/build.log."
    goto fail
)
if "%HIVE_MODE%"=="client" (
    start "" /wait "target\release\hive-mind-gui.exe" --client
) else (
    start "" /wait "target\release\hive-mind-gui.exe"
)
if errorlevel 1 (
    set "HIVE_ERROR=HM-1001: Application exited unexpectedly. See .hive/errors.log."
    goto fail
)
exit /b 0
:server_build
if not defined HIVE_API_TOKEN (
    for /f "usebackq delims=" %%T in (`powershell -NoProfile -Command "$s=Read-Host 'Server access token (at least 24 characters)' -AsSecureString; $p=[Runtime.InteropServices.Marshal]::SecureStringToBSTR($s); try {[Runtime.InteropServices.Marshal]::PtrToStringBSTR($p)} finally {[Runtime.InteropServices.Marshal]::ZeroFreeBSTR($p)}"`) do set "HIVE_API_TOKEN=%%T"
)
if not defined HIVE_API_TOKEN (
    set "HIVE_ERROR=HM-1002: Set HIVE_API_TOKEN to a strong token before launching server mode."
    goto fail
)
cargo build --release --no-default-features --bin hive-mind-server >.hive\build.log 2>&1
if errorlevel 1 (
    set "HIVE_ERROR=HM-1001: Server build failed. See .hive/build.log."
    goto fail
)
target\release\hive-mind-server.exe
if errorlevel 1 (
    set "HIVE_ERROR=HM-1001: Server exited unexpectedly. Check server output."
    goto fail
)
exit /b 0
:help
echo Usage: run.bat [--server ^| --client]
echo Default: local GUI + backend.
exit /b 0
:invalid_mode
set "HIVE_ERROR=HM-1001: Unknown or conflicting startup flags. Use --help."
goto fail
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
