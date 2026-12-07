@echo off
setlocal
cd /d "%~dp0"

if not exist "HIDMaestro.Core.dll" (
    echo ERROR: HIDMaestro.Core.dll not found in %CD%
    echo Download it from https://github.com/hifihedgehog/HIDMaestro and place it next to Cargo.toml.
    exit /b 1
)

echo [1/3] Building HidBridge ^(C#^)...
dotnet build HidBridge\HidBridge.csproj -c Release
if errorlevel 1 exit /b 1

echo [2/3] Building Rust app...
cargo build --release
if errorlevel 1 exit /b 1

echo [3/3] Copying EXE to project root...
copy /Y "target\release\multi_mouse_controller.exe" "multi_mouse_controller.exe" >nul
if errorlevel 1 (
    echo ERROR: could not copy the EXE. Is it still running?
    exit /b 1
)

echo.
echo Done. Run multi_mouse_controller.exe as Administrator.
endlocal
