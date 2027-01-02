import type { CheckResult } from "./result.ts";

const BULLET = /^(\s*)(?:[-*•]|\d+[.)])\s+(.*)$/;
const MOST_SENTENCES = 3;

interface Answer {
  /** Without its marker. */
  text: string;
  /** Cut at the limit of tokens. */
  truncated: boolean;
}

/** The form the prompt asks for: a few sentences to read aloud, then points with a bold key word. */
export function checkForm({ text, truncated }: Answer): CheckResult {
  const lines = text.replace(/```[\s\S]*?(```|$)/g, "").split("\n").filter((line) => line.trim() !== "");
  const bullets = lines.map((line) => BULLET.exec(line)).filter((found) => found !== null);
  const first = lines.findIndex((line) => BULLET.test(line));
  const opening = (first === -1 ? lines : lines.slice(0, first)).join(" ");
  const sentences = opening.split(/[.!?…:]+(?:\s|$)/).filter((part) => /[\p{L}\d]/u.test(part)).length;

  const problems = [
    truncated && "cut at the limit",
    lines.some((line) => /^\s*#{1,6}\s/.test(line)) && "has a heading",
    sentences === 0 && "has no opening sentence",
    sentences > MOST_SENTENCES && `opens with ${sentences} sentences`,
    bullets.some(([, indent]) => indent.length >= 2) && "has a list inside a list",
    bullets.some(([, , point]) => !point.startsWith("**")) && "a point does not begin with its key word in bold",
  ].filter((problem) => problem !== false);
  return { pass: problems.length === 0, reason: problems.join(", ") || "as asked" };
}
