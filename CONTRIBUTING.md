# Contributing to Mudskipper

Thanks for wanting to help. Forks, pull requests, translations and bug reports are all welcome. This page says how to build, what to check before you send a change, and the few rules that are not negotiable. Questions are welcome on [Discord](https://discord.com/invite/UjhwgXUuue).

## The one rule that comes first

**Nothing from the game goes in this repository.** No game files, no parts of them, nothing derived from them, and not the game's name or its file names in code, comments, docs or commit messages. Write "the game", "the title" or "the game's executable". The full rule is in [docs/asset-policy.md](docs/asset-policy.md), and `cargo xtask policy` checks it.

## What is where

| Folder | What is in it |
|---|---|
| `apps/mudskipper` | The launcher, and the program that runs the game |
| `crates/` | Mudskipper's own engine (AMD cards): graphics, shader translation, loader, runtime services, the shared menu |
| `nvidia/cmac` | The CMAC Engine: the engine NVIDIA cards (and every card but AMD's) play, started from LarpCity's open-source engine. It is a Cargo workspace of its own. |
| `docs/` | The documentation; [docs/README.md](docs/README.md) is its index |
| `xtask/` | The repository's own checks |

## Building

You need [Rust](https://rustup.rs/) (the version is pinned in `rust-toolchain.toml`) and Visual Studio Build Tools with "Desktop development with C++". This is a Windows project.

```powershell
git clone https://github.com/notcmac/Mudskipper.git
cd Mudskipper

# 1. CMAC first: mudskipper.exe packs it inside.
cd nvidia\cmac
cargo build --locked --release -p cmac
cd ..\..

# 2. Mudskipper and the launcher.
cargo build --locked --release -p mudskipper
```

The program is `target\release\mudskipper.exe`.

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

- A new `MUD_*` or `CMAC_*` switch needs its twin in the other engine, or a line in `docs/parity-classes.txt` saying why it has none. Then run `cargo xtask switches --parity` to rewrite `docs/parity-matrix.md`.
- New text that players see goes in all nine files in `locales/`.
- Do not claim a check passed unless you ran it and it passed.

## Commits and pull requests

- One change per commit. The subject is `<type>(optional-scope): <short imperative summary>`, lowercase, no full stop, 72 characters or fewer. Types: `feat`, `fix`, `docs`, `ci`, `refactor`, `test`, `build`, `chore`. Example: `fix(launcher): restore window after game exits`.
- Work on a branch named `<kind>/<short-description>` (for example `fix/launcher-startup`) and open a pull request against `main`. Pull requests are squash-merged.
- Keep a change focused. Do not reformat code you are not changing.
- If your change carries someone else's work, name the project, the commit and its author in the commit message and in a comment where the code goes, and add the project to [CREDITS.md](CREDITS.md). Only code under a licence compatible with GPL-3.0-or-later can be taken.

## Reporting a problem

Use the bug report form. The most useful thing you can attach is the launcher's bug report zip (Settings, Console, "Bug report"; it is saved to your Desktop): it holds the logs and what the launcher found on your PC, with your Windows user and computer names taken out. Say what happened and after how long.

## Security problems

Please do not open a public issue for a security problem: report it privately as [SECURITY.md](SECURITY.md) says.

## Be decent

Be respectful and patient with everyone, in issues, pull requests and on Discord. Criticism of code is welcome; attacks on people are not.

## Licence

By contributing you agree that your work is released under [GPL-3.0-or-later](LICENSE), the project's licence.
