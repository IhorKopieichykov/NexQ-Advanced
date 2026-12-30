//! NVIDIA's Parakeet models and what is trained from them. They take a whole piece
//! of audio at a time; `buffered` runs them in a meeting, `clips` over a recording.
//!
//! - [`tdt`]: Parakeet TDT 0.6B v3, Orukeet, Parakeet Ultra and TranscribePsy2;
//! - [`ctc`]: Parakeet CTC 110M;
//! - [`one_copy`]: how those for the video card are shared, and what happens when it fails.

pub mod ctc;
mod decoder;
pub mod features;
pub mod one_copy;
pub mod tdt;

use std::collections::HashMap;
use std::path::Path;

use super::buffered::{BufferedModel, Word};
use super::downloads::model_discovery::{discover, DiscoveredModel};
use one_copy::OnMoved;

/// The model in `model_dir`, whichever it is. `moved` is told when a model for the video card has to
/// run on the processor instead.
pub fn load(model_dir: &Path, threads: usize, moved: OnMoved) -> Result<Box<dyn BufferedModel>, String> {
    load_files(&discover(model_dir)?, threads, moved)
}

/// The model of these files.
pub fn load_files(files: &DiscoveredModel, threads: usize, moved: OnMoved) -> Result<Box<dyn BufferedModel>, String> {
    Ok(match files {
        DiscoveredModel::Transducer(files) => Box::new(tdt::Tdt::load(files, threads)?),
        DiscoveredModel::Joint(files) => Box::new(one_copy::open(files, threads, moved)?),
        DiscoveredModel::Ctc(files) => Box::new(ctc::Ctc::load(files, threads)?),
    })
}

/// Puts tokens together into words. An encoder frame is `subsampling` feature frames;
/// `shift` samples of quiet were in front of the audio, which is `length` long.
pub(super) fn words(tokens: &[(i64, usize)], vocab: &HashMap<i64, String>, subsampling: usize, shift: usize, length: usize) -> Vec<Word> {
    let mut words: Vec<Word> = Vec::new();
    for (id, frame) in tokens {
        let Some(piece) = vocab.get(id).filter(|piece| !piece.starts_with('<')) else { continue };
        let at = |frame: usize| (frame * subsampling * 160).saturating_sub(shift).min(length);
        for (i, part) in piece.split('▁').enumerate() {
            if i > 0 || words.is_empty() {
                words.push(Word { text: String::new(), start: at(*frame), end: at(*frame + 1) });
            }
            let Some(word) = words.last_mut() else { continue };
            word.text.push_str(part);
            // A mark may be written much later than the word it belongs to.
            if part.contains(char::is_alphanumeric) {
                word.end = at(*frame + 1);
            }
        }
    }
    words.retain(|word| !word.text.is_empty());
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_become_words_with_their_times() {
        let vocab: HashMap<i64, String> =
            ["<blk>", "▁At", "▁Soft", "Blues", ".", "▁", "5"].iter().enumerate().map(|(i, piece)| (i as i64, piece.to_string())).collect();
        let tokens = [(1, 2), (2, 4), (3, 6), (4, 20), (5, 22), (6, 23)];
        const FRAME: usize = 8 * 160;
        let words = words(&tokens, &vocab, 8, FRAME, 100 * FRAME);
        let seen: Vec<_> = words.iter().map(|word| (word.text.as_str(), word.start / FRAME, word.end / FRAME)).collect();
        assert_eq!(seen, [("At", 1, 2), ("SoftBlues.", 3, 6), ("5", 21, 23)]);
        let ids: Vec<i64> = tokens.iter().map(|(id, _)| *id).collect();
        assert_eq!(crate::stt::local::buffered::text(&words), crate::stt::local::runtime::onnx::decode_tokens(&ids, &vocab));
    }
}
