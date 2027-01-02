import { SEVERITIES, type Severity } from "../../checks/severity.ts";
import { failedChecks } from "../run.ts";
import { bySet, heading, isWork, median, notAnswered, table } from "../table.ts";
import { CHECKS } from "../options.ts";
import type { ClassifierResult, ClassifierRun } from "./run.ts";

export const MEANING: Record<Severity, string> = {
  missed: "Questions missed",
  extra: "Answers nobody needs",
  wrong_instruction: "Questions answered by the rules of another category",
  harmless: "Wrong category, but no answer either way",
};

const isWrong = (result: ClassifierResult) => result.severity !== null || failedChecks(result).length > 0;
function mistakes(answered: ClassifierResult[]): string[] {
  const rows = SEVERITIES.map((severity) => [MEANING[severity], ...bySet(answered.filter((one) => one.severity === severity))]);
  return ["", "## Mistakes in the category", "", ...table(["", "work", "control"], [...rows, ["All replies", ...bySet(answered)]])];
}

function checks(answered: ClassifierResult[]): string[] {
  const rows = CHECKS.classifier.flatMap((name) => {
    const checked = answered.filter((one) => one.checks[name]);
    const passed = checked.filter((one) => one.checks[name].pass);
    const [[work, control], [allWork, allControl]] = [bySet(passed), bySet(checked)];
    return checked.length > 0 ? [[name, `${work} of ${allWork}`, `${control} of ${allControl}`]] : [];
  });
  return ["", "## Checks passed", "", ...table(["", "work", "control"], rows)];
}

function confusion(answered: ClassifierResult[]): string[] {
  const pairs = new Map<string, ClassifierResult[]>();
  for (const one of answered.filter(({ checks }) => checks.category?.pass === false)) {
    const pair = `${one.case.expect.category.join(" or ")} | ${one.reply!.category ?? "(not readable)"}`;
    pairs.set(pair, [...(pairs.get(pair) ?? []), one]);
  }
  if (pairs.size === 0) return [];
  const rows = [...pairs].sort(([, a], [, b]) => b.length - a.length).map(([pair, results]) => [pair, ...bySet(results)]);
  return ["", "## What is taken for what", "", ...table(["Expected", "Got", "work", "control"], rows)];
}

function wrongCases(answered: ClassifierResult[], repeat: number): string[] {
  const weight = ({ severity }: ClassifierResult) => (severity === null ? SEVERITIES.length : SEVERITIES.indexOf(severity));
  const wrong = answered.filter((one) => isWork(one) && isWrong(one)).sort((a, b) => weight(a) - weight(b));
  if (wrong.length === 0) return [];
  const lines = wrong.map((one) => {
    const attempt = repeat > 1 ? ` (attempt ${one.attempt})` : "";
    const reasons = failedChecks(one).map((name) => `${name}: ${one.checks[name].reason}`);
    return `- ${one.severity ?? "other"}: ${one.case.id}${attempt}, "${one.case.target}": ${reasons.join("; ") || "the app answers it"}`;
  });
  return ["", "## Wrong in the work set", "", ...lines];
}

function unstable(answered: ClassifierResult[]): string[] {
  const replies = new Map<string, ClassifierResult[]>();
  for (const one of answered) replies.set(one.case.id, [...(replies.get(one.case.id) ?? []), one]);
  const differ = [...replies.values()]
    .filter((all) => new Set(all.map(({ reply }) => `${reply!.category} ${reply!.continues}`)).size > 1)
    .map(([first]) => first);
  if (differ.length === 0) return [];
  const [work, control] = bySet(differ);
  return ["", "## Answered differently each time", "", `${work} in the work set, ${control} in the control set:`, "", ...differ.filter(isWork).map((one) => `- ${one.case.id}`)];
}

export function summarize(run: ClassifierRun): string {
  const { options, timeout_ms, results } = run;
  const answered = results.filter(({ reply }) => reply !== null);
  const lines = [...heading(run), `- Right: ${answered.filter((one) => !isWrong(one)).length} of ${answered.length}`];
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
