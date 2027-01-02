import type { ClassifierCase } from "./cases.ts";
import { findProblems } from "./validate-classifier.ts";

const CATEGORIES = [
  { name: "noise", needs_answer: false },
  { name: "system_design", needs_answer: true },
];

const good: ClassifierCase = {
  id: "a",
  set: "work",
  lang: "en",
  tags: [],
  talk: [{ who: "them", ago: 5, text: "Hello." }],
  previous: "Hello.",
  target: "5.",
  expect: { category: ["noise"], continues: false },
};

const problems = (change: object) => findProblems([{ ...good, ...change } as ClassifierCase], CATEGORIES);

describe("findProblems", () => {
  it("has nothing to say about a good case", () => {
    expect(problems({})).toEqual([]);
  });

  it("finds an id that is used twice or missing", () => {
    expect(findProblems([good, { ...good, target: "6." }], CATEGORIES)).toEqual(["a: this id is used twice"]);
    expect(problems({ id: undefined })).toEqual(["case 1: id is missing"]);
  });

  it("finds a category the app does not have", () => {
    expect(problems({ expect: { category: ["weather"], continues: false } })).toEqual(["a: unknown category weather"]);
    expect(problems({ expect: { continues: false } })).toEqual(["a: expect.category must be a list of categories"]);
  });

  it("finds categories that disagree on whether to answer", () => {
    const expected = { category: ["noise", "system_design"], continues: false };
    expect(problems({ expect: expected })).toEqual(["a: expect.category has both categories with an answer and without one"]);
  });

  it("finds a field with a typo", () => {
    expect(problems({ tag: ["short"] })).toEqual(["a: unknown field tag"]);
    expect(problems({ expect: { ...good.expect, continue: true } })).toEqual(["a: unknown field expect.continue"]);
  });

  it("finds a broken line of the talk", () => {
    const line = { who: "me", ago: 5, text: "Hello." };
    expect(problems({ talk: [good.talk[0], line] })[0]).toContain("talk line 2");
  });

  it("finds a talk that is not in order", () => {
    const talk = [{ who: "you", ago: 3, text: "Hi." }, good.talk[0]];
    expect(problems({ talk })).toEqual(["a: talk must go from the oldest line to the newest"]);
  });

  it("finds a previous sentence that the talk does not end with", () => {
    const wrong = ["a: previous must be the last sentence of them in the talk"];
    expect(problems({ previous: "Bye." })).toEqual(wrong);
    expect(problems({ previous: null })).toEqual(wrong);
    expect(problems({ talk: [] })).toEqual(wrong);
    expect(problems({ talk: [], previous: null })).toEqual([]);
  });

  it("finds a continuation that is not a yes or no, or continues nothing", () => {
    expect(problems({ expect: { category: ["noise"], continues: "yes" } })).toEqual(["a: expect.continues must be true or false"]);
    const nothing = { talk: [], previous: null, expect: { category: ["noise"], continues: true } };
    expect(problems(nothing)).toEqual(["a: expect.continues needs a previous sentence"]);
  });

  it("finds two cases that ask the same", () => {
    expect(findProblems([good, { ...good, id: "b" }], CATEGORIES)).toEqual(["b: asks the same as a"]);
  });
});
