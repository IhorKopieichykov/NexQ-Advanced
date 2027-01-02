import { parseArgs, type ParseArgsConfig } from "node:util";

export const USAGE = `Usage: npm run evals -- <command> [options]

classifier           ask the classifier's model about its cases
answers              ask the main model the questions of an interview
  --model <name>     a model of models.yaml
  --set <name>       only the cases of this set: work or control
  --tag <tag>        only the cases with this tag
  --case <id>        only this case
  --check <name>     only this check; classifier: format, category or continues;
                     answers: marker, stops, language or form
  --repeat <n>       ask every case n times; answers are asked 3 times anyway

judge                write the last answers for a judge, with today's criteria
verdicts             take in what the judge wrote

baseline [block]     save the last runs as the baseline of their model; of the
                     block that ran last unless one is named
  --runs <n>         how many runs, as many as the block needs unless set

check                look for mistakes in the cases and documents, without a model

compare [block]      the last run against the baseline
  --model <name>     the baseline of another model`;

/** The checks a run can be limited to; those of a judge come later. */
export const CHECKS = {
  classifier: ["format", "category", "continues"],
  answers: ["marker", "stops", "language", "form"],
} as const;
export type BlockName = keyof typeof CHECKS;
export type CheckName = (typeof CHECKS)[BlockName][number];

/** What to ask. */
export interface RunOptions {
  block: BlockName;
  model?: string;
  set?: string;
  tag?: string;
  case?: string;
  check?: CheckName;
  repeat: number;
}

/** As the command has them: how often to ask may be left to the block. */
export type AskedOptions = Omit<RunOptions, "repeat"> & { repeat?: number };

export type Command =
  | { name: "run"; options: AskedOptions }
  | { name: "baseline"; block?: BlockName; runs?: number }
  | { name: "check" }
  | { name: "judge" }
  | { name: "verdicts" }
  | { name: "compare"; block?: BlockName; model?: string };

const text = { type: "string" } as const;

const isBlock = (name: string | undefined): name is BlockName => name !== undefined && name in CHECKS;

function parse<const Options extends NonNullable<ParseArgsConfig["options"]>>(args: string[], options: Options) {
  return parseArgs({ args, options }).values;
}

function count(option: string, value: string): number {
  const number = Number(value);
  if (!Number.isInteger(number) || number < 1) throw new Error(`--${option} takes a whole number from 1`);
  return number;
}

export function readCommand([name, ...args]: string[]): Command {
  if (isBlock(name)) {
    const { repeat, check, ...rest } = parse(args, { model: text, set: text, tag: text, case: text, check: text, repeat: text });
    const known = CHECKS[name].find((one) => one === check);
    if (check !== undefined && !known) throw new Error(`--check takes ${CHECKS[name].join(", ")}`);
    return { name: "run", options: { ...rest, check: known, block: name, repeat: repeat === undefined ? undefined : count("repeat", repeat) } };
  }
  const block = isBlock(args[0]) ? args[0] : undefined;
  const options = block ? args.slice(1) : args;
  switch (name) {
    case "baseline": {
      const { runs } = parse(options, { runs: text });
      return { name, block, runs: runs === undefined ? undefined : count("runs", runs) };
    }
    case "check":
    case "judge":
    case "verdicts":
      parse(args, {});
      return { name };
    case "compare":
      return { name, block, model: parse(options, { model: text }).model };
    default:
      throw new Error(USAGE);
  }
}
