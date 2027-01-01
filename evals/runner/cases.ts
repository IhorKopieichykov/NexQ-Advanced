import { globSync, readFileSync } from "node:fs";
import path from "node:path";
import { parse } from "yaml";
import type { RunOptions } from "./options.ts";

/** Something said before the judged sentence, `ago` seconds earlier. */
export interface Line {
  who: "you" | "them";
  ago: number;
  text: string;
}

export interface ClassifierCase {
  id: string;
  /** Prompts are tuned on `work` only; `control` shows whether they got better in general. */
  set: "work" | "control";
  lang: "en" | "ru" | "uk";
  tags: string[];
  talk: Line[];
  /** The last sentence of the other side before the target. */
  previous: string | null;
  target: string;
  expect: {
    /** Every category that fits. */
    category: string[];
    /** Whether the target is the rest of `previous`, which the speech recognizer cut in two. */
    continues: boolean;
  };
}

/** The cases of a folder as they are written, with the optional fields filled in. */
export function readCases(folder: string): ClassifierCase[] {
  const files = globSync("**/*.yaml", { cwd: folder }).sort();
  const written = files.flatMap((file) => parse(readFileSync(path.join(folder, file), "utf8")) ?? []);
  return written.map((one) => ({ tags: [], talk: [], previous: null, ...one, expect: { continues: false, ...one.expect } }));
}

export function pick(cases: ClassifierCase[], options: RunOptions): ClassifierCase[] {
  return cases.filter(
    (one) =>
      (!options.set || one.set === options.set) &&
      (!options.tag || one.tags.includes(options.tag)) &&
      (!options.case || one.id === options.case),
  );
}
