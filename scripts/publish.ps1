# Publishes SonarLite to a stable folder (the autostart entry points there), restarting it
# if it was running.
param(
    [string]$Destination = (Join-Path $env:LOCALAPPDATA 'Programs\SonarLite'),
    # Start the app after publishing even if it was not running.
    [switch]$Start
)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$exe = Join-Path $Destination 'SonarLite.exe'
$built = Join-Path $root 'rust\target\release\SonarLite.exe'

# Build first, so a compile error never leaves you without the running app (and its audio).
cargo build --release -p sonarlite-app --manifest-path (Join-Path $root 'rust\Cargo.toml')
if ($LASTEXITCODE -ne 0) { throw 'build failed, running app left untouched' }

$wasRunning = [bool](Get-Process SonarLite -ErrorAction SilentlyContinue)
if ($wasRunning) {
    # Clean exit: stops Sonar through its own shutdown sequence.
    $running = (Get-Process SonarLite | Select-Object -First 1).Path
    Start-Process $running -ArgumentList '--exit' -Wait
    while (Get-Process SonarLite -ErrorAction SilentlyContinue) { Start-Sleep -Milliseconds 200 }
}

New-Item -ItemType Directory -Force $Destination | Out-Null
Copy-Item $built $exe -Force

if ($wasRunning -or $Start) {
    Start-Process $exe -ArgumentList '--minimized'
}
"Published to $exe"
