# Mudskipper 1.6 trial tools

17 December 2026. These tools reproduce the local RTX comparison kit. Building the ordinary launcher leaves the trial helper disabled unless the packager explicitly supplies its hash. Do not copy compiled files into Git.

## Build from a Windows checkout

Use PowerShell at the repository root with the usual Windows SDK and Rust prerequisites. Keep the separately supplied DLSS directory at the root. The ignored CMAC BCPack tables must be available before building the engine. The corresponding tracked format tables have the same digest in this revision.

```powershell
$nv = 'nvidia\cmac'
$tables = "$nv\crates\cmac-formats\src\bcpack-tables.bin"
if (!(Test-Path -LiteralPath $tables)) {
    Copy-Item -LiteralPath 'crates\mudskipper-formats\src\bcpack-tables.bin' -Destination $tables
}
$env:CMAC_BUILD = 'nv-16-trial-20261217-01'
Push-Location $nv
try {
    cargo.exe build --locked --release -p cmac --config "build.rustflags=['-C','target-cpu=x86-64-v3']"
    if ($LASTEXITCODE) { throw 'CMAC build failed.' }
} finally { Pop-Location }
```

Choose a fresh output directory outside the checkout. The following example resolves four repository names via the GitHub CLI. For an offline rebuild, replace `-ResolveRepositories` with `-ExistingCatalogue <previous-kit>\Build-details\Catalogue.cs`. The script checks the regenerated catalog against its SHA-256 pin before compiling. It never installs any optional packages.

```powershell
$kit = Join-Path $env:TEMP ('Mudskipper-trial-' + [guid]::NewGuid().ToString('N'))
& .\scripts\trial16\New-Helpers.ps1 -Destination $kit -ResolveRepositories
```

The script holds the C# sources for the selector, component manager, catalog and offline verifier. It uses the 64-bit .NET Framework compiler and checks nine bundled runtime digests. It needs the local DLSS folder and the built CMAC release. Recompiling the helper can change its BLAKE3 hash. Generate the pin from the helper you actually built. This example uses `b3sum` if installed.

```powershell
$hash = (& b3sum.exe --no-names "$kit\Components.exe")
if ($LASTEXITCODE -or $hash -cnotmatch '^[0-9a-f]{64}$') { throw 'Invalid component hash.' }
$env:MUD_COMPONENTS_HASH = $hash
try {
    cargo.exe build-release
    if ($LASTEXITCODE) { throw 'Launcher build failed.' }
} finally {
    Remove-Item Env:MUD_COMPONENTS_HASH -ErrorAction SilentlyContinue
    Remove-Item Env:CMAC_BUILD -ErrorAction SilentlyContinue
}
Copy-Item -LiteralPath 'target\release\mudskipper.exe','scripts\trial16\Test card.md' -Destination $kit
(Get-FileHash -LiteralPath "$kit\mudskipper.exe").Hash | Set-Content -LiteralPath "$kit\Build-details\launcher.sha256" -Encoding ascii
& "$kit\Trial.exe" --check
if ($LASTEXITCODE) { throw 'Selector test failed.' }
```

The selector passes one named mode to its child. Choose 3 for the combined run, 1 for the corrected control, 2 for the queue experiment and 9 for an unscored diagnostic. The [test card](Test%20card.md) records the measurement conditions.

## Verify and package

- `verify-packs.rs` checks this revision's four payload counts, embedded bytes, build marker and helper pin. Compile with Rust 2024 and the workspace's `lzma_rust2` dependency. Run at the repository root, passing the launcher's Cargo build output directory containing `cmac-pack.bin`, then the helper BLAKE3 digest. The pack counts and stamp belong to this trial.
- The launcher carries VISE when `VISE` sits at the repository root (or `MUD_VISE_PACK_DIR` names it) at build time, with its licence notices in `VISE/notices` (`apps/mudskipper/build.rs` `vise_pack`). For the installer, provide the reviewed VISE build separately. Its MIT source revision is `c7dbaae95db574380e746c29ef195404c1e40a88`. Stage `VISE/vise_core.dll`, `VISE/vise.ini`, the menu and Luau plugins under `VISE/plugins`, and the reviewed JSON profiles under `VISE/profiles`. Keep upstream licences and dependencies in `Notices`, including `GPL.txt`. The loader in `apps/mudskipper/src/vise.rs` checks the three stock binary digests. Rebuilds can differ. Review new outputs before updating any pins.
- `New-Installer.ps1 -Kit $kit -Compiler <path-to-ISCC.exe>` checks the selector, renders the two wizard panels from the existing launcher logo and compiles the Inno Setup source embedded in the script. It does not install the application. The per-user trial is unsigned.
- `PGO.ps1` is an unvalidated experiment. Copy it into the kit's `Build-details` directory before use. The matching Rust LLVM tools and a separate training drive are required. No training was used in this build.

## Limits

The component manager verifies and stages selected downloads. Rendering support and activation are separate. A missing recipe list may require one hidden discovery pass. Full, Balanced, Fast and Lazy do not guarantee complete first-drive pipeline coverage. The menu and rendering comparisons still require hardware testing. No trial profile is a measured default.
