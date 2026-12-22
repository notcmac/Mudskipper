//! `mudskipper report` (2026-12-18): the black box's run report
//! (`mudskipper_blackbox::report`): one self-contained HTML page per session,
//! optionally its markdown summary and JSON, or two runs compared.
//!
//! ```text
//! mudskipper report                       newest session → <session>.html beside it
//! mudskipper report <session.bb>          that session
//! mudskipper report --import <play.log> [--recording <rec.txt>]
//!                                         an old run log (and F2 recording) imported first
//! mudskipper report ... --md --json       also <session>.md (printed) and <session>.json
//! mudskipper report --compare A B         A, B: latest, a .bb or a play log
//! mudskipper report ... --out <path>      a file (.html) or a folder
//! ```

use anyhow::{Context, Result, bail};
use mudskipper_blackbox::{import, read, report, store};
use std::path::{Path, PathBuf};

#[derive(clap::Args)]
pub struct Args {
    /// `latest` (the default), a session file (`.bb`, any part) or an old
    /// run log (`.log`, imported first).
    session: Option<String>,
    /// An old run log (`play-*.log`) to import and report on.
    #[arg(long, value_name = "PLAY_LOG")]
    import: Option<PathBuf>,
    /// The F2 recording of the imported run (default: found by its time).
    #[arg(long, value_name = "REC_TXT", requires = "import")]
    recording: Option<PathBuf>,
    /// Also write the short markdown summary (and print it).
    #[arg(long)]
    md: bool,
    /// Also write the report as JSON.
    #[arg(long)]
    json: bool,
    /// Compare two runs side by side (each `latest`, a `.bb` or a `.log`).
    #[arg(long, num_args = 2, value_names = ["A", "B"])]
    compare: Option<Vec<String>>,
    /// Where to write: a file (`.html`; `.md`/`.json` beside it) or a folder.
    #[arg(long)]
    out: Option<PathBuf>,
}

/// A session's file from a command-line word.
fn resolve(spec: &str) -> Result<PathBuf> {
    if spec.eq_ignore_ascii_case("latest") {
        let dir = store::default_dir();
        return read::latest(&dir)
            .with_context(|| format!("reading {}", dir.display()))?
            .with_context(|| format!("no black box sessions in {}", dir.display()));
    }
    let p = in_folder(spec, &store::default_dir());
    if !p.exists() {
        bail!("{} does not exist", p.display());
    }
    if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("log")) {
        return import_log(&p, None);
    }
    Ok(p)
}

/// A session's word as a path: as given if it is there, else a name in the
/// black box's folder `dir` (`session-1797564062`, with or without `.bb`),
/// made absolute (2026-12-18: a bare name read from another folder failed
/// with "path not found").
fn in_folder(spec: &str, dir: &Path) -> PathBuf {
    let p = PathBuf::from(spec);
    if p.exists() {
        return std::path::absolute(&p).unwrap_or(p);
    }
    if p.parent().is_none_or(|d| d.as_os_str().is_empty()) {
        for name in [spec.to_owned(), format!("{spec}.bb")] {
            let q = dir.join(&name);
            if q.exists() {
                return q;
            }
        }
    }
    p
}

fn import_log(log: &Path, recording: Option<&Path>) -> Result<PathBuf> {
    let out = match recording {
        Some(r) => import::from_logs(log, Some(r), &import::imported_dir()),
        None => import::import_default(log),
    }
    .with_context(|| format!("importing {}", log.display()))?;
    println!("imported {} → {}", log.display(), out.display());
    Ok(out)
}

/// The page's path: `--out` (a file, or a folder for `name`) or `default`.
fn out_path(out: Option<&Path>, name: &str, default: PathBuf) -> PathBuf {
    match out {
        Some(o) if o.extension().is_some_and(|e| e.eq_ignore_ascii_case("html")) => o.to_owned(),
        Some(o) => o.join(name),
        None => default,
    }
}

