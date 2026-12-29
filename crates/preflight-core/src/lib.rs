//! analysers measure the film independently of the destination.
//! rules turn those measurements into findings using the preset.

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
pub mod sheet;
pub mod tools;
pub mod types;
pub mod vocab;

pub use error::Error;

pub type Result<T> = std::result::Result<T, Error>;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
