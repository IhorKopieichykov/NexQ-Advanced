import { expect, it } from "vitest";
import { getScenarioById } from "./scenarios";

it("the Interview prompt from its file is clean text, the same on every system", () => {
  const prompt = getScenarioById("interview")!.system_prompt;
  expect(prompt).toMatch(/^This is a live job interview\./);
  expect(prompt).toBe(prompt.trim());
  expect(prompt).not.toContain("\r");
});
