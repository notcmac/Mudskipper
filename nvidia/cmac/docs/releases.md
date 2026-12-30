# Releases

The engine has no releases of its own. It comes inside Mudskipper: download the setup from [Mudskipper's releases](https://github.com/notcmac/Mudskipper/releases/latest), and the launcher keeps it up to date. What changed in each version is in the [release notes](../../../docs/release-notes).

Each release has a `SHA256SUMS.txt`. The launcher checks its own updates against it. To check a file yourself:

```powershell
Get-FileHash .\the-file.exe -Algorithm SHA256
```

A matching hash proves the file is byte-identical to the published one; it does not prove the build is free of bugs or malware.

## Where the engine came from

The project it was taken from has its releases on [GitHub](https://github.com/larpcity/larp/releases), mirrored on [Codeberg](https://codeberg.org/gamingwithhomie/larp/releases). Builds of CNF's original `cmac` and of other forks are published by their own projects, not here. None of them is a Mudskipper release.
