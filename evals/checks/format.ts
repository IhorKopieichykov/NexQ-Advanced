import type { CheckResult } from "./result.ts";

const wrong = (reason: string): CheckResult => ({ pass: false, reason });

/**
 * Whether the model's own words are what it was asked for. The app asks once
 * more after a reply it cannot read, and takes one without `continues`.
 */
export function checkFormat(reply: string, categories: string[]): CheckResult {
  let object;
  try {
    // Like the app, it takes an object in a code fence.
    object = JSON.parse(reply.slice(reply.indexOf("{"), reply.lastIndexOf("}") + 1));
  } catch {
    return wrong("there is no JSON object in the reply");
  }
  if (!categories.includes(object.category)) return wrong(`category is ${JSON.stringify(object.category)}`);
  if (typeof object.continues !== "boolean") return wrong(`continues is ${JSON.stringify(object.continues)}`);
  return { pass: true, reason: "the reply has both fields" };
}
