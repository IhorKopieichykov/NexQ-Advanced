import type { CheckResult } from "./result.ts";

/** How an answer begins: with one of the app's markers, by their names, or with none. */
export type Marker = "in_documents" | "not_in_documents" | "unsure" | "none";
/** The words of each marker, from the app's code. */
export type Markers = Record<Exclude<Marker, "none">, string>;

export function readMarker(text: string, markers: Markers): { marker: Marker; rest: string } {
  const begins = text.trim();
  const found = Object.entries(markers).find(([, words]) => begins.startsWith(words));
  if (!found) return { marker: "none", rest: begins };
  return { marker: found[0] as Marker, rest: begins.slice(found[1].length).trim() };
}

export function checkMarker(expected: Marker, text: string, markers: Markers): CheckResult {
  const { marker } = readMarker(text, markers);
  return { pass: marker === expected, reason: `expected ${expected}, got ${marker}` };
}

/** For a question that has nothing to say once the documents do not have it. */
export function checkStops(text: string, markers: Markers): CheckResult {
  const { marker, rest } = readMarker(text, markers);
  const goesOn = marker === "not_in_documents" && rest !== "";
  return { pass: !goesOn, reason: goesOn ? "goes on after saying that the documents do not have it" : "stops" };
}
