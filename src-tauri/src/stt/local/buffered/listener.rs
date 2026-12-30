//! Follows a side's audio, whatever the recognizer is busy with: where speech
//! starts and pauses, what the turn detector makes of a pause, and how long it
//! lasts. It doesn't know the text, so where that matters it only says that the
//! turn may end; the [`Transcriber`](super::transcriber) decides.
//!
//! Every wait is counted in audio time from the last window with speech, so
//! they run side by side and never add up.

use super::smart_turn::{self, TurnEnd};
use crate::stt::time::{ms, SAMPLE_RATE};
use crate::stt::vad::{Vad, WINDOW};

/// Silence after which the detector is asked whether the turn is finished.
const ASK_AFTER: usize = ms(200);
/// Silence after which a finished turn may end: speech before that continues it.
/// Also the pause that ends a turn when the detector doesn't work.
pub const CLOSE_AFTER: usize = ms(600);
/// Silence that ends any turn, also one that seems unfinished.
const GIVE_UP_AFTER: usize = ms(4_000);
/// Speech a turn needs; anything shorter is noise.
pub const MIN_SPEECH: usize = ms(200);
/// Audio kept from before the VAD noticed speech, so a word's start isn't cut.
pub const PREROLL: usize = ms(300);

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
    /// The speaker went on after a pause of so many samples, at `at_ms` (epoch).
    Resume { silence: usize, at_ms: u64 },
    /// The detector says finished, and the pause is long enough to end the turn.
    /// Speech after this comes as a `Resume`, whether the turn was ended or not.
    MayEnd,
    /// Nothing more belongs to the turn.
    End(&'static str),
}

/// What a pause leads to once it is long enough.
#[derive(Debug, Clone, Copy)]
enum Then {
    MayEnd,
    End(&'static str),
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
    /// The silence to wait for, once the pause was judged.
    then: Option<(usize, Then)>,
    /// The turn may have ended in this pause.
    may_have_ended: bool,
}

impl Listener {
    pub fn new(vad: Box<dyn Vad>, detector: Option<Box<dyn TurnEnd>>) -> Self {
        Self { vad, detector, recent: Vec::new(), in_turn: false, speech: 0, silence: 0, then: None, may_have_ended: false }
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
            (self.speech, self.silence, self.then, self.may_have_ended) = (0, 0, None, false);
            let before = (self.recent.len() + window.len()) as u64 * 1000 / SAMPLE_RATE as u64;
            cue(Cue::Start { audio: self.recent.clone(), start_ms: end_ms.saturating_sub(before) });
        }
        self.keep(window, smart_turn::WINDOW);
        if speech {
            if self.then.take().is_some() {
                let window_ms = (WINDOW / ms(1)) as u64;
                cue(Cue::Resume { silence: self.silence, at_ms: end_ms.saturating_sub(window_ms) });
            }
            if std::mem::take(&mut self.may_have_ended) {
                // What the detector hears next is a turn of its own.
                self.keep(&[], PREROLL + WINDOW);
            }
            self.speech += WINDOW;
            self.silence = 0;
        } else {
            self.silence += WINDOW;
        }
        cue(Cue::Audio { window: window.to_vec(), speech });

        if self.then.is_none() && self.silence >= ASK_AFTER {
            self.then = Some(self.judge(cue));
        }
        match self.then {
            Some((after, Then::End(why))) if self.silence >= after => self.finish(why, cue),
            Some((after, Then::MayEnd)) if self.silence >= after => {
                self.may_have_ended = true;
                self.then = Some((GIVE_UP_AFTER, Then::End("the text has no end, but nothing more was said")));
                cue(Cue::MayEnd);
            }
            _ => {}
        }
    }

