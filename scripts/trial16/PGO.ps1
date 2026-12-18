# 2026-12-17. Separate unscored PGO experiment. Use the same Rust toolchain as
# CMAC. Build, collect a normal route, merge and rebuild in isolated folders.
# A training executable never replaces the ordinary trial.
[CmdletBinding()]
param([Parameter(Mandatory)][string]$Repository,
      [Parameter(Mandatory)][ValidateSet('Inspect','Instrument','Train','Optimize','Compare')][string]$Action)
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path -LiteralPath $Repository).Path
$kit = Split-Path -Parent $PSScriptRoot
$nv = Join-Path $root 'nvidia\cmac'
$work = Join-Path $PSScriptRoot 'PGO'
$raw = Join-Path $work 'profiles'
$report = Join-Path $work 'drive.profdata'
$triple = 'x86_64-pc-windows-msvc'
$tool = Join-Path (& rustc.exe --print sysroot) "lib\rustlib\$triple\bin\llvm-profdata.exe"
if (!(Test-Path -LiteralPath (Join-Path $nv 'Cargo.toml'))) { throw 'Point Repository at the working tree.' }
if ($Action -eq 'Inspect') {
    "Matching llvm-profdata present = $(Test-Path -LiteralPath $tool)"
    "Recorded route profiles = $(@(Get-ChildItem -LiteralPath $raw -Filter '*.profraw' -ErrorAction SilentlyContinue).Count)"
    return
}
if (!(Test-Path -LiteralPath $tool)) { throw 'This Rust toolchain needs the matching llvm-tools-preview component.' }
$kind = if ($Action -in 'Instrument','Train') { 'training' } else { 'optimized' }
$target = Join-Path $work $kind
$exe = Join-Path $target "$triple\release\cmac.exe"
$envKeys = @('RUSTFLAGS','CMAC_BUILD','MUD_CMAC_EXE','MUD_NV_TRIAL','LLVM_PROFILE_FILE')
$saved = @{}
foreach ($key in $envKeys) { $saved[$key] = [Environment]::GetEnvironmentVariable($key,'Process') }
Push-Location -LiteralPath $nv
try {
    if ($Action -in 'Train','Compare') {
        if (!(Test-Path -LiteralPath $exe)) { throw "Build $kind first." }
        $env:MUD_CMAC_EXE = $exe
        $env:MUD_NV_TRIAL = 'r16-best'
        if ($Action -eq 'Train') { $env:LLVM_PROFILE_FILE = Join-Path $raw '%m-%p.profraw' }
        $launcher = Join-Path $kit 'mudskipper.exe'
        if ((Get-FileHash -LiteralPath $launcher).Hash -ne (Get-Content -LiteralPath "$PSScriptRoot\launcher.sha256" -Raw).Trim()) { throw 'Launcher changed.' }
        $p = Start-Process -FilePath $launcher -WorkingDirectory $kit -Wait -PassThru
        if ($p.ExitCode -ne 0) { throw 'Trial launch failed.' }
        return
    }
    $null = New-Item -ItemType Directory -Force -Path $raw
    $profiles = @(Get-ChildItem -LiteralPath $raw -Filter '*.profraw' -File)
    if ($Action -eq 'Instrument') {
        if ($profiles.Count) { throw 'Archive earlier routes separately before retraining.' }
        $flag = "-Cprofile-generate=$raw"
    } else {
        if (!$profiles.Count) { throw 'Collect a clean route first.' }
        & $tool merge -o $report @($profiles.FullName)
        if ($LASTEXITCODE -ne 0) { throw 'Could not merge training traces.' }
        $flag = "-Cprofile-use=$report"
    }
    $env:CMAC_BUILD = "nv-16-$kind"
    $cfg = "build.rustflags=['-Ctarget-cpu=x86-64-v3','$flag']"
    & cargo.exe build --locked --release -p cmac --target $triple --target-dir $target --config $cfg
    if ($LASTEXITCODE -ne 0) { throw 'PGO build failed.' }
    $dir = Split-Path -Parent $exe
    if (!(Test-Path -LiteralPath "$dir\D3D12\D3D12Core.dll") -or !(Test-Path -LiteralPath "$dir\SDL3.dll")) { throw 'Missing runtime files.' }
    Get-FileHash -LiteralPath $exe
} finally {
    Pop-Location
    foreach ($key in $envKeys) { [Environment]::SetEnvironmentVariable($key,$saved[$key],'Process') }
}
