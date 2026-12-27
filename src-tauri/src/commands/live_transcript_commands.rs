//! The running meeting's transcript and the rest of the app: the windows show
//! it and send what the user does with the speakers, the database keeps it.

use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use tauri::{command, AppHandle, Emitter, State};

use crate::db::meetings::{self, MeetingSpeaker, TranscriptSegment};
use crate::db::{immediate_tx, DatabaseError, DatabaseManager};
use crate::state::AppState;
use crate::transcript::live::{Edit, Learned, LineView, MeetingTranscript, Sink, SpeakerView, Update};
use crate::user_error::UserError;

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

/// The windows see the result like any other change of the transcript. What was
/// meant for a meeting that runs no more changes nothing: every meeting has a "them:S2".
#[command]
pub(crate) fn edit_live_transcript(meeting_id: String, edit: Edit, state: State<'_, AppState>) {
    let learned = state.live_transcript.of(&meeting_id).and_then(|transcript| transcript.edit(edit));
    let Some(learned) = learned else { return };
    // Nobody is matched when speaker memory was off at the meeting's start.
    let slot = state.live_diarizer.lock();
    let Some(names) = slot.ok().and_then(|slot| slot.as_ref().filter(|(id, _)| *id == meeting_id).and_then(|(_, diarizer)| diarizer.names().cloned())) else {
        return;
    };
    match learned {
        Learned::Named { key, name } => names.named(&key, &name),
        Learned::Is { key, person_id } => names.confirm(&key, &person_id),
        Learned::IsNot { key, person_id } => names.reject(&key, &person_id),
    }
}

type Database = Arc<Mutex<DatabaseManager>>;

/// How often open words are checked, and a line that could not be saved is tried again.
const TEND_EVERY: Duration = Duration::from_secs(2);

/// Saves the lines as they become final and clears interim words nothing
/// followed, as long as the transcript is there.
pub(crate) async fn tend(transcript: Weak<MeetingTranscript>, database: Option<Database>) {
    let Some(to_save) = transcript.upgrade().map(|transcript| transcript.to_save()) else { return };
    let mut failing = false;
    loop {
        tokio::select! {
            _ = to_save.notified() => {}
            _ = tokio::time::sleep(TEND_EVERY) => {}
        }
        let Some(transcript) = transcript.upgrade() else { return };
        let now_ms = chrono::Utc::now().timestamp_millis() as u64;
        transcript.change(|transcript| transcript.drop_stale(now_ms));
        let Some(database) = database.clone() else { continue };
        // Never on the task that hears the speech: the database may be busy.
        let saving = tokio::task::spawn_blocking(move || transcript.save_lines(|line| save_line(&database, transcript.meeting_id(), line)));
        let failed = saving.await.unwrap_or(0);
        // Said once, not every two seconds.
        if failed > 0 && !failing {
            log::warn!("{failed} transcript line(s) could not be saved yet; trying again");
        }
        failing = failed > 0;
    }
}

/// Saves all of the meeting that ends and closes its transcript: from then on
/// nobody changes it. What changed while it was being saved is saved too. An
/// error leaves it open, for End to be pressed again. True when speaker memory
/// changed a saved speaker.
pub(crate) async fn save_and_close(transcript: &Arc<MeetingTranscript>, database: &Database, memory_on: bool) -> Result<bool, UserError> {
    let mut linked = false;
    loop {
        let seq = transcript.seq();
        save_last_lines(transcript.clone(), database.clone()).await?;
        linked |= save_people(transcript, database, memory_on)?;
        if transcript.close_at(seq) {
            return Ok(linked);
        }
    }
}

/// Everything not saved yet, before the meeting ends. An error keeps the
/// meeting open, so End can be pressed again.
async fn save_last_lines(transcript: Arc<MeetingTranscript>, database: Database) -> Result<(), UserError> {
    let saving = tokio::task::spawn_blocking(move || {
        transcript.save_last_lines(|line| save_line(&database, transcript.meeting_id(), line))
    });
    match saving.await.map_err(UserError::internal)? {
        0 => Ok(()),
        failed => Err(UserError::new("meeting.linesUnsaved").with("count", failed)),
    }
}

fn save_line(database: &Database, meeting_id: &str, line: &LineView) -> Result<(), String> {
    let segment = TranscriptSegment {
        id: line.id.clone(),
        meeting_id: meeting_id.to_string(),
        text: line.text.clone(),
        speaker: line.speaker.to_string(),
        speaker_id: Some(line.speaker_id.clone()),
        speaker_tag: line.speaker_tag.clone(),
        timestamp_ms: line.timestamp_ms as i64,
        is_final: true,
        confidence: f64::from(line.confidence),
        created_at: chrono::Utc::now().to_rfc3339(),
        ..Default::default()
    };
    let database = database.lock().map_err(|e| e.to_string())?;
    meetings::append_transcript_segment(database.connection(), meeting_id, &segment).map_err(|e| e.to_string())
}

