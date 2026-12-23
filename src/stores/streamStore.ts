import { create } from "zustand";
import type { AIResponse, IntelligenceMode, SelectionAbout, SourceActivity, SourceChip, SourceToggles, StreamSource } from "../lib/types";
import { dedupeChips } from "../lib/sourceChips";
import { stripThinkTags } from "../lib/utils";
import { NO_USER_REQUESTS, type LastUserRequests } from "../lib/contextScope";

/** Every answer of the meeting is kept, up to this many (newest first). */
export const RESPONSE_HISTORY_CAP = 100;

/**
 * Where the current request is:
 * - `sending`: the user acted, no `llm_stream_start` yet
 * - `waiting`: started, no tokens yet
 * - `thinking`: the model is reasoning (backend thinking event, or <think> tokens)
 * - `writing`: visible words are arriving
 * - `idle`: nothing in flight
 */
export type StreamPhase = "idle" | "sending" | "waiting" | "thinking" | "writing";

/** What the start event told us about the current request. */
export interface StreamMeta {
  model: string;
  provider: string;
  /** The user's transcript scope ("Last 5 min"), null for the action default. */
  scopeLabel: string | null;
  /** Transcript lines sent: new lines on the Claude session path, lines in the window otherwise. */
  newLines: number | null;
  /** The Claude session that answers; null on the stateless path. */
  sessionKey: string | null;
}

/** Optional start-event details for `startStream`. */
export interface StreamStartDetails extends Partial<Omit<StreamMeta, "model" | "provider">> {
  requestId?: string | null;
}

/** One request of the meeting, known from the moment it was asked: its card exists before its answer. */
export interface RequestRecord {
  requestId: string;
  mode: IntelligenceMode;
  questionId?: string;
  /** What the user typed or picked to ask about. */
  text?: string;
  at: number;
  /** Why the stream broke before any words arrived. */
  error?: string;
}

interface StreamState {
  // Current stream
  isStreaming: boolean;
  currentContent: string;
  _rawContent: string; // unfiltered content (includes <think> tags)
  currentMode: IntelligenceMode | null;
  currentModel: string;
  currentProvider: string;
  currentSources: StreamSource[];
  /** What the answer is doing with your sources, oldest first. */
  currentActivity: SourceActivity[];
  /** Notes and tools the answer used so far, one chip each. */
  currentChips: SourceChip[];
  /** Quiet lines about sources that were not used, or only partly. */
  currentNotices: string[];
  error: string | null;
  latencyMs: number | null;

  // Progress of the current request
  phase: StreamPhase;
  /** Epoch ms the user acted (or the stream started, when not user-invoked). */
  requestStartedAt: number | null;
  /** Epoch ms the first visible words arrived. */
  firstTokenAt: number | null;
  streamMeta: StreamMeta | null;
  /** Request id of the user action awaiting its start event. */
  pendingRequestId: string | null;
  /** Request id of the answer streaming now (null when idle or unknown). */
  streamRequestId: string | null;
  /** The pills the user asked this request with (null for an answer that may not use sources). */
  requestSources: SourceToggles | null;
  /** The transcript lines the user picked for this request (null when none). */
  requestAbout: SelectionAbout | null;

  /** Id of the history entry shown as "Current" (null while streaming / none). */
  currentId: string | null;
  /** Every answer of the meeting (newest first, capped). */
  responseHistory: AIResponse[];
  /** Every request of the meeting, oldest first. */
  requests: RequestRecord[];

  /** Start times of the previous user requests in this meeting (for "since last …" scopes). */
  lastUserRequest: LastUserRequests;

  // Actions
  setStreaming: (streaming: boolean) => void;
  appendToken: (token: string) => void;
  /** A user action was invoked: show "Sending…" until its start event. No-op while streaming. */
  setPending: (
    mode: IntelligenceMode | string,
    requestId: string,
    sources?: SourceToggles,
    about?: SelectionAbout,
    ask?: Pick<RequestRecord, "questionId" | "text">,
  ) => void;
  /** The pending action failed before starting (only clears that request). */
  clearPending: (requestId: string) => void;
  /** Whether `requestId` is the request being sent or streamed now. */
  isRunning: (requestId: string) => boolean;
  setPhase: (phase: StreamPhase) => void;
  startStream: (mode: IntelligenceMode, model: string, provider: string, details?: StreamStartDetails) => void;
  setSources: (sources: StreamSource[]) => void;
  /**
   * A line about the sources of request `requestId`. It can arrive before that
   * request's `llm_stream_start`: it waits by request id until the stream starts.
   */
  addActivity: (requestId: string | null, activity: SourceActivity) => void;
  endStream: (latencyMs: number) => void;
  setError: (error: string | null) => void;
  clearCurrent: () => void;
  recordUserRequest: (mode: string, at: number) => void;
  /** Meeting start: forget the previous meeting's answers, requests and request times. */
  resetForMeeting: () => void;
}

