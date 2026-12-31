// The overlay's feed: one card per question (with every attempt to answer it) and
// one per action that answers no question, oldest first.

import type { RequestRecord } from "../stores/streamStore";
import type { AIResponse, IntelligenceMode, LiveAnswerEvent, LiveQuestion, LiveQuestionQueue, QuestionStatus } from "./types";

export interface FeedAttempt {
  requestId?: string;
  response?: AIResponse;
  status?: QuestionStatus;
  error?: LiveAnswerEvent["error"] | string;
  /** Being asked or streamed now. */
  running: boolean;
  /** Running, and started by the queue rather than the user. */
  automatic?: boolean;
}

export interface FeedCard {
  key: string;
  at: number;
  question?: LiveQuestion;
  mode: IntelligenceMode;
  /** What the user asked, on an action card. */
  text?: string;
  attempts: FeedAttempt[];
  status?: QuestionStatus;
  /** 1-based place among the waiting questions. */
  queuePosition?: number;
}

export interface FeedInput {
  questions: LiveQuestion[];
  requests: RequestRecord[];
  answers: LiveAnswerEvent[];
  queue: LiveQuestionQueue | null;
  responses: AIResponse[];
  /** The stream store's requests on their way, sent or streaming. */
  running: string[];
}

export function buildFeed(input: FeedInput): FeedCard[] {
  const { questions, requests, answers, queue, responses } = input;
  const records = new Map(requests.map((r) => [r.requestId, r]));
  const finished = new Map(answers.map((a) => [a.request_id, a]));
  const answered = new Map(responses.flatMap((r) => (r.request_id ? [[r.request_id, r] as const] : [])));
  const active = queue?.active ?? null;

  const cards = new Map<string, FeedCard>();
  const questionCards = new Map<string, FeedCard>();
  for (const question of questions) {
    const card: FeedCard = { key: `q:${question.id}`, at: question.asked_ms, question, mode: "Assist", attempts: [] };
    cards.set(card.key, card);
    questionCards.set(question.id, card);
  }

  // Finished attempts in the order they ended, then the ones still on their way.
  const requestIds = new Set([...finished.keys(), ...records.keys(), ...(active ? [active.request_id] : [])]);
  for (const requestId of requestIds) {
    const record = records.get(requestId);
    const answer = finished.get(requestId);
    const response = answered.get(requestId);
    const started = active?.request_id === requestId ? active : null;
    const running = !response && !answer && (!!started || input.running.includes(requestId));
    const error = answer?.error ?? record?.error;
    if (!running && !response && !answer && !error) continue;

    const questionId = record?.questionId ?? answer?.question_id ?? started?.question_id;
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
    card.attempts.push({ requestId, response, status, error, running, automatic: running && !!started?.automatic });
  }

  for (const response of responses) {
    if (response.request_id && requestIds.has(response.request_id)) continue;
    cards.set(`a:${response.id}`, {
      key: `a:${response.id}`, at: response.timestamp, mode: response.mode,
      attempts: [{ response, status: "Answered", running: false }],
    });
  }

  for (const card of cards.values()) {
    const waiting = card.question
      ? queue?.waiting.indexOf(card.question.id) ?? -1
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
