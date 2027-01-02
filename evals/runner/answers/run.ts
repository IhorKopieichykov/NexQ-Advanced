import { hash, type Result, type Run } from "../run.ts";
import type { AnswerCase, Excerpt } from "./cases.ts";
import type { Verdict } from "./judge.ts";

/** What the bridge tells about an answer. */
export interface Answered {
  system: string;
  user: string;
  text: string;
  /** Cut at the most tokens an answer may have. */
  truncated: boolean;
  first_token_ms: number | null;
  took_ms: number;
  tokens: { input: number; output: number };
}

export interface AnswerResult extends Result {
  case: AnswerCase;
  /** With its length, the marker left out. */
  reply: (Answered & { words: number }) | null;
  /** By the name of the question; `null` until the judge has spoken. */
  verdicts: Record<string, Verdict> | null;
}

export interface AnswersRun extends Run<AnswerResult> {
  /** After this a meeting stops an answer. */
  time_limit_ms: number;
}

/** Changes when the case asks or expects something else, not with its tags. */
export function caseHash({ category, talk, question, excerpts, earlier_answers, expect }: AnswerCase, texts: Record<string, Excerpt>): string {
  const lines = talk.map(({ who, ago, text }) => [who, ago, text]);
  const earlier = earlier_answers.map(({ question, answer }) => [question, answer]);
  const found = excerpts.map((name) => [texts[name].source, texts[name].text]);
  return hash([category, lines, question, found, earlier, expect.marker, expect.must_say, expect.must_not]);
}
