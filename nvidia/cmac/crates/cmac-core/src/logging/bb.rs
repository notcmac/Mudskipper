//! The black box's catch-all (2026-12-18, Mudskipper's `mudskipper-core`; in the CMAC
//! Engine since 2026-12-22, unchanged): every WARN and ERROR line, and
//! every line of the targets named in `MUD_BB_LOG_TARGETS` (comma-separated
//! target prefixes, `*` for all; empty by default), also goes to the black
//! box as a `LogEvent` (level, the target, a stable hash of the line's call
//! site as its shape, the message and fields as the note).
//!
//! Its cost while the black box is not running: a load of one pointer per
//! line the filter lets through (`mudskipper_blackbox::running`), nothing
//! formatted. While it runs: the line formatted once more and a short lock
//! (`event_note`), for the lines it takes only.

use std::cell::Cell;
use std::fmt::Write as _;

use tracing::field::{Field, Visit};
use tracing::{Event, Level, Subscriber};
use tracing_subscriber::layer::{Context, Layer};

/// Where a taken line goes: (level 1 error … 5 trace, target, shape, message).
type Sink = Box<dyn Fn(u8, &str, u64, &str) + Send + Sync>;

/// The layer ([`layer`]).
pub struct BlackBoxLayer {
    /// Target prefixes whose lines of any level are taken.
    targets: Vec<String>,
    /// Whether to look at lines at all (the black box running).
    active: fn() -> bool,
    sink: Sink,
}

/// The layer for [`super::init`]: to the running black box.
pub fn layer() -> BlackBoxLayer {
    BlackBoxLayer::new(
        parse_targets(std::env::var("MUD_BB_LOG_TARGETS").ok().as_deref()),
        mudskipper_blackbox::running,
        Box::new(|level, target, shape, message| {
            mudskipper_blackbox::log_event(level, target, shape, message);
        }),
    )
}

/// `MUD_BB_LOG_TARGETS`'s prefixes. Pure.
pub fn parse_targets(value: Option<&str>) -> Vec<String> {
    value
        .unwrap_or("")
        .split(',')
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_owned)
        .collect()
}

/// The black box's level code: 1 error, 2 warn, 3 info, 4 debug, 5 trace.
pub fn level_code(level: &Level) -> u8 {
    match *level {
        Level::ERROR => 1,
        Level::WARN => 2,
        Level::INFO => 3,
        Level::DEBUG => 4,
        Level::TRACE => 5,
    }
}

/// A line's shape: a stable hash of its call site (target, file, line, or
/// its name where those are not known): the same for every line one
/// `tracing` macro makes, whatever its values.
pub fn shape_of(meta: &tracing::Metadata<'_>) -> u64 {
    let line = meta.line().unwrap_or(0).to_le_bytes();
    match meta.file() {
        Some(file) => mudskipper_blackbox::payload::fnv64(&[meta.target().as_bytes(), file.as_bytes(), &line]),
        None => mudskipper_blackbox::payload::fnv64(&[meta.target().as_bytes(), meta.name().as_bytes()]),
    }
}

thread_local! {
    /// Set while a line is handed on: a line logged meanwhile is not.
    static INSIDE: Cell<bool> = const { Cell::new(false) };
}

impl BlackBoxLayer {
    pub fn new(targets: Vec<String>, active: fn() -> bool, sink: Sink) -> BlackBoxLayer {
        BlackBoxLayer { targets, active, sink }
    }

    /// Whether a line of `level` and `target` is taken.
    pub fn takes(&self, level: &Level, target: &str) -> bool {
        matches!(*level, Level::ERROR | Level::WARN) || self.targets.iter().any(|t| t == "*" || target.starts_with(t.as_str()))
    }
}

/// The message first, then the other fields as ` key=value`.
#[derive(Default)]
struct Text {
    message: String,
    fields: String,
}

impl Visit for Text {
    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "message" {
            self.message.push_str(value);
        } else {
            let _ = write!(self.fields, " {}={}", field.name(), value);
        }
    }

    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            let _ = write!(self.message, "{value:?}");
        } else {
            let _ = write!(self.fields, " {}={:?}", field.name(), value);
        }
    }
}

