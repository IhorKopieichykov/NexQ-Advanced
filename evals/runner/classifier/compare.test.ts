import { makeBaseline } from "../baseline.ts";
import { compare } from "../compare.ts";
import { answersByCase, changeOf, describeComparison } from "./compare.ts";
import { aResult, aRun } from "./testing.ts";

const answers = (...severities: Parameters<typeof aResult>[0][]) => answersByCase(severities.map(aResult))[0].answers;
const right = {};
const missed = { category: "statement", severity: "missed" } as const;
const wrong = { category: "live_coding", severity: "wrong_instruction" } as const;

describe("changeOf", () => {
  it("tells what was fixed from what was broken", () => {
    expect(changeOf(answers(missed, missed), answers(right))).toBe("fixed");
    expect(changeOf(answers(right, right), answers(missed))).toBe("broken");
    expect(changeOf(answers(right, right), answers(right))).toBe("same");
  });

  it("sees a mistake become another one", () => {
    expect(changeOf(answers(missed), answers(wrong))).toBe("other_mistake");
    expect(changeOf(answers(missed, wrong), answers(wrong))).toBe("same");
  });

  it("does not trust a case that is right only sometimes", () => {
    expect(changeOf(answers(right, missed), answers(right))).toBe("unstable");
    expect(changeOf(answers(right), answers(right, missed))).toBe("unstable");
  });
});

describe("compare", () => {
  it("leaves out the cases that are not the same in both", () => {
    const before = answersByCase([aResult(), aResult({ id: "b" }), aResult({ id: "gone" })]);
    const after = answersByCase([aResult(), aResult({ id: "b", case_hash: "edited" }), aResult({ id: "new" })]);
    const { shared, ...counts } = compare(before, after);
    expect(shared.map((one) => one.after.id)).toEqual(["a"]);
    expect(counts).toEqual({ edited: 1, onlyInRun: 1, onlyInBaseline: 1 });
  });
});

describe("describeComparison", () => {
  it("names the work cases and only counts the control ones", () => {
    const secret = { id: "hidden-case", set: "control", target: "Hidden words?" } as const;
    const baseline = makeBaseline([aRun({ results: [aResult(), aResult(secret)] })], { answersByCase });
    const text = describeComparison(baseline, aRun({ results: [aResult(missed), aResult({ ...secret, ...missed })] }));
    expect(text).toContain('- a, "How?": right -> missed (statement, continues: false)');
    expect(text).toContain("| Broken | 1 | 1 |");
    expect(text).not.toMatch(/hidden/i);
  });
});
