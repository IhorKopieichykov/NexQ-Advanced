// The text about a run. The control cases are only counted: whoever tunes a
// prompt reads this, and must not see what it gets wrong there.

import { SEVERITIES, type Severity } from "../checks/severity.ts";
import { CHECKS } from "./options.ts";
import type { Result, Run } from "./run.ts";

export const MEANING: Record<Severity, string> = {
  missed: "Questions missed",
  extra: "Answers nobody needs",
  wrong_instruction: "Questions answered by the rules of another category",
  harmless: "Wrong category, but no answer either way",
};

export const table = (head: string[], rows: (string | number)[][]): string[] =>
  [head, head.map(() => "---"), ...rows].map((cells) => `| ${cells.join(" | ")} |`);

export const failedChecks = ({ checks }: Pick<Result, "checks">): string[] => Object.keys(checks).filter((name) => !checks[name].pass);

const isWrong = (result: Result) => result.severity !== null || failedChecks(result).length > 0;
const isWork = (result: Result) => result.case.set === "work";

function median(values: number[]): number {
  return values.toSorted((a, b) => a - b)[Math.floor(values.length / 2)];
}

/** How many of `results` are there, in the work set and in the control set. */
const bySet = (results: Result[]) => [results.filter(isWork).length, results.filter((one) => !isWork(one)).length];

function mistakes(answered: Result[]): string[] {
  const rows = SEVERITIES.map((severity) => [MEANING[severity], ...bySet(answered.filter((one) => one.severity === severity))]);
  return ["", "## Mistakes in the category", "", ...table(["", "work", "control"], [...rows, ["All replies", ...bySet(answered)]])];
}

function checks(answered: Result[]): string[] {
  const rows = CHECKS.flatMap((name) => {
    const checked = answered.filter((one) => one.checks[name]);
    const passed = checked.filter((one) => one.checks[name].pass);
    const [[work, control], [allWork, allControl]] = [bySet(passed), bySet(checked)];
    return checked.length > 0 ? [[name, `${work} of ${allWork}`, `${control} of ${allControl}`]] : [];
  });
  return ["", "## Checks passed", "", ...table(["", "work", "control"], rows)];
}

function confusion(answered: Result[]): string[] {
  const pairs = new Map<string, Result[]>();
  for (const one of answered.filter(({ checks }) => checks.category?.pass === false)) {
    const pair = `${one.case.expect.category.join(" or ")} | ${one.reply!.category ?? "(not readable)"}`;
    pairs.set(pair, [...(pairs.get(pair) ?? []), one]);
  }
  if (pairs.size === 0) return [];
  const rows = [...pairs].sort(([, a], [, b]) => b.length - a.length).map(([pair, results]) => [pair, ...bySet(results)]);
  return ["", "## What is taken for what", "", ...table(["Expected", "Got", "work", "control"], rows)];
}

function wrongCases(answered: Result[], repeat: number): string[] {
  const weight = ({ severity }: Result) => (severity === null ? SEVERITIES.length : SEVERITIES.indexOf(severity));
  const wrong = answered.filter((one) => isWork(one) && isWrong(one)).sort((a, b) => weight(a) - weight(b));
  if (wrong.length === 0) return [];
  const lines = wrong.map((one) => {
    const attempt = repeat > 1 ? ` (attempt ${one.attempt})` : "";
    const reasons = failedChecks(one).map((name) => `${name}: ${one.checks[name].reason}`);
    return `- ${one.severity ?? "other"}: ${one.case.id}${attempt}, "${one.case.target}": ${reasons.join("; ") || "the app answers it"}`;
  });
  return ["", "## Wrong in the work set", "", ...lines];
}

function unstable(answered: Result[]): string[] {
  const replies = new Map<string, Result[]>();
  for (const one of answered) replies.set(one.case.id, [...(replies.get(one.case.id) ?? []), one]);
  const differ = [...replies.values()]
    .filter((all) => new Set(all.map(({ reply }) => `${reply!.category} ${reply!.continues}`)).size > 1)
    .map(([first]) => first);
  if (differ.length === 0) return [];
  const [work, control] = bySet(differ);
  return ["", "## Answered differently each time", "", `${work} in the work set, ${control} in the control set:`, "", ...differ.filter(isWork).map((one) => `- ${one.case.id}`)];
}

function notAnswered(results: Result[]): string[] {
  const errors = results.flatMap(({ error }) => (error === null ? [] : [error]));
  if (errors.length === 0) return [];
  const lines = [...new Set(errors)].map((error) => `- ${errors.filter((one) => one === error).length} time(s): ${error}`);
  return ["", "## Not answered: the request failed, this says nothing about the quality", "", ...lines];
}

export function summarize({ started_at, code, options, model, timeout_ms, results }: Run): string {
  const answered = results.filter(({ reply }) => reply !== null);
  const filters = (["set", "tag", "case", "check"] as const).filter((name) => options[name]).map((name) => `${name} ${options[name]}`);
  const lines = [
    `# ${options.block}, ${started_at}`,
    "",
    `- Model: ${model.name} (${model.model.provider}, ${model.model.model})`,
    `- Code: ${code.commit}${code.uncommitted_changes ? " with uncommitted changes" : ""}`,
    `- Asked: ${results.length} times, every case ${options.repeat} time(s)${filters.length > 0 ? `, only ${filters.join(", ")}` : ""}`,
    `- Right: ${answered.filter((one) => !isWrong(one)).length} of ${answered.length}`,
  ];
  if (answered.length > 0) {
    const times = answered.map(({ reply }) => reply!.took_ms);
    const tokens = (kind: "input" | "output") => median(answered.map(({ reply }) => reply!.tokens[kind]));
    lines.push(
      `- Time of a reply: median ${median(times)} ms, longest ${Math.max(...times)} ms, ${times.filter((time) => time > timeout_ms).length} too late for a meeting (${timeout_ms} ms)`,
      `- Tokens of a reply, median: ${tokens("input")} in, ${tokens("output")} out`,
    );
    if (answered.some(({ checks }) => checks.category)) lines.push(...mistakes(answered));
    lines.push(...checks(answered), ...confusion(answered), ...wrongCases(answered, options.repeat), ...unstable(answered));
  }
  return `${[...lines, ...notAnswered(results)].join("\n")}\n`;
}
