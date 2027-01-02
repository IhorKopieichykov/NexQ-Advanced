import path from "node:path";
import { loadAnswerCases } from "./answers.ts";
import { makeBaseline, readBaseline, saveBaseline } from "./baseline.ts";
import { Bridge } from "./bridge.ts";
import { loadClassifierCases, runClassifier } from "./classifier.ts";
import { describeComparison } from "./compare.ts";
import { readCommand, type RunOptions } from "./options.ts";
import { lastRuns, saveRun } from "./run.ts";
import { summarize } from "./summary.ts";

const EVALS = path.join(import.meta.dirname, "..");
const REPOSITORY = path.join(EVALS, "..");
const RESULTS = path.join(EVALS, "results");
const BASELINES = path.join(EVALS, "baselines");

const shown = (file: string) => path.relative(REPOSITORY, file);

async function ask(options: RunOptions): Promise<void> {
  const bridge = Bridge.start(REPOSITORY);
  try {
    const run = await runClassifier(EVALS, bridge, options);
    const summary = summarize(run);
    const folder = saveRun(RESULTS, run, summary);
    console.log(`\n${summary}\nSaved to ${shown(folder)}`);
    if (run.results.some(({ error }) => error !== null)) process.exitCode = 1;
  } finally {
    await bridge.close();
  }
}

async function checkData(): Promise<void> {
  const bridge = Bridge.start(REPOSITORY);
  try {
    const info = await bridge.info();
    for (const [block, load] of Object.entries({ classifier: loadClassifierCases, answers: loadAnswerCases })) {
      try {
        console.log(`${block}: ${load(EVALS, info).length} cases, no mistakes`);
      } catch (error) {
        console.error(`${block}: ${(error as Error).message}`);
        process.exitCode = 1;
      }
    }
  } finally {
    await bridge.close();
  }
}

function keepBaseline(count: number): void {
  const baseline = makeBaseline(lastRuns(RESULTS, count));
  const file = saveBaseline(BASELINES, baseline);
  console.log(`Saved ${shown(file)} from the runs of ${baseline.runs.join(", ")}`);
}

function compareLast(model?: string): void {
  const [run] = lastRuns(RESULTS, 1);
  if (run.options.check) throw new Error("The last run has only some of the checks");
  console.log(describeComparison(readBaseline(BASELINES, run.options.block, model ?? run.model.name), run));
}

async function main(): Promise<void> {
  const command = readCommand(process.argv.slice(2));
  if (command.name === "run") await ask(command.options);
  else if (command.name === "check") await checkData();
  else if (command.name === "baseline") keepBaseline(command.runs);
  else compareLast(command.model);
}

// A wrong answer of the model is a result; the exit code is for a command that did not work.
main().catch((error: Error) => {
  console.error(`\n${error.message}`);
  process.exitCode = 1;
});
