import type { ClassifierCase } from "./cases.ts";

const FIELDS = ["id", "set", "lang", "tags", "talk", "previous", "target", "expect"];
const SETS = ["work", "control"];
const LANGUAGES = ["en", "ru", "uk"];

const isText = (value: unknown): boolean => typeof value === "string" && value.trim() !== "";

function problemsOf(one: ClassifierCase, categories: string[]): string[] {
  const problems: string[] = [];
  const check = (holds: boolean, problem: string) => {
    if (!holds) problems.push(problem);
  };
  const expected = one.expect?.category;
  const unknown = Object.keys(one).filter((field) => !FIELDS.includes(field));

  check(unknown.length === 0, `unknown field ${unknown.join(", ")}`);
  check(SETS.includes(one.set), `set must be ${SETS.join(" or ")}`);
  check(LANGUAGES.includes(one.lang), `lang must be one of ${LANGUAGES.join(", ")}`);
  check(Array.isArray(one.tags) && one.tags.every(isText), "tags must be a list of words");
  check(isText(one.target), "target is missing");
  check(one.previous === null || isText(one.previous), "previous must be a sentence");
  if (Array.isArray(one.talk)) {
    for (const [index, line] of one.talk.entries()) {
      const right = ["you", "them"].includes(line?.who) && Number.isInteger(line.ago) && line.ago >= 0 && isText(line.text);
      check(right, `talk line ${index + 1} needs who (you or them), ago (whole seconds) and text`);
    }
  } else {
    check(false, "talk must be a list");
  }
  if (Array.isArray(expected) && expected.length > 0) {
    for (const name of expected) check(categories.includes(name), `unknown category ${name}`);
  } else {
    check(false, "expect.category must be a list of categories");
  }
  return problems;
}

/** What is wrong with the cases, one line for each problem. `categories` are the app's. */
export function findProblems(cases: ClassifierCase[], categories: string[]): string[] {
  const seen = new Set<string>();
  return cases.flatMap((one, index) => {
    const name = isText(one.id) ? one.id : `case ${index + 1}`;
    const problems = problemsOf(one, categories);
    if (!isText(one.id)) problems.push("id is missing");
    if (seen.has(one.id)) problems.push("this id is used twice");
    seen.add(one.id);
    return problems.map((problem) => `${name}: ${problem}`);
  });
}
