# Contributing to Mudskipper

Thanks for wanting to help. Forks, pull requests, translations and bug reports are all welcome. This page says how to build, what to check before you send a change, and the few rules that are not negotiable. Questions are welcome on [Discord](https://discord.com/invite/UjhwgXUuue).

## The one rule that comes first

**Nothing from the game goes in this repository.** No game files, no parts of them, nothing derived from them, and not the game's name or its file names in code, comments, docs or commit messages. Write "the game", "the title" or "the game's executable". The full rule is in [docs/asset-policy.md](../docs/asset-policy.md). `cargo xtask policy` catches the common mistakes (pictures, game files, programs, archives, hidden data), but it can not tell where a text came from: that part is up to you.

**Nothing private either.** No mail addresses, no paths with your Windows user name, no links that accept reports. The same command looks for these in every folder, the engine's included. To have it look for words of your own, such as a name, list them in a file outside the repository and set `MUD_POLICY_WORDS` to its path.

## What is where

| Folder | What is in it |
|---|---|
| `apps/mudskipper` | The launcher, which starts the CMAC Engine |
| `crates/` | What the launcher and the CMAC Engine share: the menus, the black box, settings and logging. (Mudskipper's own AMD engine was here until 2026-12-22.) |
| `nvidia/cmac` | The CMAC Engine: the engine every card plays, started from LarpCity's open-source engine. It is a Cargo workspace of its own. |
| `docs/` | The documentation; [docs/README.md](../docs/README.md) is its index |
| `tools/xtask/` | The repository's own checks |

## Building

You need [Rust](https://rustup.rs/) (the version is pinned in `rust-toolchain.toml`) and Visual Studio Build Tools with "Desktop development with C++". This is a Windows project.

```powershell
git clone https://github.com/notcmac/Mudskipper.git
cd Mudskipper

# 1. CMAC first: mudskipper.exe packs it inside.
#    It needs the BCPack tables beside its texture reader (docs/asset-policy.md).
Copy-Item apps\mudskipper\bin\bcpack-tables.bin nvidia\cmac\crates\cmac-formats\src\
cd nvidia\cmac
cargo build --locked --release -p cmac
cd ..\..

# 2. Mudskipper and the launcher, without the files that are not in the repository.
$env:MUD_DLSS_PACK = '0'; $env:MUD_VISE_PACK = '0'; $env:MUD_XESS_PACK = '0'
cargo build --locked --release -p mudskipper
```

The program is `target\release\mudskipper.exe`. [Build it yourself](../docs/building.md) says what the three left-out folders are and how to build with your own copies of them.

For a build of the launcher that logs more: `cargo build --locked --profile diag -p mudskipper --features diagnostics`.

## Before you send a change

Run these and say in the pull request which ones you ran. CI does not run by itself here.

```powershell
# Root workspace
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo xtask policy

# CMAC (only if you changed nvidia\cmac)
cd nvidia\cmac
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
```

- `cargo xtask install-hooks`, once per clone, runs the policy check on the staged files at every commit.
- The engine has rules of its own, on shaders, caches, switches and measuring: [nvidia/cmac/CONTRIBUTING.md](../nvidia/cmac/CONTRIBUTING.md).
- A `MUD_*` switch a document names must be read somewhere in the Rust sources (`cargo test -p xtask` checks it).
- New text that players see goes in all nine files in `crates/mudskipper-core/locales/`.
- Do not claim a check passed unless you ran it and it passed.

## Commits and pull requests

- One change per commit. The subject is `<type>(optional-scope): <short imperative summary>`, lowercase, no full stop, 72 characters or fewer. Types: `feat`, `fix`, `docs`, `ci`, `refactor`, `test`, `build`, `chore`. Example: `fix(launcher): restore window after game exits`.
- Work on a branch named `<kind>/<short-description>` (for example `fix/launcher-startup`) and open a pull request against `main`. Pull requests are squash-merged.
- Keep a change focused. Do not reformat code you are not changing.
- If `main` has moved on, merge it into your branch. Do not force-push a branch others have read. In a conflict keep both sides' changes.
- If your change carries someone else's work, name the project, the commit and its author in the commit message and in a comment where the code goes, and add the project to [CREDITS.md](../CREDITS.md) and, for the engine, the change to [docs/where-the-code-came-from.md](../docs/where-the-code-came-from.md). Only code under a licence compatible with GPL-3.0-or-later can be taken.

## Reporting a problem

Use the bug report form. The most useful thing you can attach is the launcher's bug report zip ("Report a problem", on the left of the launcher; it is saved to your Desktop): it holds the logs and what the launcher found on your PC, with your Windows user and computer names taken out. Say what happened and after how long.

## Security problems

Please do not open a public issue for a security problem: report it privately as [SECURITY.md](SECURITY.md) says.

## Be decent

Be respectful and patient with everyone, in issues, pull requests and on Discord. Criticism of code is welcome; attacks on people are not.

## Licence

By contributing you agree that your work is released under [GPL-3.0-or-later](../LICENSE), the project's licence.
