import { useEffect } from "react";
import { onLiveTranscriptChanged } from "../lib/events";
import { getLiveTranscript } from "../lib/ipc";
import { followLiveTranscript } from "../lib/liveTranscript";
import { useMeetingStore } from "../stores/meetingStore";
import { useSpeakerStore } from "../stores/speakerStore";
import { useTranscriptStore } from "../stores/transcriptStore";

/** Keeps this window's transcript and speakers as the backend has them. */
export function useTranscript() {
  const meetingId = useMeetingStore((s) => s.activeMeeting?.id);
  useEffect(() => {
    if (!meetingId) return;
    return followLiveTranscript(meetingId, { getAll: getLiveTranscript, listen: onLiveTranscriptChanged }, (update) => {
      const transcript = useTranscriptStore.getState();
      if (update.full) {
        const kept = new Set(update.lines.map((line) => line.id));
        transcript.putSegments(update.lines, transcript.segments.map((s) => s.id).filter((id) => !kept.has(id)));
      } else {
        transcript.putSegments(update.lines, update.removed);
      }
      if (update.speakers) useSpeakerStore.getState().show(update.speakers);
    });
  }, [meetingId]);
}
