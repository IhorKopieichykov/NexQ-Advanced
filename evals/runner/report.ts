import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdirSync, writeFileSync } from "node:fs";
import path from "node:path";
import type { Classification } from "./bridge.ts";
import type { ClassifierCase } from "./cases.ts";
import type { Model } from "./models.ts";
import type { Options } from "./options.ts";
import type { Outcome } from "./promptfoo.ts";

export interface Run {
  startedAt: Date;
  options: Options;
  model: { name: string; model: Model };
  cases: ClassifierCase[];
  outcomes: Outcome<Classification>[];
}

const hash = (value: unknown) => createHash("sha256").update(JSON.stringify(value)).digest("hex").slice(0, 12);

function codeVersion(repository: string) {
  const git = (...args: string[]) => execFileSync("git", args, { cwd: repository, encoding: "utf8" }).trim();
  return { commit: git("rev-parse", "--short", "HEAD"), uncommitted_changes: git("status", "--porcelain") !== "" };
}

function median(values: number[]): number {
  const sorted = values.toSorted((a, b) => a - b);
  return sorted[Math.floor(sorted.length / 2)];
}

const failed = (outcome: Outcome<unknown>) => Object.values(outcome.checks).some((check) => !check.pass);

function summarize({ startedAt, options, model, cases, outcomes }: Run, code: ReturnType<typeof codeVersion>): string {
  const answered = outcomes.filter((outcome) => outcome.reply);
  const unanswered = outcomes.filter((outcome) => outcome.error !== null);
  const wrong = answered.filter(failed);
  const times = answered.map((outcome) => outcome.reply!.took_ms);
  const targets = new Map(cases.map((one) => [one.id, one.target]));
  const attempt = (outcome: Outcome<unknown>) => (options.repeat > 1 ? ` (attempt ${outcome.attempt})` : "");

  const lines = [
    `# ${options.block}, ${startedAt.toISOString()}`,
    "",
    `- Model: ${model.name} (${model.model.provider}, ${model.model.model})`,
    `- Code: ${code.commit}${code.uncommitted_changes ? " with uncommitted changes" : ""}`,
    `- Cases: ${cases.length}, each asked ${options.repeat} time(s)`,
    `- Right: ${answered.length - wrong.length} of ${answered.length}`,
  ];
  if (times.length > 0) lines.push(`- Time of a reply: median ${median(times)} ms, longest ${Math.max(...times)} ms`);
  if (wrong.length > 0) {
    lines.push("", "## Wrong", "");
    for (const outcome of wrong) {
      const reasons = Object.entries(outcome.checks).filter(([, check]) => !check.pass).map(([name, check]) => `${name}: ${check.reason}`);
      lines.push(`- ${outcome.caseId}${attempt(outcome)}, "${targets.get(outcome.caseId)}": ${reasons.join("; ")}`);
    }
  }
  if (unanswered.length > 0) {
    lines.push("", "## Not answered: the request failed, this says nothing about the quality", "");
    for (const outcome of unanswered) lines.push(`- ${outcome.caseId}${attempt(outcome)}: ${outcome.error}`);
  }
  return `${lines.join("\n")}\n`;
}

/** Writes the run to a folder of its own. */
export function saveRun(repository: string, run: Run): { folder: string; summary: string } {
  const { startedAt, options, model, cases, outcomes } = run;
  const code = codeVersion(repository);
  const summary = summarize(run, code);
  const system = outcomes.find((outcome) => outcome.reply)?.reply?.system ?? null;
  const details = {
    started_at: startedAt,
    code,
    options,
    model,
    hashes: { prompt: system && hash(system), cases: hash(cases) },
    // The same for every case, so it is kept once.
    system,
    results: outcomes.map(({ caseId, attempt, reply, error, checks }) => {
      const one = cases.find(({ id }) => id === caseId);
      return { case: one, case_hash: hash(one), attempt, reply: reply && { ...reply, system: undefined }, error, checks };
    }),
  };
  const name = `${startedAt.toISOString().replaceAll(":", "-").replace(/\..*/, "")}-${options.block}`;
  const folder = path.join(repository, "evals", "results", name);
  mkdirSync(folder, { recursive: true });
  writeFileSync(path.join(folder, "run.json"), `${JSON.stringify(details, null, 2)}\n`);
  writeFileSync(path.join(folder, "summary.md"), summary);
  return { folder, summary };
}
