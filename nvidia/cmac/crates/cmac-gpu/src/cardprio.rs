//! 2026-12-30. The class Windows schedules this process's work on the card by (`CMAC_CARD_PRIORITY`), and
//! whether the game's window is in front.
//!
//! With a browser, a chat program and two screens on, other programs took 8 to 9 % of the card, and the
//! frame rate fell by more than that. `process` asks Windows for the class "high" for all of this process's
//! queues (`above`: "above normal"), once, when the device is made. The class is the process's: the title's
//! queues, the present's, Streamline's and frame generation's keep their order among each other. "Realtime"
//! is never asked for, it can hold up the desktop itself. A refusal is a line in the log and nothing else.
//!
//! What others get is what the game leaves. So the class goes back once another window has been in front for
//! longer than [`BEHIND`], and comes again with the game's window. `process,always` leaves that out, for
//! measuring with the screens off, where no window may be in front at all.
//!
//! Whether the window is in front is said with the switch and without it, at every change and every
//! [`SAY`]: Windows itself favours the work of the window in front, so a measurement has to know.

use std::ffi::c_void;
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

const SWITCH: &str = "CMAC_CARD_PRIORITY";

// `D3DKMT_SCHEDULINGPRIORITYCLASS`.
const NORMAL: i32 = 2;
const ABOVE_NORMAL: i32 = 3;
const HIGH: i32 = 4;

/// Behind another window for longer than this, the class goes back.
const BEHIND: Duration = Duration::from_secs(1);
/// How often the window is looked at, and how often that is said without a change.
const LOOK: Duration = Duration::from_millis(250);
const SAY: Duration = Duration::from_secs(30);

fn named(class: Option<i32>) -> String {
    let Some(class) = class else { return "not known".to_owned() };
    let name = ["idle", "below normal", "normal", "above normal", "high", "realtime"];
    format!("{class} ({})", usize::try_from(class).ok().and_then(|i| name.get(i)).unwrap_or(&"no known class"))
}

/// What the switch asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Asked {
    class: i32,
    /// Also while another window is in front.
    always: bool,
}

/// `None`: the class stays as it is. `Err`: so it does, for a value that says nothing.
fn asked_by(value: Option<&str>) -> Result<Option<Asked>, ()> {
    let value = value.unwrap_or_default().to_ascii_lowercase();
    let (class, always) = match value.split_once(',') {
        Some((class, word)) if word.trim() == "always" => (class, true),
        Some(_) => return Err(()),
        None => (value.as_str(), false),
    };
    match class.trim() {
        "process" => Ok(Some(Asked { class: HIGH, always })),
        "above" => Ok(Some(Asked { class: ABOVE_NORMAL, always })),
        "" | "0" | "off" | "false" | "no" if !always => Ok(None),
        _ => Err(()),
    }
}

/// `D3DKMTSetProcessSchedulingPriorityClass`.
type SetClass = unsafe extern "system" fn(*mut c_void, i32) -> i32;
/// `D3DKMTGetProcessSchedulingPriorityClass`.
type GetClass = unsafe extern "system" fn(*mut c_void, *mut i32) -> i32;

/// The two calls of `gdi32.dll`, looked up on first use so that they are never a static import.
struct Calls {
    set: SetClass,
    get: GetClass,
}

fn calls() -> Option<&'static Calls> {
    static CALLS: OnceLock<Option<Calls>> = OnceLock::new();
    CALLS
        .get_or_init(|| {
            use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
            type Procedure = unsafe extern "system" fn() -> isize;
            let name = windows::core::w!("gdi32.dll");
            // SAFETY: NUL-terminated names; the library stays loaded for the process's life, and both
            // procedures have the signatures above.
            unsafe {
                let module = LoadLibraryW(name.as_ptr());
                if module.is_null() {
                    return None;
                }
                let set = GetProcAddress(module, c"D3DKMTSetProcessSchedulingPriorityClass".as_ptr().cast())?;
                let get = GetProcAddress(module, c"D3DKMTGetProcessSchedulingPriorityClass".as_ptr().cast())?;
                Some(Calls {
                    set: std::mem::transmute::<Procedure, SetClass>(set),
                    get: std::mem::transmute::<Procedure, GetClass>(get),
                })
            }
        })
        .as_ref()
}

fn this_process() -> *mut c_void {
    // SAFETY: a constant that stands for this process.
    unsafe { windows_sys::Win32::System::Threading::GetCurrentProcess() }
}

/// The class this process has now.
fn class() -> Option<i32> {
    let mut class = -1;
    // SAFETY: this process, and a local for the answer.
    let status = unsafe { (calls()?.get)(this_process(), &mut class) };
    (status >= 0).then_some(class)
}

/// Asks for `class`: Windows' answer (below 0: refused); none without the call.
fn set_class(class: i32) -> Option<i32> {
    // SAFETY: this process, and one of the classes above.
    Some(unsafe { (calls()?.set)(this_process(), class) })
}

/// The class while it is ours to give and take.
#[derive(Debug)]
struct Held {
    asked: Asked,
    /// What it was, to go back to.
    before: i32,
    raised: bool,
}

