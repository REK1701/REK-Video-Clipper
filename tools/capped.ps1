# Runs any command capped to 8 logical cores at BelowNormal priority (SYSTEM_RESOURCE_CAP_POLICY.txt).
# Usage: powershell -NoProfile -ExecutionPolicy Bypass -File tools\capped.ps1 cargo check -p foo
$exe = $args[0]
$rest = @(); if ($args.Length -gt 1) { $rest = $args[1..($args.Length-1)] }
$env:CARGO_BUILD_JOBS = "8"
$p = Start-Process -FilePath $exe -ArgumentList $rest -NoNewWindow -PassThru
try { $p.PriorityClass = "BelowNormal"; $p.ProcessorAffinity = [IntPtr]255 } catch {}
$p.WaitForExit()
exit $p.ExitCode
