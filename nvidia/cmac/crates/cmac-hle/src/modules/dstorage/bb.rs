//! The learning library's black-box events (the learning plan's System A, 2026-12-23):
//! 898 `library_minute`, 899 `area_learned`, 900 `prefetch_minute`, 901 `library_upkeep`,
//! 902 `prefetch_more`, 904 `library_detiled_off`, 905 `learning_reset` and
//! 906 `prefetch_state`, packed with the pure structs of
//! `mudskipper_blackbox::payload::learning`.
//!
//! A skeleton made by the black-box registry lane (wave 0) so the library lanes own this file.
//! Counts only: no position, cell id, store key or file name ever enters an event or a note
//! (session files may leave the PC with zip-logs).
