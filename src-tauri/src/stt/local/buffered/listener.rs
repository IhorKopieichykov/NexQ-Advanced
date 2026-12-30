//! Follows a side's audio, whatever the recognizer is busy with: where speech
//! starts and pauses, whether a pause ends the turn, and when the turn is over.
//!
//! Every wait is counted in audio time from the last window with speech, so
//! they run side by side and never add up.

use super::smart_turn::{self, TurnEnd};
use crate::stt::time::{ms, SAMPLE_RATE};
use crate::stt::vad::{Vad, WINDOW};

/// Silence after which the detector is asked whether the turn is finished.
const ASK_AFTER: usize = ms(200);
/// Silence that closes a finished turn: speech before that continues it. Also
/// the pause that ends a turn when the detector doesn't work.
const CLOSE_AFTER: usize = ms(600);
/// Silence that ends a turn the detector takes for unfinished.
const GIVE_UP_AFTER: usize = ms(5_000);
/// Speech a turn needs; anything shorter is noise.
const MIN_SPEECH: usize = ms(200);
/// Audio kept from before the VAD noticed speech, so a word's start isn't cut.
const PREROLL: usize = ms(300);

/// What happened, in order.
#[derive(Debug, Clone, PartialEq)]
pub enum Cue {
    /// A turn starts; `audio` is the pre-roll, `start_ms` its first sample's epoch time.
    Start { audio: Vec<f32>, start_ms: u64 },
    /// The turn's next window.
    Audio { window: Vec<f32>, speech: bool },
    /// The speaker went quiet.
    Pause,
    /// What the detector made of the pause. Not sent when it doesn't work.
    Verdict { probability: f32, took_ms: u64 },
    /// The speaker went on after a pause of so many samples.
    Resume { silence: usize },
    End(&'static str),
    /// It was noise.
    Discard,
}

pub struct Listener {
    vad: Box<dyn Vad>,
    detector: Option<Box<dyn TurnEnd>>,
    /// The pre-roll, or the last seconds of the turn: what the detector hears. Kept
    /// apart from the recognizer's buffer, which gets shorter as sentences are cut off.
    recent: Vec<f32>,
    in_turn: bool,
    speech: usize,
    silence: usize,
    /// The silence that ends the turn, once the pause was judged.
    end: Option<(usize, &'static str)>,
}

impl Listener {
    pub fn new(vad: Box<dyn Vad>, detector: Option<Box<dyn TurnEnd>>) -> Self {
        Self { vad, detector, recent: Vec::new(), in_turn: false, speech: 0, silence: 0, end: None }
    }

    pub fn in_turn(&self) -> bool {
        self.in_turn
    }

    /// Takes one [`WINDOW`] of audio whose last sample was heard at `end_ms` (epoch).
    pub fn window(&mut self, window: &[f32], end_ms: u64, cue: &mut impl FnMut(Cue)) {
        let speech = self.vad.push_window(window);
        if !self.in_turn {
            if !speech {
                self.keep(window, PREROLL);
                return;
            }
            self.in_turn = true;
            (self.speech, self.silence, self.end) = (0, 0, None);
            let before = (self.recent.len() + window.len()) as u64 * 1000 / SAMPLE_RATE as u64;
            cue(Cue::Start { audio: self.recent.clone(), start_ms: end_ms.saturating_sub(before) });
        }
        self.keep(window, smart_turn::WINDOW);
        if speech {
            if self.end.take().is_some() {
                cue(Cue::Resume { silence: self.silence });
            }
            self.speech += WINDOW;
            self.silence = 0;
        } else {
            self.silence += WINDOW;
        }
        cue(Cue::Audio { window: window.to_vec(), speech });

        if self.end.is_none() && self.silence >= ASK_AFTER {
            self.end = Some(self.judge(cue));
        }
        if let Some((_, why)) = self.end.filter(|(after, _)| self.silence >= *after) {
            self.finish(why, cue);
        }
    }

    /// How long the pause may last, and why the turn ends then.
    fn judge(&mut self, cue: &mut impl FnMut(Cue)) -> (usize, &'static str) {
        if self.speech < MIN_SPEECH {
            return (CLOSE_AFTER, "a pause");
        }
        // First, so the recognizer works on the rest while the detector listens.
        cue(Cue::Pause);
        let Some(detector) = &mut self.detector else {
            return (CLOSE_AFTER, "a pause (no turn detector)");
        };
        let started = std::time::Instant::now();
        match detector.finished(&self.recent) {
            Ok(probability) => {
                cue(Cue::Verdict { probability, took_ms: started.elapsed().as_millis() as u64 });
                if probability >= smart_turn::FINISHED {
                    (CLOSE_AFTER, "the turn detector says finished")
                } else {
                    (GIVE_UP_AFTER, "unfinished, but nothing more was said")
                }
            }
            Err(error) => {
                log::warn!("Turn detector failed ({error}); turns end at pauses from now on");
                self.detector = None;
                (CLOSE_AFTER, "a pause (no turn detector)")
            }
        }
    }

