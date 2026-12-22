# Git and project guide for AI agents

Follow this guide for every task in this repository. Keep changes focused, preserve
the user's work, and be truthful about checks that were or were not run.

## Git, step by step

1. **Check first.** Run `git status --short` and `git branch --show-current`.
   Read the relevant files. Do not overwrite, stage, or include changes that were
   already present.
2. **Use one task branch.** Unless the user specifies otherwise, name it
   `<kind>/<short-kebab-description>`. Use `feature/`, `fix/`, `docs/`, `ci/`,
   `refactor/`, `test/`, or `chore/` (for example `fix/launcher-startup`).
   Do not switch branches or create one if that would disturb existing work; ask
   the user first.
3. **Keep one change per commit.** Use this exact subject style:
   `<type>(optional-scope): <short imperative summary>`
   Allowed types: `feat`, `fix`, `docs`, `ci`, `refactor`, `test`, `build`, `chore`.
   Examples: `fix(launcher): restore window after game exits`,
   `ci: upload commit-stamped Windows build`.
   Use lowercase, no trailing period, and aim for 72 characters or fewer.
4. **Sync with `main` before opening a PR.** Fetch the latest remote branch and
   merge it into the task branch:
   `git fetch origin` then `git merge origin/main`.
   If Git reports conflicts, inspect every conflicted file, keep both the
   `main` changes and the task's intended changes, then run the relevant checks.
   Stage the resolved files and finish the merge commit. Never resolve conflicts
   by blindly choosing `ours` or `theirs`, dropping changes, or rewriting shared
   history. If the right resolution is unclear, stop and ask.
5. **Review before committing.** Stage only task-related files, inspect
   `git diff --cached`, and run the relevant checks. The pre-commit asset policy
   can be installed with `cargo xtask install-hooks`; it runs
   `cargo xtask policy --staged`.
6. **Push consistently.** Only push when the user explicitly asks. Push the task
   branch, never directly to the default branch:
   `git push -u origin <branch>`.
   Do not force-push.
7. **Open and merge consistently.** Only create or merge a pull request when the
   user explicitly asks. Target the repository's default branch. The PR title
   must follow the commit subject style above; use it as the squash-merge commit
   title too. Use **Squash and merge**; do not merge directly or rebase a shared
   branch. Run the local checks (and any review asked for) before merging; CI does not run on pull requests.

Never commit, push, create a PR, or merge merely because implementation was
requested. Never amend commits, rewrite published history, or use destructive Git
commands unless the user explicitly authorizes that exact operation. Do not add
game files, proprietary assets, build output, or generated executables to Git.

## Project commands

- Release build: `cargo build --locked --release -p mudskipper`
- Diagnostics build: `cargo build --locked --profile diag -p mudskipper --features diagnostics`
  (debug-level launcher logs; the engine, `nvidia/cmac`, has its own diagnostics build)
- Workspace tests: `cargo test --workspace --locked`
- Asset policy: `cargo xtask policy` (or `cargo xtask policy --staged` for staged files)
- Documented switches: a `MUD_*` name in a Markdown file (release notes and `nvidia/` aside)
  must be read by some Rust source, or the xtask test fails
- The engine: `nvidia/cmac` is its own workspace (`cargo build --locked --release -p cmac` there);
  build it before the release build so `mudskipper.exe` packs it

This is a Windows Rust workspace. CI does not run by itself: since 2026-12-07 it
runs only when started by hand (Actions -> CI -> Run workflow), because the
automatic runs used up the account's Actions minutes and storage and GitHub
stopped at the spending limit. Run the project commands above locally before
every commit, push or merge instead, and say which ones ran. A hand run uploads
`mudskipper-<full-commit-sha>.exe` as a workflow artifact kept for 3 days, and
only `main` saves the Rust cache. Pushes no longer publish a GitHub Release by
themselves; to publish one, run the **CI** workflow by hand on `main` and enter
a title and semantic version tag (for example `v1.2.3`). Do not claim a check
passed unless it was actually run and passed.
