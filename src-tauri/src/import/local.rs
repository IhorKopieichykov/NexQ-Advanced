//! Speech-to-text for a whole file with the models that run on this PC. They listen
//! like a live meeting does: a stretch of speech is fed as fast as they take it, followed
//! by a pause and a mark they answer once everything before it is decoded ([`LiveClip`]),
//! and the lines are dated by where the stretch is in the file.
//!
//! It is heavy work on this PC: the job runner does not start it while a meeting is
//! live, and stops it when one starts.

use std::time::{Duration, Instant};

use super::chunking::Span;
use super::{Check, FileSegment};
use crate::jobs::engine::JobError;
use crate::stt::local::clips::LiveClip;
use crate::user_error::UserError;

/// A pause fed after each stretch of speech so the engine closes the line
/// (a line ends after about 3 s without words).
const CLOSING_SILENCE_SECS: f64 = 3.6;
/// Audio fed per call, in samples (100 ms).
const FEED_SAMPLES: usize = 1600;

/// How long an engine may take no audio and give no answer before the job fails. Long enough for
/// a slow PC to load a model or decode a stretch.
pub const STALL: Duration = Duration::from_secs(180);

/// An engine that takes a file one stretch of speech at a time, and says when it has decoded all
/// of one. Nothing here waits: false or `None` means ask again.
pub trait StretchEngine {
    /// Hands over more audio; false while there is no room for it.
    fn push(&mut self, samples: &[i16]) -> Result<bool, UserError>;
    /// Marks the end of a stretch; false while there is no room.
    fn end_stretch(&mut self) -> Result<bool, UserError>;
    /// The stretch's lines, once every sample before its mark is decoded.
    fn lines(&mut self) -> Result<Option<Vec<String>>, UserError>;
    /// Drops what is queued and waits until the engine is gone.
    fn stop(self: Box<Self>);
}

/// A model on this PC, fed the way a meeting feeds them, without live partials.
impl StretchEngine for LiveClip {
    fn push(&mut self, samples: &[i16]) -> Result<bool, UserError> {
        self.try_push(samples).map_err(|e| engine_failed(self.loaded(), e))
    }
    fn end_stretch(&mut self) -> Result<bool, UserError> {
        self.try_mark().map_err(|e| engine_failed(self.loaded(), e))
    }
    fn lines(&mut self) -> Result<Option<Vec<String>>, UserError> {
        self.try_lines().map_err(|e| engine_failed(self.loaded(), e))
    }
    fn stop(self: Box<Self>) {
        LiveClip::stop(*self)
    }
}

fn engine_failed(loaded: bool, why: String) -> UserError {
    UserError::because(if loaded { "import.modelStopped" } else { "import.modelStartFailed" }, why)
}

/// Drives an engine through the whole file, one stretch of speech at a time. A stretch is
/// done when the engine says it has decoded it, however long that takes: nothing is dropped on a
/// slow PC, and no text lands on a later stretch's line. Blocking.
pub fn drive(mut engine: Box<dyn StretchEngine>, samples: &[i16], spans: &[Span], stall: Duration, check: Check<'_>, progress: &(dyn Fn(f64) + Sync)) -> Result<Vec<FileSegment>, JobError> {
    let silence = vec![0i16; ((CLOSING_SILENCE_SECS * 16_000.0) as usize / FEED_SAMPLES + 1) * FEED_SAMPLES];
    let mut lines: Vec<FileSegment> = Vec::new();
    let mut run = || {
        for (n, span) in spans.iter().enumerate() {
            check()?;
            progress(n as f64 / spans.len().max(1) as f64);
            for chunk in samples[span.start..span.end].chunks(FEED_SAMPLES).chain(silence.chunks(FEED_SAMPLES)) {
                when_ready(stall, check, || Ok(engine.push(chunk)?.then_some(())))?;
            }
            when_ready(stall, check, || Ok(engine.end_stretch()?.then_some(())))?;
            let text = when_ready(stall, check, || engine.lines())?.join(" ");
            if !text.is_empty() {
                lines.push(FileSegment { start_ms: span.start_ms(), end_ms: span.end_ms(), text, speaker: None });
            }
        }
        Ok::<(), JobError>(())
    };
    let result = run();
    engine.stop();
    result?;
    progress(1.0);
    Ok(lines)
}

/// Asks `step` until it has an answer, the job is told to stop, or `stall` has passed.
fn when_ready<T>(stall: Duration, check: Check<'_>, mut step: impl FnMut() -> Result<Option<T>, UserError>) -> Result<T, JobError> {
    let since = Instant::now();
    loop {
        check()?;
        if let Some(done) = step().map_err(JobError::Failed)? {
            return Ok(done);
        }
        if since.elapsed() >= stall {
            return Err(JobError::Failed(UserError::because("import.modelStopped", "it stopped answering")));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[cfg(test)]
#[path = "local_tests.rs"]
mod tests;
