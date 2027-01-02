// What the cases of every block must have. Each block adds checks of its own.

import type { Case } from "./cases.ts";

const FIELDS = ["id", "set", "lang", "tags", "talk", "expect"];
const SETS = ["work", "control"];
const LANGUAGES = ["en", "ru", "uk"];

export const isText = (value: unknown): value is string => typeof value === "string" && value.trim() !== "";
export const isTexts = (value: unknown): value is string[] => Array.isArray(value) && value.every(isText);

/** Notes down the problem when something does not hold. */
export type Check = (holds: boolean, problem: string) => void;

function checkCase(one: Case & { expect?: object }, fields: string[], expectFields: string[], check: Check): void {
  const unknown = (value: object | undefined, known: string[]) => Object.keys(value ?? {}).filter((field) => !known.includes(field));
  const extra = [...unknown(one, [...FIELDS, ...fields]), ...unknown(one.expect, expectFields).map((field) => `expect.${field}`)];
  check(extra.length === 0, `unknown field ${extra.join(", ")}`);
  check(SETS.includes(one.set), `set must be ${SETS.join(" or ")}`);
  check(LANGUAGES.includes(one.lang), `lang must be one of ${LANGUAGES.join(", ")}`);
  check(isTexts(one.tags), "tags must be a list of words");
  if (!Array.isArray(one.talk)) return check(false, "talk must be a list");
  for (const [index, line] of one.talk.entries()) {
    const right = ["you", "them"].includes(line?.who) && Number.isInteger(line.ago) && line.ago >= 0 && isText(line.text);
    check(right, `talk line ${index + 1} needs who (you or them), ago (whole seconds) and text`);
  }
  check(one.talk.every((line, index) => index === 0 || line?.ago <= one.talk[index - 1]?.ago), "talk must go from the oldest line to the newest");
}

interface Rules<One> {
  /** The fields of this block beside those of every case. */
  fields: string[];
  expectFields: string[];
  checkOwn: (one: One, check: Check) => void;
  /** What makes two cases the same question, beside the talk. */
  question: (one: One) => unknown[];
}

/** What is wrong with the cases, one line for each problem. */
export function problemsIn<One extends Case>(cases: One[], { fields, expectFields, checkOwn, question }: Rules<One>): string[] {
  const seen = new Set<string>();
  const questions = new Map<string, string>();
  return cases.flatMap((one, index) => {
    const name = isText(one.id) ? one.id : `case ${index + 1}`;
    const problems: string[] = [];
    const check: Check = (holds, problem) => {
      if (!holds) problems.push(problem);
    };
    checkCase(one, fields, expectFields, check);
    checkOwn(one, check);
    check(isText(one.id), "id is missing");
    check(!seen.has(one.id), "this id is used twice");
    seen.add(one.id);
    const lines = Array.isArray(one.talk) ? one.talk.map((line) => [line?.who, line?.text]) : [];
    const asked = JSON.stringify([lines, ...question(one)]);
    check(!questions.has(asked), `asks the same as ${questions.get(asked)}`);
    if (!questions.has(asked)) questions.set(asked, name);
    return problems.map((problem) => `${name}: ${problem}`);
  });
}
