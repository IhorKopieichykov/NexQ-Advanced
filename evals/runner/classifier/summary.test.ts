import { summarize } from "./summary.ts";
import { aResult, aRun } from "./testing.ts";

const missed = { category: "statement", severity: "missed" } as const;

describe("summarize", () => {
  it("names the work cases and only counts the control ones", () => {
    const text = summarize(aRun({ results: [aResult(missed), aResult({ ...missed, id: "hidden-case", set: "control", target: "Hidden words?" })] }));
    expect(text).toContain("| Questions missed | 1 | 1 |");
    expect(text).toContain('- missed: a, "How?"');
    expect(text).not.toMatch(/hidden/i);
  });

  it("keeps a failed request apart from the mistakes", () => {
    const text = summarize(aRun({ results: [aResult(), { ...aResult({ id: "b" }), reply: null, error: "off", checks: {} }] }));
    expect(text).toContain("- Right: 1 of 1");
    expect(text).toContain("- 1 time(s): off");
  });

  it("finds the cases that are answered differently", () => {
    const text = summarize(aRun({ options: { block: "classifier", repeat: 2 }, results: [aResult(), { ...aResult(missed), attempt: 2 }] }));
    expect(text).toContain("1 in the work set, 0 in the control set");
  });
});