const IDLE_PROGRESS = {
  phase: "idle" as StreamPhase,
  requestStartedAt: null,
  firstTokenAt: null,
  streamMeta: null,
  pendingRequestId: null,
  streamRequestId: null,
  requestSources: null,
  requestAbout: null,
};

/** A click can wait for the preceding answer to release the foreground slot. */
const waitingClicks = new Map<string, { at: number; sources?: SourceToggles | null; about?: SelectionAbout | null }>();

/** Activity that arrived before its request's stream started, by request id. */
const earlyActivity = new Map<string, SourceActivity[]>();
const EARLY_ACTIVITY_KEPT = 16;

type ActivityState = Pick<StreamState, "currentActivity" | "currentChips" | "currentNotices">;
const NO_ACTIVITY: ActivityState = { currentActivity: [], currentChips: [], currentNotices: [] };

/** `state` with `activity` taken in: a notice is a quiet line, anything else an activity line (and its chip). */
function withActivity(state: ActivityState, activity: SourceActivity): ActivityState {
  if (activity.kind === "notice") {
    const { currentActivity, currentChips, currentNotices } = state;
    if (currentNotices.includes(activity.label)) return { currentActivity, currentChips, currentNotices };
    return { currentActivity, currentChips, currentNotices: [...currentNotices, activity.label] };
  }
  return {
    // A chip-only activity adds no line: its line was shown when the call started.
    currentActivity: activity.chip_only ? state.currentActivity : [...state.currentActivity, activity],
    currentChips: activity.chip ? dedupeChips([...state.currentChips, activity.chip]) : state.currentChips,
    currentNotices: state.currentNotices,
  };
}

/** `requests` with this one added, unless it is already known. */
function withRequest(requests: RequestRecord[], request: Omit<RequestRecord, "at">): RequestRecord[] {
  if (requests.some((r) => r.requestId === request.requestId)) return requests;
  return [...requests, { ...request, at: Date.now() }];
}

