// The only file that knows promptfoo: it turns cases into its tests and its
// results back into ours.

import path from "node:path";
import type { AssertionValueFunctionContext } from "promptfoo";
import type { CheckResult } from "../checks/result.ts";

/** One question to the model and what the checks made of the reply. */
export interface Outcome<Reply> {
  caseId: string;
  /** Which time the case was asked, from 1. */
  attempt: number;
  /** `null` when the model could not be asked. */
  reply: Reply | null;
  /** Why there is no reply: a failed request, not a bad answer. */
  error: string | null;
  /** By the name of the check. */
  checks: Record<string, CheckResult>;
}

/** By the name of the check. */
export type Checks<Reply> = Record<string, (reply: Reply) => CheckResult>;

interface Plan<Case, Reply> {
  cases: Case[];
  ask: (one: Case) => Promise<Reply>;
  /** The checks that fit a case. */
  checksOf: (one: Case) => Checks<Reply>;
  repeat: number;
}

async function loadPromptfoo() {
  // Read while it loads: nothing is sent, and nothing is kept in the home folder.
  process.env.PROMPTFOO_CONFIG_DIR = path.join(import.meta.dirname, "..", ".promptfoo");
  process.env.PROMPTFOO_DISABLE_TELEMETRY = "1";
  process.env.PROMPTFOO_DISABLE_UPDATE = "1";
  return (await import("promptfoo")).default;
}

export async function evaluate<Case extends { id: string }, Reply extends object>(
  { cases, ask, checksOf, repeat }: Plan<Case, Reply>,
): Promise<Outcome<Reply>[]> {
  const promptfoo = await loadPromptfoo();
  const byId = new Map(cases.map((one) => [one.id, one]));

  // promptfoo knows a case by its id alone: it would read templates in the texts.
  const provider = async (id: string) => {
    try {
      return { output: await ask(byId.get(id)!) };
    } catch (error) {
      return { error: (error as Error).message };
    }
  };
  const assertions = (one: Case) =>
    Object.entries(checksOf(one)).map(([name, check]) => ({
      type: "javascript" as const,
      metric: name,
      value: (_text: string, context: AssertionValueFunctionContext) => {
        const { pass, reason } = check(context.providerResponse?.output as Reply);
        return { pass, reason, score: pass ? 1 : 0 };
      },
    }));

  const evaluation = await promptfoo.evaluate(
    {
      prompts: ["{{id}}"],
      providers: [provider],
      tests: cases.map((one) => ({ description: one.id, vars: { id: one.id }, assert: assertions(one) })),
    },
    { maxConcurrency: 1, cache: false, repeat, showProgressBar: false },
  );
  const { results } = await evaluation.toEvaluateSummary();

  return results.map((result) => {
    const checked = result.gradingResult?.componentResults ?? [];
    const error = result.response?.error ?? null;
    return {
      caseId: String(result.vars.id),
      attempt: (result.repeatIndex ?? 0) + 1,
      reply: error === null ? (result.response?.output as Reply) : null,
      error,
      checks: Object.fromEntries(checked.map(({ assertion, pass, reason }) => [assertion?.metric, { pass, reason }])),
    };
  });
}
