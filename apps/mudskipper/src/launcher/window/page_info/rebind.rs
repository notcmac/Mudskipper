//! Another key or other buttons for what the Info page lists (2026-12-30): a click on a cap waits
//! for the next key, or for buttons held together and let go. What may be one is the engine's own
//! table (`mudskipper_menu::keys::bind`), and a change goes into the file the engine reads
//! (`launcher::keys_file`).
//!
//! All of it lives on the window's thread. Nothing here takes the window.

use std::cell::RefCell;

use mudskipper_menu::keys::bind::{self, Edits, Found, Hotkey, LINES, No, PAD_LINES, PadAction, PadFound, PadRefusal, Refusal, clash, pad};

use super::super::super::choices::Choices;
use super::super::super::keys_file::{Place, VISE_ALWAYS, VISE_COMBOS, Vise};
use super::t;

/// What a cap stands for: a key or buttons, and which of an action's.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Who {
    Key(Hotkey, usize),
    Pad(PadAction, usize),
    ViseKey,
    VisePad,
}

impl Who {
    /// Whether it is buttons on a controller.
    pub(super) fn pads(self) -> bool {
        matches!(self, Who::Pad(..) | Who::VisePad)
    }

    fn vise(self) -> bool {
        matches!(self, Who::ViseKey | Who::VisePad)
    }

    fn name(self) -> &'static str {
        match self {
            Who::Key(hotkey, _) => name(hotkey),
            Who::Pad(action, _) => pad_name(action),
            Who::ViseKey | Who::VisePad => t("launcher.info.key.vise"),
        }
    }
}

/// The keys and the buttons as they are set.
#[derive(Clone, Debug, Default)]
pub(super) struct Keys {
    pub(super) found: Found,
    pub(super) pads: PadFound,
    /// None where VISE is not installed.
    pub(super) vise: Option<Vise>,
}

impl Keys {
    pub(super) fn vise_changed(&self) -> bool {
        self.vise.is_some_and(|vise| vise != Vise::default())
    }

    /// Whether anything is not as it always was.
    pub(super) fn changed(&self) -> bool {
        bind::HOTKEYS.into_iter().any(|h| self.found.changed(h)) || [PadAction::Menu, PadAction::FirstPerson].into_iter().any(|a| self.pads.changed(a)) || self.vise_changed()
    }
}

/// A cap that waits for its new key or buttons.
#[derive(Clone, Copy, Debug)]
struct Wait {
    who: Who,
    /// The controller's buttons were all up since the wait began: the press that began it is
    /// over.
    ready: bool,
    /// The buttons held since then.
    held: u32,
}

/// How long the files' last look counts, and how long a line on the last change stands.
const LOOK_MS: u64 = 1_000;
const SAID_MS: u64 = 60_000;

