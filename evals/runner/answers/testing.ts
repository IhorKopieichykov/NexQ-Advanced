// Made-up runs for the unit tests.

import type { AnswerCase } from "./cases.ts";
import type { Criteria } from "./criteria.ts";
import type { AnswerResult, AnswersRun } from "./run.ts";

export const CRITERIA: Criteria = {
  about: "Read this first.",
  criteria: {
    invented: { good: "no", question: "Is anything made up?" },
    on_topic: { good: "yes", question: "Does it answer the question?" },
  },
  must_say: "Does it say this?",
  must_not: "Does it do this?",
};

interface Said {
  id?: string;
  set?: AnswerCase["set"];
  question?: string;
  attempt?: number;
  text?: string;
  /** The checks that failed. */
  failed?: string[];
  prompt?: string;
}

/** A judged answer, right unless told otherwise. */
export function anAnswer({ id = "a", set = "work", question = "How?", attempt = 1, text = "I used a queue.", failed = [], prompt = "p" }: Said = {}): AnswerResult {
  const expect = { marker: "none" as const, must_say: ["names a queue"], must_not: [] };
  const names = new Set(["marker", "form", "invented", ...failed]);
  return {
    case: { id, set, lang: "en", tags: [], talk: [], category: "system_design", question, excerpts: [], earlier_answers: [], expect },
    case_hash: "h",
    attempt,
    reply: { system: prompt, user: "u", text, truncated: false, first_token_ms: 100, took_ms: 1000, tokens: { input: 10, output: 5 }, words: 4 },
    error: null,
    checks: Object.fromEntries([...names].map((name) => [name, { pass: !failed.includes(name), reason: `about ${name}` }])),
    verdicts: {},
  };
}

/** The same question three times; each list has the checks that failed. */
export const threeTimes = (failed: string[][], said: Said = {}): AnswerResult[] => failed.map((one, index) => anAnswer({ ...said, attempt: index + 1, failed: one }));

export function aRun(results: AnswerResult[], change: Partial<AnswersRun> = {}): AnswersRun {
  return {
    started_at: "2027-01-02",
    code: { commit: "1", uncommitted_changes: false },
    options: { block: "answers", repeat: 3 },
    model: { name: "small", model: { provider: "lm_studio", model: "small" } },
    time_limit_ms: 10_000,
    hashes: { prompt: "p", cases: "c" },
    criteria: "k",
    results,
    ...change,
  };
}
