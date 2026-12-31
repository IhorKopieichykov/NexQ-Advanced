//! What the windows tell the running meeting's answers, see `live_answers`.

use tauri::{command, AppHandle, State};

use crate::state::AppState;
use crate::user_error::UserError;

use super::intelligence_commands::AssistInput;

/// For a window that opens: everything about the questions, as the next event.
#[command]
pub(crate) fn send_live_questions(meeting_id: String, app: AppHandle, state: State<'_, AppState>) {
    state.live_answers.publish(&meeting_id, &app);
}

/// The user wants a question answered in its turn, also while Auto-Answer is off.
#[command]
pub(crate) fn queue_live_question(meeting_id: String, question_id: String, app: AppHandle, state: State<'_, AppState>) {
    state.live_answers.queue_question(&meeting_id, &question_id, &app);
}

/// The user takes what waits out of the queue, named as `live_question_queue` names it.
#[command]
pub(crate) fn unqueue_live_answer(
    meeting_id: String,
    question_id: Option<String>,
    request_id: Option<String>,
    app: AppHandle,
    state: State<'_, AppState>,
) {
    state.live_answers.take_back(&meeting_id, question_id.as_deref(), request_id.as_deref(), &app);
}

/// Resolves when the answer has ended. `question_id` names the meeting's question the action answers.
#[command]
pub(crate) async fn run_live_action(
    meeting_id: String,
    question_id: Option<String>,
    input: AssistInput,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<(), UserError> {
    if state.intelligence.is_none() {
        return Err(UserError::not_ready());
    }
    state.live_answers.ask(&meeting_id, question_id, input, &app).await.unwrap_or(Ok(()))
}
