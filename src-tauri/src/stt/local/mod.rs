//! Speech models that run on this computer.
//!
//! How a model is driven and what it is are apart: `buffered` and `streaming` are the
//! ways to run a live side, and a model only has to fit one of them; `clips` runs a
//! recording.

pub mod buffered;
pub mod clips;
pub mod downloads;
pub mod parakeet;
pub mod runtime;
mod segmenter;
pub mod sherpa_offline;
pub mod streaming;
pub mod whisper_cpp;
