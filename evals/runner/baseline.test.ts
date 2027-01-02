import { makeBaseline, problemsOf } from "./baseline.ts";
import { answersByCase } from "./classifier/compare.ts";
import { aResult, aRun } from "./classifier/testing.ts";

describe("makeBaseline", () => {
  it("keeps the replies of every run, the oldest first, without the texts", () => {
    const newer = aRun({ started_at: "2027-01-02", results: [aResult({ category: "statement", severity: "missed" })] });
    const baseline = makeBaseline([newer, aRun({ started_at: "2027-01-01" })], { answersByCase });
    expect(baseline.runs).toEqual(["2027-01-01", "2027-01-02"]);
    expect(baseline.cases[0].answers.map(({ severity }) => severity)).toEqual([null, "missed"]);
    expect(JSON.stringify(baseline)).not.toContain("the whole message");
  });

  it("refuses runs that say too little", () => {
    const run = aRun();
    expect(problemsOf([run, run])).toEqual([]);
    expect(problemsOf([aRun({ options: { ...run.options, tag: "short" } })])).toEqual(["a run has only some of the cases or checks"]);
    expect(problemsOf([aRun({ results: [{ ...aResult(), reply: null, error: "off" }] })])).toEqual(["a run has requests without a reply"]);
    expect(problemsOf([aRun({ code: { commit: "1", uncommitted_changes: true } })])).toEqual(["a run was made with uncommitted changes"]);
  });

  it("refuses runs that differ", () => {
    const other = aRun({ code: { commit: "2", uncommitted_changes: false }, hashes: { prompt: "q", cases: "d" } });
    expect(problemsOf([aRun(), other])).toEqual(["the runs have different code", "the runs have different prompts", "the runs have different cases"]);
    expect(() => makeBaseline([aRun(), other], { answersByCase })).toThrow("cannot be a baseline");
  });
});
