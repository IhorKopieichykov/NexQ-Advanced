//! The live meeting pipeline: from each side's audio to what the app does with
//! the words. `stt` only recognises speech and knows nothing about this module.

pub mod meeting;
pub mod questions;
pub mod side;
pub mod trace;
