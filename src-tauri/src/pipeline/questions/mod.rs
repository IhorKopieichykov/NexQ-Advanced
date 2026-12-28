//! From the turns of a meeting to the sentences worth answering. Sees only
//! `TurnEvent`s, so it works the same whatever recognizes the speech.

mod align;
pub mod classifier;
pub mod list;
pub mod model;
pub mod queue;
pub mod sentences;
pub mod settings;
mod split;
