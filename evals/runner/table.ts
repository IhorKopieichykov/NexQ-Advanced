// Texts about a run. The control cases are only counted in them: whoever tunes a
// prompt reads these, and must not see what it gets wrong there.

import type { Result, Run } from "./run.ts";

export const table = (head: string[], rows: (string | number)[][]): string[] =>
  [head, head.map(() => "---"), ...rows].map((cells) => `| ${cells.join(" | ")} |`);

export const isWork = (result: Result): boolean => result.case.set === "work";

/** How many of `results` are there, in the work set and in the control set. */
export const bySet = (results: Result[]): [number, number] => [results.filter(isWork).length, results.filter((one) => !isWork(one)).length];

export function median(values: number[]): number {
  return values.toSorted((a, b) => a - b)[Math.floor(values.length / 2)];
}

/** The first lines of a summary: what was asked, and of whom. */
export function heading({ started_at, code, options, model, results }: Run): string[] {
  const filters = (["set", "tag", "case", "check"] as const).filter((name) => options[name]).map((name) => `${name} ${options[name]}`);
  return [
    `# ${options.block}, ${started_at}`,
    "",
    `- Model: ${model.name} (${model.model.provider}, ${model.model.model})`,
    `- Code: ${code.commit}${code.uncommitted_changes ? " with uncommitted changes" : ""}`,
    `- Asked: ${results.length} times, every case ${options.repeat} time(s)${filters.length > 0 ? `, only ${filters.join(", ")}` : ""}`,
  ];
}

export function notAnswered(results: Result[]): string[] {
  const errors = results.flatMap(({ error }) => (error === null ? [] : [error]));
  if (errors.length === 0) return [];
  const lines = [...new Set(errors)].map((error) => `- ${errors.filter((one) => one === error).length} time(s): ${error}`);
  return ["", "## Not answered: the request failed, this says nothing about the quality", "", ...lines];
}
