@echo off
cd /d "%~dp0.."
if exist desktop-pilot.exe (
    desktop-pilot.exe --demo
) else (
    cargo run --locked --release -- --demo
)
set result=%errorlevel%
pause
exit /b %result%
