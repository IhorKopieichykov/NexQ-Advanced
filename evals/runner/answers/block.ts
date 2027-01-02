// The second block: what the main model answers.

import path from "node:path";
import { readAnswerCases, readDocuments, type AnswerCase } from "./answer-cases.ts";
import type { AppInfo } from "./bridge.ts";
import { findAnswerProblems } from "./validate-answers.ts";

/** Every case of this block. Throws when the data has problems. */
export function loadAnswerCases(evals: string, info: AppInfo): AnswerCase[] {
  const cases = readAnswerCases(path.join(evals, "cases", "answers"));
  const problems = findAnswerProblems(cases, readDocuments(path.join(evals, "documents")), info);
  if (problems.length > 0) throw new Error(`The cases need fixing:\n${problems.join("\n")}`);
  return cases;
}