#[derive(Default)]
struct State {
    /// None: the files are not known (in the tests, unless one names them).
    place: Option<Place>,
    keys: Keys,
    looked: Option<u64>,
    wait: Option<Wait>,
    /// The key that ended the last wait.
    last: Option<u8>,
    /// What came of the last press, whether it was refused, and when.
    said: Option<(String, bool, u64)>,
    /// That was about the controller's buttons.
    pads: bool,
    now: u64,
    playing: bool,
    /// The game that runs looks at its file again (`CMAC_CONTROLS_WATCH`).
    watched: bool,
    /// The file was made while the game runs, which does not know it.
    unknown: bool,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

/// The keys as they are now, for a paint at `now`. The files are looked at once a second at most,
/// and not while a cap waits.
pub(super) fn keys(c: &Choices, now: u64) -> Keys {
    STATE.with_borrow_mut(|s| {
        s.now = now;
        s.playing = super::super::PLAYING.load(std::sync::atomic::Ordering::Relaxed);
        s.unknown &= s.playing;
        s.watched = !matches!(super::super::profiles::extra(c, "CMAC_CONTROLS_WATCH"), Some("0" | "off" | "false" | "no"));
        if s.wait.is_none() && s.looked.is_none_or(|at| now.saturating_sub(at) >= LOOK_MS) {
            s.place = place(c);
            // (One that can not be read now is looked at again in a second.)
            let _ = s.look(false);
        }
        s.keys.clone()
    })
}

#[cfg(not(test))]
fn place(c: &Choices) -> Option<Place> {
    let typed = |key| super::super::profiles::extra(c, key).filter(|v| !v.is_empty()).map(std::path::PathBuf::from);
    Some(Place {
        home: super::super::super::home().ok()?,
        named: typed("CMAC_CONTROLS_INI"),
        data: typed("CMAC_DATA_DIR"),
        engine: super::super::super::pcchecks::cmac_program().and_then(|exe| exe.parent().map(Into::into)),
        vise: crate::mods::vise_dir(),
    })
}

/// (Never the files of whoever runs the tests.)
#[cfg(test)]
fn place(_: &Choices) -> Option<Place> {
    tests::PLACE.with_borrow(Clone::clone)
}

/// The cap that waits.
pub(super) fn waits() -> Option<Who> {
    STATE.with_borrow(|s| s.wait.map(|w| w.who))
}

/// What the waiting cap says: what to do, or the buttons held so far.
pub(super) fn waiting_cap() -> String {
    STATE.with_borrow(|s| match s.wait {
        Some(Wait { who, held: 0, .. }) if who.pads() => t("launcher.info.keys.hold").to_owned(),
        Some(Wait { who, held, .. }) if who.pads() => chord(held, false),
        _ => t("launcher.info.keys.press").to_owned(),
    })
}

/// The line under the card's title, and whether it is a refusal.
pub(super) fn line() -> (String, bool) {
    STATE.with_borrow(|s| match (&s.said, s.wait) {
        (Some((said, bad, at)), wait) if wait.is_some() || s.now.saturating_sub(*at) < SAID_MS => (said.clone(), *bad),
        (_, Some(w)) => {
            let how = if w.who.pads() { "launcher.info.keys.wait_pad" } else { "launcher.info.keys.wait_key" };
            (t(how).replace("{0}", w.who.name()), false)
        }
        _ => (t("launcher.info.keys.help").to_owned(), false),
    })
}

/// Whether [`line()`] is about the controller's buttons: it stands with them then, in view.
pub(super) fn line_of_pads() -> bool {
    STATE.with_borrow(|s| s.pads) && line().0 != t("launcher.info.keys.help")
}

/// A click on `who`'s cap: it waits, or no longer does.
pub(super) fn begin(who: Who) {
    STATE.with_borrow_mut(|s| {
        (s.said, s.pads) = (None, who.pads());
        if s.wait.take().is_some_and(|w| w.who == who) {
            return;
        }
        // (VISE writes its file itself while it runs.)
        if who.vise() && s.playing {
            return s.say(t("launcher.info.keys.no.running").to_owned(), true);
        }
        s.wait = Some(Wait { who, ready: false, held: 0 });
    });
}

/// Nothing waits any more, and nothing is changed.
pub(super) fn cancel() {
    STATE.with_borrow_mut(|s| {
        if s.wait.take().is_some() {
            s.said = None;
        }
    });
}

/// A key was pressed while a cap waits.
pub(super) fn key(key: u8) {
    STATE.with_borrow_mut(|s| {
        s.key(key);
        s.last = s.wait.is_none().then_some(key);
    });
}

pub(super) fn last() -> Option<u8> {
    STATE.with_borrow(|s| s.last)
}

/// A button of the mouse other than its left one.
pub(super) fn mouse() {
    STATE.with_borrow_mut(|s| {
        if s.wait.is_some_and(|w| !w.who.pads()) {
            s.say(why_not(No::Mouse), true);
        }
    });
}

/// The controller's buttons as they are held now, none without a controller. Returns whether
/// anything on the page changed.
pub(super) fn pad(held: Option<u32>) -> bool {
    STATE.with_borrow_mut(|s| s.pad(held))
}

/// The row of `who` as it always was; `hotkeys` are the ones of a row of keys.
pub(super) fn reset(who: Who, hotkeys: &[Hotkey]) {
    STATE.with_borrow_mut(|s| {
        (s.wait, s.pads) = (None, who.pads());
        s.make(|s| s.reset(who, hotkeys));
    });
}

pub(super) fn reset_all() {
    STATE.with_borrow_mut(|s| {
        (s.wait, s.pads) = (None, false);
        s.make(State::reset_all);
    });
}

/// `chord` in this language's words, for an Xbox controller or a PlayStation one.
pub(super) fn chord(chord: u32, playstation: bool) -> String {
    let ways = ["launcher.info.pad.up", "launcher.info.pad.down", "launcher.info.pad.left", "launcher.info.pad.right"].map(t);
    bind::chord_shown(chord, playstation, ways)
}

/// [`chord`] with the d-pad's four as arrows, where there is little room.
pub(super) fn short_chord(chord: u32, playstation: bool) -> String {
    bind::chord_shown(chord, playstation, ["\u{2191}", "\u{2193}", "\u{2190}", "\u{2192}"])
}

/// `key` as its cap says it: what stands on it on this PC's keyboard.
pub(super) fn cap(key: u8) -> String {
    #[cfg(not(test))]
    if (0xBA..=0xE2).contains(&key) {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{MAPVK_VK_TO_CHAR, MapVirtualKeyW};
        // SAFETY: a plain question. (The top bit says that it is an accent for the next letter.)
        let letter = unsafe { MapVirtualKeyW(u32::from(key), MAPVK_VK_TO_CHAR) } & 0x7fff_ffff;
        if let Some(letter) = char::from_u32(letter).filter(|c| !c.is_control() && !c.is_whitespace()) {
            return letter.to_string();
        }
    }
    bind::cap(key)
}

fn name(hotkey: Hotkey) -> &'static str {
    t(match hotkey {
        Hotkey::Menu => "launcher.info.key.menu",
        Hotkey::Panel => "launcher.info.key.perf",
        Hotkey::Recording => "launcher.info.key.record",
        Hotkey::Mark => "launcher.info.key.mark",
        Hotkey::Specs => "launcher.info.key.specs",
        Hotkey::FirstPerson => "launcher.info.key.first_person",
        Hotkey::MouseCapture => "launcher.info.key.mouse",
        Hotkey::AutoCenter => "launcher.info.key.car_camera",
        Hotkey::OnFoot => "launcher.info.keys.on_foot",
        Hotkey::MouseSlower | Hotkey::MouseFaster => "launcher.info.key.mouse_speed",
    })
}