impl Held {
    fn new(asked: Asked, before: Option<i32>) -> Self {
        Self { asked, before: before.filter(|class| (0..=HIGH).contains(class)).unwrap_or(NORMAL), raised: true }
    }

    /// The class to ask for now, where it is to change; `keeps`: the window is in front, or was just now.
    fn turn(&mut self, keeps: bool) -> Option<i32> {
        let raised = keeps || self.asked.always;
        let changes = std::mem::replace(&mut self.raised, raised) != raised;
        changes.then_some(if raised { self.asked.class } else { self.before })
    }
}

/// The looks at the game's window.
#[derive(Debug)]
struct Watch {
    looked: Option<Instant>,
    /// Whether it was in front at the last look, and since when it has been so.
    front: Option<(bool, Instant)>,
    /// When the last line was, the looks since then and those that found it in front.
    said: Option<Instant>,
    looks: u32,
    fronts: u32,
}

impl Watch {
    const fn new() -> Self {
        Self { looked: None, front: None, said: None, looks: 0, fronts: 0 }
    }

    /// Whether it is time to look again.
    fn due(&mut self, now: Instant) -> bool {
        let due = self.looked.is_none_or(|at| now.duration_since(at) >= LOOK);
        if due {
            self.looked = Some(now);
        }
        due
    }

    /// It is in front at `now`, or not: whether that is new.
    fn look(&mut self, front: bool, now: Instant) -> bool {
        self.looks += 1;
        self.fronts += u32::from(front);
        let changed = self.front.is_none_or(|(was, _)| was != front);
        if changed {
            self.front = Some((front, now));
        }
        changed
    }

    /// Whether the class is kept: in front, or behind for no longer than [`BEHIND`].
    fn keeps(&self, now: Instant) -> bool {
        self.front.is_none_or(|(front, since)| front || now.duration_since(since) <= BEHIND)
    }

    /// Every [`SAY`]: the seconds since the last line, and in how many hundredths of them it was in front.
    fn line(&mut self, now: Instant) -> Option<(f64, u32)> {
        let since = now.duration_since(*self.said.get_or_insert(now));
        if since < SAY {
            return None;
        }
        self.said = Some(now);
        let [looks, fronts] = [&mut self.looks, &mut self.fronts].map(std::mem::take);
        Some((since.as_secs_f64(), fronts * 100 / looks.max(1)))
    }
}

static STATE: Mutex<(Watch, Option<Held>)> = Mutex::new((Watch::new(), None));

/// The host device was made: the class is asked for, where the switch says so.
pub(crate) fn device_made() {
    let value = std::env::var(SWITCH).ok();
    let asked = match asked_by(value.as_deref()) {
        Ok(Some(asked)) => asked,
        Ok(None) => return,
        Err(()) => {
            tracing::warn!("{SWITCH}: {value:?} is none of process, above, process,always and above,always; ignored");
            return;
        }
    };
    let before = class();
    let status = set_class(asked.class);
    tracing::info!(
        always = asked.always,
        "card priority ({SWITCH}): class {} asked for this process's work on the card, it was {}: {}, now {}",
        named(Some(asked.class)),
        named(before),
        said(status),
        named(class()),
    );
    if status.is_some_and(|status| status >= 0) {
        STATE.lock().unwrap_or_else(PoisonError::into_inner).1 = Some(Held::new(asked, before));
    }
}

fn said(status: Option<i32>) -> String {
    match status {
        None => "gdi32.dll has no such call".to_owned(),
        Some(status) if status < 0 => format!("refused, status {status:#010x}"),
        Some(status) => format!("status {status:#010x}"),
    }
}

/// Whose window is in front.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Front {
    Ours,
    Another,
    /// None, as with the screen locked.
    Nobody,
}

fn in_front() -> Front {
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    let mut pid = 0;
    // SAFETY: plain queries, into a local.
    unsafe {
        let window = GetForegroundWindow();
        if window.is_invalid() || GetWindowThreadProcessId(window, Some(&mut pid)) == 0 {
            return Front::Nobody;
        }
    }
    if pid == std::process::id() { Front::Ours } else { Front::Another }
}

