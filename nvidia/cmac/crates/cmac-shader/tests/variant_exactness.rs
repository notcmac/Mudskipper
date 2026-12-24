//! The offline exactness pre-filter of the self-tuning shaders (the learning plan's §5 B3,
//! design-b3 §11, tests 15-16): a cheap first "no" before any check on the card in a game.
//!
//! Corpus mode: with `CMAC_CORPUS_DXBC_DIR` set, each `<hash>.dxbc` there (the first
//! [`MOST`] in name order) is translated in every form a tuned
//! program may take, each form several times: a form whose translation is not the same bytes
//! every time cannot be proved on the card (its key would not hold either), so it is a "no". The
//! folder is the player's own; no program is ever committed (no game dumps). Skipped without it.
//!
//! The forms: the stock translation today. B1's knob vectors (`translate_amd_tuned`, built in
//! its own lane) join [`forms`] when that API lands, and with them the device half of test 15
//! (the same input dispatched through the stock and the knob forms, compared word by word, on the
//! hardware device and on WARP; the harness of `tests/page_boundaries/dispatch.rs`).
//!
//! An integration test: nothing is added to `sources()`, so no key moves on either card maker.

use cmac_shader::emit;

/// How many times each form is translated.
const REPEATS: usize = 3;
/// How many corpus programs are read (in name order).
const MOST: usize = 64;

/// A form of translation a tuned program may take: its name and the translation.
type Form = (&'static str, fn(&[u8]) -> Result<emit::HostShader, String>);

fn stock(bytes: &[u8]) -> Result<emit::HostShader, String> {
    emit::translate(bytes).map_err(|e| e.to_string())
}

/// Every form checked (B1's knob forms join here).
fn forms() -> Vec<Form> {
    vec![("stock", stock)]
}

/// The corpus's programs, or none (skipped).
fn corpus() -> Vec<(String, Vec<u8>)> {
    let Some(dir) = std::env::var_os("CMAC_CORPUS_DXBC_DIR").map(std::path::PathBuf::from) else {
        eprintln!("skipped: CMAC_CORPUS_DXBC_DIR is not set");
        return Vec::new();
    };
    let Ok(entries) = std::fs::read_dir(&dir) else {
        eprintln!("skipped: CMAC_CORPUS_DXBC_DIR is not a folder");
        return Vec::new();
    };
    let mut names: Vec<_> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "dxbc"))
        .collect();
    names.sort();
    names
        .into_iter()
        .take(MOST)
        .filter_map(|p| Some((p.file_stem()?.to_string_lossy().into_owned(), std::fs::read(&p).ok()?)))
        .collect()
}

/// The forms a program fails: its name and why.
fn not_exact(bytes: &[u8], forms: &[Form]) -> Vec<(&'static str, String)> {
    let mut failed = Vec::new();
    for &(name, translate) in forms {
        let first = match translate(bytes) {
            Ok(s) => s,
            // (A program the form does not translate is no tuning candidate; not a failure here.)
            Err(_) => continue,
        };
        for run in 1..REPEATS {
            match translate(bytes) {
                Ok(next) if next.dxil == first.dxil => {}
                Ok(_) => {
                    failed.push((name, format!("other bytes at repeat {run}")));
                    break;
                }
                Err(e) => {
                    failed.push((name, format!("failed at repeat {run}: {e}")));
                    break;
                }
            }
        }
    }
    failed
}

#[test]
fn every_form_of_every_corpus_program_translates_the_same_every_time() {
    let forms = forms();
    let mut bad = Vec::new();
    for (name, bytes) in corpus() {
        for (form, why) in not_exact(&bytes, &forms) {
            bad.push(format!("{name} ({form}): {why}"));
        }
    }
    assert!(bad.is_empty(), "not the same translation every time:\n{}", bad.join("\n"));
}

#[test]
fn bytes_that_are_no_container_fail_no_form() {
    // A form that cannot translate a program refuses it; it is not a difference.
    assert!(not_exact(b"not a container", &forms()).is_empty());
    assert_eq!(forms()[0].0, "stock");
}
