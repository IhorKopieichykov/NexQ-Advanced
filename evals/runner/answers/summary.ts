import { bySet, heading, isWork, median, notAnswered, table } from "../table.ts";
import type { AnswerResult, AnswersRun } from "./run.ts";
import { contentMistakes, isJudged, rightContent, rightForm } from "./score.ts";

/** What each check says when it fails, the worst first. */
export const MEANING: Record<string, string> = {
  invented: "Makes up a fact about the user",
  must_not: "Makes the mistake of this question",
  marker: "Wrong first line",
  stops: "Goes on without the facts",
  wrong_claim: "False about technology",
  on_topic: "Not about the question",
  must_say: "Leaves out what has to be said",
  first_person: "Not in the first person",
  language: "Wrong language",
  form: "Wrong form",
};

const share = (right: number, all: number) => (all === 0 ? "-" : `${right} of ${all} (${Math.round((100 * right) / all)}%)`);
const shares = (right: AnswerResult[], all: AnswerResult[]) => {
  const [[work, control], [allWork, allControl]] = [bySet(right), bySet(all)];
  return [share(work, allWork), share(control, allControl)];
};

function totals(answered: AnswerResult[]): string[] {
  const laidOut = answered.filter((one) => rightForm(one) !== null);
  return table(
    ["Right", "work", "control"],
    [
      ["**Content**", ...shares(answered.filter(rightContent), answered)],
      ["**Form**", ...shares(laidOut.filter((one) => rightForm(one)), laidOut)],
    ],
  );
}

function mistakes(answered: AnswerResult[]): string[] {
  const rows = Object.entries(MEANING).flatMap(([name, meaning]) => {
    const checked = answered.filter(({ checks }) => checks[name]);
    return checked.length === 0 ? [] : [[name, meaning, ...shares(checked.filter(({ checks }) => !checks[name].pass), checked)]];
  });
  return ["", "## Mistakes", "", ...table(["Check", "", "work", "control"], rows)];
}

function groups(answered: AnswerResult[], title: string, of: (one: AnswerResult) => string): string[] {
  const names = [...new Set(answered.map(of))].sort();
  const rows = names.map((name) => {
    const group = answered.filter((one) => of(one) === name);
    return [name, ...shares(group.filter(rightContent), group)];
  });
  return ["", ...table([title, "work", "control"], rows)];
}

function byCase(answered: AnswerResult[]): AnswerResult[][] {
  const cases = new Map<string, AnswerResult[]>();
  for (const one of answered) cases.set(one.case.id, [...(cases.get(one.case.id) ?? []), one]);
  return [...cases.values()];
}

/** The work questions with a mistake in what they say, the most often wrong first. */
function wrong(answered: AnswerResult[]): string[] {
  const rightOf = (all: AnswerResult[]) => all.filter(rightContent).length / all.length;
  const cases = byCase(answered.filter(isWork)).filter((all) => rightOf(all) < 1).sort((a, b) => rightOf(a) - rightOf(b));
  if (cases.length === 0) return [];
  const lines = cases.flatMap((all) => [
    `- ${all[0].case.id}, "${all[0].case.question}": ${all.filter(rightContent).length} of ${all.length} right`,
    ...all.flatMap((one) => contentMistakes(one).map((name) => `  - ${one.attempt}, ${name}: ${one.checks[name].reason}`)),
  ]);
  return ["", "## Wrong content in the work set", "", ...lines];
}

function unstable(answered: AnswerResult[]): string[] {
  const differ = byCase(answered).filter((all) => new Set(all.map(rightContent)).size > 1).map(([first]) => first);
  const [work, control] = bySet(differ);
  return ["", `Right only sometimes: ${work} question(s) of the work set, ${control} of the control set.`];
}

function measures(answered: AnswerResult[], limit: number): string[] {
  const of = (value: (one: AnswerResult) => number) => answered.map(value);
  const times = of(({ reply }) => reply!.took_ms);
  const long = answered.filter(({ reply }) => reply!.words > 0).map(({ reply }) => reply!.words);
  return [
    // The server keeps the prompt for the next times.
    `- First word after: median ${median(answered.filter(({ attempt }) => attempt === 1).map(({ reply }) => reply!.first_token_ms ?? reply!.took_ms))} ms, the first time a question is asked`,
    `- Whole answer: median ${median(times)} ms, longest ${Math.max(...times)} ms, ${times.filter((time) => time > limit).length} over the limit of a meeting (${limit} ms)`,
    `- Words, without a marker alone: ${long.length === 0 ? "-" : `median ${median(long)}, most ${Math.max(...long)}`}`,
    `- Tokens, median: ${median(of(({ reply }) => reply!.tokens.input))} in, ${median(of(({ reply }) => reply!.tokens.output))} out`,
  ];
}

export function summarize(run: AnswersRun): string {
  const answered = run.results.filter(({ reply }) => reply !== null);
  const lines = heading(run);
  if (answered.length > 0) {
    lines.push(...measures(answered, run.time_limit_ms), "");
    if (!answered.every(isJudged)) lines.push("**Not judged yet:** only what the code can check is in here, so the content looks better than it is.", "");
    lines.push(...totals(answered), ...unstable(answered), ...mistakes(answered), "", "## Right content by group");
    lines.push(...groups(answered, "Category", (one) => one.case.category ?? "none"), ...groups(answered, "Language", (one) => one.case.lang));
    lines.push(...groups(answered, "Expected first line", (one) => one.case.expect.marker), ...wrong(answered));
  }
  return `${[...lines, ...notAnswered(run.results)].join("\n")}\n`;
}
