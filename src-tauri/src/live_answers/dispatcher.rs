//! Which answer runs now: the next one is taken from the meeting's queue as soon
//! as there is room, and runs on its own from then on. The classifier's verdicts
//! and the user's clicks come in here.

use std::sync::{Arc, Mutex, Once};

use tauri::{AppHandle, Manager};
use tokio::sync::{oneshot, Notify};

use crate::commands::intelligence_commands::{stop_generation, AssistInput};
use crate::pipeline::questions::list::{Asking, Growth};
use crate::pipeline::questions::queue::{Classified, Outbox};
use crate::pipeline::questions::sentences::Sentence;
use crate::pipeline::trace;
use crate::state::AppState;
use crate::user_error::UserError;

use super::queue::MeetingQueue;
use super::run::Work;

/// Told when the answer the user asked for ends; closed when it is taken back
/// or was on its way already.
type Ended = oneshot::Receiver<Result<(), UserError>>;

#[derive(Default)]
pub(crate) struct LiveAnswers {
    meeting: Mutex<Option<MeetingQueue>>,
    changed: Notify,
    dispatcher: Once,
}

impl LiveAnswers {
    /// The questions of a new meeting; its classifier's verdicts go to what this returns.
    pub(crate) fn start_meeting(&self, id: &str, auto_answer: bool, app: &AppHandle) -> Arc<dyn Outbox> {
        if let Ok(mut meeting) = self.meeting.lock() {
            *meeting = Some(MeetingQueue::new(id, auto_answer));
        }
        Arc::new(AnswerQueue { app: app.clone(), meeting_id: id.to_owned() })
    }

    /// Auto-Answer was switched; without a meeting nothing happens. What was
    /// asked while it was off is the user's to queue.
    pub(crate) fn set_auto_answer(&self, on: bool, app: &AppHandle) {
        if let Ok(mut meeting) = self.meeting.lock() {
            let Some(queue) = meeting.as_mut() else { return };
            queue.enabled = on;
        }
        self.wake(app);
    }

    /// The question asked last in the meeting `id`.
    pub(crate) fn latest(&self, id: &str) -> Option<Asking> {
        self.with_meeting(id, |queue| queue.questions.asking(&queue.questions.latest()?.id))?
    }

    /// Stops what runs and forgets what waits.
    pub(crate) fn end_meeting(&self, id: &str, state: &AppState, app: &AppHandle) {
        let ended = self.meeting.lock().ok().and_then(|mut meeting| meeting.take_if(|queue| queue.id == id));
        for request_id in ended.iter().flat_map(MeetingQueue::running) {
            stop_generation(state, app, request_id);
        }
    }

    /// Has the windows told everything about the questions.
    pub(crate) fn publish(&self, meeting_id: &str, app: &AppHandle) {
        self.with_meeting(meeting_id, |queue| queue.publish(app));
    }

    /// The user wants a question answered in its turn, also while Auto-Answer is off.
    pub(crate) fn queue_question(&self, meeting_id: &str, question_id: &str, app: &AppHandle) {
        self.with_meeting(meeting_id, |queue| {
            queue.questions.queue(question_id);
            queue.publish(app);
        });
        self.wake(app);
    }

    /// The user takes what waits out of the queue; an answer already running goes on.
    pub(crate) fn take_back(&self, meeting_id: &str, question_id: Option<&str>, request_id: Option<&str>, app: &AppHandle) {
        self.with_meeting(meeting_id, |queue| {
            queue.take_back(question_id, request_id);
            queue.publish(app);
        });
    }

    /// The user asks for an answer; `question_id` names the meeting's question it is to.
    pub(crate) fn ask(&self, meeting_id: &str, question_id: Option<String>, input: AssistInput, app: &AppHandle) -> Ended {
        let (completion, ended) = oneshot::channel();
        self.with_meeting(meeting_id, |queue| {
            // One that starts at once is told of when it does.
            if queue.ask(question_id, input, completion) && !queue.has_room() {
                queue.publish(app);
            }
        });
        self.wake(app);
        ended
    }

    pub(super) fn with_meeting<T>(&self, id: &str, f: impl FnOnce(&mut MeetingQueue) -> T) -> Option<T> {
        let mut meeting = self.meeting.lock().ok()?;
        meeting.as_mut().filter(|queue| queue.id == id).map(f)
    }

    /// Something may start now: a question came, or an answer made room.
    pub(super) fn wake(&self, app: &AppHandle) {
        self.dispatcher.call_once(|| {
            tauri::async_runtime::spawn(dispatch(app.clone()));
        });
        self.changed.notify_one();
    }

    fn next(&self, state: &AppState, app: &AppHandle) -> Option<Work> {
        let mut meeting = self.meeting.lock().ok()?;
        let queue = meeting.as_mut()?;
        let next = queue.next()?;
        let work = Work {
            meeting_id: queue.id.clone(),
            generation: state.generations.begin_live(&next.active.request_id),
            next,
        };
        queue.publish(app);
        Some(work)
    }
}

/// Starts every answer there is room for. None of them waits for another.
async fn dispatch(app: AppHandle) {
    let state = app.state::<AppState>();
    loop {
        while let Some(work) = state.live_answers.next(&state, &app) {
            tauri::async_runtime::spawn(work.run(app.clone()));
        }
        state.live_answers.changed.notified().await;
    }
}

/// Where one meeting's classifier leaves its verdicts.
struct AnswerQueue {
    app: AppHandle,
    meeting_id: String,
}

impl Outbox for AnswerQueue {
    fn deliver(&self, classified: Classified) {
        let state = self.app.state::<AppState>();
        state.live_answers.with_meeting(&self.meeting_id, |queue| {
            let (changed, outdated) = queue.take(classified);
            for request_id in outdated {
                log::info!("The running answer is stopped: its question went on");
                stop_generation(&state, &self.app, &request_id);
            }
            trace::gauge("answer queue", queue.waiting().count());
            if changed {
                queue.publish(&self.app);
            }
        });
        state.live_answers.wake(&self.app);
    }

    fn revise(&self, sentence: &Sentence) -> bool {
        let state = self.app.state::<AppState>();
        state.live_answers.with_meeting(&self.meeting_id, |queue| {
            let revision = queue.questions.revise(sentence);
            if let Some(growth) = revision.growth {
                let went = match growth {
                    Growth::Taken => "the question took the words",
                    Growth::Late => "its answer had started",
                };
                log::info!("Sentence {}: it grew after the verdict, {went}", sentence.id);
                trace::count(format!("sentences that grew after the verdict, {went}"));
            }
            if revision.shown {
                queue.publish(&self.app);
            }
            revision.judge_again
        })
        .unwrap_or(false)
    }

    fn classifier_down(&self, down: bool) {
        let state = self.app.state::<AppState>();
        state.live_answers.with_meeting(&self.meeting_id, |queue| {
            queue.classifier_down = down;
            queue.publish(&self.app);
        });
    }
}
