import { checkCategory } from "./category.ts";

describe("checkCategory", () => {
  it("accepts any of the categories that fit", () => {
    expect(checkCategory(["noise"], "noise").pass).toBe(true);
    expect(checkCategory(["system_design", "technical_experience"], "technical_experience").pass).toBe(true);
  });

  it("says what was expected and what came", () => {
    expect(checkCategory(["noise"], "hr_behavioral")).toEqual({ pass: false, reason: "expected noise, got hr_behavioral" });
  });

  it("fails on a reply nobody can read", () => {
    expect(checkCategory(["noise"], null).pass).toBe(false);
  });
});
