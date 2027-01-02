// The judge reads a file with the answers and writes one with the verdicts. It
// is told neither what the code's checks found nor what the case is a test of.

import type { CheckResult } from "../../checks/result.ts";
import { hash } from "../run.ts";
import type { Excerpt } from "./cases.ts";
import { questionsFor, type Criteria } from "./criteria.ts";
import type { AnswerResult } from "./run.ts";

export interface Verdict {
  verdict: "yes" | "no";
  /** The words of the answer it is based on. */
  quote?: string;
}

/** By the id of the answer, then by the name of the question. */
export type Verdicts = Record<string, Record<string, Verdict>>;

interface Asked {
  id: string;
  results: AnswerResult[];
}

/** The answers by their question, in an order that says nothing. Each answer has the id of its question and its attempt. */
function byQuestion(results: AnswerResult[]): Asked[] {
  const cases = new Map<string, AnswerResult[]>();
  for (const one of results) if (one.reply) cases.set(one.case.id, [...(cases.get(one.case.id) ?? []), one]);
  const shuffled = [...cases].sort(([a], [b]) => hash(a).localeCompare(hash(b)));
  return shuffled.map(([, all], index) => ({ id: `q${String(index + 1).padStart(2, "0")}`, results: all }));
}

const answerId = (question: string, { attempt }: AnswerResult) => `${question}-${attempt}`;

/** What the judge gets to read. */
export function toJudge(results: AnswerResult[], criteria: Criteria, excerpts: Record<string, Excerpt>): object {
  const { about, criteria: always } = criteria;
  return {
    about,
    asked_about_every_answer: Object.fromEntries(Object.entries(always).map(([name, { good: _, ...rest }]) => [name, rest])),
    questions: byQuestion(results).map(({ id, results: all }) => {
      const [{ case: one }] = all;
      const own = Object.entries(questionsFor(one, criteria)).filter(([name]) => !(name in always));
      return {
        id,
        talk: one.talk.map(({ who, text }) => `${who === "you" ? "User" : "Interviewer"}: ${text}`),
        question: one.question,
        excerpts: one.excerpts.map((name) => excerpts[name].text.trim()),
        earlier_answers: one.earlier_answers,
        also_asked: Object.fromEntries(own.map(([name, { text }]) => [name, text])),
        answers: all.map((result) => ({ id: answerId(id, result), text: result.reply!.text.trim() })),
      };
    }),
  };
}

const spaces = (text: string) => text.replace(/\s+/g, " ").trim();

/** What is wrong with the verdicts on one answer. */
function problemsOf(name: string, text: string, given: Record<string, Verdict> | undefined, asked: string[]): string[] {
  if (!given) return [`${name}: no verdicts`];
  const unknown = Object.keys(given).filter((question) => !asked.includes(question));
  const problems = asked.flatMap((question) => {
    const { verdict, quote } = given[question] ?? {};
    if (verdict !== "yes" && verdict !== "no") return [`${question} needs yes or no`];
    // Something that is there can be shown.
    const needed = verdict === "yes" && !["on_topic", "first_person"].includes(question);
    if (needed && !quote?.trim()) return [`${question} is yes and needs a quote`];
    if (quote && !spaces(text).includes(spaces(quote))) return [`${question} quotes what the answer does not say: "${quote}"`];
    return [];
  });
  return [...unknown.map((question) => `${question} was not asked`), ...problems].map((problem) => `${name}: ${problem}`);
}

const JUDGED = ["invented", "on_topic", "wrong_claim", "first_person", "must_say", "must_not"];

/** The results with the verdicts as checks. Throws when a verdict is missing or quotes what is not there. */
export function applyVerdicts(results: AnswerResult[], verdicts: Verdicts, criteria: Criteria): AnswerResult[] {
  const ids = new Map(byQuestion(results).flatMap(({ id, results: all }) => all.map((one): [AnswerResult, string] => [one, answerId(id, one)])));
  const known = new Set(ids.values());
  const problems = Object.keys(verdicts).filter((id) => !known.has(id)).map((id) => `${id}: there is no such answer`);
  const judged = results.map((result) => {
    const id = ids.get(result);
    if (id === undefined) return result;
    const questions = questionsFor(result.case, criteria);
    const given = verdicts[id];
    const found = problemsOf(id, result.reply!.text, given, Object.keys(questions));
    problems.push(...found);
    if (found.length > 0) return result;

    const checks: Record<string, CheckResult> = Object.fromEntries(Object.entries(result.checks).filter(([name]) => !JUDGED.includes(name)));
    for (const [name, { check, good, text }] of Object.entries(questions)) {
      const { verdict, quote } = given[name];
      if (verdict === good) checks[check] ??= { pass: true, reason: "the judge agrees" };
      else {
        const reason = `${text} ${verdict}${quote ? `, "${spaces(quote)}"` : ""}`;
        checks[check] = { pass: false, reason: checks[check]?.pass === false ? `${checks[check].reason}; ${reason}` : reason };
      }
    }
    return { ...result, checks, verdicts: given };
  });
  if (problems.length > 0) throw new Error(`The verdicts need fixing:\n${problems.join("\n")}`);
  return judged;
}
