//! Speech models that run on this computer.
//!
//! How a model is driven and what it is are apart: `buffered` runs a side of a meeting,
//! `clips` runs a recording, and `parakeet` holds the models both of them drive.

pub mod buffered;
pub mod clips;
pub mod downloads;
pub mod parakeet;
pub mod runtime;
mod segmenter;
