@echo off
setlocal
cd /d "%~dp0"

echo %cmdcmdline% | "%SystemRoot%\System32\find.exe" /i "%~f0" >nul && set "DOUBLECLICK=1"

where dotnet >nul 2>nul
if errorlevel 1 (
    echo ERROR: dotnet not found. Install the .NET 10 SDK: https://dotnet.microsoft.com/download
    goto :fail
)

where cargo >nul 2>nul
if errorlevel 1 (
    echo ERROR: cargo not found. Install Rust: https://rustup.rs/
    goto :fail
)

if not exist "HIDMaestro.Core.dll" (
    echo ERROR: HIDMaestro.Core.dll not found in %CD%
    echo Download it from https://github.com/hifihedgehog/HIDMaestro/releases and place it next to Cargo.toml.
    goto :fail
)

echo [1/3] Building HidBridge (C#)...
dotnet build HidBridge\HidBridge.csproj -c Release
if errorlevel 1 goto :fail

echo [2/3] Building Rust app...
cargo build --release
if errorlevel 1 goto :fail

echo [3/3] Copying EXE to project root...
copy /Y "target\release\multi_mouse_controller.exe" "multi_mouse_controller.exe" >nul
if errorlevel 1 (
    echo ERROR: could not copy the EXE. Is multi_mouse_controller.exe still running?
    goto :fail
)

echo.
echo Done. Run multi_mouse_controller.exe as Administrator.
if defined DOUBLECLICK pause
exit /b 0

:fail
echo.
echo Build FAILED.
if defined DOUBLECLICK pause
exit /b 1
