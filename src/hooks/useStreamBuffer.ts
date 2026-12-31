// Sub-PRD 6: Subscribe to llm_token/stream_start/stream_end events
// Batch at 60fps via requestAnimationFrame

import { useEffect } from "react";
import { useMeetingStore } from "../stores/meetingStore";
import { useStreamStore } from "../stores/streamStore";
import {
  onStreamStart,
  onStreamToken,
  onStreamEnd,
  onStreamSources,
  onStreamActivity,
  onStreamError,
  onStreamThinking,
} from "../lib/events";
import type { IntelligenceMode } from "../lib/types";

/** Generations for a past meeting stream into that meeting's view, never the live buffer. */
export const PAST_MEETING_MODES: ReadonlySet<string> = new Set([
  "MeetingSummary",
  "ActionItemsExtraction",
  "BookmarkSuggestions",
  "MeetingAsk",
]);

/**
 * Hook that subscribes to LLM streaming events from the Tauri backend
 * and updates the streamStore. Several answers can stream at once: every event
 * goes to the answer of its request id. Batches token updates at 60fps using
 * requestAnimationFrame for smooth rendering.
 */
export function useStreamBuffer() {
  useEffect(() => {
    const store = useStreamStore.getState;
    const unlisteners: Array<Promise<() => void>> = [];
    /**
     * The streams shown here, by request id: the meeting of each and its words
     * since the last frame. Only those whose start event we saw and accepted.
     */
    const streams = new Map<string, { meetingId?: string | null; tokens: string }>();
    const cancelledBeforeStart = new Set<string>();
    let frame: number | null = null;

    const inMeeting = (id?: string | null) => !id || useMeetingStore.getState().activeMeeting?.id === id;
    const streamOf = (requestId: string | null) => {
      const stream = requestId ? streams.get(requestId) : undefined;
      return stream && inMeeting(stream.meetingId) ? stream : undefined;
    };

    const flush = (requestId: string) => {
      const stream = streamOf(requestId);
      if (!stream?.tokens) return;
      store().appendToken(requestId, stream.tokens);
      stream.tokens = "";
    };

    /** The stream is over: its last words go in at once. */
    const finish = (requestId: string, end: () => void) => {
      flush(requestId);
      streams.delete(requestId);
      end();
    };

    unlisteners.push(
      onStreamStart((event) => {
        const id = event.request_id;
        if (!id || PAST_MEETING_MODES.has(event.mode) || !inMeeting(event.meeting_id) || cancelledBeforeStart.delete(id)) return;
        streams.set(id, { meetingId: event.meeting_id, tokens: "" });
        store().startStream(id, {
          mode: event.mode as IntelligenceMode,
          model: event.model,
          provider: event.provider,
          scopeLabel: event.scope_label ?? null,
          newLines: event.transcript_segments_count ?? null,
          sessionKey: event.session_key ?? null,
        });
        // From the click, also for a request that waited for its turn.
        store().recordUserRequest(event.mode, store().live[id].startedAt);
      }),
      onStreamToken((event) => {
        const stream = streamOf(event.request_id);
        if (!stream) return;
        stream.tokens += event.token;
        frame ??= requestAnimationFrame(() => {
          frame = null;
          for (const id of streams.keys()) flush(id);
        });
      }),
      onStreamEnd((event) => {
        const id = event.request_id;
        if (!id) return;
        if (streamOf(id)) {
          finish(id, () => store().endStream(id, event.latency_ms, event.usage?.first_token_ms));
        } else if (event.cancelled) {
          cancelledBeforeStart.add(id);
          store().clearPending(id);
        }
      }),
      onStreamError((event) => {
        const id = event.request_id;
        if (id && streamOf(id)) finish(id, () => store().failStream(id, event.message));
      }),
      // The model is reasoning before it answers (Claude extended thinking).
      onStreamThinking((event) => {
        if (event.request_id && streamOf(event.request_id)) store().setThinking(event.request_id);
      }),
      // Grounding sources (emitted before stream end, when web search is enabled).
      onStreamSources((event) => {
        if (event.request_id && streamOf(event.request_id)) store().setSources(event.request_id, event.sources);
      }),
      // What the answer does with your sources. It can come before the start
      // event (a notice that sources were not used): the store holds it by request id.
      onStreamActivity((event) => store().addActivity(event.request_id, event.activity)),
    );

    return () => {
      if (frame !== null) cancelAnimationFrame(frame);
      unlisteners.forEach((p) => p.then((unlisten) => unlisten()));
    };
  }, []);
}