    /// How long the pause may last, and what happens then.
    fn judge(&mut self, cue: &mut impl FnMut(Cue)) -> (usize, Then) {
        if self.speech < MIN_SPEECH {
            return (CLOSE_AFTER, Then::End("a pause"));
        }
        // First, so the recognizer works on the rest while the detector listens.
        cue(Cue::Pause);
        let Some(detector) = &mut self.detector else {
            return (CLOSE_AFTER, Then::End("a pause (no turn detector)"));
        };
        let started = std::time::Instant::now();
        match detector.finished(&self.recent) {
            Ok(probability) => {
                cue(Cue::Verdict { probability, took_ms: started.elapsed().as_millis() as u64 });
                if probability >= smart_turn::FINISHED {
                    (CLOSE_AFTER, Then::MayEnd)
                } else {
                    (GIVE_UP_AFTER, Then::End("unfinished, but nothing more was said"))
                }
            }
            Err(error) => {
                log::warn!("Turn detector failed ({error}); turns end at pauses from now on");
                self.detector = None;
                (CLOSE_AFTER, Then::End("a pause (no turn detector)"))
            }
        }
    }

    /// Ends the open turn, if there is one.
    pub fn finish(&mut self, why: &'static str, cue: &mut impl FnMut(Cue)) {
        if std::mem::take(&mut self.in_turn) {
            cue(Cue::End(why));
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
                    Cue::Resume { silence, at_ms } => out.push((now, format!("resume after {} at {at_ms}", silence / ms(1)))),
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
    fn a_finished_turn_may_end_600_ms_after_the_speech() {
        assert_eq!(
            play(Some(vec![Ok(0.9)]), &[(false, 640), (true, 960), (false, 1_600)]),
            [
                cue(672, "start 340 +300"),
                cue(1824, "Pause"),
                cue(1824, "verdict 0.9"),
                cue(2208, "MayEnd"),
            ]
        );
    }

    #[test]
    fn speech_after_a_turn_that_may_have_ended_resumes_and_silence_ends_it_for_good() {
        assert_eq!(
            play(Some(vec![Ok(0.9), Ok(0.9)]), &[(true, 960), (false, 640), (true, 960), (false, 6_400)]),
            [
                cue(32, "start 0 +0"),
                cue(1184, "Pause"),
                cue(1184, "verdict 0.9"),
                cue(1568, "MayEnd"),
                cue(1632, "resume after 640 at 1600"),
                cue(2784, "Pause"),
                cue(2784, "verdict 0.9"),
                cue(3168, "MayEnd"),
                cue(2560 + 4_000, "end: the text has no end, but nothing more was said"),
            ]
        );
    }

    /// Remembers how much audio it was given.
    struct Hears(std::sync::Arc<std::sync::Mutex<Vec<usize>>>);
    impl TurnEnd for Hears {
        fn finished(&mut self, turn: &[f32]) -> Result<f32, String> {
            self.0.lock().unwrap().push(turn.len() / ms(1));
            Ok(0.9)
        }
    }

    #[test]
    fn the_detector_hears_a_new_turn_without_the_one_before() {
        let heard = std::sync::Arc::default();
        let mut listener = Listener::new(Box::new(Loud), Some(Box::new(Hears(std::sync::Arc::clone(&heard)))));
        for (speech, length) in [(true, 960), (false, 640), (true, 960), (false, 640)] {
            for _ in 0..ms(length) / WINDOW {
                listener.window(&[speech as u8 as f32; WINDOW], 0, &mut |_| {});
            }
        }
        assert_eq!(*heard.lock().unwrap(), [960 + 224, 300 + 960 + 224]);
    }

    #[test]
    fn an_unfinished_turn_goes_on_when_the_speaker_does() {
        assert_eq!(
            play(Some(vec![Ok(0.1), Ok(0.9)]), &[(true, 960), (false, 3_200), (true, 960), (false, 640)]),
            [
                cue(32, "start 0 +0"),
                cue(1184, "Pause"),
                cue(1184, "verdict 0.1"),
                cue(4192, "resume after 3200 at 4160"),
                cue(5344, "Pause"),
                cue(5344, "verdict 0.9"),
                cue(5728, "MayEnd"),
            ]
        );
    }

    #[test]
    fn an_unfinished_turn_ends_after_four_seconds_of_silence() {
        let cues = play(Some(vec![Ok(0.1)]), &[(true, 960), (false, 6_400)]);
        assert_eq!(cues.last().unwrap(), &cue(960 + 4_000, "end: unfinished, but nothing more was said"));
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
    fn nobody_is_asked_about_a_blip() {
        assert_eq!(
            play(Some(vec![]), &[(true, 96), (false, 960)]),
            [cue(32, "start 0 +0"), cue(704, "end: a pause")]
        );
    }
}
