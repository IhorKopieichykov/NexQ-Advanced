import { checkContinues } from "./continues.ts";

describe("checkContinues", () => {
  it("compares with what is expected", () => {
    expect(checkContinues(true, true).pass).toBe(true);
    expect(checkContinues(false, false).pass).toBe(true);
    expect(checkContinues(true, false).pass).toBe(false);
  });

  it("rejects a reply that could not be read", () => {
    expect(checkContinues(false, null)).toEqual({ pass: false, reason: "the reply could not be read" });
  });
});
