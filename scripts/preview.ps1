# Renders QS Launcher's Home screen to a PNG, as scripts/preview.sh does on Linux: same library,
# egui's built-in fonts. The window shows for about five seconds. Needs a 1920x1080 screen at 125%.
# Usage: powershell -File scripts\preview.ps1 <launcher exe> <out.png> [home|library|options]
param([string]$Bin, [string]$Out, [string]$Screen = 'home')
$ErrorActionPreference = 'Stop'
$tmp = Join-Path ([IO.Path]::GetTempPath()) ("qs-preview-" + [Guid]::NewGuid())
New-Item -ItemType Directory -Force "$tmp\config", "$tmp\state" | Out-Null
# The covers' folder, with forward slashes so the TOML strings need no escaping.
$covers = (Join-Path $PSScriptRoot 'preview\covers').Replace('\', '/')
$library = (Get-Content (Join-Path $PSScriptRoot 'preview\library.toml') -Raw).Replace('@COVERS@', $covers)
[IO.File]::WriteAllText("$tmp\config\library.toml", $library)
$env:QS_CONFIG_DIR = "$tmp\config"; $env:QS_STATE_DIR = "$tmp\state"; $env:QS_NO_STORES = '1'
$env:QS_FONT_DIRS = 'C:\nonexistent'; $env:QS_SCREENSHOT = $Out; $env:QS_PREVIEW_SCREEN = $Screen
$p = Start-Process -FilePath $Bin -PassThru
if (-not $p.WaitForExit(60000)) { $p.Kill(); throw 'the launcher did not save a screenshot in time' }
if (-not (Test-Path $Out)) { throw 'no screenshot' }
"saved $Out"
