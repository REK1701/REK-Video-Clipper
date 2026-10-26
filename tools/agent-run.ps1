# Builds a SEPARATE copy (target-agent) and runs it on control port 9877 with its own data folder,
# so testing never closes or disturbs the app the user is working in (port 9876, target\release).
# Use with:  $env:FCPORT=9877  node tools/fcctl.mjs <method> '<json>'
Set-Location (Split-Path $PSScriptRoot -Parent)
try { $env:FCPORT = "9877"; node tools/fcctl.mjs app.quit | Out-Null } catch {}
Start-Sleep -Seconds 1
Get-Process filmcraft -ErrorAction SilentlyContinue | Where-Object { $_.Path -like "*target-agent*" } | Stop-Process -Force
Start-Sleep -Milliseconds 500
$env:CARGO_TARGET_DIR = "target-agent"
& powershell -NoProfile -ExecutionPolicy Bypass -File "tools\capped.ps1" cargo build --release -p filmcraft
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
$data = Join-Path $env:TEMP "rek-agent-data"
New-Item -ItemType Directory -Force $data | Out-Null
$tok = (Get-Content "tools\.token" -ErrorAction SilentlyContinue)
$env:FILMCRAFT_CONTROL_TOKEN = $tok
Start-Process -FilePath "target-agent\release\filmcraft.exe" -ArgumentList "--control", "9877", "--data-dir", $data, "--no-recover" -WorkingDirectory (Get-Location)
Start-Sleep -Seconds 7
