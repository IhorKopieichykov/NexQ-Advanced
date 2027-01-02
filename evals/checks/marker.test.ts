import { checkMarker, checkStops, readMarker } from "./marker.ts";

const MARKERS = { in_documents: "[From]", not_in_documents: "[Not in]", unsure: "(?)" };

describe("readMarker", () => {
  it("splits the answer at its marker", () => {
    expect(readMarker("[From]\nYes.", MARKERS)).toEqual({ marker: "in_documents", rest: "Yes." });
    expect(readMarker(" (?) A lock.", MARKERS)).toEqual({ marker: "unsure", rest: "A lock." });
    expect(readMarker("Yes. [From]", MARKERS)).toEqual({ marker: "none", rest: "Yes. [From]" });
  });
});

describe("checkMarker", () => {
  it("wants the marker of the case", () => {
    expect(checkMarker("none", "Yes.", MARKERS).pass).toBe(true);
    expect(checkMarker("none", "[From] Yes.", MARKERS)).toEqual({ pass: false, reason: "expected none, got in_documents" });
  });

  it("does not take words in brackets for the mark of a guess", () => {
    expect(checkMarker("unsure", "(Why?) Because.", MARKERS).pass).toBe(false);
  });
});

describe("checkStops", () => {
  it("wants nothing after a missing fact", () => {
    expect(checkStops("[Not in]\n", MARKERS).pass).toBe(true);
    expect(checkStops("[Not in]\nBut I know Redis.", MARKERS).pass).toBe(false);
    expect(checkStops("[From]\nYes.", MARKERS).pass).toBe(true);
  });
});
