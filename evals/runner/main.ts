import path from "node:path";
import { checkCategory } from "../checks/category.ts";
import { Bridge } from "./bridge.ts";
import { pick, readCases } from "./cases.ts";
import { readModel, type Model } from "./models.ts";
import { readOptions, type Options } from "./options.ts";
import { evaluate } from "./promptfoo.ts";
import { saveRun } from "./report.ts";
import { findProblems } from "./validate.ts";

const EVALS = path.join(import.meta.dirname, "..");
const REPOSITORY = path.join(EVALS, "..");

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

/** Whether every case was answered, rightly or not. */
async function runClassifier(bridge: Bridge, options: Options): Promise<boolean> {
  const model = readModel(path.join(EVALS, "models.yaml"), options.block, options.model);
  const all = readCases(path.join(EVALS, "cases", options.block));
  const { categories } = await bridge.info();
  const problems = findProblems(all, categories.map(({ name }) => name));
  if (problems.length > 0) throw new Error(`The cases need fixing:\n${problems.join("\n")}`);
  const cases = pick(all, options);
  if (cases.length === 0) throw new Error("No case fits these options");

  await getReady(bridge, model.model);
  const startedAt = new Date();
  const outcomes = await evaluate({
    cases,
    ask: (one) => bridge.classify(model.model, one),
    checks: { category: (one, reply) => checkCategory(one.expect.category, reply.category) },
    repeat: options.repeat,
  });
  const { folder, summary } = saveRun(REPOSITORY, { startedAt, options, model, cases, outcomes });
  console.log(`\n${summary}\nSaved to ${path.relative(REPOSITORY, folder)}`);
  return outcomes.every((outcome) => outcome.error === null);
}

async function main(): Promise<void> {
  const options = readOptions(process.argv.slice(2));
  const bridge = Bridge.start(REPOSITORY);
  try {
    if (!(await runClassifier(bridge, options))) process.exitCode = 1;
  } finally {
    await bridge.close();
  }
}

// A wrong answer of the model is a result; the exit code is for a run that did not work.
main().catch((error: Error) => {
  console.error(`\n${error.message}`);
  process.exitCode = 1;
});
