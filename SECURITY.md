# Security

## Reporting a problem

Please **do not** open a public issue for a security problem. Report it privately instead:

- on GitHub: the repository's **Security** tab, then **Report a vulnerability** ([direct link](https://github.com/notcmac/Mudskipper/security/advisories/new)), or
- on [Discord](https://discord.com/invite/UjhwgXUuue), by asking a maintainer for a private message.

Say what the problem is, how to reproduce it, and which version you used (the launcher shows it). We will reply as soon as we can, fix what is confirmed, and credit you in the release notes if you wish.

## What is covered

The latest release, and `main`. Older releases are not patched: the launcher offers the newest one.

The parts that matter most:

- the launcher's **update check and download**, which takes only releases from this repository and checks each file against the release's `SHA256SUMS.txt` before using it;
- the files **unpacked from `mudskipper.exe`** onto your PC;
- anything that reads files from outside the game's folder or Mudskipper's own folder (`%LOCALAPPDATA%\mudskipper`).

## What is not a bug

- Mods in a `mods` folder (`.dll`, `.asi`) are loaded on purpose, on both engines, as other mod loaders do. Only put mods there that you trust. Setting `MUD_NO_MODS=1` (AMD) or `CMAC_NO_MODS=1` (NVIDIA) in Extra settings turns mod loading off.
- Windows Defender or another antivirus flagging the release is usually a false alarm: the file is not signed and carries other programs inside it. You can always [build it yourself](README.md#build-it-yourself) from this source.
