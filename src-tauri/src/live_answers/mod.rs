//! The running meeting's questions and their answers: the classifier hands its
//! verdicts in here, the answers are given one after the other, and the windows
//! are told about every change.
//!
//! - [`queue`]: what waits, what is being answered and what comes next.
//! - [`dispatcher`]: takes the next one as soon as it may start.
//! - [`run`]: one answer, from the queue to its last word.

mod dispatcher;
mod queue;
mod run;

pub(crate) use dispatcher::LiveAnswers;
