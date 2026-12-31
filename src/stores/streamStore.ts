import { create } from "zustand";
import type { AIResponse, IntelligenceMode, SelectionAbout, SourceActivity, SourceChip, SourceToggles, StreamSource } from "../lib/types";
import { dedupeChips } from "../lib/sourceChips";
import { stripThinkTags } from "../lib/utils";
import { NO_USER_REQUESTS, type LastUserRequests } from "../lib/contextScope";

/** Every answer of the meeting is kept, up to this many (newest first). */
export const RESPONSE_HISTORY_CAP = 100;

/**
 * Where a request on its way is:
 * - `sending`: the user acted, no `llm_stream_start` yet
 * - `waiting`: started, no tokens yet
 * - `thinking`: the model is reasoning (backend thinking event, or <think> tokens)
 * - `writing`: visible words are arriving
 */
export type StreamPhase = "sending" | "waiting" | "thinking" | "writing";

/** What the start event told us about a request. */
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

/** The start of a stream; what is left out is unknown. */
export type StreamStart = Pick<StreamMeta, "model" | "provider"> & Partial<StreamMeta> & { mode: IntelligenceMode };

/** An answer on its way. Every one has its own: answers never share a field. */
export interface LiveAnswer {
  mode: IntelligenceMode;
  phase: StreamPhase;
  /** Epoch ms the user acted (or the stream started, when not user-invoked). */
  startedAt: number;
  /** Epoch ms the first visible words arrived. */
  firstTokenAt: number | null;
  content: string;
  /** `content` with its <think> tags. */
  raw: string;
  /** Null until the stream starts. */
  meta: StreamMeta | null;
  sources: StreamSource[];
  /** What the answer is doing with your sources, oldest first. */
  activity: SourceActivity[];
  /** Notes and tools the answer used so far, one chip each. */
  chips: SourceChip[];
  /** Quiet lines about sources that were not used, or only partly. */
  notices: string[];
  /** The pills the user asked this request with (null for an answer that may not use sources). */
  askedSources: SourceToggles | null;
  /** The transcript lines the user picked for this request (null when none). */
  about: SelectionAbout | null;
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
  /** Ids of the answers on their way, in the order they were asked. Unlike `live` it stays the same while words arrive. */
  running: string[];
  /** Those answers, by request id. */
  live: Record<string, LiveAnswer>;
  /** How long the last finished answer took, and its first words. */
  lastAnswer: { latencyMs: number; firstTokenMs: number | null } | null;
  /** Every answer of the meeting (newest first, capped). */
  responseHistory: AIResponse[];
  /** Every request of the meeting, oldest first. */
  requests: RequestRecord[];
  /** Start times of the previous user requests in this meeting (for "since last …" scopes). */
  lastUserRequest: LastUserRequests;

  // Everything about an answer goes by its request id, and does nothing for one that is not on its way.
  /** A user action was invoked: "Sending…" until its start event. */
  setPending: (
    mode: IntelligenceMode | string,
    requestId: string,
    sources?: SourceToggles,
    about?: SelectionAbout,
    ask?: Pick<RequestRecord, "questionId" | "text">,
  ) => void;
  /** The action ended without a stream. */
  clearPending: (requestId: string) => void;
  startStream: (requestId: string, start: StreamStart) => void;
  appendToken: (requestId: string, token: string) => void;
  /** The model is reasoning, which matters until its first words. */
  setThinking: (requestId: string) => void;
  setSources: (requestId: string, sources: StreamSource[]) => void;
  /** A line about the sources. It can arrive before the stream of an automatic answer: it waits for it by request id. */
  addActivity: (requestId: string | null, activity: SourceActivity) => void;
  /** `firstTokenMs` as the backend measured it. */
  endStream: (requestId: string, latencyMs: number, firstTokenMs?: number | null) => void;
  /** The stream broke. Words already shown are kept as an answer; its attempt says why it stopped. */
  failStream: (requestId: string, error: string) => void;
  recordUserRequest: (mode: string, at: number) => void;
  /** Meeting start and end: forget the meeting's answers, requests and request times. */
  resetForMeeting: () => void;
}

/** Whether an answer is being written, not only sent. */
export const isAnswering = ({ running, live }: StreamState): boolean => running.some((id) => live[id].phase !== "sending");

/** Whether anything is on its way. */
export const isBusy = ({ running }: StreamState): boolean => running.length > 0;

/** The answer to name where there is room for one: the first that was started, else the first sent. */
export function currentRequestId({ running, live }: StreamState): string | null {
  return running.find((id) => live[id].phase !== "sending") ?? running[0] ?? null;
}

export function currentAnswer(state: StreamState): LiveAnswer | null {
  const id = currentRequestId(state);
  return id ? state.live[id] : null;
}

function newAnswer(mode: IntelligenceMode): LiveAnswer {
  return {
    mode, phase: "sending", startedAt: Date.now(), firstTokenAt: null, content: "", raw: "", meta: null,
    sources: [], activity: [], chips: [], notices: [], askedSources: null, about: null,
  };
}

/** Activity that arrived before its request was known, by request id. */
const earlyActivity = new Map<string, SourceActivity[]>();
const EARLY_ACTIVITY_KEPT = 16;

/** `answer` with `activity` taken in: a notice is a quiet line, anything else an activity line (and its chip). */
function withActivity(answer: LiveAnswer, activity: SourceActivity): LiveAnswer {
  if (activity.kind === "notice") {
    return answer.notices.includes(activity.label) ? answer : { ...answer, notices: [...answer.notices, activity.label] };
  }
  return {
    ...answer,
    // A chip-only activity adds no line: its line was shown when the call started.
    activity: activity.chip_only ? answer.activity : [...answer.activity, activity],
    chips: activity.chip ? dedupeChips([...answer.chips, activity.chip]) : answer.chips,
  };
}

