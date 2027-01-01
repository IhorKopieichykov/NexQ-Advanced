import type { AppInfo } from "./bridge.ts";
import type { ClassifierCase } from "./cases.ts";

type Categories = AppInfo["categories"];

const FIELDS = ["id", "set", "lang", "tags", "talk", "previous", "target", "expect"];
const EXPECT_FIELDS = ["category", "continues"];
const SETS = ["work", "control"];
const LANGUAGES = ["en", "ru", "uk"];

const unknownFields = (value: object | undefined, known: string[]) => Object.keys(value ?? {}).filter((field) => !known.includes(field));
const isText = (value: unknown): boolean => typeof value === "string" && value.trim() !== "";

function problemsOf(one: ClassifierCase, categories: Categories): string[] {
  const problems: string[] = [];
  const check = (holds: boolean, problem: string) => {
    if (!holds) problems.push(problem);
  };
  const expected = one.expect?.category;
  const unknown = [...unknownFields(one, FIELDS), ...unknownFields(one.expect, EXPECT_FIELDS).map((field) => `expect.${field}`)];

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
    check(one.talk.every((line, index) => index === 0 || line?.ago <= one.talk[index - 1]?.ago), "talk must go from the oldest line to the newest");
    const lastOfThem = one.talk.findLast((line) => line?.who === "them")?.text;
    const fits = isText(lastOfThem) && isText(one.previous) ? lastOfThem!.endsWith(one.previous!) : !lastOfThem && one.previous === null;
    check(fits, "previous must be the last sentence of them in the talk");
  } else {
    check(false, "talk must be a list");
  }
  if (Array.isArray(expected) && expected.length > 0) {
    const found = expected.map((name) => categories.find((category) => category.name === name));
    found.forEach((category, index) => check(category !== undefined, `unknown category ${expected[index]}`));
    const answers = new Set(found.flatMap((category) => category?.needs_answer ?? []));
    check(answers.size < 2, "expect.category has both categories with an answer and without one");
  } else {
    check(false, "expect.category must be a list of categories");
  }
  check(typeof one.expect?.continues === "boolean", "expect.continues must be true or false");
  check(one.expect?.continues !== true || one.previous !== null, "expect.continues needs a previous sentence");
  return problems;
}

/** What is wrong with the cases, one line for each problem. `categories` are the app's. */
export function findProblems(cases: ClassifierCase[], categories: Categories): string[] {
  const seen = new Set<string>();
  const questions = new Map<string, string>();
  return cases.flatMap((one, index) => {
    const name = isText(one.id) ? one.id : `case ${index + 1}`;
    const problems = problemsOf(one, categories);
    if (!isText(one.id)) problems.push("id is missing");
    if (seen.has(one.id)) problems.push("this id is used twice");
    seen.add(one.id);
    const lines = Array.isArray(one.talk) ? one.talk.map((line) => [line?.who, line?.text]) : [];
    const question = JSON.stringify([lines, one.previous, one.target]);
    if (questions.has(question)) problems.push(`asks the same as ${questions.get(question)}`);
    else questions.set(question, name);
    return problems.map((problem) => `${name}: ${problem}`);
  });
}
