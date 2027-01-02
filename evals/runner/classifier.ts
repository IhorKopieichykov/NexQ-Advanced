// The first block: what the classifier says about a sentence.

import path from "node:path";
import { checkCategory } from "../checks/category.ts";
import { checkContinues } from "../checks/continues.ts";
import { checkFormat } from "../checks/format.ts";
import { severityOf } from "../checks/severity.ts";
import { Bridge, type AppInfo, type Classification } from "./bridge.ts";
import { pick, readClassifierCases, type ClassifierCase } from "./cases.ts";
import { readModel, type Model } from "./models.ts";
import type { RunOptions } from "./options.ts";
import { evaluate, type Checks } from "./promptfoo.ts";
import { caseHash, codeVersion, hash, type Run } from "./run.ts";
import { findProblems } from "./validate-classifier.ts";

/** Finds a model that is missing or off before the cases, and has it loaded. */
async function getReady(bridge: Bridge, model: Model): Promise<void> {
  const called = `The model ${model.model} (${model.provider})`;
  const noAnswer = (error: Error) => {
    throw new Error(`${called} does not answer: ${error.message}`);
  };
  const models = await bridge.models(model).catch(noAnswer);
  // LM Studio answers for a model it does not have with the one that is loaded.
  if (!models.includes(model.model)) throw new Error(`${called} is not on its server. It has: ${models.join(", ")}`);
  await bridge.classify(model, { talk: [], previous: null, target: "Hello." }).catch(noAnswer);
}

/** Every case of this block. Throws when the data has problems. */
export function loadClassifierCases(evals: string, info: AppInfo): ClassifierCase[] {
  const cases = readClassifierCases(path.join(evals, "cases", "classifier"));
  const problems = findProblems(cases, info.categories);
  if (problems.length > 0) throw new Error(`The cases need fixing:\n${problems.join("\n")}`);
  return cases;
}

export async function runClassifier(evals: string, bridge: Bridge, options: RunOptions): Promise<Run> {
  const repository = path.join(evals, "..");
  const model = readModel(path.join(evals, "models.yaml"), options.block, options.model);
  const info: AppInfo = await bridge.info();
  const cases = pick(loadClassifierCases(evals, info), options);
  if (cases.length === 0) throw new Error("No case fits these options");

  const names = info.categories.map(({ name }) => name);
  const asks = ({ expect }: ClassifierCase) => info.categories.some(({ name, needs_answer }) => needs_answer && expect.category.includes(name));
  const checksOf = (one: ClassifierCase): Checks<Classification> => {
    const checks: Checks<Classification> = {
      format: ({ reply }) => checkFormat(reply, names),
      category: ({ category }) => checkCategory(one.expect.category, category),
      // Joining matters for a question alone.
      ...(asks(one) && { continues: ({ continues }) => checkContinues(one.expect.continues, continues) }),
    };
    return Object.fromEntries(Object.entries(checks).filter(([name]) => !options.check || name === options.check));
  };

  await getReady(bridge, model.model);
  const code = codeVersion(repository);
  const startedAt = new Date();
  const outcomes = await evaluate({ cases, ask: (one) => bridge.classify(model.model, one), checksOf, repeat: options.repeat });

  const byId = new Map(cases.map((one) => [one.id, one]));
  const system = outcomes.find(({ reply }) => reply)?.reply?.system ?? null;
  return {
    started_at: startedAt.toISOString(),
    code,
    options,
    model,
    timeout_ms: info.classifier.timeout_seconds * 1000,
    hashes: { prompt: system && hash(system), cases: hash(cases.map((one) => [one.id, caseHash(one)])) },
    system,
    results: outcomes.map(({ caseId, attempt, reply, error, checks }) => {
      const one = byId.get(caseId)!;
      const severity =
        reply && checks.category
          ? severityOf({ needsAnswer: asks(one), answers: reply.answers, rightCategory: checks.category.pass })
          : null;
      return { case: one, case_hash: caseHash(one), attempt, reply: reply && withoutSystem(reply), error, checks, severity };
    }),
  };
}

// It is kept once for the whole run.
function withoutSystem({ system: _, ...reply }: Classification): Omit<Classification, "system"> {
  return reply;
}