/** `requests` with this one added, unless it is already known. */
function withRequest(requests: RequestRecord[], request: Omit<RequestRecord, "at">): RequestRecord[] {
  if (requests.some((r) => r.requestId === request.requestId)) return requests;
  return [...requests, { ...request, at: Date.now() }];
}

/** The state with this answer on its way. */
function withAnswer({ running, live }: StreamState, requestId: string, answer: LiveAnswer): Pick<StreamState, "running" | "live"> {
  return { running: live[requestId] ? running : [...running, requestId], live: { ...live, [requestId]: answer } };
}

function withoutAnswer({ running, live }: StreamState, requestId: string): Pick<StreamState, "running" | "live"> {
  const { [requestId]: _ended, ...others } = live;
  return { running: running.filter((id) => id !== requestId), live: others };
}

const NO_ANSWERS = { running: [], live: {}, lastAnswer: null, responseHistory: [], requests: [], lastUserRequest: NO_USER_REQUESTS };

export const useStreamStore = create<StreamState>((set, get) => {
  /** Changes one answer and leaves the others as they are. */
  const change = (requestId: string, to: (answer: LiveAnswer) => LiveAnswer) =>
    set((state) => {
      const answer = state.live[requestId];
      return answer ? withAnswer(state, requestId, to(answer)) : state;
    });

  return {
    ...NO_ANSWERS,

    setPending: (mode, requestId, sources, about, ask) =>
      set((state) => ({
        ...withAnswer(state, requestId, {
          ...newAnswer(mode as IntelligenceMode), askedSources: sources ?? null, about: about ?? null,
        }),
        requests: withRequest(state.requests, { requestId, mode: mode as IntelligenceMode, ...ask }),
      })),

    clearPending: (requestId) =>
      set((state) => (state.live[requestId]?.phase === "sending" ? withoutAnswer(state, requestId) : state)),

    startStream: (requestId, { mode, model, provider, scopeLabel = null, newLines = null, sessionKey = null }) => {
      const early = earlyActivity.get(requestId) ?? [];
      earlyActivity.delete(requestId);
      set((state) => ({
        ...withAnswer(state, requestId, {
          ...early.reduce(withActivity, state.live[requestId] ?? newAnswer(mode)),
          mode,
          phase: "waiting",
          meta: { model, provider, scopeLabel, newLines, sessionKey },
        }),
        requests: withRequest(state.requests, { requestId, mode }),
      }));
    },

    appendToken: (requestId, token) =>
      change(requestId, (answer) => {
        const raw = answer.raw + token;
        const content = stripThinkTags(raw);
        const written = { ...answer, raw, content };
        if (answer.firstTokenAt !== null) return written;
        if (content.trim()) return { ...written, firstTokenAt: Date.now(), phase: "writing" };
        // Only <think> content so far.
        return raw.trim() ? { ...written, phase: "thinking" } : written;
      }),

    setThinking: (requestId) =>
      change(requestId, (answer) => (answer.firstTokenAt === null ? { ...answer, phase: "thinking" } : answer)),

    setSources: (requestId, sources) => change(requestId, (answer) => ({ ...answer, sources })),

    addActivity: (requestId, activity) => {
      if (!requestId) return;
      if (get().live[requestId]) {
        change(requestId, (answer) => withActivity(answer, activity));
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

    endStream: (requestId, latencyMs, firstTokenMs) =>
      set((state) => {
        const answer = state.live[requestId];
        if (!answer) return state;
        const now = Date.now();
        const firstWords = answer.firstTokenAt === null ? undefined : answer.firstTokenAt - answer.startedAt;
        const response: AIResponse = {
          id: crypto.randomUUID(),
          request_id: requestId,
          content: answer.content,
          mode: answer.mode,
          timestamp: now,
          pinned: false,
          model: answer.meta?.model ?? "",
          provider: answer.meta?.provider ?? "",
          latency_ms: latencyMs,
          sources: answer.sources.length > 0 ? answer.sources : undefined,
          source_chips: answer.chips.length > 0 ? answer.chips : undefined,
          source_notices: answer.notices.length > 0 ? answer.notices : undefined,
          total_ms: now - answer.startedAt,
          first_token_ms: firstWords,
          scope_label: answer.meta?.scopeLabel ?? null,
          ...(answer.about ? { about: answer.about } : {}),
        };
        return {
          ...withoutAnswer(state, requestId),
          lastAnswer: { latencyMs, firstTokenMs: firstTokenMs ?? firstWords ?? null },
          // A stream stopped before any words is nothing to keep.
          responseHistory: answer.content.trim()
            ? [response, ...state.responseHistory].slice(0, RESPONSE_HISTORY_CAP)
            : state.responseHistory,
        };
      }),

    failStream: (requestId, error) => {
      const answer = get().live[requestId];
      if (!answer) return;
      if (answer.content.trim()) {
        get().endStream(requestId, 0);
        return;
      }
      set((state) => ({
        ...withoutAnswer(state, requestId),
        requests: state.requests.map((r) => (r.requestId === requestId ? { ...r, error } : r)),
      }));
    },

    recordUserRequest: (mode, at) =>
      set((state) => ({
        lastUserRequest: {
          anyAt: at,
          byMode: { ...state.lastUserRequest.byMode, [mode]: at },
        },
      })),

    resetForMeeting: () => {
      earlyActivity.clear();
      set(NO_ANSWERS);
    },
  };
});
