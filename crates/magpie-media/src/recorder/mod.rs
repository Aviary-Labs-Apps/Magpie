//! Recorder configuration, state, timestamp rebasing, Annex-B parameter
//! set parsing, and the zero-reencode MP4/MKV muxer.

pub mod annexb;
pub mod muxer;
pub mod rebaser;

pub use annexb::*;
pub use muxer::*;
pub use rebaser::*;
