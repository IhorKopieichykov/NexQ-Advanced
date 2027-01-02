import type { AnswerCase } from "./answer-cases.ts";
import { findAnswerProblems } from "./validate-answers.ts";

const INFO = {
  categories: [
    { name: "noise", needs_answer: false, documents: false, earlier_answers: false },
    { name: "technical_experience", needs_answer: true, documents: true, earlier_answers: true },
    { name: "technical_knowledge", needs_answer: true, documents: false, earlier_answers: false },
  ],
  no_category: { documents: true, earlier_answers: false },
};

const DOCUMENTS = {
  texts: { "shop.md": "# Shop\n\nA small shop.\n\n## Stack\n\nPython and Redis.\n" },
  excerpts: { stack: { source: "shop.md", text: "Shop > Stack\nPython and Redis.\n" } },
};

const good: AnswerCase = {
  id: "a",
  set: "work",
  lang: "en",
  tags: [],
  talk: [],
  category: "technical_experience",
  question: "Have you used Redis?",
  excerpts: ["stack"],
  earlier_answers: [],
  expect: { marker: "in_documents", must_say: ["says yes"], must_not: [] },
};

const general = { category: "technical_knowledge", expect: { marker: "none", must_say: [], must_not: [] } };

/** The good case stays, so that its excerpt is used. */
const problems = (change: object) => findAnswerProblems([good, { ...good, id: "b", question: "Why?", ...change } as AnswerCase], DOCUMENTS, INFO);
const withExcerpt = (text: string, source = "shop.md") => findAnswerProblems([good], { ...DOCUMENTS, excerpts: { stack: { source, text } } }, INFO);

describe("findAnswerProblems", () => {
  it("has nothing to say about good data", () => {
    expect(problems({})).toEqual([]);
    expect(problems({ ...general, excerpts: [] })).toEqual([]);
    expect(problems({ ...general, category: null })).toEqual([]);
  });

  it("finds an excerpt that is not what the document says", () => {
    expect(withExcerpt("Shop > Stack\nPython and Kafka.")).toEqual(['excerpt stack: shop.md has no line "Python and Kafka."']);
    expect(withExcerpt("Shop > Tools\nPython and Redis.")).toEqual(['excerpt stack: shop.md has no heading "Tools"']);
    expect(withExcerpt("Shop", "store.md")).toEqual(["excerpt stack: no document is called store.md"]);
  });

  it("knows the card of a section, which lists its headings", () => {
    expect(withExcerpt("Shop\nA small shop.\n- Stack")).toEqual([]);
  });

  it("finds an excerpt that is missing or not used", () => {
    expect(problems({ excerpts: ["stakc"] })).toEqual(["b: no excerpt is called stakc"]);
    expect(findAnswerProblems([{ ...good, excerpts: [], talk: [{ who: "you", ago: 3, text: "Redis too." }] }], DOCUMENTS, INFO)).toEqual(["excerpt stack: no question uses it"]);
  });

  it("finds a category that is unknown or gets no answer", () => {
    expect(problems({ category: "weather" })).toEqual(["b: unknown category weather"]);
    expect(problems({ ...general, category: "noise", excerpts: [] })).toEqual(["b: noise gets no answer"]);
  });

  it("finds what the category does not get in a meeting", () => {
    const earlier = [{ question: "How?", answer: "So." }];
    expect(problems(general)).toEqual(["b: technical_knowledge gets no documents in a meeting"]);
    expect(problems({ ...general, excerpts: [], earlier_answers: earlier })).toEqual(["b: technical_knowledge gets no earlier answers in a meeting"]);
    expect(problems({ category: null, earlier_answers: earlier })).toEqual(["b: a question without a category gets no earlier answers in a meeting"]);
  });

  it("finds a marker that does not fit", () => {
    expect(problems({ expect: { ...good.expect, marker: "unsure" } })).toEqual(["b: technical_experience is never answered with the marker unsure"]);
    expect(problems({ expect: { ...good.expect, marker: "yes" } })[0]).toContain("expect.marker must be one of");
    expect(problems({ excerpts: [] })).toEqual(["b: in_documents needs an excerpt or a talk with the facts"]);
  });

  it("finds a typo in a field and an empty expectation", () => {
    expect(problems({ excerpt: [] })).toEqual(["b: unknown field excerpt"]);
    expect(problems({ expect: { ...good.expect, must_say: [" "] } })).toEqual(["b: expect.must_say must be a list of texts"]);
  });

  it("finds two cases that ask the same", () => {
    expect(problems({ question: good.question })).toEqual(["b: asks the same as a"]);
  });
});
