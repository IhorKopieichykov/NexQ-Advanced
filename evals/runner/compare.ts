// What a run is compared with: the same cases in the baseline.

import type { Baseline, CaseAnswers } from "./baseline.ts";
import type { Run } from "./run.ts";

export interface Comparison<Answer> {
  /** The cases that are the same in both. */
  shared: { before: CaseAnswers<Answer>; after: CaseAnswers<Answer> }[];
  edited: number;
  onlyInRun: number;
  onlyInBaseline: number;
}

export function compare<Answer>(before: CaseAnswers<Answer>[], after: CaseAnswers<Answer>[]): Comparison<Answer> {
  const old = new Map(before.map((one) => [one.id, one]));
  const inBoth = after.filter(({ id }) => old.has(id));
  const unchanged = inBoth.filter(({ id, case_hash }) => old.get(id)!.case_hash === case_hash);
  return {
    shared: unchanged.map((one) => ({ before: old.get(one.id)!, after: one })),
    edited: inBoth.length - unchanged.length,
    onlyInRun: after.length - inBoth.length,
    onlyInBaseline: before.length - inBoth.length,
  };
}

/** The first lines of a comparison: what is compared with what. */
export function comparisonHeading(baseline: Baseline<unknown>, run: Run, { shared, edited, onlyInRun, onlyInBaseline }: Comparison<unknown>, prompt: string): string[] {
  const failures = run.results.filter(({ error }) => error !== null).length;
  return [
    `# ${run.options.block}: the run of ${run.started_at} against the baseline`,
    "",
    `- Model: ${baseline.model.name} -> ${run.model.name}${JSON.stringify(baseline.model.model) === JSON.stringify(run.model.model) ? ", the same" : ", CHANGED"}`,
    `- Prompt: ${prompt}`,
    `- Code: ${baseline.commit} -> ${run.code.commit}${run.code.uncommitted_changes ? " with uncommitted changes" : ""}`,
    `- Compared: ${shared.length} cases. Left out: ${edited} edited, ${onlyInRun} new, ${onlyInBaseline} not in this run`,
    ...(failures > 0 ? [`- ${failures} request(s) of this run failed and are left out`] : []),
  ];
}
