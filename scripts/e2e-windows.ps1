$ErrorActionPreference = 'Stop'
# End-to-end check of the Windows app: launch a windowed fake game through qs-launch, freeze it
# with Alt+F5 (simulated), relaunch to resume, freeze again, restart QuickSwitch, relaunch, exit.
# Uses a temporary state/config folder, so your real QuickSwitch settings are untouched.
# Needs an interactive desktop. Build first:  cargo build --release --workspace
$root = Join-Path (Split-Path -Parent $PSScriptRoot) 'target\release'
$scratch = Join-Path $env:TEMP 'quickswitch-e2e'
Remove-Item -Recurse -Force $scratch -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force "$scratch\state", "$scratch\config" | Out-Null
$env:QS_STATE_DIR = "$scratch\state"
$env:QS_CONFIG_DIR = "$scratch\config"
Set-Content "$scratch\config\config.toml" "hotkey = `"Alt+F5`"`nevict_on_freeze = true`nhide_frozen_windows = true`nstart_with_windows = false" -Encoding ascii

Add-Type @'
using System; using System.Runtime.InteropServices;
public static class W {
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern void keybd_event(byte vk, byte scan, uint flags, UIntPtr extra);
  public static void AltF5() { keybd_event(0x12,0,0,UIntPtr.Zero); keybd_event(0x74,0,0,UIntPtr.Zero); keybd_event(0x74,0,2,UIntPtr.Zero); keybd_event(0x12,0,2,UIntPtr.Zero); }
}
'@

function Suspended($p) { $p.Refresh(); ($p.Threads | Where-Object { $_.WaitReason -eq 'Suspended' }).Count }
function Sessions { (Get-Content "$scratch\state\sessions.json" -Raw | ConvertFrom-Json) | ForEach-Object { "  session '$($_.title)' frozen=$($null -ne $_.frozen_at_ms) evicted=$($_.evicted) moved=$([math]::Round($_.bytes_evicted/1MB)) MB" } }

$game = $null
$app = Start-Process "$root\QuickSwitch.exe" -ArgumentList '--background' -PassThru
try {
    Start-Sleep 2
    # The "game": a PowerShell window, started through qs-launch like Steam would.
    $exe = "$root\fake-window-game.exe"
    $args = "`"$exe`" --mb 300 --window `"QS Test Game`" --tick-file `"$scratch\tick`""
    $stub = Start-Process "$root\qs-launch.exe" -ArgumentList $args -PassThru
    for ($i = 0; $i -lt 60 -and -not $game; $i++) { Start-Sleep -Milliseconds 250; $game = Get-Process fake-window-game | Where-Object { $_.MainWindowTitle -eq 'QS Test Game' } | Select-Object -First 1 }
    $hwnd = $game.MainWindowHandle
    "1. launched via qs-launch: game pid $($game.Id), stub alive=$(-not $stub.HasExited)"
    [W]::SetForegroundWindow($hwnd) | Out-Null
    Start-Sleep -Milliseconds 500

    [W]::AltF5()
    Start-Sleep 2
    "2. Alt+F5: window visible=$([W]::IsWindowVisible($hwnd)), suspended threads=$(Suspended $game)/$($game.Threads.Count), stub exited=$($stub.HasExited)"
    Sessions

    $stub2 = Start-Process "$root\qs-launch.exe" -ArgumentList $args -PassThru
    Start-Sleep 3
    $copies = (Get-Process fake-window-game | Where-Object { $_.MainWindowTitle -eq 'QS Test Game' }).Count
    "3. relaunch: window visible=$([W]::IsWindowVisible($hwnd)), suspended threads=$(Suspended $game), game copies=$copies, game in front=$([W]::GetForegroundWindow() -eq $hwnd), new stub alive=$(-not $stub2.HasExited)"
    Sessions

    [W]::AltF5()
    Start-Sleep 2
    "4. Alt+F5 again: window visible=$([W]::IsWindowVisible($hwnd)), suspended=$(Suspended $game), stub exited=$($stub2.HasExited)"

    Stop-Process -Id $app.Id
    Start-Sleep 1
    $app = Start-Process "$root\QuickSwitch.exe" -ArgumentList '--background' -PassThru
    Start-Sleep 2
    $stub3 = Start-Process "$root\qs-launch.exe" -ArgumentList $args -PassThru
    Start-Sleep 3
    "5. QuickSwitch restarted, relaunch: window visible=$([W]::IsWindowVisible($hwnd)), suspended=$(Suspended $game), game copies=$((Get-Process fake-window-game | Where-Object { $_.MainWindowTitle -eq 'QS Test Game' }).Count), stub alive=$(-not $stub3.HasExited)"

    Stop-Process -Id $game.Id
    Start-Sleep 7
    "6. game exited: stub exited=$($stub3.HasExited), sessions left=$(([regex]::Matches((Get-Content "$scratch\state\sessions.json" -Raw), '"id"')).Count)"
}
finally {
    Get-Process QuickSwitch, qs-launch -ErrorAction SilentlyContinue | Stop-Process -Force
    Get-Process fake-window-game -ErrorAction SilentlyContinue | Where-Object { $_.MainWindowTitle -eq 'QS Test Game' } | Stop-Process -Force
    if ($game) { Stop-Process -Id $game.Id -Force -ErrorAction SilentlyContinue }
    "ACTIVITY:"; Get-Content "$scratch\state\activity.log" -ErrorAction SilentlyContinue | ForEach-Object { "  $_" }
    if (Test-Path "$scratch\state\crash.log") { "CRASH LOG:"; Get-Content "$scratch\state\crash.log" | Select-Object -First 15 }
}


