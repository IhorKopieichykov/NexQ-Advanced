import type { CheckResult } from "./result.ts";

/** Whether the classifier told a cut sentence from a complete one. `null`: its reply could not be read. */
export function checkContinues(expected: boolean, actual: boolean | null): CheckResult {
  if (actual === null) return { pass: false, reason: "the reply could not be read" };
  const wanted = expected ? "is the rest of the previous sentence" : "stands alone";
  return { pass: actual === expected, reason: `the target ${wanted}, got continues: ${actual}` };
}
