//! preflight-core: checks a finished film export against a festival or
//! distributor spec. ffmpeg/ffprobe do the decoding, we do the measuring.
//!
//! flow: probe → (decode → audio analysers) + picture → rules → report
//!
//! analysers only measure and never decide what is acceptable; thresholds
//! that are physics (what counts as a clipped sample) live in the analysers,
//! thresholds that are spec (loudness target) live in presets, and rules.rs
//! is the one place that turns measurements into findings.

pub mod accel;
pub mod audio;
pub mod decode;
pub mod error;
pub mod estimate;
mod eta;
pub mod fix;
pub mod framing;
pub mod guides;
pub mod layout;
pub mod levels;
pub mod motion;
pub mod picture;
pub mod pipeline;
pub mod preset;
pub mod preview;
pub mod probe;
pub mod read;
pub mod report;
pub mod rules;
pub mod runs;
pub mod tools;
pub mod types;

pub use error::Error;

pub type Result<T> = std::result::Result<T, Error>;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
