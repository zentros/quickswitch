$ErrorActionPreference = 'Stop'
# End-to-end check of the memory manager under real memory pressure.
#   A. A big test game is frozen with "move to disk" OFF, so it stays in RAM. That pushes RAM use
#      past 85%; the memory manager must move it to disk on its own within a few seconds.
#   B. QS_COMMIT_RESERVE_GB makes QuickSwitch treat RAM + pagefile as nearly full (without really
#      filling it, which could crash other apps). It must offer to close the frozen game.
#   C. Starting a second game through qs-launch must ask first; answering Yes closes the frozen game.
# Uses a temporary state/config folder but stops any running QuickSwitch (restart it afterwards).
# Needs an interactive desktop. Build first:  cargo build --release --workspace
$root = Join-Path (Split-Path -Parent $PSScriptRoot) 'target\release'
$scratch = Join-Path $env:TEMP 'quickswitch-e2e-mem'
Get-Process QuickSwitch -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep -Milliseconds 500
Remove-Item -Recurse -Force $scratch -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force "$scratch\state", "$scratch\config" | Out-Null
$env:QS_STATE_DIR = "$scratch\state"
$env:QS_CONFIG_DIR = "$scratch\config"
@'
evict_on_freeze = false
manage_memory = true
notifications = true
start_with_windows = false
'@ | Set-Content "$scratch\config\config.toml" -Encoding ascii

Add-Type @'
using System; using System.Runtime.InteropServices;
public static class M {
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern void keybd_event(byte vk, byte scan, uint flags, UIntPtr extra);
  public static void AltF5() { keybd_event(0x12,0,0,UIntPtr.Zero); keybd_event(0x74,0,0,UIntPtr.Zero); keybd_event(0x74,0,2,UIntPtr.Zero); keybd_event(0x12,0,2,UIntPtr.Zero); }
}
'@
function Ram { $os = Get-CimInstance Win32_OperatingSystem; [pscustomobject]@{ FreeGB = [math]::Round($os.FreePhysicalMemory / 1MB, 2); UsedPct = [math]::Round(100 - 100 * $os.FreePhysicalMemory / $os.TotalVisibleMemorySize) } }
function Session1 { Get-Content "$scratch\state\sessions.json" -Raw | ConvertFrom-Json | Where-Object { $_.title -eq 'QS Big Game' } }
function Wait-Game($title) { for ($i = 0; $i -lt 80; $i++) { $g = Get-Process fake-window-game, small-game -ErrorAction SilentlyContinue | Where-Object { $_.MainWindowTitle -eq $title } | Select-Object -First 1; if ($g) { return $g }; Start-Sleep -Milliseconds 250 } }

# Size the test game so that, frozen in RAM, it leaves about 1.3 GB free: well past 85% used.
$before = Ram
$total = (Get-CimInstance Win32_OperatingSystem).TotalVisibleMemorySize / 1KB
$mb = [int][math]::Min(6000, [math]::Max(1000, $before.FreeGB * 1024 - 1300))
"RAM before: $($before.FreeGB) GB free ($($before.UsedPct)% used). Test game size: $mb MB"

$env:QS_COMMIT_RESERVE_GB = '0'
$app = Start-Process "$root\QuickSwitch.exe" -ArgumentList '--background' -PassThru
$big = $null; $small = $null
try {
    Start-Sleep 2
    $exe = "$root\fake-window-game.exe"
    Start-Process "$root\qs-launch.exe" -ArgumentList "`"$exe`" --mb $mb --window `"QS Big Game`"" | Out-Null
    $big = Wait-Game 'QS Big Game'
    Start-Sleep 2
    [M]::SetForegroundWindow($big.MainWindowHandle) | Out-Null
    Start-Sleep -Milliseconds 500
    [M]::AltF5()
    Start-Sleep 1
    $r = Ram
    "A1. frozen, kept in RAM: $($r.FreeGB) GB free ($($r.UsedPct)% used), session evicted=$((Session1).evicted)"
    $evicted = $false
    for ($i = 0; $i -lt 20 -and -not $evicted; $i++) { Start-Sleep -Milliseconds 500; $evicted = (Session1).evicted }
    Start-Sleep 1
    $r = Ram
    "A2. after the memory manager: session evicted=$evicted, moved $([math]::Round((Session1).bytes_evicted / 1MB)) MB, RAM $($r.FreeGB) GB free ($($r.UsedPct)% used)"

    # B: restart QuickSwitch believing memory is nearly full.
    Stop-Process -Id $app.Id; Start-Sleep 1
    $env:QS_COMMIT_RESERVE_GB = '1000'
    $app = Start-Process "$root\QuickSwitch.exe" -ArgumentList '--background' -PassThru
    Start-Sleep 5
    $offered = Select-String -Path "$scratch\state\activity.log" -Pattern 'offering to close QS Big Game' -Quiet
    "B.  'memory almost full' offer for the frozen game: $offered"

    # C: start a *different* game through qs-launch (another exe, or it would simply resume the
    # frozen one); it must ask, and Yes closes the frozen one.
    $exe2 = "$scratch\small-game.exe"
    Copy-Item $exe $exe2
    $stub = Start-Process "$root\qs-launch.exe" -ArgumentList "`"$exe2`" --mb 100 --window `"QS Small Game`"" -PassThru
    Start-Sleep 2
    $asked = Select-String -Path "$scratch\state\activity.log" -Pattern 'asking whether to close QS Big Game' -Quiet
    $smallEarly = [bool](Get-Process small-game -ErrorAction SilentlyContinue | Where-Object { $_.MainWindowTitle -eq 'QS Small Game' })
    $wsh = New-Object -ComObject WScript.Shell
    $null = $wsh.AppActivate($stub.Id); Start-Sleep -Milliseconds 300; $wsh.SendKeys('y')
    $small = Wait-Game 'QS Small Game'
    Start-Sleep 1
    $big.Refresh()
    "C.  launch asked first=$asked (new game waited for the answer=$(-not $smallEarly)); after Yes: frozen game closed=$($big.HasExited), new game running=$([bool]$small)"
}
finally {
    Get-Process QuickSwitch, qs-launch -ErrorAction SilentlyContinue | Stop-Process -Force
    Get-Process fake-window-game, small-game -ErrorAction SilentlyContinue | Where-Object { $_.MainWindowTitle -like 'QS * Game' } | Stop-Process -Force
    Remove-Item Env:QS_COMMIT_RESERVE_GB -ErrorAction SilentlyContinue
    "ACTIVITY:"; Get-Content "$scratch\state\activity.log" -ErrorAction SilentlyContinue | ForEach-Object { "  $_" }
    if (Test-Path "$scratch\state\crash.log") { "CRASH LOG:"; Get-Content "$scratch\state\crash.log" | Select-Object -First 15 }
}