/// The people of the meeting, before it ends. An error keeps the meeting open,
/// as for the lines. With speaker memory on (`memory_on`), the names the user
/// typed become people it knows; true when that changed a saved speaker.
fn save_people(transcript: &MeetingTranscript, database: &Database, memory_on: bool) -> Result<bool, UserError> {
    let meeting_id = transcript.meeting_id();
    let rows: Vec<MeetingSpeaker> = transcript.people_to_save().into_iter().map(|person| speaker_row(meeting_id, person)).collect();
    let database = database.lock().map_err(|_| UserError::busy())?;
    // All of them or nobody: a save replaces the rows of the one before.
    let save = || -> Result<(), DatabaseError> {
        let tx = immediate_tx(database.connection())?;
        meetings::save_meeting_speakers_learning(&tx, meeting_id, &rows, memory_on)?;
        Ok(tx.commit()?)
    };
    save().map_err(|e| {
        log::error!("The speakers of {meeting_id} could not be saved: {e}");
        UserError::new("meeting.speakersUnsaved")
    })?;
    if !memory_on {
        return Ok(false);
    }
    Ok(crate::diarize::memory::after_speakers_saved(database.connection(), meeting_id).unwrap_or_else(|e| {
        log::warn!("Speaker memory: could not link the saved speakers of {meeting_id}: {e}");
        false
    }))
}

