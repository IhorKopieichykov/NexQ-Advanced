import type { Marker } from "../../checks/marker.ts";
import type { AnswerCase, Documents, Excerpt } from "./cases.ts";
import type { AppInfo } from "../bridge.ts";
import { isText, isTexts, problemsIn, type Check } from "../validate.ts";

type Info = Pick<AppInfo, "categories" | "no_category">;

const ABOUT_THE_USER: Marker[] = ["in_documents", "not_in_documents"];
const GENERAL: Marker[] = ["unsure", "none"];

function checkOwn(one: AnswerCase, { categories, no_category }: Info, excerpts: Documents["excerpts"], check: Check): void {
  check(isText(one.question), "question is missing");
  check(isTexts(one.expect?.must_say), "expect.must_say must be a list of texts");
  check(isTexts(one.expect?.must_not), "expect.must_not must be a list of texts");
  check(
    Array.isArray(one.earlier_answers) && one.earlier_answers.every((earlier) => isText(earlier?.question) && isText(earlier.answer)),
    "earlier_answers must be a list of question and answer",
  );
  const names = isTexts(one.excerpts) ? one.excerpts : [];
  check(isTexts(one.excerpts), "excerpts must be a list of names");
  check(new Set(names).size === names.length, "excerpts has a name twice");
  for (const name of names) check(name in excerpts, `no excerpt is called ${name}`);

  const category = categories.find(({ name }) => name === one.category);
  check(one.category === null || category !== undefined, `unknown category ${one.category}`);
  check(category?.needs_answer !== false, `${one.category} gets no answer`);
  const rules = one.category === null ? no_category : category;
  if (rules?.documents === false) check(names.length === 0, `${one.category} gets no documents in a meeting`);
  if (rules?.earlier_answers === false) check(!one.earlier_answers?.length, `${one.category ?? "a question without a category"} gets no earlier answers in a meeting`);

  const marker = one.expect?.marker;
  const all = [...ABOUT_THE_USER, ...GENERAL];
  const fitting = category === undefined ? all : category.documents ? ABOUT_THE_USER : GENERAL;
  check(all.includes(marker), `expect.marker must be one of ${all.join(", ")}`);
  check(!all.includes(marker) || fitting.includes(marker), `${one.category} is never answered with the marker ${marker}`);
  check(marker !== "in_documents" || names.length > 0 || one.talk?.length > 0, "in_documents needs an excerpt or a talk with the facts");
}

/** Every line of an excerpt must stand in its document, or nobody has written it. */
function problemsOfExcerpt({ source, text }: Excerpt, texts: Documents["texts"]): string[] {
  const document = texts[source];
  if (document === undefined) return [`no document is called ${source}`];
  if (!isText(text)) return ["text is missing"];
  const lines = document.split("\n").map((line) => line.trim());
  const headings = new Set(lines.filter((line) => line.startsWith("#")).map((line) => line.replace(/^#+\s*/, "")));
  const [path, ...body] = text.trim().split("\n").map((line) => line.trim());
  const unknown = path.split(" > ").filter((part) => !headings.has(part));
  // A card of a section lists the headings under it.
  const invented = body.filter((line) => !lines.includes(line) && !headings.has(line.replace(/^- /, "")));
  return [...unknown.map((part) => `${source} has no heading "${part}"`), ...invented.map((line) => `${source} has no line "${line}"`)];
}

/** What is wrong with the questions and the excerpts, one line for each problem. */
export function findAnswerProblems(cases: AnswerCase[], { texts, excerpts }: Documents, info: Info): string[] {
  const used = new Set(cases.flatMap((one) => one.excerpts));
  const ofExcerpts = Object.entries(excerpts).flatMap(([name, excerpt]) => {
    const problems = problemsOfExcerpt(excerpt, texts);
    if (!used.has(name)) problems.push("no question uses it");
    return problems.map((problem) => `excerpt ${name}: ${problem}`);
  });
  const ofCases = problemsIn(cases, {
    fields: ["category", "question", "excerpts", "earlier_answers"],
    expectFields: ["marker", "must_say", "must_not"],
    checkOwn: (one, check) => checkOwn(one, info, excerpts, check),
    question: (one) => [one.category, one.question, one.excerpts, one.earlier_answers],
  });
  return [...ofExcerpts, ...ofCases];
}
