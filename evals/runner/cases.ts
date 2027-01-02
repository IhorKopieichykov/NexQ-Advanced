import { globSync, readFileSync } from "node:fs";
import path from "node:path";
import { parse } from "yaml";
import type { RunOptions } from "./options.ts";

/** Something said before the question, `ago` seconds earlier. */
export interface Line {
  who: "you" | "them";
  ago: number;
  text: string;
}

/** What the cases of every block have. */
export interface Case {
  id: string;
  /** Prompts are tuned on `work` only; `control` shows whether they got better in general. */
  set: "work" | "control";
  lang: "en" | "ru" | "uk";
  tags: string[];
  talk: Line[];
}

/** The cases of a folder as they are written. */
export function readWritten<Written>(folder: string): Written[] {
  const files = globSync("**/*.yaml", { cwd: folder }).sort();
  return files.flatMap((file) => parse(readFileSync(path.join(folder, file), "utf8")) ?? []);
}

export function pick<One extends Case>(cases: One[], options: RunOptions): One[] {
  return cases.filter(
    (one) =>
      (!options.set || one.set === options.set) &&
      (!options.tag || one.tags.includes(options.tag)) &&
      (!options.case || one.id === options.case),
  );
}
