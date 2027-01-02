import { checkForm } from "./form.ts";

const reason = (text: string, truncated = false) => checkForm({ text, truncated }).reason;

describe("checkForm", () => {
  it("accepts a few sentences with points after them", () => {
    expect(reason("Yes, I have. It was fast.\n\n- **Queue**: for emails\n*   **Retry**: three times")).toBe("as asked");
    expect(reason("It took 1.8 seconds before.")).toBe("as asked");
  });

  it("wants one to three sentences first", () => {
    expect(reason("- **Queue**: for emails")).toBe("has no opening sentence");
    expect(reason("One. Two. Three. Four.")).toBe("opens with 4 sentences");
  });

  it("finds headings, lists inside lists and points without a key word", () => {
    expect(reason("## Answer\nYes.")).toContain("has a heading");
    expect(reason("Yes.\n- **Queue**: emails\n  - **Retry**: three")).toBe("has a list inside a list");
    expect(reason("Yes.\n- a queue for emails")).toBe("a point does not begin with its key word in bold");
  });

  it("does not read the code", () => {
    expect(reason("Sort it first.\n```python\n# sort\ndef find():\n    - 1\n```")).toBe("as asked");
  });

  it("finds an answer that was cut", () => {
    expect(reason("Yes, and", true)).toBe("cut at the limit");
  });
});
