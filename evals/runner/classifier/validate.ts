import type { AppInfo } from "../bridge.ts";
import type { ClassifierCase } from "./cases.ts";
import { isText, problemsIn, type Check } from "../validate.ts";

type Categories = Pick<AppInfo["categories"][number], "name" | "needs_answer">[];

function checkOwn(one: ClassifierCase, categories: Categories, check: Check): void {
  check(isText(one.target), "target is missing");
  check(one.previous === null || isText(one.previous), "previous must be a sentence");
  if (Array.isArray(one.talk)) {
    const lastOfThem = one.talk.findLast((line) => line?.who === "them")?.text;
    const fits = isText(lastOfThem) && isText(one.previous) ? lastOfThem.endsWith(one.previous) : !lastOfThem && one.previous === null;
    check(fits, "previous must be the last sentence of them in the talk");
  }
  const expected = one.expect?.category;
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
}

/** What is wrong with the cases, one line for each problem. `categories` are the app's. */
export function findProblems(cases: ClassifierCase[], categories: Categories): string[] {
  return problemsIn(cases, {
    fields: ["previous", "target"],
    expectFields: ["category", "continues"],
    checkOwn: (one, check) => checkOwn(one, categories, check),
    question: (one) => [one.previous, one.target],
  });
}
