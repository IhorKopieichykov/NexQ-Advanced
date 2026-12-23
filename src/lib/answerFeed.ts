// The overlay's feed: one card per question (with every attempt to answer it) and
// one per action that answers no question, oldest first.

import type { TrackedQuestion } from "../stores/questionStore";
import type { RequestRecord } from "../stores/streamStore";
import type { AIResponse, IntelligenceMode, LiveAnswerEvent, LiveQuestionQueue, QuestionStatus } from "./types";

export interface FeedAttempt {
  requestId?: string;
  response?: AIResponse;
  status?: QuestionStatus;
  error?: LiveAnswerEvent["error"] | string;
  /** Being asked or streamed now. */
  running: boolean;
}

export interface FeedCard {
  key: string;
  at: number;
  question?: TrackedQuestion;
  mode: IntelligenceMode;
  /** What the user asked, on an action card. */
  text?: string;
  attempts: FeedAttempt[];
  status?: QuestionStatus;
  /** 1-based place among the waiting questions. */
  queuePosition?: number;
}

export interface FeedInput {
  questions: TrackedQuestion[];
  requests: RequestRecord[];
  answers: LiveAnswerEvent[];
  queue: LiveQuestionQueue | null;
  responses: AIResponse[];
  /** The stream store's current request, sent or streaming. */
  isStreaming: boolean;
  streamRequestId: string | null;
  pendingRequestId: string | null;
  currentMode: IntelligenceMode | null;
}

/** The key of a stream that carries no request id (the demo). */
export const UNNAMED_STREAM_KEY = "stream";

export function buildFeed(input: FeedInput): FeedCard[] {
  const { questions, requests, answers, queue, responses, isStreaming, streamRequestId, pendingRequestId } = input;
  const records = new Map(requests.map((r) => [r.requestId, r]));
  const finished = new Map(answers.map((a) => [a.request_id, a]));
  const answered = new Map(responses.flatMap((r) => (r.request_id ? [[r.request_id, r] as const] : [])));
  const active = queue?.active ?? null;

  const cards = new Map<string, FeedCard>();
  const questionCards = new Map<string, FeedCard>();
  for (const question of questions) {
    const card: FeedCard = { key: `q:${question.id}`, at: question.addedAt, question, mode: "Assist", attempts: [] };
    cards.set(card.key, card);
    questionCards.set(question.id, card);
  }

  // Finished attempts in the order they ended, then the ones still on their way.
  const requestIds = new Set([...finished.keys(), ...records.keys(), ...(active ? [active.request_id] : [])]);
  for (const requestId of requestIds) {
    const record = records.get(requestId);
    const answer = finished.get(requestId);
    const response = answered.get(requestId);
    const running = !response && !answer && (
      active?.request_id === requestId
      || pendingRequestId === requestId
      || (isStreaming && streamRequestId === requestId)
    );
    const error = answer?.error ?? record?.error;
    if (!running && !response && !answer && !error) continue;

    const questionId = record?.questionId ?? answer?.question_id
      ?? (active?.request_id === requestId ? active.question_id : null);
    let card = questionId ? questionCards.get(questionId) : undefined;
    if (!card) {
      const key = `r:${requestId}`;
      card = {
        key, at: record?.at ?? response?.timestamp ?? 0,
        mode: record?.mode ?? response?.mode ?? "Assist", text: record?.text, attempts: [],
      };
      cards.set(key, card);
    }
    const status = running ? "Generating" : answer?.status ?? (error ? "Failed" : "Answered");
    card.attempts.push({ requestId, response, status, error, running });
  }

  for (const response of responses) {
    if (response.request_id && requestIds.has(response.request_id)) continue;
    cards.set(`a:${response.id}`, {
      key: `a:${response.id}`, at: response.timestamp, mode: response.mode,
      attempts: [{ response, status: "Answered", running: false }],
    });
  }
  if (isStreaming && !streamRequestId && input.currentMode) {
    cards.set(UNNAMED_STREAM_KEY, {
      key: UNNAMED_STREAM_KEY, at: Number.MAX_SAFE_INTEGER, mode: input.currentMode,
      attempts: [{ status: "Generating", running: true }],
    });
  }

  for (const card of cards.values()) {
    const waiting = card.question
      ? queue?.questions.findIndex((q) => q.question_id === card.question!.id) ?? -1
      : -1;
    const running = card.attempts.some((a) => a.running)
      || (!!card.question && active?.question_id === card.question.id);
    if (running) card.status = "Generating";
    else if (waiting >= 0) {
      card.status = "Queued";
      card.queuePosition = waiting + 1;
    } else card.status = card.attempts[card.attempts.length - 1]?.status;
  }
  return [...cards.values()].sort((a, b) => a.at - b.at);
}
