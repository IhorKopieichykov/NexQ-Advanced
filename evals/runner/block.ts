import type { Baseline, CaseAnswers } from "./baseline.ts";
import type { AppInfo, Bridge } from "./bridge.ts";
import type { Case } from "./cases.ts";
import type { RunOptions } from "./options.ts";
import type { Run } from "./run.ts";

/** One part of the app that is measured apart from the others. */
export interface Block<OneRun extends Run, Answer> {
  /** Every case. Throws when the data has problems. */
  load: (evals: string, info: AppInfo) => Case[];
  run: (evals: string, bridge: Bridge, options: RunOptions) => Promise<OneRun>;
  summarize: (run: OneRun) => string;
  /** What a baseline keeps of the replies. */
  answersByCase: (results: OneRun["results"]) => CaseAnswers<Answer>[];
  describeComparison: (baseline: Baseline<Answer>, run: OneRun) => string;
  /** What keeps a run from being a baseline. */
  unfit?: (run: OneRun) => string[];
  runsInBaseline: number;
  /** How often every case is asked unless the command says so. */
  repeat: number;
}
