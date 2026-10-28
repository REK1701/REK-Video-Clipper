@echo off
rem Starts the dev build of REK Video Clipper: target\release\filmcraft.exe, the only copy.
rem It is rebuilt by tools\fc-run.ps1, or by whoever changed the code; this file never builds.
start "" "%~dp0target\release\filmcraft.exe"
