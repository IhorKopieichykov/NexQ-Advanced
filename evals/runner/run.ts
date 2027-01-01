// What is kept of a run: `run.json` in a folder of its own.

import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import type { CheckResult } from "../checks/result.ts";
import type { Severity } from "../checks/severity.ts";
import type { Classification } from "./bridge.ts";
import type { ClassifierCase } from "./cases.ts";
import type { Model } from "./models.ts";
import type { RunOptions } from "./options.ts";

export interface Result {
  case: ClassifierCase;
  case_hash: string;
  /** Which time the case was asked, from 1. */
  attempt: number;
  /** `null` when the model could not be asked. */
  reply: Omit<Classification, "system"> | null;
  /** Why there is no reply: a failed request, not a bad answer. */
  error: string | null;
  /** By the name of the check; only the checks that fit the case. */
  checks: Record<string, CheckResult>;
  severity: Severity | null;
}

export interface Run {
  started_at: string;
  code: { commit: string; uncommitted_changes: boolean };
  options: RunOptions;
  model: { name: string; model: Model };
  /** The time a meeting waits for a reply. */
  timeout_ms: number;
  hashes: { prompt: string | null; cases: string };
  /** The instructions, the same for every case. */
  system: string | null;
  results: Result[];
}

export const hash = (value: unknown): string => createHash("sha256").update(JSON.stringify(value)).digest("hex").slice(0, 12);

/** Changes when the case asks or expects something else, not with its tags. */
export function caseHash({ talk, previous, target, expect }: ClassifierCase): string {
  const lines = talk.map(({ who, ago, text }) => [who, ago, text]);
  return hash([lines, previous, target, expect.category, expect.continues]);
}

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

/** The last runs, the newest first. */
export function lastRuns(results: string, count: number): Run[] {
  const folders = existsSync(results) ? readdirSync(results).sort().reverse() : [];
  const files = folders.map((folder) => path.join(results, folder, "run.json")).filter((file) => existsSync(file));
  if (files.length < count) throw new Error(`This needs ${count} run(s), there are ${files.length}`);
  return files.slice(0, count).map((file) => JSON.parse(readFileSync(file, "utf8")));
}
