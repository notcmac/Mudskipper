//! The switches of the input fixes taken from vodka 0.9.0 (2026-12-22), each read once and all
//! named in one log line when the input starts. Every one is on; `0` puts back what was before.
//! None reaches a shader or a pipeline.

use std::sync::OnceLock;

/// `name`, read once: on unless turned off.
macro_rules! switch {
    ($(#[$doc:meta])* $f:ident, $name:literal) => {
        $(#[$doc])*
        pub(super) fn $f() -> bool {
            static ON: OnceLock<bool> = OnceLock::new();
            *ON.get_or_init(|| cmac_core::switch::on_unless_off($name))
        }
    };
}

switch!(
    /// `CMAC_MOUSE_RECLAIM`: the mouse's raw input is taken back after an overlay took it
    /// (`mouse::raw_owner`); off, it is registered once and never looked at again.
    mouse_reclaim,
    "CMAC_MOUSE_RECLAIM"
);
switch!(
    /// `CMAC_WHEEL_REVERSE_DROP`: turning the wheel the other way drops the notches still waiting
    /// (`mouse::add_wheel`); off, the new notches are taken from them one by one.
    wheel_reverse_drop,
    "CMAC_WHEEL_REVERSE_DROP"
);
switch!(
    /// `CMAC_MAP_KEY_TAKEBACK`: a newly pressed key gives the open world map back to the keys after
    /// the mouse moved it (`mouse::on_new_keys`); off, the mouse's cursor stays.
    map_key_takeback,
    "CMAC_MAP_KEY_TAKEBACK"
);
switch!(
    /// `CMAC_DS_STICK_CENTRE`: a PlayStation pad's stick at rest (128) reads exactly 0
    /// (`playstation::stick_axis`); off, 1/255 on each axis.
    stick_centre,
    "CMAC_DS_STICK_CENTRE"
);
switch!(
    /// `CMAC_DS_RELEASE_RETRY`: the trigger release a DualSense did not take as its reader lets go of
    /// it is sent once more (`playstation::send_release`); off, it is sent once.
    release_retry,
    "CMAC_DS_RELEASE_RETRY"
);

/// Says once what they are set to.
pub(super) fn log() {
    tracing::info!(
        CMAC_MOUSE_RECLAIM = mouse_reclaim(),
        CMAC_WHEEL_REVERSE_DROP = wheel_reverse_drop(),
        CMAC_MAP_KEY_TAKEBACK = map_key_takeback(),
        CMAC_DS_STICK_CENTRE = stick_centre(),
        CMAC_DS_RELEASE_RETRY = release_retry(),
        "input: fixes from vodka 0.9.0 (each on unless its switch is 0)"
    );
}
