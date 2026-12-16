//! The Tester page (`docs/TESTER.md`). So far the timing core (phase 1): one
//! host clock, audio output with a song clock, timestamped pad reports, and
//! `--timing-test`, which measures both.
//!
//! Parts are adapted from DeadSync (GPL-3.0), commit `bacdc3e37`; each file
//! says which.

pub mod audio;
pub mod clock;
pub mod input;
pub mod timing_test;
