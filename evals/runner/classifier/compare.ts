// What got better or worse since the baseline, case by case. As in the summary,
// the control cases are only counted.

import { SEVERITIES, type Severity } from "../../checks/severity.ts";
import { groupByCase, type Baseline, type CaseAnswers } from "../baseline.ts";
import { compare, comparisonHeading } from "../compare.ts";
import { failedChecks } from "../run.ts";
import { table } from "../table.ts";
import type { ClassifierResult, ClassifierRun } from "./run.ts";
import { MEANING } from "./summary.ts";

/** One reply to a case, without the texts. */
export interface Answer {
  category: string | null;
  continues: boolean | null;
  severity: Severity | null;
  failed: string[];
  took_ms: number;
}

export function answersByCase(results: ClassifierResult[]): CaseAnswers<Answer>[] {
  return groupByCase(results, (result) => {
    const { category, continues, took_ms } = result.reply!;
    return { category, continues, severity: result.severity, failed: failedChecks(result), took_ms };
  });
}

export type Change = "fixed" | "broken" | "other_mistake" | "unstable" | "same";

const isRight = ({ severity, failed }: Answer) => severity === null && failed.length === 0;
const mistake = ({ severity, failed }: Answer) => JSON.stringify([severity, failed]);

/** A case that is sometimes right proves nothing, whatever it does now. */
export function changeOf(before: Answer[], after: Answer[]): Change {
  const wavers = (answers: Answer[]) => new Set(answers.map(isRight)).size > 1;
  if (wavers(before) || wavers(after)) return "unstable";
  const [was, is] = [isRight(before[0]), isRight(after[0])];
  if (was !== is) return is ? "fixed" : "broken";
  const known = before.map(mistake);
  return is || after.every((answer) => known.includes(mistake(answer))) ? "same" : "other_mistake";
}

const describe = ({ category, continues, severity, failed }: Answer) =>
  isRight({ severity, failed } as Answer) ? "right" : `${severity ?? failed.join(", ")} (${category}, continues: ${continues})`;
const describeAll = (answers: Answer[]) => [...new Set(answers.map(describe))].join(" or ");

export function describeComparison(baseline: Baseline<Answer>, run: ClassifierRun): string {
  const compared = compare(baseline.cases, answersByCase(run.results));
  const shared = compared.shared.map((one) => ({ ...one, change: changeOf(one.before.answers, one.after.answers) }));
  const targets = new Map(run.results.map((one) => [one.case.id, one.case.target]));
  const inSet = (set: string) => shared.filter(({ after }) => after.set === set);

  // One number for each time the cases were asked.
  const count = (answers: Answer[][], holds: (answer: Answer) => boolean) => {
    const times = Math.max(0, ...answers.map((all) => all.length));
    return Array.from({ length: times }, (_, time) => answers.filter((all) => all[time] && holds(all[time])).length).join(" / ");
  };
  const row = (name: string, holds: (answer: Answer) => boolean) => [
    name,
    ...["work", "control"].flatMap((set) => [
      count(inSet(set).map(({ before }) => before.answers), holds),
      count(inSet(set).map(({ after }) => after.answers), holds),
    ]),
  ];
  const changes = (change: Change) => ["work", "control"].map((set) => inSet(set).filter((one) => one.change === change).length);
  const list = (title: string, change: Change) => {
    const cases = inSet("work").filter((one) => one.change === change);
    if (cases.length === 0) return [];
    const lines = cases.map(({ before, after }) => `- ${after.id}, "${targets.get(after.id)}": ${describeAll(before.answers)} -> ${describeAll(after.answers)}`);
    return ["", `## ${title} in the work set`, "", ...lines];
  };

  const lines = comparisonHeading(baseline, run, compared, baseline.prompt === run.hashes.prompt ? "the same" : "CHANGED");
  lines.push(
    "",
    ...table(
      ["", "work, baseline", "work, now", "control, baseline", "control, now"],
      [
        ...SEVERITIES.map((severity) => row(MEANING[severity], (answer) => answer.severity === severity)),
        row("Wrong joining", ({ failed }) => failed.includes("continues")),
        row("Wrong format", ({ failed }) => failed.includes("format")),
      ],
    ),
    "",
    ...table(
      ["", "work", "control"],
      [
        ["Fixed", ...changes("fixed")],
        ["Broken", ...changes("broken")],
        ["Wrong in another way", ...changes("other_mistake")],
        ["Unstable: sometimes right", ...changes("unstable")],
        ["No change", ...changes("same")],
      ],
    ),
    ...list("Broken", "broken"),
    ...list("Fixed", "fixed"),
    ...list("Wrong in another way", "other_mistake"),
    ...list("Unstable", "unstable"),
  );
  return `${lines.join("\n")}\n`;
}
