// Sub-PRD 6: Subscribe to llm_token/stream_start/stream_end events
// Batch at 60fps via requestAnimationFrame

import { useEffect, useRef } from "react";
import { useQuestionStore } from "../stores/questionStore";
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
 * and updates the streamStore. Batches token updates at 60fps using
 * requestAnimationFrame for smooth rendering.
 */
export function useStreamBuffer() {
  const appendToken = useStreamStore((s) => s.appendToken);
  const startStream = useStreamStore((s) => s.startStream);
  const endStream = useStreamStore((s) => s.endStream);
  const setSources = useStreamStore((s) => s.setSources);
  const setError = useStreamStore((s) => s.setError);
  const recordUserRequest = useStreamStore((s) => s.recordUserRequest);

  // Token batching buffer
  const tokenBuffer = useRef<string>("");
  const rafId = useRef<number | null>(null);
  // request_id of the stream this buffer is showing — only streams whose
  // start event we saw (and accepted) are displayed.
  const activeRequest = useRef<{ id: string; meetingId?: string | null } | null>(null);

  useEffect(() => {
    const unlisteners: Array<Promise<() => void>> = [];
    const cancelledBeforeStart = new Set<string>();
    const inMeeting = (id?: string | null) => !id || useMeetingStore.getState().activeMeeting?.id === id;

    // Flush buffered tokens to the store at ~60fps
    const flushTokens = () => {
      if (activeRequest.current && inMeeting(activeRequest.current.meetingId) && tokenBuffer.current.length > 0) {
        appendToken(tokenBuffer.current);
      }
      tokenBuffer.current = "";
      rafId.current = null;
    };

    // Schedule a flush if not already scheduled
    const scheduleFlush = () => {
      if (rafId.current === null) {
        rafId.current = requestAnimationFrame(flushTokens);
      }
    };

    const isActive = (requestId: string | null) =>
      activeRequest.current !== null && requestId === activeRequest.current.id && inMeeting(activeRequest.current.meetingId);

    // Subscribe to stream start
    unlisteners.push(
      onStreamStart((event) => {
        if (PAST_MEETING_MODES.has(event.mode) || !inMeeting(event.meeting_id)
            || (event.request_id && cancelledBeforeStart.delete(event.request_id))) return;
        activeRequest.current = event.request_id ? { id: event.request_id, meetingId: event.meeting_id } : null;
        tokenBuffer.current = "";
        if (rafId.current !== null) {
          cancelAnimationFrame(rafId.current);
          rafId.current = null;
        }
        startStream(
          event.mode as IntelligenceMode,
          event.model,
          event.provider,
          {
            requestId: event.request_id,
            scopeLabel: event.scope_label ?? null,
            newLines: event.transcript_segments_count ?? null,
            sessionKey: event.session_key ?? null,
          }
        );
        // The store recovers the click time even for a request that waited for
        // the preceding stream to release the foreground slot.
        recordUserRequest(event.mode, useStreamStore.getState().requestStartedAt ?? Date.now());
      })
    );

    // Subscribe to stream tokens — batch at 60fps
    unlisteners.push(
      onStreamToken((event) => {
        if (!isActive(event.request_id)) return;
        tokenBuffer.current += event.token;
        scheduleFlush();
      })
    );

    // Subscribe to stream end
    unlisteners.push(
      onStreamEnd((event) => {
        if (!isActive(event.request_id)) {
          if (event.cancelled && event.request_id) {
            cancelledBeforeStart.add(event.request_id);
            useStreamStore.getState().clearPending(event.request_id);
          }
          return;
        }
        activeRequest.current = null;
        // Flush any remaining buffered tokens immediately
        if (tokenBuffer.current.length > 0) {
          appendToken(tokenBuffer.current);
          tokenBuffer.current = "";
        }
        if (rafId.current !== null) {
          cancelAnimationFrame(rafId.current);
          rafId.current = null;
        }
        const active = useQuestionStore.getState().queue?.active;
        if (event.cancelled && active?.automatic && active.request_id === event.request_id) {
          useStreamStore.getState().discardRequest(active.request_id);
        }
        endStream(event.latency_ms);
      })
    );

    // The model is reasoning before it answers (Claude extended thinking).
    unlisteners.push(
      onStreamThinking((event) => {
        if (!isActive(event.request_id)) return;
        const store = useStreamStore.getState();
        if (store.firstTokenAt === null) store.setPhase("thinking");
      })
    );

    // Subscribe to grounding sources (emitted before stream end, when web search is enabled)
    unlisteners.push(
      onStreamSources((event) => {
        if (!isActive(event.request_id)) return;
        setSources(event.sources);
      })
    );

    // What the answer does with your sources. It can come before the start
    // event (a notice that sources were not used): the store holds it by request id.
    unlisteners.push(
      onStreamActivity((event) => {
        useStreamStore.getState().addActivity(event.request_id, event.activity);
      })
    );

    // Subscribe to stream errors
    unlisteners.push(
      onStreamError((event) => {
        if (!isActive(event.request_id)) return;
        activeRequest.current = null;
        tokenBuffer.current = "";
        if (rafId.current !== null) {
          cancelAnimationFrame(rafId.current);
          rafId.current = null;
        }
        setError(event.message);
      })
    );

    // Cleanup on unmount
    return () => {
      if (rafId.current !== null) {
        cancelAnimationFrame(rafId.current);
      }
      unlisteners.forEach((p) => p.then((unlisten) => unlisten()));
    };
  }, [appendToken, startStream, endStream, setSources, setError, recordUserRequest]);
}
