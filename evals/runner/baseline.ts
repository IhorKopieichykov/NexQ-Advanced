// The replies later runs are compared with, one file for each model, in git.

import { existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import type { Model } from "./models.ts";
import type { Result, Run } from "./run.ts";

export interface CaseAnswers<Answer> {
  id: string;
  set: "work" | "control";
  case_hash: string;
  answers: Answer[];
}

export interface Baseline<Answer> {
  block: string;
  model: { name: string; model: Model };
  commit: string;
  prompt: string | null;
  criteria?: string;
  runs: string[];
  cases: CaseAnswers<Answer>[];
}

/** What is kept of the replies to each case, in the order of `results`. */
export function groupByCase<One extends Result, Answer>(results: One[], keep: (result: One) => Answer): CaseAnswers<Answer>[] {
  const cases = new Map<string, CaseAnswers<Answer>>();
  for (const result of results) {
    if (result.reply === null) continue;
    const { id, set } = result.case;
    const one = cases.get(id) ?? { id, set, case_hash: result.case_hash, answers: [] };
    one.answers.push(keep(result));
    cases.set(id, one);
  }
  return [...cases.values()];
}

/** Why the runs cannot be a baseline. */
export function problemsOf(runs: Run[]): string[] {
  const problems: string[] = [];
  const differ = (what: string, value: (run: Run) => unknown) => {
    if (new Set(runs.map((run) => JSON.stringify(value(run)))).size > 1) problems.push(`the runs have different ${what}`);
  };
  if (runs.some(({ options }) => options.set || options.tag || options.case || options.check)) problems.push("a run has only some of the cases or checks");
  if (runs.some(({ results }) => results.some(({ error }) => error !== null))) problems.push("a run has requests without a reply");
  if (runs.some(({ code }) => code.uncommitted_changes)) problems.push("a run was made with uncommitted changes");
  differ("models", ({ model }) => model);
  differ("code", ({ code }) => code.commit);
  differ("prompts", ({ hashes }) => hashes.prompt);
  differ("cases", ({ hashes }) => hashes.cases);
  differ("criteria", ({ criteria }) => criteria ?? null);
  return problems;
}

interface Kept<OneRun extends Run, Answer> {
  answersByCase: (results: OneRun["results"]) => CaseAnswers<Answer>[];
  /** What the block has against a run. */
  unfit?: (run: OneRun) => string[];
}

export function makeBaseline<OneRun extends Run, Answer>(runs: OneRun[], { answersByCase, unfit }: Kept<OneRun, Answer>): Baseline<Answer> {
  const problems = [...new Set([...problemsOf(runs), ...runs.flatMap((run) => unfit?.(run) ?? [])])];
  if (problems.length > 0) throw new Error(`The last ${runs.length} run(s) cannot be a baseline:\n${problems.join("\n")}`);
  const oldestFirst = runs.toSorted((a, b) => a.started_at.localeCompare(b.started_at));
  const [{ options, model, code, hashes, criteria }] = oldestFirst;
  return {
    block: options.block,
    model,
    commit: code.commit,
    prompt: hashes.prompt,
    criteria,
    runs: oldestFirst.map(({ started_at }) => started_at),
    cases: answersByCase(oldestFirst.flatMap(({ results }) => results)),
  };
}

const fileOf = (folder: string, block: string, model: string) => path.join(folder, `${block}-${model}.json`);

export function saveBaseline(folder: string, baseline: Baseline<unknown>): string {
  const { cases, ...head } = baseline;
  // A line for each case, so that git shows which ones changed.
  const lines = cases.map((one) => `    ${JSON.stringify(one)}`).join(",\n");
  const text = `${JSON.stringify(head, null, 2).slice(0, -2)},\n  "cases": [\n${lines}\n  ]\n}\n`;
  const file = fileOf(folder, baseline.block, baseline.model.name);
  mkdirSync(folder, { recursive: true });
  writeFileSync(file, text);
  return file;
}

export function readBaseline(folder: string, block: string, model: string): Baseline<never> {
  const file = fileOf(folder, block, model);
  if (existsSync(file)) return JSON.parse(readFileSync(file, "utf8"));
  const there = existsSync(folder) ? readdirSync(folder) : [];
  throw new Error(`There is no baseline ${path.basename(file)}. There is: ${there.join(", ") || "none"}`);
}
