//! A model on the video card. Whoever uses it (both sides of a meeting, a recording) shares one
//! copy and takes turns: two copies would need twice the video memory and slow each other down.
//!
//! When the card can't run the model, or fails later, the copy moves to the processor and stays
//! there until nobody uses it any more. The audio of the failed run is recognized again, so nothing
//! is lost.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};

use super::tdt::Tdt;
use crate::stt::local::buffered::{BufferedModel, Word};
use crate::stt::local::downloads::model_discovery::JointModelFiles;
use crate::stt::local::downloads::validate;
use crate::stt::local::runtime::onnx::RunOn;

/// Told why a model moved to the processor.
pub type OnMoved = Arc<dyn Fn(&str) + Send + Sync>;

type Model = Box<dyn BufferedModel + Send>;
type Load = Arc<dyn Fn(RunOn) -> Result<Model, String> + Send + Sync>;
type Check = fn(&mut dyn BufferedModel) -> Result<(), String>;

/// The card must recognize the check clip (8 s) at least this fast to be of use.
const FAST_ENOUGH: Duration = Duration::from_millis(1_000);
/// Loading the model and the check may take this long together. It is a second or two, unless the
/// card hangs or the processor only pretends to be one.
const GIVE_UP_AFTER: Duration = Duration::from_secs(15);

/// The model on the video card, if it works there. A run can't be interrupted: when it takes too
/// long, its thread is left alone and drops the model once it is done.
fn on_video_card(load: &Load, check: Check, give_up_after: Duration) -> Result<Model, String> {
    let load = Arc::clone(load);
    let (send, receive) = std::sync::mpsc::channel();
    let work = move || drop(send.send(load(RunOn::VideoCard).and_then(|mut model| check(model.as_mut()).map(|()| model))));
    std::thread::Builder::new().name("stt-video-card".into()).spawn(work).map_err(|e| e.to_string())?;
    receive.recv_timeout(give_up_after).unwrap_or_else(|_| Err("It did not answer in time".into()))
}

struct Copy {
    load: Load,
    threads: usize,
    on_card: bool,
    /// None only when it couldn't be loaded after a failure; the next run tries again.
    model: Option<Model>,
}

impl Copy {
    /// Loads the model, and says why if that isn't on the video card.
    fn open(load: Load, threads: usize, check: Check) -> Result<(Self, Option<String>), String> {
        let on_card = on_video_card(&load, check, GIVE_UP_AFTER);
        let mut copy = Self { load, threads, on_card: on_card.is_ok(), model: None };
        let why = match on_card {
            Ok(model) => {
                copy.model = Some(model);
                None
            }
            Err(why) => {
                copy.model = Some((copy.load)(RunOn::Processor { threads })?);
                Some(why)
            }
        };
        Ok((copy, why))
    }

    /// The words, and why the model moved to the processor if it just did.
    fn recognize(&mut self, audio: &[f32], speech: usize, thorough: bool) -> Result<(Vec<Word>, Option<String>), String> {
        let why = match &mut self.model {
            Some(model) => match model.recognize(audio, speech, thorough) {
                Ok(words) => return Ok((words, None)),
                Err(error) if !self.on_card => return Err(error),
                Err(error) => Some(error),
            },
            None => None,
        };
        // Off the card first: what is left there may be all the memory it had.
        (self.model, self.on_card) = (None, false);
        let model = self.model.insert((self.load)(RunOn::Processor { threads: self.threads })?);
        Ok((model.recognize(audio, speech, thorough)?, why))
    }
}

/// Runs the bundled clip: a card or its driver may also give wrong results without any error.
/// The first run prepares the card, the second one is timed.
fn check(model: &mut dyn BufferedModel) -> Result<(), String> {
    let clip: Vec<f32> = validate::validation_clip().iter().map(|&sample| sample as f32 / 32768.0).collect();
    let mut run = || model.recognize(&clip, clip.len(), false);
    let said = crate::stt::local::buffered::text(&run()?);
    if !validate::says_the_validation_clip(&said) {
        return Err(format!("It wrote \"{said}\" for the check clip"));
    }
    let started = Instant::now();
    run()?;
    let took = started.elapsed();
    log::info!("The video card recognizes the check clip in {} ms", took.as_millis());
    if took > FAST_ENOUGH {
        return Err(format!("It took {} ms for the check clip", took.as_millis()));
    }
    Ok(())
}

/// The copies in use, by their encoder file.
static COPIES: Mutex<Option<HashMap<PathBuf, Weak<Mutex<Copy>>>>> = Mutex::new(None);

