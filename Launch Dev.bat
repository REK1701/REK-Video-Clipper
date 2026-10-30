@echo off
rem Starts the dev build of REK Video Clipper: target\release\REK Video Clipper.exe, the only copy.
rem It is built by tools\build-release.ps1 (or tools\fc-run.ps1); this file never builds.
start "" "%~dp0target\release\REK Video Clipper.exe"
