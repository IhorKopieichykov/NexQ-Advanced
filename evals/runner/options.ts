import { parseArgs } from "node:util";

export const USAGE = `Usage: npm run evals -- classifier [options]

  --model <name>   a model of models.yaml
  --set <name>     only the cases of this set: work or control
  --tag <tag>      only the cases with this tag
  --case <id>      only this case
  --repeat <n>     ask every case n times`;

export interface Options {
  block: "classifier";
  model?: string;
  set?: string;
  tag?: string;
  case?: string;
  repeat: number;
}

export function readOptions(args: string[]): Options {
  const text = { type: "string" } as const;
  const { values, positionals } = parseArgs({
    args,
    allowPositionals: true,
    options: { model: text, set: text, tag: text, case: text, repeat: text },
  });
  if (positionals.length !== 1 || positionals[0] !== "classifier") throw new Error(USAGE);
  const repeat = Number(values.repeat ?? 1);
  if (!Number.isInteger(repeat) || repeat < 1) throw new Error("--repeat takes a whole number from 1");
  return { ...values, block: positionals[0], repeat };
}
