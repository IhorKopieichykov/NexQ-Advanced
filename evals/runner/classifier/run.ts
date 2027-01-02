import type { Severity } from "../../checks/severity.ts";
import type { Classification } from "../bridge.ts";
import { hash, type Result, type Run } from "../run.ts";
import type { ClassifierCase } from "./cases.ts";

export interface ClassifierResult extends Result {
  case: ClassifierCase;
  reply: Omit<Classification, "system"> | null;
  severity: Severity | null;
}

export interface ClassifierRun extends Run<ClassifierResult> {
  /** The time a meeting waits for a reply. */
  timeout_ms: number;
  /** The instructions, the same for every case. */
  system: string | null;
}

/** Changes when the case asks or expects something else, not with its tags. */
export function caseHash({ talk, previous, target, expect }: ClassifierCase): string {
  const lines = talk.map(({ who, ago, text }) => [who, ago, text]);
  return hash([lines, previous, target, expect.category, expect.continues]);
}
