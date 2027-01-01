export interface CheckResult {
  pass: boolean;
  reason: string;
}

/** Whether the classifier named one of the categories that fit. `null`: its reply could not be read. */
export function checkCategory(expected: string[], actual: string | null): CheckResult {
  const wanted = expected.join(" or ");
  if (actual === null) return { pass: false, reason: `expected ${wanted}, the reply could not be read` };
  return { pass: expected.includes(actual), reason: `expected ${wanted}, got ${actual}` };
}
