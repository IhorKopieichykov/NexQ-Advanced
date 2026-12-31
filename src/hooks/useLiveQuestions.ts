import { useEffect } from "react";
import { onLiveAnswerFinished, onLiveQuestionQueue } from "../lib/events";
import { sendLiveQuestions } from "../lib/ipc";
import { logToFile } from "../lib/logger";
import { useMeetingStore } from "../stores/meetingStore";
import { useQuestionStore } from "../stores/questionStore";
import { useStreamStore } from "../stores/streamStore";

/** Mirrors the running meeting's questions and answers from the backend, also while the panel is hidden. */
export function useLiveQuestions(meetingId: string | null) {
  useEffect(() => {
    if (!meetingId) return;
    const isOpen = (id: string) => id === meetingId && useMeetingStore.getState().activeMeeting?.id === meetingId;
    const queue = onLiveQuestionQueue((event) => {
      if (isOpen(event.meeting_id)) useQuestionStore.getState().setQueue(event);
    });
    const finished = onLiveAnswerFinished((answer) => {
      if (!isOpen(answer.meeting_id)) return;
      useQuestionStore.getState().addAnswer(answer);
      // Its stream has ended by now; one whose end got lost would count as running for good.
      useStreamStore.getState().endStream(answer.request_id, 0);
    });
    // What was asked before this window listened.
    Promise.all([queue, finished])
      .then(() => sendLiveQuestions(meetingId))
      .catch((error: unknown) => {
        logToFile("warn", "live-questions", error instanceof Error ? error.message : "The meeting's questions could not be read");
      });
    return () => {
      void queue.then((unlisten) => unlisten());
      void finished.then((unlisten) => unlisten());
    };
  }, [meetingId]);
}
