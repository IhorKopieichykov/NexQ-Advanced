import { checkFormat } from "./format.ts";

const check = (reply: string) => checkFormat(reply, ["noise", "statement"]);

describe("checkFormat", () => {
  it("accepts both fields, in a code fence too", () => {
    expect(check('{"category": "noise", "continues": false}').pass).toBe(true);
    expect(check('```json\n{"category": "noise", "continues": true}\n```').pass).toBe(true);
  });

  it("rejects a reply without a whole object", () => {
    for (const reply of ["", "noise", '{"category": "noi', "} {"]) expect(check(reply).pass).toBe(false);
  });

  it("rejects a missing or wrong field", () => {
    expect(check('{"category": "weather", "continues": false}').reason).toContain("weather");
    expect(check('{"category": "noise"}').reason).toContain("continues");
    expect(check('{"category": "noise", "continues": "false"}').pass).toBe(false);
  });
});
