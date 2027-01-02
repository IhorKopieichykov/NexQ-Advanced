// Made-up runs for the unit tests.

import type { ClassifierCase } from "./cases.ts";
import type { ClassifierResult, ClassifierRun } from "./run.ts";

interface Said {
  id?: string;
  set?: ClassifierCase["set"];
  target?: string;
  case_hash?: string;
  category?: string;
  severity?: ClassifierResult["severity"];
}

/** A reply to a question of system design, right unless told otherwise. */
export function aResult({ id = "a", set = "work", target = "How?", case_hash = "h", category = "system_design", severity = null }: Said = {}): ClassifierResult {
  return {
    case: { id, set, lang: "en", tags: [], talk: [], previous: null, target, expect: { category: ["system_design"], continues: false } },
    case_hash,
    attempt: 1,
    reply: { user: "the whole message", reply: "{}", category, continues: false, answers: true, took_ms: 200, tokens: { input: 10, output: 2 } },
    error: null,
    checks: { category: { pass: severity === null, reason: `got ${category}` } },
    severity,
  };
}

export function aRun(change: Partial<ClassifierRun> = {}): ClassifierRun {
  return {
    started_at: "2027-01-01",
    code: { commit: "1", uncommitted_changes: false },
    options: { block: "classifier", repeat: 1 },
    model: { name: "small", model: { provider: "lm_studio", model: "small" } },
    timeout_ms: 2000,
    hashes: { prompt: "p", cases: "c" },
    system: "rules",
    results: [aResult()],
    ...change,
  };
}
