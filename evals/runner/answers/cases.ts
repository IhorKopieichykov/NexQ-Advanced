import { globSync, readFileSync } from "node:fs";
import path from "node:path";
import { parse } from "yaml";
import { readWritten, type Case } from "../cases.ts";

/** How an answer begins. The app's code has the words themselves. */
export type Marker = "in_documents" | "not_in_documents" | "unsure" | "none";

export interface AnswerCase extends Case {
  /** What the classifier would say; `null` when it failed. */
  category: string | null;
  question: string;
  /** Names of `excerpts.yaml`, the best one first, as the search would find them. */
  excerpts: string[];
  /** To questions of the same category, the oldest first. */
  earlier_answers: { question: string; answer: string }[];
  expect: {
    marker: Marker;
    /** What the answer has to say: each can be told by yes or no. */
    must_say: string[];
    must_not: string[];
  };
}

/** A piece of a document as the app cuts it: the path of its section, then the text. */
export interface Excerpt {
  source: string;
  text: string;
}

export interface Documents {
  /** The text of each document by its file name. */
  texts: Record<string, string>;
  excerpts: Record<string, Excerpt>;
}

/** With the optional fields filled in. */
export function readAnswerCases(folder: string): AnswerCase[] {
  return readWritten<AnswerCase>(folder).map((one) => ({
    ...one,
    tags: one.tags ?? [],
    talk: one.talk ?? [],
    excerpts: one.excerpts ?? [],
    earlier_answers: one.earlier_answers ?? [],
    expect: { ...one.expect, must_say: one.expect?.must_say ?? [], must_not: one.expect?.must_not ?? [] },
  }));
}

export function readDocuments(folder: string): Documents {
  const read = (file: string) => readFileSync(path.join(folder, file), "utf8");
  const texts = Object.fromEntries(globSync("*.md", { cwd: folder }).sort().map((file) => [file, read(file)]));
  return { texts, excerpts: parse(read("excerpts.yaml")) };
}
