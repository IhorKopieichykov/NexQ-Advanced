import { severityOf } from "./severity.ts";

describe("severityOf", () => {
  it("weighs a question by whether it is answered", () => {
    const question = { needsAnswer: true };
    expect(severityOf({ ...question, answers: true, rightCategory: true })).toBeNull();
    expect(severityOf({ ...question, answers: true, rightCategory: false })).toBe("wrong_instruction");
    expect(severityOf({ ...question, answers: false, rightCategory: false })).toBe("missed");
  });

  it("weighs the rest by whether it is left alone", () => {
    const rest = { needsAnswer: false };
    expect(severityOf({ ...rest, answers: false, rightCategory: true })).toBeNull();
    expect(severityOf({ ...rest, answers: false, rightCategory: false })).toBe("harmless");
    expect(severityOf({ ...rest, answers: true, rightCategory: false })).toBe("extra");
  });

  it("counts an answer the app gives in spite of the right category", () => {
    expect(severityOf({ needsAnswer: false, answers: true, rightCategory: true })).toBe("extra");
  });
});
