# Builds the Mudskipper setup wizard (Inno Setup 7, tools\installer\mudskipper.iss) from a
# built launcher (2026-12-18).
#
#   pwsh tools\installer\build.ps1 -Compiler <path to ISCC.exe> [-Launcher <mudskipper.exe>] [-Out <folder>]
#
# The launcher defaults to target\release\mudskipper.exe (cargo build --locked --release
# -p mudskipper). The wizard pictures are rendered from the project's own logo into
# target\installer\art; the setup lands in target\installer unless -Out says otherwise.
# Nothing here is committed: target\ is ignored.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Compiler,
    [string]$Launcher,
    [string]$Out
)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
if (-not $Launcher) { $Launcher = Join-Path $root 'target\release\mudskipper.exe' }
if (-not $Out) { $Out = Join-Path $root 'target\installer' }
$Launcher = (Resolve-Path -LiteralPath $Launcher).Path
$Compiler = (Resolve-Path -LiteralPath $Compiler).Path
$art = Join-Path $Out 'art'
New-Item -ItemType Directory -Force -Path $art | Out-Null

# The whole launcher or no setup (2026-12-23): 2.2.1's setup installed a launcher without
# the VISE mod menu, built from a clone that lacked the folder.
# (A Windows program: Start-Process waits for it, `&` does not.)
$said = Join-Path $Out 'packs.txt'; $wrong = Join-Path $Out 'packs-errors.txt'
$packs = Start-Process -FilePath $Launcher -ArgumentList 'packs', '--require', 'cmac,dlss,fsr,vise,xess,vcrt' -Wait -PassThru -NoNewWindow -RedirectStandardOutput $said -RedirectStandardError $wrong
Get-Content -LiteralPath $said, $wrong
if ($packs.ExitCode -ne 0) { throw "$Launcher does not carry everything a release needs (packs --require cmac,dlss,fsr,vise,xess,vcrt)." }
Remove-Item -LiteralPath $said, $wrong

# The version: the workspace's (Cargo.toml [workspace.package] version).
$version = (Select-String -LiteralPath (Join-Path $root 'Cargo.toml') -Pattern '^version\s*=\s*"([^"]+)"' |
    Select-Object -First 1).Matches[0].Groups[1].Value
if (-not $version) { throw 'No workspace version in Cargo.toml.' }

# The wizard's pictures: the logo on the launcher's dusk-plum ground, at 100, 150 and
# 200 % (Inno picks the size for the screen's scale).
Add-Type -AssemblyName System.Drawing
$logo = [System.Drawing.Image]::FromFile((Join-Path $root 'apps\mudskipper\assets\mudskipper.png'))
function Write-Panel([int]$w, [int]$h, [string]$name, [double]$share) {
    $img = New-Object System.Drawing.Bitmap($w, $h, [System.Drawing.Imaging.PixelFormat]::Format24bppRgb)
    $g = [System.Drawing.Graphics]::FromImage($img)
    $g.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::AntiAlias
    $g.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
    $rect = [System.Drawing.Rectangle]::new(0, 0, $w, $h)
    $ground = New-Object System.Drawing.Drawing2D.LinearGradientBrush($rect,
        [System.Drawing.Color]::FromArgb(0x2b, 0x1a, 0x3d), [System.Drawing.Color]::FromArgb(0x16, 0x10, 0x22), 90.0)
    $g.FillRectangle($ground, $rect)
    # A soft rose glow behind the fish, as on the launcher's Home.
    $size = [int]([Math]::Min($w, $h) * $share)
    $cx = [int]($w / 2); $cy = [int]($h / 2)
    $path = New-Object System.Drawing.Drawing2D.GraphicsPath
    $path.AddEllipse($cx - $size, $cy - $size, 2 * $size, 2 * $size)
    $glow = New-Object System.Drawing.Drawing2D.PathGradientBrush($path)
    $glow.CenterColor = [System.Drawing.Color]::FromArgb(90, 0xff, 0x6a, 0x8a)
    $glow.SurroundColors = @([System.Drawing.Color]::FromArgb(0, 0x16, 0x10, 0x22))
    $g.FillPath($glow, $path)
    $k = [Math]::Min(($w * 0.86) / $logo.Width, ($h * $share * 1.6) / $logo.Height)
    $lw = [int]($k * $logo.Width); $lh = [int]($k * $logo.Height)
    $g.DrawImage($logo, [int](($w - $lw) / 2), [int](($h - $lh) / 2), $lw, $lh)
    $img.Save((Join-Path $art "$name.bmp"), [System.Drawing.Imaging.ImageFormat]::Bmp)
    $glow.Dispose(); $path.Dispose(); $ground.Dispose(); $g.Dispose(); $img.Dispose()
}
foreach ($s in @(@(1.0, ''), @(1.5, '-150'), @(2.0, '-200'))) {
    $f = $s[0]; $suffix = $s[1]
    Write-Panel ([int](164 * $f)) ([int](314 * $f)) "wizard$suffix" 0.42
    Write-Panel ([int](55 * $f)) ([int](58 * $f)) "corner$suffix" 0.5
}
$logo.Dispose()

$iss = Join-Path $PSScriptRoot 'mudskipper.iss'
& $Compiler /Q "/DAppVersion=$version" "/DLauncherExe=$Launcher" "/DArt=$art" "/DOutDir=$Out" $iss
if ($LASTEXITCODE -ne 0) { throw "ISCC failed ($LASTEXITCODE)." }
$setup = Join-Path $Out "Mudskipper-$version-Setup.exe"
$hash = (Get-FileHash -LiteralPath $setup -Algorithm SHA256).Hash
"$setup"
"{0:N0} bytes, SHA-256 {1}" -f (Get-Item -LiteralPath $setup).Length, $hash
