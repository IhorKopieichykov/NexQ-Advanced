import { describe, expect, it } from "vitest";
import { buildFeed, type FeedInput } from "./answerFeed";
import type { AIResponse, LiveAnswerEvent, LiveQuestion } from "./types";

const question = (id: string, asked_ms: number): LiveQuestion => ({ id, asked_ms, text: `${id}?` });
const response = (requestId: string, content: string, timestamp = 1): AIResponse =>
  ({ id: `id-${requestId}`, request_id: requestId, content, mode: "Assist", timestamp, pinned: false, model: "m", provider: "p", latency_ms: 1 });
const finished = (requestId: string, questionId: string | null, status: LiveAnswerEvent["status"]): LiveAnswerEvent =>
  ({ meeting_id: "m", request_id: requestId, question_id: questionId, automatic: true, status, error: null });

const feed = (input: Partial<FeedInput>) => buildFeed({
  questions: [], requests: [], answers: [], queue: null, responses: [],
  running: [], ...input,
});

describe("buildFeed", () => {
  it("orders questions and actions by the time they appeared", () => {
    const cards = feed({
      questions: [question("late", 30), question("early", 10)],
      requests: [{ requestId: "r1", mode: "Shorten", at: 20 }],
      responses: [response("r1", "short")],
    });
    expect(cards.map((c) => c.key)).toEqual(["q:early", "r:r1", "q:late"]);
    expect(cards[1]).toMatchObject({ mode: "Shorten", status: "Answered" });
  });

  it("keeps every attempt of a question on its one card", () => {
    const [card, ...rest] = feed({
      questions: [question("a", 1)],
      requests: [{ requestId: "r2", mode: "Assist", questionId: "a", at: 5 }],
      answers: [finished("r1", "a", "Cancelled")],
      responses: [response("r1", "half")],
      running: ["r2"],
    });
    expect(rest).toEqual([]);
    expect(card.attempts.map((a) => a.status)).toEqual(["Cancelled", "Generating"]);
    expect(card.status).toBe("Generating");
  });

  it("numbers the waiting questions in queue order, not card order", () => {
    const cards = feed({
      questions: [question("a", 1), question("b", 2)],
      queue: {
        meeting_id: "m", classifier_down: false,
        active: null,
        questions: [question("a", 1), question("b", 2)],
        waiting: ["b", "a"],
      },
    });
    expect(cards.map((c) => [c.status, c.queuePosition])).toEqual([["Queued", 2], ["Queued", 1]]);
  });

  it("puts the queue's active request on its question before the stream starts", () => {
    const [card] = feed({
      questions: [question("a", 1)],
      queue: { meeting_id: "m", classifier_down: false, questions: [question("a", 1)], waiting: [], active: { question_id: "a", request_id: "r1", automatic: true } },
    });
    expect(card.status).toBe("Generating");
    expect(card.attempts).toMatchObject([{ running: true, automatic: true }]);
  });

  it("shows several answers on their way, each on its own card", () => {
    const cards = feed({
      questions: [question("a", 1), question("b", 2)],
      requests: [{ requestId: "r1", mode: "Assist", questionId: "a", at: 3 }, { requestId: "r2", mode: "Assist", questionId: "b", at: 4 }],
      running: ["r1", "r2"],
    });
    expect(cards.map((c) => [c.status, c.attempts.map((a) => [a.requestId, a.automatic])])).toEqual([
      ["Generating", [["r1", false]]],
      ["Generating", [["r2", false]]],
    ]);
  });

  it("shows no card for a click that led to nothing", () => {
    expect(feed({ requests: [{ requestId: "r1", mode: "Recap", at: 1 }] })).toEqual([]);
  });

  it("shows a failed action with its reason", () => {
    const [card] = feed({ requests: [{ requestId: "r1", mode: "Recap", at: 1, error: "boom" }] });
    expect(card).toMatchObject({ status: "Failed", attempts: [{ error: "boom" }] });
  });
});