fn speaker_row(meeting_id: &str, person: SpeakerView) -> MeetingSpeaker {
    MeetingSpeaker {
        id: uuid::Uuid::new_v4().to_string(),
        meeting_id: meeting_id.to_string(),
        speaker_id: person.id,
        display_name: person.display_name,
        source: person.source.name().to_string(),
        color: Some(person.color),
        segment_count: person.stats.segment_count as i64,
        word_count: person.stats.word_count as i64,
        talk_time_ms: person.stats.talk_time_ms as i64,
        person_id: None,
        suggested_person_id: None,
        match_score: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::side::Party;
    use crate::transcript::{Heard, Place};

    fn database() -> Database {
        let dir = std::env::temp_dir().join(format!("nexq-live-transcript-{}", uuid::Uuid::new_v4()));
        Arc::new(Mutex::new(DatabaseManager::new(dir).expect("a database")))
    }

    /// Close the database and remove its folder.
    fn remove(database: Database) {
        let dir = database.lock().unwrap().path().parent().unwrap().to_path_buf();
        drop(database);
        let _ = std::fs::remove_dir_all(dir);
    }

    fn meeting(database: &Database) -> Arc<MeetingTranscript> {
        let id = meetings::create_meeting(database.lock().unwrap().connection(), "Standup").unwrap().id;
        Arc::new(MeetingTranscript::new(&id, Place::Online, Box::new(|_| {})))
    }

    fn say(transcript: &MeetingTranscript, text: &str, is_final: bool) {
        let heard = Heard {
            id: "them_a_1".into(),
            text: text.into(),
            party: Party::Them,
            speaker_id: None,
            speaker_tag: Some("S2".into()),
            timestamp_ms: 1_000,
            is_final,
            confidence: 0.5,
        };
        transcript.change(|t| t.hear(heard, 1));
    }

    /// (text, speaker, speaker id, tag) of the lines in the database.
    fn stored(database: &Database, transcript: &MeetingTranscript) -> Vec<[String; 4]> {
        let database = database.lock().unwrap();
        let sql = "SELECT text, speaker, speaker_id, speaker_tag FROM transcript_segments WHERE meeting_id = ?1";
        let mut lines = database.connection().prepare(sql).unwrap();
        let row = |r: &rusqlite::Row<'_>| Ok([r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?]);
        lines.query_map([transcript.meeting_id()], row).unwrap().map(Result::unwrap).collect()
    }

    #[tokio::test]
    async fn a_final_line_is_in_the_database_at_once_and_its_growth_too() {
        let database = database();
        let transcript = meeting(&database);
        let tending = tokio::spawn(tend(Arc::downgrade(&transcript), Some(database.clone())));
        for text in ["We ship", "We ship on Friday"] {
            say(&transcript, text, true);
            let line = [text, "Them", "them", "S2"].map(String::from);
            let saved = async {
                while stored(&database, &transcript) != std::slice::from_ref(&line) {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            };
            tokio::time::timeout(TEND_EVERY / 2, saved).await.expect("saved without waiting for the next look");
        }
        drop(transcript);
        tokio::time::timeout(TEND_EVERY / 2, tending).await.expect("ends with the transcript").unwrap();
        remove(database);
    }

    #[tokio::test]
    async fn a_line_that_cannot_be_saved_stops_the_end_of_the_meeting_until_it_can() {
        let database = database();
        let transcript = meeting(&database);
        say(&transcript, "We ship", true);
        let sql = |sql: &str| database.lock().unwrap().connection().execute_batch(sql).unwrap();
        sql("ALTER TABLE transcript_segments RENAME TO away");
        let error = save_last_lines(transcript.clone(), database.clone()).await.unwrap_err();
        assert_eq!((error.code.as_str(), error.params["count"].as_u64()), ("meeting.linesUnsaved", Some(1)));
        assert!(error.message.starts_with("1 transcript line could not be saved"), "{}", error.message);
        sql("ALTER TABLE away RENAME TO transcript_segments");
        save_last_lines(transcript.clone(), database.clone()).await.unwrap();
        assert_eq!(stored(&database, &transcript).len(), 1);
        remove(database);
    }

    #[test]
    fn names_that_cannot_be_saved_are_there_for_the_next_try() {
        let database = database();
        let transcript = meeting(&database);
        say(&transcript, "We ship", true);
        transcript.edit(Edit::Rename { key: "them:S2".into(), name: "Alice".into() });
        let sql = |sql: &str| database.lock().unwrap().connection().execute_batch(sql).unwrap();
        let saved = || {
            let database = database.lock().unwrap();
            let people = meetings::list_meeting_speakers(database.connection(), transcript.meeting_id()).unwrap();
            people.into_iter().map(|person| person.display_name).collect::<Vec<_>>()
        };
        // You and Them could be saved, Alice can't.
        sql("CREATE TRIGGER broken BEFORE INSERT ON meeting_speakers WHEN NEW.speaker_id = 'them:S2' BEGIN SELECT RAISE(ABORT, 'no'); END");
        let error = save_people(&transcript, &database, false).unwrap_err();
        assert_eq!(error.code, "meeting.speakersUnsaved");
        assert!(error.message.contains("still open"), "{}", error.message);
        assert!(saved().is_empty(), "{:?}", saved());
        sql("DROP TRIGGER broken");
        // Twice: End can fail after this too, and is pressed again.
        for _ in 0..2 {
            save_people(&transcript, &database, false).unwrap();
        }
        assert_eq!(saved(), ["You", "Them", "Alice"]);
        remove(database);
    }

    #[tokio::test]
    async fn the_end_saves_what_changes_meanwhile_and_closes_only_what_is_saved() {
        let database = database();
        let transcript = meeting(&database);
        let rename = |name: &str| transcript.edit(Edit::Rename { key: "them:S2".into(), name: name.into() });
        let sql = |sql: &str| database.lock().unwrap().connection().execute_batch(sql).unwrap();
        let names = || {
            let database = database.lock().unwrap();
            let people = meetings::list_meeting_speakers(database.connection(), transcript.meeting_id()).unwrap();
            people.into_iter().map(|person| person.display_name).collect::<Vec<_>>()
        };
        say(&transcript, "We ship", true);
        rename("Alice");
        sql("CREATE TRIGGER broken BEFORE INSERT ON meeting_speakers BEGIN SELECT RAISE(ABORT, 'no'); END");
        save_and_close(&transcript, &database, false).await.unwrap_err();
        // Still open: the user can go on, and End works once the database does.
        rename("Bob");
        sql("DROP TRIGGER broken");
        say(&transcript, "We ship on Friday", true);

        // The end waits for the database; the user renames once more meanwhile.
        let (locked, is_locked) = tokio::sync::oneshot::channel();
        let saving = tokio::task::spawn_blocking({
            let (transcript, database) = (transcript.clone(), database.clone());
            move || {
                let _held = database.lock().unwrap();
                locked.send(()).unwrap();
                std::thread::sleep(Duration::from_millis(100));
                transcript.edit(Edit::Rename { key: "them:S2".into(), name: "Carol".into() });
            }
        });
        is_locked.await.unwrap();
        let ending = tokio::spawn({
            let (transcript, database) = (transcript.clone(), database.clone());
            async move { save_and_close(&transcript, &database, false).await }
        });
        saving.await.unwrap();
        ending.await.unwrap().unwrap();
        assert_eq!(names(), ["You", "Them", "Carol"]);
        assert_eq!(stored(&database, &transcript).len(), 1);

        let seq = transcript.seq();
        assert_eq!(rename("Late"), None);
        say(&transcript, "Late words", true);
        assert_eq!((transcript.seq(), names()[2].as_str()), (seq, "Carol"));
        remove(database);
    }
}
