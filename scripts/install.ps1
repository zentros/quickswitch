# Builds QuickSwitch and installs it for the current user (no admin needed):
#   %LOCALAPPDATA%\Programs\QuickSwitch\  QuickSwitch.exe, qs-launch.exe, qs.exe
#   Start menu shortcut, and QuickSwitch starts in the tray.
# Run from the repository root:  powershell -ExecutionPolicy Bypass -File scripts\install.ps1
$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
$dest = Join-Path $env:LOCALAPPDATA 'Programs\QuickSwitch'

Push-Location $repo
try { cargo build --release -p quickswitch -p qs-launch -p qs } finally { Pop-Location }

# Replace a running copy.
$running = Get-Process QuickSwitch -ErrorAction SilentlyContinue | Where-Object { $_.Path -like "$dest*" }
if ($running) {
    # Quit through the app would resume frozen games; a forced stop leaves them frozen but the
    # journal and session list let the new copy pick them up again.
    $running | Stop-Process -Force
    $running | Wait-Process -Timeout 10 -ErrorAction SilentlyContinue
    Start-Sleep -Milliseconds 300
}
New-Item -ItemType Directory -Force $dest | Out-Null
foreach ($exe in 'QuickSwitch.exe', 'qs-launch.exe', 'qs.exe') {
    Copy-Item (Join-Path $repo "target\release\$exe") $dest -Force
}

$menu = Join-Path ([Environment]::GetFolderPath('Programs')) 'QuickSwitch.lnk'
$shell = New-Object -ComObject WScript.Shell
$lnk = $shell.CreateShortcut($menu)
$lnk.TargetPath = Join-Path $dest 'QuickSwitch.exe'
$lnk.Description = 'Quick Resume for PC games'
$lnk.Save()

Start-Process (Join-Path $dest 'QuickSwitch.exe')
Write-Host "Installed to $dest. QuickSwitch is running (tray icon). Press Alt+F5 in a game to freeze it."
