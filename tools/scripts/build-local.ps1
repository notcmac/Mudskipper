$ErrorActionPreference = 'Stop'

$repoRoot = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
$targetPath = [System.IO.Path]::GetFullPath((Join-Path $repoRoot 'target'))
$exePath = [System.IO.Path]::GetFullPath((Join-Path $targetPath 'release\mudskipper.exe'))

if (-not $targetPath.StartsWith($repoRoot, [System.StringComparison]::OrdinalIgnoreCase)) {
    throw "Refusing to clean a target directory outside the repository: $targetPath"
}

Push-Location $repoRoot
try {
    # `cargo build --locked --release -p mudskipper` for x86-64-v3 (AVX2; the alias in .cargo/config.toml, 2026-12-13).
    cargo build-release
    if ($LASTEXITCODE -ne 0) {
        throw "Cargo build failed with exit code $LASTEXITCODE; cleanup was skipped."
    }
} finally {
    Pop-Location
}

if (-not (Test-Path -LiteralPath $exePath -PathType Leaf)) {
    throw "Build succeeded but the expected executable was not found: $exePath"
}

# What the exe carries (2026-12-22, one engine for AMD and NVIDIA): the cmac
# pack, which plays on every card, and the FidelityFX pack it upscales with on
# an AMD card, must be inside, and Microsoft's Visual C++ runtime, without which
# cmac does not start on a Windows that lacks it. MUD_CMAC_PACK=0 left cmac out
# on purpose: then only listed.
$listed = Join-Path ([System.IO.Path]::GetTempPath()) "mudskipper-packs-$PID.txt"
$errors = Join-Path ([System.IO.Path]::GetTempPath()) "mudskipper-packs-errors-$PID.txt"
$packArgs = if ($env:MUD_CMAC_PACK -eq '0') { @('packs') } else { @('packs', '--require', 'cmac,fsr,vcrt') }
$packs = Start-Process -FilePath $exePath -ArgumentList $packArgs -Wait -PassThru -NoNewWindow -RedirectStandardOutput $listed -RedirectStandardError $errors
Get-Content -LiteralPath $listed, $errors
Remove-Item -LiteralPath $listed, $errors -Force -ErrorAction SilentlyContinue
if ($packs.ExitCode -ne 0) {
    throw "Built without the cmac, FidelityFX or Visual C++ runtime pack (mudskipper.exe packs --require cmac,fsr,vcrt): see the build's warnings (the runtime comes from Visual Studio's redistributable files or MUD_VCRT_PACK_DIR); cleanup was skipped."
}

$targetItem = Get-Item -LiteralPath $targetPath -Force
if ($targetItem.Attributes -band [System.IO.FileAttributes]::ReparsePoint) {
    throw "Refusing to clean a target directory that is a link: $targetPath"
}
$linkedDirectory = Get-ChildItem -LiteralPath $targetPath -Directory -Force -Recurse |
    Where-Object { $_.Attributes -band [System.IO.FileAttributes]::ReparsePoint } |
    Select-Object -First 1
if ($linkedDirectory) {
    throw "Refusing to clean target because it contains a linked directory: $($linkedDirectory.FullName)"
}

# Keep only target/release/mudskipper.exe. Remove files before empty directories
# so the executable's parent directories stay in place.
Get-ChildItem -LiteralPath $targetPath -File -Force -Recurse |
    Where-Object { -not [string]::Equals($_.FullName, $exePath, [System.StringComparison]::OrdinalIgnoreCase) } |
    ForEach-Object { Remove-Item -LiteralPath $_.FullName -Force }

$preservedDirectories = @(
    $targetPath,
    (Split-Path -Parent $exePath),
    (Split-Path -Parent (Split-Path -Parent $exePath))
) | ForEach-Object { [System.IO.Path]::GetFullPath($_) }

Get-ChildItem -LiteralPath $targetPath -Directory -Force -Recurse |
    Sort-Object { $_.FullName.Length } -Descending |
    Where-Object {
        $path = [System.IO.Path]::GetFullPath($_.FullName)
        -not ($preservedDirectories | Where-Object {
            [string]::Equals($_, $path, [System.StringComparison]::OrdinalIgnoreCase)
        })
    } |
    ForEach-Object { Remove-Item -LiteralPath $_.FullName -Force }

Write-Host "Built $exePath and removed other contents of $targetPath."
