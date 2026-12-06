$ErrorActionPreference = 'Stop'
# End-to-end check of the Windows app with a windowed fake game:
#   launch through qs-launch, Alt+F5 (freeze + screenshot), relaunch to resume, Alt+F5, Alt+F6
#   (resume last), simulated sleep and wake, Alt+F5, restart QuickSwitch, relaunch, game exit.
# Uses a temporary state/config folder, so your real QuickSwitch settings are untouched, but it
# stops any running QuickSwitch (reinstall or restart it afterwards).
# Needs an interactive desktop. Build first:  cargo build --release --workspace
$root = Join-Path (Split-Path -Parent $PSScriptRoot) 'target\release'
$scratch = Join-Path $env:TEMP 'quickswitch-e2e'
Get-Process QuickSwitch -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep -Milliseconds 500
Remove-Item -Recurse -Force $scratch -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force "$scratch\state", "$scratch\config" | Out-Null
$env:QS_STATE_DIR = "$scratch\state"
$env:QS_CONFIG_DIR = "$scratch\config"
@'
hotkey = "Alt+F5"
resume_hotkey = "Alt+F6"
evict_on_freeze = true
hide_frozen_windows = true
mute_frozen = true
notifications = true
freeze_on_sleep = true
manage_memory = true
start_with_windows = false
'@ | Set-Content "$scratch\config\config.toml" -Encoding ascii

Add-Type @'
using System; using System.Runtime.InteropServices;
public static class W {
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern void keybd_event(byte vk, byte scan, uint flags, UIntPtr extra);
  static void Alt(byte vk) { keybd_event(0x12,0,0,UIntPtr.Zero); keybd_event(vk,0,0,UIntPtr.Zero); keybd_event(vk,0,2,UIntPtr.Zero); keybd_event(0x12,0,2,UIntPtr.Zero); }
  public static void AltF5() { Alt(0x74); }
  public static void AltF6() { Alt(0x75); }
}
'@

function Suspended($p) { $p.Refresh(); ($p.Threads | Where-Object { $_.WaitReason -eq 'Suspended' }).Count }
function Sessions { (Get-Content "$scratch\state\sessions.json" -Raw | ConvertFrom-Json) | ForEach-Object { "  session $($_.id) '$($_.title)' frozen=$($null -ne $_.frozen_at_ms) evicted=$($_.evicted) moved=$([math]::Round($_.bytes_evicted/1MB)) MB sleep=$($_.sleep_frozen)" } }
function Shots { (Get-ChildItem "$scratch\state\shots" -ErrorAction SilentlyContinue | ForEach-Object { "$($_.Name) ($([math]::Round($_.Length/1KB)) KB)" }) -join ', ' }
# Sends one request to the app over its named pipe and returns the reply line.
function Send-Qs($json) {
    $p = New-Object System.IO.Pipes.NamedPipeClientStream('.', "quickswitch-$env:USERNAME", [System.IO.Pipes.PipeDirection]::InOut)
    $p.Connect(3000)
    $w = New-Object System.IO.StreamWriter($p); $w.AutoFlush = $true
    $r = New-Object System.IO.StreamReader($p)
    $w.WriteLine($json); $reply = $r.ReadLine(); $p.Dispose(); $reply
}
function Toasts {
    [Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime] | Out-Null
    try { @([Windows.UI.Notifications.ToastNotificationManager]::History.GetHistory('QuickSwitch.App')).Length } catch { "unavailable" }
}

$game = $null
$app = Start-Process "$root\QuickSwitch.exe" -ArgumentList '--background' -PassThru
try {
    Start-Sleep 2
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
    "   screenshots: $(Shots)"
    Sessions

    $stub2 = Start-Process "$root\qs-launch.exe" -ArgumentList $args -PassThru
    Start-Sleep 3
    $copies = (Get-Process fake-window-game | Where-Object { $_.MainWindowTitle -eq 'QS Test Game' }).Count
    "3. relaunch: window visible=$([W]::IsWindowVisible($hwnd)), suspended threads=$(Suspended $game), game copies=$copies, game in front=$([W]::GetForegroundWindow() -eq $hwnd), new stub alive=$(-not $stub2.HasExited)"

    [W]::AltF5()
    Start-Sleep 2
    "4. Alt+F5 again: window visible=$([W]::IsWindowVisible($hwnd)), suspended=$(Suspended $game), stub exited=$($stub2.HasExited)"

    [W]::AltF6()
    Start-Sleep 2
    "5. Alt+F6 (resume last): window visible=$([W]::IsWindowVisible($hwnd)), suspended=$(Suspended $game), game in front=$([W]::GetForegroundWindow() -eq $hwnd)"

    $r = Send-Qs '{"op":"power","suspend":true}'
    "6. simulated sleep ($r): window visible=$([W]::IsWindowVisible($hwnd)), suspended=$(Suspended $game)"
    Sessions
    $r = Send-Qs '{"op":"power","suspend":false}'
    Start-Sleep 1
    "7. simulated wake ($r): window visible=$([W]::IsWindowVisible($hwnd)), suspended=$(Suspended $game)"

    [W]::SetForegroundWindow($hwnd) | Out-Null
    Start-Sleep -Milliseconds 500
    [W]::AltF5()
    Start-Sleep 2
    Stop-Process -Id $app.Id
    Start-Sleep 1
    $app = Start-Process "$root\QuickSwitch.exe" -ArgumentList '--background' -PassThru
    Start-Sleep 2
    $stub3 = Start-Process "$root\qs-launch.exe" -ArgumentList $args -PassThru
    Start-Sleep 3
    "8. froze, restarted QuickSwitch, relaunch: window visible=$([W]::IsWindowVisible($hwnd)), suspended=$(Suspended $game), game copies=$((Get-Process fake-window-game | Where-Object { $_.MainWindowTitle -eq 'QS Test Game' }).Count), stub alive=$(-not $stub3.HasExited)"

    Stop-Process -Id $game.Id
    Start-Sleep 7
    "9. game exited: stub exited=$($stub3.HasExited), sessions left=$(([regex]::Matches((Get-Content "$scratch\state\sessions.json" -Raw), '"id"')).Count), screenshots left: '$(Shots)'"
    "10. notifications in Action Center from QuickSwitch: $(Toasts)"
}
finally {
    Get-Process QuickSwitch, qs-launch -ErrorAction SilentlyContinue | Stop-Process -Force
    Get-Process fake-window-game -ErrorAction SilentlyContinue | Where-Object { $_.MainWindowTitle -eq 'QS Test Game' } | Stop-Process -Force
    if ($game) { Stop-Process -Id $game.Id -Force -ErrorAction SilentlyContinue }
    "ACTIVITY:"; Get-Content "$scratch\state\activity.log" -ErrorAction SilentlyContinue | ForEach-Object { "  $_" }
    if (Test-Path "$scratch\state\crash.log") { "CRASH LOG:"; Get-Content "$scratch\state\crash.log" | Select-Object -First 15 }
}
