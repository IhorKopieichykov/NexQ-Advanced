//! Finds the stretches of audio with speech ([`speech_spans`]): a recording is transcribed
//! a stretch at a time, so a line can be dated by where it starts.

use crate::audio::recording_format::SAMPLE_RATE;
use crate::stt::vad::{Vad, WINDOW};

/// A stretch of the audio, in samples.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

impl Span {
    pub fn len(&self) -> usize {
        self.end - self.start
    }

    pub fn is_empty(&self) -> bool {
        self.end <= self.start
    }

    pub fn start_ms(&self) -> u64 {
        samples_to_ms(self.start)
    }

    pub fn end_ms(&self) -> u64 {
        samples_to_ms(self.end)
    }
}

pub fn samples_to_ms(samples: usize) -> u64 {
    samples as u64 * 1000 / SAMPLE_RATE as u64
}

/// RMS of a slice, 0 for an empty one.
fn rms(samples: &[i16]) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    (samples.iter().map(|&s| (s as f64).powi(2)).sum::<f64>() / samples.len() as f64).sqrt()
}

/// The start of the quietest 100 ms stretch in `from..to` (by RMS, in 10 ms steps).
fn quietest_point(samples: &[i16], from: usize, to: usize) -> usize {
    let window = SAMPLE_RATE as usize / 10;
    let step = SAMPLE_RATE as usize / 100;
    let mut best = (f64::MAX, to);
    let mut at = from;
    while at + window <= to {
        let level = rms(&samples[at..at + window]);
        if level < best.0 {
            best = (level, at + window / 2);
        }
        at += step;
    }
    best.1
}

/// Per-window speech decisions of the whole audio.
pub fn speech_windows(samples: &[i16], vad: &mut dyn Vad) -> Vec<bool> {
    let mut flags = Vec::with_capacity(samples.len() / WINDOW + 1);
    let mut window = [0f32; WINDOW];
    for chunk in samples.as_chunks::<WINDOW>().0 {
        for (w, &s) in window.iter_mut().zip(chunk) {
            *w = s as f32 / 32768.0;
        }
        flags.push(vad.push_window(&window));
    }
    flags
}

/// How long a pause may be inside one span, and the longest a span may be, in seconds.
const MERGE_GAP_SECS: f64 = 1.2;
const MAX_SPAN_SECS: f64 = 25.0;
/// Quiet kept on each side of speech, in seconds.
const PAD_SECS: f64 = 0.25;

/// The stretches of speech: a pause shorter than [`MERGE_GAP_SECS`] stays inside one
/// stretch, one longer than [`MAX_SPAN_SECS`] is cut at its quietest point, and each
/// is padded by [`PAD_SECS`] (never into the one before or after).
pub fn speech_spans(samples: &[i16], flags: &[bool]) -> Vec<Span> {
    let window = WINDOW;
    let gap = (MERGE_GAP_SECS * SAMPLE_RATE as f64) as usize / window;
    let pad = (PAD_SECS * SAMPLE_RATE as f64) as usize;
    let max_len = (MAX_SPAN_SECS * SAMPLE_RATE as f64) as usize;

    // Runs of speech windows, joined across short pauses.
    let mut runs: Vec<(usize, usize)> = Vec::new();
    let mut current: Option<(usize, usize)> = None; // first window, one past the last speech window
    for (i, &speech) in flags.iter().enumerate() {
        if speech {
            current = Some(match current {
                Some((first, _)) => (first, i + 1),
                None => (i, i + 1),
            });
        } else if let Some((first, last)) = current {
            if i - last >= gap {
                runs.push((first * window, last * window));
                current = None;
            }
        }
    }
    if let Some((first, last)) = current {
        runs.push((first * window, last * window));
    }

    let mut spans: Vec<Span> = Vec::new();
    for (start, end) in runs {
        let mut from = start;
        while end - from > max_len {
            let cut = quietest_point(samples, (from + max_len * 3 / 4).min(end), (from + max_len).min(end));
            spans.push(Span { start: from, end: cut });
            from = cut;
        }
        spans.push(Span { start: from, end });
    }

    // Pad, without crossing a neighbour.
    let count = spans.len();
    for k in 0..count {
        let floor = if k == 0 { 0 } else { spans[k - 1].end };
        let ceiling = if k + 1 == count { samples.len() } else { spans[k + 1].start };
        let left = spans[k].start.saturating_sub(pad).max(floor);
        let right = (spans[k].end + pad).min(ceiling);
        spans[k] = Span { start: left, end: right };
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Speech where the sample is loud, as a stand-in for a detector.
    struct Loud;
    impl Vad for Loud {
        fn push_window(&mut self, window: &[f32]) -> bool {
            window.iter().map(|s| s.abs()).fold(0.0, f32::max) > 0.05
        }
        fn reset(&mut self) {}
        fn name(&self) -> &'static str {
            "loud"
        }
    }

    fn tone(secs: f64, amplitude: f64) -> Vec<i16> {
        (0..(SAMPLE_RATE as f64 * secs) as usize).map(|n| ((n as f64 * 0.3).sin() * amplitude) as i16).collect()
    }

    fn silence(secs: f64) -> Vec<i16> {
        vec![0; (SAMPLE_RATE as f64 * secs) as usize]
    }

    #[test]
    fn speech_spans_join_short_pauses_and_split_on_long_ones() {
        let mut samples = silence(1.0);
        samples.extend(tone(2.0, 8000.0));
        samples.extend(silence(0.6)); // short: stays one span
        samples.extend(tone(2.0, 8000.0));
        samples.extend(silence(3.0)); // long: a new span
        samples.extend(tone(1.5, 8000.0));
        samples.extend(silence(1.0));
        let flags = speech_windows(&samples, &mut Loud);
        let spans = speech_spans(&samples, &flags);
        assert_eq!(spans.len(), 2, "{spans:?}");
        let secs = |n: usize| n as f64 / SAMPLE_RATE as f64;
        assert!((secs(spans[0].start) - 0.75).abs() < 0.1, "padded start {}", secs(spans[0].start));
        assert!((secs(spans[0].end) - 5.85).abs() < 0.15, "padded end {}", secs(spans[0].end));
        assert!(spans[0].end <= spans[1].start);
        assert!((secs(spans[1].start) - 8.35).abs() < 0.15);
    }

    #[test]
    fn a_long_stretch_of_speech_is_cut_into_spans_of_at_most_25_seconds() {
        let samples = tone(70.0, 8000.0);
        let flags = speech_windows(&samples, &mut Loud);
        let spans = speech_spans(&samples, &flags);
        assert!(spans.len() >= 3, "{spans:?}");
        for span in &spans {
            assert!(span.len() as f64 / SAMPLE_RATE as f64 <= MAX_SPAN_SECS + 2.0 * PAD_SECS + 0.1, "{span:?}");
        }
        let covered: usize = spans.iter().map(Span::len).sum();
        assert!(covered >= samples.len() - SAMPLE_RATE as usize / 10, "the whole of it is covered");
    }

    #[test]
    fn no_speech_gives_no_spans() {
        let samples = silence(5.0);
        let flags = speech_windows(&samples, &mut Loud);
        assert!(speech_spans(&samples, &flags).is_empty());
    }
}
