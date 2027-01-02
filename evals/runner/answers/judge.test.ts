import { applyVerdicts, toJudge, type Verdicts } from "./judge.ts";
import { anAnswer, CRITERIA } from "./testing.ts";

const unjudged = { ...anAnswer({ failed: ["marker"] }), verdicts: null };
const good: Verdicts = { "q01-1": { invented: { verdict: "no" }, on_topic: { verdict: "yes" }, must_say_1: { verdict: "yes", quote: "a queue" } } };
const change = (given: object): Verdicts => ({ "q01-1": { ...good["q01-1"], ...given } });
const apply = (verdicts: Verdicts) => applyVerdicts([unjudged], verdicts, CRITERIA)[0];

describe("toJudge", () => {
  it("does not tell what the case is, what is expected or what the code found", () => {
    const text = JSON.stringify(toJudge([{ ...unjudged, case: { ...unjudged.case, id: "secret-id", set: "control", tags: ["secret-tag"] } }], CRITERIA, {}));
    expect(text).toContain("I used a queue.");
    expect(text).toContain("names a queue");
    for (const hidden of ["secret", "control", "marker", "system_design", "good"]) expect(text).not.toContain(hidden);
  });
});

describe("applyVerdicts", () => {
  it("turns verdicts into checks and keeps those of the code", () => {
    const { checks, verdicts } = apply(good);
    expect(Object.entries(checks).map(([name, { pass }]) => [name, pass])).toEqual([["marker", false], ["form", true], ["invented", true], ["on_topic", true], ["must_say", true]]);
    expect(verdicts).toEqual(good["q01-1"]);
  });

  it("tells what the judge found, with the quote", () => {
    const { checks } = apply(change({ invented: { verdict: "yes", quote: "I used" } }));
    expect(checks.invented).toEqual({ pass: false, reason: 'Is anything made up? yes, "I used"' });
  });

  it("can be told again after the judge changed their mind", () => {
    const once = apply(change({ on_topic: { verdict: "no" } }));
    expect(once.checks.on_topic.pass).toBe(false);
    expect(applyVerdicts([once], good, CRITERIA)[0].checks.on_topic.pass).toBe(true);
  });

  it("refuses verdicts that are missing, unknown or not about these answers", () => {
    expect(() => apply({})).toThrow("q01-1: no verdicts");
    expect(() => apply(change({ invented: undefined }))).toThrow("invented needs yes or no");
    expect(() => apply(change({ polite: { verdict: "yes" } }))).toThrow("polite was not asked");
    expect(() => apply({ ...good, "q09-1": {} })).toThrow("q09-1: there is no such answer");
  });

  it("refuses a quote the answer does not have, and a finding without one", () => {
    expect(() => apply(change({ invented: { verdict: "yes", quote: "I used Kafka" } }))).toThrow("quotes what the answer does not say");
    expect(() => apply(change({ invented: { verdict: "yes" } }))).toThrow("invented is yes and needs a quote");
  });
});
