//! Live speech-to-text with a model that recognizes a whole piece of audio at a
//! time (Parakeet TDT, Orukeet) and has no turn detection of its own.

mod listener;
mod smart_turn;

const SAMPLE_RATE: usize = 16_000;

/// Samples in `ms` milliseconds.
const fn ms(ms: usize) -> usize {
    SAMPLE_RATE / 1000 * ms
}

/// A word as the model wrote it, marks included. Its times are samples.
#[derive(Debug, Clone, PartialEq)]
pub struct Word {
    pub text: String,
    pub start: usize,
    pub end: usize,
}

/// A model that recognizes a whole piece of audio at a time.
pub trait BufferedModel {
    /// The words in 16 kHz mono `audio`. `thorough` when the text is likely to
    /// stay and may take longer.
    fn recognize(&mut self, audio: &[f32], thorough: bool) -> Result<Vec<Word>, String>;
}
