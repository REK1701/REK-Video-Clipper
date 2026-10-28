# Rebuild (release, capped to 8 cores / BelowNormal) and relaunch with the control channel on 9876.
Set-Location (Split-Path $PSScriptRoot -Parent)
try { node tools/fcctl.mjs app.quit | Out-Null } catch {}
Start-Sleep -Seconds 1
# only this folder's dev build: an installed FilmCraft is also called filmcraft.exe and must stay open
$dev = Join-Path (Get-Location) 'target\release\filmcraft.exe'
Get-Process filmcraft -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $dev } | Stop-Process -Force
Start-Sleep -Milliseconds 500
$rec = Join-Path $env:APPDATA 'FilmCraft\Recovery'
Remove-Item -Recurse -Force $rec -ErrorAction SilentlyContinue
& powershell -NoProfile -ExecutionPolicy Bypass -File "tools\capped.ps1" cargo build --release -p filmcraft
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
$tok = (Get-Content "tools\.token" -ErrorAction SilentlyContinue)
if (-not $tok) { $tok = -join ((1..32) | ForEach-Object { '{0:x2}' -f (Get-Random -Maximum 256) }); Set-Content "tools\.token" $tok -NoNewline }
$env:FILMCRAFT_CONTROL_TOKEN = $tok
Start-Process -FilePath "target\release\filmcraft.exe" -ArgumentList "--control", "9876" -WorkingDirectory (Get-Location)
Start-Sleep -Seconds 7