    /// Ends the open turn, if there is one.
    pub fn finish(&mut self, why: &'static str, cue: &mut impl FnMut(Cue)) {
        if std::mem::take(&mut self.in_turn) {
            cue(if self.speech < MIN_SPEECH { Cue::Discard } else { Cue::End(why) });
            self.keep(&[], PREROLL);
        }
    }

    fn keep(&mut self, window: &[f32], most: usize) {
        self.recent.extend_from_slice(window);
        self.recent.drain(..self.recent.len().saturating_sub(most));
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Speech is whatever isn't zero.
    pub struct Loud;
    impl Vad for Loud {
        fn push_window(&mut self, window: &[f32]) -> bool {
            window[0] != 0.0
        }
        fn reset(&mut self) {}
        fn name(&self) -> &'static str {
            "test"
        }
    }

    pub struct Says(pub Vec<Result<f32, String>>);
    impl TurnEnd for Says {
        fn finished(&mut self, _: &[f32]) -> Result<f32, String> {
            self.0.remove(0)
        }
    }

    /// Plays (speech?, ms) stretches; gives the cues with their time in ms, without the audio.
    fn play(detector: Option<Vec<Result<f32, String>>>, stretches: &[(bool, usize)]) -> Vec<(usize, String)> {
        let mut listener = Listener::new(Box::new(Loud), detector.map(|says| Box::new(Says(says)) as Box<dyn TurnEnd>));
        let (mut out, mut at) = (Vec::new(), 0);
        for &(speech, length) in stretches {
            for _ in 0..ms(length) / WINDOW {
                at += WINDOW;
                let now = at / ms(1);
                listener.window(&[speech as u8 as f32; WINDOW], now as u64, &mut |cue| match cue {
                    Cue::Audio { .. } => {}
                    Cue::Start { audio, start_ms } => out.push((now, format!("start {start_ms} +{}", audio.len() / ms(1)))),
                    Cue::Verdict { probability, .. } => out.push((now, format!("verdict {probability}"))),
                    Cue::Resume { silence } => out.push((now, format!("resume after {}", silence / ms(1)))),
                    Cue::End(why) => out.push((now, format!("end: {why}"))),
                    other => out.push((now, format!("{other:?}"))),
                });
            }
        }
        out
    }

    fn cue(at: usize, what: &str) -> (usize, String) {
        (at, what.into())
    }

    #[test]
    fn a_finished_turn_closes_600_ms_after_the_speech() {
        assert_eq!(
            play(Some(vec![Ok(0.9)]), &[(false, 640), (true, 960), (false, 1_600)]),
            [
                cue(672, "start 340 +300"),
                cue(1824, "Pause"),
                cue(1824, "verdict 0.9"),
                cue(2208, "end: the turn detector says finished"),
            ]
        );
    }

    #[test]
    fn an_unfinished_turn_goes_on_when_the_speaker_does() {
        assert_eq!(
            play(Some(vec![Ok(0.1), Ok(0.9)]), &[(true, 960), (false, 3_200), (true, 960), (false, 640)]),
            [
                cue(32, "start 0 +0"),
                cue(1184, "Pause"),
                cue(1184, "verdict 0.1"),
                cue(4192, "resume after 3200"),
                cue(5344, "Pause"),
                cue(5344, "verdict 0.9"),
                cue(5728, "end: the turn detector says finished"),
            ]
        );
    }

    #[test]
    fn an_unfinished_turn_ends_after_five_seconds_of_silence() {
        let cues = play(Some(vec![Ok(0.1)]), &[(true, 960), (false, 6_400)]);
        assert_eq!(cues.last().unwrap(), &cue(960 + 5_024, "end: unfinished, but nothing more was said"));
    }

    #[test]
    fn without_a_working_detector_a_pause_ends_the_turn() {
        for detector in [None, Some(vec![Err("broken".into())])] {
            let cues = play(detector, &[(true, 960), (false, 960), (true, 960), (false, 960)]);
            let ends: Vec<_> = cues.iter().filter(|(_, what)| what.starts_with("end")).collect();
            assert_eq!(ends.len(), 2, "{cues:?}");
            assert_eq!(ends[0], &cue(960 + 608, "end: a pause (no turn detector)"));
        }
    }

    #[test]
    fn a_blip_is_noise_and_nobody_is_asked() {
        assert_eq!(
            play(Some(vec![]), &[(true, 96), (false, 960)]),
            [cue(32, "start 0 +0"), cue(704, "Discard")]
        );
    }
}