fn pad_name(action: PadAction) -> &'static str {
    match action {
        PadAction::Menu => name(Hotkey::Menu),
        PadAction::FirstPerson => name(Hotkey::FirstPerson),
    }
}

fn why_not(no: No) -> String {
    t(match no {
        No::Mouse => "launcher.info.keys.no.mouse",
        No::Modifier | No::Escape => "launcher.info.keys.no.modifier",
        No::FullScreen => "launcher.info.keys.no.full_screen",
        No::Steers => "launcher.info.keys.no.steers",
    })
    .to_owned()
}

fn keys_last(refusal: Refusal) -> String {
    match refusal {
        Refusal::Key(no) => why_not(no),
        Refusal::MenusLast => t("launcher.info.keys.no.last").to_owned(),
    }
}

/// What a change says once it is made, or why it was not made.
type Done = Result<String, String>;

impl State {
    /// Looks at the files, and leaves the keys as they were where one can not be read. `wait`: a
    /// moment, where another program holds it (never in a paint).
    fn look(&mut self, wait: bool) -> Result<(), String> {
        self.looked = Some(self.now);
        self.keys = match &self.place {
            Some(place) => {
                let entries = place.entries(wait).map_err(not_saved)?;
                Keys { found: bind::resolve(&entries), pads: bind::resolve_pads(&entries), vise: place.vise(wait).map_err(not_saved)? }
            }
            None => Keys { vise: Some(Vise::default()), ..Keys::default() },
        };
        Ok(())
    }

    /// Makes `change`, worked out from what the files hold at this moment: the menu in the game
    /// may have written them while the cap waited.
    fn make(&mut self, change: impl FnOnce(&mut State) -> Done) {
        let done = self.look(true).and_then(|()| change(self));
        self.settle(done);
    }

    fn say(&mut self, said: String, bad: bool) {
        self.said = (!said.is_empty()).then_some((said, bad, self.now));
    }

    /// The end of a change: said, and the files looked at again.
    fn settle(&mut self, done: Done) {
        match done {
            Ok(said) => {
                self.wait = None;
                self.say(said, false);
            }
            // (Still waiting where it was: another key may do.)
            Err(why) => self.say(why, true),
        }
        let _ = self.look(false);
    }

    fn key(&mut self, key: u8) {
        let Some(wait) = self.wait else { return };
        if key == 0x1B {
            (self.wait, self.said) = (None, None);
        } else if !wait.who.pads() {
            self.make(|s| match wait.who {
                Who::Key(hotkey, at) => s.give_key(hotkey, at, key),
                _ => s.give_vise(key),
            });
        }
    }

    fn pad(&mut self, held: Option<u32>) -> bool {
        let Some(wait) = &mut self.wait else { return false };
        let who = wait.who;
        let Some(held) = held else {
            if who.pads() {
                self.wait = None;
                self.say(t("launcher.info.keys.no.pad").to_owned(), true);
            }
            return who.pads();
        };
        if !wait.ready {
            wait.ready = held == 0;
            return false;
        }
        let before = wait.held;
        if held != 0 {
            wait.held |= held;
            let more = wait.held != before;
            if more {
                self.said = None;
            }
            return more;
        }
        wait.held = 0;
        if before == 0 {
            return false;
        }
        // (B alone steps back, as everywhere.)
        if before == pad::B {
            (self.wait, self.said) = (None, None);
        } else if who.pads() {
            self.make(|s| match who {
                Who::Pad(action, at) => s.give_pad(action, at, before),
                _ => s.give_vise_pad(before),
            });
        }
        true
    }