fn write(path: &Path, text: &str) -> Result<()> {
    if let Some(d) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(d).with_context(|| format!("making {}", d.display()))?;
    }
    std::fs::write(path, text).with_context(|| format!("writing {}", path.display()))?;
    println!("wrote {} ({} KB)", path.display(), text.len().div_ceil(1024));
    Ok(())
}

fn open(path: &Path) -> Result<report::Report> {
    let s = mudskipper_blackbox::upgrade::open(path).with_context(|| format!("reading {}", path.display()))?;
    Ok(report::build(&s))
}

pub fn run(a: Args) -> Result<()> {
    if let Some(pair) = &a.compare {
        let (pa, pb) = (resolve(&pair[0])?, resolve(&pair[1])?);
        let (ra, rb) = (open(&pa)?, open(&pb)?);
        let c = report::compare::Compare::new(&ra, &rb);
        // (Lane fx-report: refused when the runs' scene conditions differ; said here too.)
        println!("{}", c.comparable_line());
        let name = format!("compare-{}-vs-{}.html", ra.session, rb.session);
        let default = pb.parent().unwrap_or(Path::new(".")).join(&name);
        let html = out_path(a.out.as_deref(), &name, default);
        write(&html, &c.html())?;
        if a.md {
            let md = c.md();
            write(&html.with_extension("md"), &md)?;
            println!("\n{md}");
        }
        if a.json {
            write(&html.with_extension("json"), &c.json())?;
        }
        return Ok(());
    }
    let path = match (&a.import, &a.session) {
        (Some(log), _) => import_log(log, a.recording.as_deref())?,
        (None, Some(s)) => resolve(s)?,
        (None, None) => resolve("latest")?,
    };
    let r = open(&path)?;
    let name = format!("{}.html", if r.session.is_empty() { "session" } else { &r.session });
    let html = out_path(a.out.as_deref(), &name, report::default_out(&r, "html"));
    write(&html, &report::html::page(&r))?;
    if a.md {
        let md = report::md::summary(&r);
        write(&html.with_extension("md"), &md)?;
        println!("\n{md}");
    }
    if a.json {
        write(&html.with_extension("json"), &report::json::report(&r))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn out_paths() {
        let d = PathBuf::from("C:/x/session-1.html");
        assert_eq!(out_path(None, "a.html", d.clone()), d);
        assert_eq!(out_path(Some(Path::new("C:/y/r.html")), "a.html", d.clone()), PathBuf::from("C:/y/r.html"));
        assert_eq!(out_path(Some(Path::new("C:/y")), "a.html", d), PathBuf::from("C:/y").join("a.html"));
    }

    #[test]
    fn bare_session_names_are_found_in_the_black_box_folder() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("session-5.bb"), b"x").unwrap();
        assert_eq!(in_folder("session-5.bb", dir.path()), dir.path().join("session-5.bb"));
        assert_eq!(in_folder("session-5", dir.path()), dir.path().join("session-5.bb"));
        assert_eq!(in_folder("nowhere/session-6.bb", dir.path()), PathBuf::from("nowhere/session-6.bb"));
    }

    #[test]
    fn the_command_line_parses() {
        use clap::Parser;
        #[derive(Parser)]
        struct Cli {
            #[command(flatten)]
            a: Args,
        }
        let c = Cli::try_parse_from(["report", "--compare", "latest", "x.bb", "--md"]).unwrap();
        assert_eq!(c.a.compare.as_deref(), Some(&["latest".to_owned(), "x.bb".to_owned()][..]));
        assert!(c.a.md);
        assert!(Cli::try_parse_from(["report", "--recording", "r.txt"]).is_err());
        let c = Cli::try_parse_from(["report", "--import", "play.log", "--recording", "r.txt", "--json"]).unwrap();
        assert_eq!(c.a.import, Some(PathBuf::from("play.log")));
        assert!(c.a.json);
    }
}
