import { summarize } from "./summary.ts";
import { anAnswer, aRun, threeTimes } from "./testing.ts";

describe("summarize", () => {
  it("counts what is said apart from how it is laid out", () => {
    const text = summarize(aRun([...threeTimes([["form"], [], ["marker"]])]));
    expect(text).toContain("| **Content** | 2 of 3 (67%) | - |");
    expect(text).toContain("| **Form** | 2 of 3 (67%) | - |");
    expect(text).toContain("Right only sometimes: 1 question(s) of the work set, 0 of the control set.");
  });

  it("names the work questions and only counts the control ones", () => {
    const hidden = { id: "hidden-case", set: "control", question: "Hidden words?" } as const;
    const text = summarize(aRun([...threeTimes([["invented"], [], []]), ...threeTimes([["invented"], [], []], hidden)]));
    expect(text).toContain('- a, "How?": 2 of 3 right\n  - 1, invented: about invented');
    expect(text).toContain("| invented | Makes up a fact about the user | 1 of 3 (33%) | 1 of 3 (33%) |");
    expect(text).not.toMatch(/hidden/i);
  });

  it("says so when nobody has judged the answers", () => {
    expect(summarize(aRun([{ ...anAnswer(), verdicts: null }]))).toContain("Not judged yet");
    expect(summarize(aRun([anAnswer()]))).not.toContain("Not judged yet");
  });

  it("keeps a failed request apart from the mistakes", () => {
    const text = summarize(aRun([anAnswer(), { ...anAnswer({ id: "b" }), reply: null, error: "off", checks: {}, verdicts: null }]));
    expect(text).toContain("| **Content** | 1 of 1 (100%) | - |");
    expect(text).toContain("- 1 time(s): off");
    expect(text).not.toContain("Not judged yet");
  });
});