/// A panic while the lock was held leaves nothing half done that matters here.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// One user's hold on the copy. It leaves memory with the last one.
pub struct OneCopy {
    copy: Arc<Mutex<Copy>>,
    moved: OnMoved,
}

pub fn open(files: &JointModelFiles, threads: usize, moved: OnMoved) -> Result<OneCopy, String> {
    // Held while loading, so that the other side waits for this copy instead of loading its own.
    let mut copies = lock(&COPIES);
    let copies = copies.get_or_insert_with(HashMap::new);
    if let Some(copy) = copies.get(&files.encoder).and_then(Weak::upgrade) {
        return Ok(OneCopy { copy, moved });
    }
    let of = files.clone();
    let load: Load = Arc::new(move |run_on| Ok(Box::new(Tdt::load_joint(&of, run_on, threads)?)));
    let (copy, why) = Copy::open(load, threads, check)?;
    if let Some(why) = why {
        moved(&why);
    }
    let copy = Arc::new(Mutex::new(copy));
    copies.insert(files.encoder.clone(), Arc::downgrade(&copy));
    Ok(OneCopy { copy, moved })
}

impl BufferedModel for OneCopy {
    fn recognize(&mut self, audio: &[f32], speech: usize, thorough: bool) -> Result<Vec<Word>, String> {
        let (words, why) = lock(&self.copy).recognize(audio, speech, thorough)?;
        if let Some(why) = why {
            (self.moved)(&why);
        }
        Ok(words)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Writes where it runs; on the card it fails from the given run on.
    struct Fake {
        run_on: RunOn,
        runs_left: usize,
    }

    impl BufferedModel for Fake {
        fn recognize(&mut self, _: &[f32], _: usize, _: bool) -> Result<Vec<Word>, String> {
            let text = match self.run_on {
                RunOn::Processor { .. } => "processor",
                RunOn::VideoCard if self.runs_left == 0 => return Err("out of memory".into()),
                RunOn::VideoCard => "card",
            };
            self.runs_left = self.runs_left.saturating_sub(1);
            Ok(vec![Word { text: text.into(), start: 0, end: 1 }])
        }
    }

    fn load(card_runs: usize) -> Load {
        Arc::new(move |run_on| Ok(Box::new(Fake { run_on, runs_left: card_runs })))
    }

    fn run(copy: &mut Copy) -> (String, Option<String>) {
        let (words, why) = copy.recognize(&[], 0, false).unwrap();
        (words[0].text.clone(), why)
    }

    #[test]
    fn a_card_that_fails_during_a_meeting_hands_the_same_audio_to_the_processor() {
        let (mut copy, why) = Copy::open(load(1), 4, |_| Ok(())).unwrap();
        assert_eq!(why, None);
        assert_eq!(run(&mut copy), ("card".into(), None));
        assert_eq!(run(&mut copy), ("processor".into(), Some("out of memory".into())));
        assert_eq!(run(&mut copy), ("processor".into(), None), "it stays there and is reported once");
    }

    #[test]
    fn a_card_that_does_not_pass_the_check_is_not_used() {
        let (mut copy, why) = Copy::open(load(9), 4, |_| Err("nonsense".into())).unwrap();
        assert_eq!(why.as_deref(), Some("nonsense"));
        assert_eq!(run(&mut copy), ("processor".into(), None));
    }

    #[test]
    fn a_computer_without_a_card_uses_the_processor() {
        let load: Load = Arc::new(|run_on| match run_on {
            RunOn::VideoCard => Err("no video card".into()),
            _ => Ok(Box::new(Fake { run_on, runs_left: 0 })),
        });
        let (mut copy, why) = Copy::open(load, 4, |_| Ok(())).unwrap();
        assert_eq!(why.as_deref(), Some("no video card"));
        assert_eq!(run(&mut copy).0, "processor");
    }

    #[test]
    fn a_card_that_does_not_answer_is_given_up() {
        let load: Load = Arc::new(|_| {
            std::thread::sleep(Duration::from_millis(300));
            Err("too late".into())
        });
        let why = on_video_card(&load, |_| Ok(()), Duration::from_millis(20)).err();
        assert_eq!(why.as_deref(), Some("It did not answer in time"));
    }

    #[test]
    fn a_model_that_loads_nowhere_is_an_error() {
        let load: Load = Arc::new(|_| Err("damaged file".into()));
        assert_eq!(Copy::open(load, 4, |_| Ok(())).err().as_deref(), Some("damaged file"));
    }
}