    /// Writes `edits` into the engine's file. Returns what is to be said of when they work.
    fn write(&mut self, edits: &Edits) -> Done {
        if edits.is_empty() {
            return Ok(String::new());
        }
        let place = self.place.as_ref().ok_or_else(|| not_saved("-"))?;
        let known = place.change(edits).map_err(not_saved)?;
        self.unknown |= self.playing && !known;
        Ok(if self.playing && (self.unknown || !self.watched) { t("launcher.info.keys.next").to_owned() } else { String::new() })
    }

    fn give_key(&mut self, hotkey: Hotkey, at: usize, key: u8) -> Done {
        may_be_a_key(key)?;
        if self.keys.vise.is_some_and(|vise| vise.key == key) {
            return Err(t("launcher.info.keys.no.vise").to_owned());
        }
        let change = self.keys.found.rebind(hotkey, at, key).map_err(keys_last)?;
        let when = self.write(&change.edits)?;
        let taken = change.from.iter().map(|&(who, none)| moved(&cap(key), name(who), none));
        // (The function keys do nothing in the game itself.)
        let games = (!change.edits.is_empty() && !(0x70..=0x7B).contains(&key)).then(|| t("launcher.info.keys.game").to_owned());
        Ok(joined(taken.chain(games).chain([when])))
    }

    fn give_vise(&mut self, key: u8) -> Done {
        const BACKSPACE: u8 = 0x08;
        /// The menu's second key, which the launcher keeps from it (`crate::vise`).
        const F4: u8 = 0x73;
        may_be_a_key(key)?;
        if matches!(key, BACKSPACE | F4) {
            return Err(t("launcher.info.keys.no.vise_key").to_owned());
        }
        let Some(vise) = self.keys.vise.filter(|vise| vise.key != key) else { return Ok(String::new()) };
        let change = self.keys.found.without(key, None, true).map_err(keys_last)?;
        self.write_both(Vise { key, ..vise }, &change.edits)?;
        Ok(joined(change.from.iter().map(|&(who, none)| moved(&cap(key), name(who), none))))
    }

    fn write_vise(&self, vise: Vise) -> Result<(), String> {
        if self.playing {
            return Err(t("launcher.info.keys.no.running").to_owned());
        }
        self.place.as_ref().ok_or_else(|| not_saved("-"))?.change_vise(vise).map_err(not_saved)
    }

    /// Writes VISE's file, then `edits` into the engine's: both or neither.
    fn write_both(&mut self, vise: Vise, edits: &Edits) -> Done {
        let was = self.keys.vise;
        self.write_vise(vise)?;
        self.write(edits).inspect_err(|_| {
            let _ = was.map(|was| self.write_vise(was));
        })
    }

    fn give_pad(&mut self, action: PadAction, at: usize, chord: u32) -> Done {
        // (Too few or too many are that alone, whoever else has them.)
        if (2..=3).contains(&chord.count_ones()) && self.keys.vise.is_some_and(|vise| vise.pad && (clash(chord, VISE_COMBOS[vise.combo]) || clash(chord, VISE_ALWAYS))) {
            return Err(t("launcher.info.keys.no.vise").to_owned());
        }
        let change = self.keys.pads.rebind(action, at, chord).map_err(|refusal| {
            t(match refusal {
                PadRefusal::TooFew => "launcher.info.keys.no.few",
                PadRefusal::TooMany => "launcher.info.keys.no.many",
                PadRefusal::MenusLast => "launcher.info.keys.no.last",
            })
            .to_owned()
        })?;
        let when = self.write(&change.edits)?;
        let taken = change.from.iter().map(|&(who, none)| moved(&self::chord(chord, false), pad_name(who), none));
        let own = !change.edits.is_empty() && !PAD_LINES[action as usize].1.contains(&chord);
        Ok(joined(taken.chain(own.then(|| t("launcher.info.keys.late").to_owned())).chain([when])))
    }

    fn give_vise_pad(&mut self, chord: u32) -> Done {
        let Some(combo) = VISE_COMBOS.iter().position(|&c| c == chord) else {
            let all = VISE_COMBOS.map(|c| short_chord(c, false)).join(", ");
            return Err(t("launcher.info.keys.no.vise_pad").replace("{0}", &all));
        };
        for action in [PadAction::Menu, PadAction::FirstPerson] {
            if self.keys.pads.shown(action).into_iter().any(|c| clash(c, chord)) {
                return Err(t("launcher.info.keys.no.taken").replace("{0}", pad_name(action)));
            }
        }
        // (The same ones again turn the controller on where VISE's settings have it off.)
        match self.keys.vise.filter(|vise| vise.combo != combo || !vise.pad) {
            Some(vise) => self.write_vise(Vise { combo, pad: true, ..vise }).map(|()| String::new()),
            None => Ok(String::new()),
        }
    }

