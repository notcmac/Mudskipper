//! The compile-before-play question over the window (2026-12-06, the master
//! plan's S2.2, `launcher\compile.rs`): its heading and text, what each
//! answer does, why Play now is not offered where it is not, the three
//! answers as buttons, and the link to the four steps (S2.1). Drawn through
//! the kit since the launcher rework (2026-12-10): its buttons are regions
//! like any other, and nothing under it answers the mouse while it is
//! asked. Its text is English until the locales have it.
//!
//! Since 2026-12-12 the same panel also makes the NVIDIA engine's offer: Play
//! with "Always compile pipelines before playing" off and pipelines left asks
//! whether to turn it on (Turn it on, Not now; `Asking::offer`).

use windows_sys::Win32::Graphics::Gdi::{DT_CENTER, DT_RIGHT, DT_WORDBREAK};

use super::super::compile;
use super::kit::{AMBER, Button, DIM, FAINT, INK, INK_DARK, LINE, ORANGE, ORANGE_HOT, ROSE_BRIGHT, ROSE_HOT, Rect, SUBTEXT, Ui, mix, with_alpha};
use super::{ASK_EXPLAIN, CompileUi, Own, lh, lw};

/// The question's panel, in the middle of the window (of the layout as it
/// is now: the screen's where the window fills it, 2026-12-11).
fn panel() -> Rect {
    [(lw() - 780) / 2, (lh() - 430) / 2, 780, 430]
}
/// Its three answers, in the order of [`Own::Ask`]'s numbers.
const ANSWERS: [&str; 3] = ["Compile now", "Play now", "Always do this"];

