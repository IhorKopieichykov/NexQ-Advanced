// What is kept of a run: `run.json` in a folder of its own.

import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import type { CheckResult } from "../checks/result.ts";
import type { Case } from "./cases.ts";
import type { Model } from "./models.ts";
import type { BlockName, RunOptions } from "./options.ts";

/** One time a case was asked. */
export interface Result {
  case: Case;
  case_hash: string;
  /** Which time the case was asked, from 1. */
  attempt: number;
  /** `null` when the model could not be asked. */
  reply: object | null;
  /** Why there is no reply: a failed request, not a bad answer. */
  error: string | null;
  /** By the name of the check; only the checks that fit the case. */
  checks: Record<string, CheckResult>;
}

export interface Run<One extends Result = Result> {
  started_at: string;
  code: { commit: string; uncommitted_changes: boolean };
  options: RunOptions;
  model: { name: string; model: Model };
  hashes: { prompt: string | null; cases: string };
  /** What a judge was asked, where there is one. */
  criteria?: string;
  results: One[];
}

export const hash = (value: unknown): string => createHash("sha256").update(JSON.stringify(value)).digest("hex").slice(0, 12);

export const failedChecks = ({ checks }: Pick<Result, "checks">): string[] => Object.keys(checks).filter((name) => !checks[name].pass);

export function codeVersion(repository: string): Run["code"] {
  const git = (...args: string[]) => execFileSync("git", args, { cwd: repository, encoding: "utf8" }).trim();
  return { commit: git("rev-parse", "--short", "HEAD"), uncommitted_changes: git("status", "--porcelain") !== "" };
}

/** Writes the run to a folder of its own and returns it. */
export function saveRun(results: string, run: Run, summary: string): string {
  const time = run.started_at.replaceAll(":", "-").replace(/\..*/, "");
  const folder = path.join(results, `${time}-${run.options.block}`);
  mkdirSync(folder, { recursive: true });
  writeFileSync(path.join(folder, "run.json"), `${JSON.stringify(run, null, 2)}\n`);
  writeFileSync(path.join(folder, "summary.md"), summary);
  return folder;
}

export interface SavedRun {
  folder: string;
  run: Run;
}

/** The last runs, the newest first; of any block unless one is named. */
export function lastRuns(results: string, count: number, block?: BlockName): SavedRun[] {
  const folders = existsSync(results) ? readdirSync(results).sort().reverse() : [];
  const there = folders
    .filter((folder) => !block || folder.endsWith(`-${block}`))
    .map((folder) => path.join(results, folder))
    .filter((folder) => existsSync(path.join(folder, "run.json")));
  if (there.length < count) throw new Error(`This needs ${count} run(s)${block ? ` of ${block}` : ""}, there are ${there.length}`);
  return there.slice(0, count).map((folder) => ({ folder, run: JSON.parse(readFileSync(path.join(folder, "run.json"), "utf8")) }));
}
