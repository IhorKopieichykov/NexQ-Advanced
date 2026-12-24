//! The barrier behind which a stopped capture's last lines still arrive.
//!
//! Stopping the devices returns at once, while each provider still has to hand
//! over its last result and the line tasks have to publish it. Stop waits on
//! this barrier, so the meeting is not saved without its last words.

use std::time::Duration;

use tokio::sync::{oneshot, Mutex};
use tokio::task::JoinHandle;

use crate::user_error::UserError;

// Above STOP_LIMIT (4s) + TASKS_TIMEOUT (8s), with slack.
const WAIT_TIMEOUT: Duration = Duration::from_secs(14);
const TASKS_TIMEOUT: Duration = Duration::from_secs(8);

pub struct TranscriptDrain {
    done: oneshot::Receiver<()>,
    /// The capture ran Azure MAI Streaming, which promises its last words: a
    /// drain that doesn't finish fails the stop. Other providers only get waited for.
    required: bool,
}

impl TranscriptDrain {
    pub fn new(required: bool) -> (oneshot::Sender<()>, Self) {
        let (sender, done) = oneshot::channel();
        (sender, Self { done, required })
    }
}

/// Wait for the last capture's lines, if a barrier is waiting. A required one
/// that times out stays in the slot, so a retry can still see it finish.
pub async fn wait(slot: &Mutex<Option<TranscriptDrain>>) -> Result<(), UserError> {
    // Held for the whole wait so a concurrent stop or restart can't find the
    // slot empty and pass the barrier.
    let mut slot = slot.lock().await;
    let Some(mut drain) = slot.take() else {
        return Ok(());
    };

    let failure = match tokio::time::timeout(WAIT_TIMEOUT, &mut drain.done).await {
        Ok(Ok(())) => return Ok(()),
        // Closed without confirming: nothing left to wait for.
        Ok(Err(_)) => "stt.maiDrainStopped",
        Err(_) => "stt.maiDrainTimeout",
    };
    if !drain.required {
        log::warn!("Transcript tasks did not drain; the last words may be missing");
        return Ok(());
    }
    if failure == "stt.maiDrainTimeout" {
        *slot = Some(drain);
    }
    Err(UserError::new(failure))
}

/// Wait for the line tasks to finish, aborting those that don't in time.
/// `true` when all of them finished by themselves.
pub async fn finish_tasks(mut tasks: Vec<JoinHandle<()>>) -> bool {
    let mut completed = vec![false; tasks.len()];
    let drained = tokio::time::timeout(TASKS_TIMEOUT, async {
        for (index, task) in tasks.iter_mut().enumerate() {
            let result = (&mut *task).await;
            completed[index] = true;
            if result.is_err() {
                return false;
            }
        }
        true
    })
    .await
    .unwrap_or(false);

    if !drained {
        for (task, _) in tasks.iter_mut().zip(&completed).filter(|(_, done)| !**done) {
            task.abort();
            // Wait for the abort, so no late line follows the barrier.
            let _ = task.await;
        }
    }
    drained
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn wait_returns_once_the_tasks_have_finished() {
        let (sender, drain) = TranscriptDrain::new(false);
        let slot = Mutex::new(Some(drain));
        let task = tokio::spawn(async {});
        tokio::spawn(async move {
            assert!(finish_tasks(vec![task]).await);
            let _ = sender.send(());
        });
        assert!(wait(&slot).await.is_ok());
        assert!(slot.lock().await.is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn an_optional_drain_never_fails_the_stop() {
        let (_sender, drain) = TranscriptDrain::new(false);
        let slot = Mutex::new(Some(drain));
        assert!(wait(&slot).await.is_ok());
    }

    #[tokio::test(start_paused = true)]
    async fn a_required_drain_that_times_out_can_be_retried() {
        let (sender, drain) = TranscriptDrain::new(true);
        let slot = Mutex::new(Some(drain));
        assert!(wait(&slot).await.is_err());
        let _ = sender.send(());
        assert!(wait(&slot).await.is_ok());
    }

    #[tokio::test(start_paused = true)]
    async fn a_task_that_does_not_finish_is_aborted() {
        let task = tokio::spawn(std::future::pending::<()>());
        assert!(!finish_tasks(vec![task]).await);
    }
}
