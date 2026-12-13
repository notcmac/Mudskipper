$ErrorActionPreference = 'Stop'

$repoRoot = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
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
