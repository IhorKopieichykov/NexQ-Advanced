import path from "node:path";
import { answers } from "./answers/block.ts";
import { takeVerdicts, writeForJudge } from "./answers/files.ts";
import { makeBaseline, readBaseline, saveBaseline } from "./baseline.ts";
import type { Block } from "./block.ts";
import { Bridge } from "./bridge.ts";
import { classifier } from "./classifier/block.ts";
import { readCommand, type AskedOptions, type BlockName } from "./options.ts";
import { lastRuns, saveRun } from "./run.ts";

const EVALS = path.join(import.meta.dirname, "..");
const REPOSITORY = path.join(EVALS, "..");
const RESULTS = path.join(EVALS, "results");
const BASELINES = path.join(EVALS, "baselines");

// Each block knows its own runs; a saved run says which block it is of.
const BLOCKS: Record<BlockName, Block<any, any>> = { classifier, answers };

const shown = (file: string) => path.relative(REPOSITORY, file);

async function withBridge(work: (bridge: Bridge) => Promise<void>): Promise<void> {
  const bridge = Bridge.start(REPOSITORY);
  try {
    await work(bridge);
  } finally {
    await bridge.close();
  }
}

async function ask(bridge: Bridge, options: AskedOptions): Promise<void> {
  const block = BLOCKS[options.block];
  const run = await block.run(EVALS, bridge, { ...options, repeat: options.repeat ?? block.repeat });
  const summary = block.summarize(run);
  const folder = saveRun(RESULTS, run, summary);
  console.log(`\n${summary}\nSaved to ${shown(folder)}`);
  if (run.results.some(({ error }: { error: string | null }) => error !== null)) process.exitCode = 1;
}

async function checkData(bridge: Bridge): Promise<void> {
  const info = await bridge.info();
  for (const [name, block] of Object.entries(BLOCKS)) {
    try {
      console.log(`${name}: ${block.load(EVALS, info).length} cases, no mistakes`);
    } catch (error) {
      console.error(`${name}: ${(error as Error).message}`);
      process.exitCode = 1;
    }
  }
}

/** The block that is named, or the one that ran last. */
const blockOf = (name?: BlockName): BlockName => name ?? lastRuns(RESULTS, 1)[0].run.options.block;

function keepBaseline(name: BlockName, count?: number): void {
  const block = BLOCKS[name];
  const runs = lastRuns(RESULTS, count ?? block.runsInBaseline, name).map(({ run }) => run);
  const baseline = makeBaseline(runs, block);
  const file = saveBaseline(BASELINES, baseline);
  console.log(`Saved ${shown(file)} from the runs of ${baseline.runs.join(", ")}`);
}

function compareLast(name: BlockName, model?: string): void {
  const [{ run }] = lastRuns(RESULTS, 1, name);
  if (run.options.check) throw new Error("The last run has only some of the checks");
  console.log(BLOCKS[name].describeComparison(readBaseline(BASELINES, name, model ?? run.model.name), run));
}

async function main(): Promise<void> {
  const command = readCommand(process.argv.slice(2));
  if (command.name === "run") await withBridge((bridge) => ask(bridge, command.options));
  else if (command.name === "check") await withBridge(checkData);
  else if (command.name === "judge") console.log(`Wrote ${shown(writeForJudge(EVALS, lastRuns(RESULTS, 1, "answers")[0]))}`);
  else if (command.name === "verdicts") console.log(takeVerdicts(EVALS, lastRuns(RESULTS, 1, "answers")[0]));
  else if (command.name === "baseline") keepBaseline(blockOf(command.block), command.runs);
  else compareLast(blockOf(command.block), command.model);
}

// A wrong answer of the model is a result; the exit code is for a command that did not work.
main().catch((error: Error) => {
  console.error(`\n${error.message}`);
  process.exitCode = 1;
});
