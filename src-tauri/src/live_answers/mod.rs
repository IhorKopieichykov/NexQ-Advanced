//! The running meeting's questions and their answers: the classifier hands its
//! verdicts in here, what waits is answered in its turn, and the windows are told
//! about every change.
//!
//! - [`queue`]: what waits, what is being answered and what comes next.
//! - [`dispatcher`]: starts the next one as soon as there is room.
//! - [`run`]: one answer, from the queue to its last word.

mod dispatcher;
mod queue;
mod run;

pub(crate) use dispatcher::LiveAnswers;