    fn reset(&mut self, who: Who, hotkeys: &[Hotkey]) -> Done {
        match who {
            Who::Key(..) => {
                let vise = self.keys.vise.map(|vise| vise.key);
                if hotkeys.iter().any(|&h| vise.is_some_and(|key| LINES[h as usize].1.contains(&key))) {
                    return Err(t("launcher.info.keys.no.vise").to_owned());
                }
                let mut said = String::new();
                for &hotkey in hotkeys.iter().filter(|&&h| self.keys.found.changed(h)).collect::<Vec<_>>() {
                    said = self.write(&self.keys.found.reset(hotkey))?;
                    self.look(true)?;
                }
                Ok(said)
            }
            Who::Pad(action, _) => self.write(&self.keys.pads.reset(action)),
            Who::ViseKey => self.give_vise(Vise::default().key),
            Who::VisePad => self.give_vise_pad(VISE_COMBOS[Vise::default().combo]),
        }
    }

    fn reset_all(&mut self) -> Done {
        let all: Edits = LINES.iter().map(|l| l.0).chain(PAD_LINES.iter().map(|l| l.0)).map(|name| (name, None)).collect();
        let Some(vise) = self.keys.vise.filter(|&vise| vise != Vise::default()) else { return self.write(&all) };
        if !self.playing {
            return self.write_both(Vise::default(), &all);
        }
        // VISE's wait until the game is closed, and with them what always had the key VISE's menu
        // opens with now: the rest goes back.
        let ours: Vec<Hotkey> = bind::HOTKEYS.into_iter().filter(|&h| !LINES[h as usize].1.contains(&vise.key)).collect();
        let mut said = self.reset(Who::Key(Hotkey::Menu, 0), &ours)?;
        for action in [PadAction::Menu, PadAction::FirstPerson] {
            if self.keys.pads.changed(action) {
                said = self.reset(Who::Pad(action, 0), &[])?;
                self.look(true)?;
            }
        }
        Err(joined([said, t("launcher.info.keys.no.running").to_owned()].into_iter()))
    }
}

/// The keys no action gets: the engine's rules for the menu's own, for each of them (a key that
/// steers the menu would do both there), and those without a name.
fn may_be_a_key(key: u8) -> Result<(), String> {
    match bind::refused(Hotkey::Menu, key) {
        Some(no) => Err(why_not(no)),
        None if !bind::has_name(key) => Err(t("launcher.info.keys.no.unknown").to_owned()),
        None => Ok(()),
    }
}

fn not_saved(why: impl std::fmt::Display) -> String {
    t("launcher.info.keys.no.saved").replace("{0}", &why.to_string())
}

/// `what` went to another action: `from` had it.
fn moved(what: &str, from: &str, none: bool) -> String {
    t(if none { "launcher.info.keys.moved_none" } else { "launcher.info.keys.moved" }).replace("{0}", what).replace("{1}", from)
}

fn joined(all: impl Iterator<Item = String>) -> String {
    all.filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ")
}

/// For the page's own tests and pictures: the files in `place` from now on, on this thread.
#[cfg(test)]
pub(super) fn at(place: Option<Place>) {
    tests::PLACE.set(place);
    STATE.set(State::default());
}

#[cfg(test)]
mod tests {
    use super::*;

    thread_local! {
        pub(super) static PLACE: RefCell<Option<Place>> = const { RefCell::new(None) };
    }

