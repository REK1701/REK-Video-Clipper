# Builds the program as target\release\REK Video Clipper.exe: the only exe of the project (Launch Dev.bat, tools\fc-run.ps1
# and the installer all use it). Cargo cannot name a binary with spaces, so it builds rek-video-clipper.exe and this
# script gives the result its real name. Capped to 8 cores at BelowNormal (tools\capped.ps1).
#   powershell -NoProfile -ExecutionPolicy Bypass -File tools\build-release.ps1
Set-Location (Split-Path $PSScriptRoot -Parent)
& powershell -NoProfile -ExecutionPolicy Bypass -File "tools\capped.ps1" cargo build --release -p filmcraft
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
$built = 'target\release\rek-video-clipper.exe'
$named = 'target\release\REK Video Clipper.exe'
if (-not (Test-Path $built)) { Write-Host "Cargo did not produce $built" -ForegroundColor Red; exit 1 }
# a program that is still running cannot be replaced: say so instead of leaving the old one
try { Move-Item -LiteralPath $built -Destination $named -Force -ErrorAction Stop }
catch { Write-Host "Close REK Video Clipper first: $named is in use." -ForegroundColor Red; exit 1 }
# the old name from before the rename is not kept
Remove-Item -LiteralPath 'target\release\filmcraft.exe', 'target\release\filmcraft.pdb', 'target\release\filmcraft.d' -ErrorAction SilentlyContinue
Get-Item -LiteralPath $named | Format-Table Name, LastWriteTime, @{n = 'MB'; e = { [math]::Round($_.Length / 1MB, 1) } }
