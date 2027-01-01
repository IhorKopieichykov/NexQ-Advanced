// The replies later runs are compared with, one file for each model, in git.

import { existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import type { Severity } from "../checks/severity.ts";
import type { Model } from "./models.ts";
import type { Result, Run } from "./run.ts";
import { failedChecks } from "./summary.ts";

/** One reply to a case, without the texts. */
export interface Answer {
  category: string | null;
  continues: boolean | null;
  severity: Severity | null;
  failed: string[];
  took_ms: number;
}

export interface CaseAnswers {
  id: string;
  set: "work" | "control";
  case_hash: string;
  answers: Answer[];
}

export interface Baseline {
  block: string;
  model: { name: string; model: Model };
  commit: string;
  prompt: string | null;
  runs: string[];
  cases: CaseAnswers[];
}

/** The replies to each case, in the order of `results`. */
export function answersByCase(results: Result[]): CaseAnswers[] {
  const cases = new Map<string, CaseAnswers>();
  for (const result of results) {
    if (result.reply === null) continue;
    const { id, set } = result.case;
    const one = cases.get(id) ?? { id, set, case_hash: result.case_hash, answers: [] };
    const { category, continues, took_ms } = result.reply;
    one.answers.push({ category, continues, severity: result.severity, failed: failedChecks(result), took_ms });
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
  return problems;
}

export function makeBaseline(runs: Run[]): Baseline {
  const problems = problemsOf(runs);
  if (problems.length > 0) throw new Error(`The last ${runs.length} run(s) cannot be a baseline:\n${problems.join("\n")}`);
  const oldestFirst = runs.toSorted((a, b) => a.started_at.localeCompare(b.started_at));
  const [{ options, model, code, hashes }] = oldestFirst;
  return {
    block: options.block,
    model,
    commit: code.commit,
    prompt: hashes.prompt,
    runs: oldestFirst.map(({ started_at }) => started_at),
    cases: answersByCase(oldestFirst.flatMap(({ results }) => results)),
  };
}

const fileOf = (folder: string, block: string, model: string) => path.join(folder, `${block}-${model}.json`);

export function saveBaseline(folder: string, baseline: Baseline): string {
  const { cases, ...head } = baseline;
  // A line for each case, so that git shows which ones changed.
  const lines = cases.map((one) => `    ${JSON.stringify(one)}`).join(",\n");
  const text = `${JSON.stringify(head, null, 2).slice(0, -2)},\n  "cases": [\n${lines}\n  ]\n}\n`;
  const file = fileOf(folder, baseline.block, baseline.model.name);
  mkdirSync(folder, { recursive: true });
  writeFileSync(file, text);
  return file;
}

export function readBaseline(folder: string, block: string, model: string): Baseline {
  const file = fileOf(folder, block, model);
  if (existsSync(file)) return JSON.parse(readFileSync(file, "utf8"));
  const there = existsSync(folder) ? readdirSync(folder) : [];
  throw new Error(`There is no baseline ${path.basename(file)}. There is: ${there.join(", ") || "none"}`);
}
