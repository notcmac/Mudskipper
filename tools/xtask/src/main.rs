//! Repository maintenance. Run with `cargo xtask <command>`.

/// The NVIDIA engine's own name in files and their names (2026-12-12).
mod engine_names;
mod policy;
mod private_data;
#[cfg(test)]
mod switches;

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "xtask")]
struct Cli {
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Enforce the asset policy: the repository holds only small text files
    /// we wrote, and no private data. Checks tracked and
    /// untracked-but-not-ignored files, the engine's included.
    Policy {
        /// Check only what is staged for commit (used by the pre-commit hook).
        #[arg(long)]
        staged: bool,
    },
    /// Point git at tools/.githooks/ so every commit runs the policy check.
    InstallHooks,
    /// The CMAC Engine's name in place of its source project's, in the text
    /// and the file and folder names under each path, credits kept
    /// (2026-12-12; run on an upstream checkout before each sync).
    EngineNames {
        /// Only count what would change.
        #[arg(long)]
        dry_run: bool,
        /// Files or folders, relative to the workspace or absolute.
        #[arg(required = true)]
        paths: Vec<PathBuf>,
    },
}

fn main() -> Result<()> {
    let root = workspace_root();
    match Cli::parse().command {
        Cmd::Policy { staged } => policy::run(&root, staged),
        Cmd::InstallHooks => {
            let status = Command::new("git")
                .args(["config", "core.hooksPath", "tools/.githooks"])
                .current_dir(&root)
                .status()
                .context("running git")?;
            anyhow::ensure!(
                status.success(),
                "git config failed (is this a git repository?)"
            );
            println!("hooks installed: commits now run `cargo xtask policy --staged`");
            Ok(())
        }
        Cmd::EngineNames { dry_run, paths } => {
            let paths: Vec<PathBuf> = paths.into_iter().map(|p| if p.is_absolute() { p } else { root.join(p) }).collect();
            engine_names::run(&paths, dry_run)
        }
    }
}

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("xtask lives in the workspace's tools folder")
        .into()
}
