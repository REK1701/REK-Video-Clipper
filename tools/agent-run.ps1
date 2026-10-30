# Starts a PRIVATE copy of the dev build on control port 9877 with its own data folder, beside the app the user is
# working in (port 9876). It never builds and there is no second exe: it runs target\release\REK Video Clipper.exe, the one
# copy, which tools\fc-run.ps1 (or whoever changed the code) rebuilds. Use with:
#   $env:FCPORT=9877; node tools/fcctl.mjs <method> '<json>'
Set-Location (Split-Path $PSScriptRoot -Parent)
try { $env:FCPORT = "9877"; node tools/fcctl.mjs app.quit | Out-Null } catch {}
Start-Sleep -Seconds 1
$data = Join-Path $env:TEMP "rek-agent-data"
New-Item -ItemType Directory -Force $data | Out-Null
$tok = (Get-Content "tools\.token" -ErrorAction SilentlyContinue)
$env:FILMCRAFT_CONTROL_TOKEN = $tok
Start-Process -FilePath "target\release\REK Video Clipper.exe" -ArgumentList "--control", "9877", "--data-dir", $data, "--no-recover" -WorkingDirectory (Get-Location)
Start-Sleep -Seconds 7