    /// A launcher's folder with `controls` as the engine's file, and VISE.
    fn folder(controls: &str) -> (tempfile::TempDir, impl Fn() -> String) {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().to_owned();
        let (own, vise) = (home.join("cmac"), home.join("VISE"));
        for dir in [&own, &vise.join("plugins")] {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::write(own.join("controls.ini"), controls).unwrap();
        std::fs::write(vise.join("vise_core.dll"), b"MZ").unwrap();
        std::fs::write(vise.join("plugins/vise-menu.asi"), b"MZ").unwrap();
        at(Some(Place { home, vise: Some(vise), ..Place::default() }));
        (dir, move || std::fs::read_to_string(own.join("controls.ini")).unwrap())
    }

    fn now(at: u64) -> Keys {
        keys(&Choices::default(), at)
    }

    #[test]
    fn a_key_is_waited_for_taken_refused_and_cancelled() {
        let (_dir, file) = folder("; mine\r\njump = B\r\n");
        assert_eq!(now(0).found, Found::default());
        assert_eq!((waits(), line()), (None, (t("launcher.info.keys.help").to_owned(), false)));
        begin(Who::Key(Hotkey::Specs, 0));
        assert_eq!(waits(), Some(Who::Key(Hotkey::Specs, 0)));
        assert_eq!(waiting_cap(), t("launcher.info.keys.press"));
        // Refused, with the reason, and it still waits.
        for (no, why) in [
            (0x10, "launcher.info.keys.no.modifier"),
            (0xA3, "launcher.info.keys.no.modifier"),
            (0x12, "launcher.info.keys.no.modifier"),
            (0x7A, "launcher.info.keys.no.full_screen"),
            (0x0D, "launcher.info.keys.no.steers"),
            (0x26, "launcher.info.keys.no.steers"),
            (b'Q', "launcher.info.keys.no.steers"),
            (0x5B, "launcher.info.keys.no.unknown"),
            (0x2D, "launcher.info.keys.no.vise"),
        ] {
            key(no);
            assert_eq!(line(), (t(why).to_owned(), true), "{no:#x}");
            assert!(waits().is_some(), "{no:#x}");
        }
        mouse();
        assert_eq!(line().0, t("launcher.info.keys.no.mouse"));
        assert_eq!(file(), "; mine\r\njump = B\r\n");
        // Escape, and a second click on the cap, leave everything as it is.
        key(0x1B);
        assert_eq!((waits(), line().1), (None, false));
        begin(Who::Key(Hotkey::Specs, 0));
        begin(Who::Key(Hotkey::Specs, 0));
        key(b'K');
        assert_eq!((waits(), file().as_str()), (None, "; mine\r\njump = B\r\n"));
        // Taken.
        begin(Who::Key(Hotkey::Specs, 0));
        key(b'K');
        assert_eq!((waits(), line()), (None, (t("launcher.info.keys.game").to_owned(), false)));
        assert_eq!(file(), "; mine\r\njump = B\r\nhotkey_specs = K\r\n");
        assert_eq!(now(1).found.shown(Hotkey::Specs), [b'K']);
        at(None);
    }

    /// F7 to the PC's specs: first person has none, and the line says so. Its reset gives it back.
    #[test]
    fn a_key_moves_over_and_a_reset_gives_it_back() {
        let (_dir, file) = folder("");
        now(0);
        begin(Who::Key(Hotkey::Specs, 0));
        key(0x76);
        let (said, bad) = line();
        assert!(!bad && said.contains("F7") && said.contains(t("launcher.info.key.first_person")), "{said}");
        let keys = now(1);
        assert_eq!((keys.found.shown(Hotkey::Specs), keys.found.shown(Hotkey::FirstPerson)), (vec![0x76], vec![]));
        assert!(keys.changed() && keys.found.changed(Hotkey::FirstPerson));
        reset(Who::Key(Hotkey::FirstPerson, 0), &[Hotkey::FirstPerson]);
        let keys = now(2);
        assert_eq!((keys.found.shown(Hotkey::Specs), keys.found.shown(Hotkey::FirstPerson)), (vec![0x74], vec![0x76]));
        assert!(!keys.changed(), "{:?}", file());
        // The menu's two are two caps, and its last key stays.
        begin(Who::Key(Hotkey::Menu, 0));
        key(0x24);
        assert_eq!(now(3).found.shown(Hotkey::Menu), [0x24, 0x79]);
        begin(Who::Key(Hotkey::Menu, 0));
        key(0x79);
        assert_eq!(now(4).found.shown(Hotkey::Menu), [0x79]);
        begin(Who::Key(Hotkey::Specs, 0));
        key(0x79);
        assert_eq!(line(), (t("launcher.info.keys.no.last").to_owned(), true));
        key(0x1B);
        reset_all();
        assert!(!now(5).changed());
        assert_eq!(file(), "");
        at(None);
    }

    #[test]
    fn buttons_are_held_together_and_let_go() {
        let (_dir, file) = folder("");
        now(0);
        begin(Who::Pad(PadAction::FirstPerson, 0));
        assert_eq!(waiting_cap(), t("launcher.info.keys.hold"));
        // The A that began it is still down.
        assert!(!pad(Some(pad::A)));
        assert!(!pad(Some(0)));
        // One alone is none; the wait goes on.
        assert!(pad(Some(pad::X)));
        assert_eq!(waiting_cap(), "X");
        assert!(pad(Some(0)));
        assert_eq!((line(), waits().is_some()), ((t("launcher.info.keys.no.few").to_owned(), true), true));
        for four in [pad::X, pad::X | pad::Y | pad::LB | pad::RB, 0] {
            pad(Some(four));
        }
        assert_eq!(line().0, t("launcher.info.keys.no.many"));
        // VISE's own, and one that is in it.
        for chord in [pad::RB | pad::LEFT, pad::RB | pad::LEFT | pad::X, pad::LB | pad::RIGHT] {
            pad(Some(chord));
            pad(Some(0));
            assert_eq!(line().0, t("launcher.info.keys.no.vise"));
        }
        // One after the other, let go one after the other.
        for held in [pad::LB, pad::LB | pad::X, pad::X, 0] {
            pad(Some(held));
        }
        assert_eq!((waits(), line().0.as_str()), (None, t("launcher.info.keys.late")));
        assert_eq!(file(), "pad_first_person = LB+X\r\n");
        // B alone steps back; from a key's wait too.
        for who in [Who::Pad(PadAction::Menu, 1), Who::Key(Hotkey::Specs, 0)] {
            begin(who);
            for held in [0, pad::B, 0] {
                pad(Some(held));
            }
            assert_eq!(waits(), None);
        }
        // No controller.
        begin(Who::Pad(PadAction::Menu, 0));
        assert!(pad(None));
        assert_eq!((waits(), line()), (None, (t("launcher.info.keys.no.pad").to_owned(), true)));
        begin(Who::Key(Hotkey::Specs, 0));
        assert!(!pad(None) && waits().is_some(), "a key needs no controller");
        cancel();
        // First person's to the menu: the other has none.
        begin(Who::Pad(PadAction::Menu, 0));
        for held in [0, pad::LB | pad::X, 0] {
            pad(Some(held));
        }
        let keys = now(1);
        assert_eq!(keys.pads.shown(PadAction::FirstPerson), []);
        assert_eq!(keys.pads.shown(PadAction::Menu)[0], pad::LB | pad::X);
        assert!(line().0.contains(t("launcher.info.key.first_person")), "{}", line().0);
        reset(Who::Pad(PadAction::Menu, 0), &[]);
        reset(Who::Pad(PadAction::FirstPerson, 0), &[]);
        assert!(!now(2).changed(), "{}", file());
        at(None);
    }

    /// VISE's key and buttons go into its own file; a key it takes is the engine's no more.
    #[test]
    fn vises_menu_has_its_own_file_and_rules() {
        let (dir, file) = folder("");
        let vise = |at| now(at).vise.unwrap();
        now(0);
        begin(Who::ViseKey);
        for no in [0x73, 0x08] {
            key(no);
            assert_eq!(line(), (t("launcher.info.keys.no.vise_key").to_owned(), true));
        }
        key(0x76);
        assert_eq!((waits(), vise(1)), (None, Vise { key: 0x76, ..Vise::default() }));
        assert_eq!(file(), "hotkey_first_person = none\r\n");
        reset(Who::Key(Hotkey::FirstPerson, 0), &[Hotkey::FirstPerson]);
        assert_eq!(line(), (t("launcher.info.keys.no.vise").to_owned(), true));
        begin(Who::VisePad);
        for held in [0, pad::LB | pad::X, 0] {
            pad(Some(held));
        }
        assert!(line().1 && line().0.contains("RB + A"), "{:?}", line());
        for held in [pad::RB, pad::RB | pad::A, 0] {
            pad(Some(held));
        }
        assert_eq!((waits(), vise(2)), (None, Vise { key: 0x76, combo: 1, pad: true }));
        reset_all();
        assert!(!now(3).changed());
        let settings = dir.path().join("VISE/plugins/vise-menu-settings.json");
        let text = std::fs::read_to_string(&settings).unwrap();
        assert!(text.contains("\"toggle_vk\":45") && text.contains("\"gamepad_combo\":0"), "{text}");
        // The controller turned off in VISE's own settings is a change, and the same buttons again,
        // or its reset, turn it on.
        for (at, again) in [(2_000, true), (4_000, false)] {
            std::fs::write(&settings, text.replace("true", "false")).unwrap();
            assert!(!vise(at).pad && now(at).changed());
            if again {
                begin(Who::VisePad);
                for held in [0, pad::RB | pad::LEFT, 0] {
                    pad(Some(held));
                }
            } else {
                reset(Who::VisePad, &[]);
            }
            assert_eq!((waits(), line().1, std::fs::read_to_string(&settings).unwrap()), (None, false, text.clone()));
        }
        // Not installed: nothing to change.
        std::fs::remove_file(dir.path().join("VISE/vise_core.dll")).unwrap();
        assert_eq!(now(5_000).vise, None);
        at(None);
    }

    /// A change is worked out from what the files hold when it is made, and where one of them can
    /// not be read or written nothing changes in either.
    #[test]
    fn a_change_is_made_whole_or_not_at_all() {
        let (dir, file) = folder("");
        let [controls, vises] = ["cmac/controls.ini", "VISE/plugins/vise-menu-settings.json"].map(|name| dir.path().join(name));
        now(0);
        // The menu in the game set K meanwhile: it moves over, and both lines say so.
        begin(Who::Key(Hotkey::Specs, 0));
        std::fs::write(&controls, "hotkey_mark = K\n").unwrap();
        key(b'K');
        assert!(line().0.contains(t("launcher.info.key.mark")), "{}", line().0);
        assert_eq!((now(1).found.shown(Hotkey::Specs), now(1).found.shown(Hotkey::Mark)), (vec![b'K'], vec![]));
        let before = file();
        // Held by another program: the page keeps what it shows.
        {
            use std::os::windows::fs::OpenOptionsExt;
            let _held = std::fs::File::options().read(true).share_mode(0).open(&controls).unwrap();
            assert_eq!(now(5_000).found.shown(Hotkey::Specs), [b'K']);
            begin(Who::Key(Hotkey::Specs, 0));
            key(b'L');
            assert!(line().1 && waits().is_some(), "{}", line().0);
            cancel();
        }
        assert_eq!(file(), before);
        // VISE takes K: its file can not be written, then the engine's.
        let lock = |path: &std::path::Path, on| {
            let mut may = std::fs::metadata(path).unwrap().permissions();
            may.set_readonly(on);
            std::fs::set_permissions(path, may).unwrap();
        };
        std::fs::write(&vises, "{\"ui\":{\"toggle_vk\":45}}").unwrap();
        for path in [&vises, &controls] {
            lock(path, true);
            begin(Who::ViseKey);
            key(b'K');
            lock(path, false);
            assert!(line().1, "{}", path.display());
            cancel();
            assert_eq!((file(), now(6_000).vise), (before.clone(), Some(Vise::default())), "{}", path.display());
        }
        at(None);
    }

    /// All as it always was while the game runs: ours are, but for a key VISE's menu has now, and
    /// the line says that VISE's wait.
    #[test]
    fn a_reset_of_all_leaves_vises_while_the_game_runs() {
        let (_dir, _) = folder("hotkey_specs = K\nhotkey_first_person = L\npad_first_person = LB+X\n");
        now(0);
        begin(Who::ViseKey);
        key(0x76);
        STATE.with_borrow_mut(|s| (s.playing, s.watched) = (true, true));
        reset_all();
        assert_eq!(line(), (t("launcher.info.keys.no.running").to_owned(), true));
        let keys = now(1);
        assert_eq!(keys.vise, Some(Vise { key: 0x76, ..Vise::default() }));
        assert_eq!((keys.found.shown(Hotkey::Specs), keys.found.shown(Hotkey::FirstPerson)), (vec![0x74], vec![b'L']));
        assert!(!keys.pads.changed(PadAction::FirstPerson));
        // (Closed.)
        STATE.with_borrow_mut(|s| s.playing = false);
        reset_all();
        assert!(!now(2).changed() && !line().1);
        at(None);
    }

    /// While the game runs: what it has read it reads again, unless that is off; a file made
    /// meanwhile it does not know; VISE's are not touched.
    #[test]
    fn a_running_game_is_told_or_the_page_says_so() {
        let (dir, _) = folder("");
        now(0);
        let playing = |watched| {
            STATE.with_borrow_mut(|s| (s.playing, s.watched) = (true, watched));
            begin(Who::Key(Hotkey::Specs, 0));
        };
        playing(true);
        key(0x23);
        assert_eq!(line().0, t("launcher.info.keys.game"));
        playing(false);
        key(0x24);
        assert!(line().0.ends_with(t("launcher.info.keys.next")));
        // (An engine of a folder of its own, told nothing of a file that is not there.)
        std::fs::remove_file(dir.path().join("cmac/controls.ini")).unwrap();
        at(Some(Place { home: dir.path().to_owned(), engine: Some(dir.path().join("tree/release")), ..Place::default() }));
        now(0);
        for vk in [0x23, 0x24] {
            playing(true);
            key(vk);
            assert!(line().0.ends_with(t("launcher.info.keys.next")), "made while it runs");
        }
        begin(Who::ViseKey);
        assert_eq!((waits(), line()), (None, (t("launcher.info.keys.no.running").to_owned(), true)));
        at(None);
    }
}