impl<S: Subscriber> Layer<S> for BlackBoxLayer {
    fn on_event(&self, event: &Event<'_>, _ctx: Context<'_, S>) {
        if !(self.active)() {
            return;
        }
        let meta = event.metadata();
        if !self.takes(meta.level(), meta.target()) || INSIDE.with(Cell::get) {
            return;
        }
        INSIDE.with(|i| i.set(true));
        let mut text = Text::default();
        event.record(&mut text);
        text.message.push_str(&text.fields);
        (self.sink)(level_code(meta.level()), meta.target(), shape_of(meta), &text.message);
        INSIDE.with(|i| i.set(false));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mudskipper_blackbox::{EventKind, Recorder, StrId};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use tracing_subscriber::layer::SubscriberExt;

    static ON: AtomicBool = AtomicBool::new(true);

    fn on() -> bool {
        ON.load(Ordering::Relaxed)
    }

    /// Warnings, errors and the chosen targets' lines reach a test recorder
    /// as LogEvents with their target, shape and message; other lines, and
    /// all while the black box is off, do not.
    #[test]
    fn warnings_and_chosen_targets_reach_the_recorder() {
        let rec = Arc::new(Recorder::new(4 << 20));
        let to = rec.clone();
        let layer = BlackBoxLayer::new(
            parse_targets(Some(" mud_chosen , ")),
            on,
            Box::new(move |level, target, shape, message| {
                let t = to.intern(target);
                to.event_raw(EventKind::LogEvent as u16, 0, t, [u64::from(level), shape, 0, 0], Some(message));
            }),
        );
        let subscriber = tracing_subscriber::registry().with(layer);
        tracing::subscriber::with_default(subscriber, || {
            for i in 0..2 {
                tracing::warn!(target: "mud_test", slot = 7, "a warning {i}");
            }
            tracing::error!(target: "mud_test", "an error");
            tracing::info!(target: "mud_test", "not taken");
            tracing::info!(target: "mud_chosen::inner", "taken: a chosen target");
            ON.store(false, Ordering::Relaxed);
            tracing::error!(target: "mud_test", "not taken: off");
            ON.store(true, Ordering::Relaxed);
        });
        let snap = rec.snapshot();
        let events: Vec<_> = snap.events_between(0, u64::MAX).copied().collect();
        assert_eq!(events.len(), 4);
        assert!(events.iter().all(|e| e.kind == EventKind::LogEvent as u16));
        assert_eq!(events.iter().map(|e| e.p[0]).collect::<Vec<_>>(), [2, 2, 1, 3]);
        assert_eq!(snap.note(events[0].id), Some("a warning 0 slot=7"));
        assert_eq!(snap.note(events[3].id), Some("taken: a chosen target"));
        assert_eq!(snap.string(StrId(events[0].text)), Some("mud_test"));
        assert_eq!(events[0].p[1], events[1].p[1], "one call site, one shape");
        assert_ne!(events[0].p[1], events[2].p[1]);
        assert_ne!(events[0].p[1], 0);
    }

    #[test]
    fn targets_and_levels() {
        assert!(parse_targets(None).is_empty());
        assert_eq!(parse_targets(Some("a, b::c,,")), ["a", "b::c"]);
        let all = BlackBoxLayer::new(vec!["*".into()], on, Box::new(|_, _, _, _| {}));
        assert!(all.takes(&Level::TRACE, "anything"));
        let none = BlackBoxLayer::new(Vec::new(), on, Box::new(|_, _, _, _| {}));
        assert!(none.takes(&Level::WARN, "x") && none.takes(&Level::ERROR, "x") && !none.takes(&Level::INFO, "x"));
        assert_eq!([Level::ERROR, Level::WARN, Level::INFO, Level::DEBUG, Level::TRACE].map(|l| level_code(&l)), [1, 2, 3, 4, 5]);
    }
}
