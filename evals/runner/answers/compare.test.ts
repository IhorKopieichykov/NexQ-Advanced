import { makeBaseline } from "../baseline.ts";
import { answersByCase, changeOf, describeComparison } from "./compare.ts";
import { unfit } from "./score.ts";
import { aRun, threeTimes } from "./testing.ts";

const kept = (...failed: string[][]) => answersByCase(threeTimes(failed))[0].answers;
const wrong = ["invented"];
const baselineOf = (...args: Parameters<typeof aRun>) => makeBaseline([aRun(...args)], { answersByCase, unfit });

describe("changeOf", () => {
  it("takes one answer of three for chance", () => {
    expect(changeOf(kept([], [], []), kept(wrong, [], []))).toBe("same");
    expect(changeOf(kept([], [], []), kept(wrong, wrong, []))).toBe("worse");
    expect(changeOf(kept(wrong, wrong, wrong), kept(wrong, [], []))).toBe("better");
  });

  it("does not look at the form", () => {
    expect(changeOf(kept([], [], []), kept(["form"], ["form"], ["form"]))).toBe("same");
  });
});

describe("describeComparison", () => {
  const before = [...threeTimes([[], [], []]), ...threeTimes([[], [], []], { id: "hidden-case", set: "control", question: "Hidden words?" })];
  const after = [...threeTimes([wrong, wrong, []], { prompt: "q" }), ...threeTimes([wrong, wrong, wrong], { id: "hidden-case", set: "control", question: "Hidden words?" })];

  it("names the work questions and only counts the control ones", () => {
    const text = describeComparison(baselineOf(before), aRun(after));
    expect(text).toContain("- Prompt: CHANGED for 1 of 2 questions");
    expect(text).toContain("| **Right content** | 100% | 33% | 100% | 0% |");
    expect(text).toContain('- a, "How?": right -> invented');
    expect(text).toContain("| Worse | 1 | 1 |");
    expect(text).not.toMatch(/hidden/i);
  });

  it("refuses what was not judged, or by other criteria", () => {
    expect(() => describeComparison(baselineOf(before), aRun(after.map((one) => ({ ...one, verdicts: null }))))).toThrow("not judged");
    expect(() => describeComparison(baselineOf(before), aRun(after, { criteria: "other" }))).toThrow("different criteria");
  });
});

describe("a baseline of the answers", () => {
  it("needs a judge and three answers to each question", () => {
    expect(() => baselineOf(threeTimes([[], [], []]).map((one) => ({ ...one, verdicts: null })))).toThrow("a run is not judged");
    expect(() => baselineOf(threeTimes([[]]), { options: { block: "answers", repeat: 1 } })).toThrow("asked three times");
  });
});
