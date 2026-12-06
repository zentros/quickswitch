# Builds QuickSwitch and installs it for the current user (no admin needed):
#   %LOCALAPPDATA%\Programs\QuickSwitch\  QuickSwitch.exe, QS Launcher.exe, qs-launch.exe, qs.exe
#   Start menu shortcuts for both apps. Whichever one was running is started again (default: the
#   QuickSwitch tray app).
# Run from the repository root:  powershell -ExecutionPolicy Bypass -File scripts\install.ps1
$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
$dest = Join-Path $env:LOCALAPPDATA 'Programs\QuickSwitch'

Push-Location $repo
try { cargo build --release -p quickswitch -p qs-launcher -p qs-launch -p qs } finally { Pop-Location }

# Replace a running copy.
$running = Get-Process QuickSwitch, 'QS Launcher' -ErrorAction SilentlyContinue | Where-Object { $_.Path -like "$dest*" }
$launcherWasRunning = [bool]($running | Where-Object { $_.Name -eq 'QS Launcher' })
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
# Cargo can't put a space in a binary name.
Copy-Item (Join-Path $repo 'target\release\QSLauncher.exe') (Join-Path $dest 'QS Launcher.exe') -Force

$shell = New-Object -ComObject WScript.Shell
$programs = [Environment]::GetFolderPath('Programs')
foreach ($app in @(
        @{ Name = 'QuickSwitch'; Exe = 'QuickSwitch.exe'; Text = 'Quick Resume for PC games' },
        @{ Name = 'QS Launcher'; Exe = 'QS Launcher.exe'; Text = 'Full-screen game library with Quick Resume, for controllers' })) {
    $lnk = $shell.CreateShortcut((Join-Path $programs "$($app.Name).lnk"))
    $lnk.TargetPath = Join-Path $dest $app.Exe
    $lnk.WorkingDirectory = $dest
    $lnk.Description = $app.Text
    $lnk.Save()
}

if ($launcherWasRunning) {
    Start-Process (Join-Path $dest 'QS Launcher.exe')
    Write-Host "Installed to $dest. QS Launcher is running."
} else {
    Start-Process (Join-Path $dest 'QuickSwitch.exe')
    Write-Host "Installed to $dest. QuickSwitch is running (tray icon). Press Alt+F5 in a game to freeze it."
}
