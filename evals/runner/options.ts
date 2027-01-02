import { parseArgs, type ParseArgsConfig } from "node:util";

export const USAGE = `Usage: npm run evals -- <command> [options]

classifier           ask the model about the cases
  --model <name>     a model of models.yaml
  --set <name>       only the cases of this set: work or control
  --tag <tag>        only the cases with this tag
  --case <id>        only this case
  --check <name>     only this check: format, category or continues
  --repeat <n>       ask every case n times

baseline             save the last runs as the baseline of their model
  --runs <n>         how many runs, 3 unless set

check                look for mistakes in the cases and documents, without a model

compare              the last run against the baseline
  --model <name>     the baseline of another model`;

export const CHECKS = ["format", "category", "continues"] as const;
export type CheckName = (typeof CHECKS)[number];

/** What to ask. */
export interface RunOptions {
  block: "classifier";
  model?: string;
  set?: string;
  tag?: string;
  case?: string;
  check?: CheckName;
  repeat: number;
}

export type Command =
  | { name: "run"; options: RunOptions }
  | { name: "baseline"; runs: number }
  | { name: "check" }
  | { name: "compare"; model?: string };

const text = { type: "string" } as const;

function parse<const Options extends NonNullable<ParseArgsConfig["options"]>>(args: string[], options: Options) {
  return parseArgs({ args, options }).values;
}

function count(option: string, value: string | undefined, otherwise: number): number {
  const number = Number(value ?? otherwise);
  if (!Number.isInteger(number) || number < 1) throw new Error(`--${option} takes a whole number from 1`);
  return number;
}

export function readCommand([name, ...args]: string[]): Command {
  switch (name) {
    case "classifier": {
      const { repeat, check, ...rest } = parse(args, { model: text, set: text, tag: text, case: text, check: text, repeat: text });
      const known = CHECKS.find((one) => one === check);
      if (check !== undefined && !known) throw new Error(`--check takes ${CHECKS.join(", ")}`);
      return { name: "run", options: { ...rest, check: known, block: name, repeat: count("repeat", repeat, 1) } };
    }
    case "baseline":
      return { name, runs: count("runs", parse(args, { runs: text }).runs, 3) };
    case "check":
      parse(args, {});
      return { name };
    case "compare":
      return { name, model: parse(args, { model: text }).model };
    default:
      throw new Error(USAGE);
  }
}
