// The running meeting's transcript lives in the backend. A window mirrors it: it takes everything once,
// then every change in order, and sends what the user does with the speakers.

import type { UnlistenFn } from "@tauri-apps/api/event";
import type { LiveTranscriptEdit, LiveTranscriptUpdate } from "./types";
import { logToFile } from "./logger";

/** The meeting this window shows: the one an edit is about. */
let shownMeeting: string | null = null;

export function showsMeeting(meetingId: string | null): void {
  shownMeeting = meetingId;
}

/** Changes who said what. The result comes back to every window as an update. */
export function editLiveTranscript(edit: LiveTranscriptEdit): void {
  // Read now: by the time the edit is sent, another meeting may run.
  const meetingId = shownMeeting;
  if (!meetingId) return;
  import("./ipc")
    .then((ipc) => ipc.editLiveTranscript(meetingId, edit))
    .catch((err: unknown) => logToFile("warn", "transcript", `Speaker change failed: ${String(err)}`));
}

export interface LiveTranscriptSource {
  /** Everything there is; null without a meeting. */
  getAll: () => Promise<LiveTranscriptUpdate | null>;
  listen: (handler: (update: LiveTranscriptUpdate) => void) => Promise<UnlistenFn>;
}

/** Calls `apply` with everything, then with each change once and in order. Returns how to stop. */
export function followLiveTranscript(
  meetingId: string,
  source: LiveTranscriptSource,
  apply: (update: LiveTranscriptUpdate) => void,
): () => void {
  showsMeeting(meetingId);
  let stopped = false;
  let loading = false;
  /** The last change applied; null before the first load. */
  let seq: number | null = null;
  /** The last change heard of. */
  let newest = 0;

  const load = async () => {
    if (loading) return;
    loading = true;
    try {
      const all = await source.getAll();
      if (stopped || all?.meeting_id !== meetingId) return;
      seq = all.seq;
      apply(all);
    } finally {
      loading = false;
    }
    // Something changed after the backend answered and was not applied meanwhile.
    if (!stopped && seq !== null && newest > seq) await load();
  };
  const reload = () => {
    load().catch((err: unknown) => logToFile("warn", "transcript", `Loading the live transcript failed: ${String(err)}`));
  };

  // Listening comes first, so nothing falls between the load and the first change.
  const listening = source.listen((update) => {
    if (stopped || update.meeting_id !== meetingId) return;
    newest = Math.max(newest, update.seq);
    if (seq !== null && update.seq <= seq) return;
    if (seq === null || loading || update.seq !== seq + 1) return reload();
    seq = update.seq;
    apply(update);
  });
  listening.then(reload, reload);
  return () => {
    stopped = true;
    if (shownMeeting === meetingId) showsMeeting(null);
    listening.then((stop) => stop()).catch(() => {});
  };
}
