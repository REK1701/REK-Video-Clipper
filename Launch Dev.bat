@echo off
rem Starts the newest dev build of REK Video Clipper.
rem Build with tools\fc-run.ps1 (target\release) or tools\agent-run.ps1 (target-agent, runs beside an open app).
set "A=%~dp0target\release\filmcraft.exe"
set "B=%~dp0target-agent\release\filmcraft.exe"
if not exist "%B%" (start "" "%A%" & exit /b)
if not exist "%A%" (start "" "%B%" & exit /b)
for /f %%i in ('powershell -NoProfile -Command "if ((Get-Item '%B%').LastWriteTime -gt (Get-Item '%A%').LastWriteTime) {'B'} else {'A'}"') do set "W=%%i"
if "%W%"=="B" (start "" "%B%") else (start "" "%A%")
