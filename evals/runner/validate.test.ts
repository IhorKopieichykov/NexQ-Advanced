import type { ClassifierCase } from "./cases.ts";
import { findProblems } from "./validate.ts";

const CATEGORIES = ["noise", "statement"];

const good: ClassifierCase = {
  id: "a",
  set: "work",
  lang: "en",
  tags: [],
  talk: [{ who: "them", ago: 5, text: "Hello." }],
  previous: "Hello.",
  target: "5.",
  expect: { category: ["noise"] },
};

const problems = (change: object) => findProblems([{ ...good, ...change } as ClassifierCase], CATEGORIES);

describe("findProblems", () => {
  it("has nothing to say about a good case", () => {
    expect(problems({})).toEqual([]);
  });

  it("finds an id that is used twice or missing", () => {
    expect(findProblems([good, good], CATEGORIES)).toEqual(["a: this id is used twice"]);
    expect(problems({ id: undefined })).toEqual(["case 1: id is missing"]);
  });

  it("finds a category the app does not have", () => {
    expect(problems({ expect: { category: ["weather"] } })).toEqual(["a: unknown category weather"]);
    expect(problems({ expect: {} })).toEqual(["a: expect.category must be a list of categories"]);
  });

  it("finds a field with a typo", () => {
    expect(problems({ tag: ["short"] })).toEqual(["a: unknown field tag"]);
  });

  it("finds a broken line of the talk", () => {
    const line = { who: "me", ago: 5, text: "Hello." };
    expect(problems({ talk: [good.talk[0], line] })[0]).toContain("talk line 2");
  });
});
