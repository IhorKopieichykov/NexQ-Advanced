import { groupByCase, type Baseline, type CaseAnswers } from "../baseline.ts";
import { compare, comparisonHeading } from "../compare.ts";
import { failedChecks, hash } from "../run.ts";
import { median, table } from "../table.ts";
import type { AnswerResult, AnswersRun } from "./run.ts";
import { isJudged, rightForm } from "./score.ts";
import { MEANING } from "./summary.ts";

/** One answer, without its text. */
export interface Answer {
  prompt: string;
  /** The checks that failed. */
  failed: string[];
  /** `null` for a marker alone. */
  form: boolean | null;
  words: number;
  took_ms: number;
}

export function answersByCase(results: AnswerResult[]): CaseAnswers<Answer>[] {
  return groupByCase(results, (result) => {
    const { system, user, words, took_ms } = result.reply!;
    return { prompt: hash([system, user]), failed: failedChecks(result), form: rightForm(result), words, took_ms };
  });
}

export type Change = "better" | "worse" | "same";

/** At temperature 0.3 one answer of three changes by itself. */
const MORE_THAN_CHANCE = 0.6;

const contentMistakes = ({ failed }: Answer) => failed.filter((name) => name !== "form");
const rightShare = (answers: Answer[]) => answers.filter((one) => contentMistakes(one).length === 0).length / answers.length;

export function changeOf(before: Answer[], after: Answer[]): Change {
  const change = rightShare(after) - rightShare(before);
  if (Math.abs(change) < MORE_THAN_CHANCE) return "same";
  return change > 0 ? "better" : "worse";
}

const percent = (part: number, all: number) => (all === 0 ? "-" : `${Math.round((100 * part) / all)}%`);
const mistakesOf = (answers: Answer[]) => [...new Set(answers.flatMap(contentMistakes))].join(", ") || "right";

export function describeComparison(baseline: Baseline<Answer>, run: AnswersRun): string {
  if (!run.results.every(isJudged)) throw new Error("The run is not judged yet");
  if (baseline.criteria !== run.criteria) throw new Error("The run and the baseline were judged by different criteria");
  const compared = compare(baseline.cases, answersByCase(run.results));
  const shared = compared.shared.map((one) => ({ ...one, change: changeOf(one.before.answers, one.after.answers) }));
  const questions = new Map(run.results.map((one) => [one.case.id, one.case.question]));
  const inSet = (set: string) => shared.filter(({ after }) => after.set === set);

  const changed = shared.filter(({ before, after }) => before.answers[0].prompt !== after.answers[0].prompt).length;
  const row = (name: string, value: (answers: Answer[]) => string) => [
    name,
    ...["work", "control"].flatMap((set) => [value(inSet(set).flatMap(({ before }) => before.answers)), value(inSet(set).flatMap(({ after }) => after.answers))]),
  ];
  const wrong = (check: string) => row(MEANING[check], (answers) => percent(answers.filter(({ failed }) => failed.includes(check)).length, answers.length));
  const count = (change: Change) => ["work", "control"].map((set) => inSet(set).filter((one) => one.change === change).length);
  const list = (title: string, change: Change) => {
    const cases = inSet("work").filter((one) => one.change === change);
    if (cases.length === 0) return [];
    return ["", `## ${title} in the work set`, "", ...cases.map(({ before, after }) => `- ${after.id}, "${questions.get(after.id)}": ${mistakesOf(before.answers)} -> ${mistakesOf(after.answers)}`)];
  };

  const lines = [
    ...comparisonHeading(baseline, run, compared, changed === 0 ? "the same" : `CHANGED for ${changed} of ${shared.length} questions`),
    "",
    ...table(
      ["Share of all answers", "work, baseline", "work, now", "control, baseline", "control, now"],
      [
        row("**Right content**", (answers) => percent(answers.filter((one) => contentMistakes(one).length === 0).length, answers.length)),
        row("**Right form**", (answers) => percent(answers.filter(({ form }) => form).length, answers.filter(({ form }) => form !== null).length)),
        ...Object.keys(MEANING).filter((name) => name !== "form").map(wrong),
        row("Words, median", (answers) => String(median(answers.filter((one) => one.words > 0).map((one) => one.words)) ?? "-")),
        row("Time, median ms", (answers) => String(median(answers.map((one) => one.took_ms)) ?? "-")),
      ],
    ),
    "",
    "Better or worse: at least two answers of three changed. Less is chance.",
    "",
    ...table(["Questions", "work", "control"], [["Better", ...count("better")], ["Worse", ...count("worse")], ["No change", ...count("same")]]),
    ...list("Worse", "worse"),
    ...list("Better", "better"),
  ];
  return `${lines.join("\n")}\n`;
}
