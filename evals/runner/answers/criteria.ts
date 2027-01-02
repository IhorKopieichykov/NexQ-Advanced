// The questions of the judge: those for every answer and those of the case.

import { hash } from "../run.ts";
import type { AnswerCase } from "./cases.ts";

type YesNo = "yes" | "no";

interface Criterion {
  /** The verdict of a good answer. */
  good: YesNo;
  question: string;
}

export interface Criteria {
  about: string;
  criteria: Record<string, Criterion>;
  must_say: string;
  must_not: string;
}

/** Verdicts by other criteria cannot be compared. */
export const criteriaHash = (criteria: Criteria): string => hash(criteria);

export interface Question {
  /** The check it belongs to. */
  check: string;
  good: YesNo;
  text: string;
}

/** What the judge is asked about an answer to this case, by a short name. */
export function questionsFor({ expect }: AnswerCase, { criteria, must_say, must_not }: Criteria): Record<string, Question> {
  const own = (check: string, good: YesNo, ask: string, texts: string[]) =>
    texts.map((text, index): [string, Question] => [`${check}_${index + 1}`, { check, good, text: `${ask} ${text}` }]);
  return Object.fromEntries([
    ...Object.entries(criteria).map(([name, { good, question }]): [string, Question] => [name, { check: name, good, text: question }]),
    ...own("must_say", "yes", must_say, expect.must_say),
    ...own("must_not", "no", must_not, expect.must_not),
  ]);
}
