// The second block: what the main model answers.

import path from "node:path";
import { checkForm } from "../../checks/form.ts";
import { checkLanguage } from "../../checks/language.ts";
import { checkMarker, checkStops, readMarker, type Markers } from "../../checks/marker.ts";
import type { Block } from "../block.ts";
import type { AppInfo, Bridge } from "../bridge.ts";
import { pick } from "../cases.ts";
import { getReady, readModel } from "../models.ts";
import type { RunOptions } from "../options.ts";
import { evaluate, type Checks } from "../promptfoo.ts";
import { codeVersion, hash } from "../run.ts";
import { readAnswerCases, readDocuments, type AnswerCase } from "./cases.ts";
import { answersByCase, describeComparison, type Answer } from "./compare.ts";
import { criteriaOf } from "./files.ts";
import { caseHash, type Answered, type AnswersRun } from "./run.ts";
import { unfit, words } from "./score.ts";
import { summarize } from "./summary.ts";
import { findAnswerProblems } from "./validate.ts";

const documentsOf = (evals: string) => readDocuments(path.join(evals, "documents"));

function load(evals: string, info: AppInfo): AnswerCase[] {
  const cases = readAnswerCases(path.join(evals, "cases", "answers"));
  criteriaOf(evals); // Throws when the file cannot be read: better now than after the run.
  const problems = findAnswerProblems(cases, documentsOf(evals), info);
  if (problems.length > 0) throw new Error(`The cases need fixing:\n${problems.join("\n")}`);
  return cases;
}

/** Without the fact there is nothing more to say, unless the question has a general part. A hint is for questions about the person. */
const endsWithoutTheFact = ({ category, expect }: AnswerCase) => (category === "technical_experience" || category === null) && expect.must_say.length === 0;

function checksOf(one: AnswerCase, markers: Markers, only?: string): Checks<Answered> {
  const checks: Checks<Answered> = {
    marker: ({ text }) => checkMarker(one.expect.marker, text, markers),
    ...(endsWithoutTheFact(one) && { stops: ({ text }) => checkStops(text, markers) }),
    language: ({ text }) => checkLanguage(one.lang, readMarker(text, markers).rest),
    form: ({ text, truncated }) => checkForm({ text: readMarker(text, markers).rest, truncated }),
  };
  return Object.fromEntries(Object.entries(checks).filter(([name]) => !only || name === only));
}

async function run(evals: string, bridge: Bridge, options: RunOptions): Promise<AnswersRun> {
  const model = readModel(path.join(evals, "models.yaml"), options.block, options.model);
  const info = await bridge.info();
  const { markers, time_limit_ms } = info.answers;
  const cases = pick(load(evals, info), options);
  if (cases.length === 0) throw new Error("No case fits these options");
  const { excerpts } = documentsOf(evals);

  await getReady(bridge, model.model);
  const code = codeVersion(path.join(evals, ".."));
  const startedAt = new Date();
  const outcomes = await evaluate<AnswerCase, Answered>({
    cases,
    ask: (one) => bridge.answer(model.model, { ...one, excerpts: one.excerpts.map((name) => excerpts[name]) }),
    checksOf: (one) => checksOf(one, markers, options.check),
    repeat: options.repeat,
  });

  const byId = new Map(cases.map((one) => [one.id, one]));
  const prompts = new Map(outcomes.flatMap(({ caseId, reply }) => (reply ? [[caseId, [reply.system, reply.user]] as const] : [])));
  return {
    started_at: startedAt.toISOString(),
    code,
    options,
    model,
    time_limit_ms,
    hashes: { prompt: hash([...prompts]), cases: hash(cases.map((one) => [one.id, caseHash(one, excerpts)])) },
    results: outcomes.map(({ caseId, attempt, reply, error, checks }) => {
      const one = byId.get(caseId)!;
      // A marker alone has no language and nothing to lay out.
      const length = reply && words(reply.text, markers);
      const { language: _, form: __, ...ofMarker } = checks;
      return { case: one, case_hash: caseHash(one, excerpts), attempt, reply: reply && { ...reply, words: length! }, error, checks: length === 0 ? ofMarker : checks, verdicts: null };
    }),
  };
}

export const answers: Block<AnswersRun, Answer> = { load, run, summarize, answersByCase, describeComparison, unfit, runsInBaseline: 1, repeat: 3 };
