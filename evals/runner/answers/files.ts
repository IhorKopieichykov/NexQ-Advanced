// The files a run and its judge exchange, in the folder of the run.

import { existsSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { parse, stringify } from "yaml";
import type { SavedRun } from "../run.ts";
import { readDocuments } from "./cases.ts";
import { criteriaHash, type Criteria } from "./criteria.ts";
import { applyVerdicts, toJudge, type Verdicts } from "./judge.ts";
import type { AnswersRun } from "./run.ts";
import { summarize } from "./summary.ts";

export const criteriaOf = (evals: string): Criteria => parse(readFileSync(path.join(evals, "criteria.yaml"), "utf8"));

export function writeForJudge(evals: string, { folder, run }: SavedRun): string {
  const file = path.join(folder, "to-judge.yaml");
  const { excerpts } = readDocuments(path.join(evals, "documents"));
  writeFileSync(file, stringify(toJudge((run as AnswersRun).results, criteriaOf(evals), excerpts), { lineWidth: 0 }));
  return file;
}

/** Puts the verdicts of the judge into the run and returns its new summary. */
export function takeVerdicts(evals: string, { folder, run }: SavedRun): string {
  const file = path.join(folder, "verdicts.yaml");
  if (!existsSync(file)) throw new Error(`There is no ${file}. The judge reads to-judge.yaml there and writes it`);
  const criteria = criteriaOf(evals);
  const before = run as AnswersRun;
  const verdicts = parse(readFileSync(file, "utf8")) as Verdicts;
  const judged: AnswersRun = { ...before, criteria: criteriaHash(criteria), results: applyVerdicts(before.results, verdicts, criteria) };
  const summary = summarize(judged);
  writeFileSync(path.join(folder, "run.json"), `${JSON.stringify(judged, null, 2)}\n`);
  writeFileSync(path.join(folder, "summary.md"), summary);
  return summary;
}