/// The question, over everything else.
pub(super) fn draw(ui: &mut Ui, asked: &CompileUi) {
    let Some(a) = &asked.asking else { return };
    let q = &a.question;
    ui.c.fill_rect_argb([0, 0, lw(), lh()], 0xcc0c0714);
    let panel = panel();
    ui.c.round_argb(panel, 14, 0xff211634);
    ui.c.stroke_round_argb(panel, 14, 1.0, 0x3cffffff);
    let [left, top, width, height] = panel;
    let (x, w) = (left + 32, width - 64);
    // (The NVIDIA engine's offer to turn on "Always compile pipelines" has its
    // own heading, text and two answers, in the same panel: 2026-12-12.)
    let heading = if a.offer { q.offer_heading().to_owned() } else { q.heading() };
    ui.c.text(&heading, [x, top + 24, w, 30], 20, 600, INK, LINE);
    ui.c.gradient_h_argb([x, top + 60, 64, 3], 1, with_alpha(ROSE_BRIGHT, 1.0), with_alpha(ORANGE, 1.0));
    let mut y = top + 78;
    if asked.explain {
        // The four steps in place of the text and answers (2026-12-06, S2.1).
        ui.c.text(compile::FOUR_STEPS_HEADING, [x, y, w, 22], 15, 600, INK, LINE);
        y += 28;
        for step in compile::FOUR_STEPS {
            let h = ui.c.text_height(step, w, 13, 400);
            ui.c.text(step, [x, y, w, h], 13, 400, SUBTEXT, DT_WORDBREAK);
            y += h + 7;
        }
        let h = ui.c.text_height(compile::FOUR_STEPS_END, w, 13, 600);
        ui.c.text(compile::FOUR_STEPS_END, [x, y + 2, w, h], 13, 600, INK, DT_WORDBREAK);
    } else if a.offer {
        // The offer (2026-12-12): what is left and what each answer does.
        let body = q.offer_text();
        let h = ui.c.text_height(&body, w, 14, 400);
        ui.c.text(&body, [x, y, w, h], 14, 400, SUBTEXT, DT_WORDBREAK);
        y += h + 14;
        let tip = "You can change it any time under Settings > Game & tools.";
        ui.c.text(tip, [x, y, w, 20], 13, 400, DIM, LINE);
        y += 26;
        // Where what is left would not fit in memory, the passes run this
        // time whichever is chosen (`cmac::preload`): said, so Not now is no
        // surprise.
        if let Some(why) = &q.no_play_now {
            let note = format!("This time the game opens after the pipelines either way: {why}");
            let h = ui.c.text_height(&note, w, 13, 600);
            ui.c.text(&note, [x, y, w, h], 13, 600, AMBER, DT_WORDBREAK);
        }
    } else {
        let body = q.text();
        let h = ui.c.text_height(&body, w, 14, 400);
        ui.c.text(&body, [x, y, w, h], 14, 400, SUBTEXT, DT_WORDBREAK);
        y += h + 14;
        for (n, line) in q.answers().iter().enumerate() {
            let off = n == 1 && q.no_play_now.is_some();
            let h = ui.c.text_height(line, w, 13, 400);
            ui.c.text(line, [x, y, w, h], 13, 400, if off { FAINT } else { DIM }, DT_WORDBREAK);
            y += h + 6;
        }
        if let Some(why) = &q.no_play_now {
            let h = ui.c.text_height(why, w, 13, 600);
            ui.c.text(why, [x, y + 4, w, h], 13, 600, AMBER, DT_WORDBREAK);
        }
    }

    // The three answers: Compile now first, in PLAY's colours (the plan's
    // first and the safe one); Play now greyed where it is not offered. The
    // offer's two (2026-12-12): Turn it on first, in PLAY's colours; Not now
    // is always there to click.
    let answers: Vec<(&str, String)> =
        if a.offer { q.offer_answers().into() } else { ANSWERS.into_iter().zip(q.button_notes()).collect() };
    let count = answers.len() as i32;
    let button_w = (w - (count - 1) * 12) / count;
    let by = top + height - 110;
    for (n, (label, note)) in answers.iter().enumerate() {
        let at = [x + n as i32 * (button_w + 12), by, button_w, 56];
        let off = !a.offer && n == 1 && q.no_play_now.is_some();
        let hover = if off { 0.0 } else { ui.hit(at, Own::Ask(n as u8)) };
        let (ink, sub) = if off {
            ui.c.round_argb(at, 10, 0x0cffffff);
            ui.c.stroke_round_argb(at, 10, 1.0, 0x14ffffff);
            (FAINT, FAINT)
        } else if n == 0 {
            ui.c.gradient_h_argb(at, 10, mix(with_alpha(ROSE_BRIGHT, 1.0), with_alpha(ROSE_HOT, 1.0), hover), mix(with_alpha(ORANGE, 1.0), with_alpha(ORANGE_HOT, 1.0), hover));
            ui.c.stroke_round_argb(at, 10, 1.0, mix(0x40ffffff, 0xa0ffffff, hover));
            (INK_DARK, 0x4b3b5a)
        } else {
            ui.c.round_argb(at, 10, mix(0x16ffffff, 0x2cffffff, hover));
            ui.c.stroke_round_argb(at, 10, 1.0, mix(0x30ffffff, 0x58ffffff, hover));
            (INK, DIM)
        };
        ui.c.text(label, [at[0], at[1] + 8, at[2], 22], 15, 600, ink, LINE | DT_CENTER);
        ui.c.text(note, [at[0] + 8, at[1] + 30, at[2] - 16, 18], 12, 400, sub, LINE | DT_CENTER);
    }

    // "What are pipelines? (H)", or the way back (S2.1, 2026-12-06); and the keys.
    let link = Button::link(if asked.explain { "Back to the question (H)" } else { "What are pipelines? (H)" });
    let link_w = ui.button_w(&link);
    ui.button([x, top + height - 42, link_w, 24], &link, Own::Ask(ASK_EXPLAIN as u8));
    let keys = if a.offer { "Enter: turn it on  \u{00b7}  Esc: back" } else { "Enter: compile now  \u{00b7}  Esc: back" };
    ui.c.text(keys, [x + w - 300, top + height - 42, 300, 24], 12, 400, DIM, LINE | DT_RIGHT);
}