export const useStreamStore = create<StreamState>((set, get) => ({
  isStreaming: false,
  currentContent: "",
  _rawContent: "",
  currentMode: null,
  currentModel: "",
  currentProvider: "",
  currentSources: [],
  ...NO_ACTIVITY,
  error: null,
  latencyMs: null,
  ...IDLE_PROGRESS,
  currentId: null,
  responseHistory: [],
  requests: [],
  lastUserRequest: NO_USER_REQUESTS,

  setStreaming: (streaming) => set({ isStreaming: streaming }),

  appendToken: (token) =>
    set((state) => {
      const raw = state._rawContent + token;
      const content = stripThinkTags(raw);
      const progress: Partial<StreamState> = {};
      if (state.firstTokenAt === null && content.trim().length > 0) {
        progress.firstTokenAt = Date.now();
        progress.phase = "writing";
      } else if (state.firstTokenAt === null && raw.trim().length > 0) {
        // Only <think> content so far.
        progress.phase = "thinking";
      }
      return { _rawContent: raw, currentContent: content, ...progress };
    }),

  setPending: (mode, requestId, sources, about, ask) => {
    set(({ requests }) => ({ requests: withRequest(requests, { requestId, mode: mode as IntelligenceMode, ...ask }) }));
    // A priority request waits for the preceding stream to release the slot.
    // Keep its metadata without replacing the displayed answer.
    if (get().isStreaming || get().phase === "sending") {
      waitingClicks.set(requestId, { at: Date.now(), sources, about });
      return;
    }
    set({
      phase: "sending",
      pendingRequestId: requestId,
      requestSources: sources ?? null,
      requestAbout: about ?? null,
      requestStartedAt: Date.now(),
      firstTokenAt: null,
      streamMeta: null,
      currentMode: mode as IntelligenceMode,
      currentContent: "",
      _rawContent: "",
      currentSources: [],
      ...NO_ACTIVITY,
      currentId: null,
      error: null,
    });
  },

  clearPending: (requestId) => {
    waitingClicks.delete(requestId);
    if (get().pendingRequestId !== requestId) return;
    set({ ...IDLE_PROGRESS, currentMode: get().isStreaming ? get().currentMode : null });
  },

  isRunning: (requestId) => {
    const state = get();
    return state.pendingRequestId === requestId || (state.isStreaming && state.streamRequestId === requestId);
  },

  setPhase: (phase) => set({ phase }),

  startStream: (mode, model, provider, details = {}) => {
    const state = get();
    const fromClick =
      state.pendingRequestId !== null &&
      state.requestStartedAt !== null &&
      (details.requestId == null || details.requestId === state.pendingRequestId);
    const waiting = details.requestId ? waitingClicks.get(details.requestId) : undefined;
    if (details.requestId) waitingClicks.delete(details.requestId);
    if (!fromClick && state.pendingRequestId && state.requestStartedAt !== null) {
      waitingClicks.set(state.pendingRequestId, {
        at: state.requestStartedAt, sources: state.requestSources, about: state.requestAbout,
      });
    }
    // Lines about the sources that came before the start belong to this stream.
    const early = details.requestId ? earlyActivity.get(details.requestId) ?? [] : [];
    if (details.requestId) earlyActivity.delete(details.requestId);
    let activity: ActivityState = NO_ACTIVITY;
    for (const a of early) activity = withActivity(activity, a);
    set({
      requests: details.requestId
        ? withRequest(state.requests, { requestId: details.requestId, mode })
        : state.requests,
      isStreaming: true,
      currentContent: "",
      _rawContent: "",
      currentMode: mode,
      currentModel: model,
      currentProvider: provider,
      currentSources: [],
      ...activity,
      error: null,
      latencyMs: null,
      phase: "waiting",
      requestStartedAt: fromClick ? state.requestStartedAt : waiting?.at ?? Date.now(),
      requestSources: fromClick ? state.requestSources : waiting?.sources ?? null,
      requestAbout: fromClick ? state.requestAbout : waiting?.about ?? null,
      firstTokenAt: null,
      pendingRequestId: null,
      streamRequestId: details.requestId ?? null,
      currentId: null,
      streamMeta: {
        model,
        provider,
        scopeLabel: details.scopeLabel ?? null,
        newLines: details.newLines ?? null,
        sessionKey: details.sessionKey ?? null,
      },
    });
  },

  setSources: (sources) => set({ currentSources: sources }),

  addActivity: (requestId, activity) => {
    if (!requestId) return;
    const state = get();
    if (state.isStreaming && state.streamRequestId === requestId) {
      set(withActivity(state, activity));
      return;
    }
    // Its stream has not started (or is not this window's): hold it by request id.
    const held = earlyActivity.get(requestId) ?? [];
    earlyActivity.delete(requestId);
    earlyActivity.set(requestId, [...held, activity]);
    while (earlyActivity.size > EARLY_ACTIVITY_KEPT) {
      const oldest = earlyActivity.keys().next().value;
      if (oldest === undefined) break;
      earlyActivity.delete(oldest);
    }
  },

  endStream: (latencyMs) => {
    const state = get();
    // Strip <think> tags from the final stored content
    const content = stripThinkTags(state._rawContent);
    const now = Date.now();
    const started = state.requestStartedAt;
    const response: AIResponse = {
      id: crypto.randomUUID(),
      request_id: state.streamRequestId ?? undefined,
      content,
      mode: state.currentMode!,
      timestamp: now,
      pinned: false,
      model: state.currentModel,
      provider: state.currentProvider,
      latency_ms: latencyMs,
      sources: state.currentSources.length > 0 ? state.currentSources : undefined,
      source_chips: state.currentChips.length > 0 ? dedupeChips(state.currentChips) : undefined,
      source_notices: state.currentNotices.length > 0 ? state.currentNotices : undefined,
      total_ms: started !== null ? now - started : latencyMs,
      first_token_ms: started !== null && state.firstTokenAt !== null ? state.firstTokenAt - started : undefined,
      scope_label: state.streamMeta?.scopeLabel ?? null,
      ...(state.requestAbout ? { about: state.requestAbout } : {}),
    };
    // A stream stopped before any words is nothing to keep.
    const keep = content.trim().length > 0;

    set((s) => ({
      isStreaming: false,
      currentContent: content,
      latencyMs,
      ...IDLE_PROGRESS,
      currentId: keep ? response.id : null,
      responseHistory: keep ? [response, ...s.responseHistory].slice(0, RESPONSE_HISTORY_CAP) : s.responseHistory,
    }));
  },

  setError: (error) => {
    const { isStreaming, _rawContent, endStream, streamRequestId, pendingRequestId } = get();
    // Words already shown are kept as an answer; its attempt says why it stopped.
    if (error && isStreaming && stripThinkTags(_rawContent).trim()) {
      endStream(0);
      return;
    }
    const failed = streamRequestId ?? pendingRequestId;
    set(({ requests }) => ({
      error,
      isStreaming: false,
      ...IDLE_PROGRESS,
      requests: error ? requests.map((r) => (r.requestId === failed ? { ...r, error } : r)) : requests,
    }));
  },
  clearCurrent: () =>
    set({
      currentContent: "",
      _rawContent: "",
      currentMode: null,
      currentModel: "",
      currentProvider: "",
      currentSources: [],
      ...NO_ACTIVITY,
      error: null,
      latencyMs: null,
      currentId: null,
      ...IDLE_PROGRESS,
    }),

  recordUserRequest: (mode, at) =>
    set((state) => ({
      lastUserRequest: {
        anyAt: at,
        byMode: { ...state.lastUserRequest.byMode, [mode]: at },
      },
    })),

  resetForMeeting: () => {
    earlyActivity.clear();
    waitingClicks.clear();
    get().clearCurrent();
    set({ isStreaming: false, responseHistory: [], requests: [], lastUserRequest: NO_USER_REQUESTS });
  },
}));
