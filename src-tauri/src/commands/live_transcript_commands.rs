//! The windows' way to the running meeting's transcript: they show it and
//! send what the user does with the speakers.

use tauri::{command, AppHandle, Emitter, State};

use crate::state::AppState;
use crate::transcript::live::{Edit, Learned, Sink, Update};

/// Sends every change to all windows.
pub(crate) fn to_windows(app: &AppHandle) -> Sink {
    let app = app.clone();
    Box::new(move |update| {
        let _ = app.emit("transcript_changed", update);
    })
}

/// All of the running meeting's transcript; `None` without a meeting.
#[command]
pub(crate) fn get_live_transcript(state: State<'_, AppState>) -> Option<Update> {
    state.live_transcript.get().map(|transcript| transcript.everything())
}

/// The windows see the result like any other change of the transcript.
#[command]
pub(crate) fn edit_live_transcript(edit: Edit, state: State<'_, AppState>) {
    let learned = state.live_transcript.get().and_then(|transcript| transcript.edit(edit));
    let Some(learned) = learned else { return };
    // Nobody is matched when speaker memory was off at the meeting's start.
    let slot = state.live_diarizer.lock();
    let Some(names) = slot.ok().and_then(|slot| slot.as_ref().and_then(|(_, diarizer)| diarizer.names().cloned())) else {
        return;
    };
    match learned {
        Learned::Named { key, name } => names.named(&key, &name),
        Learned::Is { key, person_id } => names.confirm(&key, &person_id),
        Learned::IsNot { key, person_id } => names.reject(&key, &person_id),
    }
}