/// A frame of the title's was presented at `now`.
pub(crate) fn presented(now: Instant) {
    let mut state = STATE.lock().unwrap_or_else(PoisonError::into_inner);
    let (watch, held) = &mut *state;
    if !watch.due(now) {
        return;
    }
    let front = in_front();
    let stands = match front {
        Front::Ours => "in front",
        Front::Another => "not in front, another program's is",
        Front::Nobody => "not in front, and no other is",
    };
    if watch.look(front == Front::Ours, now) {
        tracing::info!("the game's window: {stands}");
    }
    if let Some((seconds, hundredths)) = watch.line(now) {
        tracing::info!("the game's window: {stands} now, and was in front for {hundredths} % of the last {seconds:.0} s");
    }
    let Some(asked) = held.as_mut().and_then(|held| held.turn(watch.keeps(now))) else { return };
    let status = set_class(asked);
    tracing::info!(
        "card priority ({SWITCH}): class {} asked for, the game's window is {stands}: {}, now {}",
        named(Some(asked)),
        said(status),
        named(class()),
    );
    if status.is_none_or(|status| status < 0) {
        *held = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switch_asks_for_high_or_above_and_never_for_realtime() {
        for off in [None, Some(""), Some("0"), Some("OFF"), Some(" no ")] {
            assert_eq!(asked_by(off), Ok(None), "{off:?}");
        }
        assert_eq!(asked_by(Some("process")), Ok(Some(Asked { class: HIGH, always: false })));
        for always in ["process,always", "Process, Always "] {
            assert_eq!(asked_by(Some(always)), Ok(Some(Asked { class: HIGH, always: true })), "{always:?}");
        }
        assert_eq!(asked_by(Some("above")), Ok(Some(Asked { class: ABOVE_NORMAL, always: false })));
        assert_eq!(asked_by(Some("above,always")), Ok(Some(Asked { class: ABOVE_NORMAL, always: true })));
        for refused in ["1", "5", "realtime", "queues", "both", "always", "0,always", "process,", "process,never"] {
            assert_eq!(asked_by(Some(refused)), Err(()), "{refused:?}");
        }
    }

    /// Looks at the window every [`LOOK`] from `from` ms to `to` ms: the classes asked for, and when.
    fn looks(watch: &mut Watch, held: &mut Held, start: Instant, front: bool, from: u64, to: u64) -> Vec<(u64, i32)> {
        (from..to)
            .step_by(10)
            .filter_map(|ms| {
                let now = start + Duration::from_millis(ms);
                if !watch.due(now) {
                    return None;
                }
                watch.look(front, now);
                held.turn(watch.keeps(now)).map(|class| (ms, class))
            })
            .collect()
    }

    #[test]
    fn behind_for_more_than_a_second_the_class_goes_back_and_comes_again() {
        let start = Instant::now();
        let (mut watch, mut held) = (Watch::new(), Held::new(Asked { class: HIGH, always: false }, Some(NORMAL)));
        assert!(watch.keeps(start), "asked for before there is a window");
        assert_eq!(looks(&mut watch, &mut held, start, true, 0, 5_000), []);
        assert_eq!(looks(&mut watch, &mut held, start, false, 5_000, 6_000), [], "a second is let pass");
        assert_eq!(looks(&mut watch, &mut held, start, true, 6_000, 8_000), []);
        assert_eq!(looks(&mut watch, &mut held, start, false, 8_000, 60_000), [(9_250, NORMAL)], "asked for once");
        assert_eq!(looks(&mut watch, &mut held, start, true, 60_000, 62_000), [(60_000, HIGH)], "back at the first look");

        held.asked.always = true;
        assert_eq!(looks(&mut watch, &mut held, start, false, 62_000, 90_000), [], "never given back");
    }

    #[test]
    fn a_game_never_in_front_gives_the_class_back_after_a_second() {
        let start = Instant::now();
        let (mut watch, mut held) = (Watch::new(), Held::new(Asked { class: HIGH, always: false }, Some(1)));
        assert_eq!(looks(&mut watch, &mut held, start, false, 0, 9_000), [(1_250, 1)]);
    }

    #[test]
    fn it_goes_back_to_what_was_and_never_to_realtime() {
        let back = |before| Held::new(Asked { class: HIGH, always: false }, before).turn(false);
        assert_eq!([Some(0), Some(3), Some(4)].map(back), [Some(0), Some(3), Some(4)]);
        assert_eq!([None, Some(5), Some(-1)].map(back), [Some(NORMAL); 3]);
    }

    #[test]
    fn a_line_every_half_minute_says_how_much_of_it_was_in_front() {
        let start = Instant::now();
        let mut watch = Watch::new();
        let mut lines = Vec::new();
        for ms in (0..90_250).step_by(250) {
            let now = start + Duration::from_millis(ms);
            assert_eq!(watch.look(ms >= 45_000, now), ms == 0 || ms == 45_000, "{ms}");
            lines.extend(watch.line(now).map(|(seconds, hundredths)| (ms, seconds, hundredths)));
        }
        assert_eq!(lines, [(30_000, 30.0, 0), (60_000, 30.0, 50), (90_000, 30.0, 100)]);
    }

    /// The real calls: what was asked for is read back, and the class it was is given back.
    #[test]
    fn windows_takes_the_class_or_leaves_it_as_it_was() {
        crate::host::alone_in_process::alone(module_path!(), "windows_takes_the_class_or_leaves_it_as_it_was", &[], || {
            let Some(before) = class() else {
                eprintln!("skipped: no such call here");
                return;
            };
            let status = set_class(HIGH).unwrap();
            eprintln!("asked for {}: {}, it was {}", named(Some(HIGH)), said(Some(status)), named(Some(before)));
            assert_eq!(class(), Some(if status >= 0 { HIGH } else { before }));
            assert!(status < 0 || set_class(before).unwrap() >= 0);
            assert_eq!(class(), Some(before));
        });
    }
}
